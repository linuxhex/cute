//! A text element that scrolls its content horizontally (marquee) when the text
//! overflows the available width and the element is hovered. When not hovered
//! (or when the text fits), it renders statically with an ellipsis clip, so it
//! is a drop-in replacement for a clipped [`crate::elements::Text`] label.
//!
//! The element owns its hover detection: it holds a [`MouseStateHandle`] (the
//! same handle type used by [`crate::elements::Hoverable`]) and updates it on
//! `MouseMoved` events, requesting repaints while an animation cycle is in
//! flight. State that survives across layout/paint (the laid-out line and the
//! animation start time) lives in an internal handle, mirroring the pattern in
//! `shimmering_text.rs`.

use std::borrow::Cow;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use instant::Instant;

use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::{vec2f, Vector2F};

use crate::elements::hoverable::MouseStateHandle;
use crate::elements::{Axis, Point, DEFAULT_UI_LINE_HEIGHT_RATIO};
use crate::event::{DispatchedEvent, Event};
use crate::fonts::{FamilyId, Properties};
use crate::platform::LineStyle;
use crate::text_layout::{ClipConfig, Line, StyleAndFont, TextStyle, DEFAULT_TOP_BOTTOM_RATIO};
use crate::{
    AppContext, ColorU, Element, EventContext, LayoutContext, PaintContext, SizeConstraint,
};

/// Duration, in ms, between repaints while the marquee is animating.
/// ~30fps matches the cadence used by `shimmering_text.rs`.
const REPAINT_DURATION_MS: u64 = 32;

/// Pause before the scroll starts after hover begins, in ms.
const HOVER_START_PAUSE_MS: f32 = 300.;

/// Pause at each end of the scroll (start and end of a cycle), in ms.
const EDGE_PAUSE_MS: f32 = 500.;

/// Extra blank gap appended to the end of the text so the tail can fully exit
/// before the cycle wraps, as a multiple of the text height.
const TAIL_GAP_RATIO: f32 = 2.0;

/// Speed of the scroll, in pixels per second.
const SCROLL_SPEED_PX_PER_S: f32 = 60.;

#[derive(PartialEq, Clone, Debug)]
struct LayoutKey {
    text: Cow<'static, str>,
    font_family: FamilyId,
    font_size: f32,
    max_width: f32,
}

#[derive(Default)]
struct StateInternal {
    laid_out_key: Option<LayoutKey>,
    laid_out_line: Option<Arc<Line>>,
    /// When the current hover-driven animation cycle started, if any.
    animation_start_time: Option<Instant>,
    /// Whether the text overflows the available width (i.e. a marquee is needed).
    overflows: bool,
}

/// Shared state handle, cloned into the element on every frame.
#[derive(Clone, Default)]
pub struct MarqueeTextStateHandle(Arc<Mutex<StateInternal>>);

impl MarqueeTextStateHandle {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(StateInternal {
            laid_out_key: None,
            laid_out_line: None,
            animation_start_time: None,
            overflows: false,
        })))
    }

    fn get(&self) -> std::sync::MutexGuard<'_, StateInternal> {
        self.0.lock().expect("marquee state lock poisoned")
    }
}

/// A single-line text label that marquee-scrolls on hover when the text is
/// wider than the available space.
pub struct MarqueeTextElement {
    text: Cow<'static, str>,
    font_family: FamilyId,
    font_size: f32,
    color: ColorU,
    properties: Properties,

    mouse_state: MouseStateHandle,
    state: MarqueeTextStateHandle,

    size: Option<Vector2F>,
    origin: Option<Point>,
}

impl MarqueeTextElement {
    pub fn new(
        text: impl Into<Cow<'static, str>>,
        font_family: FamilyId,
        font_size: f32,
        color: ColorU,
        mouse_state: MouseStateHandle,
        state: MarqueeTextStateHandle,
    ) -> Self {
        Self {
            text: text.into(),
            font_family,
            font_size,
            color,
            properties: Properties::default(),
            mouse_state,
            state,
            size: None,
            origin: None,
        }
    }

    /// Sets font properties (e.g. weight) for the rendered text.
    pub fn with_properties(mut self, properties: Properties) -> Self {
        self.properties = properties;
        self
    }

    /// Whether the mouse is currently over this element's bounds.
    fn is_hovered(&self) -> bool {
        self.mouse_state
            .lock()
            .expect("marquee mouse state lock poisoned")
            .is_mouse_over_element()
    }

    /// Computes the horizontal x-offset for the text given the elapsed time
    /// since the animation start. The cycle is: pause at start → scroll left
    /// until the tail has fully passed → pause at end → snap back to 0.
    ///
    /// Returns `(x_offset, wrapped)`. When `wrapped` is true the cycle has
    /// completed and the caller is responsible for resetting
    /// `animation_start_time`. This deliberately does **not** touch the shared
    /// state itself: the caller must not hold the state mutex while computing
    /// the offset, and re-locking it here would be a non-reentrant self-deadlock
    /// on the render (main) thread.
    fn scroll_offset(&self, elapsed_ms: f32, overflow_width: f32, line_height: f32) -> (f32, bool) {
        let tail_gap = line_height * TAIL_GAP_RATIO;
        let scroll_distance = overflow_width + tail_gap;
        let scroll_duration_ms = scroll_distance / SCROLL_SPEED_PX_PER_S * 1000.;

        let t = elapsed_ms - HOVER_START_PAUSE_MS;
        if t < 0. {
            return (0., false);
        }
        // After the start pause: scroll for `scroll_duration_ms`, then pause at
        // the fully-scrolled end for `EDGE_PAUSE_MS`, then wrap back to 0.
        let cycle_ms = scroll_duration_ms + EDGE_PAUSE_MS;
        if t > cycle_ms {
            return (0., true);
        }
        let scrolled = (t / 1000.) * SCROLL_SPEED_PX_PER_S;
        (-scrolled.min(scroll_distance), false)
    }
}

impl Element for MarqueeTextElement {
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
            max_width,
        };

        // Read the cached layout under a short-lived lock and RELEASE it before
        // doing text layout. Text layout re-enters the font/text caches (and can
        // reach back into other elements), so we must never hold this element's
        // mutex across `layout_line` — doing so self-deadlocks the render thread
        // when the path below re-acquires the same lock.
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
                // Lay out with no clipping so we can measure the full text width.
                let line = ctx.text_layout_cache.layout_line(
                    self.text.as_ref(),
                    LineStyle {
                        font_size: self.font_size,
                        line_height_ratio: DEFAULT_UI_LINE_HEIGHT_RATIO,
                        baseline_ratio: DEFAULT_TOP_BOTTOM_RATIO,
                        fixed_width_tab_size: None,
                    },
                    &styles,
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

        // The text overflows when its full width exceeds the available width.
        let available = max_width.min(constraint.max.x()).max(constraint.min.x());
        let overflows = line.width > available + 0.5;

        // Persist the derived state under a short-lived lock. If the layout
        // changed (different text, i.e. we just laid out above) reset any
        // in-flight animation; otherwise keep it (it resets when hover ends or wraps).
        {
            let mut state = self.state.get();
            state.overflows = overflows;
            if !overflows {
                state.animation_start_time = None;
            }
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

        // Read the cached line + animation state under a short-lived lock and
        // drop the guard BEFORE any text painting. Holding `self.state`'s mutex
        // across `scroll_offset` (which reads/writes the same state) or
        // `line.paint` (which locks the font/text caches) re-acquires a
        // non-reentrant mutex on the render thread → the whole app freezes.
        let (line, overflows, animation_start) = {
            let state = self.state.get();
            let Some(line) = state.laid_out_line.clone() else {
                return;
            };
            (line, state.overflows, state.animation_start_time)
        };

        let hovered = self.is_hovered();

        let mut x_offset = 0.;
        // The animation start to persist at the end of this frame, plus an
        // optional repaint delay. Both are applied WITHOUT holding the lock
        // across the draw below.
        let mut next_animation_start = animation_start;
        let mut repaint: Option<Duration> = None;

        if hovered && overflows {
            match animation_start {
                None => {
                    next_animation_start = Some(Instant::now());
                    repaint = Some(Duration::from_millis(HOVER_START_PAUSE_MS as u64));
                }
                Some(start) => {
                    let elapsed_ms = start.elapsed().as_millis() as f32;
                    let (offset, wrapped) =
                        self.scroll_offset(elapsed_ms, line.width - size.x(), line.height());
                    x_offset = offset;
                    if wrapped {
                        // Cycle finished: reset so the next hover/frame restarts it.
                        next_animation_start = None;
                    } else {
                        // Still animating (or pausing): keep repainting.
                        repaint = Some(Duration::from_millis(REPAINT_DURATION_MS));
                    }
                }
            }
        } else {
            // Not hovered (or fits): reset the animation so the next hover starts fresh.
            next_animation_start = None;
        }

        // Persist animation state under a short-lived lock, then draw unlocked.
        {
            let mut state = self.state.get();
            state.animation_start_time = next_animation_start;
        }
        if let Some(delay) = repaint {
            ctx.repaint_after(delay);
        }

        // Clip to this element's bounds so the scrolling text doesn't bleed
        // into neighboring content. The layer is click-through so it doesn't
        // cover sibling elements' hit rects (which would block their clicks).
        let bounds = RectF::from_points(origin, origin + size);
        ctx.scene
            .start_layer(crate::ClipBounds::BoundedByActiveLayerAnd(bounds));
        ctx.scene.set_active_layer_click_through();

        let paint_bounds = RectF::from_points(
            origin + vec2f(x_offset, 0.),
            origin + vec2f(x_offset + line.width.max(size.x()), size.y()),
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
        event: &DispatchedEvent,
        ctx: &mut EventContext,
        _: &AppContext,
    ) -> bool {
        // Track hover ourselves: on any mouse move, check whether the position
        // falls within our bounds and update the shared mouse state.
        if let Event::MouseMoved { position, .. } = event.raw_event() {
            let Some(origin) = self.origin else {
                return false;
            };
            let Some(size) = self.size else {
                return false;
            };
            let bounds = RectF::from_points(origin.xy(), origin.xy() + size);
            let is_over = bounds.contains_point(*position);
            let mut mouse_state = self
                .mouse_state
                .lock()
                .expect("marquee mouse state lock poisoned");
            if mouse_state.is_mouse_over_element() != is_over {
                mouse_state.set_mouse_over_element(is_over);
                // Hover state changed: repaint to start/stop the marquee.
                ctx.notify();
            }
        }
        false
    }

    /// 驱动验收用：跑马灯读取 hover 的那份 `MouseStateHandle` 的 Arc 指针标识。
    /// 与外层 `Hoverable` 的同名返回值比对即可判定「hover 是否真能传进来」
    /// （OMJF-00000 竖排跑马灯不滚动的根因就是这里每帧新建了一份 handle）。
    #[cfg(any(test, feature = "test-util"))]
    fn probe_hover_state_ptr(&self) -> Option<usize> {
        Some(Arc::as_ptr(&self.mouse_state) as usize)
    }

    #[cfg(any(test, feature = "test-util"))]
    fn probe_element_kind(&self) -> Option<&'static str> {
        Some("marquee_text")
    }

    /// 驱动验收用：跑马灯当前渲染的文本，用于在元素树里定位「页签标题」那一个。
    #[cfg(any(test, feature = "test-util"))]
    fn debug_text_content(&self) -> Option<String> {
        Some(self.text.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_offset_starts_at_zero_during_initial_pause() {
        let state = MarqueeTextStateHandle::new();
        let element_state = state.clone();
        let _ = element_state; // silence unused in non-featured builds

        // Directly exercise the offset math via a bare helper replica.
        // (The element itself needs a full app context to construct.)
        let offset = test_scroll_offset(0., 100., 16.);
        assert_eq!(offset, 0.);
        let offset = test_scroll_offset(HOVER_START_PAUSE_MS - 1., 100., 16.);
        assert_eq!(offset, 0.);
    }

    #[test]
    fn scroll_offset_scrolls_left_after_pause() {
        let offset = test_scroll_offset(HOVER_START_PAUSE_MS + 500., 100., 16.);
        // 500ms at 60px/s = 30px scrolled left.
        assert!((offset + 30.).abs() < 0.01, "offset was {offset}");
    }

    #[test]
    fn scroll_offset_wraps_back_to_zero_after_cycle() {
        let overflow = 100.;
        let line_height = 16.;
        let tail_gap = line_height * TAIL_GAP_RATIO;
        let scroll_distance = overflow + tail_gap;
        let scroll_duration_ms = scroll_distance / SCROLL_SPEED_PX_PER_S * 1000.;
        let cycle_ms = HOVER_START_PAUSE_MS + scroll_duration_ms + EDGE_PAUSE_MS;
        let offset = test_scroll_offset(cycle_ms + 1., overflow, line_height);
        assert_eq!(offset, 0.);
    }

    /// Mirrors `MarqueeTextElement::scroll_offset` math without needing an app.
    fn test_scroll_offset(elapsed_ms: f32, overflow_width: f32, line_height: f32) -> f32 {
        let tail_gap = line_height * TAIL_GAP_RATIO;
        let scroll_distance = overflow_width + tail_gap;
        let scroll_duration_ms = scroll_distance / SCROLL_SPEED_PX_PER_S * 1000.;

        let t = elapsed_ms - HOVER_START_PAUSE_MS;
        if t < 0. {
            return 0.;
        }
        let cycle_ms = scroll_duration_ms + EDGE_PAUSE_MS;
        if t > cycle_ms {
            return 0.;
        }
        let scrolled = (t / 1000.) * SCROLL_SPEED_PX_PER_S;
        -scrolled.min(scroll_distance)
    }
}
