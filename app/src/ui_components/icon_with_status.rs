use panel_core::ui::icons::Icon as PanelIcon;
use panel_core::ui::theme::color::internal_colors;
use panel_core::ui::theme::{PanelTheme, Fill as PanelThemeFill};
use panelui::assets::asset_cache::AssetSource;
use panelui::elements::{
    CacheOption, ChildAnchor, ConstrainedBox, Container, CornerRadius, Element, Image,
    OffsetPositioning, ParentAnchor, ParentElement, ParentOffsetBounds, Radius, Stack,
};
use pathfinder_color::ColorU;
use pathfinder_geometry::vector::vec2f;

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
        icon: PanelIcon,
        icon_color: PanelThemeFill,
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

/// Whether a conversation status counts as "active" — the states where the agent
/// needs attention (running, errored, blocked). Idle states (done, cancelled, no
/// status) don't light up the icon.
pub(crate) fn status_is_active(status: Option<&ConversationStatus>) -> bool {
    match status {
        None => false,
        Some(ConversationStatus::InProgress)
        | Some(ConversationStatus::Error)
        | Some(ConversationStatus::Blocked { .. }) => true,
        Some(ConversationStatus::Success) | Some(ConversationStatus::Cancelled) => false,
    }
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
    theme: &PanelTheme,
    status_container_background: PanelThemeFill,
) -> Box<dyn Element> {
    render_icon_with_status_dimmed(
        variant,
        total_size,
        overlay_extra_overhang_ratio,
        theme,
        status_container_background,
        false,
    )
}

/// Like [`render_icon_with_status`], but when `dim_when_idle` is set, agent icons
/// render without their brand color while the agent is idle (no status, done, or
/// cancelled). Only active states (in-progress, error, blocked) light up. This is
/// the vertical-tabs treatment: color becomes a status signal, not a constant
/// decoration.
pub(crate) fn render_icon_with_status_dimmed(
    variant: IconWithStatusVariant,
    total_size: f32,
    overlay_extra_overhang_ratio: f32,
    theme: &PanelTheme,
    status_container_background: PanelThemeFill,
    dim_when_idle: bool,
) -> Box<dyn Element> {
    let variant = if dim_when_idle {
        match &variant {
            IconWithStatusVariant::OzAgent { status, is_ambient } => {
                if !status_is_active(status.as_ref()) {
                    IconWithStatusVariant::Neutral {
                        icon: if *is_ambient {
                            PanelIcon::OzCloud
                        } else {
                            PanelIcon::Oz
                        },
                        // 空闲态不用品牌色，但用 main_text 保证图标清晰可辨
                        icon_color: theme.main_text_color(theme.background()),
                    }
                } else {
                    variant
                }
            }
            IconWithStatusVariant::CLIAgent {
                agent,
                status,
                is_ambient,
            } => {
                if !status_is_active(status.as_ref()) {
                    IconWithStatusVariant::Neutral {
                        icon: agent.icon().unwrap_or(PanelIcon::Terminal),
                        // 空闲态不用品牌色，但用 main_text 保证图标清晰可辨
                        icon_color: theme.main_text_color(theme.background()),
                    }
                } else {
                    let _ = is_ambient;
                    variant
                }
            }
            _ => variant,
        }
    } else {
        variant
    };

    render_icon_with_status_with_animation(
        variant,
        total_size,
        overlay_extra_overhang_ratio,
        StatusBadgeStyle::DEFAULT,
        theme,
        status_container_background,
        None, // Panel: No animation by default
    )
}

/// Panel (OMJF-00000): Render the agent **identity glyph** in a single neutral
/// color (`main_text`), regardless of session status. Used by the tab indicator
/// where the running/waiting/done state must be conveyed by **shape and motion**
/// (spinning vs frozen ring, check, triangle) — never by recoloring the logo.
///
/// This is intentionally tab-local: the shared `render_icon_with_status_*` paths
/// keep their brand/active coloring for the sidebar / agent views, which still
/// want it. Only the tab strips it of color.
/// 身份 → 单色品牌字形的**唯一映射**。
///
/// 过去 `identity_glyph`（岛用）和 `render_identity_icon_neutral`（横排 Working 用）各写了
/// 一份一模一样的 match，两份一旦漂移就会出现「同一个 agent 在不同面板上是不同的脸」；
/// 这里收成一处，两个入口只剩回落策略不同。
/// 头像 / 预制元素没有单字形可取，返回 `None`，由调用方各自决定回落。
fn brand_glyph(variant: &IconWithStatusVariant) -> Option<PanelIcon> {
    match variant {
        IconWithStatusVariant::Neutral { icon, .. } => Some(*icon),
        IconWithStatusVariant::OzAgent { is_ambient, .. } => Some(if *is_ambient {
            PanelIcon::OzCloud
        } else {
            PanelIcon::Oz
        }),
        IconWithStatusVariant::CLIAgent { agent, .. } => agent.icon(),
        IconWithStatusVariant::CustomAvatar { .. }
        | IconWithStatusVariant::NeutralElement { .. } => None,
    }
}

/// Extract the plain brand glyph (Claude sunburst, Qoder, terminal, Oz…) from a variant,
/// for hosts that render the identity icon themselves (e.g. the notch 灵动岛). Returns
/// `None` for agents with no licensed brand asset (Hermes/Vibe/Unknown) and for avatar /
/// prebuilt variants, so the caller can fall back to a status-only display.
/// OMJF-00000：改为直接委托 `brand_glyph` 单点。此前这里自己又写了一份 match，且
/// **漏了 `CLIAgent` 分支**（落进 `_ => None`），于是有授权 logo 的品牌（Claude/Qoder/
/// Codex/Cursor/Trae…）在侧栏取不到字形、只能落回换色剪影——这就是用户反馈
/// 「左侧侧边栏都不是应用图标」的直接根因。两份 match 漂移正是 `brand_glyph`
/// 注释里点名要防的事，这里把它真正收成单点。
///
/// 无授权资产（Hermes/Vibe/Unknown）与头像/预制元素照实返回 `None`，由调用方
/// **不画脸**，不退化成 Terminal 冒充（plan.md「无能力就不画控件」）。
pub(crate) fn identity_glyph(variant: &IconWithStatusVariant) -> Option<PanelIcon> {
    brand_glyph(variant)
}

/// OMJF-00000：侧栏 / 岛 / 页签共用的「品牌字形脸」**单点入口**。
///
/// `glyph` 必须来自 `CLIAgent::icon()` 这张真品牌授权表，`color` 是角色身份色
/// （plan.md §3「身份色给 logo」——颜色跟身份走，状态只改形状不改色）。
///
/// 这里刻意**不提供任何回落**：调用方若拿不到 glyph（Hermes / Vibe / Unknown 等
/// 无授权资产），就必须整张脸不画，而不是换色剪影、不是首字母、不是 Terminal。
/// 静默冒充违反 plan.md R-3「静默失败零容忍」与「无能力就不画控件」。
pub(crate) fn brand_glyph_face(
    glyph: PanelIcon,
    color: ColorU,
    total_size: f32,
    theme: &PanelTheme,
) -> Box<dyn Element> {
    render_neutral_circle(
        glyph.to_panelui_icon(PanelThemeFill::Solid(color)).finish(),
        internal_colors::fg_overlay_2(theme),
        total_size,
    )
}

pub(crate) fn render_identity_icon_neutral(
    variant: &IconWithStatusVariant,
    total_size: f32,
    theme: &PanelTheme,
) -> Box<dyn Element> {
    // OMJF-00000：委托 `brand_glyph` 单点，不再本地重复一份 match。逐分支与原实现
    // 等价（Neutral/OzAgent/CLIAgent 同值；CLIAgent 无授权资产 与 CustomAvatar /
    // NeutralElement 均落 `None` → 下面 `unwrap_or(Terminal)`），页签可观察行为零变化。
    //
    // 注意：这里的 Terminal 回落是**横排页签 Working 态**的既有基线（用户此前已拍），
    // 与左侧栏的口径不同——侧栏要求「无授权品牌就不画脸」，见 `brand_face`。
    // 若将来要统一，须先与用户确认页签基线，不可顺手改。
    let glyph = brand_glyph(variant).unwrap_or(PanelIcon::Terminal);
    render_neutral_circle(
        glyph
            .to_panelui_icon(theme.main_text_color(theme.background()))
            .finish(),
        internal_colors::fg_overlay_2(theme),
        total_size,
    )
}

/// Panel: Full render function with animation support
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_icon_with_status_with_animation(
    variant: IconWithStatusVariant,
    total_size: f32,
    overlay_extra_overhang_ratio: f32,
    badge_style: StatusBadgeStyle,
    theme: &PanelTheme,
    status_container_background: PanelThemeFill,
    animation_phase: Option<f32>, // Panel: Optional breathing animation phase
) -> Box<dyn Element> {
    let sub_text = theme.sub_text_color(theme.background());

    match variant {
        IconWithStatusVariant::Neutral { icon, icon_color } => render_neutral_circle(
            icon.to_panelui_icon(icon_color).finish(),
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
                PanelIcon::OzCloud
            } else {
                PanelIcon::Oz
            };
            // Cloud (ambient) runs use a black glyph on the light-purple background
            // for consistency with the web app; local runs keep the theme text color.
            let glyph_color = if is_ambient {
                PanelThemeFill::Solid(ColorU::black())
            } else {
                theme.main_text_color(theme.background())
            };
            // Panel: Use animation for running agents
            let circle = render_circle_with_animation(
                oz_glyph.to_panelui_icon(glyph_color).finish(),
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
            // 全彩分支额外要求「确实有品牌素材」：素材表唯一真源是 `CLIAgent::icon()` →
            // `Icon` 的 SVG 表（`panel_core/src/ui/icons.rs:338`）。两表漂移时旧代码会走到
            // `unreachable!()`——那是个由映射不同步引爆的 panic 面，现在退回单色圆底分支。
            if agent.uses_full_color_icon() && agent.icon().is_some() {
                let icon = render_full_color_cli_agent_icon(agent, total_size);
                // Panel: Add breathing animation for full color icons too
                let animated_icon = if animation_phase.is_some() {
                    let brand_color = agent
                        .brand_color()
                        .unwrap_or(ColorU::new(100, 100, 100, 255));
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
                        icon.to_panelui_icon(PanelThemeFill::Solid(icon_color))
                            .finish()
                    })
                    .unwrap_or_else(|| PanelIcon::Terminal.to_panelui_icon(sub_text).finish());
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
///
/// 素材路径经 `CLIAgent::icon()` → `Icon`（`From<Icon> for &'static str`，
/// `panel_core/src/ui/icons.rs:338`）解析，这里**不再自己写第二份文件名表**：
/// 旧写法把 `claude.svg` / `qoder.svg` / `trae.svg` 抄了一遍，和 `icons.rs` 的表是两份真相，
/// 且对表外 agent 直接 `unreachable!()`。
fn render_full_color_cli_agent_icon(agent: CLIAgent, total_size: f32) -> Box<dyn Element> {
    // 调用方已用 `agent.icon().is_some()` 把关；这层回落只为绝对不走 panic 分支。
    let icon = agent.icon().unwrap_or(PanelIcon::Terminal);
    let path: &'static str = icon.into();
    ConstrainedBox::new(Image::new(AssetSource::Bundled { path }, CacheOption::BySize).finish())
        .with_width(total_size)
        .with_height(total_size)
        .finish()
}

/// Builds the brand-circle container around `icon_element`. The circle's diameter is
/// `circle_size(total)` and the icon glyph is `icon_size(total)`, with the rest going
/// to symmetric padding around the glyph.
/// Panel: Render circle with optional animation phase (currently ignored - breathing glow removed from tabs)
fn render_circle_with_animation(
    icon_element: Box<dyn Element>,
    background: PanelThemeFill,
    total_size: f32,
    _animation_phase: Option<f32>,
) -> Box<dyn Element> {
    // Panel: Always use static rendering - breathing light is in the status bar, not on tabs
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

/// Builds the neutral circle: a full-`total_size` container with the glyph at
/// `NEUTRAL_GLYPH_RATIO * total_size`. Used for non-agent surfaces (plain terminal,
/// code, file tabs, etc.) which have no status overlay and therefore should fill the
/// requested bounding box rather than shrinking to `circle_size(total)`.
fn render_neutral_circle(
    icon_element: Box<dyn Element>,
    background: PanelThemeFill,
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
    theme: &PanelTheme,
    status_container_background: PanelThemeFill,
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
    theme: &PanelTheme,
) -> Box<dyn Element> {
    let cloud_diameter = cloud_icon_size(total_size);
    let cloud = ConstrainedBox::new(
        PanelIcon::CloudFilled
            .to_panelui_icon(theme.foreground())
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
                ConstrainedBox::new(icon.to_panelui_icon(PanelThemeFill::Solid(color)).finish())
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
    theme: &PanelTheme,
    status_container_background: PanelThemeFill,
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
    let badge_icon = ConstrainedBox::new(icon.to_panelui_icon(PanelThemeFill::Solid(color)).finish())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_is_active_only_for_attention_states() {
        assert!(!status_is_active(None));
        assert!(!status_is_active(Some(&ConversationStatus::Success)));
        assert!(!status_is_active(Some(&ConversationStatus::Cancelled)));
        assert!(status_is_active(Some(&ConversationStatus::InProgress)));
        assert!(status_is_active(Some(&ConversationStatus::Error)));
        assert!(status_is_active(Some(&ConversationStatus::Blocked {
            blocked_action: "rm".to_string()
        })));
    }
}
