use std::path::{Path, PathBuf};
use std::sync::Arc;

use cute_core::ui::Icon;
use cute_util::path::LineAndColumnArg;
use cuteui::elements::{
    resizable_state_handle, ChildAnchor, ChildView, Clipped, ClippedScrollStateHandle,
    ClippedScrollable, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, DragBarSide,
    Element, Empty, Fill, Flex, Hoverable, MainAxisAlignment, MainAxisSize, MouseStateHandle,
    ParentElement, Padding, PositionedElementAnchor, Radius, Resizable, ResizableStateHandle, ScrollbarWidth,
    Shrinkable, Stack, Text, Border,
};
use cuteui::fonts::{Properties, Weight};
use cuteui::keymap::EditableBinding;
use cuteui::platform::Cursor;
use cuteui::ui_components::components::UiComponent;
use cuteui::{
    AppContext, Entity, EntityId, ModelHandle, SingletonEntity, TypedActionView, View, ViewContext,
    ViewHandle, WeakViewHandle, UpdateView,
};
use dunce::canonicalize;
use itertools::Itertools;
use pathfinder_color::ColorU;

use crate::ai::agent::AgentReviewCommentBatch;
use crate::appearance::{Appearance, AppearanceEvent};
use crate::code::buffer_location::LocalOrRemotePath;
use crate::code_review::code_review_header::HEADER_BUTTON_PADDING;
#[cfg(feature = "local_fs")]
use crate::code_review::code_review_view::CodeReviewAction;
use crate::code_review::code_review_view::{
    render_file_navigation_button, CodeReviewCommentDebugState, CodeReviewView,
    CodeReviewViewEvent, CONTENT_LEFT_MARGIN, CONTENT_RIGHT_MARGIN,
};
use crate::code_review::diff_state::DiffStateModel;
use crate::code_review::telemetry_event::CodeReviewContextDestination;
use crate::editor::Event as EditorEvent;
use crate::local_storage_types::panel::{
    COLLAPSED_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH_RATIO, MIN_SIDEBAR_WIDTH,
};
use crate::pane_group::pane::view::header::components::HEADER_EDGE_PADDING;
use crate::pane_group::pane::view::header::PANE_HEADER_HEIGHT;
use crate::pane_group::{
    Event as PaneGroupEvent, PaneGroup, WorkingDirectoriesEvent, WorkingDirectoriesModel,
};
use crate::settings::{AISettings, AISettingsChangedEvent};
use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
use crate::terminal::input::MenuPositioning;
use crate::terminal::resizable_data::{ModalType, ResizableData};
use crate::terminal::view::TerminalView;
use crate::terminal::CLIAgent;
use crate::ui_components::buttons::icon_button_with_color;
use crate::ui_components::icons;
use crate::util::bindings::{keybinding_name_to_display_string, CustomAction};
#[cfg(feature = "local_fs")]
use crate::util::openable_file_type::FileTarget;
use crate::util::path::{display_name_with_host, display_path_with_host};
use crate::view_components::action_button::{ActionButton, PaneHeaderTheme};
#[cfg(feature = "local_fs")]
use crate::view_components::action_button::{NakedTheme, TooltipAlignment};
use crate::view_components::{Dropdown, DropdownItem};
use crate::workspace::view::TOGGLE_RIGHT_PANEL_BINDING_NAME;
use crate::workspace::WorkspaceAction;

/// Describes which agent destination is available for sending review comments.
#[derive(Clone, Debug, PartialEq)]
pub enum ReviewDestination {
    /// No terminal is available to receive comments.
    None,
    /// A Cute agent terminal is available (input box visible, not executing).
    Cute,
    /// A CLI agent (e.g. Claude Code, Gemini) is running in a terminal.
    Cli(CLIAgent),
}

/// Result of attempting to submit review comments to a terminal.
pub enum ReviewSubmissionResult {
    Success {
        comment_count: usize,
        file_count: usize,
        destination: CodeReviewContextDestination,
    },
    Error,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReviewTerminalUnavailableReason {
    NoSelectedRepo,
    SessionPathUnavailable,
    SessionOutsideSelectedRepo,
    AIDisabled,
    TerminalExecuting,
    InputBoxNotVisible,
}

impl ReviewTerminalUnavailableReason {
    fn label(&self) -> &'static str {
        match self {
            Self::NoSelectedRepo => "no repo is selected for code review",
            Self::SessionPathUnavailable => "session cwd is unavailable or not local",
            Self::SessionOutsideSelectedRepo => "session cwd is not inside selected repo",
            Self::AIDisabled => "AI is disabled for Cute review destinations",
            Self::TerminalExecuting => "terminal is currently executing a command",
            Self::InputBoxNotVisible => "terminal input box is not visible",
        }
    }
}

#[derive(Debug)]
struct ReviewTerminalStatus {
    active_session_path: Option<PathBuf>,
    current_repo_path: Option<LocalOrRemotePath>,
    active_cli_agent: Option<String>,
    is_executing: bool,
    is_input_box_visible: bool,
    unavailable_reasons: Vec<ReviewTerminalUnavailableReason>,
}
impl ReviewTerminalStatus {
    fn is_available(&self) -> bool {
        self.unavailable_reasons.is_empty()
    }
}

struct CodeReviewState {
    dropdown: ViewHandle<Dropdown<RightPanelAction>>,
    available_repos: Vec<LocalOrRemotePath>,
    /// The repository path of the focused terminal
    focused_repo_path: Option<LocalOrRemotePath>,
    /// The repository path of the repository selected in the dropdown
    selected_repo_path: Option<LocalOrRemotePath>,
    /// Avoid showing the jump-to-repo button if the focused repo has not changed
    did_focused_repo_change: bool,
}

#[cfg(feature = "local_fs")]
struct CodeReviewSessionEnv {
    is_remote: bool,
    is_wsl: bool,
}

/// Resolve the repo-switcher dropdown's text color from the current theme.
/// Kept as a free function so the construction site and the
/// `AppearanceEvent::ThemeChanged` subscription compute the exact same color.
fn repo_dropdown_font_color(appearance: &Appearance) -> ColorU {
    appearance
        .theme()
        .sub_text_color(appearance.theme().background())
        .into_solid()
}

impl CodeReviewState {
    pub fn new(ctx: &mut ViewContext<RightPanelView>) -> Self {
        CodeReviewState {
            dropdown: ctx.add_typed_action_view(|ctx| {
                let (font_color, ui_font_size) = {
                    let appearance = Appearance::as_ref(ctx);
                    (
                        repo_dropdown_font_color(appearance),
                        appearance.ui_font_size(),
                    )
                };
                let mut dropdown = Dropdown::new(ctx);
                dropdown.set_menu_position(
                    PositionedElementAnchor::BottomRight,
                    ChildAnchor::TopRight,
                    ctx,
                );
                dropdown.set_main_axis_size(MainAxisSize::Min, ctx);
                dropdown.set_font_color(font_color, ctx);
                dropdown.set_font_size(ui_font_size, ctx);
                dropdown.set_vertical_margin(0., ctx);
                dropdown.set_top_bar_height(cute_core::ui::icons::ICON_DIMENSIONS, ctx);
                dropdown.set_padding(HEADER_BUTTON_PADDING, ctx);

                // The font color above is derived from the active theme and
                // cached inside the dropdown. Without this subscription, the
                // cached value goes stale across light/dark switches and the
                // header label becomes unreadable on the new background
                // (e.g. white-on-white in light mode after starting in dark).
                ctx.subscribe_to_model(&Appearance::handle(ctx), |dropdown, _, event, ctx| {
                    if matches!(event, AppearanceEvent::ThemeChanged) {
                        let font_color = repo_dropdown_font_color(Appearance::as_ref(ctx));
                        dropdown.set_font_color(font_color, ctx);
                    }
                });

                dropdown
            }),
            available_repos: vec![],
            selected_repo_path: None,
            focused_repo_path: None,
            did_focused_repo_change: false,
        }
    }

    #[cfg(not(feature = "local_fs"))]
    fn set_available_repos(
        &mut self,
        _repos: Vec<LocalOrRemotePath>,
        _ctx: &mut ViewContext<RightPanelView>,
    ) {
    }

    #[cfg(feature = "local_fs")]
    fn set_available_repos(
        &mut self,
        repos: Vec<LocalOrRemotePath>,
        ctx: &mut ViewContext<RightPanelView>,
    ) {
        let should_clear = self
            .selected_repo_path
            .as_ref()
            .map(|p| !repos.contains(p))
            .unwrap_or(false);
        if should_clear {
            self.selected_repo_path = None;
        }
        self.available_repos = repos;

        self.update_repo_dropdown(ctx);

        // Auto-select first repo if we have one and no selection yet
        if self.selected_repo_path.is_none() {
            if let Some(first_repo) = self.available_repos.first() {
                self.set_selected_repo(first_repo.clone(), ctx);
            }
        }
    }

    #[cfg(not(feature = "local_fs"))]
    pub fn set_selected_repo(
        &mut self,
        _repo_path: LocalOrRemotePath,
        _ctx: &mut ViewContext<RightPanelView>,
    ) {
    }

    #[cfg(feature = "local_fs")]
    pub fn set_selected_repo(
        &mut self,
        repo_path: LocalOrRemotePath,
        ctx: &mut ViewContext<RightPanelView>,
    ) {
        self.set_selected_repo_internal(repo_path, true, ctx);
    }

    pub fn set_focused_repo(
        &mut self,
        repo_path: Option<LocalOrRemotePath>,
        ctx: &mut ViewContext<RightPanelView>,
    ) {
        self.did_focused_repo_change = true;
        self.focused_repo_path = repo_path;
        ctx.notify();
    }

    /// Internal method to set the selected repo with control over whether to update the dropdown.
    /// When `update_dropdown` is false, we skip updating the dropdown (useful when the change
    /// is coming from the dropdown itself to avoid circular updates).
    #[cfg(feature = "local_fs")]
    fn set_selected_repo_internal(
        &mut self,
        repo_path: LocalOrRemotePath,
        update_dropdown: bool,
        ctx: &mut ViewContext<RightPanelView>,
    ) {
        if repo_path.is_remote() && !false {
            return;
        }
        if self.selected_repo_path.as_ref() == Some(&repo_path) {
            return;
        }

        self.did_focused_repo_change = false;
        self.selected_repo_path = Some(repo_path.clone());

        // Only update the dropdown if requested (not when selection came from dropdown itself)
        if update_dropdown {
            self.update_repo_dropdown(ctx);
        }

        ctx.notify();
    }

    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    fn get_repo_display_name(
        &self,
        repo_path: &LocalOrRemotePath,
        ctx: &AppContext,
    ) -> Option<String> {
        let name = display_name_with_host(repo_path, ctx);
        (!name.is_empty()).then_some(name)
    }

    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    fn update_repo_dropdown(&mut self, ctx: &mut ViewContext<RightPanelView>) {
        // Collect data before borrowing mutably
        let (items, selected_display_name) = {
            let items: Vec<DropdownItem<RightPanelAction>> = self
                .available_repos
                .iter()
                .map(|repo_path| {
                    let display_name = self
                        .get_repo_display_name(repo_path, ctx)
                        .unwrap_or_else(|| "Unknown".to_string());
                    DropdownItem::new(
                        display_name,
                        RightPanelAction::SelectRepo {
                            repo_path: repo_path.clone(),
                            from_dropdown: true,
                        },
                    )
                })
                .collect();

            let selected_display_name = self
                .selected_repo_path
                .as_ref()
                .and_then(|selected| self.get_repo_display_name(selected, ctx));

            (items, selected_display_name)
        };

        // Now update the dropdown
        if !items.is_empty() {
            self.dropdown.update(ctx, |dropdown, ctx| {
                dropdown.set_items(items, ctx);
                if let Some(display_name) = selected_display_name {
                    dropdown.set_selected_by_name(display_name, ctx);
                }
            });
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
pub enum RightPanelAction {
    ToggleFileSidebar,
    SelectRepo {
        repo_path: LocalOrRemotePath,
        from_dropdown: bool,
    },
    OpenRepository,
    ToggleMaximize,
    CreateGroup,
    RefreshGroups,
    OpenGroup {
        group_id: String,
        group_name: String,
    },
    /// 从频道设置面板返回到群列表
    BackToGroupList,
    /// 在创建群表单中切换 Agent 选择
    ToggleAgentInCreateForm(String),
    /// 确认创建群
    ConfirmCreateGroup,
    /// 取消创建群
    CancelCreateGroup,
    /// 群组右键菜单操作
    GroupContextMenu { action: AgentGroupContextMenuAction },
}

#[derive(Clone, Debug)]
#[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
pub enum RightPanelEvent {
    ToggleMaximize,
    #[cfg(feature = "local_fs")]
    OpenFileWithTarget {
        path: PathBuf,
        target: FileTarget,
        line_col: Option<LineAndColumnArg>,
    },
    OpenFileInNewTab {
        path: LocalOrRemotePath,
        line_and_column: Option<LineAndColumnArg>,
    },
    #[cfg(not(target_family = "wasm"))]
    OpenLspLogs {
        log_path: PathBuf,
    },
    OpenAgentGroup {
        group_id: String,
        group_name: String,
    },
}

use crate::workspace::view::agent_group_sidebar::{AgentGroupSidebarView, AgentGroupSidebarAction, AgentGroupContextMenuAction};
use crate::workspace::view::create_group_modal;
use crate::menu::{MenuItem, MenuItemFields};
use crate::editor::{EditorView, SingleLineEditorOptions, TextOptions};
use cuteui::ui_components::components::UiComponentStyles;
use cuteui::ui_components::text_input::TextInput;

/// 右栏群右键菜单的显示状态（U1/U4）。
///
/// 只存 `offset`：**给哪个群开菜单**在填充菜单项时已捕获进各 action 的 payload，
/// 状态里再存一份 `group_id` 没人读（历史实现就是这样：只判 `.is_some()`），
/// 那属本轮要消灭的"孤儿字段"。
///
/// `offset` 是**相对右栏面板**的坐标：右键回调拿到的是全局指针坐标，而菜单 overlay
/// 挂在本面板的 Stack 上，必须先减去面板 bounds 原点。算法对齐仓内已验证写法
/// （`code/file_tree/view.rs:2065-2075`、`workspace/view/conversation_list/item.rs:352`）。
struct GroupMenuState {
    offset: pathfinder_geometry::vector::Vector2F,
}

pub struct RightPanelView {
    resizable_state_handle: ResizableStateHandle,
    close_button_mouse_state: MouseStateHandle,
    file_navigation_button_mouse_state: MouseStateHandle,
    #[cfg(feature = "local_fs")]
    open_repository_button: ViewHandle<ActionButton>,
    pub active_pane_group: Option<ViewHandle<PaneGroup>>,
    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    working_directories_model: ModelHandle<WorkingDirectoriesModel>,
    maximize_button: ViewHandle<ActionButton>,
    code_review_state: Option<CodeReviewState>,
    #[cfg(feature = "local_fs")]
    code_review_session_env: Option<CodeReviewSessionEnv>,
    is_agent_management_view_open: bool,
    panel_position: super::PanelPosition,
    // Agent sidebar view (work group list - OpenBot style channel list)
    agent_group_sidebar_view: ViewHandle<AgentGroupSidebarView>,
    // 创建群模态框
    selected_group_id: Option<String>,
    selected_group_name: Option<String>,
    show_create_group_modal: bool,
    /// 改名模式：Some(旧群名) = 当前建群弹窗用于「重命名该群」，None = 新建群。
    /// 复用同一个 name editor/modal，Confirm 时据此分叉到 rename_group_archive。
    renaming_group: Option<String>,
    create_group_form: create_group_modal::CreateGroupFormData,
    group_name_editor: ViewHandle<EditorView>,
    // 群组右键菜单
    group_context_menu: ViewHandle<crate::menu::Menu<RightPanelAction>>,
    /// 群右键菜单状态（U1/U4）：带"给哪个群开"与"弹在哪个偏移"。
    /// 以前只存 group_id 且渲染写死窗口右上角 → 菜单永远不在光标处。
    show_group_context_menu: Option<GroupMenuState>,
    /// 供 `element_position_by_id` 反查右栏 bounds 的锚点 id（U4 坐标换算用）。
    group_menu_anchor_id: String,
    /// 折叠状态：true = 折叠成图标模式（mini），false = 展开
    collapsed: bool,
}

impl RightPanelView {
    pub fn init(app: &mut AppContext) {
        use cuteui::keymap::macros::*;

        // 建群 modal：Esc 关闭（CancelCreateGroup 幂等，仅关 modal+重置表单，未开时无副作用）。
        // 打开时已 focus(group_name_editor)，其 responder chain 含 RightPanelView，故绑定生效。
        app.register_fixed_bindings([cuteui::keymap::FixedBinding::new(
            "escape",
            RightPanelAction::CancelCreateGroup,
            id!("RightPanelView"),
        )]);

        app.register_editable_bindings([EditableBinding::new(
            "workspace:toggle_maximize_code_review_panel",
            "Toggle Maximize Code Review Panel",
            RightPanelAction::ToggleMaximize,
        )
        .with_enabled(|| cfg!(feature = "local_fs"))
        .with_context_predicate(id!("RightPanelView"))
        .with_custom_action(CustomAction::ToggleMaximizePane)]);
    }

    pub fn new(
        working_directories_model: ModelHandle<WorkingDirectoriesModel>,
        ctx: &mut ViewContext<Self>,
    ) -> Self {
        let resizable_data_handle = ResizableData::handle(ctx);
        let resizable_state_handle = match resizable_data_handle
            .as_ref(ctx)
            .get_handle(ctx.window_id(), ModalType::RightPanelWidth)
        {
            Some(handle) => handle,
            None => {
                log::error!("Couldn't retrieve Right panel resizable state handle.");
                resizable_state_handle(600.0)
            }
        };

        let code_review_state = if cfg!(feature = "local_fs") {
            Some(CodeReviewState::new(ctx))
        } else {
            None
        };

        ctx.subscribe_to_model(&working_directories_model, move |me, _, event, ctx| {
            me.handle_working_directories_event(event, ctx)
        });

        // Recompute terminal availability when CLI agent sessions start or end.
        ctx.subscribe_to_model(&CLIAgentSessionsModel::handle(ctx), |me, _, _, ctx| {
            me.recompute_terminal_availability(ctx);
        });

        // Recompute terminal availability when AI is toggled on or off, so the
        // send button and tooltip update immediately.
        ctx.subscribe_to_model(&AISettings::handle(ctx), |me, _, event, ctx| {
            if matches!(event, AISettingsChangedEvent::IsAnyAIEnabled { .. }) {
                me.recompute_terminal_availability(ctx);
            }
        });

        let maximize_button = ctx.add_typed_action_view(|ctx| {
            let mut button = ActionButton::new("", PaneHeaderTheme)
                .with_icon(Icon::Maximize)
                .with_tooltip("Maximize")
                .with_tooltip_positioning_provider(Arc::new(MenuPositioning::BelowInputBox))
                .on_click(|ctx| ctx.dispatch_typed_action(RightPanelAction::ToggleMaximize));

            if let Some(keybinding_label) = keybinding_name_to_display_string(
                "workspace:toggle_maximize_code_review_panel",
                ctx,
            ) {
                button = button.with_tooltip_sublabel(keybinding_label);
            }

            button
        });

        #[cfg(feature = "local_fs")]
        let open_repository_button = ctx.add_typed_action_view(|_| {
            ActionButton::new("Open repository", NakedTheme)
                .with_size(crate::view_components::action_button::ButtonSize::Small)
                .with_tooltip("Navigate to a repo and initialize it for coding")
                .with_tooltip_alignment(TooltipAlignment::Center)
                .on_click(|ctx| ctx.dispatch_typed_action(RightPanelAction::OpenRepository))
        });

        // Create AgentGroupSidebarView for the work group list (OpenBot-style channel list)
        let agent_group_sidebar_view = ctx.add_typed_action_view(|ctx| {
            let mut view = AgentGroupSidebarView::new(ctx);
            view.load_groups(ctx);
            view
        });

        // Subscribe to AgentGroupSidebarView events
        ctx.subscribe_to_view(&agent_group_sidebar_view, |me, _, event, ctx| {
            me.handle_agent_group_sidebar_event(event, ctx);
        });

        // Subscribe to group search editor events to update search_query
        let group_search_editor = agent_group_sidebar_view.as_ref(ctx).search_editor.clone();
        ctx.subscribe_to_view(&group_search_editor, move |me, editor_view, event, ctx| {
            if matches!(event, EditorEvent::Edited(_)) {
                let text = editor_view.as_ref(ctx).buffer_text(ctx);
                me.agent_group_sidebar_view.update(ctx, |view, view_ctx| {
                    view.search_query = text;
                    // U3（必修）：`notify()` 是每视图粒度，过滤在子视图 render() 里算；
                    // 以前不 notify 子视图 → 右栏搜索打字后列表不刷新。
                    view_ctx.notify();
                });
            }
        });

        // Create context menu for group right-click
        let theme = Appearance::as_ref(ctx).theme();
        let border_color = cute_core::ui::theme::color::internal_colors::fg_overlay_2(theme).into();
        let group_context_menu = ctx.add_typed_action_view(move |_| {
            crate::menu::Menu::new()
                .with_border(Border::all(1.).with_border_color(border_color))
                .with_drop_shadow()
                .prevent_interaction_with_other_elements()
        });

        // U1：菜单带 `prevent_interaction_with_other_elements()`，会吞掉背后的点击。
        // 父级不订阅 `Event::Close` 时，`show_group_context_menu` 只在"点了菜单项"才清零 →
        // 点空白 / 按 Esc **关不掉**，透明遮罩永久盖住右栏（"面板忽然全都不能操作"）。
        // 写法对齐 `code/file_tree/view.rs:2382-2388`、`settings_view/mod.rs:1536-1541`。
        ctx.subscribe_to_view(&group_context_menu, |me, _, event, ctx| {
            if let crate::menu::Event::Close { .. } = event {
                me.show_group_context_menu = None;
                ctx.notify();
            }
        });

        // 菜单锚点 id：render 时把右栏 bounds 存进 position cache，供右键换算偏移（U4）。
        let group_menu_anchor_id = format!("right_panel_group_menu_{}", ctx.view_id());

        // Create group name editor for the create group modal
        let group_name_editor = ctx.add_typed_action_view(|ctx| {
            let appearance = Appearance::as_ref(ctx);
            let mut editor = EditorView::single_line(
                SingleLineEditorOptions {
                    text: TextOptions::ui_text(Some(appearance.ui_font_size()), appearance),
                    select_all_on_focus: true,
                    clear_selections_on_blur: true,
                    propagate_and_no_op_vertical_navigation_keys:
                        crate::editor::PropagateAndNoOpNavigationKeys::Always,
                    ..Default::default()
                },
                ctx,
            );
            editor.set_placeholder_text("输入工作群名称...", ctx);
            editor
        });

        // Subscribe to group name editor events to update create_group_form.group_name
        let group_name_editor_for_sub = group_name_editor.clone();
        ctx.subscribe_to_view(&group_name_editor, move |me, editor_view, event, ctx| {
            if matches!(event, EditorEvent::Edited(_)) {
                let text = editor_view.as_ref(ctx).buffer_text(ctx);
                me.create_group_form.group_name = text;
                // 关键：打字时 notify 让建群弹框重渲染——否则「创建」按钮的启用/禁用视觉
                // 与下面的 can_create 守卫停在打开时的陈旧值（false），导致填了名也点不动。
                ctx.notify();
            }
        });

        // NOTE: Removed AgentConversationsModel subscription to prevent potential infinite loops
        // and UI freezes. The agent group list is loaded from local JSON files and doesn't need
        // to refresh on every conversation change. If needed, add a manual refresh mechanism.
        // ctx.subscribe_to_model(
        //     &AgentConversationsModel::handle(ctx),
        //     |me, _, _event, ctx| {
        //         me.agent_group_sidebar_view.update(ctx, |view, ctx| {
        //             view.load_groups(ctx);
        //         });
        //     },
        // );

        // 会话设置视图（conversation_settings_view）连同其渲染链已随右侧改为群列表而退役，
        // 该视图从不被渲染/读取，故整块移除。

        Self {
            resizable_state_handle,
            close_button_mouse_state: Default::default(),
            file_navigation_button_mouse_state: Default::default(),
            #[cfg(feature = "local_fs")]
            open_repository_button,
            active_pane_group: None,
            working_directories_model,
            maximize_button,
            code_review_state,
            #[cfg(feature = "local_fs")]
            code_review_session_env: None,
            is_agent_management_view_open: false,
            panel_position: super::PanelPosition::Right,
            agent_group_sidebar_view,
            selected_group_id: None,
            selected_group_name: None,
            show_create_group_modal: false,
            renaming_group: None,
            create_group_form: create_group_modal::CreateGroupFormData::new(),
            group_name_editor,
            group_context_menu,
            show_group_context_menu: None,
            group_menu_anchor_id,
            collapsed: false,
        }
    }

    pub fn set_agent_management_view_open(&mut self, is_open: bool, ctx: &mut ViewContext<Self>) {
        self.is_agent_management_view_open = is_open;
        ctx.notify();
    }

    pub fn set_panel_position(
        &mut self,
        position: super::PanelPosition,
        ctx: &mut ViewContext<Self>,
    ) {
        self.panel_position = position;
        ctx.notify();
    }

    /// 切换折叠状态（参考 rakazo sidebar collapse）
    ///
    /// 注意：折叠态由 `render` 以固定 `COLLAPSED_SIDEBAR_WIDTH` 直接渲染，
    /// 不经过 `Resizable`（否则会被 clamp 回 `MIN_SIDEBAR_WIDTH`）。
    /// 因此这里只翻转标志，绝不 `set_size`，从而保留用户真实的展开宽度。
    pub fn toggle_collapsed(&mut self, ctx: &mut ViewContext<Self>) {
        self.collapsed = !self.collapsed;
        ctx.notify();
    }

    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    #[cfg(feature = "local_fs")]
    pub fn update_session_env(
        &mut self,
        is_remote: bool,
        is_wsl: bool,
        ctx: &mut ViewContext<Self>,
    ) {
        self.code_review_session_env = Some(CodeReviewSessionEnv { is_remote, is_wsl });
        ctx.notify();
    }

    pub fn selected_repo_path(&self) -> Option<&LocalOrRemotePath> {
        self.code_review_state
            .as_ref()
            .and_then(|s| s.selected_repo_path.as_ref())
    }

    #[cfg(feature = "local_fs")]
    pub fn update_selected_repo(
        &mut self,
        repo_path: LocalOrRemotePath,
        ctx: &mut ViewContext<Self>,
    ) {
        self.handle_action(
            &RightPanelAction::SelectRepo {
                repo_path,
                from_dropdown: false,
            },
            ctx,
        );
    }

    fn handle_working_directories_event(
        &mut self,
        event: &WorkingDirectoriesEvent,
        ctx: &mut ViewContext<Self>,
    ) {
        match event {
            WorkingDirectoriesEvent::RepositoriesChanged {
                pane_group_id,
                repositories,
            } => {
                let Some(active_pane_group) = &self.active_pane_group else {
                    return;
                };
                if active_pane_group.id() != *pane_group_id {
                    return;
                }
                let old_selected = self
                    .code_review_state
                    .as_ref()
                    .and_then(|s| s.selected_repo_path.clone());

                if let Some(state) = self.code_review_state.as_mut() {
                    state.set_available_repos(repositories.clone(), ctx);
                }

                let new_selected = self
                    .code_review_state
                    .as_ref()
                    .and_then(|s| s.selected_repo_path.clone());

                // Only close the old view if the selection actually changed.
                if old_selected != new_selected {
                    if let Some(old_path) = &old_selected {
                        self.close_code_review_view(*pane_group_id, old_path, ctx);
                    }
                }

                if let Some(path) = &new_selected {
                    self.ensure_code_review_view_exists(path, ctx);
                }

                self.recompute_terminal_availability(ctx);
                ctx.notify();
            }
            WorkingDirectoriesEvent::FocusedRepoChanged {
                pane_group_id,
                repository_terminal_map: _,
                focused_repo,
            } => {
                let Some(active_pane_group) = &self.active_pane_group else {
                    return;
                };
                if active_pane_group.id() != *pane_group_id {
                    return;
                }

                // When the focused terminal changes repos (via CD or pane focus),
                // update the dropdown to match the focused terminal's repo
                if let Some(state) = self.code_review_state.as_mut() {
                    state.set_focused_repo(focused_repo.clone(), ctx);
                }

                self.recompute_terminal_availability(ctx);
                ctx.notify();
            }
            _ => {}
        }
    }

    /// Handle events from the AgentGroupSidebarView (work group list)
    fn handle_agent_group_sidebar_event(
        &mut self,
        event: &AgentGroupSidebarAction,
        ctx: &mut ViewContext<Self>,
    ) {
        match event {
            AgentGroupSidebarAction::ToggleGroup { group_id } => {
                log::info!("Right panel: toggled group {:?}", group_id);
                // 展开/收起由 agent_group_sidebar_view 自己处理
            }
            AgentGroupSidebarAction::SelectGroup { group_id } => {
                log::info!("Right panel: selected group {:?}", group_id);
                // 从 sidebar 获取群名称并打开协作视图
                let group_name = self.agent_group_sidebar_view.as_ref(ctx).groups
                    .iter()
                    .find(|g| g.group_id == *group_id)
                    .map(|g| g.name.clone())
                    .unwrap_or_else(|| group_id.clone());
                ctx.emit(RightPanelEvent::OpenAgentGroup {
                    group_id: group_id.clone(),
                    group_name,
                });
            }
            AgentGroupSidebarAction::SelectTask { group_id, task_id } => {
                log::info!("Right panel: selected task {:?} in group {:?}", task_id, group_id);
                // 从 sidebar 获取群名称并打开协作视图
                let group_name = self.agent_group_sidebar_view.as_ref(ctx).groups
                    .iter()
                    .find(|g| g.group_id == *group_id)
                    .map(|g| g.name.clone())
                    .unwrap_or_else(|| group_id.clone());
                ctx.emit(RightPanelEvent::OpenAgentGroup {
                    group_id: group_id.clone(),
                    group_name,
                });
            }
            AgentGroupSidebarAction::NewGroup => {
                log::info!("Right panel: create new group requested (open modal)");
                self.show_create_group_modal = true;
                ctx.focus(&self.group_name_editor);
                ctx.notify();
            }
            // U2b：`NewTask` 分支已删除 —— 它派的是全仓未注册的全局 action 名
            // （`root_view:workspace_action`），框架对未注册名**静默 return 且不写 warn**，
            // 所以"新建任务"点了永远没反应。任务由群内 @派工产生，见 active_tasks。
            AgentGroupSidebarAction::SearchQueryChanged(query) => {
                log::info!("Right panel: agent group search query changed to {:?}", query);
                self.agent_group_sidebar_view.update(ctx, |view, ctx| {
                    view.search_query = query.clone();
                });
            }
            AgentGroupSidebarAction::ContextMenuAction(menu_action) => {
                log::info!("Right panel: context menu action {:?}", menu_action);
                match menu_action {
                    crate::workspace::view::agent_group_sidebar::AgentGroupContextMenuAction::ShowMenu { group_id, position } => {
                        log::info!("Right panel: show context menu for group {:?}", group_id);
                        // 空白处右键（group_id 为空）只给「新建群 + 刷新」；
                        // 群项右键（group_id 非空）给「新建群 / 编辑群 / 删除群 / 设置」。
                        let mut menu_items = vec![
                            MenuItemFields::new("新建群")
                                .with_on_select_action(RightPanelAction::GroupContextMenu { action: AgentGroupContextMenuAction::NewGroup })
                                .into_item(),
                        ];
                        if !group_id.is_empty() {
                            menu_items.push(
                                MenuItemFields::new("编辑群")
                                    .with_on_select_action(RightPanelAction::GroupContextMenu { action: AgentGroupContextMenuAction::EditGroup { group_id: group_id.clone() } })
                                    .into_item(),
                            );
                            menu_items.push(MenuItem::Separator);
                            menu_items.push(
                                MenuItemFields::new("删除群")
                                    .with_on_select_action(RightPanelAction::GroupContextMenu { action: AgentGroupContextMenuAction::DeleteGroup { group_id: group_id.clone() } })
                                    .into_item(),
                            );
                            // C1：去掉撒谎的「设置」项（原 handler 只选中+展开，无面板）。
                            // 群改名保留在「编辑/改名」；群描述(F4)已迁进群 tab 的设置条。
                        }
                        ctx.update_view(&self.group_context_menu, |menu, view_ctx| {
                            menu.set_items(menu_items, view_ctx);
                        });
                        // U4：全局指针坐标 → 相对本面板偏移（减去面板 bounds 原点）。
                        // 与左栏共用 `workspace::view::context_menu_offset`，避免两处口径漂移。
                        let panel_origin = ctx
                            .element_position_by_id(&self.group_menu_anchor_id)
                            .map(|b| (b.origin().x(), b.origin().y()));
                        let offset =
                            crate::workspace::view::context_menu_offset(*position, panel_origin);
                        self.show_group_context_menu = Some(GroupMenuState { offset });
                        ctx.focus(&self.group_context_menu);
                        ctx.notify();
                    }
                    _ => {
                        log::info!("Right panel: other context menu action");
                    }
                }
                ctx.notify();
            }
        }
    }

    pub fn set_active_pane_group(
        &mut self,
        pane_group: ViewHandle<PaneGroup>,
        working_directories_model: &ModelHandle<WorkingDirectoriesModel>,
        ctx: &mut ViewContext<Self>,
    ) {
        let pane_group_id = pane_group.id();

        // Subscribe to pane group events so we can recompute terminal
        // availability when terminal state changes (e.g. command
        // starts/finishes).
        ctx.subscribe_to_view(&pane_group, |me, _, event, ctx| {
            if matches!(event, PaneGroupEvent::TerminalViewStateChanged) {
                me.recompute_terminal_availability(ctx);
            } else if matches!(event, PaneGroupEvent::ActiveSessionChanged) {
                // C6（最低风险方案，经用户选择）：切 tab / 换焦点时重载群列表，
                // 让跨 pane 的建群/删群/改名/成员与状态变化"切回来即见"。
                // 刻意不新建"每次会话变更就扫盘"的订阅（右栏当年正因它死锁/冻结被移除，
                // 见本文件 612-614 注释）；这里只在**用户交互触发的激活变化**时 pull 一次名册，
                // 不订阅任何由 render 派生的事件，从根上不形成自激环。
                me.agent_group_sidebar_view.update(ctx, |view, view_ctx| {
                    view.load_groups(view_ctx);
                    view_ctx.notify();
                });
            }
        });

        self.active_pane_group = Some(pane_group);

        if let Some(state) = &mut self.code_review_state {
            let (active_repositories, saved_selection) =
                working_directories_model.read(ctx, |model, _| {
                    let repos: Vec<LocalOrRemotePath> = model
                        .most_recent_repositories_for_pane_group(pane_group_id)
                        .map(|repos| repos.collect())
                        .unwrap_or_default();
                    let saved = model.get_selected_review_repo(pane_group_id).cloned();
                    (repos, saved)
                });

            // Replace the carried-over selection from a different pane group
            // with whatever was saved for this pane group (if anything). This
            // ensures `set_available_repos` either keeps the saved selection
            // (when it's still in the repo list) or falls back to auto-selecting
            // the first repo, instead of preserving the previous tab's repo.
            state.selected_repo_path = saved_selection;
            state.set_available_repos(active_repositories, ctx);
        }

        let selected = self
            .code_review_state
            .as_ref()
            .and_then(|s| s.selected_repo_path.clone());

        if let Some(selected) = &selected {
            self.ensure_code_review_view_exists(selected, ctx);
        }

        let is_maximized = self.is_maximized(ctx);
        self.set_maximized(is_maximized, ctx);

        ctx.notify();
    }

    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    /// Will only update repo_path if one is not already set
    pub fn open_code_review(
        &mut self,
        repo_path: Option<LocalOrRemotePath>,
        diff_state_model: ModelHandle<DiffStateModel>,
        terminal_view: WeakViewHandle<TerminalView>,
        ctx: &mut ViewContext<Self>,
    ) {
        let Some(repo_dropdown_state) = &mut self.code_review_state else {
            return;
        };
        let (Some(repo_path), Some(active_pane_group)) = (&repo_path, &self.active_pane_group)
        else {
            return;
        };
        if repo_path.is_remote() && !false {
            return;
        }
        let pane_group_id = active_pane_group.id();

        if repo_dropdown_state.selected_repo_path.is_none() {
            repo_dropdown_state.set_selected_repo(repo_path.clone(), ctx);
        }
        // Check if we already have a cached CodeReviewView
        let working_directories_model = self.working_directories_model.clone();
        let existing_view = working_directories_model
            .as_ref(ctx)
            .get_code_review_view(pane_group_id, repo_path);
        if let Some(view) = existing_view {
            view.update(ctx, |view, ctx| {
                view.set_terminal_view(terminal_view);
                view.on_open(ctx);
            });
            self.recompute_terminal_availability(ctx);
        } else if let Some(view) = self.create_code_review_view(
            repo_path,
            diff_state_model.clone(),
            pane_group_id,
            terminal_view.clone(),
            ctx,
        ) {
            view.update(ctx, |view, ctx| {
                view.on_open(ctx);
            });
            self.recompute_terminal_availability(ctx);
        };
        ctx.notify();
    }

    /// Closes the CodeReviewView for the given pane group and repo path (if any)
    /// by calling on_close. This stops event subscriptions and background work.
    fn close_code_review_view(
        &self,
        pane_group_id: EntityId,
        repo_path: &LocalOrRemotePath,
        ctx: &mut ViewContext<Self>,
    ) {
        if let Some(code_review_view) = self
            .working_directories_model
            .as_ref(ctx)
            .get_code_review_view(pane_group_id, repo_path)
        {
            code_review_view.update(ctx, |view, ctx| {
                view.on_close(ctx);
            });
        }
    }

    /// Closes the currently active CodeReviewView (if any) by calling on_close.
    fn close_active_code_review_view(&self, ctx: &mut ViewContext<Self>) {
        let Some(state) = &self.code_review_state else {
            return;
        };
        let (Some(repo_path), Some(pane_group)) =
            (&state.selected_repo_path, &self.active_pane_group)
        else {
            return;
        };
        self.close_code_review_view(pane_group.id(), repo_path, ctx);
    }

    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    pub fn close_code_review(&mut self, ctx: &mut ViewContext<Self>) {
        self.close_active_code_review_view(ctx);

        // Views are cached in WorkingDirectoriesModel, so we just update the UI state
        if let Some(code_review_state) = &mut self.code_review_state {
            code_review_state.selected_repo_path = None;
        }
        ctx.notify();
    }

    fn render_repo_dropdown(&self) -> Option<Box<dyn Element>> {
        let Some(state) = &self.code_review_state else {
            return None;
        };
        if state.available_repos.len() <= 1 {
            return None;
        }
        Some(
            Container::new(
                ConstrainedBox::new(ChildView::new(&state.dropdown).finish())
                    .with_max_width(300.)
                    .finish(),
            )
            .with_margin_right(4.)
            .finish(),
        )
    }

    fn close_button(&self, appearance: &Appearance, app: &AppContext) -> Box<dyn Element> {
        let ui_builder = appearance.ui_builder().clone();
        let tooltip_keybinding =
            keybinding_name_to_display_string(TOGGLE_RIGHT_PANEL_BINDING_NAME, app);

        let tooltip = if let Some(keybinding) = tooltip_keybinding {
            ui_builder
                .tool_tip_with_sublabel("Close panel".to_string(), keybinding)
                .build()
                .finish()
        } else {
            ui_builder
                .tool_tip("Close panel".to_string())
                .build()
                .finish()
        };

        let icon_color = appearance
            .theme()
            .sub_text_color(appearance.theme().background());
        icon_button_with_color(
            appearance,
            icons::Icon::X,
            false,
            self.close_button_mouse_state.clone(),
            icon_color,
        )
        .with_tooltip(move || tooltip)
        .build()
        .on_click(move |ctx, _, _| {
            ctx.dispatch_typed_action(WorkspaceAction::ToggleRightPanel);
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }

    fn render_simple_header(&self, close_button: Box<dyn Element>) -> Box<dyn Element> {
        let left_spacer = Box::new(Shrinkable::new(1.0, Empty::new().finish()));
        Container::new(
            ConstrainedBox::new(
                Flex::row()
                    .with_child(left_spacer)
                    .with_children(vec![close_button])
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .finish(),
            )
            .with_height(PANE_HEADER_HEIGHT)
            .finish(),
        )
        .with_padding_left(16.)
        .with_padding_right(HEADER_EDGE_PADDING)
        .finish()
    }

    fn render_panel_content(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();

        // 折叠时只显示工具栏（群创建入口已收敛到右键菜单，不再露出「新建」按钮）
        if self.collapsed {
            return Container::new(
                Flex::column()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_spacing(8.0)
                    .with_child(self.render_refresh_button_small(appearance))
                    .finish(),
            )
            .with_background(theme.surface_1())
            .with_padding_top(8.0)
            .finish();
        }

        // 始终显示工作群侧边栏（OpenBot 风格）
        let header = self.render_conversation_header(appearance, app);
        let sidebar = ChildView::new(&self.agent_group_sidebar_view).finish();

        Flex::column()
            .with_child(header)
            .with_child(Shrinkable::new(1.0, sidebar).finish())
            .finish()
    }

    /// 渲染右侧面板头部（OpenBot 风格的刘海屏）
    fn render_conversation_header(&self, appearance: &Appearance, app: &AppContext) -> Box<dyn Element> {
        let theme = appearance.theme();
        let sub_text_color = theme.sub_text_color(theme.background());
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        // 左侧：标题 + 副标题
        let title_section = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_spacing(2.0)
            .with_child(
                Text::new_inline(
                    "工作群".to_string(),
                    font_family,
                    font_size + 2.0,
                )
                .with_style(Properties::default().weight(Weight::Bold))
                .with_color(theme.main_text_color(theme.background()).into())
                .finish(),
            )
            .with_child(
                Text::new_inline(
                    "管理工作组和成员".to_string(),
                    font_family,
                    font_size - 2.0,
                )
                .with_color(sub_text_color.into())
                .finish(),
            )
            .finish();

        // 右侧：操作按钮组（群创建入口收敛到右键菜单，头部不再露出「新建群」按钮）
        let actions_section = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(8.0)
            .with_child(self.render_refresh_button_small(appearance))
            .with_child(self.close_button(appearance, app))
            .finish();

        Container::new(
            ConstrainedBox::new(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(title_section)
                    .with_child(actions_section)
                    .finish(),
            )
            .with_height(PANE_HEADER_HEIGHT)
            .finish(),
        )
        .with_padding_left(16.)
        .with_padding_right(HEADER_EDGE_PADDING)
        .finish()
    }

    /// 渲染创建群模态框
    fn render_create_group_modal(&self, appearance: &Appearance, app: &AppContext) -> Box<dyn Element> {
        let theme = appearance.theme();

        // 卡片内容
        let modal_content = Container::new(
            Flex::column()
                .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
                .with_spacing(16.0)
                .with_child(self.render_modal_header(appearance))
                .with_child(self.render_modal_name_input(appearance))
                .with_child(self.render_modal_agent_selection(appearance))
                .with_child(self.render_modal_buttons(appearance))
                .finish(),
        )
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(12.0)))
        .with_background(theme.surface_1())
        .with_border(Border::all(1.0).with_border_fill(theme.surface_overlay_1()))
        .with_padding(Padding::uniform(20.0))
        .finish();

        // 规范模态（对齐 create_agent_dialog）：卡片定宽 440，内部以「整窗为基准」居中定位。
        // 根元素铺满窗口做半透明遮罩 → 盖全窗、居中、拦背后点击。之前的 Stack{Empty遮罩+Flex居中}
        // 写法：Empty 遮罩是 0 尺寸不铺满、Flex 又被右栏列宽裁到 280px，导致「弹框不在中间」，故重写。
        let card = ConstrainedBox::new(modal_content)
            .with_width(440.)
            .finish();

        let mut stack = Stack::new();
        stack.add_positioned_child(
            card,
            cuteui::elements::OffsetPositioning::offset_from_parent(
                pathfinder_geometry::vector::vec2f(0., 0.),
                cuteui::elements::ParentOffsetBounds::WindowByPosition,
                cuteui::elements::ParentAnchor::Center,
                cuteui::elements::ChildAnchor::Center,
            ),
        );

        cuteui::elements::Container::new(
            cuteui::elements::Align::new(stack.finish()).finish(),
        )
        .with_background_color(cute_core::ui::theme::Fill::blur().into())
        .with_corner_radius(app.windows().window_corner_radius())
        .finish()
    }

    fn render_modal_header(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        Text::new_inline(
            "创建工作群",
            font_family,
            font_size + 4.0,
        )
        .with_style(Properties::default().weight(Weight::Bold))
        .with_color(theme.main_text_color(theme.background()).into())
        .finish()
    }

    fn render_modal_name_input(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_spacing(8.0)
            .with_child(
                Text::new_inline(
                    "群名称 *",
                    font_family,
                    font_size - 2.0,
                )
                .with_color(theme.main_text_color(theme.background()).into())
                .finish(),
            )
            .with_child(
                TextInput::new(
                    self.group_name_editor.clone(),
                    UiComponentStyles::default()
                        .set_background(theme.surface_overlay_1().into())
                        .set_border_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                        .set_border_width(1.0)
                        .set_border_color(theme.surface_overlay_2().into())
                        .set_height(38.0)
                        .set_padding(cuteui::ui_components::components::Coords {
                            left: 12.0,
                            top: 0.0,
                            right: 12.0,
                            bottom: 0.0,
                        }),
                )
                .build()
                .finish(),
            )
            .finish()
    }

    fn render_modal_agent_selection(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_spacing(8.0)
            .with_child(
                Text::new_inline(
                    format!("选择成员 (已选 {} 个)", self.create_group_form.selected_agents.len()),
                    font_family,
                    font_size - 2.0,
                )
                .with_color(theme.sub_text_color(theme.background()).into())
                .finish(),
            )
            .with_child(
                ClippedScrollable::vertical(
                    ClippedScrollStateHandle::default(),
                    self.render_agent_list_for_modal(appearance),
                    ScrollbarWidth::Custom(4.0),
                    theme.nonactive_ui_detail().into(),
                    theme.active_ui_detail().into(),
                    Fill::None,
                )
                .with_overlayed_scrollbar()
                .finish(),
            )
            .finish()
    }

    fn render_agent_list_for_modal(&self, appearance: &Appearance) -> Box<dyn Element> {
        // 从真实数据源获取 Agent 列表
        let agents = cute_agent_group::AgentStorage::load_all();

        if agents.is_empty() {
            let theme = appearance.theme();
            let font_family = appearance.ui_font_family();
            let font_size = appearance.ui_font_size();
            return Container::new(
                Text::new_inline("暂无可用 Agent，请先创建", font_family, font_size)
                    .with_color(theme.sub_text_color(theme.background()).into())
                    .finish()
            )
            .with_horizontal_padding(12.0)
            .with_vertical_padding(16.0)
            .finish();
        }

        Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_spacing(4.0)
            .with_children(
                agents.iter().map(|agent| {
                    self.render_modal_agent_item(&agent.id, &agent.name, &agent.model, appearance)
                }).collect::<Vec<_>>(),
            )
            .finish()
    }

    fn render_modal_agent_item(&self, agent_id: &str, agent_name: &str, harness_type: &str, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();
        let is_selected = self.create_group_form.selected_agents.contains(agent_id);

        let initial = agent_name.chars().next().unwrap_or('?').to_uppercase().to_string();
        let avatar = Container::new(
            Text::new_inline(initial, font_family, font_size - 2.0)
                .with_color(ColorU::white().into())
                .finish(),
        )
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(12.0)))
        .with_background(theme.accent())
        .with_uniform_padding(8.0)
        .finish();

        let checkbox = if is_selected {
            Container::new(
                Text::new_inline("✓", font_family, font_size - 2.0)
                    .with_color(ColorU::white().into())
                    .finish(),
            )
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.0)))
            .with_background(theme.accent())
            .with_uniform_padding(4.0)
            .finish()
        } else {
            Container::new(Empty::new().finish())
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.0)))
                .with_border(Border::all(1.0).with_border_fill(theme.surface_overlay_2()))
                .with_uniform_padding(4.0)
                .finish()
        };

        Hoverable::new(
            MouseStateHandle::default(),
            move |_| {
                Container::new(
                    Flex::row()
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_spacing(10.0)
                        .with_child(avatar)
                        .with_child(
                            Flex::column()
                                .with_cross_axis_alignment(CrossAxisAlignment::Start)
                                .with_spacing(2.0)
                                .with_child(
                                    Text::new_inline(
                                        agent_name.to_string(),
                                        font_family,
                                        font_size - 2.0,
                                    )
                                    .with_color(theme.main_text_color(theme.background()).into())
                                    .finish(),
                                )
                                .with_child(
                                    Text::new_inline(
                                        harness_type.to_string(),
                                        font_family,
                                        font_size - 4.0,
                                    )
                                    .with_color(theme.sub_text_color(theme.background()).into())
                                    .finish(),
                                )
                                .finish(),
                        )
                        .with_child(Shrinkable::new(1.0, Empty::new().finish()).finish())
                        .with_child(checkbox)
                        .finish(),
                )
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                .with_horizontal_padding(10.0)
                .with_vertical_padding(8.0)
                .with_background(if is_selected {
                    theme.surface_overlay_2()
                } else {
                    theme.surface_overlay_1()
                })
                .finish()
            },
        )
        .on_click({
            let agent_id = agent_id.to_string();
            move |ctx, _, _| {
                ctx.dispatch_typed_action(RightPanelAction::ToggleAgentInCreateForm(agent_id.clone()));
            }
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }

    fn render_modal_buttons(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();
        let can_create = self.create_group_form.can_create();

        Flex::row()
            .with_main_axis_alignment(MainAxisAlignment::End)
            .with_spacing(12.0)
            .with_child(
                Hoverable::new(
                    MouseStateHandle::default(),
                    move |_| {
                        Container::new(
                            Text::new_inline("取消", font_family, font_size - 2.0)
                                .with_color(theme.sub_text_color(theme.background()).into())
                                .finish(),
                        )
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                        .with_horizontal_padding(16.0)
                        .with_vertical_padding(8.0)
                        .with_background(theme.surface_overlay_1())
                        .finish()
                    },
                )
                .on_click(|ctx, _, _| {
                    ctx.dispatch_typed_action(RightPanelAction::CancelCreateGroup);
                })
                .with_cursor(Cursor::PointingHand)
                .finish(),
            )
            .with_child(
                Hoverable::new(
                    MouseStateHandle::default(),
                    move |_| {
                        Container::new(
                            Text::new_inline("创建", font_family, font_size - 2.0)
                                .with_color(if can_create {
                                    ColorU::white().into()
                                } else {
                                    theme.sub_text_color(theme.background()).into()
                                })
                                .finish(),
                        )
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                        .with_horizontal_padding(16.0)
                        .with_vertical_padding(8.0)
                        .with_background(if can_create {
                            theme.accent()
                        } else {
                            theme.surface_overlay_1()
                        })
                        .finish()
                    },
                )
                // 关键：不能在此判断 can_create——按钮闭包在 render 时捕获该值，而打字/选成员
                // 若不重渲染本弹框（见上面的 notify），捕获值永远是打开时的 false，导致点击
                // 永不派发（与「创建 Agent」对话框同款陈旧闭包陷阱）。改为始终派发，
                // 由 handle_action(ConfirmCreateGroup) 用实时表单判空/判成员拦截，空名被
                // 后端 Err 拒绝并保留弹框。
                .on_click(move |ctx, _, _| {
                    ctx.dispatch_typed_action(RightPanelAction::ConfirmCreateGroup);
                })
                .with_cursor(Cursor::PointingHand)
                .finish(),
            )
            .finish()
    }

    /// 渲染"刷新"按钮（小号，用于头部）
    fn render_refresh_button_small(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        Hoverable::new(
            MouseStateHandle::default(),
            move |_| {
                Container::new(
                    Text::new_inline("↻", font_family, font_size)
                        .with_color(theme.sub_text_color(theme.background()).into())
                        .finish(),
                )
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                .with_background(theme.surface_overlay_1())
                .with_uniform_padding(6.0)
                .finish()
            },
        )
        .on_click(|ctx, _, _| {
            log::info!("请求刷新工作群列表");
            ctx.dispatch_typed_action(RightPanelAction::RefreshGroups);
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }

    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    fn render_maximize_pane_button(&self) -> Box<dyn Element> {
        ConstrainedBox::new(ChildView::new(&self.maximize_button).finish())
            .with_height(cute_core::ui::icons::ICON_DIMENSIONS)
            .with_width(cute_core::ui::icons::ICON_DIMENSIONS)
            .finish()
    }

    fn render_header(
        &self,
        code_review_view: &ViewHandle<CodeReviewView>,
        appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let sub_text_color = theme.sub_text_color(theme.background());

        let crv = code_review_view.as_ref(app);
        let repo_path = crv.repo_path();
        let branch_name = crv
            .diff_state_model()
            .read(app, |model, ctx| model.get_current_branch_name(ctx));
        let diff_stats = crv.loaded_diff_stats();

        let repo_path_element = repo_path.map(|repo_path| {
            let display_path = display_path_with_host(repo_path, true, app);
            Container::new(
                Text::new_inline(
                    format!("{display_path}:"),
                    appearance.ui_font_family(),
                    appearance.ui_font_size(),
                )
                .with_style(Properties::default().weight(Weight::Semibold))
                .with_color(sub_text_color.into())
                .finish(),
            )
            .with_margin_right(4.)
            .finish()
        });

        let branch_name_element = branch_name.map(|name| {
            Container::new(
                Text::new_inline(name, appearance.ui_font_family(), appearance.ui_font_size())
                    .with_style(Properties::default().weight(Weight::Semibold))
                    .with_color(sub_text_color.into())
                    .finish(),
            )
            .with_margin_right(8.)
            .finish()
        });

        let stats_element =
            diff_stats.map(|stats| CodeReviewView::render_diff_stats(&stats, appearance));

        let close_button = self.close_button(appearance, app);

        let mut left_section = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_main_axis_size(MainAxisSize::Max);
        if let Some(repo_path_el) = repo_path_element {
            left_section.add_child(repo_path_el);
        }
        if let Some(branch_el) = branch_name_element {
            left_section.add_child(Shrinkable::new(100.0, branch_el).finish());
        }
        if let Some(stats) = stats_element {
            left_section.add_child(stats);
        }

        let mut right_section = Vec::new();
        if let Some(repo_dropdown) = self.render_repo_dropdown() {
            right_section.push(repo_dropdown);
        }
        right_section.push(self.render_maximize_pane_button());
        right_section.push(close_button);

        Container::new(
            ConstrainedBox::new(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(
                        Clipped::new(Shrinkable::new(1.0, left_section.finish()).finish()).finish(),
                    )
                    .with_children(right_section)
                    .finish(),
            )
            .with_height(PANE_HEADER_HEIGHT)
            .finish(),
        )
        .with_padding_left(CONTENT_LEFT_MARGIN)
        .with_padding_right(CONTENT_RIGHT_MARGIN)
        .finish()
    }

    /// Legacy header layout: "Code review" title + file nav button.
    fn render_header_legacy(&self, appearance: &Appearance, app: &AppContext) -> Box<dyn Element> {
        let file_navigation_button = {
            let current_code_review_view = self
                .code_review_state
                .as_ref()
                .and_then(|state| state.selected_repo_path.as_ref())
                .and_then(|repo_path| {
                    self.active_pane_group.as_ref().and_then(|pane_group| {
                        let pane_group_id = pane_group.id();
                        self.working_directories_model
                            .as_ref(app)
                            .get_code_review_view(pane_group_id, repo_path)
                    })
                });

            let has_files = current_code_review_view
                .as_ref()
                .map(|view: &ViewHandle<CodeReviewView>| view.as_ref(app).has_file_states())
                .unwrap_or(false);

            let file_sidebar_expanded = current_code_review_view
                .as_ref()
                .map(|view| view.as_ref(app).file_sidebar_expanded())
                .unwrap_or(false);

            if has_files {
                Some(render_file_navigation_button(
                    appearance,
                    file_sidebar_expanded,
                    self.file_navigation_button_mouse_state.clone(),
                    |ctx| {
                        ctx.dispatch_typed_action(RightPanelAction::ToggleFileSidebar);
                    },
                ))
            } else {
                None
            }
        };

        let theme = appearance.theme();
        let sub_text_color = theme.sub_text_color(theme.background());

        let title = Shrinkable::new(
            1.0,
            Text::new_inline("Code review".to_string(), appearance.ui_font_family(), 12.)
                .with_style(Properties::default().weight(Weight::Bold))
                .with_color(sub_text_color.into())
                .finish(),
        )
        .finish();

        let close_button = self.close_button(appearance, app);

        let mut left_section = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_main_axis_size(MainAxisSize::Max);
        let has_nav_button = file_navigation_button.is_some();
        if let Some(nav_button) = file_navigation_button {
            left_section.add_child(nav_button);
        }
        left_section.add_child(title);

        let mut right_section = Vec::new();
        if let Some(repo_dropdown) = self.render_repo_dropdown() {
            right_section.push(repo_dropdown);
        }
        right_section.push(self.render_maximize_pane_button());
        right_section.push(close_button);

        let left_padding = if has_nav_button { 12. } else { 16. };

        Container::new(
            ConstrainedBox::new(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(Box::new(Shrinkable::new(1.0, left_section.finish())))
                    .with_children(right_section)
                    .finish(),
            )
            .with_height(PANE_HEADER_HEIGHT)
            .finish(),
        )
        .with_padding_left(left_padding)
        .with_padding_right(HEADER_EDGE_PADDING)
        .finish()
    }

    pub fn set_maximized(&mut self, is_maximized: bool, ctx: &mut ViewContext<Self>) {
        let (icon, tooltip) = if is_maximized {
            (Icon::Minimize, "Minimize")
        } else {
            (Icon::Maximize, "Maximize")
        };

        self.maximize_button.update(ctx, |button, ctx| {
            let mut new_button = ActionButton::new("", PaneHeaderTheme)
                .with_icon(icon)
                .with_tooltip(tooltip)
                .with_tooltip_positioning_provider(Arc::new(MenuPositioning::BelowInputBox))
                .on_click(|ctx| {
                    ctx.dispatch_typed_action(RightPanelAction::ToggleMaximize);
                });

            if let Some(keybinding_label) = keybinding_name_to_display_string(
                "workspace:toggle_maximize_code_review_panel",
                ctx,
            ) {
                new_button = new_button.with_tooltip_sublabel(keybinding_label);
            }

            *button = new_button;
            ctx.notify();
        });

        // Propagate maximize state to the active code review view's file sidebar
        if let Some(code_review_view) = self.get_active_code_review_view(ctx) {
            code_review_view.update(ctx, |view, ctx| {
                view.handle_maximization_toggle(is_maximized, ctx);
            });
        }
    }

    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    pub fn focus_active_code_review_view(&self, ctx: &mut ViewContext<Self>) {
        let Some(state) = &self.code_review_state else {
            return;
        };
        let Some(selected_repo_path) = &state.selected_repo_path else {
            return;
        };
        let Some(active_pane_group) = &self.active_pane_group else {
            return;
        };
        let pane_group_id = active_pane_group.id();
        if let Some(code_review_view) = self
            .working_directories_model
            .as_ref(ctx)
            .get_code_review_view(pane_group_id, selected_repo_path)
        {
            ctx.focus(&code_review_view);
        }
    }

    fn get_active_code_review_view(&self, ctx: &AppContext) -> Option<ViewHandle<CodeReviewView>> {
        let state = self.code_review_state.as_ref()?;
        let selected_repo_path = state.selected_repo_path.as_ref()?;
        let active_pane_group = self.active_pane_group.as_ref()?;
        let pane_group_id = active_pane_group.id();
        self.working_directories_model
            .as_ref(ctx)
            .get_code_review_view(pane_group_id, selected_repo_path)
    }

    fn is_maximized(&self, app: &AppContext) -> bool {
        self.active_pane_group
            .as_ref()
            .map(|pane_group| pane_group.as_ref(app).is_right_panel_maximized)
            .unwrap_or(false)
    }

    fn create_code_review_view(
        &self,
        repo_path: &LocalOrRemotePath,
        diff_state_model: ModelHandle<DiffStateModel>,
        pane_group_id: EntityId,
        terminal_view: WeakViewHandle<TerminalView>,
        ctx: &mut ViewContext<Self>,
    ) -> Option<ViewHandle<CodeReviewView>> {
        // Early check: if pane group has no active repositories, don't create a view.
        // Remote repos require the RemoteCodeReview feature flag; local repos go
        // through the active-repos check.
        let has_active_repos = if repo_path.is_remote() {
            false
        } else {
            self.working_directories_model
                .as_ref(ctx)
                .most_recent_repositories_for_pane_group(pane_group_id)
                .is_some_and(|mut repos| repos.any(|r| &r == repo_path))
        };

        if !has_active_repos {
            return None;
        }

        let diff_state_model_clone = diff_state_model.clone();
        let code_review_comment_batch =
            self.working_directories_model
                .update(ctx, |working_directories, ctx| {
                    working_directories.get_or_create_code_review_comments(repo_path, ctx)
                });
        let code_review_view = ctx.add_typed_action_view(|ctx| {
            CodeReviewView::new(
                Some(repo_path.clone()),
                diff_state_model_clone,
                code_review_comment_batch,
                Some(terminal_view),
                ctx,
            )
        });

        // Store in cache
        self.working_directories_model.update(ctx, |model, _ctx| {
            model.store_code_review_view(
                pane_group_id,
                repo_path.clone(),
                code_review_view.clone(),
            );
        });

        ctx.subscribe_to_model(&diff_state_model, |_me, _, _event, ctx| {
            ctx.notify();
        });

        ctx.subscribe_to_view(&code_review_view, |me, code_review, event, ctx| {
            match event {
                CodeReviewViewEvent::ReviewSubmitted => {
                    if me.is_maximized(ctx) {
                        me.handle_action(&RightPanelAction::ToggleMaximize, ctx);
                    }
                }
                CodeReviewViewEvent::SubmitReviewComments {
                    comments,
                    repo_path,
                } => {
                    Self::route_review_comments(me, &code_review, comments.clone(), repo_path, ctx);
                }
                #[cfg(feature = "local_fs")]
                CodeReviewViewEvent::OpenFileWithTarget {
                    path,
                    target,
                    line_col,
                } => {
                    ctx.emit(RightPanelEvent::OpenFileWithTarget {
                        path: path.clone(),
                        target: target.clone(),
                        line_col: *line_col,
                    });
                }
                CodeReviewViewEvent::OpenFileInNewTab {
                    path,
                    line_and_column,
                } => {
                    ctx.emit(RightPanelEvent::OpenFileInNewTab {
                        path: path.clone(),
                        line_and_column: *line_and_column,
                    });
                }
                #[cfg(not(target_family = "wasm"))]
                CodeReviewViewEvent::OpenLspLogs { log_path } => {
                    ctx.emit(RightPanelEvent::OpenLspLogs {
                        log_path: log_path.clone(),
                    });
                }
                _ => {}
            }
            ctx.notify();
        });

        Some(code_review_view)
    }

    /// Routes review comments to the best available terminal.
    /// Tries the preferred terminal first, then falls back to other terminals
    /// in the same repo working directory.
    fn route_review_comments(
        &mut self,
        code_review_view: &ViewHandle<CodeReviewView>,
        comments: AgentReviewCommentBatch,
        repo_path: &LocalOrRemotePath,
        ctx: &mut ViewContext<Self>,
    ) {
        let Some(pane_group) = &self.active_pane_group else {
            code_review_view.update(ctx, |view, ctx| {
                view.handle_review_submission_result(ReviewSubmissionResult::Error, ctx);
            });
            return;
        };

        let ai_enabled = AISettings::as_ref(ctx).is_any_ai_enabled(ctx);
        let chosen = self.find_review_terminal(pane_group, repo_path, ai_enabled, ctx);

        let Some(terminal_view) = chosen else {
            log::warn!("No available terminal found for submitting review comments");
            code_review_view.update(ctx, |view, ctx| {
                view.handle_review_submission_result(ReviewSubmissionResult::Error, ctx);
            });
            return;
        };

        let comment_count = comments.comments.len();
        let file_count = comments
            .comments
            .iter()
            .filter_map(|c| {
                c.target
                    .absolute_file_path()
                    .map(LocalOrRemotePath::display_path)
            })
            .collect::<std::collections::HashSet<_>>()
            .len();

        let active_cli_agent = terminal_view.read(ctx, |t, ctx| t.active_cli_agent(ctx));

        let (result, destination) = if active_cli_agent.is_some() {
            let r = terminal_view.update(ctx, |terminal, ctx| {
                terminal.send_review_to_cli_agent_or_rich_input(&comments, ctx)
            });
            let dest = if terminal_view.read(ctx, |t, ctx| t.is_cli_agent_rich_input_open(ctx)) {
                CodeReviewContextDestination::RichInput
            } else {
                CodeReviewContextDestination::Pty
            };
            (r, dest)
        } else {
            let r = terminal_view.update(ctx, |terminal, ctx| {
                terminal.send_inline_review(comments, ctx)
            });
            (r, CodeReviewContextDestination::AgentReview)
        };

        if let Err(err) = &result {
            log::error!("Failed to submit review comments to terminal: {err}");
        }

        let submission_result = if result.is_ok() {
            ReviewSubmissionResult::Success {
                comment_count,
                file_count,
                destination,
            }
        } else {
            ReviewSubmissionResult::Error
        };

        code_review_view.update(ctx, |view, ctx| {
            view.handle_review_submission_result(submission_result, ctx);
        });
    }

    fn format_optional_path(path: Option<&Path>) -> String {
        path.map(|path| path.display().to_string())
            .unwrap_or_else(|| "<none>".to_string())
    }

    fn format_optional_location(path: Option<&LocalOrRemotePath>) -> String {
        path.map(LocalOrRemotePath::display_path)
            .unwrap_or_else(|| "<none>".to_string())
    }

    fn review_terminal_status(
        tv: &ViewHandle<TerminalView>,
        repo_path: Option<&LocalOrRemotePath>,
        ai_enabled: bool,
        ctx: &AppContext,
    ) -> ReviewTerminalStatus {
        tv.read(ctx, |t, ctx| {
            let active_session_path = t.active_session_path_if_local(ctx);
            let current_repo_path = t.current_repo_path().cloned();
            let active_cli_agent = t.active_cli_agent(ctx).map(|agent| format!("{agent:?}"));
            let model = t.model.lock();
            let is_executing = model.block_list().active_block().is_executing();
            let is_input_box_visible = t.is_input_box_visible(&model, ctx);
            let mut unavailable_reasons = Vec::new();

            match repo_path {
                Some(repo_path) => match (repo_path, t.current_repo_path()) {
                    (LocalOrRemotePath::Local(repo_path), _) => {
                        match active_session_path.as_ref() {
                            Some(cwd)
                                if canonicalize(cwd)
                                    .as_deref()
                                    .unwrap_or(cwd)
                                    .starts_with(repo_path) => {}
                            Some(_) => unavailable_reasons
                                .push(ReviewTerminalUnavailableReason::SessionOutsideSelectedRepo),
                            None => unavailable_reasons
                                .push(ReviewTerminalUnavailableReason::SessionPathUnavailable),
                        }
                    }
                    (repo_path @ LocalOrRemotePath::Remote(_), Some(current_repo_path))
                        if repo_path.strip_repo_prefix(current_repo_path).is_some() => {}
                    (LocalOrRemotePath::Remote(_), Some(_)) => unavailable_reasons
                        .push(ReviewTerminalUnavailableReason::SessionOutsideSelectedRepo),
                    (LocalOrRemotePath::Remote(_), None) => unavailable_reasons
                        .push(ReviewTerminalUnavailableReason::SessionPathUnavailable),
                },
                None => unavailable_reasons.push(ReviewTerminalUnavailableReason::NoSelectedRepo),
            }

            if active_cli_agent.is_none() {
                if !ai_enabled {
                    unavailable_reasons.push(ReviewTerminalUnavailableReason::AIDisabled);
                }
                if is_executing {
                    unavailable_reasons.push(ReviewTerminalUnavailableReason::TerminalExecuting);
                }
                if !is_input_box_visible {
                    unavailable_reasons.push(ReviewTerminalUnavailableReason::InputBoxNotVisible);
                }
            }

            ReviewTerminalStatus {
                active_session_path,
                current_repo_path,
                active_cli_agent,
                is_executing,
                is_input_box_visible,
                unavailable_reasons,
            }
        })
    }

    fn log_code_review_debug_state(debug_state: &CodeReviewCommentDebugState) {
        log::info!(
            "Active code review view: repo_path={}, has_active_comment_model={}, review_destination={:?}, total_comments={}, sendable_comments={}, is_collapsed={}, is_outdated_section_collapsed={:?}, ai_available={}, ai_enabled={}, send_button_tooltip={}",
            Self::format_optional_location(debug_state.repo_path.as_ref()),
            debug_state.has_active_comment_model,
            debug_state.comment_list.review_destination,
            debug_state.comment_list.total_comments,
            debug_state.comment_list.sendable_comments,
            debug_state.comment_list.is_collapsed,
            debug_state.comment_list.is_outdated_section_collapsed,
            debug_state.comment_list.ai_available,
            debug_state.comment_list.ai_enabled,
            debug_state.comment_list.send_button_tooltip_text,
        );
    }

    pub fn log_review_comment_send_status_for_active_tab(&self, ctx: &AppContext) {
        let selected_repo_path = self.selected_repo_path().cloned();
        let ai_enabled = AISettings::as_ref(ctx).is_any_ai_enabled(ctx);
        let code_review_debug_state =
            self.get_active_code_review_view(ctx)
                .map(|code_review_view| {
                    code_review_view.read(ctx, |view, ctx| view.debug_review_comment_state(ctx))
                });

        let Some(pane_group) = &self.active_pane_group else {
            log::info!(
                "Review comment send status for active tab: no active pane group, selected_repo_path={}, ai_enabled={}",
                Self::format_optional_location(selected_repo_path.as_ref()),
                ai_enabled,
            );
            if let Some(debug_state) = &code_review_debug_state {
                Self::log_code_review_debug_state(debug_state);
            }
            return;
        };

        let pane_group_id = pane_group.id();
        let visible_pane_ids = pane_group.read(ctx, |pane_group, _| pane_group.visible_pane_ids());
        let focused_pane_id =
            pane_group.read(ctx, |pane_group, ctx| pane_group.focused_pane_id(ctx));
        let preferred_terminal_id = selected_repo_path.as_ref().and_then(|repo_path| {
            self.working_directories_model
                .as_ref(ctx)
                .get_terminal_id_for_root_path(pane_group_id, repo_path)
        });
        let chosen_terminal_id = selected_repo_path.as_ref().and_then(|repo_path| {
            self.find_review_terminal(pane_group, repo_path, ai_enabled, ctx)
                .map(|terminal_view| terminal_view.id())
        });

        log::info!(
            "Review comment send status for active tab: pane_group_id={pane_group_id}, selected_repo_path={}, ai_enabled={}, focused_pane_id={focused_pane_id}, preferred_terminal_id={preferred_terminal_id:?}, chosen_terminal_id={chosen_terminal_id:?}, visible_pane_count={}",
            Self::format_optional_location(selected_repo_path.as_ref()),
            ai_enabled,
            visible_pane_ids.len(),
        );

        if let Some(debug_state) = &code_review_debug_state {
            Self::log_code_review_debug_state(debug_state);
        } else {
            log::info!(
                "No active code review view is associated with the current tab/repo selection"
            );
        }

        for (index, pane_id) in visible_pane_ids.iter().enumerate() {
            let is_focused = *pane_id == focused_pane_id;
            if !pane_id.is_terminal_pane() {
                log::info!(
                    "Pane #{index}: pane_id={pane_id}, pane_type={}, focused={is_focused}, skipped=not a terminal pane",
                    pane_id.pane_type(),
                );
                continue;
            }

            let terminal_view = pane_group.read(ctx, |pane_group, ctx| {
                pane_group.terminal_view_from_pane_id(*pane_id, ctx)
            });
            let Some(terminal_view) = terminal_view else {
                log::info!(
                    "Pane #{index}: pane_id={pane_id}, pane_type={}, focused={is_focused}, skipped=terminal view missing",
                    pane_id.pane_type(),
                );
                continue;
            };

            let terminal_id = terminal_view.id();
            let terminal_status = Self::review_terminal_status(
                &terminal_view,
                selected_repo_path.as_ref(),
                ai_enabled,
                ctx,
            );
            let unavailable_reasons = if terminal_status.unavailable_reasons.is_empty() {
                "<none>".to_string()
            } else {
                terminal_status
                    .unavailable_reasons
                    .iter()
                    .map(ReviewTerminalUnavailableReason::label)
                    .join("; ")
            };

            log::info!(
                "Pane #{index}: pane_id={pane_id}, pane_type={}, terminal_view_id={terminal_id}, focused={is_focused}, preferred={}, chosen={}, available={}, active_session_path={}, current_repo_path={}, active_cli_agent={}, is_executing={}, is_input_box_visible={}, unavailable_reasons={}",
                pane_id.pane_type(),
                preferred_terminal_id == Some(terminal_id),
                chosen_terminal_id == Some(terminal_id),
                terminal_status.is_available(),
                Self::format_optional_path(terminal_status.active_session_path.as_deref()),
                Self::format_optional_location(terminal_status.current_repo_path.as_ref()),
                terminal_status
                    .active_cli_agent
                    .as_deref()
                    .unwrap_or("<none>"),
                terminal_status.is_executing,
                terminal_status.is_input_box_visible,
                unavailable_reasons,
            );
        }
    }

    /// Returns whether a terminal is in the given repo and available to receive
    /// review comments. A terminal is available if it is not executing a command
    /// and has its input box visible, OR if it has an active CLI agent
    /// (CLI agents are long-running commands that accept review input).
    ///
    /// When `ai_enabled` is `false`, only terminals with an active CLI agent are
    /// considered available (non-CLI Cute terminals require AI to be on).
    fn is_terminal_available_for_review(
        tv: &ViewHandle<TerminalView>,
        repo_path: &LocalOrRemotePath,
        ai_enabled: bool,
        ctx: &AppContext,
    ) -> bool {
        Self::review_terminal_status(tv, Some(repo_path), ai_enabled, ctx).is_available()
    }

    /// Finds the best terminal to send review comments to.
    /// Priority: focused terminal > preferred terminal > other terminals with
    /// matching CWD that are available.
    fn find_available_terminal_for_review(
        terminal_views: &[ViewHandle<TerminalView>],
        focused_terminal: Option<&ViewHandle<TerminalView>>,
        preferred_terminal_id: Option<EntityId>,
        repo_path: &LocalOrRemotePath,
        ai_enabled: bool,
        ctx: &AppContext,
    ) -> Option<ViewHandle<TerminalView>> {
        let is_available = |tv: &ViewHandle<TerminalView>| {
            Self::is_terminal_available_for_review(tv, repo_path, ai_enabled, ctx)
        };

        // Try the focused terminal first.
        if let Some(tv) = focused_terminal {
            if is_available(tv) {
                return Some(tv.clone());
            }
        }

        // Try the preferred (repo-mapped) terminal next.
        if let Some(preferred_id) = preferred_terminal_id {
            if let Some(tv) = terminal_views.iter().find(|tv| tv.id() == preferred_id) {
                if is_available(tv) {
                    return Some(tv.clone());
                }
            }
        }

        // Fallback: any terminal in the repo that is available.
        terminal_views.iter().find(|tv| is_available(tv)).cloned()
    }

    /// Finds the best available terminal for review in the given pane group,
    /// gathering the terminal list, focused terminal, and preferred terminal ID
    /// before delegating to `find_available_terminal_for_review`.
    fn find_review_terminal(
        &self,
        pane_group: &ViewHandle<PaneGroup>,
        repo_path: &LocalOrRemotePath,
        ai_enabled: bool,
        ctx: &AppContext,
    ) -> Option<ViewHandle<TerminalView>> {
        let terminal_views = pane_group.read(ctx, |pg, ctx| pg.visible_terminal_views(ctx));
        let focused_terminal = pane_group.read(ctx, |pg, ctx| pg.focused_session_view(ctx));
        let pane_group_id = pane_group.id();
        let preferred_terminal_id = self
            .working_directories_model
            .as_ref(ctx)
            .get_terminal_id_for_root_path(pane_group_id, repo_path);

        Self::find_available_terminal_for_review(
            &terminal_views,
            focused_terminal.as_ref(),
            preferred_terminal_id,
            repo_path,
            ai_enabled,
            ctx,
        )
    }

    /// Checks whether any terminal in the pane group is available for input in
    /// the correct working directory and pushes the result to the active
    /// CodeReviewView.
    pub fn recompute_terminal_availability(&self, ctx: &mut ViewContext<Self>) {
        let Some(code_review_view) = self.get_active_code_review_view(ctx) else {
            return;
        };

        let repo_path = code_review_view.read(ctx, |view, _| view.repo_path().cloned());
        let Some(repo_path) = repo_path else {
            code_review_view.update(ctx, |view, ctx| {
                view.set_review_destination(ReviewDestination::None, ctx);
            });
            return;
        };

        let Some(pane_group) = &self.active_pane_group else {
            code_review_view.update(ctx, |view, ctx| {
                view.set_review_destination(ReviewDestination::None, ctx);
            });
            return;
        };

        let ai_enabled = AISettings::as_ref(ctx).is_any_ai_enabled(ctx);
        let destination = self
            .find_review_terminal(pane_group, &repo_path, ai_enabled, ctx)
            .map(|tv| {
                tv.read(ctx, |t, ctx| {
                    t.active_cli_agent(ctx)
                        .map(ReviewDestination::Cli)
                        .unwrap_or(ReviewDestination::Cute)
                })
            })
            .unwrap_or(ReviewDestination::None);

        code_review_view.update(ctx, |view, ctx| {
            view.set_review_destination(destination, ctx);
        });
    }

    fn ensure_code_review_view_exists(
        &mut self,
        repo_path: &LocalOrRemotePath,
        ctx: &mut ViewContext<Self>,
    ) {
        if repo_path.is_remote() && !false {
            return;
        }
        let Some(pane_group) = &self.active_pane_group else {
            return;
        };
        let pane_group_id = pane_group.id();
        // Only set up subscriptions and diff loading when the panel is visible.
        // When the panel opens later, open_code_review will call on_open.
        let is_panel_open = pane_group.as_ref(ctx).right_panel_open;

        let existing_view = self
            .working_directories_model
            .as_ref(ctx)
            .get_code_review_view(pane_group_id, repo_path);

        if let Some(view) = existing_view {
            if is_panel_open {
                // on_open is idempotent (guards on is_open), so this is safe for
                // already-open views and correctly re-opens cached-but-closed ones.
                view.update(ctx, |view, ctx| {
                    view.on_open(ctx);
                });
            }
        } else {
            let diff_state_model = self.working_directories_model.update(ctx, |model, ctx| {
                model.get_or_create_diff_state_model(repo_path.clone(), ctx)
            });

            let Some(diff_state_model) = diff_state_model else {
                return;
            };
            let is_known_repo = self
                .working_directories_model
                .as_ref(ctx)
                .most_recent_repositories_for_pane_group(pane_group_id)
                .is_some_and(|mut repos| repos.any(|r| &r == repo_path));

            let terminal_view = if is_known_repo {
                let Some(terminal_view_id) = self
                    .working_directories_model
                    .as_ref(ctx)
                    .get_terminal_id_for_root_path(pane_group_id, repo_path)
                else {
                    return;
                };
                ctx.view_with_id::<TerminalView>(ctx.window_id(), terminal_view_id)
            } else {
                // For repos not yet tracked (e.g. remote repos from direct open),
                // fall back to the active session.
                pane_group.read(ctx, |pane_group, ctx| pane_group.active_session_view(ctx))
            };

            if let Some(terminal_view) = terminal_view {
                if let Some(view) = self.create_code_review_view(
                    repo_path,
                    diff_state_model,
                    pane_group_id,
                    terminal_view.downgrade(),
                    ctx,
                ) {
                    if is_panel_open {
                        view.update(ctx, |view, ctx| {
                            view.on_open(ctx);
                        });
                    }
                }
            }
        }
    }
}

impl Entity for RightPanelView {
    type Event = RightPanelEvent;
}

#[cfg(feature = "local_fs")]
impl TypedActionView for RightPanelView {
    type Action = RightPanelAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            RightPanelAction::ToggleFileSidebar => {
                if let Some(state) = &self.code_review_state {
                    if let Some(repo_path) = &state.selected_repo_path {
                        if let Some(pane_group) = &self.active_pane_group {
                            let pane_group_id = pane_group.id();
                            let working_directories_model = self.working_directories_model.clone();
                            if let Some(code_review_view) = working_directories_model
                                .as_ref(ctx)
                                .get_code_review_view(pane_group_id, repo_path)
                            {
                                code_review_view.update(ctx, |view, ctx| {
                                    view.handle_action(&CodeReviewAction::ToggleFileSidebar, ctx);
                                });
                            }
                        }
                    }
                }
            }
            RightPanelAction::SelectRepo {
                repo_path,
                from_dropdown,
            } => {
                // Only close the old view if we're actually switching to a different repo.
                let is_switching = self
                    .code_review_state
                    .as_ref()
                    .and_then(|s| s.selected_repo_path.as_ref())
                    .is_some_and(|old| old != repo_path);
                if is_switching {
                    self.close_active_code_review_view(ctx);
                }
                if let Some(state) = &mut self.code_review_state {
                    // Don't update dropdown when selection comes from dropdown itself
                    let should_update_dropdown = !from_dropdown;
                    state.set_selected_repo_internal(
                        repo_path.clone(),
                        should_update_dropdown,
                        ctx,
                    );
                    self.ensure_code_review_view_exists(repo_path, ctx);

                    // Persist the user's manual selection so it can be restored when
                    // they leave this pane group's session and come back. We only
                    // persist explicit `SelectRepo` actions (i.e. dropdown picks or
                    // contextual opens) so that the auto-selected default doesn't
                    // overwrite an earlier manual choice for a different pane group.
                    if let Some(pane_group) = &self.active_pane_group {
                        let pane_group_id = pane_group.id();
                        let repo_path = repo_path.clone();
                        self.working_directories_model.update(ctx, |model, _| {
                            model.set_selected_review_repo(pane_group_id, repo_path);
                        });
                    }

                    ctx.notify();
                }
            }
            RightPanelAction::ToggleMaximize => {
                ctx.emit(RightPanelEvent::ToggleMaximize);
                ctx.notify();
            }
            RightPanelAction::OpenGroup { group_id, group_name } => {
                log::info!("右侧面板：打开工作群 {:?} ({})", group_id, group_name);
                // 打开协作视图（AgentGroupView）
                ctx.emit(RightPanelEvent::OpenAgentGroup {
                    group_id: group_id.clone(),
                    group_name: group_name.clone(),
                });
            }
            RightPanelAction::CreateGroup => {
                log::info!("右侧面板：创建工作群（打开模态框）");
                self.show_create_group_modal = true;
                // focus 编辑器才能输入（否则键盘事件到不了弹框内的 EditorView）
                ctx.focus(&self.group_name_editor);
                ctx.notify();
            }
            RightPanelAction::RefreshGroups => {
                log::info!("右侧面板：刷新工作群列表");
                self.agent_group_sidebar_view.update(ctx, |view, ctx| {
                    view.load_groups(ctx);
                });
                ctx.notify();
            }
            RightPanelAction::BackToGroupList => {
                self.selected_group_id = None;
                self.selected_group_name = None;
                ctx.notify();
            }
            RightPanelAction::ToggleAgentInCreateForm(agent_id) => {
                if self.create_group_form.selected_agents.contains(agent_id) {
                    self.create_group_form.selected_agents.remove(agent_id);
                } else {
                    self.create_group_form.selected_agents.insert(agent_id.clone());
                }
                ctx.notify();
            }
            RightPanelAction::ConfirmCreateGroup => {
                let group_name = self.create_group_form.group_name.trim().to_string();
                let member_ids: Vec<String> =
                    self.create_group_form.selected_agents.iter().cloned().collect();

                // 改名模式 vs 新建模式分叉。后端两函数均已单测（含重名/空名拒绝）。
                let result = if let Some(old_name) = self.renaming_group.clone() {
                    log::info!("确认改名: {old_name} → {group_name}");
                    crate::pane_group::pane::agent_group_model::rename_group_archive(
                        &old_name,
                        &group_name,
                    )
                } else {
                    log::info!(
                        "确认创建群: name={group_name}, agents={:?}",
                        self.create_group_form.selected_agents
                    );
                    crate::pane_group::pane::agent_group_model::create_group_archive(
                        &group_name,
                        &member_ids,
                    )
                };

                match result {
                    Ok(()) => {
                        self.show_create_group_modal = false;
                        self.renaming_group = None;
                        self.create_group_form =
                            create_group_modal::CreateGroupFormData::new();
                        // 刷新的是「群」列表，不是 agent 列表。
                        self.agent_group_sidebar_view
                            .update(ctx, |view, ctx| view.load_groups(ctx));
                    }
                    Err(e) => {
                        // 群名空/重名：保持模态框打开，仅提示，不清表单。
                        log::warn!("创建群失败: {e}");
                    }
                }
                ctx.notify();
            }
            RightPanelAction::CancelCreateGroup => {
                log::info!("取消创建群");
                self.show_create_group_modal = false;
                self.renaming_group = None;
                self.create_group_form = create_group_modal::CreateGroupFormData::new();
                ctx.notify();
            }
            RightPanelAction::OpenRepository => {
                if let Some(active_pane_group) = &self.active_pane_group {
                    let terminal_view = active_pane_group.read(ctx, |pane_group, ctx| {
                        pane_group
                            .active_session_id(ctx)
                            .and_then(|id| pane_group.terminal_view_from_pane_id(id, ctx))
                    });

                    if let Some(terminal_view) = terminal_view {
                        terminal_view.update(ctx, |terminal, ctx| {
                            terminal.handle_action(
                                &crate::terminal::view::TerminalAction::PickRepoToOpen,
                                ctx,
                            );
                        });
                    }
                }
            }
            RightPanelAction::GroupContextMenu { action } => {
                log::info!("Right panel: group context menu action {:?}", action);
                match action {
                    crate::workspace::view::agent_group_sidebar::AgentGroupContextMenuAction::ShowMenu { .. } => {
                        // ShowMenu is handled in handle_agent_group_sidebar_event, not here
                    }
                    crate::workspace::view::agent_group_sidebar::AgentGroupContextMenuAction::NewGroup => {
                        log::info!("Right panel: create new group requested");
                        // 统一走「建群弹窗」这一个入口（弹窗确认后经 create_group_archive
                        // 按群名落库）。不再在这里直接写 GroupConfig——那条与运行期
                        // load_group_state(群名) 键/形状都不符，是「建了带不出」的根因。
                        self.create_group_form =
                            create_group_modal::CreateGroupFormData::new();
                        // 显式回到「新建」态：清改名标志 + 清空编辑器（否则可能残留上次改名的群名）。
                        self.renaming_group = None;
                        self.group_name_editor.update(ctx, |ed, ectx| {
                            ed.set_buffer_text("", ectx);
                        });
                        self.show_create_group_modal = true;
                        ctx.focus(&self.group_name_editor);
                    }
                    crate::workspace::view::agent_group_sidebar::AgentGroupContextMenuAction::EditGroup { group_id } => {
                        // A3：改名只写 display_name，主键/存档文件都不动（不再迁文件，
                        // 也就不需要同步 SQLite pane 映射、不会让旧档复活）。
                        //
                        // 预填必须用**展示名**，不能用 group_id：group_id 是 sanitize 后的
                        // 文件 stem，`开发 组` 会变成 `开发_组`，用户直接点确认就把脏名写进档，
                        // 之后 tab 标题 / @ 提示 / 按名查色全部跟着脏。
                        log::info!("Right panel: rename group {group_id:?}");
                        let current_display = self
                            .agent_group_sidebar_view
                            .as_ref(ctx)
                            .groups
                            .iter()
                            .find(|g| g.group_id == *group_id)
                            .map(|g| g.name.clone())
                            .unwrap_or_else(|| group_id.clone());
                        // 寻址仍用主键：Confirm 分支拿 renaming_group 当 key 调 rename_group_archive。
                        self.renaming_group = Some(group_id.clone());
                        self.create_group_form =
                            create_group_modal::CreateGroupFormData::new();
                        self.create_group_form.group_name = current_display.clone();
                        self.group_name_editor.update(ctx, |ed, ectx| {
                            ed.set_buffer_text(current_display.as_str(), ectx);
                        });
                        self.show_create_group_modal = true;
                        ctx.focus(&self.group_name_editor);
                    }
                    crate::workspace::view::agent_group_sidebar::AgentGroupContextMenuAction::DeleteGroup { group_id } => {
                        log::info!("Right panel: delete group {:?}", group_id);
                        // group_id = 侧栏 file_stem = sanitize(群名)，正是 name-keyed 存档文件名，
                        // 走统一删除入口（内部再 sanitize 幂等）。
                        if let Err(e) =
                            crate::pane_group::pane::agent_group_model::delete_group_archive(group_id)
                        {
                            log::error!("Failed to delete group: {}", e);
                        } else {
                            // 刷新列表
                            self.agent_group_sidebar_view.update(ctx, |view, app_ctx| {
                                view.load_groups(app_ctx);
                            });
                        }
                    }
                    // C1：原群「设置」空壳分支随菜单项一并删除；改名走 EditGroup，
                    // 群描述(F4)迁进群 tab 的设置条。
                }
                // 关闭菜单
                self.show_group_context_menu = None;
                ctx.notify();
            }
        }
    }
}

#[cfg(not(feature = "local_fs"))]
impl TypedActionView for RightPanelView {
    type Action = RightPanelAction;

    fn handle_action(&mut self, _action: &Self::Action, _ctx: &mut ViewContext<Self>) {
        // No actions when local_fs is disabled
    }
}

impl View for RightPanelView {
    fn ui_name() -> &'static str {
        "RightPanelView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let panel_content = self.render_panel_content(app);

        let wrapped_content = if self.collapsed {
            // 折叠：以固定窄宽直接渲染工具栏，绝不套 Resizable
            // （Resizable 会 clamp 到 MIN_SIDEBAR_WIDTH，导致折叠失效出现大片空白）。
            ConstrainedBox::new(panel_content)
                .with_width(COLLAPSED_SIDEBAR_WIDTH)
                .finish()
        } else if self.is_maximized(app) {
            Shrinkable::new(1.0, panel_content).finish()
        } else {
            let drag_side = match self.panel_position {
                super::PanelPosition::Left => DragBarSide::Right,
                super::PanelPosition::Right => DragBarSide::Left,
            };
            Resizable::new(self.resizable_state_handle.clone(), panel_content)
                .with_dragbar_side(drag_side)
                .on_resize(move |ctx, _| {
                    ctx.notify();
                })
                .with_bounds_callback(Box::new(|window_size| {
                    let min_width = MIN_SIDEBAR_WIDTH;
                    let max_width = window_size.x() * MAX_SIDEBAR_WIDTH_RATIO;
                    (min_width, max_width.max(min_width))
                }))
                .finish()
        };

        // Wrap in Stack to support context menu and modal overlays
        let mut stack = Stack::new().with_child(wrapped_content);

        // Add context menu overlay if visible
        if let Some(menu_state) = self.show_group_context_menu.as_ref() {
            stack.add_positioned_overlay_child(
                ChildView::new(&self.group_context_menu).finish(),
                cuteui::elements::OffsetPositioning::offset_from_parent(
                    // U4：弹在光标处（偏移已换算为相对本面板），不再恒停窗口右上角。
                    menu_state.offset,
                    cuteui::elements::ParentOffsetBounds::WindowByPosition,
                    cuteui::elements::ParentAnchor::TopLeft,
                    cuteui::elements::ChildAnchor::TopLeft,
                ),
            );
        }

        // 如果显示创建群模态框，添加模态框。
        // 必须走 overlay（WindowByPosition + Center/Center），脱离右栏列宽裁剪、以整窗为约束，
        // 才能盖全窗 + 真居中——与 agent 弹框在 left_panel 的挂法一致。之前内联 with_child
        // 会把弹框宽度裁到右栏那一列，导致「弹框/内容不在中间」。
        if self.show_create_group_modal {
            let modal_element = self.render_create_group_modal(appearance, app);
            stack.add_positioned_overlay_child(
                modal_element,
                cuteui::elements::OffsetPositioning::offset_from_parent(
                    pathfinder_geometry::vector::vec2f(0., 0.),
                    cuteui::elements::ParentOffsetBounds::WindowByPosition,
                    cuteui::elements::ParentAnchor::Center,
                    cuteui::elements::ChildAnchor::Center,
                ),
            );
        }

        // U4：把右栏自身 bounds 存进 position cache，供右键时换算"相对面板"的菜单偏移
        // （同 `code/file_tree/view.rs:3002`）。包一层不改变布局，只记录位置。
        cuteui::elements::SavePosition::new(stack.finish(), self.group_menu_anchor_id.as_str())
            .finish()
    }
}

// 工具函数

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 成员状态中文标签（用于设置面板成员列表展示）。
fn member_status_label(status: cute_agent_group::AgentStatus) -> &'static str {
    match status {
        cute_agent_group::AgentStatus::Working => "工作中",
        cute_agent_group::AgentStatus::Spawning => "创建中",
        cute_agent_group::AgentStatus::Blocked => "阻塞",
        cute_agent_group::AgentStatus::Waiting => "等待",
        cute_agent_group::AgentStatus::Done => "完成",
        cute_agent_group::AgentStatus::Retiring => "回收中",
        cute_agent_group::AgentStatus::Failed => "失败",
    }
}

fn format_time_ago(ms: u64) -> String {
    let seconds = ms / 1000;
    let minutes = seconds / 60;
    let hours = minutes / 60;
    let days = hours / 24;

    if days > 0 {
        format!("{}天前", days)
    } else if hours > 0 {
        format!("{}小时前", hours)
    } else if minutes > 0 {
        format!("{}分钟前", minutes)
    } else {
        "刚刚".to_string()
    }
}
