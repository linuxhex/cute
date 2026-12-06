//! Animated breathing light indicator for CLI agent status.
//!
//! Displays an animated dot pattern (●●●○○○○○) that cycles through the dots,
//! optionally followed by the agent/model name.

use std::time::{Duration, Instant};

use pathfinder_color::ColorU;
use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::vec2f;
use pathfinder_geometry::vector::Vector2F;

use panelui::elements::{
    Container, CornerRadius, CrossAxisAlignment, Element, Flex, ParentElement, Point, Radius, Text,
};
use crate::themes::theme::Fill as ThemeFill;
use panelui::event::DispatchedEvent;
use panelui::{
    AfterLayoutContext, AppContext, EventContext, LayoutContext, PaintContext, SingletonEntity,
    SizeConstraint,
};

use crate::appearance::Appearance;

const DOT_RADIUS: f32 = 2.5;
const DOT_SPACING: f32 = 4.0;
const DOT_COUNT: usize = 8;
const ANIMATION_CYCLE_MS: f32 = 1500.0;
const REPAINT_INTERVAL_MS: u64 = 50;

fn dot_container_width() -> f32 {
    DOT_COUNT as f32 * DOT_RADIUS * 2.0 + (DOT_COUNT - 1) as f32 * DOT_SPACING
}

fn dot_container_height() -> f32 {
    DOT_RADIUS * 2.0
}

/// Animated breathing light with cycling dot pattern.
///
/// Renders a row of dots where the "active" dot cycles through the sequence,
/// creating a breathing/pulsing wave effect.
pub struct BreathingLightElement {
    animation_start: Instant,
    size: Option<Vector2F>,
    origin: Option<Point>,
}

impl BreathingLightElement {
    pub fn new() -> Self {
        Self {
            animation_start: Instant::now(),
            size: None,
            origin: None,
        }
    }
}

impl Element for BreathingLightElement {
    fn layout(
        &mut self,
        _constraint: SizeConstraint,
        _ctx: &mut LayoutContext,
        _app: &AppContext,
    ) -> Vector2F {
        let size = vec2f(dot_container_width(), dot_container_height());
        self.size = Some(size);
        size
    }

    fn after_layout(&mut self, _ctx: &mut AfterLayoutContext, _app: &AppContext) {}

    fn paint(&mut self, origin: Vector2F, ctx: &mut PaintContext, _app: &AppContext) {
        ctx.repaint_after(Duration::from_millis(REPAINT_INTERVAL_MS));
        self.origin = Some(Point::from_vec2f(origin, ctx.scene.z_index()));

        let elapsed = self.animation_start.elapsed();
        let phase = (elapsed.as_millis() as f32 % ANIMATION_CYCLE_MS) / ANIMATION_CYCLE_MS;

        // Active dot position cycles through 0..DOT_COUNT
        let active_dot_f = phase * DOT_COUNT as f32;
        let active_dot = active_dot_f.floor() as usize;

        // Use theme-aware color so dots are visible on both light and dark themes
        let appearance = Appearance::as_ref(_app);
        let theme = appearance.theme();
        let base_color = match theme.main_text_color(theme.background()) {
            ThemeFill::Solid(c) => c,
            _ => ColorU::new(200, 200, 200, 255),
        };

        for i in 0..DOT_COUNT {
            let x = origin.x() + i as f32 * (DOT_RADIUS * 2.0 + DOT_SPACING);
            let y = origin.y();

            // Calculate distance from active dot (wrapping around)
            let forward_dist = (i + DOT_COUNT - active_dot) % DOT_COUNT;
            let opacity = match forward_dist {
                0 => 1.0,
                1 => 0.65,
                2 => 0.35,
                3 => 0.15,
                _ => 0.1,
            };
            let alpha = (opacity * 255.0) as u8;

            let dot_rect = RectF::new(
                vec2f(x, y),
                vec2f(DOT_RADIUS * 2.0, DOT_RADIUS * 2.0),
            );

            let dot_color = ColorU {
                r: base_color.r,
                g: base_color.g,
                b: base_color.b,
                a: alpha,
            };

            ctx.scene
                .draw_rect_with_hit_recording(dot_rect)
                .with_background(ThemeFill::Solid(dot_color))
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(DOT_RADIUS)));
        }
    }

    fn size(&self) -> Option<Vector2F> {
        self.size
    }

    fn origin(&self) -> Option<Point> {
        self.origin
    }

    fn dispatch_event(
        &mut self,
        _event: &DispatchedEvent,
        _ctx: &mut EventContext,
        _app: &AppContext,
    ) -> bool {
        false
    }
}

/// Status of the CLI agent for the breathing light indicator.
pub enum AgentStatus {
    /// Agent is actively processing (shows lightning bolt)
    Running,
    /// Agent is waiting for input (shows clock)
    Waiting,
    /// Agent is idle (no icon)
    Idle,
}

/// Renders a breathing light indicator with status icon and label.
///
/// Format: ●●●○○○○○ ⚡ AgentName
pub fn render_breathing_light(
    label: Option<&str>,
    status: AgentStatus,
    context_percent: Option<u32>,
    app: &AppContext,
) -> Box<dyn Element> {
    let appearance = Appearance::as_ref(app);
    let theme = appearance.theme();
    let main_color = match theme.main_text_color(theme.background()) {
        ThemeFill::Solid(c) => c,
        _ => ColorU::new(200, 200, 200, 255),
    };
    let sub_color = match theme.sub_text_color(theme.background()) {
        ThemeFill::Solid(c) => c,
        _ => ColorU::new(150, 150, 150, 255),
    };

    let mut row = Flex::row()
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_spacing(6.0);

    row.add_child(BreathingLightElement::new().finish());

    // Add status icon
    match status {
        AgentStatus::Running => {
            // Lightning bolt ⚡
            let icon = Text::new_inline("⚡".to_string(), appearance.ui_font_family(), 12.0)
                .with_color(ColorU::new(255, 200, 50, 255))
                .with_selectable(false)
                .soft_wrap(false)
                .finish();
            row.add_child(icon);
        }
        AgentStatus::Waiting => {
            // Clock icon ⏱
            let icon = Text::new_inline("⏱".to_string(), appearance.ui_font_family(), 12.0)
                .with_color(ColorU {
                    r: sub_color.r,
                    g: sub_color.g,
                    b: sub_color.b,
                    a: 255,
                })
                .with_selectable(false)
                .soft_wrap(false)
                .finish();
            row.add_child(icon);
        }
        AgentStatus::Idle => {}
    }

    if let Some(label) = label {
        let text = Text::new_inline(label.to_string(), appearance.ui_font_family(), 12.0)
            .with_color(ColorU {
                r: main_color.r,
                g: main_color.g,
                b: main_color.b,
                a: 255,
            })
            .with_selectable(false)
            .soft_wrap(false)
            .finish();
        row.add_child(text);
    }

    // Add context usage percentage if available
    if let Some(percent) = context_percent {
        let context_text = Text::new_inline(
            format!("{}% context", percent),
            appearance.ui_font_family(),
            11.0,
        )
        .with_color(ColorU {
            r: sub_color.r,
            g: sub_color.g,
            b: sub_color.b,
            a: 255,
        })
        .with_selectable(false)
        .soft_wrap(false)
        .finish();
        row.add_child(context_text);
    }

    Container::new(row.finish())
        .with_padding_top(4.0)
        .with_padding_bottom(4.0)
        .finish()
}
