use pathfinder_color::ColorU;
use pathfinder_geometry::vector::vec2f;
use cute_core::ui::icons::Icon as WarpIcon;
use cute_core::ui::theme::color::internal_colors;
use cute_core::ui::theme::{Fill as CuteThemeFill, CuteTheme};
use cuteui::assets::asset_cache::AssetSource;
use cuteui::elements::{
    CacheOption, ChildAnchor, ConstrainedBox, Container, CornerRadius, Element, Image,
    OffsetPositioning, ParentAnchor, ParentElement, ParentOffsetBounds, Point, Radius, Stack,
};
use cuteui::{
    AfterLayoutContext, AppContext, EventContext, LayoutContext, PaintContext, SizeConstraint,
};
use cuteui::event::DispatchedEvent;
use pathfinder_geometry::vector::Vector2F;
use std::time::Duration;

use crate::ai::agent::conversation::{ConversationStatus, StatusColorStyle};
use crate::terminal::CLIAgent;
use crate::themes::theme::Fill as ThemeFill;

/// Background color used for the Oz agent's circle when it is running in an ambient (cloud)
/// run. Matches the Oz brand purple used in the cloud-mode design spec.
const OZ_AMBIENT_BACKGROUND_COLOR: ColorU = ColorU {
    r: 203,
    g: 176,
    b: 247,
    a: 255,
};

// Sub-component size ratios, expressed as fractions of `total_size`. The brand circle is
// ~76% wide and the status badge is ~57% wide, with the badge's bottom-right anchored at
// the box's bottom-right corner. With these ratios the badge center sits *inside* the
// brand circle (not on its edge). `CIRCLE_RATIO` is `pub(crate)` so callers that
// pre-render their own avatar can size it consistently with the other variants.
pub(crate) const CIRCLE_RATIO: f32 = 0.76;
const ICON_RATIO: f32 = 0.43;
const DEFAULT_BADGE_RATIO: f32 = 0.57;
const DEFAULT_BADGE_ICON_RATIO: f32 = 0.34;
const CLOUD_RATIO: f32 = 0.57;
const STATUS_IN_CLOUD_RATIO: f32 = 0.285;

/// Status-badge geometry override. Pass [`StatusBadgeStyle::DEFAULT`] for today's look.
#[derive(Clone, Copy)]
pub(crate) struct StatusBadgeStyle {
    /// Cutout-ring diameter as a fraction of `total_size`.
    pub ring_ratio: f32,
    /// Status-icon glyph diameter as a fraction of `total_size`.
    pub icon_ratio: f32,
    pub inner_shape: BadgeInnerShape,
}

#[derive(Clone, Copy)]
pub(crate) enum BadgeInnerShape {
    Circle,
    RoundedSquare { radius_px: f32 },
}

impl StatusBadgeStyle {
    pub(crate) const DEFAULT: Self = Self {
        ring_ratio: DEFAULT_BADGE_RATIO,
        icon_ratio: DEFAULT_BADGE_ICON_RATIO,
        inner_shape: BadgeInnerShape::Circle,
    };
}

// Neutral variants have no overlay, so they fill the full `total_size` bounding box. The
// inner glyph occupies `NEUTRAL_GLYPH_RATIO * total_size`, matching the old sizing where
// a 24px container held a 16px glyph (16/24 ≈ 0.667).
const NEUTRAL_GLYPH_RATIO: f32 = 16.0 / 24.0;

/// Returns the brand-circle diameter for a given `total_size`.
pub(crate) fn circle_size(total: f32) -> f32 {
    total * CIRCLE_RATIO
}

fn icon_size(total: f32) -> f32 {
    total * ICON_RATIO
}

fn circle_padding(total: f32) -> f32 {
    (circle_size(total) - icon_size(total)) / 2.
}

fn badge_size(total: f32, style: StatusBadgeStyle) -> f32 {
    total * style.ring_ratio
}

fn badge_icon_size(total: f32, style: StatusBadgeStyle) -> f32 {
    total * style.icon_ratio
}

fn badge_padding(total: f32, style: StatusBadgeStyle) -> f32 {
    (badge_size(total, style) - badge_icon_size(total, style)) / 4.
}

fn cloud_icon_size(total: f32) -> f32 {
    total * CLOUD_RATIO
}

fn status_in_cloud_size(total: f32) -> f32 {
    total * STATUS_IN_CLOUD_RATIO
}

/// Default overhang of the overlay's BR past the circle's BR edge (toward the box's
/// BR), as a fraction of `total_size`. Baked into `corner_overlay_offset` so most
/// surfaces can just pass `0.0` for their `overlay_extra_overhang_ratio`.
const DEFAULT_OVERLAY_OVERHANG_PAST_CIRCLE_EDGE: f32 = 0.19;

/// Returns the pixel offset applied to the overlay's `BottomRight → BottomRight`
/// anchor.
/// The offset is measured from the bounding box's BR corner, so the returned value is
/// negative whenever the overlay sits up-and-left of the box's BR (which is the only
/// case we render).
///
/// `overlay_extra_overhang_ratio` is a signed fraction of `total` added to
/// `DEFAULT_OVERLAY_OVERHANG_PAST_CIRCLE_EDGE`:
/// * `0.0` — overlay BR sits `DEFAULT_OVERLAY_OVERHANG_PAST_CIRCLE_EDGE * total` past
///   the circle's BR (the position most surfaces want).
/// * Positive — overlay BR pushed further toward the box's BR. A value of
///   `1 - CIRCLE_RATIO - DEFAULT_OVERLAY_OVERHANG_PAST_CIRCLE_EDGE` (= 0.05) lands
///   exactly on the box's BR — the Figma-natural overhang.
/// * Negative — overlay BR pulled inward toward the circle's center.
fn corner_overlay_offset(total: f32, overlay_extra_overhang_ratio: f32) -> f32 {
    let total_overhang = DEFAULT_OVERLAY_OVERHANG_PAST_CIRCLE_EDGE + overlay_extra_overhang_ratio;
    -((1.0 - CIRCLE_RATIO) - total_overhang) * total
}

/// What to render inside the circle.
pub(crate) enum IconWithStatusVariant {
    /// A generic icon with a given color on an overlay background.
    Neutral {
        icon: WarpIcon,
        icon_color: CuteThemeFill,
    },
    /// A pre-built icon element on an overlay background.
    NeutralElement { icon_element: Box<dyn Element> },
    /// An Oz agent icon on the theme background.
    OzAgent {
        status: Option<ConversationStatus>,
        is_ambient: bool,
    },
    /// A CLI agent icon on the agent's brand color background.
    CLIAgent {
        agent: CLIAgent,
        status: Option<ConversationStatus>,
        is_ambient: bool,
    },
    /// A pre-rendered avatar with an optional status overlay (cloud lobe when
    /// ambient). Caller must size `avatar` to `circle_size(total_size)` so the
    /// overlay's overhang matches the other variants.
    CustomAvatar {
        avatar: Box<dyn Element>,
        status: Option<ConversationStatus>,
        is_ambient: bool,
    },
}

/// Renders an icon-with-status component sized entirely from a single `total_size`. All
/// sub-components (brand circle, status badge, cloud lobe) are derived proportionally,
/// so callers only need to pick the size they want.
///
/// `overlay_extra_overhang_ratio` is a signed fraction of `total_size` added to the
/// default overlay overhang past the circle's BR edge. Most surfaces pass `0.0` to
/// get the default position; positive values push the overlay further toward the box's
/// BR (more overhang) and negative values pull it inward toward the circle's center.
///
/// When `is_ambient` is set on an agent variant, the status badge is replaced by a
/// cloud (filled with `status_container_background`) containing the status icon.
pub(crate) fn render_icon_with_status(
    variant: IconWithStatusVariant,
    total_size: f32,
    overlay_extra_overhang_ratio: f32,
    theme: &CuteTheme,
    status_container_background: CuteThemeFill,
) -> Box<dyn Element> {
    render_icon_with_status_with_animation(
        variant,
        total_size,
        overlay_extra_overhang_ratio,
        StatusBadgeStyle::DEFAULT,
        theme,
        status_container_background,
        None, // Cute: No animation by default
    )
}

/// Like [`render_icon_with_status`] but with a custom [`StatusBadgeStyle`]. The
/// cloud-lobe path (`is_ambient`) ignores it.
#[allow(dead_code)]
pub(crate) fn render_icon_with_status_with_badge_style(
    variant: IconWithStatusVariant,
    total_size: f32,
    overlay_extra_overhang_ratio: f32,
    badge_style: StatusBadgeStyle,
    theme: &CuteTheme,
    status_container_background: CuteThemeFill,
) -> Box<dyn Element> {
    render_icon_with_status_with_animation(
        variant,
        total_size,
        overlay_extra_overhang_ratio,
        badge_style,
        theme,
        status_container_background,
        None,
    )
}

/// Cute: Full render function with animation support
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_icon_with_status_with_animation(
    variant: IconWithStatusVariant,
    total_size: f32,
    overlay_extra_overhang_ratio: f32,
    badge_style: StatusBadgeStyle,
    theme: &CuteTheme,
    status_container_background: CuteThemeFill,
    animation_phase: Option<f32>, // Cute: Optional breathing animation phase
) -> Box<dyn Element> {
    let sub_text = theme.sub_text_color(theme.background());

    match variant {
        IconWithStatusVariant::Neutral { icon, icon_color } => render_neutral_circle(
            icon.to_cuteui_icon(icon_color).finish(),
            internal_colors::fg_overlay_2(theme),
            total_size,
        ),
        IconWithStatusVariant::NeutralElement { icon_element } => render_neutral_circle(
            icon_element,
            internal_colors::fg_overlay_2(theme),
            total_size,
        ),
        IconWithStatusVariant::OzAgent { status, is_ambient } => {
            let circle_background = if is_ambient {
                ThemeFill::Solid(OZ_AMBIENT_BACKGROUND_COLOR)
            } else {
                theme.background()
            };
            // In ambient/cloud mode use the combined `OzCloud` silhouette (Oz + cloud),
            // matching the treatment used in the agent view header. Non-ambient runs
            // continue to use the plain `Oz` glyph.
            let oz_glyph = if is_ambient {
                WarpIcon::OzCloud
            } else {
                WarpIcon::Oz
            };
            // Cloud (ambient) runs use a black glyph on the light-purple background
            // for consistency with the web app; local runs keep the theme text color.
            let glyph_color = if is_ambient {
                CuteThemeFill::Solid(ColorU::black())
            } else {
                theme.main_text_color(theme.background())
            };
            // Cute: Use animation for running agents
            let circle = render_circle_with_animation(
                oz_glyph.to_cuteui_icon(glyph_color).finish(),
                circle_background,
                total_size,
                animation_phase,
            );
            attach_status_overlay(
                circle,
                status.as_ref(),
                is_ambient,
                total_size,
                overlay_extra_overhang_ratio,
                badge_style,
                theme,
                status_container_background,
            )
        }
        IconWithStatusVariant::CLIAgent {
            agent,
            status,
            is_ambient,
        } => {
            if agent.uses_full_color_icon() {
                let icon = render_full_color_cli_agent_icon(agent, total_size);
                // Cute: Add breathing animation for full color icons too
                let animated_icon = if animation_phase.is_some() {
                    let brand_color = agent.brand_color().unwrap_or(ColorU::new(100, 100, 100, 255));
                    render_circle_with_animation(
                        icon,
                        ThemeFill::Solid(brand_color),
                        total_size,
                        animation_phase,
                    )
                } else {
                    icon
                };
                attach_status_overlay(
                    animated_icon,
                    status.as_ref(),
                    is_ambient,
                    total_size,
                    overlay_extra_overhang_ratio,
                    badge_style,
                    theme,
                    status_container_background,
                )
            } else {
                let brand_color = agent
                    .brand_color()
                    .unwrap_or(ColorU::new(100, 100, 100, 255));
                let icon_color = agent.brand_icon_color();
                let icon_element = agent
                    .icon()
                    .map(|icon| {
                        icon.to_cuteui_icon(CuteThemeFill::Solid(icon_color))
                            .finish()
                    })
                    .unwrap_or_else(|| WarpIcon::Terminal.to_cuteui_icon(sub_text).finish());
                let circle = render_circle_with_animation(
                    icon_element,
                    ThemeFill::Solid(brand_color),
                    total_size,
                    animation_phase,
                );
                attach_status_overlay(
                    circle,
                    status.as_ref(),
                    is_ambient,
                    total_size,
                    overlay_extra_overhang_ratio,
                    badge_style,
                    theme,
                    status_container_background,
                )
            }
        }
        IconWithStatusVariant::CustomAvatar {
            avatar,
            status,
            is_ambient,
        } => attach_status_overlay(
            avatar,
            status.as_ref(),
            is_ambient,
            total_size,
            overlay_extra_overhang_ratio,
            badge_style,
            theme,
            status_container_background,
        ),
    }
}

/// Claude / Qoder / Trae 等 SVG 自带品牌色，不走单色 tint 与圆底。
fn render_full_color_cli_agent_icon(agent: CLIAgent, total_size: f32) -> Box<dyn Element> {
    let path = match agent {
        CLIAgent::Claude => "bundled/svg/claude.svg",
        CLIAgent::Qoder => "bundled/svg/qoder.svg",
        CLIAgent::Trae => "bundled/svg/trae.svg",
        _ => unreachable!("uses_full_color_icon"),
    };
    ConstrainedBox::new(
        Image::new(AssetSource::Bundled { path }, CacheOption::BySize).finish(),
    )
    .with_width(total_size)
    .with_height(total_size)
    .finish()
}

/// Builds the brand-circle container around `icon_element`. The circle's diameter is
/// `circle_size(total)` and the icon glyph is `icon_size(total)`, with the rest going
/// to symmetric padding around the glyph.
/// The returned element is `circle_size(total)` wide; agent callers wrap it via
/// `attach_status_overlay` to occupy the full `total_size` footprint.
#[allow(dead_code)]
fn render_circle(
    icon_element: Box<dyn Element>,
    background: CuteThemeFill,
    total_size: f32,
) -> Box<dyn Element> {
    render_circle_with_animation(icon_element, background, total_size, None)
}

/// Cute: Render circle with optional animation phase (currently ignored - breathing glow removed from tabs)
fn render_circle_with_animation(
    icon_element: Box<dyn Element>,
    background: CuteThemeFill,
    total_size: f32,
    _animation_phase: Option<f32>,
) -> Box<dyn Element> {
    // Cute: Always use static rendering - breathing light is in the status bar, not on tabs
    let icon = icon_size(total_size);
    let padding = circle_padding(total_size);
    let inner = ConstrainedBox::new(icon_element)
        .with_width(icon)
        .with_height(icon)
        .finish();

    Container::new(inner)
        .with_uniform_padding(padding)
        .with_background(background)
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(
            circle_size(total_size) / 2.,
        )))
        .finish()
}

/// Cute: A self-animating breathing glow element.
/// Computes glow effect in paint phase for continuous animation.
pub(crate) struct BreathingGlowElement {
    icon_element: Option<Box<dyn Element>>,
    background_color: ColorU,
    total_size: f32,
    animation_start: std::time::Instant,
    size: Option<Vector2F>,
    origin: Option<Point>,
    laid_out_icon: Option<Box<dyn Element>>,
}

impl BreathingGlowElement {
    pub(crate) fn new(
        icon_element: Box<dyn Element>,
        background: CuteThemeFill,
        total_size: f32,
    ) -> Self {
        let background_color = match background {
            CuteThemeFill::Solid(color) => color,
            _ => ColorU::new(100, 100, 100, 255),
        };
        Self {
            icon_element: Some(icon_element),
            background_color,
            total_size,
            animation_start: std::time::Instant::now(),
            size: None,
            origin: None,
            laid_out_icon: None,
        }
    }
}

impl Element for BreathingGlowElement {
    fn layout(
        &mut self,
        constraint: SizeConstraint,
        ctx: &mut LayoutContext,
        app: &AppContext,
    ) -> Vector2F {
        // Layout the icon element and store it
        if let Some(icon_element) = self.icon_element.take() {
            let icon = icon_size(self.total_size);
            let mut constrained_icon = ConstrainedBox::new(icon_element)
                .with_width(icon)
                .with_height(icon)
                .finish();
            constrained_icon.layout(constraint, ctx, app);
            self.laid_out_icon = Some(constrained_icon);
        }

        // Total size includes glow layers
        let size = Vector2F::new(self.total_size, self.total_size);
        let size = Vector2F::new(
            size.x().max(constraint.min.x()).min(constraint.max.x()),
            size.y().max(constraint.min.y()).min(constraint.max.y()),
        );
        self.size = Some(size);
        size
    }

    fn after_layout(&mut self, _ctx: &mut AfterLayoutContext, _app: &AppContext) {}

    fn paint(&mut self, origin: Vector2F, ctx: &mut PaintContext, _app: &AppContext) {
        // Request continuous repaint for animation
        ctx.repaint_after(Duration::from_millis(32));

        self.origin = Some(Point::from_vec2f(origin, ctx.scene.z_index()));

        // Compute animation phase from elapsed time (2-second cycle)
        let elapsed = self.animation_start.elapsed();
        let phase = (elapsed.as_millis() as f32 % 2000.0) / 2000.0;

        // Compute breathing effect
        let breath = (phase * std::f32::consts::PI).sin();
        let smooth_breath = breath * breath;
        let glow_alpha = (60.0 + smooth_breath * 140.0) as u8;
        let scale_factor = 0.96 + smooth_breath * 0.04;

        let bg_color = self.background_color;
        let circle_sz = circle_size(self.total_size);
        let padding = circle_padding(self.total_size);

        // Draw outer glow layer
        let outer_glow_color = ColorU {
            r: bg_color.r,
            g: bg_color.g,
            b: bg_color.b,
            a: (glow_alpha as f32 * 0.4) as u8,
        };
        let outer_glow_size = (circle_sz + 12.0) * scale_factor;
        let outer_glow_origin = origin + vec2f(
            (self.total_size - outer_glow_size) / 2.0,
            (self.total_size - outer_glow_size) / 2.0,
        );
        let outer_glow_rect = pathfinder_geometry::rect::RectF::new(
            outer_glow_origin,
            vec2f(outer_glow_size, outer_glow_size),
        );
        ctx.scene
            .draw_rect_with_hit_recording(outer_glow_rect)
            .with_background(cute_core::ui::theme::Fill::Solid(outer_glow_color))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(outer_glow_size / 2.0)));

        // Draw inner glow layer
        let inner_glow_color = ColorU {
            r: bg_color.r,
            g: bg_color.g,
            b: bg_color.b,
            a: glow_alpha,
        };
        let inner_glow_size = (circle_sz + 6.0) * scale_factor;
        let inner_glow_origin = origin + vec2f(
            (self.total_size - inner_glow_size) / 2.0,
            (self.total_size - inner_glow_size) / 2.0,
        );
        let inner_glow_rect = pathfinder_geometry::rect::RectF::new(
            inner_glow_origin,
            vec2f(inner_glow_size, inner_glow_size),
        );
        ctx.scene
            .draw_rect_with_hit_recording(inner_glow_rect)
            .with_background(cute_core::ui::theme::Fill::Solid(inner_glow_color))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(inner_glow_size / 2.0)));

        // Draw main circle with icon
        let scaled_size = circle_sz * scale_factor;
        let circle_origin = origin + vec2f(
            (self.total_size - scaled_size) / 2.0,
            (self.total_size - scaled_size) / 2.0,
        );
        let circle_rect = pathfinder_geometry::rect::RectF::new(
            circle_origin,
            vec2f(scaled_size, scaled_size),
        );
        ctx.scene
            .draw_rect_with_hit_recording(circle_rect)
            .with_background(cute_core::ui::theme::Fill::Solid(bg_color))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(scaled_size / 2.0)));

        // Paint the laid-out icon element
        if let Some(ref mut icon) = self.laid_out_icon {
            let icon_origin = circle_origin + vec2f(padding, padding);
            icon.paint(icon_origin, ctx, _app);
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

/// Builds the neutral circle: a full-`total_size` container with the glyph at
/// `NEUTRAL_GLYPH_RATIO * total_size`. Used for non-agent surfaces (plain terminal,
/// code, file tabs, etc.) which have no status overlay and therefore should fill the
/// requested bounding box rather than shrinking to `circle_size(total)`.
fn render_neutral_circle(
    icon_element: Box<dyn Element>,
    background: CuteThemeFill,
    total_size: f32,
) -> Box<dyn Element> {
    let glyph = total_size * NEUTRAL_GLYPH_RATIO;
    let padding = (total_size - glyph) / 2.;
    let inner = ConstrainedBox::new(icon_element)
        .with_width(glyph)
        .with_height(glyph)
        .finish();
    Container::new(inner)
        .with_uniform_padding(padding)
        .with_background(background)
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(total_size / 2.)))
        .finish()
}

/// Wraps a brand circle with the appropriate status overlay (badge for non-ambient runs,
/// cloud lobe for ambient runs). Both overlays are derived from `total_size`.
#[allow(clippy::too_many_arguments)]
fn attach_status_overlay(
    circle: Box<dyn Element>,
    status: Option<&ConversationStatus>,
    is_ambient: bool,
    total_size: f32,
    overlay_extra_overhang_ratio: f32,
    badge_style: StatusBadgeStyle,
    theme: &CuteTheme,
    status_container_background: CuteThemeFill,
) -> Box<dyn Element> {
    if is_ambient {
        render_with_cloud_status_badge(
            circle,
            status,
            total_size,
            overlay_extra_overhang_ratio,
            theme,
        )
    } else {
        render_with_optional_status_badge(
            circle,
            status,
            total_size,
            overlay_extra_overhang_ratio,
            badge_style,
            theme,
            status_container_background,
        )
    }
}

/// Overlays a cloud (with the conversation status icon centered inside, if any) at
/// the bottom-right of the base circle. Used for agents running in ambient/cloud mode.
fn render_with_cloud_status_badge(
    circle: Box<dyn Element>,
    status: Option<&ConversationStatus>,
    total_size: f32,
    overlay_extra_overhang_ratio: f32,
    theme: &CuteTheme,
) -> Box<dyn Element> {
    let cloud_diameter = cloud_icon_size(total_size);
    let cloud = ConstrainedBox::new(
        WarpIcon::CloudFilled
            .to_cuteui_icon(theme.foreground())
            .finish(),
    )
    .with_width(cloud_diameter)
    .with_height(cloud_diameter)
    .finish();

    let cloud_with_status: Box<dyn Element> = match status {
        Some(status) => {
            let (icon, color) = status.status_icon_and_color(theme, StatusColorStyle::Cloud);
            let inner = status_in_cloud_size(total_size);
            let status_icon =
                ConstrainedBox::new(icon.to_cuteui_icon(CuteThemeFill::Solid(color)).finish())
                    .with_width(inner)
                    .with_height(inner)
                    .finish();
            let mut stack = Stack::new().with_child(cloud);
            // The CloudFilled SVG's visual center of mass sits below the container's
            // geometric center (the cloud is wider at the bottom than the top), so we
            // nudge the status icon down to look optically centered inside the cloud
            // shape rather than the bounding box.
            stack.add_positioned_child(
                status_icon,
                OffsetPositioning::offset_from_parent(
                    vec2f(0., 1.),
                    ParentOffsetBounds::Unbounded,
                    ParentAnchor::Center,
                    ChildAnchor::Center,
                ),
            );
            stack.finish()
        }
        None => cloud,
    };

    let cloud_offset = corner_overlay_offset(total_size, overlay_extra_overhang_ratio);
    let mut stack = Stack::new().with_child(
        ConstrainedBox::new(circle)
            .with_width(total_size)
            .with_height(total_size)
            .finish(),
    );
    stack.add_positioned_child(
        cloud_with_status,
        OffsetPositioning::offset_from_parent(
            vec2f(cloud_offset, cloud_offset),
            ParentOffsetBounds::Unbounded,
            ParentAnchor::BottomRight,
            ChildAnchor::BottomRight,
        ),
    );
    ConstrainedBox::new(stack.finish())
        .with_width(total_size)
        .with_height(total_size)
        .finish()
}

/// Adds a status badge with a cutout ring to the bottom-right of the circle.
fn render_with_optional_status_badge(
    circle: Box<dyn Element>,
    status: Option<&ConversationStatus>,
    total_size: f32,
    overlay_extra_overhang_ratio: f32,
    badge_style: StatusBadgeStyle,
    theme: &CuteTheme,
    status_container_background: CuteThemeFill,
) -> Box<dyn Element> {
    let Some(status) = status else {
        // No status badge: still occupy the full `total_size` footprint so the agent
        // circle (which is only `circle_size(total)` wide) sits centered in the box
        // the caller reserved.
        return ConstrainedBox::new(circle)
            .with_width(total_size)
            .with_height(total_size)
            .finish();
    };
    let (icon, color) = status.status_icon_and_color(theme, StatusColorStyle::Standard);
    let badge_icon_diameter = badge_icon_size(total_size, badge_style);
    let pad = badge_padding(total_size, badge_style);
    let badge_icon = ConstrainedBox::new(icon.to_cuteui_icon(CuteThemeFill::Solid(color)).finish())
        .with_width(badge_icon_diameter)
        .with_height(badge_icon_diameter)
        .finish();
    let inner_radius = match badge_style.inner_shape {
        BadgeInnerShape::Circle => Radius::Percentage(50.),
        BadgeInnerShape::RoundedSquare { radius_px } => Radius::Pixels(radius_px),
    };
    let badge = Container::new(badge_icon)
        .with_uniform_padding(pad)
        .with_corner_radius(CornerRadius::with_all(inner_radius))
        .finish();
    // Cutout ring around the badge; always circular (only the inner holder varies).
    let badge_with_ring = Container::new(badge)
        .with_uniform_padding(pad)
        .with_background(status_container_background)
        .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
        .finish();

    let badge_corner_offset = corner_overlay_offset(total_size, overlay_extra_overhang_ratio);
    let mut stack = Stack::new().with_child(
        ConstrainedBox::new(circle)
            .with_width(total_size)
            .with_height(total_size)
            .finish(),
    );
    stack.add_positioned_child(
        badge_with_ring,
        OffsetPositioning::offset_from_parent(
            vec2f(badge_corner_offset, badge_corner_offset),
            ParentOffsetBounds::Unbounded,
            ParentAnchor::BottomRight,
            ChildAnchor::BottomRight,
        ),
    );
    ConstrainedBox::new(stack.finish())
        .with_width(total_size)
        .with_height(total_size)
        .finish()
}
