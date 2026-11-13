use std::collections::HashSet;
use std::path::PathBuf;

use cute_core::ui::theme::color::internal_colors;
use cute_core::ui::Icon;
use cute_util::path::LineAndColumnArg;
use cuteui::elements::{
    resizable_state_handle, Border, ChildView, ConstrainedBox, Container, CrossAxisAlignment, DragBarSide,
    Element, Empty, Flex, MainAxisAlignment, MainAxisSize, MouseStateHandle, ParentElement,
    Resizable, ResizableStateHandle, Shrinkable,
};
use cuteui::platform::Cursor;
use cuteui::ui_components::components::{Coords, UiComponent, UiComponentStyles};
use cuteui::{
    AppContext, Entity, FocusContext, ModelHandle, SingletonEntity, TypedActionView, View,
    ViewContext, ViewHandle, WeakViewHandle, UpdateView,
};

use crate::appearance::Appearance;
use crate::code::buffer_location::LocalOrRemotePath;
#[cfg(feature = "local_fs")]
use crate::code::file_tree::FileTreeEvent;
use crate::code::file_tree::FileTreeView;
use crate::coding_panel_enablement_state::CodingPanelEnablementState;
use crate::editor::Event as EditorEvent;
use crate::local_storage_types::panel::{
    COLLAPSED_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH_RATIO, MIN_SIDEBAR_WIDTH,
};
use crate::menu::{MenuItem, MenuItemFields};
use crate::pane_group::pane::view::header::components::HEADER_EDGE_PADDING;
use crate::pane_group::pane::view::header::PANE_HEADER_HEIGHT;
use crate::pane_group::working_directories::WorkingDirectory;
use crate::pane_group::{
    PaneGroup, WorkingDirectoriesEvent, WorkingDirectoriesModel, {self},
};
use crate::settings_view::keybindings::{KeybindingChangedEvent, KeybindingChangedNotifier};
use crate::terminal::resizable_data::{ModalType, ResizableData};
use crate::ui_components::buttons::{icon_button, icon_button_with_color};
use crate::ui_components::icons;
use crate::util::bindings::keybinding_name_to_display_string;
#[cfg(feature = "local_fs")]
use crate::util::file::external_editor::EditorSettings;
#[cfg(feature = "local_fs")]
use crate::util::openable_file_type::resolve_file_target_with_editor_choice;
use crate::util::openable_file_type::FileTarget;
use crate::workspace::view::global_search::view::{
    Event as GlobalSearchViewEvent, GlobalSearchEntryFocus, GlobalSearchView,
};
use crate::workspace::view::agent_sidebar::{AgentSidebarView, AgentSidebarAction, AgentContextMenuAction};
use crate::workspace::view::create_agent_dialog::{CreateAgentDialogView, CreateAgentDialogAction};
use crate::workspace::view::{
    LEFT_PANEL_AGENT_LIST_BINDING_NAME, LEFT_PANEL_GLOBAL_SEARCH_BINDING_NAME,
    LEFT_PANEL_PROJECT_EXPLORER_BINDING_NAME, OPEN_GLOBAL_SEARCH_BINDING_NAME,
    TOGGLE_PROJECT_EXPLORER_BINDING_NAME,
};
use crate::workspace::WorkspaceAction;
use crate::ai::agent_conversations_model::AgentConversationsModel;

#[derive(Default)]
struct MouseStateHandles {
    agent_list_button: MouseStateHandle,
    project_explorer_button: MouseStateHandle,
    global_search_button: MouseStateHandle,
}

#[derive(Clone, Debug)]
pub enum LeftPanelAction {
    AgentList,
    ProjectExplorer,
    GlobalSearch { entry_focus: GlobalSearchEntryFocus },
    AgentContextMenu { action: AgentContextMenuAction },
}

#[allow(clippy::large_enum_variant)]
pub enum LeftPanelEvent {
    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    FileTree(pane_group::Event),
    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    OpenFileWithTarget {
        location: LocalOrRemotePath,
        target: FileTarget,
        line_col: Option<LineAndColumnArg>,
    },
    /// 点左栏某个 agent → 打开「与该 agent 的单人群会话」协作 tab（群名由 left_panel 侧算好传入）。
    OpenAgentConversationTab {
        group_name: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolPanelView {
    AgentList,
    ProjectExplorer,
    GlobalSearch { entry_focus: GlobalSearchEntryFocus },
}

/// Encapsulates the active view state to enforce that all mutations go through
/// `active_view_state::set`, which handles necessary side effects.
mod active_view_state {
    use cuteui::ViewContext;

    use super::ToolPanelView;

    pub struct ActiveViewState(ToolPanelView);

    impl ActiveViewState {
        pub fn get(&self) -> ToolPanelView {
            self.0
        }
    }

    pub fn new(view: ToolPanelView) -> ActiveViewState {
        ActiveViewState(view)
    }

    pub fn set(
        left_panel: &mut super::LeftPanelView,
        new_view: ToolPanelView,
        ctx: &mut ViewContext<super::LeftPanelView>,
    ) {
        left_panel.active_view.0 = new_view;
        left_panel.update_button_active_states();
        ctx.notify();

        left_panel.update_active_file_tree_subscription_state(ctx);
    }
}

pub struct ToolbeltButtonConfig {
    pub icon: cute_core::ui::Icon,
    /// Optional icon to use when the given toolbelt option is in an active state.
    pub active_icon: Option<cute_core::ui::Icon>,
    pub tooltip_text: String,
    pub action: LeftPanelAction,
    /// Whether the button should be rendered with an "active" state.
    pub render_with_active_state: bool,
    /// Ordered list of binding names used to populate the tooltip keybinding display.
    ///
    /// Earlier bindings in the list are preferred in the tooltip.
    pub tooltip_keybinding_names: Vec<&'static str>,
    /// Cached keybinding display string for the tooltip.
    ///
    /// This is updated in response to [`KeybindingChangedEvent`]s.
    pub tooltip_keybinding: Option<String>,
}

/// 左栏 agent 右键菜单的显示状态（U1/U4）。
///
/// 只存 `offset`：**给哪个 agent 开菜单**在填充菜单项时就已捕获进各 action 的 payload，
/// 状态里再存一份 `agent_id` 没人读 —— 那正是本轮要消灭的"孤儿字段"形态。
///
/// `offset` 是**相对本面板**的坐标：右键回调给的是全局指针坐标，而菜单 overlay
/// 挂在本面板的 Stack 上，故须先减去面板自身 bounds 原点 —— 与仓内已验证写法一致
/// （`code/file_tree/view.rs:2065-2075`、`workspace/view/conversation_list/item.rs:352`）。
struct AgentMenuState {
    offset: pathfinder_geometry::vector::Vector2F,
}

pub struct LeftPanelView {
    resizable_state_handle: ResizableStateHandle,
    mouse_state_handles: MouseStateHandles,
    close_button_mouse_state: MouseStateHandle,
    active_view: active_view_state::ActiveViewState,
    toolbelt_buttons: Vec<ToolbeltButtonConfig>,
    active_pane_group: Option<WeakViewHandle<PaneGroup>>,
    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    working_directories_model: ModelHandle<WorkingDirectoriesModel>,
    is_agent_management_view_open: bool,
    panel_position: super::PanelPosition,
    agent_sidebar_view: ViewHandle<AgentSidebarView>,
    agent_context_menu: ViewHandle<crate::menu::Menu<LeftPanelAction>>,
    /// 左栏 agent 右键菜单状态（U4）：既要知道"给哪个 agent 开"，也要知道"弹在哪"。
    /// 以前只存 agent_id（且从没被读）而渲染写死窗口左上角 → 菜单永远不在光标处。
    show_agent_context_menu: Option<AgentMenuState>,
    /// 供 `element_position_by_id` 反查面板自身 bounds 的锚点 id（U4 坐标换算用）。
    agent_menu_anchor_id: String,
    /// 折叠状态：true = 折叠成图标模式（mini），false = 展开
    collapsed: bool,
    /// 创建 Agent 弹框
    create_agent_dialog_view: ViewHandle<CreateAgentDialogView>,
    show_create_agent_dialog: bool,
}

fn toolbelt_tooltip_keybinding(binding_names: &[&'static str], app: &AppContext) -> Option<String> {
    let mut parts = Vec::new();
    let mut seen = HashSet::new();

    // Preserve caller-provided ordering so we can prioritize specific bindings.
    for binding_name in binding_names {
        if let Some(displayed) = keybinding_name_to_display_string(binding_name, app) {
            if seen.insert(displayed.clone()) {
                parts.push(displayed);
            }
        }
    }

    (!parts.is_empty()).then(|| parts.join(", "))
}

impl LeftPanelView {
    pub fn new(
        working_directories_model: ModelHandle<WorkingDirectoriesModel>,
        views: Vec<ToolPanelView>,
        ctx: &mut ViewContext<Self>,
    ) -> Self {
        let resizable_data_handle = ResizableData::handle(ctx);
        let resizable_state_handle = match resizable_data_handle
            .as_ref(ctx)
            .get_handle(ctx.window_id(), ModalType::LeftPanelWidth)
        {
            Some(handle) => handle,
            None => {
                log::error!("Couldn't retrieve left panel resizable state handle.");
                resizable_state_handle(600.0)
            }
        };

        let active_view = views
            .first()
            .copied()
            .unwrap_or(ToolPanelView::ProjectExplorer);
        let toolbelt_buttons = views
            .iter()
            .map(|view| Self::create_toolbelt_button_config(view, ctx))
            .collect();

        ctx.subscribe_to_model(
            &KeybindingChangedNotifier::handle(ctx),
            |me, _, event, ctx| match event {
                KeybindingChangedEvent::BindingChanged { .. } => {
                    for button in &mut me.toolbelt_buttons {
                        button.tooltip_keybinding =
                            toolbelt_tooltip_keybinding(&button.tooltip_keybinding_names, ctx);
                    }

                    ctx.notify();
                }
            },
        );

        ctx.subscribe_to_model(&working_directories_model, |me, _, event, ctx| {
            if let WorkingDirectoriesEvent::DirectoriesChanged {
                pane_group_id,
                directories,
            } = event
            {
                let Some(active_pane_group) = &me.active_pane_group else {
                    return;
                };
                let Some(active_pane_group) = active_pane_group.upgrade(ctx) else {
                    return;
                };
                if active_pane_group.id() != *pane_group_id {
                    return;
                }
                let has_terminal_session = directories.iter().any(|dir| dir.terminal_id.is_some());

                // Split directories into local and remote.
                let local_paths: Vec<PathBuf> = directories
                    .iter()
                    .filter_map(|d| d.path.to_local_path().map(|p| p.to_path_buf()))
                    .collect();
                #[allow(unused_variables)]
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

                // Update GlobalSearchView root directories (local only).
                let global_search_view =
                    me.get_or_create_global_search_view_for_pane_group(active_pane_group.id(), ctx);
                global_search_view.update(ctx, |view, view_ctx| {
                    view.set_root_directories(local_paths.clone(), view_ctx);
                });

                // Directories are already in display order (most recent first) from the model
                let local_directories = deduplicate_by_directory_name(local_paths);
                let file_tree_view =
                    me.get_or_create_file_tree_view_for_pane_group(active_pane_group.id(), ctx);

                let is_visible =
                    active_pane_group.as_ref(ctx).left_panel_open && me.is_file_tree_active();
                file_tree_view.update(ctx, |view, ctx| {
                    view.set_root_directories(local_directories, ctx);
                    #[cfg(feature = "local_fs")]
                    view.set_remote_root_directories(&remote_repos, ctx);
                    view.set_has_terminal_session(has_terminal_session, ctx);
                    view.set_is_active(is_visible, ctx);

                    if is_visible {
                        view.auto_expand_to_most_recent_directory(ctx);
                    }
                });
                ctx.notify();
            }
        });

        // Create AgentSidebarView for the AgentList panel (OpenBot-style channel list)
        let agent_sidebar_view = ctx.add_typed_action_view(|ctx| {
            let mut view = AgentSidebarView::new(ctx);
            view.load_agents(ctx);
            view
        });

        // Subscribe to AgentSidebarView events (select agent, new conversation, etc.)
        ctx.subscribe_to_view(&agent_sidebar_view, |me, _, event, ctx| {
            me.handle_agent_sidebar_event(event, ctx);
        });

        // Subscribe to search editor events to update search_query
        let search_editor = agent_sidebar_view.as_ref(ctx).search_editor.clone();
        ctx.subscribe_to_view(&search_editor, move |me, editor_view, event, ctx| {
            if matches!(event, EditorEvent::Edited(_)) {
                let text = editor_view.as_ref(ctx).buffer_text(ctx);
                me.agent_sidebar_view.update(ctx, |view, view_ctx| {
                    view.search_query = text;
                    // U3（必修）：框架的 `notify()` 是**每视图粒度**（app.rs:3127 只把
                    // 该 view_id 加进 window_invalidations.updated），而过滤是在子视图
                    // `render()` 里算的。以前闭包丢掉 view_ctx、不 notify 子视图 →
                    // 侧栏不重渲染 → **搜索打字后列表毫无反应**。
                    view_ctx.notify();
                });
            }
        });

        // Subscribe to AgentConversationsModel to refresh the agent list when conversations change
        ctx.subscribe_to_model(
            &AgentConversationsModel::handle(ctx),
            |me, _, _event, ctx| {
                me.agent_sidebar_view.update(ctx, |view, ctx| {
                    view.load_agents(ctx);
                });
            },
        );

        // Create context menu for agent right-click
        let theme = Appearance::as_ref(ctx).theme();
        let border_color = internal_colors::fg_overlay_2(theme).into();
        let agent_context_menu = ctx.add_typed_action_view(move |_| {
            crate::menu::Menu::new()
                .with_border(Border::all(1.).with_border_color(border_color))
                .with_drop_shadow()
                .prevent_interaction_with_other_elements()
        });

        // U1（必修 bug）：菜单带 `prevent_interaction_with_other_elements()`，
        // 它会拦截背后的点击；而父级若不订阅菜单的 `Event::Close`，
        // `show_agent_context_menu` 就只在"点了某个菜单项"时才清零 ——
        // 于是**点空白处 / 按 Esc 关不掉**，一块透明遮罩永久盖住整个左栏，
        // 表现就是"弹框点不动 / 左栏忽然全都不能操作"。
        // 写法对齐仓内既有实现：`code/file_tree/view.rs:2382-2388`、`settings_view/mod.rs:1536-1541`。
        ctx.subscribe_to_view(&agent_context_menu, |me, _, event, ctx| {
            if let crate::menu::Event::Close { .. } = event {
                me.show_agent_context_menu = None;
                ctx.notify();
            }
        });

        // 菜单锚点 id：render 时把面板 bounds 存进 position cache，
        // 右键坐标据此换算成"相对本面板"的偏移（U4）。
        let agent_menu_anchor_id = format!("left_panel_agent_menu_{}", ctx.view_id());

        // Create CreateAgentDialogView
        let create_agent_dialog_view = ctx.add_typed_action_view(|ctx| CreateAgentDialogView::new(ctx));
        let create_agent_dialog_view_for_sub = create_agent_dialog_view.clone();

        // Subscribe to CreateAgentDialogView events
        ctx.subscribe_to_view(&create_agent_dialog_view, move |me, _, event, ctx| {
            match event {
                CreateAgentDialogAction::Confirm => {
                    log::info!("Left panel: create agent confirmed");
                    // 一次原子读出「表单数据 + 是否编辑态」：编辑态走更新（保留原 id/创建时间），
                    // 新建态走创建。修掉旧代码"编辑"只改 updated_at、根本不落编辑内容的假实现。
                    let (data, editing_id) = create_agent_dialog_view_for_sub
                        .update(ctx, |dialog, ctx| (dialog.take_data(ctx), dialog.editing_id.clone()));
                    let result = match editing_id {
                        Some(id) => match cute_agent_group::AgentStorage::load(&id) {
                            Some(mut agent) => {
                                let old_name = agent.name.clone();
                                agent.name = data.name.clone();
                                agent.description = data.description;
                                agent.model = data.model;
                                agent.system_prompt = data.system_prompt;
                                // C5：头像色由用户在对话框色板选定，落盘到配置（不再是哈希猜色）。
                                agent.avatar_color = data.avatar_color;
                                let saved = cute_agent_group::AgentStorage::save(&agent);
                                // B1：若 agent 改名，级联把各存档里它的成员名 / 单聊档标题一并改掉，
                                // 否则群里和会话 tab 还显示旧名字。
                                if saved.is_ok() && old_name != data.name {
                                    let n = crate::pane_group::pane::agent_group_model::rename_agent_everywhere(&id, &data.name);
                                    log::info!("Left panel: agent 改名级联更新 {n} 个存档");
                                }
                                saved
                            }
                            None => Err(format!("要编辑的 agent 不存在: {id}")),
                        },
                        None => {
                            let mut agent = cute_agent_group::AgentConfig::new(data.name);
                            agent.description = data.description;
                            agent.model = data.model;
                            agent.system_prompt = data.system_prompt;
                            // C5：新建同样写入用户所选头像色。
                            agent.avatar_color = data.avatar_color;
                            cute_agent_group::AgentStorage::save(&agent)
                        }
                    };
                    match result {
                        Ok(()) => {
                            me.agent_sidebar_view.update(ctx, |view, app_ctx| {
                                view.load_agents(app_ctx);
                            });
                            // 复位到新建态并关闭，避免下次"新建 Agent"仍带着这次的编辑 id。
                            create_agent_dialog_view_for_sub.update(ctx, |dialog, c| dialog.reset(c));
                            me.show_create_agent_dialog = false;
                        }
                        Err(e) => {
                            // X1（R-3）：失败必须可见，且**不关框、不清输入**——把错误回灌进
                            // 对话框红字显示，用户改完可原地重试。旧实现 log 后照样关框，
                            // 等于"框消失了但什么都没存"，是典型的静默失败。
                            log::error!("Failed to save agent: {}", e);
                            let msg = format!("保存失败：{e}");
                            create_agent_dialog_view_for_sub.update(ctx, |dialog, c| {
                                dialog.show_error(msg);
                                c.notify();
                            });
                        }
                    }
                }
                CreateAgentDialogAction::Cancel => {
                    log::info!("Left panel: create agent cancelled");
                    create_agent_dialog_view_for_sub.update(ctx, |dialog, ctx| dialog.reset(ctx));
                    me.show_create_agent_dialog = false;
                }
                _ => {}
            }
            ctx.notify();
        });

        let mut view = Self {
            resizable_state_handle,
            mouse_state_handles: Default::default(),
            close_button_mouse_state: Default::default(),
            active_view: active_view_state::new(active_view),
            toolbelt_buttons,
            active_pane_group: None,
            working_directories_model,
            is_agent_management_view_open: false,
            panel_position: super::PanelPosition::Left,
            agent_sidebar_view,
            agent_context_menu,
            show_agent_context_menu: None,
            agent_menu_anchor_id,
            collapsed: false,
            create_agent_dialog_view,
            show_create_agent_dialog: false,
        };
        view.update_button_active_states();

        view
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
    /// 折叠态由 `render` 以固定 `COLLAPSED_SIDEBAR_WIDTH` 直接渲染，不经过
    /// `Resizable`；这里只翻转标志，保留用户真实的展开宽度。
    pub fn toggle_collapsed(&mut self, ctx: &mut ViewContext<Self>) {
        self.collapsed = !self.collapsed;
        ctx.notify();
    }

    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    pub fn show_create_agent_dialog(&mut self, ctx: &mut ViewContext<Self>) {
        self.show_create_agent_dialog = true;
        // 必须 focus 弹框，否则里面的 EditorView 拿不到键盘事件
        ctx.focus(&self.create_agent_dialog_view);
        ctx.notify();
    }

    /// Updates the available tool panel views.
    /// If the currently active view is no longer available, switches to the first available view.
    pub fn update_available_views(
        &mut self,
        views: Vec<ToolPanelView>,
        ctx: &mut ViewContext<Self>,
    ) {
        // Check if the current active view is still available
        let current_view = self.active_view.get();
        let is_current_view_available = views.iter().any(|v| {
            // Use discriminant comparison for GlobalSearch since it has inner data
            match (v, &current_view) {
                (ToolPanelView::GlobalSearch { .. }, ToolPanelView::GlobalSearch { .. }) => true,
                _ => std::mem::discriminant(v) == std::mem::discriminant(&current_view),
            }
        });

        // Rebuild toolbelt buttons
        self.toolbelt_buttons = views
            .iter()
            .map(|view| Self::create_toolbelt_button_config(view, ctx))
            .collect();

        // If current view is no longer available, switch to the first available view
        if !is_current_view_available {
            if let Some(first_view) = views.first().copied() {
                active_view_state::set(self, first_view, ctx);
            }
        } else {
            self.update_button_active_states();
        }

        ctx.notify();
    }

    fn create_toolbelt_button_config(
        view: &ToolPanelView,
        ctx: &ViewContext<Self>,
    ) -> ToolbeltButtonConfig {
        match view {
            ToolPanelView::AgentList => {
                let tooltip_keybinding_names = vec![LEFT_PANEL_AGENT_LIST_BINDING_NAME];

                ToolbeltButtonConfig {
                    icon: Icon::AgentMode,
                    active_icon: None,
                    tooltip_text: "Agent list".to_string(),
                    action: LeftPanelAction::AgentList,
                    render_with_active_state: false,
                    tooltip_keybinding: toolbelt_tooltip_keybinding(&tooltip_keybinding_names, ctx),
                    tooltip_keybinding_names,
                }
            }
            ToolPanelView::ProjectExplorer => {
                let tooltip_keybinding_names = vec![
                    LEFT_PANEL_PROJECT_EXPLORER_BINDING_NAME,
                    TOGGLE_PROJECT_EXPLORER_BINDING_NAME,
                ];

                ToolbeltButtonConfig {
                    icon: Icon::FileCopy,
                    active_icon: None,
                    tooltip_text: "Project explorer".to_string(),
                    action: LeftPanelAction::ProjectExplorer,
                    render_with_active_state: false,
                    tooltip_keybinding: toolbelt_tooltip_keybinding(&tooltip_keybinding_names, ctx),
                    tooltip_keybinding_names,
                }
            }
            ToolPanelView::GlobalSearch { .. } => {
                let tooltip_keybinding_names = vec![
                    LEFT_PANEL_GLOBAL_SEARCH_BINDING_NAME,
                    OPEN_GLOBAL_SEARCH_BINDING_NAME,
                ];

                ToolbeltButtonConfig {
                    icon: Icon::Search,
                    active_icon: None,
                    tooltip_text: "Global search".to_string(),
                    action: LeftPanelAction::GlobalSearch {
                        entry_focus: GlobalSearchEntryFocus::QueryEditor,
                    },
                    render_with_active_state: false,
                    tooltip_keybinding: toolbelt_tooltip_keybinding(&tooltip_keybinding_names, ctx),
                    tooltip_keybinding_names,
                }
            }
        }
    }

    fn get_or_create_global_search_view_for_pane_group(
        &mut self,
        pane_group_id: cuteui::EntityId,
        ctx: &mut ViewContext<Self>,
    ) -> ViewHandle<GlobalSearchView> {
        if let Some(view) = self
            .working_directories_model
            .as_ref(ctx)
            .get_global_search_view(pane_group_id)
        {
            return view;
        }

        let global_search_view = ctx.add_typed_action_view(GlobalSearchView::new);

        ctx.subscribe_to_view(&global_search_view, |me, _, event, ctx| {
            me.handle_global_search_event(event, ctx);
        });

        self.working_directories_model.update(ctx, |model, _ctx| {
            model.store_global_search_view(pane_group_id, global_search_view.clone());
        });

        global_search_view
    }

    fn get_or_create_file_tree_view_for_pane_group(
        &mut self,
        pane_group_id: cuteui::EntityId,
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

        #[cfg(feature = "local_fs")]
        ctx.subscribe_to_view(&file_tree_view, |me, _, event, ctx| {
            me.handle_file_tree_event(event, ctx);
        });

        self.working_directories_model.update(ctx, |model, _ctx| {
            model.store_file_tree_view(pane_group_id, file_tree_view.clone());
        });

        file_tree_view
    }

    pub fn active_global_search_view(
        &self,
        app: &AppContext,
    ) -> Option<ViewHandle<GlobalSearchView>> {
        let pane_group_id = self
            .active_pane_group
            .as_ref()
            .and_then(|pane_group| pane_group.upgrade(app))
            .map(|pane_group| pane_group.id())?;
        self.working_directories_model
            .as_ref(app)
            .get_global_search_view(pane_group_id)
    }

    fn active_file_tree_view(&self, app: &AppContext) -> Option<ViewHandle<FileTreeView>> {
        let pane_group_id = self
            .active_pane_group
            .as_ref()
            .and_then(|pane_group| pane_group.upgrade(app))
            .map(|pane_group| pane_group.id())?;
        self.working_directories_model
            .as_ref(app)
            .get_file_tree_view(pane_group_id)
    }

    pub fn active_view(&self) -> ToolPanelView {
        self.active_view.get()
    }

    pub fn is_file_tree_active(&self) -> bool {
        self.active_view.get() == ToolPanelView::ProjectExplorer
    }

    pub(crate) fn auto_expand_active_file_tree_to_most_recent_directory(
        &mut self,
        ctx: &mut ViewContext<Self>,
    ) {
        if let Some(file_tree_view) = self.active_file_tree_view(ctx) {
            file_tree_view.update(ctx, |view, ctx| {
                view.auto_expand_to_most_recent_directory(ctx);
            });
        }
    }

    pub fn restore_active_view_from_snapshot(
        &mut self,
        view: ToolPanelView,
        ctx: &mut ViewContext<Self>,
    ) {
        active_view_state::set(self, view, ctx);
    }

    /// Updates the active pane group ID so we filter events correctly.
    pub fn set_active_pane_group(
        &mut self,
        pane_group: ViewHandle<PaneGroup>,
        working_directories_model: &ModelHandle<WorkingDirectoriesModel>,
        ctx: &mut ViewContext<Self>,
    ) {
        let pane_group_id = pane_group.id();

        let previous_pane_group_id = self
            .active_pane_group
            .as_ref()
            .and_then(|pane_group| pane_group.upgrade(ctx))
            .map(|pane_group| pane_group.id());

        self.active_pane_group = Some(pane_group.downgrade());

        if let Some(previous_pane_group_id) = previous_pane_group_id {
            if previous_pane_group_id != pane_group_id {
                self.deactivate_file_tree_view_for_pane_group(previous_pane_group_id, ctx);
            }
        }

        // Query the current state from the model
        let active_directories: Vec<WorkingDirectory> =
            working_directories_model.read(ctx, |model, _| {
                model
                    .most_recent_directories_for_pane_group(pane_group_id)
                    .map(|dirs| dirs.collect())
                    .unwrap_or_default()
            });
        let has_terminal_session = active_directories
            .iter()
            .any(|dir| dir.terminal_id.is_some());

        // Split directories into local and remote.
        let local_paths: Vec<PathBuf> = active_directories
            .iter()
            .filter_map(|d| d.path.to_local_path().map(|p| p.to_path_buf()))
            .collect();
        #[allow(unused_variables)]
        let remote_repos: Vec<repo_metadata::RemoteRepositoryIdentifier> = active_directories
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

        // Update GlobalSearchView root directories (local only).
        let global_search_view =
            self.get_or_create_global_search_view_for_pane_group(pane_group_id, ctx);
        global_search_view.update(ctx, |view, view_ctx| {
            view.set_root_directories(local_paths.clone(), view_ctx);
        });

        let local_directories = deduplicate_by_directory_name(local_paths);
        let active_file_model = pane_group.as_ref(ctx).active_file_model().clone();

        let file_tree_view = self.get_or_create_file_tree_view_for_pane_group(pane_group_id, ctx);
        let left_panel_open = pane_group.as_ref(ctx).left_panel_open;
        let is_visible = left_panel_open && self.is_file_tree_active();
        file_tree_view.update(ctx, |view, ctx| {
            view.set_root_directories(local_directories, ctx);
            #[cfg(feature = "local_fs")]
            view.set_remote_root_directories(&remote_repos, ctx);
            view.set_has_terminal_session(has_terminal_session, ctx);
            view.set_active_file_model(active_file_model, ctx);
            view.set_is_active(is_visible, ctx);

            if is_visible {
                view.auto_expand_to_most_recent_directory(ctx);
            }
        });

        self.on_left_panel_visibility_changed(left_panel_open, ctx);

        ctx.notify();
    }

    pub fn update_coding_panel_enablement(
        &mut self,
        enablement: CodingPanelEnablementState,
        ctx: &mut ViewContext<Self>,
    ) {
        #[cfg(feature = "local_fs")]
        {
            if let Some(file_tree_view) = self.active_file_tree_view(ctx) {
                file_tree_view.update(ctx, |view, ctx| {
                    view.set_enablement_state(enablement, ctx);
                });
            }
        }

        if let Some(global_search_view) = self.active_global_search_view(ctx) {
            global_search_view.update(ctx, |view, view_ctx| {
                view.set_enablement_state(enablement, view_ctx);
            });
        }
    }

    pub fn focus_active_view_on_entry(&mut self, ctx: &mut ViewContext<Self>) {
        match self.active_view.get() {
            ToolPanelView::AgentList => {
                ctx.focus(&self.agent_sidebar_view);
            }
            ToolPanelView::ProjectExplorer => {
                if let Some(file_tree_view) = self.active_file_tree_view(ctx) {
                    file_tree_view.update(ctx, |view, ctx| {
                        view.on_left_panel_focused(ctx);
                    });
                    ctx.focus(&file_tree_view);
                }
            }
            ToolPanelView::GlobalSearch { entry_focus } => {
                if let Some(global_search_view) = self.active_global_search_view(ctx) {
                    global_search_view.update(ctx, |view, ctx| {
                        view.on_left_panel_focused(entry_focus, ctx);
                    });
                }

                active_view_state::set(
                    self,
                    ToolPanelView::GlobalSearch {
                        entry_focus: GlobalSearchEntryFocus::Results,
                    },
                    ctx,
                );
            }
        }
    }

    #[cfg(not(feature = "local_fs"))]
    fn handle_global_search_event(
        &mut self,
        _event: &GlobalSearchViewEvent,
        _ctx: &mut ViewContext<Self>,
    ) {
    }

    #[cfg(feature = "local_fs")]
    fn handle_global_search_event(
        &mut self,
        event: &GlobalSearchViewEvent,
        ctx: &mut ViewContext<Self>,
    ) {
        match event {
            GlobalSearchViewEvent::OpenMatch {
                path,
                line_number,
                column_num,
            } => {
                let line_col = LineAndColumnArg {
                    line_num: *line_number as usize,
                    column_num: *column_num,
                };

                let settings = EditorSettings::as_ref(ctx);
                let target = resolve_file_target_with_editor_choice(
                    path,
                    *settings.open_code_panels_file_editor,
                    *settings.prefer_markdown_viewer,
                    *settings.open_file_layout,
                    None,
                );

                ctx.emit(LeftPanelEvent::OpenFileWithTarget {
                    location: LocalOrRemotePath::Local(path.clone()),
                    target,
                    line_col: Some(line_col),
                });
            }
        }
    }

    #[cfg(feature = "local_fs")]
    fn handle_file_tree_event(&mut self, event: &FileTreeEvent, ctx: &mut ViewContext<Self>) {
        match event {
            FileTreeEvent::FileRenamed { old_path, new_path } => {
                ctx.emit(LeftPanelEvent::FileTree(pane_group::Event::FileRenamed {
                    old_path: old_path.clone(),
                    new_path: new_path.clone(),
                }));
            }
            FileTreeEvent::FileDeleted { path } => {
                ctx.emit(LeftPanelEvent::FileTree(pane_group::Event::FileDeleted {
                    path: path.clone(),
                }));
            }
            FileTreeEvent::AttachAsContext { path } => {
                ctx.emit(LeftPanelEvent::FileTree(
                    pane_group::Event::AttachPathAsContext { path: path.clone() },
                ));
            }
            FileTreeEvent::OpenFile {
                path,
                target,
                line_col,
            } => {
                ctx.emit(LeftPanelEvent::OpenFileWithTarget {
                    location: path.clone(),
                    target: target.clone(),
                    line_col: *line_col,
                });
            }
            FileTreeEvent::CDToDirectory { path } => {
                ctx.emit(LeftPanelEvent::FileTree(pane_group::Event::CDToDirectory {
                    path: path.clone(),
                }));
            }
            FileTreeEvent::OpenDirectoryInNewTab { path } => {
                ctx.emit(LeftPanelEvent::FileTree(
                    pane_group::Event::OpenDirectoryInNewTab { path: path.clone() },
                ));
            }
            FileTreeEvent::AddToWorkspace { path } => {
                ctx.emit(LeftPanelEvent::FileTree(
                    pane_group::Event::AddToWorkspace { path: path.clone() },
                ));
            }
        }
    }

    /// Handle events from the AgentSidebarView (agent group list panel)
    fn handle_agent_sidebar_event(
        &mut self,
        event: &AgentSidebarAction,
        ctx: &mut ViewContext<Self>,
    ) {
        match event {
            AgentSidebarAction::SelectAgent { agent_id } => {
                log::info!("Left panel: selected agent {:?}", agent_id);
                // 「会话基于具体 agent 直接创建」：为该 agent 复用/新建一个单成员会话群
                // （`与 {name} 的会话`），再让 workspace 按群名开协作 tab —— 复用已验证的
                // 群运行时（claude CLI 后端 + 持久化 + relay），不再开丢弃 agent 身份的通用 tab。
                match crate::pane_group::pane::agent_group_model::ensure_agent_conversation_group(
                    agent_id,
                ) {
                    Ok(group_name) => ctx.emit(LeftPanelEvent::OpenAgentConversationTab {
                        group_name,
                    }),
                    Err(e) => {
                        log::warn!("Left panel: 打开 agent 会话失败: {e}");
                    }
                }
            }
            AgentSidebarAction::NewAgent => {
                log::info!("Left panel: create new agent requested");
                self.show_create_agent_dialog = true;
                // 必须 focus 对话框：否则 Esc 绑定（context=id!(CreateAgentDialogView)）不生效、
                // 输入框也拿不到键盘（金标准 rewind 打开时同样 ctx.focus(&modal)）。
                ctx.focus(&self.create_agent_dialog_view);
                ctx.notify();
            }
            AgentSidebarAction::SearchQueryChanged(query) => {
                log::info!("Left panel: agent search query changed to {:?}", query);
                self.agent_sidebar_view.update(ctx, |view, ctx| {
                    view.search_query = query.clone();
                });
            }
            AgentSidebarAction::ContextMenuAction(menu_action) => {
                log::info!("Left panel: context menu action {:?}", menu_action);
                match menu_action {
                    crate::workspace::view::agent_sidebar::AgentContextMenuAction::ShowMenu { agent_id, position } => {
                        log::info!("Left panel: show context menu for agent {:?}", agent_id);
                        // 填充菜单项
                        let menu_items = vec![
                            MenuItemFields::new("新建 Agent")
                                .with_on_select_action(LeftPanelAction::AgentContextMenu { action: AgentContextMenuAction::NewAgent })
                                .into_item(),
                            MenuItemFields::new("编辑 Agent")
                                .with_on_select_action(LeftPanelAction::AgentContextMenu { action: AgentContextMenuAction::EditAgent { agent_id: agent_id.clone() } })
                                .into_item(),
                            MenuItem::Separator,
                            MenuItemFields::new("删除 Agent")
                                .with_on_select_action(LeftPanelAction::AgentContextMenu { action: AgentContextMenuAction::DeleteAgent { agent_id: agent_id.clone() } })
                                .into_item(),
                            // C1：去掉原先撒谎的「设置」项（菜单写了"设置"却只 log+选中，无面板）。
                            // agent 的高阶设置（tools/memory）已迁进**单聊会话 tab 的设置条**，
                            // 名字/描述/模型/系统提示/头像色仍由上面的「编辑 Agent」负责——一个字段一个入口。
                        ];
                        ctx.update_view(&self.agent_context_menu, |menu, view_ctx| {
                            menu.set_items(menu_items, view_ctx);
                        });
                        // U4：指针坐标是全局的，菜单挂在本面板 Stack 上 → 须减去面板原点；
                        // 取不到 bounds（首帧没存过）时退化为原始坐标，至少菜单能出现。
                        // 换算与右栏共用一份实现，避免两处口径漂移。
                        let panel_origin = ctx
                            .element_position_by_id(&self.agent_menu_anchor_id)
                            .map(|b| (b.origin().x(), b.origin().y()));
                        let offset =
                            crate::workspace::view::context_menu_offset(*position, panel_origin);
                        self.show_agent_context_menu = Some(AgentMenuState { offset });
                        ctx.focus(&self.agent_context_menu);
                        ctx.notify();
                    }
                    crate::workspace::view::agent_sidebar::AgentContextMenuAction::NewAgent => {
                        log::info!("Left panel: create new agent requested (open dialog)");
                        self.show_create_agent_dialog = true;
                        // focus 对话框：否则该入口下 Esc 不生效、输入框无键盘。
                        ctx.focus(&self.create_agent_dialog_view);
                        ctx.notify();
                    }
                    crate::workspace::view::agent_sidebar::AgentContextMenuAction::EditAgent { agent_id } => {
                        log::info!("Left panel: edit agent {:?}", agent_id);
                        // 真正编辑：载入配置 → 对话框进入编辑态（回填字段）→ 打开。
                        if let Some(cfg) = cute_agent_group::AgentStorage::load(agent_id) {
                            self.create_agent_dialog_view
                                .update(ctx, |dialog, ctx| dialog.begin_edit(cfg, ctx));
                            self.show_create_agent_dialog = true;
                            ctx.focus(&self.create_agent_dialog_view);
                            ctx.notify();
                        }
                    }
                    crate::workspace::view::agent_sidebar::AgentContextMenuAction::DeleteAgent { agent_id } => {
                        log::info!("Left panel: delete agent {:?}", agent_id);
                        // 删除 Agent 文件
                        if let Err(e) = cute_agent_group::AgentStorage::delete(agent_id) {
                            log::error!("Failed to delete agent: {}", e);
                        } else {
                            // B1：删 agent 后级联清场，避免留下幽灵成员 / 游离单聊档。
                            // - 所有工作群里指向该 agent 的成员一并摘除（否则群里挂着
                            //   一个已不存在的 agent，头像/计数失真）；
                            // - 该 agent 专属的单聊群存档整档删掉（A4 主键按 id 派生）。
                            // 两个动作都按 agent_id 精确匹配，绝不凭名字串猜删。
                            let purged = crate::pane_group::pane::agent_group_model::purge_agent_from_all_archives(agent_id);
                            log::info!("Left panel: 删除 agent 后级联清理 {purged} 个存档");
                            // 刷新列表
                            self.agent_sidebar_view.update(ctx, |view, app_ctx| {
                                view.load_agents(app_ctx);
                            });
                        }
                    }
                    // C1：原 `OpenSettings` 空壳分支随菜单项一并删除；
                    // agent 高阶设置（tools/memory）迁到单聊会话 tab 的设置条。
                }
                ctx.notify();
            }
        }
    }
}

impl Entity for LeftPanelView {
    type Event = LeftPanelEvent;
}

impl LeftPanelView {
    fn close_button(&self, appearance: &Appearance, app: &AppContext) -> Box<dyn Element> {
        let ui_builder = appearance.ui_builder().clone();
        let tooltip_keybinding =
            keybinding_name_to_display_string("workspace:toggle_left_panel", app);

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
            ctx.dispatch_typed_action(WorkspaceAction::ToggleLeftPanel);
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }

    fn update_button_active_states(&mut self) {
        for button in &mut self.toolbelt_buttons {
            button.render_with_active_state = match &button.action {
                LeftPanelAction::AgentList => {
                    self.active_view.get() == ToolPanelView::AgentList
                }
                LeftPanelAction::ProjectExplorer => {
                    self.active_view.get() == ToolPanelView::ProjectExplorer
                }
                LeftPanelAction::GlobalSearch { .. } => {
                    matches!(self.active_view.get(), ToolPanelView::GlobalSearch { .. })
                }
                LeftPanelAction::AgentContextMenu { .. } => false,
            };
        }
    }

    fn render_button(
        button_config: &ToolbeltButtonConfig,
        mouse_state: MouseStateHandle,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let action = button_config.action.clone();
        let ui_builder = appearance.ui_builder().clone();
        let tooltip_keybinding = button_config.tooltip_keybinding.clone();

        let icon_color = if button_config.render_with_active_state {
            appearance.theme().foreground().into_solid()
        } else {
            appearance
                .theme()
                .sub_text_color(appearance.theme().background())
                .into_solid()
        };

        let tooltip = if let Some(keybinding) = tooltip_keybinding {
            ui_builder
                .tool_tip_with_sublabel(button_config.tooltip_text.clone(), keybinding)
                .build()
                .finish()
        } else {
            ui_builder
                .tool_tip(button_config.tooltip_text.clone())
                .build()
                .finish()
        };

        let icon = if button_config.render_with_active_state {
            button_config.active_icon.unwrap_or(button_config.icon)
        } else {
            button_config.icon
        };

        icon_button(
            appearance,
            icon,
            button_config.render_with_active_state,
            mouse_state.clone(),
        )
        .with_tooltip(move || tooltip)
        .with_style(UiComponentStyles {
            font_color: Some(icon_color),
            height: Some(24.),
            width: Some(24.),
            padding: Some(Coords::uniform(4.)),
            ..Default::default()
        })
        .with_active_styles(UiComponentStyles {
            font_color: Some(icon_color),
            height: Some(24.),
            width: Some(24.),
            padding: Some(Coords::uniform(4.)),
            background: Some(internal_colors::fg_overlay_3(appearance.theme()).into()),
            ..Default::default()
        })
        .build()
        .on_click(move |ctx, _, _| {
            ctx.dispatch_typed_action(action.clone());
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }
}

impl LeftPanelView {
    pub fn handle_action_with_force_open(
        &mut self,
        action: &LeftPanelAction,
        force_open: bool,
        ctx: &mut ViewContext<Self>,
    ) {
        match action {
            LeftPanelAction::AgentList => {
                active_view_state::set(self, ToolPanelView::AgentList, ctx);
                if force_open {
                    // Reload agents when force-opening
                    self.agent_sidebar_view.update(ctx, |view, ctx| {
                        view.load_agents(ctx);
                    });
                }
            }
            LeftPanelAction::ProjectExplorer => {
                active_view_state::set(self, ToolPanelView::ProjectExplorer, ctx);
                if force_open {
                } else {
                }
            }
            LeftPanelAction::GlobalSearch { entry_focus } => {
                let was_active = self.active_view.get()
                    == ToolPanelView::GlobalSearch {
                        entry_focus: *entry_focus,
                    };
                active_view_state::set(
                    self,
                    ToolPanelView::GlobalSearch {
                        entry_focus: *entry_focus,
                    },
                    ctx,
                );
                if !was_active {}
            }
            LeftPanelAction::AgentContextMenu { action } => {
                log::info!("Left panel: agent context menu action {:?}", action);
                match action {
                    crate::workspace::view::agent_sidebar::AgentContextMenuAction::ShowMenu { .. } => {
                        // ShowMenu is handled in handle_agent_sidebar_event, not here
                    }
                    crate::workspace::view::agent_sidebar::AgentContextMenuAction::NewAgent => {
                        log::info!("Left panel: create new agent requested (open dialog)");
                        self.show_create_agent_dialog = true;
                        // focus 对话框：否则该入口下 Esc 不生效、输入框无键盘。
                        ctx.focus(&self.create_agent_dialog_view);
                        ctx.notify();
                    }
                    crate::workspace::view::agent_sidebar::AgentContextMenuAction::EditAgent { agent_id } => {
                        log::info!("Left panel: edit agent {:?}", agent_id);
                        // 真正编辑：载入配置 → 对话框进入编辑态（回填字段）→ 打开。
                        if let Some(cfg) = cute_agent_group::AgentStorage::load(agent_id) {
                            self.create_agent_dialog_view
                                .update(ctx, |dialog, ctx| dialog.begin_edit(cfg, ctx));
                            self.show_create_agent_dialog = true;
                            ctx.focus(&self.create_agent_dialog_view);
                            ctx.notify();
                        }
                    }
                    crate::workspace::view::agent_sidebar::AgentContextMenuAction::DeleteAgent { agent_id } => {
                        log::info!("Left panel: delete agent {:?}", agent_id);
                        // 删除 Agent 文件
                        if let Err(e) = cute_agent_group::AgentStorage::delete(agent_id) {
                            log::error!("Failed to delete agent: {}", e);
                        } else {
                            // B1：删 agent 后级联清场，避免留下幽灵成员 / 游离单聊档。
                            // - 所有工作群里指向该 agent 的成员一并摘除（否则群里挂着
                            //   一个已不存在的 agent，头像/计数失真）；
                            // - 该 agent 专属的单聊群存档整档删掉（A4 主键按 id 派生）。
                            // 两个动作都按 agent_id 精确匹配，绝不凭名字串猜删。
                            let purged = crate::pane_group::pane::agent_group_model::purge_agent_from_all_archives(agent_id);
                            log::info!("Left panel: 删除 agent 后级联清理 {purged} 个存档");
                            // 刷新列表
                            self.agent_sidebar_view.update(ctx, |view, app_ctx| {
                                view.load_agents(app_ctx);
                            });
                        }
                    }
                    // C1：原 `OpenSettings` 空壳分支随菜单项一并删除；
                    // agent 高阶设置（tools/memory）迁到单聊会话 tab 的设置条。
                }
                // 关闭菜单
                self.show_agent_context_menu = None;
                ctx.notify();
            }
        }
    }

    pub fn on_left_panel_visibility_changed(
        &self,
        _is_now_open: bool,
        ctx: &mut ViewContext<Self>,
    ) {
        self.update_active_file_tree_subscription_state(ctx);
    }

    fn deactivate_file_tree_view_for_pane_group(
        &self,
        pane_group_id: cuteui::EntityId,
        ctx: &mut ViewContext<Self>,
    ) {
        if let Some(view) = self
            .working_directories_model
            .as_ref(ctx)
            .get_file_tree_view(pane_group_id)
        {
            view.update(ctx, |view, ctx| {
                view.set_is_active(false, ctx);
            });
        }
    }

    fn update_active_file_tree_subscription_state(&self, ctx: &mut ViewContext<Self>) {
        let Some(active_pane_group) = self
            .active_pane_group
            .as_ref()
            .and_then(|pane_group| pane_group.upgrade(ctx))
        else {
            return;
        };

        let is_visible = active_pane_group.as_ref(ctx).left_panel_open
            && self.active_view.get() == ToolPanelView::ProjectExplorer;

        if let Some(file_tree_view) = self
            .working_directories_model
            .as_ref(ctx)
            .get_file_tree_view(active_pane_group.id())
        {
            file_tree_view.update(ctx, |view, ctx| {
                view.set_is_active(is_visible, ctx);
            });
        }
    }
}

impl TypedActionView for LeftPanelView {
    type Action = LeftPanelAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        self.handle_action_with_force_open(action, false, ctx);
    }
}

impl View for LeftPanelView {
    fn ui_name() -> &'static str {
        "LeftPanelView"
    }

    fn on_focus(&mut self, focus_ctx: &FocusContext, ctx: &mut ViewContext<Self>) {
        // Focus the active tool panel view on-left-panel-focus.
        if focus_ctx.is_self_focused() {
            match self.active_view.get() {
                ToolPanelView::AgentList => {
                    ctx.focus(&self.agent_sidebar_view);
                }
                ToolPanelView::ProjectExplorer => {
                    if let Some(view) = self.active_file_tree_view(ctx) {
                        ctx.focus(&view);
                    }
                }
                ToolPanelView::GlobalSearch { .. } => {
                    if let Some(view) = self.active_global_search_view(ctx) {
                        ctx.focus(&view);
                    }
                }
            }
        }
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);

        let mouse_state_handles = vec![
            self.mouse_state_handles.agent_list_button.clone(),
            self.mouse_state_handles.project_explorer_button.clone(),
            self.mouse_state_handles.global_search_button.clone(),
        ];

        // If there is only one button in the toolbelt row,
        // there is no need to show it as it's a bit redundant.
        let toolbelt_button_row = if self.toolbelt_buttons.len() > 1 {
            Some(
                Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_spacing(4.0)
                    .with_children(self.toolbelt_buttons.iter().zip(&mouse_state_handles).map(
                        |(button_config, mouse_state)| {
                            Self::render_button(button_config, mouse_state.clone(), appearance)
                        },
                    ))
                    .with_main_axis_size(MainAxisSize::Min)
                    .finish(),
            )
        } else {
            None
        };

        // 折叠时只显示工具栏按钮（固定窄宽，不走 Resizable，避免被 clamp）
        if self.collapsed {
            let column = Flex::column()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(8.0);

            let inner = if let Some(row) = toolbelt_button_row {
                column.with_child(row).finish()
            } else {
                column.finish()
            };
            return ConstrainedBox::new(
                Container::new(inner)
                    .with_background(appearance.theme().surface_1())
                    .with_padding_top(8.0)
                    .finish(),
            )
            .with_width(COLLAPSED_SIDEBAR_WIDTH)
            .finish();
        }

        let content_area: Box<dyn Element> = match self.active_view.get() {
            ToolPanelView::AgentList => {
                Shrinkable::new(
                    1.0,
                    Container::new(ChildView::new(&self.agent_sidebar_view).finish())
                        .with_padding_left(2.)
                        .with_padding_right(2.)
                        .finish(),
                )
                .finish()
            }
            ToolPanelView::ProjectExplorer => {
                if let Some(file_tree_view) = self.active_file_tree_view(app) {
                    Shrinkable::new(
                        1.0,
                        Container::new(ChildView::new(&file_tree_view).finish())
                            .with_padding_left(2.)
                            .with_padding_right(2.)
                            .finish(),
                    )
                    .finish()
                } else {
                    Shrinkable::new(1.0, Container::new(Empty::new().finish()).finish()).finish()
                }
            }
            ToolPanelView::GlobalSearch { .. } => {
                if let Some(global_search_view) = self.active_global_search_view(app) {
                    Shrinkable::new(
                        1.0,
                        Container::new(ChildView::new(&global_search_view).finish()).finish(),
                    )
                    .finish()
                } else {
                    Shrinkable::new(1.0, Container::new(Empty::new().finish()).finish()).finish()
                }
            }
        };

        let panel_content = Container::new({
            let column = Flex::column();

            let header_left = if let Some(row) = toolbelt_button_row {
                row
            } else {
                Flex::row().finish()
            };

            let header_row = Container::new(
                ConstrainedBox::new(
                    Flex::row()
                        .with_main_axis_size(MainAxisSize::Max)
                        .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_child(Shrinkable::new(1.0, header_left).finish())
                        .with_child(self.close_button(appearance, app))
                        .finish(),
                )
                .with_height(PANE_HEADER_HEIGHT)
                .finish(),
            )
            .with_padding_left(10.)
            .with_padding_right(HEADER_EDGE_PADDING)
            .finish();

            column
                .with_child(header_row)
                .with_child(Shrinkable::new(1.0, content_area).finish())
                .with_main_axis_size(MainAxisSize::Max)
                .finish()
        })
        .finish();

        // Wrap in Stack to support context menu overlay
        let mut stack = cuteui::elements::Stack::new().with_child(panel_content);

        if let Some(menu_state) = self.show_agent_context_menu.as_ref() {
            stack.add_positioned_overlay_child(
                ChildView::new(&self.agent_context_menu).finish(),
                cuteui::elements::OffsetPositioning::offset_from_parent(
                    // U4：弹在光标处（已换算为相对本面板的偏移），不再恒停窗口左上角。
                    menu_state.offset,
                    cuteui::elements::ParentOffsetBounds::WindowByPosition,
                    cuteui::elements::ParentAnchor::TopLeft,
                    cuteui::elements::ChildAnchor::TopLeft,
                ),
            );
        }

        // 建/编辑 Agent 对话框：规范模态——对话框自身 render 已铺满窗口做遮罩+居中卡片。
        // 这里作为 overlay 挂到根 Stack（WindowByPosition + Center/Center + 零偏移）：
        // overlay 层不受父面板裁剪、约束=窗口尺寸，故盖全窗、居中、拦住背后点击。
        if self.show_create_agent_dialog {
            stack.add_positioned_overlay_child(
                ChildView::new(&self.create_agent_dialog_view).finish(),
                cuteui::elements::OffsetPositioning::offset_from_parent(
                    pathfinder_geometry::vector::vec2f(0., 0.),
                    cuteui::elements::ParentOffsetBounds::WindowByPosition,
                    cuteui::elements::ParentAnchor::Center,
                    cuteui::elements::ChildAnchor::Center,
                ),
            );
        }

        // U4：把面板自身 bounds 存进 position cache，供右键时换算"相对面板"的菜单偏移
        // （与 `code/file_tree/view.rs:3002` 同一手法）。包一层不改变布局，只记录位置。
        let final_content = cuteui::elements::SavePosition::new(
            stack.finish(),
            self.agent_menu_anchor_id.as_str(),
        )
        .finish();

        if cuteui::platform::is_mobile_device() {
            return final_content;
        }

        let drag_side = match self.panel_position {
            super::PanelPosition::Left => DragBarSide::Right,
            super::PanelPosition::Right => DragBarSide::Left,
        };
        Resizable::new(self.resizable_state_handle.clone(), final_content)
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

fn deduplicate_by_directory_name(directories: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    directories
        .into_iter()
        .filter(|path| seen_paths.insert(path.clone()))
        .collect()
}
