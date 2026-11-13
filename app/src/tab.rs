use std::sync::Arc;
use std::time::Duration;

use cute_core::context_flag::ContextFlag;
use cute_core::ui::builder::UiBuilder;
use cute_core::ui::theme::color::internal_colors;
use cute_core::ui::theme::AnsiColors;
use cuteui::elements::marquee_text::{MarqueeTextElement, MarqueeTextStateHandle};
use cuteui::elements::{
    Align, Border, ChildAnchor, Clipped, ConstrainedBox, Container, CornerRadius,
    CrossAxisAlignment, DragAxis, Draggable, DraggableState, DropTarget, Element, Empty, Fill,
    Flex, Hoverable, MainAxisAlignment, MainAxisSize, MouseStateHandle, OffsetPositioning, Padding,
    ParentAnchor, ParentElement, ParentOffsetBounds, Point, PositionedElementAnchor,
    PositionedElementOffsetBounds, Radius, Rect, SavePosition, Shrinkable, SizeConstraintCondition,
    SizeConstraintSwitch, Stack, Text,
};
use cuteui::event::DispatchedEvent;
use cuteui::fonts::Weight;
use cuteui::text_layout::ClipConfig;
use cuteui::ui_components::components::{Coords, UiComponent, UiComponentStyles};
use cuteui::ui_components::text_input::TextInput;
use cuteui::{
    AfterLayoutContext, AppContext, EventContext, LayoutContext, PaintContext, SingletonEntity,
    SizeConstraint, ViewHandle,
};
use pathfinder_color::ColorU;
use pathfinder_geometry::vector::vec2f;
use pathfinder_geometry::vector::Vector2F;
use serde::{Deserialize, Serialize};
use settings::Setting as _;

use crate::ai::agent::conversation::ConversationStatus;
use crate::ai::conversation_status_ui::render_status_element;
use crate::appearance::Appearance;
/// Tab module contains structures related to Tabs (such as TabData or TabComponent) that simplify
/// the rendering and management of tabs in general.
use crate::editor::EditorView;
use crate::features::FeatureFlag;
use crate::launch_configs::launch_config::LaunchConfig;
use crate::menu::{MenuAction, MenuItem, MenuItemFields};
use crate::pane_group::{PaneGroup, PaneId};
use crate::shell_indicator::ShellIndicatorType;

use crate::ai::active_agent_views_model::ActiveAgentViewsModel;
use crate::ai::agent_conversations_model::AgentConversationsModel;
use crate::terminal::cli_agent_sessions::{CLIAgentSessionStatus, CLIAgentSessionsModel};
use crate::terminal::view::TerminalViewState;
use crate::themes::theme::{AnsiColorIdentifier, Fill as ThemeFill, VerticalGradient};
use crate::ui_components::agent_icon::terminal_view_agent_icon_variant;
use crate::ui_components::buttons::icon_button;
use crate::ui_components::color_dot::{render_color_dot, TAB_COLOR_OPTIONS};
use crate::ui_components::icon_with_status::render_icon_with_status_dimmed;
use crate::ui_components::icons::{Icon, ICON_DIMENSIONS};
use crate::util::color::{coloru_with_opacity, Opacity};
use crate::util::truncation::truncate_from_end;
use crate::window_settings::WindowSettings;
use crate::workspace::sync_inputs::SyncedInputState;
use crate::workspace::tab_group::TabGroupId;
use crate::workspace::tab_settings::{
    TabCloseButtonPosition, TabSettings, VerticalTabsDisplayGranularity,
};
use crate::workspace::{
    PaneViewLocator, TabBarDropTargetData, TabBarLocation, TabContextMenuAnchor, WorkspaceAction,
    TAB_BAR_HEIGHT,
};
use crate::BlocklistAIHistoryModel;

/// Agent 页签状态枚举
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentTabStatus {
    /// 运行中 - 显示转圈动画
    Working,
    /// 等待用户确认/授权
    Waiting,
    /// 已完成
    Done,
    /// 被阻塞
    Blocked,
    /// 失败
    Failed,
    /// 空闲/无状态
    Idle,
}

impl AgentTabStatus {
    /// 获取状态对应的 emoji 图标
    pub fn emoji(&self) -> &'static str {
        match self {
            Self::Working => "⚙️",
            Self::Waiting => "⏳",
            Self::Done => "✅",
            Self::Blocked => "🚫",
            Self::Failed => "❌",
            Self::Idle => "",
        }
    }

    /// 是否为活跃状态（需要显示转圈动画）
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Working)
    }
}

pub const TAB_BAR_BORDER_HEIGHT: f32 = 1.0;

/// Widest a horizontal tab is allowed to grow. The tab bar's overflow
/// calculation assumes this same value when deciding how many tabs fit, so the
/// two must stay in sync — keep it here as the single definition.
pub const MAX_TAB_WIDTH: f32 = 200.0;

/// Height of the rounded tab card itself (excluding the vertical margin that
/// separates it from the tab bar's top/bottom edges).
///
/// This must be set explicitly: `Flex` passes its own `constraint.min.y`
/// straight through to shrinkable children, and the tab bar is laid out with
/// `ConstrainedBox::with_height(TAB_BAR_HEIGHT)` (min == max), so without a
/// hard height here the card stretches to fill whatever the bar leaves over
/// after margins. Adjusting the card's padding has no effect on its outer
/// height for the same reason.
const TAB_HEIGHT: f32 = 22.0;
const TAB_INDICATOR_HEIGHT: f32 = 14.0;

/// True when the user has opted into vertical tabs and the feature flag is on.
/// Exposed so binding-description overrides in `workspace/mod.rs` and context-
/// menu builders here can share a single predicate.
pub fn uses_vertical_tabs(ctx: &AppContext) -> bool {
    FeatureFlag::VerticalTabs.is_enabled() && *TabSettings::as_ref(ctx).use_vertical_tabs
}

const TAB_CLOSE_BUTTON_OPACITY: Opacity = 60;
const TAB_CLOSE_BUTTON_WIDTH: f32 = 16.0;
const MAX_TOOLTIP_LENGTH: usize = 80;

const TAB_INDICATOR_SYNCED_COLOR: u32 = 0x4A93FFFF;

// Cute: Activity indicator constants.
// 注意：每次 repaint_after 都触发整窗 layout+paint（cuteui 无局部重绘），
// 多 agent 页签时 N 个动画 × 20fps 全量重排会卡死 UI（实测采样主线程
// 100% 耗在 build_scene 递归）。采用分级降频策略：
// - 窗口失焦：完全暂停动画（不调用 repaint_after）
// - 非活跃页签：500ms（2fps）装饰性动画
// - 活跃页签：不显示动画指示器（已有其他视觉反馈）
const INACTIVE_TAB_REPAINT_INTERVAL_MS: u64 = 500;
const ROLLING_DOT_COUNT: usize = 8; // More dots for smoother circle
const ROLLING_DOT_RADIUS: f32 = 0.5; // Very small dots: 1px diameter
const ROLLING_CIRCLE_RADIUS: f32 = 3.5; // Circle arrangement radius
const ROLLING_DOT_CYCLE_MS: f32 = 1000.0; // Slower rotation for smoother effect

fn rolling_dots_size() -> f32 {
    ROLLING_CIRCLE_RADIUS * 2.0 + ROLLING_DOT_RADIUS * 2.0 // Total: 8px
}

/// Cute: Multiple small dots that roll/cycle to indicate agent activity on inactive tabs.
/// Only animates when the agent is actively working.
pub(crate) struct RollingDotsElement {
    size: Option<Vector2F>,
    origin: Option<Point>,
    animation_start: std::time::Instant,
    is_active: bool,
}

impl RollingDotsElement {
    pub(crate) fn new(is_active: bool) -> Self {
        Self {
            size: None,
            origin: None,
            animation_start: std::time::Instant::now(),
            is_active,
        }
    }
}

impl Element for RollingDotsElement {
    fn layout(
        &mut self,
        _constraint: SizeConstraint,
        _ctx: &mut LayoutContext,
        _app: &AppContext,
    ) -> Vector2F {
        let size = vec2f(rolling_dots_size(), rolling_dots_size());
        self.size = Some(size);
        size
    }

    fn after_layout(&mut self, _ctx: &mut AfterLayoutContext, _app: &AppContext) {}

    fn paint(&mut self, origin: Vector2F, ctx: &mut PaintContext, app: &AppContext) {
        self.origin = Some(Point::from_vec2f(origin, ctx.scene.z_index()));

        // Only animate when agent is actively working AND window is focused.
        // When window is unfocused, pause all animations to save CPU.
        let window_focused = app.windows().app_is_active();
        if self.is_active && window_focused {
            ctx.repaint_after(Duration::from_millis(INACTIVE_TAB_REPAINT_INTERVAL_MS));
        }

        let elapsed = self.animation_start.elapsed();
        let phase = (elapsed.as_millis() as f32 % ROLLING_DOT_CYCLE_MS) / ROLLING_DOT_CYCLE_MS;

        // Center of the circle
        let center_x = origin.x() + rolling_dots_size() / 2.0;
        let center_y = origin.y() + rolling_dots_size() / 2.0;

        // Active dot position (the "head" of the comet)
        let active_pos = phase * ROLLING_DOT_COUNT as f32;

        // Arrange dots in a circle with gradient trail
        for i in 0..ROLLING_DOT_COUNT {
            // Calculate angle for this dot (evenly spaced around the circle)
            let angle = (i as f32 / ROLLING_DOT_COUNT as f32) * 2.0 * std::f32::consts::PI
                - std::f32::consts::FRAC_PI_2;

            // Calculate position on the circle
            let x = center_x + ROLLING_CIRCLE_RADIUS * angle.cos() - ROLLING_DOT_RADIUS;
            let y = center_y + ROLLING_CIRCLE_RADIUS * angle.sin() - ROLLING_DOT_RADIUS;

            // Calculate distance from active position for gradient fade
            let dist = (i as f32 - active_pos)
                .abs()
                .min(ROLLING_DOT_COUNT as f32 - (i as f32 - active_pos).abs());

            // Gradient opacity: head is bright, trail fades out
            let opacity = if self.is_active {
                match dist as usize {
                    0 => 1.0, // Head: full brightness
                    1 => 0.8, // Trail 1
                    2 => 0.6, // Trail 2
                    3 => 0.4, // Trail 3
                    4 => 0.2, // Trail 4
                    _ => 0.1, // Rest: very dim
                }
            } else {
                0.3 // Idle: all dots dim
            };
            let alpha = (opacity * 255.0) as u8;

            // Draw solid filled circle (dot)
            let dot_rect = pathfinder_geometry::rect::RectF::new(
                vec2f(x, y),
                vec2f(ROLLING_DOT_RADIUS * 2.0, ROLLING_DOT_RADIUS * 2.0),
            );

            ctx.scene
                .draw_rect_with_hit_recording(dot_rect)
                .with_background(Fill::Solid(ColorU::new(255, 255, 255, alpha)))
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(ROLLING_DOT_RADIUS)));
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

/// Cute: Render rolling dots to indicate agent activity on inactive tabs.
/// `is_active` controls whether the dots animate (agent working) or stay dim (agent idle).
pub(crate) fn render_agent_activity_indicator(is_active: bool) -> Box<dyn Element> {
    Container::new(RollingDotsElement::new(is_active).finish())
        .with_margin_right(4.)
        .finish()
}

// Width threshold (in px) below which we render an icon-only tab
const COMPACT_TAB_WIDTH_THRESHOLD: f32 = 42.0;
// Horizontal inset for the tab close button
const TAB_CLOSE_BUTTON_HORIZONTAL_INSET: f32 = 2.0;

/// Represents the user's manual tab-color selection state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectedTabColor {
    /// No manual override — fall back to the default directory color.
    #[default]
    Unset,
    /// User explicitly cleared the color (overrides any default).
    Cleared,
    /// User explicitly chose this color.
    Color(AnsiColorIdentifier),
}

impl SelectedTabColor {
    /// Resolves the effective tab color: manual selection takes priority,
    /// falling back to `default` when no override is set.
    pub(crate) fn resolve(
        self,
        default: Option<AnsiColorIdentifier>,
    ) -> Option<AnsiColorIdentifier> {
        match self {
            SelectedTabColor::Color(c) => Some(c),
            SelectedTabColor::Cleared => None,
            SelectedTabColor::Unset => default,
        }
    }
}

#[derive(Debug, Clone)]
pub enum NewSessionMenuItem {
    OpenLaunchConfig(LaunchConfig),
    OpenLaunchConfigDocs,
    CreateNewTabConfig,
    /// Creates a new tab group. Gated by `FeatureFlag::GroupedTabs`.
    CreateNewTabGroup,
}

#[derive(Clone, Copy)]
pub struct PaneNameMenuTarget {
    pub locator: PaneViewLocator,
    pub rename_label: &'static str,
    pub reset_label: &'static str,
}

/// TabData struct holds the state of the given tab. It includes the pane group and mouse states
/// used for closing the tab or tracking the mouse over the rendered tab.
/// It has to be "stored" by some View to persist its state.
///
/// TODO(vorporeal): Probably want to split this into TabData and "RenderableTabData",
/// where the latter is more of a view model and holds the state handles.
#[derive(Clone)]
pub struct TabData {
    pub pane_group: ViewHandle<PaneGroup>,
    pub tab_mouse_state: MouseStateHandle,
    pub close_mouse_state: MouseStateHandle,
    pub tooltip_mouse_state: MouseStateHandle,
    pub draggable_state: DraggableState,
    /// Color derived from the directory→color mapping (set automatically).
    pub default_directory_color: Option<AnsiColorIdentifier>,
    /// Color chosen manually by the user (e.g. right-click menu).
    pub selected_color: SelectedTabColor,
    pub indicator_hover_state: MouseStateHandle,
    /// Cute: 页签标题跑马灯状态（hover 时滚动展示全文）。
    pub marquee_state: MarqueeTextStateHandle,
    // Used by a later drag-tab branch to distinguish tabs that have moved into detached windows.
    pub detached: bool,
    /// Tab group this tab belongs to, if any
    pub group_id: Option<TabGroupId>,
}

const TAB_COLOR_ICON_PATH: &str = "bundled/svg/ellipse.svg";
const TAB_NO_COLOR_ICON_PATH: &str = "bundled/svg/no_color_ellipse.svg";

impl TabData {
    pub fn new(pane_group: ViewHandle<PaneGroup>) -> Self {
        Self {
            pane_group,
            tab_mouse_state: Default::default(),
            close_mouse_state: Default::default(),
            tooltip_mouse_state: Default::default(),
            draggable_state: Default::default(),
            default_directory_color: None,
            selected_color: SelectedTabColor::Unset,
            indicator_hover_state: Default::default(),
            marquee_state: MarqueeTextStateHandle::new(),
            detached: false,
            group_id: None,
        }
    }

    /// The resolved tab color: manual selection takes priority over directory default.
    pub fn color(&self) -> Option<AnsiColorIdentifier> {
        self.selected_color.resolve(self.default_directory_color)
    }

    /// Returns the menu items for the context menu on right mouse click.
    pub fn menu_items(
        &self,
        index: usize,
        tabs_len: usize,
        ctx: &AppContext,
    ) -> Vec<MenuItem<WorkspaceAction>> {
        self.menu_items_with_pane_name_target(index, tabs_len, None, ctx)
    }

    pub fn menu_items_with_pane_name_target(
        &self,
        index: usize,
        tabs_len: usize,
        pane_name_target: Option<PaneNameMenuTarget>,
        ctx: &AppContext,
    ) -> Vec<MenuItem<WorkspaceAction>> {
        let appearance = Appearance::as_ref(ctx);
        let terminal_colors = appearance.theme().terminal_colors().normal;
        let mut menu_items = vec![];

        for section_items in [
            Self::tab_group_menu_items(),
            self.session_sharing_menu_items(index, ctx),
            self.copy_metadata_menu_items(pane_name_target, ctx),
            self.modify_tab_menu_items(index, tabs_len, pane_name_target, ctx),
            self.close_tab_menu_items(index, tabs_len, ctx),
            Self::save_config_menu_items(index),
            self.color_option_menu_items(index, terminal_colors),
        ] {
            if menu_items
                .last()
                .is_some_and(|item| !matches!(item, MenuItem::Separator))
            {
                menu_items.push(MenuItem::Separator);
            }
            menu_items.extend(section_items);
        }
        menu_items
    }

    fn session_sharing_menu_items(
        &self,
        index: usize,
        ctx: &AppContext,
    ) -> Vec<MenuItem<WorkspaceAction>> {
        let mut menu_items = vec![];

        // Add "Copy link" option if the focused session in this tab is being shared or viewed
        let is_shared_or_viewed = self
            .pane_group
            .as_ref(ctx)
            .focused_session_view(ctx)
            .map(|view| {
                view.as_ref(ctx)
                    .model
                    .lock()
                    .shared_session_status()
                    .is_sharer_or_viewer()
            })
            .unwrap_or(false);

        if is_shared_or_viewed {
            menu_items.push(
                MenuItemFields::new("Copy link")
                    .with_on_select_action(WorkspaceAction::CopySharedSessionLinkFromTab {
                        tab_index: index,
                    })
                    .into_item(),
            );
        }

        menu_items
    }

    fn copyable_pane_title(
        pane_group: &PaneGroup,
        pane_id: PaneId,
        ctx: &AppContext,
    ) -> Option<String> {
        pane_group.pane_by_id(pane_id).and_then(|pane| {
            let configuration = pane.pane_configuration();
            let configuration = configuration.as_ref(ctx);
            let title = configuration
                .custom_vertical_tabs_title()
                .unwrap_or_else(|| configuration.title());
            Self::copyable_metadata_value(Some(title.to_string()))
        })
    }

    fn copy_metadata_menu_items(
        &self,
        pane_name_target: Option<PaneNameMenuTarget>,
        ctx: &AppContext,
    ) -> Vec<MenuItem<WorkspaceAction>> {
        let pane_group = self.pane_group.as_ref(ctx);
        let mut menu_items = vec![];
        let tab_title = Self::copyable_metadata_value(Some(pane_group.display_title(ctx)));
        if !uses_vertical_tabs(ctx) {
            Self::push_copy_metadata_menu_item(&mut menu_items, "Copy tab title", tab_title);
            return menu_items;
        }

        let vertical_tabs_display_granularity = *TabSettings::as_ref(ctx)
            .vertical_tabs_display_granularity
            .value();
        let (title_label, title, terminal_view) = if matches!(
            vertical_tabs_display_granularity,
            VerticalTabsDisplayGranularity::Panes
        ) {
            let pane_id = pane_name_target
                .filter(|target| self.pane_group.id() == target.locator.pane_group_id)
                .and_then(|target| {
                    pane_group
                        .pane_by_id(target.locator.pane_id)
                        .map(|_| target.locator.pane_id)
                })
                .unwrap_or_else(|| pane_group.focused_pane_id(ctx));
            (
                "Copy pane title",
                Self::copyable_pane_title(pane_group, pane_id, ctx),
                pane_group.terminal_view_from_pane_id(pane_id, ctx),
            )
        } else {
            let terminal_view = pane_name_target
                .filter(|target| self.pane_group.id() == target.locator.pane_group_id)
                .and_then(|target| {
                    pane_group.terminal_view_from_pane_id(target.locator.pane_id, ctx)
                })
                .or_else(|| pane_group.focused_session_view(ctx));
            ("Copy tab title", tab_title, terminal_view)
        };

        if let Some(terminal_view) = terminal_view {
            let terminal_view = terminal_view.as_ref(ctx);
            Self::push_copy_metadata_menu_item(
                &mut menu_items,
                "Copy branch",
                Self::copyable_metadata_value(terminal_view.current_git_branch(ctx)),
            );
            Self::push_copy_metadata_menu_item(&mut menu_items, title_label, title);
            Self::push_copy_metadata_menu_item(
                &mut menu_items,
                "Copy working directory",
                Self::copyable_metadata_value(
                    terminal_view
                        .pwd()
                        .or_else(|| terminal_view.display_working_directory(ctx)),
                ),
            );
            Self::push_copy_metadata_menu_item(
                &mut menu_items,
                "Copy pull request link",
                Self::copyable_metadata_value(terminal_view.current_pull_request_url(ctx)),
            );
        } else {
            Self::push_copy_metadata_menu_item(&mut menu_items, title_label, title);
        }

        menu_items
    }

    fn push_copy_metadata_menu_item(
        menu_items: &mut Vec<MenuItem<WorkspaceAction>>,
        label: &'static str,
        value: Option<String>,
    ) {
        if let Some(value) = value {
            menu_items.push(
                MenuItemFields::new(label)
                    .with_on_select_action(WorkspaceAction::CopyTextToClipboard(value))
                    .into_item(),
            );
        }
    }

    fn copyable_metadata_value(value: Option<String>) -> Option<String> {
        value.filter(|value| !value.trim().is_empty())
    }

    fn modify_tab_menu_items(
        &self,
        index: usize,
        tabs_len: usize,
        pane_name_target: Option<PaneNameMenuTarget>,
        ctx: &AppContext,
    ) -> Vec<MenuItem<WorkspaceAction>> {
        let mut menu_items = vec![];
        let uses_vertical_tabs = uses_vertical_tabs(ctx);

        // TODO add option to show the keybinding once we figure out a nice API to retrieve
        // the actual keybinding (based on the user's preferences etc.)
        menu_items.append(&mut vec![MenuItemFields::new("Rename tab")
            .with_on_select_action(WorkspaceAction::RenameTab(index))
            .into_item()]);
        // Group together with rename option (note, resetting doesn't make
        // sense unless you're able to rename a tab).
        let title = self.pane_group.as_ref(ctx).custom_title(ctx);
        if title.is_some() {
            menu_items.push(
                MenuItemFields::new("Reset tab name")
                    .with_on_select_action(WorkspaceAction::ResetTabName(index))
                    .into_item(),
            );
        }
        if let Some(pane_name_target) = pane_name_target {
            menu_items.extend(self.pane_name_menu_items(pane_name_target, ctx));
        }
        // Don't show options that aren't relevant (moving end tabs, closing
        // other tabs when you don't have any others to close)
        let not_last_tab = index != tabs_len - 1;
        if not_last_tab {
            menu_items.push(
                MenuItemFields::new(if uses_vertical_tabs {
                    "Move Tab Down"
                } else {
                    "Move Tab Right"
                })
                .with_on_select_action(WorkspaceAction::MoveTabRight(index))
                .into_item(),
            );
        }
        if index != 0 {
            menu_items.push(
                MenuItemFields::new(if uses_vertical_tabs {
                    "Move Tab Up"
                } else {
                    "Move Tab Left"
                })
                .with_on_select_action(WorkspaceAction::MoveTabLeft(index))
                .into_item(),
            );
        }
        menu_items
    }

    fn pane_name_menu_items(
        &self,
        target: PaneNameMenuTarget,
        ctx: &AppContext,
    ) -> Vec<MenuItem<WorkspaceAction>> {
        let pane_group = self.pane_group.as_ref(ctx);
        if self.pane_group.id() != target.locator.pane_group_id {
            return vec![];
        }
        let Some(pane) = pane_group.pane_by_id(target.locator.pane_id) else {
            return vec![];
        };
        let configuration = pane.pane_configuration();
        let has_custom_name = configuration
            .as_ref(ctx)
            .custom_vertical_tabs_title()
            .is_some();

        let mut menu_items = vec![MenuItemFields::new(target.rename_label)
            .with_on_select_action(WorkspaceAction::RenamePane(target.locator))
            .into_item()];
        if has_custom_name {
            menu_items.push(
                MenuItemFields::new(target.reset_label)
                    .with_on_select_action(WorkspaceAction::ResetPaneName(target.locator))
                    .into_item(),
            );
        }
        menu_items
    }

    fn close_tab_menu_items(
        &self,
        index: usize,
        tabs_len: usize,
        ctx: &AppContext,
    ) -> Vec<MenuItem<WorkspaceAction>> {
        let mut menu_items = vec![];
        let uses_vertical_tabs = uses_vertical_tabs(ctx);

        if ContextFlag::CloseWindow.is_enabled() || tabs_len != 1 {
            menu_items.push(
                MenuItemFields::new("Close tab")
                    .with_on_select_action(WorkspaceAction::CloseTab(index))
                    .into_item(),
            );
        }
        if tabs_len > 1 {
            menu_items.push(
                MenuItemFields::new("Close other tabs")
                    .with_on_select_action(WorkspaceAction::CloseOtherTabs(index))
                    .into_item(),
            );
        }
        let not_last_tab = index != tabs_len - 1;
        if not_last_tab {
            menu_items.push(
                MenuItemFields::new(if uses_vertical_tabs {
                    "Close Tabs Below"
                } else {
                    "Close Tabs to the Right"
                })
                .with_on_select_action(WorkspaceAction::CloseTabsRight(index))
                .into_item(),
            );
        }
        menu_items
    }

    fn save_config_menu_items(index: usize) -> Vec<MenuItem<WorkspaceAction>> {
        if !FeatureFlag::TabConfigs.is_enabled() {
            return vec![];
        }
        vec![MenuItemFields::new("Save as new config")
            .with_on_select_action(WorkspaceAction::SaveCurrentTabAsNewConfig(index))
            .into_item()]
    }

    /// Returns the tab-group related entries, TODO(johnturcoo) add group actions.
    fn tab_group_menu_items() -> Vec<MenuItem<WorkspaceAction>> {
        if !FeatureFlag::GroupedTabs.is_enabled() {
            return vec![];
        }
        vec![
            MenuItemFields::new("New group with tab").into_item(),
            MenuItemFields::new_submenu("Move to group").into_item(),
        ]
    }

    fn color_option_menu_items(
        &self,
        index: usize,
        terminal_colors: AnsiColors,
    ) -> Vec<MenuItem<WorkspaceAction>> {
        if FeatureFlag::DirectoryTabColors.is_enabled() {
            self.dot_color_option_menu_items(index, terminal_colors)
        } else {
            self.legacy_color_option_menu_items(index, terminal_colors)
        }
    }

    /// New dot-based color picker: color options only (no "no-color" option).
    /// Rendered as a single custom menu item with individually clickable dots.
    fn dot_color_option_menu_items(
        &self,
        index: usize,
        terminal_colors: AnsiColors,
    ) -> Vec<MenuItem<WorkspaceAction>> {
        let effective_color = self.color();
        let mouse_states: Vec<MouseStateHandle> = (0..TAB_COLOR_OPTIONS.len())
            .map(|_| MouseStateHandle::default())
            .collect();

        vec![MenuItem::Item(
            MenuItemFields::new_with_custom_label(
                Arc::new(move |_is_selected, _is_hovered, appearance, _app| {
                    let theme = appearance.theme();
                    let ring_color: ColorU = theme.accent().into();

                    let mut row = Flex::row()
                        .with_main_axis_alignment(MainAxisAlignment::SpaceEvenly)
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_main_axis_size(MainAxisSize::Max);

                    for (ansi_id, mouse_state) in TAB_COLOR_OPTIONS
                        .iter()
                        .copied()
                        .zip(mouse_states.iter().cloned())
                    {
                        let is_selected = effective_color == Some(ansi_id);
                        let dot_color: ColorU = ansi_id.to_ansi_color(&terminal_colors).into();
                        let tooltip = ansi_id.to_string();

                        let dot = render_color_dot(
                            mouse_state,
                            dot_color,
                            is_selected,
                            ring_color,
                            false, // Cute: No "no-color" option
                            theme.foreground(),
                            tooltip,
                            appearance,
                        )
                        .on_click(move |ctx, _, _| {
                            ctx.dispatch_typed_action(WorkspaceAction::ToggleTabColor {
                                color: ansi_id,
                                tab_index: index,
                            });
                            ctx.dispatch_typed_action(MenuAction::Close(true));
                        });

                        row.add_child(dot.finish());
                    }

                    row.finish()
                }),
                None,
            )
            .no_highlight_on_hover()
            .with_no_interaction_on_hover(),
        )]
    }

    /// Legacy icon-based color picker with toggle behavior.
    fn legacy_color_option_menu_items(
        &self,
        index: usize,
        terminal_colors: AnsiColors,
    ) -> Vec<MenuItem<WorkspaceAction>> {
        vec![MenuItem::ItemsRow {
            items: TAB_COLOR_OPTIONS
                .iter()
                .map(|color_option| {
                    let color = color_option.to_ansi_color(&terminal_colors);
                    MenuItemFields::new_with_icon(
                        if self.color() == Some(*color_option) {
                            TAB_NO_COLOR_ICON_PATH
                        } else {
                            TAB_COLOR_ICON_PATH
                        },
                        color.into(),
                        color_option.to_string(),
                    )
                    .no_highlight_on_hover()
                    .with_on_select_action(WorkspaceAction::ToggleTabColor {
                        color: *color_option,
                        tab_index: index,
                    })
                })
                .collect(),
        }]
    }
}

/// Stores the state of the tab bar—info related to the entire list of tabs rather than any one
/// specific tab. Passed to the tab component so it can determine how to render.
#[derive(Clone, Copy)]
pub struct TabBarState {
    pub tab_count: usize,
    pub active_tab_index: Option<usize>,
    pub is_any_tab_renaming: bool,
    pub is_any_tab_dragging: bool,
    pub hover_fixed_width: Option<f32>,
}

/// Possible states of the tab indicator.
#[derive(Clone)]
enum Indicator {
    None,
    UnsavedChanges,
    /// This pane's inputs are being synced.
    Synced,
    Error,
    /// One of the panes in this tab is maximized.
    Maximized,
    /// We should show a shell indicator for the tab.
    Shell(ShellIndicatorType),
    #[allow(dead_code)]
    Agent {
        conversation_status: Option<ConversationStatus>,
    },
    AmbientAgent,
    /// Cute: Agent is active - show agent icon with status
    AgentActive,
}

impl From<TerminalViewState> for Indicator {
    fn from(value: TerminalViewState) -> Self {
        match value {
            TerminalViewState::Errored => Indicator::Error,
            TerminalViewState::LongRunning => Indicator::None,
            TerminalViewState::Normal => Indicator::None,
        }
    }
}

/// TabComponent is a custom UiComponent responsible for rendering a single tab in the tab bar. It
/// relies on the TabData, and requires the editor (for the tab name editing). Note that since it's
/// a UiComponent its state is not persisted between the renders.
pub struct TabComponent<'a> {
    tab: TabData,
    tab_bar: TabBarState,
    editor: ViewHandle<EditorView>,
    title: String,
    has_custom_title: bool,
    tab_index: usize,
    styles: TabStyles,
    ui_builder: UiBuilder,
    indicator: Indicator,
    close_button_position: TabCloseButtonPosition,
    appearance: &'a Appearance,
    tooltip_message: Option<String>,
    tooltip_directory: Option<String>,
    tooltip_git_branch: Option<String>,
    is_drag_target: bool,
    background_opacity: u8,
    /// Set to `true` when this `TabComponent` is being rendered inside the
    /// floating chip overlay used during a cross-window tab drag. In that
    /// mode `build()` skips the outer `SavePosition`, `Draggable`, and
    /// `DropTarget` wrappers so the chip:
    ///   * does not write to `tab_position_id(tab_index)` in the target
    ///     window's position cache (which would corrupt
    ///     `tab_insertion_index_for_cursor` and cause the empty-slot
    ///     flicker), and
    ///   * does not act as its own draggable / drop target.
    for_drag_ghost: bool,
    /// Cute: AppContext reference for agent icon rendering
    ctx: &'a AppContext,
}

/// Structure that holds TabComponent styles.
struct TabStyles {
    background: Option<ThemeFill>,
    error_color: ColorU,
    #[allow(dead_code)]
    sharing_color: ColorU,
    synced_input_indicator_color: ColorU,

    /// Default styles of the TabComponent
    default: UiComponentStyles,
    /// On top of the default styles, active contains extra styling for when the tab is active
    active: UiComponentStyles,
}

impl TabStyles {
    /// Merging tab styles (note that we apply it only to default styles for now).
    fn merge(self, style: UiComponentStyles) -> Self {
        Self {
            default: self.default.merge(style),
            ..self
        }
    }

    /// Returns the default styling (based on the current settings and ui builder, hence not
    /// implementing Default trait).
    fn default(appearance: &Appearance, tab_color: Option<AnsiColorIdentifier>) -> TabStyles {
        let theme = appearance.theme();
        let active_tab_bar_color: Option<ThemeFill> =
            tab_color.map(|color| color.to_ansi_color(&theme.terminal_colors().normal).into());
        let error_color = theme.ui_error_color();
        let sharing_color = ColorU::default();
        let background = active_tab_bar_color.map(|color| {
            ThemeFill::VerticalGradient(VerticalGradient::new(
                theme.background().into(),
                color.into(),
            ))
        });
        TabStyles {
            background,
            error_color,
            sharing_color,
            synced_input_indicator_color: ColorU::from_u32(TAB_INDICATOR_SYNCED_COLOR),
            default: UiComponentStyles::default()
                .set_font_color(theme.nonactive_ui_text_color().into())
                .set_font_family_id(appearance.ui_builder().ui_font_family())
                .set_font_size(appearance.ui_builder().ui_font_size()),
            active: UiComponentStyles::default()
                .set_font_color(theme.active_ui_text_color().into())
                .set_font_weight(Weight::Medium)
                .set_border_color(theme.accent().into()),
        }
    }
}

impl<'a> TabComponent<'a> {
    pub fn new(
        tab_index: usize,
        tab_bar: TabBarState,
        tab: &TabData,
        editor: ViewHandle<EditorView>,
        close_button_position: TabCloseButtonPosition,
        is_drag_target: bool,
        ctx: &'a AppContext,
    ) -> Self {
        let appearance = Appearance::as_ref(ctx);
        let title = tab.pane_group.as_ref(ctx).display_title(ctx);

        let active_pane_is_ambient_agent_session = tab
            .pane_group
            .as_ref(ctx)
            .active_session_view(ctx)
            .map(|view| {
                let view = view.as_ref(ctx);
                view.is_ambient_agent_session(ctx) || {
                    let model = view.model.lock();
                    model.is_shared_ambient_agent_session()
                        || matches!(
                            model.conversation_transcript_viewer_status(),
                            Some(
                                crate::terminal::model::terminal_model::ConversationTranscriptViewerStatus::ViewingAmbientConversation(_)
                            )
                        )
                }
            })
            .unwrap_or(false);
        let active_pane_has_unsaved_code_changes = tab
            .pane_group
            .as_ref(ctx)
            .has_active_code_pane_with_unsaved_changes(ctx);
        let _is_being_shared = tab
            .pane_group
            .as_ref(ctx)
            .is_terminal_pane_being_shared(ctx);
        let should_show_indicators = *TabSettings::as_ref(ctx).show_indicators.value();
        let are_inputs_synced = SyncedInputState::as_ref(ctx)
            .should_sync_this_pane_group(tab.pane_group.id(), tab.pane_group.window_id(ctx));

        let pane_state_indicator: Indicator = tab
            .pane_group
            .as_ref(ctx)
            .most_recent_pane_state(ctx)
            .into();
        let has_active_pane_state_indicator = !(matches!(pane_state_indicator, Indicator::None));
        let is_maximized = tab.pane_group.as_ref(ctx).is_focused_pane_maximized(ctx);
        let shell_indicator_type = tab.pane_group.as_ref(ctx).focused_shell_indicator_type(ctx);

        // Cute: Agent indicator always shows, regardless of should_show_indicators setting
        let indicator = if active_pane_is_ambient_agent_session {
            Indicator::AmbientAgent
        } else if let Some(agent) = Self::agent_indicator(tab, ctx) {
            agent
        } else if active_pane_has_unsaved_code_changes {
            Indicator::UnsavedChanges
        // Cute: CreatingSharedSessions feature removed
        // } else if FeatureFlag::CreatingSharedSessions.is_enabled() && is_being_shared {
        //     Indicator::Shared
        } else if !should_show_indicators {
            Indicator::None
        } else if are_inputs_synced {
            Indicator::Synced
        } else if let Some(shell_indicator_type) = shell_indicator_type {
            Indicator::Shell(shell_indicator_type)
        } else if has_active_pane_state_indicator {
            pane_state_indicator
        } else if is_maximized {
            Indicator::Maximized
        } else {
            Indicator::None
        };

        let tooltip_message = Self::get_tooltip_message(&indicator, tab, ctx);
        let tooltip_directory = Self::get_tooltip_directory(&indicator, tab, ctx);
        let tooltip_git_branch = Self::get_tooltip_git_branch(&indicator, tab, ctx);
        let window_id = tab.pane_group.window_id(ctx);
        let background_opacity = WindowSettings::as_ref(ctx)
            .background_opacity
            .effective_opacity(window_id, ctx)
            .clamp(20, 100);
        Self {
            tab: tab.clone(),
            tab_bar,
            editor,
            title,
            has_custom_title: tab.pane_group.as_ref(ctx).custom_title(ctx).is_some(),
            tab_index,
            styles: TabStyles::default(appearance, tab.color()),
            ui_builder: appearance.ui_builder().clone(),
            indicator,
            close_button_position,
            appearance,
            tooltip_message,
            tooltip_directory,
            tooltip_git_branch,
            is_drag_target,
            background_opacity,
            for_drag_ghost: false,
            ctx,
        }
    }

    /// Marks this tab as being rendered inside the floating chip used by the
    /// cross-window tab drag overlay. See [`TabComponent::for_drag_ghost`].
    pub fn for_drag_ghost(mut self) -> Self {
        self.for_drag_ghost = true;
        self
    }

    /// Returns the agent indicator for the focused session's active conversation,
    /// or `None` if there is no non-empty, non-passive conversation to display.
    /// When a shell command is long-running the status is overridden to
    /// `InProgress`, matching vertical-tab behavior.
    fn agent_indicator(tab: &TabData, app: &AppContext) -> Option<Indicator> {
        // Cute: Check all terminal panes in the tab, not just the focused one
        // This ensures agent indicator shows even when the tab is not active
        let pane_group = tab.pane_group.as_ref(app);

        // First check focused session (most common case, fast path)
        if let Some(terminal_view) = pane_group.focused_session_view(app) {
            let terminal_view_ref = terminal_view.as_ref(app);
            if terminal_view_agent_icon_variant(terminal_view_ref, app).is_some() {
                log::debug!("Cute: agent_indicator - found agent in focused session");
                return Some(Indicator::AgentActive);
            }
        }

        // Check all other terminal panes in the tab
        for pane_id in pane_group.terminal_pane_ids() {
            if let Some(terminal_view) = pane_group.terminal_view_from_pane_id(pane_id, app) {
                let terminal_view_ref = terminal_view.as_ref(app);
                if terminal_view_agent_icon_variant(terminal_view_ref, app).is_some() {
                    log::debug!("Cute: agent_indicator - found agent in pane {:?}", pane_id);
                    return Some(Indicator::AgentActive);
                }
            }
        }

        log::debug!("Cute: agent_indicator - no agent found in any pane");
        None
    }

    /// Determine if this tab is the active tab.
    fn is_active_tab(&self) -> bool {
        Some(self.tab_index) == self.tab_bar.active_tab_index
    }

    /// Determine if this tab is currently being renamed.
    ///
    /// Note: Only the active tab can be renamed, part of the rename logic activates the tab before
    /// starting the rename.
    fn is_tab_being_renamed(&self) -> bool {
        self.tab_bar.is_any_tab_renaming && self.is_active_tab()
    }

    /// Determine if this tab is being dragged
    fn is_tab_dragging(&self) -> bool {
        self.tab.draggable_state.is_dragging()
    }

    /// Whether the tab title comes from an agent conversation rather than the
    /// terminal (e.g. shell path). Derived from the already-computed indicator
    /// so the text-clipping direction matches the title content.
    fn has_ai_conversation_title(&self) -> bool {
        Self::is_agent_task_indicator(&self.indicator)
    }

    /// Get the tooltip message for tabs - handles both agent tasks and regular tab titles
    fn get_tooltip_message(
        indicator: &Indicator,
        tab: &TabData,
        ctx: &AppContext,
    ) -> Option<String> {
        // First, try to show the current window's focused agent conversation title.
        // This gives users a quick way to see which agent session is active in the window.
        if let Some(window_title) = Self::get_window_agent_conversation_title(tab, ctx) {
            return Some(window_title);
        }

        // Fall back to the tab's own agent task tooltip if it's an agent indicator
        if Self::is_agent_task_indicator(indicator) {
            return Self::get_agent_task_tooltip_message(tab, ctx);
        }

        // If we're not showing the conversation title in the tooltip,
        // use the original title from the terminal model.
        let original_title = tab
            .pane_group
            .as_ref(ctx)
            .original_title(ctx)
            .unwrap_or_default();

        let original_title_trimmed = original_title.trim();
        if !original_title_trimmed.is_empty() {
            return Some(original_title_trimmed.to_string());
        }

        None
    }

    /// Get the task description for the tooltip if this is an agent task
    /// and the tooltip content would be different from what's displayed in the tab
    fn get_agent_task_tooltip_message(tab: &TabData, ctx: &AppContext) -> Option<String> {
        let terminal_view_id = tab
            .pane_group
            .as_ref(ctx)
            .focused_session_view(ctx)
            .map(|view| view.id())?;
        let ai_history_model = BlocklistAIHistoryModel::as_ref(ctx);
        let conversation = ai_history_model.active_conversation(terminal_view_id)?;

        // Don't show tooltip for passive conversations
        if conversation.is_entirely_passive() {
            return None;
        }

        let conversation_title = conversation.title()?;
        let trimmed_title = conversation_title.trim().to_owned();

        // Truncate tooltip to prevent rendering issues
        let truncated_name = truncate_from_end(&trimmed_title, MAX_TOOLTIP_LENGTH);

        Some(truncated_name)
    }

    /// Get the current window's focused agent conversation title.
    /// This is used to show the window-level agent session name in tab tooltips.
    fn get_window_agent_conversation_title(tab: &TabData, ctx: &AppContext) -> Option<String> {
        let window_id = tab.pane_group.window_id(ctx);
        let focused_conversation =
            ActiveAgentViewsModel::as_ref(ctx).get_focused_conversation(window_id)?;

        // Convert ConversationOrTaskId to AgentConversationEntryId
        let entry_id = focused_conversation.into();

        // Get the entry and extract the title
        let entry = AgentConversationsModel::as_ref(ctx).get_entry_by_id(&entry_id, ctx)?;

        let title = entry.display.title.trim().to_owned();
        if title.is_empty() {
            return None;
        }

        // Truncate to prevent rendering issues
        Some(truncate_from_end(&title, MAX_TOOLTIP_LENGTH))
    }

    /// Check if the given indicator is an agent task indicator
    fn is_agent_task_indicator(indicator: &Indicator) -> bool {
        matches!(
            indicator,
            Indicator::Agent { .. } | Indicator::AmbientAgent | Indicator::AgentActive
        )
    }

    /// Get the current working directory for the tooltip if this is an agent task
    fn get_tooltip_directory(
        indicator: &Indicator,
        tab: &TabData,
        ctx: &AppContext,
    ) -> Option<String> {
        if !Self::is_agent_task_indicator(indicator) {
            return None;
        }

        tab.pane_group
            .as_ref(ctx)
            .focused_session_view(ctx)
            .and_then(|view| {
                view.as_ref(ctx)
                    .model
                    .lock()
                    .block_list()
                    .active_block()
                    .metadata()
                    .current_working_directory()
                    .map(|s| s.to_string())
            })
    }

    /// Get the git branch for the tooltip if this is an agent task
    fn get_tooltip_git_branch(
        indicator: &Indicator,
        tab: &TabData,
        ctx: &AppContext,
    ) -> Option<String> {
        if !Self::is_agent_task_indicator(indicator) {
            return None;
        }

        tab.pane_group
            .as_ref(ctx)
            .focused_session_view(ctx)
            .and_then(|view| {
                view.as_ref(ctx)
                    .model
                    .lock()
                    .block_list()
                    .active_block()
                    .git_branch()
                    .cloned()
            })
    }

    /// Generate the SavePosition ID for the tab text content
    fn tab_text_position_id(&self) -> String {
        format!("tab_text_{}", self.tab_index)
    }

    fn render_tab_content(&self) -> Box<dyn Element> {
        let styles = if self.is_active_tab() {
            self.styles.default.merge(self.styles.active)
        } else {
            self.styles.default
        };
        let font_style = styles.font_properties();
        let font_color = styles.font_color.expect("Font color is set");

        if self.is_tab_being_renamed() {
            Align::new(
                TextInput::new(
                    self.editor.clone(),
                    UiComponentStyles::default()
                        .set_background(Fill::None)
                        .set_border_radius(CornerRadius::with_all(Radius::Pixels(0.)))
                        .set_border_width(0.),
                )
                .with_style(UiComponentStyles {
                    margin: Some(Coords::default().top(
                        if FeatureFlag::NewTabStyling.is_enabled() {
                            // With the larger tabs in the new ui, we need to give the editor some extra top margin
                            // to make it appear centered
                            8.
                        } else {
                            3.
                        },
                    )),
                    ..Default::default()
                })
                .build()
                .finish(),
            )
            .finish()
        } else {
            // Cute: 标题超宽时 hover 触发跑马灯滚动展示全文，不 hover 保持截断。
            let font_family = self
                .styles
                .default
                .font_family_id
                .expect("Font family defined");
            let font_size = self.styles.default.font_size.expect("Font size defined");
            if self.should_clip_text_start() {
                // 前缀截断（如目录路径）语义与跑马灯不匹配，保持原样
                Text::new_inline(self.title.clone(), font_family, font_size)
                    .with_clip(ClipConfig::start())
                    .with_style(font_style)
                    .with_color(font_color)
                    .finish()
            } else {
                let marquee = MarqueeTextElement::new(
                    self.title.clone(),
                    font_family,
                    font_size,
                    font_color,
                    self.tab.tab_mouse_state.clone(),
                    self.tab.marquee_state.clone(),
                )
                .with_properties(font_style);
                Box::new(marquee)
            }
        }
    }

    fn render_close_tab_button(
        &self,
        background: Option<Fill>,
        is_hovered: bool,
    ) -> Box<dyn Element> {
        let should_render = {
            let is_last_tab = self.tab_bar.tab_count == 1;
            ContextFlag::CloseWindow.is_enabled() || !is_last_tab
        };
        let button = if is_hovered && should_render {
            let tab_index = self.tab_index;
            let close_mouse_state = self.tab.close_mouse_state.clone();
            let position_id = tab_position_id(tab_index);
            let is_last_tab = tab_index == self.tab_bar.tab_count - 1;

            let default_background = background.unwrap_or_else(|| {
                Fill::Solid(coloru_with_opacity(
                    self.appearance.theme().surface_3().into(),
                    TAB_CLOSE_BUTTON_OPACITY,
                ))
            });

            // Create 100% opacity background for hover state
            let hover_background = if let Some(custom_background) = self.styles.background {
                match custom_background {
                    ThemeFill::Solid(color) => Fill::Solid(color),
                    ThemeFill::VerticalGradient(gradient) => {
                        Fill::Solid(gradient.get_most_opaque())
                    }
                    ThemeFill::HorizontalGradient(gradient) => {
                        Fill::Solid(gradient.get_most_opaque())
                    }
                }
            } else {
                Fill::Solid(self.appearance.theme().surface_3().into())
            };

            let default_styles = UiComponentStyles {
                background: Some(default_background),
                border_radius: Some(CornerRadius::with_all(Radius::Pixels(4.0))),
                ..UiComponentStyles::default()
            };

            let hover_styles = UiComponentStyles {
                background: Some(hover_background),
                ..default_styles
            };

            icon_button(self.appearance, Icon::X, false, close_mouse_state)
                .with_style(default_styles)
                .with_active_styles(hover_styles)
                .with_hovered_styles(hover_styles)
                .build()
                .on_hover(move |is_hover, ctx, _, _| {
                    if is_hover {
                        // When hover starts, dispatch action with current width
                        if let Some(rect) = ctx.element_position_by_id(&position_id) {
                            ctx.dispatch_typed_action(WorkspaceAction::TabHoverWidthStart {
                                width: rect.width(),
                            });
                        }
                    } else {
                        // When hover ends, dispatch action to clear stored width
                        ctx.dispatch_typed_action(WorkspaceAction::TabHoverWidthEnd);
                    }
                })
                .on_click(move |ctx, _, _| {
                    if is_last_tab {
                        ctx.dispatch_typed_action(WorkspaceAction::TabHoverWidthEnd);
                    }
                    ctx.dispatch_typed_action(WorkspaceAction::CloseTab(tab_index))
                })
                .finish()
        } else {
            ConstrainedBox::new(Empty::new().finish())
                .with_width(ICON_DIMENSIONS)
                .with_height(ICON_DIMENSIONS)
                .finish()
        };

        Align::new(
            SavePosition::new(button, &format!("close_tab_button:{}", self.tab_index)).finish(),
        )
        .finish()
    }

    /// Cute: Whether the agent on this tab is actively producing output.
    ///
    /// Split out of [`Self::render_indicator`] because the underlying
    /// `check_and_update_output_height` is stateful — it writes back the
    /// height it compared against. `render_indicator` runs once per layout
    /// variant (full + compact), so calling this inside it made the second
    /// call always observe an unchanged height and report "not working".
    /// Computed once per frame and passed into both render paths.
    fn compute_agent_activity(&self) -> bool {
        if !matches!(self.indicator, Indicator::AgentActive) || self.is_active_tab() {
            return false;
        }

        let Some(terminal_view) = self
            .tab
            .pane_group
            .as_ref(self.ctx)
            .focused_session_view(self.ctx)
        else {
            return false;
        };

        CLIAgentSessionsModel::as_ref(self.ctx)
            .session(terminal_view.as_ref(self.ctx).id())
            .is_some_and(|s| {
                if s.listener.is_some() {
                    // Plugin-based: check actual event data
                    matches!(s.status, CLIAgentSessionStatus::InProgress)
                        && s.session_context.query.is_some()
                        && s.session_context.response.is_none()
                } else {
                    // Command-detected: check if output is actively changing
                    let model = terminal_view.as_ref(self.ctx).model.lock();
                    let block = model.block_list().active_block();
                    let current_height = block.output_grid_full_content_height().as_f64();
                    s.check_and_update_output_height(current_height)
                }
            })
    }

    /// 获取 Agent 页签状态（用于显示不同的状态图标）
    fn get_agent_tab_status(&self) -> AgentTabStatus {
        // 只在 AgentActive 指示器下才检查状态
        if !matches!(self.indicator, Indicator::AgentActive) {
            return AgentTabStatus::Idle;
        }

        let Some(terminal_view) = self
            .tab
            .pane_group
            .as_ref(self.ctx)
            .focused_session_view(self.ctx)
        else {
            return AgentTabStatus::Idle;
        };

        let terminal_view_id = terminal_view.as_ref(self.ctx).id();
        let history_model = BlocklistAIHistoryModel::as_ref(self.ctx);

        // 获取当前会话
        let Some(conversation) = history_model.active_conversation(terminal_view_id) else {
            return AgentTabStatus::Idle;
        };

        let conversation_id = conversation.id();
        let Some(status) = history_model.conversation_status(&conversation_id) else {
            return AgentTabStatus::Idle;
        };

        // 映射 ConversationStatus 到 AgentTabStatus
        match status {
            ConversationStatus::InProgress => AgentTabStatus::Working,
            ConversationStatus::Success => AgentTabStatus::Done,
            ConversationStatus::Blocked { .. } => AgentTabStatus::Waiting, // 等待用户确认
            ConversationStatus::Error => AgentTabStatus::Failed,
            ConversationStatus::Cancelled => AgentTabStatus::Idle,
        }
    }

    fn render_indicator(&self, agent_activity: bool) -> Option<Box<dyn Element>> {
        let icon = match &self.indicator {
            Indicator::UnsavedChanges => Some(
                Container::new(
                    Rect::new()
                        .with_background_color(
                            self.appearance
                                .theme()
                                .main_text_color(self.appearance.theme().background())
                                .into(),
                        )
                        .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
                        .finish(),
                )
                .with_uniform_margin(3.)
                .finish(),
            ),
            Indicator::None => None,
            Indicator::Synced => Some(
                Icon::LinkHorizontal
                    .to_cuteui_icon(self.styles.synced_input_indicator_color.into())
                    .finish(),
            ),
            Indicator::Error => Some(
                Icon::AlertTriangle
                    .to_cuteui_icon(self.styles.error_color.into())
                    .finish(),
            ),
            Indicator::Maximized => Some(
                Icon::Maximize
                    .to_cuteui_icon(
                        self.styles
                            .default
                            .font_color
                            .unwrap_or(ColorU::white())
                            .into(),
                    )
                    .finish(),
            ),
            Indicator::Shell(shell_indicator_type) => Some(
                shell_indicator_type
                    .to_icon()
                    .to_cuteui_icon(internal_colors::neutral_5(self.appearance.theme()).into())
                    .finish(),
            ),
            Indicator::Agent {
                conversation_status,
            } => {
                // Cute: Always show agent indicator with status, no hover required
                if let Some(status) = conversation_status {
                    let icon_size = 18.0;
                    Some(render_status_element(status, icon_size, self.appearance))
                } else {
                    // Show Oz icon when agent is active but no specific status
                    let icon_color = self.appearance.theme().accent();
                    Some(Icon::Oz.to_cuteui_icon(icon_color).finish())
                }
            }
            Indicator::AmbientAgent => {
                // Cute: Always show ambient agent icon directly, no hover required
                let active_styles = self.styles.default.merge(self.styles.active);
                let icon_color = active_styles
                    .font_color
                    .unwrap_or_else(|| self.appearance.theme().active_ui_text_color().into());

                Some(Icon::OzCloud.to_cuteui_icon(icon_color.into()).finish())
            }
            Indicator::AgentActive => {
                // 获取 Agent 状态
                let agent_status = self.get_agent_tab_status();
                let theme = self.appearance.theme();
                let font_family = self.appearance.ui_font_family();

                // 根据状态显示不同的图标
                let status_icon = match &agent_status {
                    AgentTabStatus::Working => {
                        // 运行中：使用原有的 agent 图标 + 转圈动画
                        let terminal_view = self
                            .tab
                            .pane_group
                            .as_ref(self.ctx)
                            .focused_session_view(self.ctx);
                        if let Some(terminal_view) = terminal_view {
                            let terminal_view_ref = terminal_view.as_ref(self.ctx);
                            if let Some(variant) =
                                terminal_view_agent_icon_variant(terminal_view_ref, self.ctx)
                            {
                                let total_size = TAB_INDICATOR_HEIGHT;
                                let overlay_extra_overhang_ratio = 0.3;
                                let status_container_background =
                                    ThemeFill::Solid(theme.surface_3().into_solid());

                                let agent_icon = render_icon_with_status_dimmed(
                                    variant,
                                    total_size,
                                    overlay_extra_overhang_ratio,
                                    theme,
                                    status_container_background,
                                    false, // 运行中：全彩显示
                                );

                                // 非激活 tab 显示转圈动画
                                if !self.is_active_tab() {
                                    let rolling_dots = render_agent_activity_indicator(agent_activity);
                                    let mut row = Flex::row()
                                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                        .with_spacing(4.0);
                                    row.add_child(rolling_dots);
                                    row.add_child(agent_icon);
                                    Some(
                                        ConstrainedBox::new(row.finish())
                                            .with_max_height(TAB_INDICATOR_HEIGHT)
                                            .finish(),
                                    )
                                } else {
                                    Some(agent_icon)
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                    AgentTabStatus::Waiting => {
                        // 等待用户确认：显示 ⏳
                        Some(
                            Text::new_inline("⏳", font_family, 14.0)
                                .with_color(theme.ansi_fg_yellow().into())
                                .finish(),
                        )
                    }
                    AgentTabStatus::Done => {
                        // 已完成：显示 ✅
                        Some(
                            Text::new_inline("✅", font_family, 14.0)
                                .with_color(theme.ansi_fg_green().into())
                                .finish(),
                        )
                    }
                    AgentTabStatus::Blocked => {
                        // 被阻塞：显示 🚫
                        Some(
                            Text::new_inline("🚫", font_family, 14.0)
                                .with_color(theme.ansi_fg_yellow().into())
                                .finish(),
                        )
                    }
                    AgentTabStatus::Failed => {
                        // 失败：显示 ❌
                        Some(
                            Text::new_inline("❌", font_family, 14.0)
                                .with_color(theme.ansi_fg_red().into())
                                .finish(),
                        )
                    }
                    AgentTabStatus::Idle => {
                        // 空闲：显示默认 agent 图标
                        let terminal_view = self
                            .tab
                            .pane_group
                            .as_ref(self.ctx)
                            .focused_session_view(self.ctx);
                        if let Some(terminal_view) = terminal_view {
                            let terminal_view_ref = terminal_view.as_ref(self.ctx);
                            if let Some(variant) =
                                terminal_view_agent_icon_variant(terminal_view_ref, self.ctx)
                            {
                                let total_size = TAB_INDICATOR_HEIGHT;
                                let overlay_extra_overhang_ratio = 0.3;
                                let status_container_background =
                                    ThemeFill::Solid(theme.surface_3().into_solid());

                                Some(render_icon_with_status_dimmed(
                                    variant,
                                    total_size,
                                    overlay_extra_overhang_ratio,
                                    theme,
                                    status_container_background,
                                    true, // 空闲态：淡化显示
                                ))
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                };

                status_icon
            }
        };

        icon.map(|icon| {
            // Cute: Ensure indicator doesn't get compressed
            // Add size constraints to prevent infinite width crash
            // For AgentActive on inactive tabs, we need extra width for bouncing dots
            let max_width =
                if matches!(self.indicator, Indicator::AgentActive) && !self.is_active_tab() {
                    TAB_INDICATOR_HEIGHT + 26.0 // icon + bouncing dots + margins
                } else {
                    TAB_INDICATOR_HEIGHT + 8.0 // icon + margin
                };
            ConstrainedBox::new(Container::new(icon).with_margin_right(4.).finish())
                .with_max_width(max_width)
                .with_max_height(TAB_INDICATOR_HEIGHT + 4.0)
                .finish()
        })
    }

    fn render_tab_container(&self, is_hovered: bool) -> Box<dyn Element> {
        let is_tab_dragging = self.is_tab_dragging();
        let is_hovered = is_hovered && !self.tab_bar.is_any_tab_dragging;

        self.render_tab_container_internal(is_hovered, is_tab_dragging)
    }

    fn should_clip_text_start(&self) -> bool {
        !self.has_custom_title && !self.has_ai_conversation_title()
    }

    fn render_tab_container_internal(
        &self,
        is_hovered: bool,
        is_tab_dragging: bool,
    ) -> Box<dyn Element> {
        let theme = self.appearance.theme();
        let is_active = self.is_active_tab();

        // Computed once here, then passed to both layout variants below.
        let agent_activity = self.compute_agent_activity();

        // Arc 风格背景色：未激活 tab 常态统一用终端主题的 ANSI 黄色 20%（暗底呈暗橄榄色），
        // 保证所有未激活 tab 颜色一致；hover 时换成该 tab 自己的自定义颜色（40%）提示其
        // 真实配色；激活 tab 保留各自的自定义颜色高亮（60%），无自定义色则用 surface_2 浮起
        let (background_color, border_fill) = {
            // 显式标注为 cuteui Fill，避免 ColorU::into() 在两个 Fill 类型间产生歧义
            let bg: Fill = if is_active {
                if let Some(custom_background) = self.styles.background {
                    let opacity = (60 as f32 * self.background_opacity as f32 / 100.) as u8;
                    match custom_background {
                        ThemeFill::Solid(color) => coloru_with_opacity(color, opacity).into(),
                        ThemeFill::VerticalGradient(gradient) => {
                            coloru_with_opacity(gradient.get_most_opaque(), opacity).into()
                        }
                        ThemeFill::HorizontalGradient(gradient) => {
                            coloru_with_opacity(gradient.get_most_opaque(), opacity).into()
                        }
                    }
                } else {
                    // 活跃 tab：surface_2 背景，浮起感
                    theme.surface_2().into()
                }
            } else {
                // 未激活 tab 常态：统一用终端主题的 ANSI 黄色 20%（暗底呈暗橄榄色），
                // 保证所有未激活 tab 颜色一致；hover 时换成该 tab 自己的自定义颜色（40%）
                // 提示其真实配色，无自定义色则提亮为统一色 40%
                let unified: ColorU = theme.terminal_colors().normal.yellow.into();
                let base_opacity = if is_hovered { 40 } else { 20 };
                let base_color = if is_hovered {
                    self.styles
                        .background
                        .map(|custom_background| match custom_background {
                            ThemeFill::Solid(color) => color,
                            ThemeFill::VerticalGradient(gradient) => gradient.get_most_opaque(),
                            ThemeFill::HorizontalGradient(gradient) => gradient.get_most_opaque(),
                        })
                } else {
                    None
                };
                let base_color = base_color.unwrap_or(unified);
                let opacity = (base_opacity as f32 * self.background_opacity as f32 / 100.) as u8;
                coloru_with_opacity(base_color, opacity).into()
            };

            // 活跃/非活跃 tab 都用 outline 色描边
            let border = theme.outline();

            (bg, border)
        };

        let full_tab_content = {
            let mut flex_row = Flex::row()
                .with_main_axis_size(MainAxisSize::Max)
                .with_main_axis_alignment(MainAxisAlignment::Center)
                .with_cross_axis_alignment(cuteui::elements::CrossAxisAlignment::Center);
            if let Some(indicator) = self.render_indicator(agent_activity) {
                flex_row.add_child(indicator);
            }
            flex_row.add_child(
                Shrinkable::new(
                    1.0,
                    SavePosition::new(self.render_tab_content(), &self.tab_text_position_id())
                        .finish(),
                )
                .finish(),
            );
            Container::new(flex_row.finish())
                .with_horizontal_padding(8.)
                .finish()
        };

        let compact_icon = {
            if let Some(indicator) = self.render_indicator(agent_activity) {
                indicator
            } else {
                // Fallback to terminal icon if no indicator is present
                Icon::Terminal
                    .to_cuteui_icon(
                        self.styles
                            .default
                            .font_color
                            .unwrap_or(ColorU::white())
                            .into(),
                    )
                    .finish()
            }
        };
        let compact_tab_content = Clipped::new(
            Flex::row()
                .with_main_axis_size(MainAxisSize::Max)
                .with_main_axis_alignment(MainAxisAlignment::Center)
                .with_cross_axis_alignment(cuteui::elements::CrossAxisAlignment::Center)
                .with_child(
                    ConstrainedBox::new(compact_icon)
                        .with_max_width(TAB_INDICATOR_HEIGHT)
                        .with_max_height(TAB_INDICATOR_HEIGHT)
                        .finish(),
                )
                .finish(),
        )
        .finish();

        let close_button_background = if let Some(custom_background) = self.styles.background {
            match custom_background {
                ThemeFill::Solid(color) => {
                    Fill::Solid(coloru_with_opacity(color, TAB_CLOSE_BUTTON_OPACITY))
                }
                ThemeFill::VerticalGradient(gradient) => Fill::Solid(coloru_with_opacity(
                    gradient.get_most_opaque(),
                    TAB_CLOSE_BUTTON_OPACITY,
                )),
                ThemeFill::HorizontalGradient(gradient) => Fill::Solid(coloru_with_opacity(
                    gradient.get_most_opaque(),
                    TAB_CLOSE_BUTTON_OPACITY,
                )),
            }
        } else {
            Fill::Solid(coloru_with_opacity(
                theme.surface_3().into(),
                TAB_CLOSE_BUTTON_OPACITY,
            ))
        };

        // Arc 风格：X 按钮垂直居中，靠近 tab 右边缘
        let (parent_anchor, child_anchor, horizontal_inset) = if FeatureFlag::TabCloseButtonOnLeft
            .is_enabled()
            && matches!(self.close_button_position, TabCloseButtonPosition::Left)
        {
            (
                ParentAnchor::MiddleLeft,
                ChildAnchor::MiddleLeft,
                TAB_CLOSE_BUTTON_HORIZONTAL_INSET + 2.0,
            )
        } else {
            (
                ParentAnchor::MiddleRight,
                ChildAnchor::MiddleRight,
                -(TAB_CLOSE_BUTTON_HORIZONTAL_INSET + 2.0),
            )
        };

        let build_close_button_overlay = |is_hovered: bool| {
            Container::new(
                ConstrainedBox::new(
                    self.render_close_tab_button(Some(close_button_background), is_hovered),
                )
                .with_width(TAB_CLOSE_BUTTON_WIDTH)
                .with_height(TAB_CLOSE_BUTTON_WIDTH)
                .finish(),
            )
            .finish()
        };

        let mut full_stack = Stack::new().with_child(full_tab_content);
        full_stack.add_positioned_child(
            build_close_button_overlay(is_hovered),
            OffsetPositioning::offset_from_parent(
                vec2f(horizontal_inset, 0.0),
                ParentOffsetBounds::ParentByPosition,
                parent_anchor,
                child_anchor,
            ),
        );

        let mut compact_stack = Stack::new().with_child(compact_tab_content);
        // Only show the close button on the active tab for narrow width
        // to prevent accidental clicks
        if self.is_active_tab() {
            compact_stack.add_positioned_child(
                build_close_button_overlay(is_hovered),
                OffsetPositioning::offset_from_parent(
                    vec2f(horizontal_inset, 0.0),
                    ParentOffsetBounds::ParentByPosition,
                    parent_anchor,
                    child_anchor,
                ),
            );
        }

        let stack = SizeConstraintSwitch::new(
            full_stack.finish(),
            vec![(
                SizeConstraintCondition::WidthLessThan(COMPACT_TAB_WIDTH_THRESHOLD),
                compact_stack.finish(),
            )],
        )
        .finish();

        // Arc 风格：圆角卡片式 tab，活跃 tab 浮起，非活跃 tab 沉下
        let mut tab = Container::new(stack)
            .with_vertical_padding(2.)
            .with_horizontal_padding(2.)
            .with_background(background_color)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(7.0)));
        // 活跃 tab 有微妙边框增强浮起感，非活跃 tab 无边框
        if is_active {
            tab = tab.with_border(Border::all(1.).with_border_fill(border_fill));
        }

        // If the tab is being dragged, add an opaque background behind it
        if is_tab_dragging {
            Container::new(tab.finish())
                .with_background_color(
                    self.ui_builder
                        .cute_theme()
                        .background()
                        .into_solid_bias_top_color(),
                )
                .finish()
        } else if self.for_drag_ghost {
            // The chip overlay is a purely visual snapshot of the source tab.
            // It must not act as a drop target — both because that's not
            // semantically meaningful for an element that follows the cursor,
            // and because the inner `DropTarget`'s position is unrelated to
            // any real tab in the target window.
            tab.finish()
        } else {
            DropTarget::new(
                tab.finish(),
                TabBarDropTargetData {
                    tab_bar_location: TabBarLocation::TabIndex(self.tab_index),
                },
            )
            .finish()
        }
    }
}

/// Determine the `SavePosition` ID for a draggable tab based on its index
pub fn tab_position_id(index: usize) -> String {
    format!("tab_position_{index}")
}

impl UiComponent for TabComponent<'_> {
    type ElementType = Shrinkable;

    fn build(self) -> Self::ElementType {
        let appearance = self.appearance;
        let tab_mouse_state = self.tab.tab_mouse_state.clone();
        let tab_index = self.tab_index;
        let is_tab_being_renamed = self.is_tab_being_renamed();
        let is_last_tab = self.tab_bar.tab_count == 1;
        let hover_fixed_width = self.tab_bar.hover_fixed_width;
        let is_any_tab_dragging = self.tab_bar.is_any_tab_dragging;
        let draggable_state = self.tab.draggable_state.clone();
        let mouse_close_state = self.tab.close_mouse_state.clone();
        // Capture before `self` is moved into the Hoverable closure below.
        let for_drag_ghost = self.for_drag_ghost;

        // Extract values before moving self into closure
        let tooltip_text = self.tooltip_message.clone();
        let tooltip_directory = self.tooltip_directory.clone();
        let tooltip_git_branch = self.tooltip_git_branch.clone();
        let tab_text_position_id = self.tab_text_position_id();
        let tooltip_mouse_state = self.tab.tooltip_mouse_state.clone();

        // Main tab hover (for close button, etc - no delay)
        let mut tab = Hoverable::new(tab_mouse_state, move |state| {
            let is_hovered = state.is_hovered() || self.is_drag_target;
            self.render_tab_container(is_hovered)
        });

        // Add tooltip hover on top with delay if we have a tooltip message
        if let Some(tooltip_text) = tooltip_text {
            let tooltip_text_clone = tooltip_text.clone();
            let tooltip_directory_clone = tooltip_directory.clone();
            let tooltip_git_branch_clone = tooltip_git_branch.clone();

            // Layer the tooltip hover on top
            tab = Hoverable::new(tooltip_mouse_state, move |tooltip_state| {
                let base_tab = tab.finish();

                if tooltip_state.is_hovered() && !is_tab_being_renamed && !is_any_tab_dragging {
                    let font_color = appearance.theme().background().into_solid();

                    let title_text = Text::new(
                        tooltip_text_clone.clone(),
                        appearance.ui_font_family(),
                        appearance.ui_font_size(),
                    )
                    .with_color(font_color)
                    .finish();

                    let has_extra_info =
                        tooltip_directory_clone.is_some() || tooltip_git_branch_clone.is_some();

                    let tooltip_content: Box<dyn Element> = if has_extra_info {
                        let mut column = Flex::column().with_child(title_text);

                        if let Some(directory) = &tooltip_directory_clone {
                            let folder_icon = Icon::Folder
                                .to_cuteui_icon(ThemeFill::Solid(font_color))
                                .finish();

                            let directory_row = Flex::row()
                                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                .with_child(
                                    ConstrainedBox::new(folder_icon)
                                        .with_height(appearance.ui_font_size())
                                        .with_width(appearance.ui_font_size())
                                        .finish(),
                                )
                                .with_child(
                                    Container::new(
                                        Text::new(
                                            directory.clone(),
                                            appearance.ui_font_family(),
                                            appearance.ui_font_size(),
                                        )
                                        .with_color(font_color)
                                        .finish(),
                                    )
                                    .with_margin_left(4.)
                                    .finish(),
                                )
                                .finish();

                            column.add_child(
                                Container::new(directory_row).with_margin_top(4.).finish(),
                            );
                        }

                        if let Some(branch) = &tooltip_git_branch_clone {
                            let branch_icon = Icon::GitBranch
                                .to_cuteui_icon(ThemeFill::Solid(font_color))
                                .finish();

                            let branch_row = Flex::row()
                                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                .with_child(
                                    ConstrainedBox::new(branch_icon)
                                        .with_height(appearance.ui_font_size())
                                        .with_width(appearance.ui_font_size())
                                        .finish(),
                                )
                                .with_child(
                                    Container::new(
                                        Text::new(
                                            branch.clone(),
                                            appearance.ui_font_family(),
                                            appearance.ui_font_size(),
                                        )
                                        .with_color(font_color)
                                        .finish(),
                                    )
                                    .with_margin_left(4.)
                                    .finish(),
                                )
                                .finish();

                            column
                                .add_child(Container::new(branch_row).with_margin_top(4.).finish());
                        }

                        column.finish()
                    } else {
                        title_text
                    };

                    let tooltip = Container::new(tooltip_content)
                        .with_background(appearance.theme().tooltip_background())
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.)))
                        .with_padding(Padding::uniform(6.))
                        .finish();

                    let mut stack = Stack::new().with_child(base_tab);

                    stack.add_positioned_overlay_child(
                        tooltip,
                        OffsetPositioning::offset_from_save_position_element(
                            tab_text_position_id.clone(),
                            vec2f(0., 8.),
                            PositionedElementOffsetBounds::WindowByPosition,
                            PositionedElementAnchor::BottomLeft,
                            ChildAnchor::TopLeft,
                        ),
                    );
                    return stack.finish();
                }

                base_tab
            })
            .with_hover_in_delay(Duration::from_millis(500));
        }

        // Copy the values so they can be passed within the on_click and on_right_click handlers

        // We only want the on_click action to take effect on the tab, if it's not being renamed at a moment.
        // Note that clicking on other tabs is still ok.
        if !is_tab_being_renamed {
            tab = tab.on_mouse_down(move |ctx, _app, _| {
                let is_hovered = mouse_close_state
                    .lock()
                    .expect("lock acquired")
                    .is_hovered();
                if !is_hovered {
                    ctx.dispatch_typed_action(WorkspaceAction::ActivateTab(tab_index));
                }
            });

            tab = tab.on_double_click(move |ctx, _app, _| {
                ctx.dispatch_typed_action(WorkspaceAction::RenameTab(tab_index));
            });
        }

        tab = tab.on_right_click(move |ctx, _app, position| {
            ctx.dispatch_typed_action(WorkspaceAction::ToggleTabRightClickMenu {
                tab_index,
                anchor: TabContextMenuAnchor::Pointer(position),
            });
        });

        if ContextFlag::CloseWindow.is_enabled() || !is_last_tab {
            tab = tab.on_middle_click(move |ctx, _app, _position| {
                ctx.dispatch_typed_action(WorkspaceAction::CloseTab(tab_index));
            });
        }

        // Note: Tooltip delay is now handled separately in the tooltip overlay

        let constrained_tab = if let Some(fixed_width) = hover_fixed_width {
            // Use fixed width when hovering over a close button
            ConstrainedBox::new(tab.finish())
                .with_width(fixed_width)
                .finish()
        } else {
            // Use dynamic sizing when not hovering
            ConstrainedBox::new(tab.finish())
                .with_max_width(MAX_TAB_WIDTH)
                .finish()
        };

        // Skip the `Draggable` and `SavePosition` wrappers when rendering
        // the tab inside the cross-window drag chip overlay. Wrapping the
        // chip in another `Draggable` would interfere with the in-flight
        // drag, and writing a `SavePosition` keyed by `tab_position_id(0)`
        // would clobber the target window's real tab 0 entry in the
        // position cache, breaking `tab_insertion_index_for_cursor`.
        let full_tab: Box<dyn Element> = if for_drag_ghost {
            constrained_tab
        } else {
            let draggable = Draggable::new(draggable_state, constrained_tab)
                .on_drag_start(|ctx, _, _| ctx.dispatch_typed_action(WorkspaceAction::StartTabDrag))
                .on_drag(move |ctx, _, rect, _| {
                    ctx.dispatch_typed_action(WorkspaceAction::DragTab {
                        tab_index,
                        tab_position: rect,
                    });
                })
                .on_drop(|ctx, _, _, _| ctx.dispatch_typed_action(WorkspaceAction::DropTab));
            let draggable = if FeatureFlag::DragTabsToWindows.is_enabled() {
                draggable
            } else {
                draggable.with_drag_axis(DragAxis::HorizontalOnly)
            };
            let tab_with_drag: Box<dyn Element> = draggable.finish();
            SavePosition::new(tab_with_drag, &tab_position_id(tab_index)).finish()
        };

        if FeatureFlag::NewTabStyling.is_enabled() {
            // Arc 风格：3px 间距。必须在 `Shrinkable` 内部 —— `Container`
            // 不转发 `parent_data()`，包在外面会让 `Flex` 认为 tab 不可收缩。
            //
            // `ConstrainedBox::with_height` 是必需的：`Flex` 会把自身的 `min.y`
            // 原样透传给可伸缩子元素，而 tab bar 是 `with_height(TAB_BAR_HEIGHT)`
            // （min == max），不钉死高度的话卡片会被撑满整条 bar 减去 margin 的
            // 全部空间（改内部 padding 对外框高度没有任何影响）。
            Shrinkable::new(
                1.0,
                Container::new(
                    ConstrainedBox::new(full_tab)
                        .with_height(TAB_HEIGHT)
                        .finish(),
                )
                .with_vertical_margin((TAB_BAR_HEIGHT - TAB_HEIGHT) / 2.)
                .with_margin_left(3.)
                .finish(),
            )
        } else {
            Shrinkable::new(
                1.0,
                Container::new(full_tab)
                    .with_vertical_margin(4.)
                    .with_margin_left(8.)
                    .finish(),
            )
        }
    }

    fn with_style(self, style: UiComponentStyles) -> Self {
        Self {
            styles: self.styles.merge(style),
            ..self
        }
    }
}
