use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use panel_core::features::FeatureFlag;
use panel_core::ui::Icon;
use panel_core::ui::theme::color::internal_colors;
use panel_util::path::LineAndColumnArg;
use panelui::elements::{
    resizable_state_handle, ChildAnchor, ChildView, Clipped, ConstrainedBox, Container,
    CornerRadius, CrossAxisAlignment, DragBarSide, Element, Empty, Flex, Hoverable,
    MainAxisAlignment, MainAxisSize, MouseStateHandle, ParentElement, PositionedElementAnchor,
    Radius, Resizable, ResizableStateHandle, SavePosition, Shrinkable, Text,
};
use panelui::fonts::{Properties, Weight};
use panelui::keymap::EditableBinding;
use panelui::platform::Cursor;
use panelui::ui_components::components::UiComponent;
use panelui::{
    AppContext, Entity, EntityId, ModelHandle, SingletonEntity, TypedActionView, View, ViewContext,
    ViewHandle, WeakViewHandle,
};
use dunce::canonicalize;
use itertools::Itertools;
use pathfinder_color::ColorU;

use crate::ai::agent::AgentReviewCommentBatch;
use crate::appearance::{Appearance, AppearanceEvent};
use crate::code::buffer_location::LocalOrRemotePath;
#[cfg(feature = "local_fs")]
use crate::code::file_tree::{FileTreeEvent, FileTreeView};
#[cfg(feature = "local_fs")]
use crate::coding_panel_enablement_state::CodingPanelEnablementState;
use crate::code_review::code_review_header::HEADER_BUTTON_PADDING;
#[cfg(feature = "local_fs")]
use crate::code_review::code_review_view::CodeReviewAction;
use crate::code_review::code_review_view::{
    render_file_navigation_button, CodeReviewCommentDebugState, CodeReviewView,
    CodeReviewViewEvent, CONTENT_LEFT_MARGIN, CONTENT_RIGHT_MARGIN,
};
use crate::code_review::diff_state::DiffStateModel;
use crate::code_review::telemetry_event::CodeReviewContextDestination;
use crate::local_storage_types::panel::{MAX_SIDEBAR_WIDTH_RATIO, MIN_SIDEBAR_WIDTH};
use crate::pane_group::pane::view::header::components::HEADER_EDGE_PADDING;
use crate::pane_group::pane::view::header::PANE_HEADER_HEIGHT;
#[cfg(feature = "local_fs")]
use crate::pane_group::working_directories::WorkingDirectory;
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
    /// A Panel agent terminal is available (input box visible, not executing).
    Panel,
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
            Self::AIDisabled => "AI is disabled for Panel review destinations",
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
                dropdown.set_top_bar_height(panel_core::ui::icons::ICON_DIMENSIONS, ctx);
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

/// 右栏当前显示的标签：目录树（从左侧栏搬来）或 Code Review。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RightPanelActiveView {
    #[default]
    Directory,
    CodeReview,
}

impl RightPanelActiveView {
    pub fn is_directory(self) -> bool {
        self == Self::Directory
    }
}

pub const RIGHT_PANEL_TAB_DIRECTORY_POSITION_ID: &str = "right_panel:tab_directory";
/// U23b：右栏对称侧开钮锚点（驱动合成点击定位用）。
pub const RIGHT_PANEL_SIDE_TOGGLE_POSITION_ID: &str = "right_panel:side_toggle";
pub const RIGHT_PANEL_TAB_CODE_REVIEW_POSITION_ID: &str = "right_panel:tab_code_review";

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
    ActivateTab(RightPanelActiveView),
}

#[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
pub enum RightPanelEvent {
    ToggleMaximize,
    /// 目录树事件，转发给 Workspace 的 pane_group::Event 处理器。
    #[cfg(feature = "local_fs")]
    FileTree(crate::pane_group::Event),
    #[cfg(feature = "local_fs")]
    OpenFileWithTarget {
        path: PathBuf,
        target: FileTarget,
        line_col: Option<LineAndColumnArg>,
    },
    /// 目录树点击打开（本地或远程），对齐旧左栏语义。
    #[cfg(feature = "local_fs")]
    OpenLocationWithTarget {
        location: LocalOrRemotePath,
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
}

impl std::fmt::Debug for RightPanelEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ToggleMaximize => write!(f, "ToggleMaximize"),
            #[cfg(feature = "local_fs")]
            Self::FileTree(_) => write!(f, "FileTree(..)"),
            #[cfg(feature = "local_fs")]
            Self::OpenFileWithTarget { path, .. } => {
                write!(f, "OpenFileWithTarget {{ path: {:?}, .. }}", path)
            }
            #[cfg(feature = "local_fs")]
            Self::OpenLocationWithTarget { location, .. } => {
                write!(
                    f,
                    "OpenLocationWithTarget {{ location: {:?}, .. }}",
                    location
                )
            }
            Self::OpenFileInNewTab { path, .. } => {
                write!(f, "OpenFileInNewTab {{ path: {:?}, .. }}", path)
            }
            #[cfg(not(target_family = "wasm"))]
            Self::OpenLspLogs { log_path } => {
                write!(f, "OpenLspLogs {{ log_path: {:?} }}", log_path)
            }
        }
    }
}

pub struct RightPanelView {
    resizable_state_handle: ResizableStateHandle,
    close_button_mouse_state: MouseStateHandle,
    /// U20f：右栏对称侧开钮（开合右栏），与左栏工具排按钮同形态。
    side_toggle_button_mouse_state: MouseStateHandle,
    file_navigation_button_mouse_state: MouseStateHandle,
    #[cfg(feature = "local_fs")]
    open_repository_button: ViewHandle<ActionButton>,
    pub active_pane_group: Option<ViewHandle<PaneGroup>>,
    /// 左栏面板句柄：目录头行的工具排（名单/搜索）借它的状态与处理链渲染。
    left_panel_view: Option<ViewHandle<crate::workspace::view::left_panel::LeftPanelView>>,
    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    working_directories_model: ModelHandle<WorkingDirectoriesModel>,
    maximize_button: ViewHandle<ActionButton>,
    code_review_state: Option<CodeReviewState>,
    #[cfg(feature = "local_fs")]
    code_review_session_env: Option<CodeReviewSessionEnv>,
    is_agent_management_view_open: bool,
    panel_position: super::PanelPosition,
    /// 当前标签（目录 / Code Review），默认 Directory。
    active_tab: Cell<RightPanelActiveView>,
    directory_tab_mouse_state: MouseStateHandle,
    code_review_tab_mouse_state: MouseStateHandle,
}

impl RightPanelView {
    pub fn init(app: &mut AppContext) {
        use panelui::keymap::macros::*;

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

        Self {
            resizable_state_handle,
            close_button_mouse_state: Default::default(),
            side_toggle_button_mouse_state: Default::default(),
            file_navigation_button_mouse_state: Default::default(),
            #[cfg(feature = "local_fs")]
            open_repository_button,
            active_pane_group: None,
            left_panel_view: None,
            working_directories_model,
            maximize_button,
            code_review_state,
            #[cfg(feature = "local_fs")]
            code_review_session_env: None,
            is_agent_management_view_open: false,
            panel_position: super::PanelPosition::Right,
            active_tab: Cell::new(RightPanelActiveView::Directory),
            directory_tab_mouse_state: Default::default(),
            code_review_tab_mouse_state: Default::default(),
        }
    }

    pub fn active_tab(&self) -> RightPanelActiveView {
        self.active_tab.get()
    }

    /// 当前是否停在 Directory tab（右栏头行按钮方向判定用）。
    pub fn active_tab_is_directory(&self) -> bool {
        self.active_tab.get() == RightPanelActiveView::Directory
    }

    /// 右栏是否正在挂载共享 FileTreeView（开着 + 停在 Directory tab）：
    /// 左栏工具排切视图时的让位闸判据。
    /// OMJF-00000：把 `CodingPanelEnablementState` 下发给右栏持有的共享目录树。
    ///
    /// 为什么必须搬过来：目录树已归右栏 Directory 标签（ad8102788），但 enablement
    /// 传播链仍留在左栏的 `update_coding_panel_enablement` 里，而它依赖的
    /// `active_file_tree_view` 在合并后已不存在（左栏不再持有树）——于是 SSH/远程
    /// 会话切换时右栏的树收不到 `PendingRemoteSession`/`Disabled`，会一直显示
    /// 过期的本地树。这是真功能缺口，不是可以靠默认值糊过去的显示问题。
    ///
    /// 口径与左栏原实现一致：只对 active pane group 的那棵树下发（树本身由
    /// `working_directories_model` 按 pane group 共享登记）。
    #[cfg(feature = "local_fs")]
    pub(crate) fn update_coding_panel_enablement(
        &mut self,
        enablement: CodingPanelEnablementState,
        ctx: &mut ViewContext<Self>,
    ) {
        let Some(pane_group) = self.active_pane_group.as_ref() else {
            return;
        };
        let pane_group_id = pane_group.id();
        if let Some(view) = self
            .working_directories_model
            .as_ref(ctx)
            .get_file_tree_view(pane_group_id)
        {
            view.update(ctx, |view, cx| view.set_enablement_state(enablement, cx));
        }
    }

    pub fn active_pane_group_mounts_directory(&self, app: &AppContext) -> bool {
        self.active_pane_group
            .as_ref()
            .map(|pane_group| pane_group.as_ref(app).right_panel_open)
            .unwrap_or(false)
            && self.active_tab_is_directory()
    }

    /// 注入左栏面板句柄（workspace 构造期一次性接线）。
    pub(crate) fn set_left_panel_view(
        &mut self,
        left_panel: &ViewHandle<crate::workspace::view::left_panel::LeftPanelView>,
    ) {
        self.left_panel_view = Some(left_panel.clone());
    }

    /// 探测用：左栏句柄是否已接线（gui_drive S6c 断言右栏工具排来源）。
    #[doc(hidden)]
    pub fn has_left_panel_view(&self) -> bool {
        self.left_panel_view.is_some()
    }

    /// 显示右栏并切到指定标签（不改动 Code Review 的 repo 选择逻辑）。
    pub fn show_tab(&mut self, tab: RightPanelActiveView, ctx: &mut ViewContext<Self>) {
        self.active_tab.set(tab);
        self.sync_file_tree_active_state(ctx);
        ctx.notify();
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
        #[cfg(feature = "local_fs")]
        if let WorkingDirectoriesEvent::DirectoriesChanged {
            pane_group_id,
            directories,
        } = event
        {
            self.handle_file_tree_directories_changed(*pane_group_id, directories, ctx);
        }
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

    /// 目录树数据接入（从左侧栏搬来）：DirectoriesChanged 时喂根目录、可见性与自动展开。
    #[cfg(feature = "local_fs")]
    fn handle_file_tree_directories_changed(
        &mut self,
        pane_group_id: EntityId,
        directories: &[WorkingDirectory],
        ctx: &mut ViewContext<Self>,
    ) {
        let Some(active_pane_group) = &self.active_pane_group else {
            return;
        };
        if active_pane_group.id() != pane_group_id {
            return;
        }

        let has_terminal_session = directories.iter().any(|dir| dir.terminal_id.is_some());
        let local_paths: Vec<PathBuf> = directories
            .iter()
            .filter_map(|d| d.path.to_local_path().map(|p| p.to_path_buf()))
            .collect();
        let remote_repos: Vec<repo_metadata::RemoteRepositoryIdentifier> = directories
            .iter()
            .filter_map(|d| match &d.path {
                LocalOrRemotePath::Remote(remote_path) => {
                    Some(repo_metadata::RemoteRepositoryIdentifier::new(
                        remote_path.host_id.clone(),
                        remote_path.path.clone(),
                    ))
                }
                _ => None,
            })
            .collect();

        // 同名目录去重（按显示名），沿用左栏旧行为。
        let mut seen_names: std::collections::HashSet<String> = Default::default();
        let local_directories: Vec<PathBuf> = local_paths
            .into_iter()
            .filter(|path| {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.display().to_string());
                seen_names.insert(name)
            })
            .collect();

        let is_visible = active_pane_group.as_ref(ctx).right_panel_open
            && self.active_tab.get() == RightPanelActiveView::Directory;
        let active_file_model = active_pane_group.as_ref(ctx).active_file_model().clone();
        let file_tree_view = self.get_or_create_file_tree_view_for_pane_group(pane_group_id, ctx);
        file_tree_view.update(ctx, |view, ctx| {
            view.set_root_directories(local_directories, ctx);
            view.set_remote_root_directories(&remote_repos, ctx);
            view.set_has_terminal_session(has_terminal_session, ctx);
            view.set_active_file_model(active_file_model, ctx);
            view.set_is_active(is_visible, ctx);
            if is_visible {
                view.auto_expand_to_most_recent_directory(ctx);
            }
        });
        ctx.notify();
    }

    #[cfg(feature = "local_fs")]
    fn get_or_create_file_tree_view_for_pane_group(
        &mut self,
        pane_group_id: EntityId,
        ctx: &mut ViewContext<Self>,
    ) -> ViewHandle<FileTreeView> {
        if let Some(view) = self
            .working_directories_model
            .as_ref(ctx)
            .get_file_tree_view(pane_group_id)
        {
            return view;
        }

        let file_tree_view = ctx.add_typed_action_view(FileTreeView::new);

        ctx.subscribe_to_view(&file_tree_view, |me, _, event, ctx| {
            me.handle_file_tree_event(event, ctx);
        });

        self.working_directories_model.update(ctx, |model, _ctx| {
            model.store_file_tree_view(pane_group_id, file_tree_view.clone());
        });

        file_tree_view
    }

    #[cfg(feature = "local_fs")]
    fn handle_file_tree_event(&mut self, event: &FileTreeEvent, ctx: &mut ViewContext<Self>) {
        use crate::pane_group;
        match event {
            FileTreeEvent::FileRenamed { old_path, new_path } => {
                ctx.emit(RightPanelEvent::FileTree(pane_group::Event::FileRenamed {
                    old_path: old_path.clone(),
                    new_path: new_path.clone(),
                }));
            }
            FileTreeEvent::FileDeleted { path } => {
                ctx.emit(RightPanelEvent::FileTree(pane_group::Event::FileDeleted {
                    path: path.clone(),
                }));
            }
            FileTreeEvent::AttachAsContext { path } => {
                ctx.emit(RightPanelEvent::FileTree(
                    pane_group::Event::AttachPathAsContext { path: path.clone() },
                ));
            }
            FileTreeEvent::OpenFile {
                path,
                target,
                line_col,
            } => {
                ctx.emit(RightPanelEvent::OpenLocationWithTarget {
                    location: path.clone(),
                    target: target.clone(),
                    line_col: *line_col,
                });
            }
            FileTreeEvent::CDToDirectory { path } => {
                ctx.emit(RightPanelEvent::FileTree(
                    pane_group::Event::CDToDirectory { path: path.clone() },
                ));
            }
            FileTreeEvent::OpenDirectoryInNewTab { path } => {
                ctx.emit(RightPanelEvent::FileTree(
                    pane_group::Event::OpenDirectoryInNewTab { path: path.clone() },
                ));
            }
            FileTreeEvent::AddToWorkspace { path } => {
                ctx.emit(RightPanelEvent::FileTree(
                    pane_group::Event::AddToWorkspace { path: path.clone() },
                ));
            }
        }
    }

    /// 把目录树的激活状态与右栏可见性/当前标签同步（不改动根目录数据）。
    #[cfg(feature = "local_fs")]
    fn sync_file_tree_active_state(&self, ctx: &mut ViewContext<Self>) {
        let Some(pane_group) = &self.active_pane_group else {
            return;
        };
        let pane_group_id = pane_group.id();
        let Some(file_tree_view) = self
            .working_directories_model
            .as_ref(ctx)
            .get_file_tree_view(pane_group_id)
        else {
            return;
        };
        let is_visible =
            pane_group.as_ref(ctx).right_panel_open && self.active_tab.get().is_directory();
        file_tree_view.update(ctx, |view, ctx| {
            view.set_is_active(is_visible, ctx);
        });
    }

    /// 面板关闭或切走 Directory tab 时让树停止订阅，避免后台刷新。
    #[cfg(not(feature = "local_fs"))]
    fn sync_file_tree_active_state(&self, _ctx: &mut ViewContext<Self>) {}

    /// 供 workspace 在右栏显隐变化时调用。
    pub fn on_right_panel_visibility_changed(&self, ctx: &mut ViewContext<Self>) {
        self.sync_file_tree_active_state(ctx);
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
            }
        });

        // 切换 tab 时让旧 pane group 的目录树停止订阅（所有权仍按 pane_group_id 缓存）。
        #[cfg(feature = "local_fs")]
        if let Some(old) = &self.active_pane_group {
            let old_id = old.id();
            if old_id != pane_group.id() {
                if let Some(view) = self
                    .working_directories_model
                    .as_ref(ctx)
                    .get_file_tree_view(old_id)
                {
                    view.update(ctx, |view, ctx| {
                        view.set_is_active(false, ctx);
                    });
                }
            }
        }

        self.active_pane_group = Some(pane_group);

        // 为新 pane group 接上目录树（读取模型当前目录快照）。
        #[cfg(feature = "local_fs")]
        {
            let new_pane_group_id = self
                .active_pane_group
                .as_ref()
                .expect("active_pane_group just set")
                .id();
            let directories: Vec<WorkingDirectory> =
                working_directories_model.read(ctx, |model, _| {
                    model
                        .most_recent_directories_for_pane_group(new_pane_group_id)
                        .map(|dirs| dirs.collect())
                        .unwrap_or_default()
                });
            self.handle_file_tree_directories_changed(new_pane_group_id, &directories, ctx);
        }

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

    /// 双标签切换条（目录 / Code Review）+ close 按钮，对齐 panel 顶栏语言。
    fn render_tab_header(&self, appearance: &Appearance, app: &AppContext) -> Box<dyn Element> {
        let theme = appearance.theme();
        let active_fg = theme.foreground().into_solid();
        let inactive_fg = theme.sub_text_color(theme.background()).into_solid();

        let tab =
            |label: &'static str, view: RightPanelActiveView, mouse_state: MouseStateHandle| {
                let is_active = self.active_tab.get() == view;
                let fg = if is_active { active_fg } else { inactive_fg };
                Hoverable::new(mouse_state.clone(), move |state| {
                    let hovered = state.is_hovered() || state.is_clicked();
                    let mut container = Container::new(
                        Text::new_inline(label, appearance.ui_font_family(), 12.)
                            .with_style(Properties::default().weight(if is_active {
                                Weight::Semibold
                            } else {
                                Weight::default()
                            }))
                            .with_color(fg.into())
                            .finish(),
                    )
                    .with_padding_left(10.)
                    .with_padding_right(10.)
                    .with_padding_top(4.)
                    .with_padding_bottom(4.)
                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.)));
                    if is_active {
                        container = container.with_background(internal_colors::fg_overlay_2(theme));
                    } else if hovered {
                        container = container.with_background(internal_colors::fg_overlay_1(theme));
                    }
                    container.finish()
                })
                .on_click(move |ctx, _, _| {
                    ctx.dispatch_typed_action(RightPanelAction::ActivateTab(view))
                })
                .finish()
            };

        let tab_with_id = |label: &'static str, view: RightPanelActiveView, id: &'static str| {
            let mouse_state = match view {
                RightPanelActiveView::Directory => self.directory_tab_mouse_state.clone(),
                RightPanelActiveView::CodeReview => self.code_review_tab_mouse_state.clone(),
            };
            SavePosition::new(tab(label, view, mouse_state), id).finish()
        };

        let close_button = self.close_button(appearance, app);

        // U20f：右栏对称侧开钮（和左栏工具排一样），放在关闭钮左侧。
        let side_toggle = self.render_side_toggle_button(appearance, app);

        // 工具带（名单/搜索切换）从左侧边栏搬来，方向按右栏惯例朝内（左指）。
        let toolbelt = self.render_left_panel_toolbelt(app);

        Container::new(
            ConstrainedBox::new(
                Flex::row()
                    .with_child(tab_with_id(
                        "目录",
                        RightPanelActiveView::Directory,
                        RIGHT_PANEL_TAB_DIRECTORY_POSITION_ID,
                    ))
                    .with_child(
                        Container::new(tab_with_id(
                            "Code Review",
                            RightPanelActiveView::CodeReview,
                            RIGHT_PANEL_TAB_CODE_REVIEW_POSITION_ID,
                        ))
                        .with_margin_left(6.)
                        .finish(),
                    )
                    .with_child(Box::new(Shrinkable::new(1.0, Empty::new().finish())))
                    .with_children(toolbelt)
                    .with_child(side_toggle)
                    .with_child(close_button)
                    .with_main_axis_alignment(MainAxisAlignment::Start)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .finish(),
            )
            .with_height(PANE_HEADER_HEIGHT)
            .finish(),
        )
        .with_padding_left(HEADER_EDGE_PADDING)
        .with_padding_right(HEADER_EDGE_PADDING)
        .finish()
    }

    /// headless 驱动探测：右栏对称侧开钮当前图标（U20f）。与
    /// render_side_toggle_button 同一映射源：开=朝右收、关=朝左扩。
    #[doc(hidden)]
    pub fn side_toggle_icon_for_probe(&self, app: &AppContext) -> Option<panel_core::ui::Icon> {
        self.right_panel_open_for_probe(app).map(|open| {
            if open {
                panel_core::ui::Icon::ChevronRightDouble
            } else {
                panel_core::ui::Icon::ChevronLeftDouble
            }
        })
    }

    /// 当前 pane group 的右栏是否展开（侧开钮定向与探针共用）。
    fn right_panel_open_for_probe(&self, app: &AppContext) -> Option<bool> {
        Some(
            self.active_pane_group
                .as_ref()?
                .as_ref(app)
                .right_panel_open,
        )
    }

    /// headless 驱动（U23b）：右栏开态回读——收起后 SavePosition 锚点是陈旧矩形
    /// （平台既有行为），状态判定必须走真值而非锚点。
    #[doc(hidden)]
    pub fn is_right_panel_open_for_probe(&self, app: &AppContext) -> Option<bool> {
        self.right_panel_open_for_probe(app)
    }

    /// U20f：右栏自己的侧开钮——和左栏工具排按钮同形态，控制右栏开合。
    /// 面板收起后由 header 的右栏按钮（`render_right_panel_button`）负责唤回。
    fn render_side_toggle_button(
        &self,
        appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let open = self
            .active_pane_group
            .as_ref()
            .map(|pg| pg.as_ref(app).right_panel_open)
            .unwrap_or(false);
        let icon = if open {
            icons::Icon::ChevronRightDouble
        } else {
            icons::Icon::ChevronLeftDouble
        };
        let tooltip_keybinding =
            keybinding_name_to_display_string(TOGGLE_RIGHT_PANEL_BINDING_NAME, app);
        let ui_builder = appearance.ui_builder().clone();
        let tooltip = if let Some(keybinding) = tooltip_keybinding {
            ui_builder
                .tool_tip_with_sublabel("切换右侧面板".to_string(), keybinding)
                .build()
                .finish()
        } else {
            ui_builder
                .tool_tip("切换右侧面板".to_string())
                .build()
                .finish()
        };
        let icon_color = appearance
            .theme()
            .sub_text_color(appearance.theme().background());
        let button = icon_button_with_color(
            appearance,
            icon,
            false,
            self.side_toggle_button_mouse_state.clone(),
            icon_color,
        )
        .with_tooltip(move || tooltip)
        .build()
        .on_click(move |ctx, _, _| {
            ctx.dispatch_typed_action(WorkspaceAction::ToggleRightPanel);
        })
        .finish();
        // U23b：锚点供驱动定位合成点击（真实链与直派腿区分命中面）。
        SavePosition::new(button, RIGHT_PANEL_SIDE_TOGGLE_POSITION_ID).finish()
    }

    /// headless 驱动探测：右栏目录头行名单钮当前图标（U20e 方向断言用）。
    /// 与 render_left_panel_toolbelt 同一映射源，不另写一份判读。
    #[doc(hidden)]
    pub fn roster_toolbelt_icon_for_probe(&self, app: &AppContext) -> Option<panel_core::ui::Icon> {
        let lp = self.left_panel_view.as_ref()?;
        let left_open = lp.read(app, |lp, _| lp.is_left_panel_open(app));
        Some(if left_open {
            panel_core::ui::Icon::ChevronLeftDouble
        } else {
            panel_core::ui::Icon::ChevronRightDouble
        })
    }

    /// 右栏目录头行里的左栏工具排：复用 LeftPanelView 的按钮状态与处理链
    /// （dispatch 进同一条 responder chain）。名单钮方向随左栏开合（开→收左、关→开左）；
    /// 搜索在本地有键位则吃键位，否则指 cmd+\ 唤出左栏后再用其原生键位。
    fn render_left_panel_toolbelt(&self, app: &AppContext) -> Vec<Box<dyn Element>> {
        use crate::workspace::view::left_panel::LeftPanelView;
        let Some(lp) = self.left_panel_view.as_ref() else {
            return vec![];
        };
        let appearance = Appearance::as_ref(app);
        let left_open = lp.read(app, |lp, _| lp.is_left_panel_open(app));
        lp.read(app, |lp, _| {
            lp.toolbelt_buttons
                .iter()
                .map(|config| {
                    let roster_button = matches!(
                        config.action,
                        crate::workspace::view::LeftPanelAction::ProjectExplorer
                    );
                    let mut config = config.clone();
                    if roster_button {
                        // U20e：名单面板回左栏，开合方向与左栏惯例一致——
                        // 开=朝左收（ChevronLeftDouble），关=朝右扩（ChevronRightDouble）。
                        config.icon = if left_open {
                            icons::Icon::ChevronLeftDouble
                        } else {
                            icons::Icon::ChevronRightDouble
                        };
                    }
                    if config.tooltip_keybinding.is_none() {
                        config.tooltip_keybinding =
                            keybinding_name_to_display_string("workspace:toggle_left_panel", app);
                    }
                    LeftPanelView::render_toolbelt_button_flipped(&config, appearance)
                })
                .collect()
        })
    }

    /// Directory tab：挂 per-pane-group 的 FileTreeView（同一 handle 一帧只挂这一处）。
    #[cfg(feature = "local_fs")]
    fn render_directory_tab(&self, app: &AppContext) -> Option<Box<dyn Element>> {
        let pane_group = self.active_pane_group.as_ref()?;
        let file_tree_view = self
            .working_directories_model
            .as_ref(app)
            .get_file_tree_view(pane_group.id())?;
        Some(Shrinkable::new(1.0, ChildView::new(&file_tree_view).finish()).finish())
    }

    #[cfg(not(feature = "local_fs"))]
    fn render_directory_tab(&self, _app: &AppContext) -> Option<Box<dyn Element>> {
        None
    }

    fn render_panel_content(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);

        // Directory tab：右栏打开且当前标签是目录时显示文件树。
        if self.active_tab.get().is_directory() {
            let header = self.render_tab_header(appearance, app);
            if let Some(tree) = self.render_directory_tab(app) {
                return Flex::column().with_child(header).with_child(tree).finish();
            }
            let body = Shrinkable::new(
                1.0,
                Container::new(
                    Text::new_inline(
                        "暂无可展示的目录".to_string(),
                        appearance.ui_font_family(),
                        appearance.ui_font_size(),
                    )
                    .with_color(
                        appearance
                            .theme()
                            .sub_text_color(appearance.theme().background())
                            .into(),
                    )
                    .finish(),
                )
                .with_padding_left(16.)
                .with_padding_top(12.)
                .finish(),
            )
            .finish();
            return Flex::column().with_child(header).with_child(body).finish();
        }

        let close_button = self.close_button(appearance, app);

        let Some(state) = &self.code_review_state else {
            let simple_header = self.render_simple_header(close_button);
            return Flex::column()
                .with_child(simple_header)
                .with_child(
                    Shrinkable::new(1.0, CodeReviewView::render_loading_state(appearance)).finish(),
                )
                .finish();
        };

        let selected_repo_path = state.selected_repo_path.as_ref().filter(|repo_path| {
            if repo_path.is_remote() {
                false
            } else {
                state.available_repos.contains(repo_path)
            }
        });

        let Some(selected_repo_path) = selected_repo_path else {
            let simple_header = self.render_simple_header(close_button);

            #[cfg(feature = "local_fs")]
            let no_repo_body = {
                let open_repo_button =
                    || Some(ChildView::new(&self.open_repository_button).finish());
                if let Some(env) = &self.code_review_session_env {
                    if env.is_remote {
                        // No "Open repository" CTA when the session is remote — the
                        // button navigates to a local folder, which is not meaningful
                        // in a remote session.
                        CodeReviewView::render_remote_state(appearance, None)
                    } else if env.is_wsl {
                        CodeReviewView::render_wsl_state(appearance, open_repo_button())
                    } else {
                        CodeReviewView::render_not_repo_state(appearance, open_repo_button())
                    }
                } else {
                    CodeReviewView::render_not_repo_state(appearance, open_repo_button())
                }
            };

            #[cfg(not(feature = "local_fs"))]
            let no_repo_body = CodeReviewView::render_not_repo_state(appearance, None);

            return Flex::column()
                .with_child(simple_header)
                .with_child(Shrinkable::new(1.0, no_repo_body).finish())
                .finish();
        };

        let current_code_review_view = self.active_pane_group.as_ref().and_then(|pane_group| {
            let pane_group_id = pane_group.id();
            self.working_directories_model
                .as_ref(app)
                .get_code_review_view(pane_group_id, selected_repo_path)
        });

        if let Some(code_review_view) = current_code_review_view {
            let header = if FeatureFlag::GitOperationsInCodeReview.is_enabled() {
                self.render_header(&code_review_view, appearance, app)
            } else {
                self.render_header_legacy(appearance, app)
            };
            let code_review_content =
                Shrinkable::new(1.0, ChildView::new(&code_review_view).finish()).finish();

            Flex::column()
                .with_child(header)
                .with_child(code_review_content)
                .finish()
        } else {
            let simple_header = self.render_simple_header(close_button);
            Flex::column()
                .with_child(simple_header)
                .with_child(
                    Shrinkable::new(1.0, CodeReviewView::render_loading_state(appearance)).finish(),
                )
                .finish()
        }
    }

    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    fn render_maximize_pane_button(&self) -> Box<dyn Element> {
        ConstrainedBox::new(ChildView::new(&self.maximize_button).finish())
            .with_height(panel_core::ui::icons::ICON_DIMENSIONS)
            .with_width(panel_core::ui::icons::ICON_DIMENSIONS)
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
    /// considered available (non-CLI Panel terminals require AI to be on).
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
                        .unwrap_or(ReviewDestination::Panel)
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
            RightPanelAction::ActivateTab(tab) => {
                self.show_tab(*tab, ctx);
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
        let panel_content = self.render_panel_content(app);

        if self.is_maximized(app) {
            return Shrinkable::new(1.0, panel_content).finish();
        }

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
    }
}
