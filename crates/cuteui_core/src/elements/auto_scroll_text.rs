//! A single-line text label that **continuously** scrolls horizontally when its
//! content is wider than the available space — an auto-playing marquee.
//!
//! This is deliberately separate from [`super::marquee_text`], which only
//! scrolls while the mouse hovers the label (a tooltip affordance). A status
//! "broadcast" (the notch 灵动岛 ticker) must keep moving on its own, without
//! any hover, so it needs its own element.
//!
//! It reuses the exact lock discipline that fixed the `marquee_text`
//! self-deadlock (see that module + the P3 freeze postmortem): the shared
//! state mutex is taken only for short read/modify critical sections and is
//! **always** released before calling into the text layout cache or
//! [`Line::paint`], both of which re-enter other non-reentrant locks. Holding
//! this mutex across either of those would re-lock a non-reentrant mutex on
//! the render (main) thread and freeze the whole app.

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use instant::Instant;

use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::{vec2f, Vector2F};

use crate::elements::{Axis, Point, DEFAULT_UI_LINE_HEIGHT_RATIO};
use crate::fonts::{FamilyId, Properties};
use crate::platform::LineStyle;
use crate::text_layout::{ClipConfig, Line, StyleAndFont, TextStyle, DEFAULT_TOP_BOTTOM_RATIO};
use crate::{AppContext, ColorU, Element, EventContext, LayoutContext, PaintContext, SizeConstraint};

/// Repaint cadence while scrolling, ~30fps (matches `marquee_text`).
const REPAINT_DURATION_MS: u64 = 32;

/// Blank gap (in multiples of line height) inserted between the end of the text
/// and its restart, so there is a visible breath before it wraps.
const GAP_RATIO: f32 = 1.5;

/// Scroll speed, in pixels per second.
const SPEED_PX_PER_S: f32 = 45.;

#[derive(PartialEq, Clone, Debug)]
struct LayoutKey {
    text: Cow<'static, str>,
    font_family: FamilyId,
    font_size: f32,
}

#[derive(Default)]
struct StateInternal {
    laid_out_key: Option<LayoutKey>,
    laid_out_line: Option<Arc<Line>>,
}

/// Shared handle so the laid-out line survives across per-frame element rebuilds
/// (the containing view re-creates the element every `render`).
#[derive(Clone, Default)]
pub struct AutoScrollTextStateHandle(Arc<Mutex<StateInternal>>);

impl AutoScrollTextStateHandle {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(StateInternal::default())))
    }

    /// Short-lived lock. Never hold this across text layout or painting.
    fn get(&self) -> std::sync::MutexGuard<'_, StateInternal> {
        self.0.lock().expect("auto scroll state lock poisoned")
    }
}

/// A one-line label that auto-scrolls horizontally when it overflows.
pub struct AutoScrollTextElement {
    text: Cow<'static, str>,
    font_family: FamilyId,
    font_size: f32,
    color: ColorU,
    properties: Properties,

    state: AutoScrollTextStateHandle,

    /// When the current scroll pass began. `None` until the first overflowing
    /// paint; reset whenever the text no longer overflows so a re-overflow
    /// restarts cleanly from the left.
    animation_start: Option<Instant>,

    size: Option<Vector2F>,
    origin: Option<Point>,
    /// Cached in `layout` for use in `paint` (read the line length + overflow).
    line_width: f32,
    overflows: bool,
}

impl AutoScrollTextElement {
    pub fn new(
        text: impl Into<Cow<'static, str>>,
        font_family: FamilyId,
        font_size: f32,
        color: ColorU,
        state: AutoScrollTextStateHandle,
    ) -> Self {
        Self {
            text: text.into(),
            font_family,
            font_size,
            color,
            properties: Properties::default(),
            state,
            animation_start: None,
            size: None,
            origin: None,
            line_width: 0.,
            overflows: false,
        }
    }

    pub fn with_properties(mut self, properties: Properties) -> Self {
        self.properties = properties;
        self
    }
}

impl Element for AutoScrollTextElement {
    fn layout(
        &mut self,
        constraint: SizeConstraint,
        ctx: &mut LayoutContext,
        app: &AppContext,
    ) -> Vector2F {
        let text_len = self.text.chars().count();
        let styles = [(
            0..text_len,
            StyleAndFont::new(self.font_family, self.properties, TextStyle::new()),
        )];

        let max_width = constraint.max_along(Axis::Horizontal);
        let layout_key = LayoutKey {
            text: self.text.clone(),
            font_family: self.font_family,
            font_size: self.font_size,
        };

        // Read the cached line under a short lock, RELEASE before laying out.
        let cached_line = {
            let state = self.state.get();
            state
                .laid_out_line
                .clone()
                .filter(|_| state.laid_out_key.as_ref() == Some(&layout_key))
        };

        let line = match cached_line {
            Some(line) => line,
            None => {
                let line = ctx.text_layout_cache.layout_line(
                    self.text.as_ref(),
                    LineStyle {
                        font_size: self.font_size,
                        line_height_ratio: DEFAULT_UI_LINE_HEIGHT_RATIO,
                        baseline_ratio: DEFAULT_TOP_BOTTOM_RATIO,
                        fixed_width_tab_size: None,
                    },
                    &styles,
                    // Lay out unclipped so we measure the true full width.
                    max_width,
                    ClipConfig::default(),
                    &app.font_cache().text_layout_system(),
                );
                let mut state = self.state.get();
                state.laid_out_line = Some(line.clone());
                state.laid_out_key = Some(layout_key);
                line
            }
        };

        let available = max_width.min(constraint.max.x()).max(constraint.min.x());
        let overflows = line.width > available + 0.5;

        self.line_width = line.width;
        self.overflows = overflows;
        if !overflows {
            // Fits now: drop the in-flight scroll so a later re-overflow restarts
            // from x=0 instead of resuming mid-way.
            self.animation_start = None;
        }

        let size = vec2f(
            line.width.min(constraint.max.x()).max(constraint.min.x()),
            line.height(),
        );
        self.size = Some(size);
        size
    }

    fn after_layout(&mut self, _: &mut crate::AfterLayoutContext, _: &AppContext) {}

    fn paint(&mut self, origin: Vector2F, ctx: &mut PaintContext, app: &AppContext) {
        self.origin = Some(Point::from_vec2f(origin, ctx.scene.z_index()));

        let Some(size) = self.size else {
            return;
        };

        // Grab the laid-out line under a short lock, then drop it BEFORE painting.
        let line = {
            let state = self.state.get();
            let Some(line) = state.laid_out_line.clone() else {
                return;
            };
            line
        };

        // Continuous auto-scroll: only meaningful when the text overflows.
        let mut x_offset = 0.;
        let mut repaint: Option<std::time::Duration> = None;
        if self.overflows {
            let start = *self.animation_start.get_or_insert_with(Instant::now);
            let elapsed_s = start.elapsed().as_secs_f32();
            let gap = line.height() * GAP_RATIO;
            let scroll_distance = self.line_width + gap;
            let scrolled = elapsed_s * SPEED_PX_PER_S;
            // Wrap back to the left edge once the tail has fully exited + gap.
            x_offset = -(scrolled % scroll_distance);
            repaint = Some(std::time::Duration::from_millis(REPAINT_DURATION_MS));
        }

        if let Some(delay) = repaint {
            ctx.repaint_after(delay);
        }

        // Clip to this element so the scrolling text can't bleed outside the pill.
        let bounds = RectF::from_points(origin, origin + size);
        ctx.scene
            .start_layer(crate::ClipBounds::BoundedByActiveLayerAnd(bounds));
        ctx.scene.set_active_layer_click_through();

        let paint_bounds = RectF::from_points(
            origin + vec2f(x_offset, 0.),
            origin + vec2f(x_offset + self.line_width.max(size.x()), size.y()),
        );
        line.paint(
            paint_bounds,
            &Default::default(),
            self.color,
            app.font_cache(),
            ctx.scene,
        );

        ctx.scene.stop_layer();
    }

    fn size(&self) -> Option<Vector2F> {
        self.size
    }

    fn origin(&self) -> Option<Point> {
        self.origin
    }

    fn dispatch_event(
        &mut self,
        _event: &crate::event::DispatchedEvent,
        _ctx: &mut EventContext,
        _app: &AppContext,
    ) -> bool {
        false
    }
}
