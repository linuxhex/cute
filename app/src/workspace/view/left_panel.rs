use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use cute_agent_group::contract::color_for_identity;
use cute_agent_group::{Group, Role, RoleColor};
use cute_core::ui::theme::{color::internal_colors, Fill as ThemeFill};
use cute_core::ui::Icon;
use cute_util::path::LineAndColumnArg;
use cuteui::assets::asset_cache::AssetSource;
use cuteui::elements::{
    resizable_state_handle, Align, Border, CacheOption, ChildAnchor, ChildView,
    ClippedScrollStateHandle, ClippedScrollable, ConstrainedBox, Container, CornerRadius,
    CrossAxisAlignment, Dismiss, DragBarSide, Element, Empty, Fill, Flex, ForceWidthBox, Hoverable,
    Image, MainAxisAlignment, MainAxisSize, MouseState, MouseStateHandle, OffsetPositioning,
    ParentAnchor, ParentElement, ParentOffsetBounds, Radius, Resizable, ResizableStateHandle,
    ScrollbarWidth, Shrinkable, Stack, Text,
};
use cuteui::fonts::{Properties, Weight};
use cuteui::platform::Cursor;
use cuteui::ui_components::components::{Coords, UiComponent, UiComponentStyles};
use cuteui::{
    AppContext, Entity, EntityId, FocusContext, ModelHandle, SingletonEntity, TypedActionView,
    View, ViewContext, ViewHandle, WeakViewHandle,
};
use pathfinder_color::ColorU;
use pathfinder_geometry::vector::Vector2F;

use crate::appearance::Appearance;
use crate::code::buffer_location::LocalOrRemotePath;
#[cfg(feature = "local_fs")]
use crate::code::file_tree::{FileTreeEvent, FileTreeView};
use crate::coding_panel_enablement_state::CodingPanelEnablementState;
use crate::editor::{EditorOptions, EditorView, Event as EditorEvent, TextOptions};
use crate::local_storage_types::{MAX_SIDEBAR_WIDTH_RATIO, MIN_SIDEBAR_WIDTH};
use crate::pane_group::pane::view::header::components::HEADER_EDGE_PADDING;
use crate::pane_group::pane::view::header::PANE_HEADER_HEIGHT;
use crate::pane_group::working_directories::WorkingDirectory;
use crate::pane_group::{PaneGroup, WorkingDirectoriesEvent, WorkingDirectoriesModel};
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
use crate::view_components::action_button::{ActionButton, PrimaryTheme, SecondaryTheme};
use crate::workspace::view::global_search::view::{
    Event as GlobalSearchViewEvent, GlobalSearchEntryFocus, GlobalSearchView,
};
use crate::workspace::view::{
    LEFT_PANEL_GLOBAL_SEARCH_BINDING_NAME, LEFT_PANEL_PROJECT_EXPLORER_BINDING_NAME,
    OPEN_GLOBAL_SEARCH_BINDING_NAME, TOGGLE_PROJECT_EXPLORER_BINDING_NAME,
};
use crate::workspace::WorkspaceAction;

#[derive(Clone, Debug)]
pub enum LeftPanelAction {
    /// 切到名单视图（原 ProjectExplorer 动作位——键绑定/命令语义不变，落点改为名单）。
    ProjectExplorer,
    /// 切到旧目录树视图。
    Roster,
    GlobalSearch {
        entry_focus: GlobalSearchEntryFocus,
    },
    /// 点击名单行（携带角色 id 或群 id）：切换持久选中态。
    RosterRowClicked(String),
    /// ＋ 按钮：请求 Workspace 在指定位置弹出「新建角色 / 新建群」小菜单。
    ShowAddMenu(Vector2F),
    /// ＋ 按钮：打开新建弹层（角色走两步流程，第一步选 agent）。
    OpenCreate,
    /// ＋ 定位菜单里点「新建群」：直接切到群表单。
    SwitchCreateKind(CreateKind),
    /// 步骤①：选中某个可驱动 agent，进入步骤②（选已有角色 / 新建）。
    PickAgentForCreate(String),
    /// 步骤②：点「+ 新建角色」进入建角色表单。
    SwitchToNewRoleForm,
    /// 「← 换 agent」回退到步骤①。
    BackToPickAgent,
    /// 「← 回到已有角色」回退到步骤②。
    BackToPickRole,
    /// 步骤②点已有角色：直接坐下并关闭。
    SitExistingRole(String),
    /// 取消（关闭弹层，不落盘）。
    CancelCreate,
    /// 提交：读表单字段 → 契约校验 → 写 `.md` 载体 → 刷新名单。
    SubmitCreate,
    /// 群加人：勾选/取消某个候选 agent。
    ToggleMember(String),
    /// 步骤②b：新建角色表单里「坐下并保存」，座位绑定到步骤①选中的 agent。
    SaveNewRoleForAgent(String),
    /// 角色颜色 chip：按 `ROLE_COLORS` 下标定色（panel 随机默认 + 可点选改）。
    PickRoleColor(u8),
}

/// 弹层 overlay-view 的动作枚举：overlay 树内元素 dispatch 到这里，
/// overlay 的 handle_action 再转投回 LeftPanelView。
#[derive(Clone, Debug)]
pub enum LeftPanelOverlayAction {
    CancelCreate,
}

#[allow(clippy::large_enum_variant)]
pub enum LeftPanelEvent {
    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    OpenFileWithTarget {
        location: LocalOrRemotePath,
        target: FileTarget,
        line_col: Option<LineAndColumnArg>,
    },
    /// ＋ 新建弹层的宿主请求：`Some(id)` = 请在整窗根 Stack 挂遮罩（id 为申报的面板视图），
    /// `None` = 请卸载。面板宽度容不下卡片，故渲染责任上移到 Workspace。
    CreateOverlayRequest(Option<EntityId>),
    /// ＋ 按钮点击：请在指定位置弹出「新建角色 / 新建群」小菜单（workspace-level Menu）。
    ShowAddMenu(Vector2F),
    /// FileTreeView 事件转发（走 workspace 的 handle_left_panel_event → handle_file_tree_event，
    /// 与右栏 Directory tab 同一收敛点）。
    #[cfg(feature = "local_fs")]
    FileTree(crate::pane_group::Event),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolPanelView {
    /// 名单视图（角色+群混排）——panel roster 复刻后的默认左栏形态。
    Roster,
    /// 旧目录树视图（FileTreeView），9be6cf455 下线后按用户要求恢复。
    ProjectExplorer,
    GlobalSearch {
        entry_focus: GlobalSearchEntryFocus,
    },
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
        // 同一句柄不能一帧挂两处：左栏切到名单/搜索时，让右栏 Directory tab 去激活
        // per-pane-group 的 FileTreeView（与旧左栏同款保护）。
        if matches!(left_panel.active_view.get(), ToolPanelView::ProjectExplorer)
            && new_view != ToolPanelView::ProjectExplorer
        {
            left_panel.deactivate_file_tree_view_for_active_pane_group(ctx);
        } else if new_view == ToolPanelView::ProjectExplorer {
            // 进入目录树视图：喂数据并激活（与旧左栏同款路径）。
            left_panel.refresh_active_directories_for_file_tree(ctx);
        }
        left_panel.active_view.0 = new_view;
        left_panel.update_button_active_states();
        ctx.notify();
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

pub struct LeftPanelView {
    resizable_state_handle: ResizableStateHandle,
    active_view: active_view_state::ActiveViewState,
    toolbelt_buttons: Vec<ToolbeltButtonConfig>,
    active_pane_group: Option<WeakViewHandle<PaneGroup>>,
    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    working_directories_model: ModelHandle<WorkingDirectoriesModel>,
    is_agent_management_view_open: bool,
    panel_position: super::PanelPosition,
    /// 名单搜索行（panel ob-searchrow）：单行输入 + ＋ 新建按钮。
    roster_filter_editor: ViewHandle<EditorView>,
    roster_add_button_mouse_state: MouseStateHandle,
    /// 当前过滤词，随输入实时刷新；`render(&self)` 只读故用 RefCell 内部可变。
    roster_query: RefCell<String>,
    /// 名单纵向滚动状态（panel `.ob-list{overflow-y:auto}` 的等价式）。
    roster_scroll_state: ClippedScrollStateHandle,
    /// 当前选中条目（角色 id 或群 id）；点击行切换，跨帧持久（区别于 hover）。
    selected_roster_id: RefCell<Option<String>>,
    /// 名单缓存：避免每帧全量读盘。`None` = 未加载或已失效，渲染时命中则复用、
    /// 未命中才 `load_roster` 并回填；文件变更/增删后由 `invalidate_roster_cache` 置空。
    roster_cache: RefCell<Option<RosterCache>>,
    #[cfg(feature = "local_fs")]
    project_explorer_button_mouse_state: MouseStateHandle,
    #[cfg(feature = "local_fs")]
    global_search_button_mouse_state: MouseStateHandle,
    #[cfg(feature = "local_fs")]
    close_button_mouse_state: MouseStateHandle,
    /// ＋ 新建弹层当前形态（panel AddSeatDialog/CreateGroupForm 的等价式）。
    create_form: RefCell<Option<CreateKind>>,
    /// 新建角色的两步流程步骤（仅 Role 分支消费；群表单为 None）。
    create_step: RefCell<Option<CreateStep>>,
    /// 步骤①选中的 agent（`to_serialized_name`），供步骤②过滤其名下角色。
    selected_agent: RefCell<Option<String>>,
    /// 表单字段编辑器：首次打开对应形态时惰性建（`render(&self)` 只读，故用 RefCell 内部可变）。
    role_name_editor: RefCell<Option<ViewHandle<EditorView>>>,
    role_desc_editor: RefCell<Option<ViewHandle<EditorView>>>,
    role_persona_editor: RefCell<Option<ViewHandle<EditorView>>>,
    group_name_editor: RefCell<Option<ViewHandle<EditorView>>>,
    group_cwd_editor: RefCell<Option<ViewHandle<EditorView>>>,
    /// 群加人：可选 agent 的勾选集合（键为 `to_serialized_name`）。
    member_checked: RefCell<HashSet<String>>,
    /// 新建角色的颜色选择（panel rColor：默认随机、可点选改）。`None` = 尚未随机定色。
    role_color: RefCell<Option<RoleColor>>,
    /// 弹层底部动作按钮句柄（打开弹层时建，避免在只读 render 里建视图）。
    cancel_button: RefCell<Option<ViewHandle<ActionButton>>>,
    save_button: RefCell<Option<ViewHandle<ActionButton>>>,
    /// ＋ 新建弹层的「宿主请求」：面板自身宽度容不下 520px 卡片，故把整窗遮罩的渲染
    /// 责任交给 Workspace 根 Stack（存量全窗模态同款，见 view.rs 的 rewind_confirmation_dialog）。
    /// 这里只存一条请求 + 本面板 id；Workspace 收到后按 id 回读本面板构造 overlay-view，
    /// 收起时同样按 id 卸载。
    create_overlay: RefCell<Option<EntityId>>,
}

/// ＋ 新建弹层的两种形态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CreateKind {
    Role,
    Group,
}

/// 新建角色的两步流程状态机（panel AddSeatDialog：picked→creatingRole）。
/// 群表单不用状态机（单页），故仅 Role 分支消费本枚举。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CreateStep {
    /// 步骤①：选可驱动 agent。
    PickAgent,
    /// 步骤②：在选中 agent 下选已有角色，或点「+ 新建角色」。
    PickRole,
    /// 步骤②b：新建角色表单（名字/描述/人设/颜色）。
    NewRoleForm,
}

/// 一次名单加载的结果快照（含原始数据与用于失效判定的目录 mtime 指纹）。
struct RosterCache {
    roles: Vec<Role>,
    groups: Vec<Group>,
    /// roles_dir/groups_dir 各自的最新 mtime（秒），用于低成本判定是否需要重读。
    fingerprint: (Option<i64>, Option<i64>),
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
    /// 弹层 Esc 关闭（panel Modal onCancel 语义）：存量模态同款固定绑定
    /// （lightbox_view.rs:17 模式），context predicate 吃 `LeftPanelView::ui_name()`。
    pub fn init(app: &mut AppContext) {
        use cuteui::keymap::macros::*;
        use cuteui::keymap::FixedBinding;
        app.register_fixed_bindings([FixedBinding::new(
            "escape",
            LeftPanelAction::CancelCreate,
            id!("LeftPanelView"),
        )]);
    }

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

        let active_view = views.first().copied().unwrap_or(ToolPanelView::Roster);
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

                // Update GlobalSearchView root directories (local only). 目录树喂数据
                // 已归右栏，左栏只维护 GlobalSearch。
                let local_paths: Vec<PathBuf> = directories
                    .iter()
                    .filter_map(|d| d.path.to_local_path().map(|p| p.to_path_buf()))
                    .collect();
                let global_search_view =
                    me.get_or_create_global_search_view_for_pane_group(active_pane_group.id(), ctx);
                global_search_view.update(ctx, |view, view_ctx| {
                    view.set_root_directories(local_paths.clone(), view_ctx);
                });

                ctx.notify();
            }
        });

        let roster_filter_editor = ctx.add_typed_action_view(|ctx| {
            let appearance = Appearance::as_ref(ctx);
            let options = EditorOptions {
                text: TextOptions::ui_text(Some(14.), appearance),
                select_all_on_focus: true,
                clear_selections_on_blur: true,
                autogrow: true,
                single_line: true,
                ..Default::default()
            };
            let mut editor = EditorView::new(options, ctx);
            editor.set_placeholder_text("搜索", ctx);
            editor
        });
        ctx.subscribe_to_view(&roster_filter_editor, |me, _, event, ctx| {
            if matches!(event, EditorEvent::Edited(_)) {
                let text = me
                    .roster_filter_editor
                    .read(ctx, |ed, ctx| ed.buffer_text(ctx));
                *me.roster_query.borrow_mut() = text;
                ctx.notify();
            }
        });

        let mut view = Self {
            resizable_state_handle,
            active_view: active_view_state::new(active_view),
            toolbelt_buttons,
            active_pane_group: None,
            working_directories_model,
            is_agent_management_view_open: false,
            panel_position: super::PanelPosition::Left,
            roster_filter_editor,
            roster_add_button_mouse_state: Default::default(),
            roster_query: RefCell::new(String::new()),
            roster_scroll_state: ClippedScrollStateHandle::default(),
            selected_roster_id: RefCell::new(None),
            roster_cache: RefCell::new(None),
            #[cfg(feature = "local_fs")]
            project_explorer_button_mouse_state: Default::default(),
            #[cfg(feature = "local_fs")]
            global_search_button_mouse_state: Default::default(),
            #[cfg(feature = "local_fs")]
            close_button_mouse_state: Default::default(),
            create_form: RefCell::new(None),
            create_step: RefCell::new(None),
            selected_agent: RefCell::new(None),
            role_name_editor: RefCell::new(None),
            role_desc_editor: RefCell::new(None),
            role_persona_editor: RefCell::new(None),
            group_name_editor: RefCell::new(None),
            group_cwd_editor: RefCell::new(None),
            member_checked: RefCell::new(HashSet::new()),
            role_color: RefCell::new(None),
            cancel_button: RefCell::new(None),
            save_button: RefCell::new(None),
            create_overlay: RefCell::new(None),
        };
        view.update_button_active_states();

        view
    }

    /// 向 Workspace 申报「请在整窗根 Stack 挂新建弹层」。面板自身宽度容不下 520px 卡片，
    /// 故遮罩必须由更宽的祖先（Workspace 根）承载。记录本面板 id 供 Workspace 回读构造 overlay-view。
    fn request_create_overlay(&mut self, ctx: &mut ViewContext<Self>) {
        let mine = ctx.view_id();
        *self.create_overlay.borrow_mut() = Some(mine);
        ctx.emit(LeftPanelEvent::CreateOverlayRequest(Some(mine)));
    }

    /// 收起时撤销申报，并通知 Workspace 卸载 overlay-view。
    fn dismiss_create_overlay(&mut self, ctx: &mut ViewContext<Self>) {
        if self.create_overlay.borrow().is_some() {
            *self.create_overlay.borrow_mut() = None;
            ctx.emit(LeftPanelEvent::CreateOverlayRequest(None));
        }
    }

    /// Workspace 根 Stack 调用：构造覆盖整窗的「遮罩 + 居中卡片」模态基座。
    /// 沿用存量全窗模态写法（info_box.rs:479 / mode_selector.rs:408），
    /// 但把 scrim+card 提到窗口尺寸，使 520px 卡片不再被窄面板裁切。
    /// 必须用 Shrinkable(1.0) 包裹来撑满 Stack 父容器（否则只覆盖内容区域）。
    pub fn build_create_overlay(&self, appearance: &Appearance) -> Box<dyn Element> {
        let card = self.render_create_form(appearance);
        // Dismiss 的 scrim 点击回调在 overlay 自己的 view_stack 顶触发，dispatch 沿
        // overlay→Workspace→root 路由；overlay 的 handle_action 负责转投回面板。
        Container::new(
            Shrinkable::new(
                1.,
                Align::new(
                    Dismiss::new(card)
                        .prevent_interaction_with_other_elements()
                        .on_dismiss(move |ctx, _app| {
                            ctx.dispatch_typed_action(LeftPanelOverlayAction::CancelCreate);
                        })
                        .finish(),
                )
                .finish(),
            )
            .finish(),
        )
        .with_background(appearance.theme().dark_overlay())
        .finish()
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
            ToolPanelView::Roster => {
                // 名单视图按钮沿用 project-explorer 键绑定（左栏开关的既有肌肉记忆）。
                let tooltip_keybinding_names = vec![
                    LEFT_PANEL_PROJECT_EXPLORER_BINDING_NAME,
                    TOGGLE_PROJECT_EXPLORER_BINDING_NAME,
                ];

                ToolbeltButtonConfig {
                    icon: Icon::Terminal,
                    active_icon: None,
                    tooltip_text: "Agent roster".to_string(),
                    action: LeftPanelAction::ProjectExplorer,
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
                    action: LeftPanelAction::Roster,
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

    /// 左栏目录树视图（旧 ProjectExplorer 形态）：与右栏 Directory tab 共用
    /// per-pane-group 的 FileTreeView 句柄（同一 view 一帧只允许挂一处，挂载方
    /// 负责 set_is_active）。
    #[cfg(feature = "local_fs")]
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

        ctx.subscribe_to_view(&file_tree_view, |me, _, event, ctx| {
            me.handle_file_tree_event(event, ctx);
        });

        self.working_directories_model.update(ctx, |model, _ctx| {
            model.store_file_tree_view(pane_group_id, file_tree_view.clone());
        });

        file_tree_view
    }

    #[cfg(feature = "local_fs")]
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

    #[cfg(feature = "local_fs")]
    fn deactivate_file_tree_view_for_active_pane_group(&self, ctx: &mut ViewContext<Self>) {
        let Some(pane_group_id) = self
            .active_pane_group
            .as_ref()
            .and_then(|pane_group| pane_group.upgrade(ctx))
            .map(|pane_group| pane_group.id())
        else {
            return;
        };
        // 让位闸由 workspace 侧处理（toggle_left_panel / open_left_panel_view 切走树视图时，
        // 右栏开着 Directory tab 则交还激活位）；面板不反向持有右栏视图。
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

    /// 进入目录树视图时喂数据并激活（复用 set_active_pane_group 的同一收敛逻辑）。
    #[cfg(feature = "local_fs")]
    fn refresh_active_directories_for_file_tree(&mut self, ctx: &mut ViewContext<Self>) {
        let Some(pane_group) = self
            .active_pane_group
            .as_ref()
            .and_then(|group| group.upgrade(ctx))
        else {
            return;
        };
        let model = self.working_directories_model.clone();
        self.set_active_pane_group(pane_group, &model, ctx);
    }

    /// FileTreeView 事件 → workspace 统一收敛点（与右栏同款转发语义）。
    #[cfg(feature = "local_fs")]
    fn handle_file_tree_event(&mut self, event: &FileTreeEvent, ctx: &mut ViewContext<Self>) {
        match event {
            FileTreeEvent::FileRenamed { old_path, new_path } => {
                ctx.emit(LeftPanelEvent::FileTree(
                    crate::pane_group::Event::FileRenamed {
                        old_path: old_path.clone(),
                        new_path: new_path.clone(),
                    },
                ));
            }
            FileTreeEvent::FileDeleted { path } => {
                ctx.emit(LeftPanelEvent::FileTree(
                    crate::pane_group::Event::FileDeleted { path: path.clone() },
                ));
            }
            FileTreeEvent::AttachAsContext { path } => ctx.emit(LeftPanelEvent::FileTree(
                crate::pane_group::Event::AttachPathAsContext { path: path.clone() },
            )),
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
            FileTreeEvent::CDToDirectory { path } => ctx.emit(LeftPanelEvent::FileTree(
                crate::pane_group::Event::CDToDirectory { path: path.clone() },
            )),
            FileTreeEvent::OpenDirectoryInNewTab { path } => ctx.emit(LeftPanelEvent::FileTree(
                crate::pane_group::Event::OpenDirectoryInNewTab { path: path.clone() },
            )),
            FileTreeEvent::AddToWorkspace { path } => ctx.emit(LeftPanelEvent::FileTree(
                crate::pane_group::Event::AddToWorkspace { path: path.clone() },
            )),
        }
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

    pub fn active_view(&self) -> ToolPanelView {
        self.active_view.get()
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

        // 旧左栏行为恢复：active pane group 变化时让上一组目录树去激活（同一句柄
        // 不能同时喂两栏），本组按当前 active_view 决定谁在挂载。
        let previous_pane_group_id = self
            .active_pane_group
            .as_ref()
            .and_then(|pane_group| pane_group.upgrade(ctx))
            .map(|pane_group| pane_group.id());

        self.active_pane_group = Some(pane_group.downgrade());

        #[cfg(feature = "local_fs")]
        if let Some(previous_pane_group_id) = previous_pane_group_id {
            if previous_pane_group_id != pane_group_id {
                if let Some(view) = self
                    .working_directories_model
                    .as_ref(ctx)
                    .get_file_tree_view(previous_pane_group_id)
                {
                    view.update(ctx, |view, ctx| {
                        view.set_is_active(false, ctx);
                    });
                }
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

        // Split directories into local and remote.
        let local_paths: Vec<PathBuf> = active_directories
            .iter()
            .filter_map(|d| d.path.to_local_path().map(|p| p.to_path_buf()))
            .collect();

        // Update GlobalSearchView root directories (local only).
        let global_search_view =
            self.get_or_create_global_search_view_for_pane_group(pane_group_id, ctx);
        global_search_view.update(ctx, |view, view_ctx| {
            view.set_root_directories(local_paths.clone(), view_ctx);
        });

        // 旧左栏目录树恢复：active_view == ProjectExplorer 时喂数据并激活。
        // 与右栏 Directory tab 共用句柄，is_visible 互斥保证一帧只有一个挂载方。
        #[cfg(feature = "local_fs")]
        {
            let has_terminal_session = active_directories
                .iter()
                .any(|dir| dir.terminal_id.is_some());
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

            let mut seen_names: HashSet<String> = Default::default();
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

            let left_panel_open = pane_group.as_ref(ctx).left_panel_open;
            let is_visible =
                left_panel_open && self.active_view.get() == ToolPanelView::ProjectExplorer;
            let active_file_model = pane_group.as_ref(ctx).active_file_model().clone();
            let file_tree_view =
                self.get_or_create_file_tree_view_for_pane_group(pane_group_id, ctx);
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
        }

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
            ToolPanelView::Roster => {
                // 名单列无独立可聚焦视图；进入即保持面板可见即可。
            }
            #[cfg(feature = "local_fs")]
            ToolPanelView::ProjectExplorer => {
                if let Some(file_tree_view) = self.active_file_tree_view(ctx) {
                    file_tree_view.update(ctx, |view, ctx| {
                        view.on_left_panel_focused(ctx);
                    });
                    ctx.focus(&file_tree_view);
                }
            }
            #[cfg(not(feature = "local_fs"))]
            ToolPanelView::ProjectExplorer => {}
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

    /// 名单数据：角色/群来自 `data_dir()/agent_group/{roles,groups}` 的 `.md` 载体
    /// （U4b 的文件式契约就是生产者——没有文件即空名单，不编造样例数据）。
    /// 被拒文件必须可见（R-3）：逐条 warn + 汇总，否则「三个文件里有一个没加载」是静默失败。
    fn load_roster(app: &AppContext) -> (Vec<Role>, Vec<Group>) {
        let _ = app;
        let roles = crate::ai::agent_group::roles_dir();
        let groups = crate::ai::agent_group::groups_dir();
        let roles_outcome = cute_agent_group::roles_file::load_roles_dir(&roles);
        for error in &roles_outcome.errors {
            log::warn!("角色文件未加载 {}：{}", error.path.display(), error.reason);
        }
        if !roles_outcome.errors.is_empty() {
            log::warn!("角色名单：{}", roles_outcome.summary());
        }
        let groups_outcome = cute_agent_group::groups_file::load_groups_dir(&groups);
        for error in &groups_outcome.errors {
            log::warn!("群文件未加载 {}：{}", error.path.display(), error.reason);
        }
        if !groups_outcome.errors.is_empty() {
            log::warn!("群名单：{}", groups_outcome.summary());
        }
        (roles_outcome.roles, groups_outcome.groups)
    }

    /// 使名单缓存失效（新建/编辑角色或群落盘后调用），下次渲染强制重读。
    pub fn invalidate_roster_cache(&mut self, ctx: &mut ViewContext<Self>) {
        *self.roster_cache.borrow_mut() = None;
        ctx.notify();
    }

    /// 目录指纹：取 roles_dir/groups_dir 下 `.md` 的最新 mtime（秒）。
    /// 空/不存在 → None。用 stat 而非全量解析低成本判定是否需要重读，修每帧读盘。
    fn roster_fingerprint() -> (Option<i64>, Option<i64>) {
        fn latest_mtime(dir: &std::path::Path) -> Option<i64> {
            let mut max: Option<i64> = None;
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) != Some("md") {
                        continue;
                    }
                    if let Ok(meta) = path.metadata() {
                        if let Ok(modified) = meta.modified() {
                            let secs = modified
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs() as i64)
                                .unwrap_or(0);
                            max = Some(max.map_or(secs, |m| m.max(secs)));
                        }
                    }
                }
            }
            max
        }
        (
            latest_mtime(&crate::ai::agent_group::roles_dir()),
            latest_mtime(&crate::ai::agent_group::groups_dir()),
        )
    }

    /// 带缓存的名单读取：目录指纹未变则复用快照，变了才 `load_roster` 回填。
    /// mood 仍按实时会话状态在 render 里逐行算，不缓存在此。
    fn roster_cached(&self, app: &AppContext) -> (Vec<Role>, Vec<Group>) {
        let fp = Self::roster_fingerprint();
        if let Some(cache) = self.roster_cache.borrow().as_ref() {
            if cache.fingerprint == fp {
                return (cache.roles.clone(), cache.groups.clone());
            }
        }
        let (roles, groups) = Self::load_roster(app);
        let snapshot = (roles.clone(), groups.clone());
        *self.roster_cache.borrow_mut() = Some(RosterCache {
            roles,
            groups,
            fingerprint: fp,
        });
        snapshot
    }

    /// 只读缓存快照（不触发 load）：两步弹层的 PickAgent/PickRole 屏需要角色列表，
    /// 而 render 阶段只有 `&Appearance`、拿不到 `AppContext`。名单每帧在 `render_roster`
    /// 里经 `roster_cached` 回填，故此处命中缓存即可；极端未命中则返回空（不阻塞渲染）。
    fn roster_snapshot(&self) -> Vec<Role> {
        self.roster_cache
            .borrow()
            .as_ref()
            .map(|c| c.roles.clone())
            .unwrap_or_default()
    }

    /// 在具备 `ViewContext` 的时机（动作处理里）真正创建表单编辑器句柄。
    fn ensure_form_editors(&mut self, kind: CreateKind, ctx: &mut ViewContext<Self>) {
        // 按钮经 ChildView 挂进 overlay 树后，点击回调的 view_stack 顶是按钮自身视图，
        // dispatch 沿 按钮→面板→…→root 的 responder 链路由，天然回到 LeftPanelView::handle_action。
        let line_field = |ctx: &mut ViewContext<Self>, placeholder: &'static str| {
            ctx.add_typed_action_view(move |ctx| {
                let appearance = Appearance::as_ref(ctx);
                let options = EditorOptions {
                    text: TextOptions::ui_text(Some(14.), appearance),
                    clear_selections_on_blur: true,
                    autogrow: false,
                    single_line: true,
                    ..Default::default()
                };
                let mut editor = EditorView::new(options, ctx);
                editor.set_placeholder_text(placeholder, ctx);
                editor
            })
        };
        if self.cancel_button.borrow().is_none() {
            let handle = ctx.add_typed_action_view(move |_| {
                ActionButton::new("取消", SecondaryTheme)
                    .on_click(move |ctx| ctx.dispatch_typed_action(LeftPanelAction::CancelCreate))
            });
            *self.cancel_button.borrow_mut() = Some(handle);
        }
        if self.save_button.borrow().is_none() {
            let handle = ctx.add_typed_action_view(move |_| {
                ActionButton::new("保存", PrimaryTheme)
                    .on_click(move |ctx| ctx.dispatch_typed_action(LeftPanelAction::SubmitCreate))
            });
            *self.save_button.borrow_mut() = Some(handle);
        }
        match kind {
            CreateKind::Role => {
                if self.role_name_editor.borrow().is_none() {
                    let handle = line_field(ctx, "如「代码审查」「文档撰写」");
                    *self.role_name_editor.borrow_mut() = Some(handle);
                }
                if self.role_desc_editor.borrow().is_none() {
                    let handle = line_field(ctx, "一句话说明这个角色干什么、盯什么");
                    *self.role_desc_editor.borrow_mut() = Some(handle);
                }
                if self.role_persona_editor.borrow().is_none() {
                    let handle = ctx.add_typed_action_view(|ctx| {
                        let appearance = Appearance::as_ref(ctx);
                        let options = EditorOptions {
                            text: TextOptions::ui_text(Some(14.), appearance),
                            clear_selections_on_blur: true,
                            autogrow: true,
                            single_line: false,
                            ..Default::default()
                        };
                        let mut editor = EditorView::new(options, ctx);
                        editor.set_placeholder_text(
                            "这个角色是谁、盯什么、怎么干活。开会话时原样追加给 agent。",
                            ctx,
                        );
                        editor
                    });
                    *self.role_persona_editor.borrow_mut() = Some(handle);
                }
            }
            CreateKind::Group => {
                if self.group_name_editor.borrow().is_none() {
                    let handle = line_field(ctx, "群名");
                    *self.group_name_editor.borrow_mut() = Some(handle);
                }
                if self.group_cwd_editor.borrow().is_none() {
                    let handle = line_field(ctx, "工作目录 (cwd)");
                    *self.group_cwd_editor.borrow_mut() = Some(handle);
                }
            }
        }
    }

    /// 提交新建：读表单 → 契约校验 → 原子写 `.md` → 失效缓存刷新名单。
    /// 失败以 `log::warn!` 记录原因并保留弹层（R-3：降级必须可见，不静默吞）。
    fn submit_create(&mut self, ctx: &mut ViewContext<Self>) {
        let Some(kind) = *self.create_form.borrow() else {
            return;
        };
        match kind {
            CreateKind::Role => {
                let agent = self.selected_agent.borrow().clone();
                self.submit_role_create(agent.as_deref(), ctx);
            }
            CreateKind::Group => self.submit_group_create(ctx),
        }
    }

    /// 新建角色落盘；`Some(agent_key)` = 步骤流（座位绑到该 agent），`None` = 兼容旧入口。
    fn submit_role_create(&mut self, agent_key: Option<&str>, ctx: &mut ViewContext<Self>) {
        let name = self
            .role_name_editor
            .borrow()
            .as_ref()
            .map(|h| h.read(ctx, |ed, app| ed.buffer_text(app)))
            .unwrap_or_default();
        let description = self
            .role_desc_editor
            .borrow()
            .as_ref()
            .map(|h| h.read(ctx, |ed, app| ed.buffer_text(app)))
            .unwrap_or_default();
        let persona = self
            .role_persona_editor
            .borrow()
            .as_ref()
            .map(|h| h.read(ctx, |ed, app| ed.buffer_text(app)))
            .unwrap_or_default();
        if name.trim().is_empty() || persona.trim().is_empty() {
            log::warn!("新建角色被拒：名字与人设都不能为空");
            ctx.notify();
            return;
        }
        // 颜色：表单里点选优先；未点过则按身份稳定落色兜底（与随机默认同源规则）。
        let color = self.role_color.borrow().unwrap_or_else(|| {
            let role_id = format!(
                "{}::{}",
                agent_key.unwrap_or("custom"),
                cute_agent_group::contract::RoleId::generate().as_str()
            );
            color_for_identity(agent_key.unwrap_or("custom"), Some(&role_id))
        });
        match Role::create(cute_agent_group::contract::NewRole {
            name: name.trim().to_owned(),
            description: description.trim().to_owned(),
            persona: persona.trim().to_owned(),
            model: None,
            color,
            builtin: true,
        }) {
            Ok(role) => {
                let dir = crate::ai::agent_group::roles_dir();
                match cute_agent_group::roles_file::write_role_file(&dir, &role) {
                    Ok(path) => {
                        log::info!("已落盘角色 {}", path.display());
                        self.clear_role_fields(ctx);
                        *self.create_form.borrow_mut() = None;
                        *self.create_step.borrow_mut() = None;
                        *self.selected_agent.borrow_mut() = None;
                        self.dismiss_create_overlay(ctx);
                        self.invalidate_roster_cache(ctx);
                    }
                    Err(e) => {
                        log::warn!("角色落盘失败 {}：{}", e.path.display(), e.reason);
                        ctx.notify();
                    }
                }
            }
            Err(e) => {
                log::warn!("新建角色契约校验失败：{e}");
                ctx.notify();
            }
        }
    }

    fn submit_group_create(&mut self, ctx: &mut ViewContext<Self>) {
        let name = self
            .group_name_editor
            .borrow()
            .as_ref()
            .map(|h| h.read(ctx, |ed, app| ed.buffer_text(app)))
            .unwrap_or_default();
        let cwd = self
            .group_cwd_editor
            .borrow()
            .as_ref()
            .map(|h| h.read(ctx, |ed, app| ed.buffer_text(app)))
            .unwrap_or_default();
        if name.trim().is_empty() || cwd.trim().is_empty() {
            log::warn!("新建群被拒：群名与目录都不能为空");
            ctx.notify();
            return;
        }
        let checked: Vec<String> = self.member_checked.borrow().iter().cloned().collect();
        match Group::new(name.trim(), cwd.trim()) {
            Ok(mut group) => {
                let mut rejected = 0usize;
                for agent in checked {
                    match cute_agent_group::contract::AgentId::build(agent) {
                        Ok(id) => {
                            if group.add_member(id).is_err() {
                                rejected += 1;
                            }
                        }
                        Err(_) => rejected += 1,
                    }
                }
                if rejected > 0 {
                    log::warn!("新建群：{} 个成员因超出上限/非法被跳过", rejected);
                }
                let dir = crate::ai::agent_group::groups_dir();
                match cute_agent_group::groups_file::write_group_file(&dir, &group) {
                    Ok(path) => {
                        log::info!("已落盘群 {}", path.display());
                        self.clear_group_fields(ctx);
                        *self.create_form.borrow_mut() = None;
                        *self.create_step.borrow_mut() = None;
                        *self.selected_agent.borrow_mut() = None;
                        self.dismiss_create_overlay(ctx);
                        self.invalidate_roster_cache(ctx);
                    }
                    Err(e) => {
                        log::warn!("群落盘失败 {}：{}", e.path.display(), e.reason);
                        ctx.notify();
                    }
                }
            }
            Err(e) => {
                log::warn!("新建群契约校验失败：{e}");
                ctx.notify();
            }
        }
    }

    /// 清空角色表单（保留编辑器句柄，只清缓冲；颜色回随机默认）。
    fn clear_role_fields(&mut self, ctx: &mut ViewContext<Self>) {
        for slot in [
            &self.role_name_editor,
            &self.role_desc_editor,
            &self.role_persona_editor,
        ] {
            if let Some(handle) = slot.borrow().as_ref() {
                let handle = handle.clone();
                handle.update(ctx, |ed, ed_ctx| ed.clear_buffer(ed_ctx));
            }
        }
        *self.role_color.borrow_mut() = None;
    }

    /// 打开/切回角色表单时聚焦名字框（panel Modal「焦点进入即落在第一个可聚焦元素」），
    /// 并按 panel 口径给随机默认色（用户 2026-11-21：颜色不用选，随机给一个）。
    fn focus_role_name(&mut self, ctx: &mut ViewContext<Self>) {
        if self.role_color.borrow().is_none() {
            let idx = {
                use rand::Rng;
                rand::thread_rng().gen_range(0..cute_agent_group::contract::ROLE_COLORS.len())
            };
            *self.role_color.borrow_mut() = Some(RoleColor::from_index(idx));
        }
        if let Some(handle) = self.role_name_editor.borrow().clone() {
            ctx.focus(&handle);
        }
    }

    /// 提交按钮文案跟随表单形态（panel：角色=「建好并坐下」、群=「建群」）。
    fn set_save_label(&self, label: &'static str, ctx: &mut ViewContext<Self>) {
        if let Some(handle) = self.save_button.borrow().as_ref() {
            let handle = handle.clone();
            handle.update(ctx, |btn, btn_ctx| btn.set_label(label, btn_ctx));
        }
    }

    /// 清空群表单（群名/目录缓冲 + 成员勾选）。
    fn clear_group_fields(&mut self, ctx: &mut ViewContext<Self>) {
        for slot in [&self.group_name_editor, &self.group_cwd_editor] {
            if let Some(handle) = slot.borrow().as_ref() {
                let handle = handle.clone();
                handle.update(ctx, |ed, ed_ctx| ed.clear_buffer(ed_ctx));
            }
        }
        self.member_checked.borrow_mut().clear();
    }

    /// 工具排图标按钮（旧左栏同款：24px、tooltip 带键位）。
    #[cfg(feature = "local_fs")]
    fn render_toolbelt_button(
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
            mouse_state,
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

    /// 头部关闭钮（旧左栏同款：dispatch WorkspaceAction::ToggleLeftPanel）。
    #[cfg(feature = "local_fs")]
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
}

impl Entity for LeftPanelView {
    type Event = LeftPanelEvent;
}

impl LeftPanelView {
    fn update_button_active_states(&mut self) {
        for button in &mut self.toolbelt_buttons {
            button.render_with_active_state = match &button.action {
                LeftPanelAction::ProjectExplorer => {
                    self.active_view.get() == ToolPanelView::ProjectExplorer
                }
                LeftPanelAction::Roster => self.active_view.get() == ToolPanelView::Roster,
                LeftPanelAction::GlobalSearch { .. } => {
                    matches!(self.active_view.get(), ToolPanelView::GlobalSearch { .. })
                }
                // 名单行点击不是工具排按钮动作，永不高亮。
                LeftPanelAction::RosterRowClicked(_) => false,
                LeftPanelAction::OpenCreate
                | LeftPanelAction::ShowAddMenu(_)
                | LeftPanelAction::SwitchCreateKind(_)
                | LeftPanelAction::PickAgentForCreate(_)
                | LeftPanelAction::SwitchToNewRoleForm
                | LeftPanelAction::BackToPickAgent
                | LeftPanelAction::BackToPickRole
                | LeftPanelAction::SitExistingRole(_)
                | LeftPanelAction::CancelCreate
                | LeftPanelAction::SubmitCreate
                | LeftPanelAction::ToggleMember(_)
                | LeftPanelAction::SaveNewRoleForAgent(_)
                | LeftPanelAction::PickRoleColor(_) => false,
            };
        }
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
            LeftPanelAction::ProjectExplorer => {
                // 动作名沿用键绑定/命令历史（"project explorer"），落点是名单视图。
                let _ = force_open;
                active_view_state::set(self, ToolPanelView::Roster, ctx);
            }
            LeftPanelAction::Roster => {
                let _ = force_open;
                active_view_state::set(self, ToolPanelView::ProjectExplorer, ctx);
            }
            LeftPanelAction::GlobalSearch { entry_focus } => {
                active_view_state::set(
                    self,
                    ToolPanelView::GlobalSearch {
                        entry_focus: *entry_focus,
                    },
                    ctx,
                );
            }
            LeftPanelAction::RosterRowClicked(id) => {
                // 再点同一行取消选中，否则切换选中（panel seat 单选语言）。
                let mut sel = self.selected_roster_id.borrow_mut();
                *sel = if sel.as_deref() == Some(id.as_str()) {
                    None
                } else {
                    Some(id.clone())
                };
                drop(sel);
                ctx.notify();
            }
            LeftPanelAction::ShowAddMenu(position) => {
                ctx.emit(LeftPanelEvent::ShowAddMenu(*position));
            }
            LeftPanelAction::OpenCreate => {
                // 角色走两步流程：第一步选 agent（panel AddSeatDialog picked===null）。
                *self.create_form.borrow_mut() = Some(CreateKind::Role);
                *self.create_step.borrow_mut() = Some(CreateStep::PickAgent);
                *self.selected_agent.borrow_mut() = None;
                self.request_create_overlay(ctx);
                ctx.notify();
            }
            LeftPanelAction::SwitchCreateKind(kind) => {
                let kind = *kind;
                *self.create_form.borrow_mut() = Some(kind);
                match kind {
                    CreateKind::Role => {
                        *self.create_step.borrow_mut() = Some(CreateStep::PickAgent);
                        *self.selected_agent.borrow_mut() = None;
                    }
                    CreateKind::Group => {
                        // 群表单是单页，无步骤机；确保编辑器就绪并聚焦群名。
                        self.ensure_form_editors(kind, ctx);
                        *self.create_step.borrow_mut() = None;
                        self.set_save_label("建群", ctx);
                        if let Some(handle) = self.group_name_editor.borrow().clone() {
                            ctx.focus(&handle);
                        }
                    }
                }
                self.request_create_overlay(ctx);
                ctx.notify();
            }
            LeftPanelAction::PickAgentForCreate(agent) => {
                *self.selected_agent.borrow_mut() = Some(agent.clone());
                *self.create_step.borrow_mut() = Some(CreateStep::PickRole);
                ctx.notify();
            }
            LeftPanelAction::SwitchToNewRoleForm => {
                *self.create_step.borrow_mut() = Some(CreateStep::NewRoleForm);
                self.ensure_form_editors(CreateKind::Role, ctx);
                self.set_save_label("建好并坐下", ctx);
                self.focus_role_name(ctx);
                ctx.notify();
            }
            LeftPanelAction::BackToPickAgent => {
                *self.create_step.borrow_mut() = Some(CreateStep::PickAgent);
                *self.selected_agent.borrow_mut() = None;
                ctx.notify();
            }
            LeftPanelAction::BackToPickRole => {
                *self.create_step.borrow_mut() = Some(CreateStep::PickRole);
                ctx.notify();
            }
            LeftPanelAction::SitExistingRole(_role_id) => {
                // TODO(step2): 让选中 agent 会话切换到该已有角色（现成消费者见 U4a send_message）。
                // 暂等价于关闭弹层，不破坏既有行为。
                *self.create_form.borrow_mut() = None;
                *self.create_step.borrow_mut() = None;
                *self.selected_agent.borrow_mut() = None;
                self.dismiss_create_overlay(ctx);
                ctx.notify();
            }
            LeftPanelAction::ToggleMember(agent) => {
                let mut set = self.member_checked.borrow_mut();
                if !set.remove(agent.as_str()) {
                    set.insert(agent.clone());
                }
                drop(set);
                ctx.notify();
            }
            LeftPanelAction::SubmitCreate => {
                self.submit_create(ctx);
            }
            LeftPanelAction::SaveNewRoleForAgent(agent_key) => {
                *self.selected_agent.borrow_mut() = Some(agent_key.clone());
                self.submit_role_create(Some(agent_key.as_str()), ctx);
            }
            LeftPanelAction::CancelCreate => {
                *self.create_form.borrow_mut() = None;
                *self.create_step.borrow_mut() = None;
                *self.selected_agent.borrow_mut() = None;
                self.dismiss_create_overlay(ctx);
                ctx.notify();
            }
            LeftPanelAction::PickRoleColor(index) => {
                *self.role_color.borrow_mut() = Some(RoleColor::from_index(*index as usize));
                ctx.notify();
            }
        }
    }

    pub fn on_left_panel_visibility_changed(
        &self,
        _is_now_open: bool,
        _ctx: &mut ViewContext<Self>,
    ) {
        // 目录树已归右栏，左栏显隐不再需要联动文件树订阅状态。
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
                ToolPanelView::Roster => {
                    // 名单列无可聚焦视图，不抢焦点。
                }
                #[cfg(feature = "local_fs")]
                ToolPanelView::ProjectExplorer => {
                    if let Some(view) = self.active_file_tree_view(ctx) {
                        ctx.focus(&view);
                    }
                }
                #[cfg(not(feature = "local_fs"))]
                ToolPanelView::ProjectExplorer => {}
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

        // 工具排（旧左栏恢复）：名单 / 目录树 / 全局搜索 + 关闭钮。
        #[cfg(feature = "local_fs")]
        let toolbelt_button_row: Option<Box<dyn Element>> = {
            let mouse_state_handles = [
                self.project_explorer_button_mouse_state.clone(),
                self.global_search_button_mouse_state.clone(),
            ];
            if self.toolbelt_buttons.len() > 1 {
                Some(
                    Flex::row()
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_spacing(4.0)
                        .with_children(self.toolbelt_buttons.iter().zip(mouse_state_handles).map(
                            |(button_config, mouse_state)| {
                                Self::render_toolbelt_button(button_config, mouse_state, appearance)
                            },
                        ))
                        .with_main_axis_size(MainAxisSize::Min)
                        .finish(),
                )
            } else {
                None
            }
        };

        let content_area: Box<dyn Element> = match self.active_view.get() {
            ToolPanelView::Roster => {
                // 名单 = 角色区 + 群区（panel SidebarLists 的 roster 语言），文件载体为真源。
                // panel 的列顶是搜索行（🔍 输入 ＋），这里只留名单。
                let query = self.roster_query.borrow().clone();
                let (roles, groups) = self.roster_cached(app);
                let selected = self.selected_roster_id.borrow().clone();
                let roster = render_roster(
                    &roles,
                    &groups,
                    app,
                    appearance,
                    &query,
                    selected.as_deref(),
                );
                let search_row = self.render_search_row(appearance);

                // 纵向滚动容器（panel `.ob-list{overflow-y:auto}`）：条目超出面板高度时可滑。
                let theme = appearance.theme();
                let scrollable = ClippedScrollable::vertical(
                    self.roster_scroll_state.clone(),
                    roster,
                    ScrollbarWidth::Auto,
                    theme.nonactive_ui_detail().into(),
                    theme.active_ui_detail().into(),
                    Fill::None,
                )
                .with_overlayed_scrollbar()
                .finish();

                Flex::column()
                    .with_child(search_row)
                    .with_child(Shrinkable::new(1.0, scrollable).finish())
                    .with_main_axis_size(MainAxisSize::Max)
                    .finish()
            }
            #[cfg(feature = "local_fs")]
            ToolPanelView::ProjectExplorer => {
                // 旧目录树视图：与右栏 Directory tab 共用同一 FileTreeView 句柄。
                // 渲染期互斥：左栏打开且当前视图是目录树才挂载；否则返回 Empty，
                // 让右栏（若其 Directory tab 可见）成为本帧唯一挂载方。
                // 不能依赖 set_is_active 做挂载闸——它是 update 期同步调用，
                // 读不到本帧的渲染状态。
                let mounted_here = self
                    .active_pane_group
                    .as_ref()
                    .and_then(|group| group.upgrade(app))
                    .is_some_and(|group| group.as_ref(app).left_panel_open);
                if mounted_here {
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
                        Shrinkable::new(1.0, Container::new(Empty::new().finish()).finish())
                            .finish()
                    }
                } else {
                    Shrinkable::new(1.0, Container::new(Empty::new().finish()).finish()).finish()
                }
            }
            #[cfg(not(feature = "local_fs"))]
            ToolPanelView::ProjectExplorer => {
                Shrinkable::new(1.0, Container::new(Empty::new().finish()).finish()).finish()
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

        // ＋ 新建弹层不在面板内渲染：窄面板容不下 520px 卡片，遮罩改由 Workspace 根 Stack
        // 承载（见 build_create_overlay / LeftPanelEvent::CreateOverlayRequest）。

        #[cfg(feature = "local_fs")]
        let panel_content = Container::new({
            let header_left: Box<dyn Element> = match toolbelt_button_row {
                Some(row) => row,
                None => Flex::row().finish(),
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

            Flex::column()
                .with_child(header_row)
                .with_child(Shrinkable::new(1.0, content_area).finish())
                .with_main_axis_size(MainAxisSize::Max)
                .finish()
        })
        .finish();

        #[cfg(not(feature = "local_fs"))]
        let panel_content = Container::new({
            Flex::column()
                .with_child(Shrinkable::new(1.0, content_area).finish())
                .with_main_axis_size(MainAxisSize::Max)
                .finish()
        })
        .finish();

        if cuteui::platform::is_mobile_device() {
            return panel_content;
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

// ---------------------------------------------------------------------------
// 名单（roster）渲染 —— panel `SidebarLists` 的行语言在 cute 元素层的等价式。
// 对齐来源：单列混排（角色行+群行同列表、无分区标题）、46px 头像位 radius-lg、
// 品牌图标脸（panel avatarSrcFor 第一层）、群头像=成员幽灵拼合（.group-avatar n1..n4）、
// 行文本「主名 + chip + 预览」两行、hover/active 叠加档。身份一律走契约单点
// （contract.rs），不在 UI 侧另立真相。
// ---------------------------------------------------------------------------

/// panel `.ob-main`：min-height 62px。
const ROSTER_ROW_HEIGHT: f32 = 62.;
/// panel `.ob-list` padding 0 8px；`.ob-row` 自身不再吃横向 padding。
const ROSTER_LIST_H_PADDING: f32 = 8.;
/// ＋ 新建弹层卡片宽度（panel `.modal{width:min(520px,100vw-48px)}` 的等价式）。
const FORM_WIDTH: f32 = 520.;
/// 卡片可用宽：扣掉左右 padding（16×2）与边框（1×2）。
const FORM_INNER_WIDTH: f32 = FORM_WIDTH - 34.;
/// 弹层单行字段盒高度（编辑器必须拿有限约束，见 render_create_form）。
const FORM_FIELD_HEIGHT: f32 = 56.;
/// 弹层多行字段盒高度（panel textarea rows=4）。
const FORM_TEXTAREA_HEIGHT: f32 = 96.;
/// panel `.ob-main`：padding 8px、gap 8px。
const ROSTER_ROW_PADDING: f32 = 8.;
const ROSTER_FACE_TEXT_GAP: f32 = 8.;
/// panel `.ob-face` / `.ob-face-img`：46px，圆角 radius-lg。
const FACE_SIZE: f32 = 46.;
/// Panel avatar radius: --radius-lg = 10px (NOT a circle; rounded-square card style).
const FACE_RADIUS: f32 = 10.;
/// panel `.ob-face-dot`：11px + 2px 描边，贴右下 (-2, -1)。
const MOOD_DOT: f32 = 11.;
/// panel `.group-avatar`：gap 1px；n3 首脸跨行。
const GROUP_GAP: f32 = 1.;

/// 角色八色原始层（panel `themes/midnight.css --p-role-*`）。名单顺序与
/// `contract::ROLE_COLORS` 一致——变体下标即色板下标，两边一起改才不会换脸。
fn role_color_fill(color: RoleColor) -> ColorU {
    match color {
        RoleColor::Red => ColorU::new(0xe2, 0x60, 0x5a, 0xff),
        RoleColor::Orange => ColorU::new(0xe0, 0x8a, 0x3c, 0xff),
        RoleColor::Yellow => ColorU::new(0xd9, 0xb6, 0x4a, 0xff),
        RoleColor::Green => ColorU::new(0x35, 0xb9, 0x72, 0xff),
        RoleColor::Blue => ColorU::new(0x6a, 0xa7, 0xe8, 0xff),
        RoleColor::Purple => ColorU::new(0xa9, 0x7c, 0xd9, 0xff),
        RoleColor::Pink => ColorU::new(0xe0, 0x7b, 0xb0, 0xff),
        RoleColor::Cyan => ColorU::new(0x4f, 0xc0, 0xc8, 0xff),
    }
}

/// mood 四态色（panel openbot.css `.ob-face-dot`：working=info 蓝、waiting=warn 琥珀、
/// failed=danger 红、idle=text-tertiary 灰）。
fn mood_color(mood: RosterMood, theme: &cute_core::ui::theme::CuteTheme) -> ColorU {
    match mood {
        RosterMood::Working => ColorU::new(0xa5, 0xd5, 0xfe, 0xff),
        RosterMood::Waiting => ColorU::new(0xc2, 0x80, 0x00, 0xff),
        RosterMood::Failed => ColorU::new(0xe2, 0x60, 0x5a, 0xff),
        RosterMood::Idle => theme.sub_text_color(theme.background()).into_solid(),
    }
}

/// 条目状态。会话绑定（U3b `SessionRoleModel`）按 terminal view 记录、名单侧还没有
/// per-role 聚合输入，现阶段恒为 Idle；等座位层（U3d）接线后再补其余三态。
#[derive(Clone, Copy, PartialEq, Eq)]
enum RosterMood {
    Idle,
    #[allow(dead_code)]
    Working,
    #[allow(dead_code)]
    Waiting,
    #[allow(dead_code)]
    Failed,
}

fn roster_row_background(
    state: &MouseState,
    theme: &cute_core::ui::theme::CuteTheme,
) -> Option<ThemeFill> {
    if state.is_clicked() {
        Some(internal_colors::accent_overlay_2(theme))
    } else if state.is_hovered() {
        Some(internal_colors::fg_overlay_1(theme))
    } else {
        None
    }
}

/// panel `.ob-face-letter`：46×46、radius-lg、overlay 底、主文本色（空群占位脸）。
fn letter_face(letter: String, appearance: &Appearance) -> Box<dyn Element> {
    let theme = appearance.theme();
    Container::new(face_letter(
        letter,
        FACE_SIZE,
        appearance.ui_font_family(),
        theme.foreground().into_solid(),
    ))
    .with_background(internal_colors::fg_overlay_2(theme))
    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(FACE_RADIUS)))
    .finish()
}

/// panel `GHOST_OF`：角色色 → 幽灵转色档（`scripts/gen-seals.mjs` 的 8 档，与来源工程同名）。
fn ghost_seal_path(color: RoleColor) -> &'static str {
    match color {
        RoleColor::Red => "bundled/png/seal-coral.png",
        RoleColor::Orange => "bundled/png/seal-amber.png",
        RoleColor::Yellow => "bundled/png/seal-sand.png",
        RoleColor::Green => "bundled/png/seal-lime.png",
        RoleColor::Blue => "bundled/png/seal-azure.png",
        RoleColor::Purple => "bundled/png/seal-violet.png",
        RoleColor::Pink => "bundled/png/seal-rose.png",
        RoleColor::Cyan => "bundled/png/seal-teal.png",
    }
}

/// panel `faceFor` 未命中固定配色时的回落散列：`BLOB_HUES[hash % 8]` → 幽灵档。
/// 名单顺序与 `contract::ROLE_COLORS` / panel `BLOB_HUES` 一致，两边才不会落异色。
fn ghost_seal_for_identity(agent_id: &str, role_id: Option<&str>) -> &'static str {
    let key = cute_agent_group::contract::identity_key(agent_id, role_id);
    let hue = RoleColor::from_index(cute_agent_group::contract::fnv1a(&key) as usize);
    ghost_seal_path(hue)
}

/// panel `AGENT_HUE` 的幽灵档对应（gen-seals.mjs AGENT_MAP 同一份判断）：
/// claude→coral、qoder→azure；其余按显示名稳定散列落 8 档之一。
fn agent_ghost_seal(agent: crate::terminal::CLIAgent) -> &'static str {
    match agent {
        crate::terminal::CLIAgent::Claude => "bundled/png/seal-claude.png",
        crate::terminal::CLIAgent::Qoder => "bundled/png/seal-qoder.png",
        _ => ghost_seal_for_identity(agent.display_name(), None),
    }
}

/// panel `avatarSrcFor` 无官方图标时的「品牌幽灵」：应用图标本体转色 PNG
/// （`gen-seals.mjs`，同一只 logo 穿不同工服；tile 自带圆角，四角透明）。
fn ghost_seal_face(seal: &'static str, size: f32) -> Box<dyn Element> {
    ConstrainedBox::new(
        Image::new(AssetSource::Bundled { path: seal }, CacheOption::BySize)
            .contain()
            .finish(),
    )
    .with_width(size)
    .with_height(size)
    .finish()
}

fn role_ghost_face(color: RoleColor) -> Box<dyn Element> {
    ghost_seal_face(ghost_seal_path(color), FACE_SIZE)
}

fn face_letter(
    letter: String,
    size: f32,
    font_family: cuteui::fonts::FamilyId,
    color: ColorU,
) -> Box<dyn Element> {
    ConstrainedBox::new(
        Align::new(
            Text::new(letter, font_family, size * 0.3)
                .with_style(Properties::default().weight(Weight::Semibold))
                .with_color(color)
                .finish(),
        )
        .finish(),
    )
    .with_width(size)
    .with_height(size)
    .finish()
}

/// agent_id → 可驱动的 CLI agent（panel 的 byId.get(agentId) 同款查表）。
/// 键就是本机跑的那个 CLI（claude/qoder/trae…）；未知/自定义 id 返回 None，
/// 调用方落回角色色幽灵脸——不猜品牌。
fn cli_agent_for_id(agent_id: &str) -> Option<crate::terminal::CLIAgent> {
    let agent = crate::terminal::CLIAgent::from_serialized_name(agent_id);
    (agent != crate::terminal::CLIAgent::Unknown).then_some(agent)
}

/// 当前活着的会话里某 agent 的 mood（panel `moodOfSeat` 的最小版：名下会话有
/// InProgress→working、Blocked→waiting，其余 idle）。生产者 = `CLIAgentSessionsModel`
/// （插件上报或命令探测），无活跃会话的行诚实显示 idle——不编状态。
fn agent_session_mood(app: &AppContext, agent: crate::terminal::CLIAgent) -> RosterMood {
    use crate::terminal::cli_agent_sessions::{CLIAgentSessionStatus, CLIAgentSessionsModel};
    let model = CLIAgentSessionsModel::as_ref(app);
    let mut mood = RosterMood::Idle;
    for session in model.all_sessions() {
        if session.agent != agent {
            continue;
        }
        mood = match session.status {
            CLIAgentSessionStatus::InProgress => RosterMood::Working,
            CLIAgentSessionStatus::Blocked { .. } => RosterMood::Waiting,
            CLIAgentSessionStatus::Success => mood,
        };
        if mood == RosterMood::Working {
            break;
        }
    }
    mood
}

/// 品牌图标脸（panel `avatarSrcFor` 分层的第一层：有厂商官方图标 → 真图标）。
/// 图标本体是 bundled SVG（claude.svg 暖红 / qoder.svg·trae.svg 品牌绿），
/// 底板吃该 agent 的品牌色（衬底压暗到 ~55% 亮度让图形浮出来）；无品牌色的
/// agent 用中性 overlay 底。SVG 画布盖不住异色底，这里不重绘品牌图形。
fn brand_face(
    agent: crate::terminal::CLIAgent,
    appearance: &Appearance,
) -> Option<Box<dyn Element>> {
    let icon = agent.icon()?;
    let path: &'static str = icon.into();
    // SVG 自带品牌底的全彩档（claude/qoder/trae）直接铺满，不套单色 tile——
    // 判据与 app/src/ui_components/icon_with_status.rs:403 同一份。
    if agent.uses_full_color_icon() {
        return Some(
            ConstrainedBox::new(
                Image::new(AssetSource::Bundled { path }, CacheOption::BySize)
                    .contain()
                    .finish(),
            )
            .with_width(FACE_SIZE)
            .with_height(FACE_SIZE)
            .finish(),
        );
    }
    let tile = match agent.brand_color() {
        Some(color) => ColorU::new(
            (color.r as f32 * 0.55) as u8,
            (color.g as f32 * 0.55) as u8,
            (color.b as f32 * 0.55) as u8,
            0xff,
        ),
        None => match internal_colors::fg_overlay_2(appearance.theme()) {
            cute_core::ui::theme::Fill::Solid(color) => color,
            _ => ColorU::new(0x33, 0x36, 0x3a, 0xff),
        },
    };
    let image = Image::new(AssetSource::Bundled { path }, CacheOption::BySize)
        .contain()
        .finish();
    Some(
        ConstrainedBox::new(
            Container::new(
                Container::new(
                    ConstrainedBox::new(image)
                        .with_width(FACE_SIZE * 0.62)
                        .with_height(FACE_SIZE * 0.62)
                        .finish(),
                )
                .with_uniform_padding(FACE_SIZE * 0.19)
                .finish(),
            )
            .with_background_color(tile)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(FACE_RADIUS)))
            .finish(),
        )
        .with_width(FACE_SIZE)
        .with_height(FACE_SIZE)
        .finish(),
    )
}

/// 角色行的脸（panel `avatarSrcFor` 分层）：自定义头像 > 厂商官方图标 > 品牌幽灵转色 PNG。
/// cute 暂无头像上传生产者，第一层直通；没有来源的图不画（不猜品牌）。
fn render_role_face(role: &Role, mood: RosterMood, appearance: &Appearance) -> Box<dyn Element> {
    let inner = match cli_agent_for_id(role.id.as_str()) {
        Some(agent) => brand_face(agent, appearance).unwrap_or_else(|| role_ghost_face(role.color)),
        None => role_ghost_face(role.color),
    };
    render_face_with_mood(inner, mood, appearance)
}

fn render_face_with_mood(
    face: Box<dyn Element>,
    mood: RosterMood,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let dot_side = MOOD_DOT + 4.;
    let dot = ConstrainedBox::new(
        Container::new(
            ConstrainedBox::new(Empty::new().finish())
                .with_width(MOOD_DOT)
                .with_height(MOOD_DOT)
                .finish(),
        )
        .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
        .with_background_color(mood_color(mood, theme))
        .with_border(Border::all(2.).with_border_fill(theme.background()))
        .finish(),
    )
    .with_width(dot_side)
    .with_height(dot_side)
    .finish();

    let mut stack = Stack::new();
    stack.add_positioned_child(
        face,
        OffsetPositioning::offset_from_parent(
            Vector2F::zero(),
            ParentOffsetBounds::ParentBySize,
            ParentAnchor::TopLeft,
            ChildAnchor::TopLeft,
        ),
    );
    stack.add_positioned_child(
        dot,
        OffsetPositioning::offset_from_parent(
            Vector2F::new(FACE_SIZE + 2., FACE_SIZE + 1.),
            ParentOffsetBounds::ParentBySize,
            ParentAnchor::BottomRight,
            ChildAnchor::BottomRight,
        ),
    );
    // Stack 本身不保证尺寸：用 ConstrainedBox 钉住 46×46 头像位。
    ConstrainedBox::new(stack.finish())
        .with_width(FACE_SIZE)
        .with_height(FACE_SIZE)
        .finish()
}

/// 成员格（panel `.group-face` 的幽灵档）：应用图标转色 PNG，cover 填满格子。
fn ghost_cell(seal: &'static str, w: f32, h: f32) -> Box<dyn Element> {
    ConstrainedBox::new(
        Image::new(AssetSource::Bundled { path: seal }, CacheOption::BySize)
            .contain()
            .finish(),
    )
    .with_width(w)
    .with_height(h)
    .finish()
}

/// 成员格的落色（panel `faceFor` + `avatarSrcFor` 第三层）：有品牌 → 固定配色
/// （claude→coral、qoder→azure，与 gen-seals.mjs AGENT_MAP 同一份判断）；无品牌 →
/// 按 (agent, 角色) 身份键 FNV 散列落 8 档之一。
fn member_seal(agent_id: &str, role: Option<&Role>) -> &'static str {
    match cli_agent_for_id(agent_id) {
        Some(agent) => agent_ghost_seal(agent),
        None => ghost_seal_for_identity(agent_id, role.map(|r| r.id.as_str())),
    }
}

/// 群拼脸（panel `.group-avatar` n1..n4 + `.group-more` 角标）：方格拼块、1px 缝、
/// radius-lg 裁边；每格 = 成员幽灵（品牌 agent 用真图标）。超过 4 人右下角「+N」。
fn render_group_face(
    group: &Group,
    roles_by_agent: &HashMap<String, Role>,
    mood: RosterMood,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let half = (FACE_SIZE - GROUP_GAP) / 2.;
    let cell = |member_index: usize, w: f32, h: f32| -> Box<dyn Element> {
        let agent_id = group.members[member_index].agent_id.as_str();
        let role = roles_by_agent.get(agent_id);
        if let Some(face) = role
            .and_then(|r| cli_agent_for_id(r.id.as_str()))
            .and_then(|agent| brand_face(agent, appearance))
        {
            // 品牌脸撑满格子（panel 的 .group-face 是 cover 裁切，圆角由外层负责）。
            return ConstrainedBox::new(face)
                .with_width(w)
                .with_height(h)
                .finish();
        }
        ghost_cell(member_seal(agent_id, role), w, h)
    };

    let members = &group.members;
    let grid_bg = internal_colors::fg_overlay_1(appearance.theme());
    let radius = CornerRadius::with_all(Radius::Pixels(FACE_RADIUS));
    let grid: Box<dyn Element> = match members.len() {
        0 => letter_face("—".to_string(), appearance),
        1 => Container::new(cell(0, FACE_SIZE, FACE_SIZE)).finish(),
        2 => Container::new(
            Flex::row()
                .with_spacing(GROUP_GAP)
                .with_child(cell(0, half, FACE_SIZE))
                .with_child(cell(1, half, FACE_SIZE))
                .finish(),
        )
        .with_background(grid_bg)
        .with_corner_radius(radius)
        .finish(),
        3 => Container::new(
            Flex::row()
                .with_spacing(GROUP_GAP)
                .with_child(
                    // n3 品字格：首脸跨双行
                    cell(0, half, FACE_SIZE),
                )
                .with_child(
                    Flex::column()
                        .with_spacing(GROUP_GAP)
                        .with_child(cell(1, half, half))
                        .with_child(cell(2, half, half))
                        .finish(),
                )
                .finish(),
        )
        .with_background(grid_bg)
        .with_corner_radius(radius)
        .finish(),
        _ => Container::new(
            Flex::column()
                .with_spacing(GROUP_GAP)
                .with_child(
                    Flex::row()
                        .with_spacing(GROUP_GAP)
                        .with_child(cell(0, half, half))
                        .with_child(cell(1, half, half))
                        .finish(),
                )
                .with_child(
                    Flex::row()
                        .with_spacing(GROUP_GAP)
                        .with_child(cell(2, half, half))
                        .with_child(cell(3, half, half))
                        .finish(),
                )
                .finish(),
        )
        .with_background(grid_bg)
        .with_corner_radius(radius)
        .finish(),
    };

    let extra = members.len().saturating_sub(4);
    let mut stack = Stack::new();
    stack.add_positioned_child(
        grid,
        OffsetPositioning::offset_from_parent(
            Vector2F::zero(),
            ParentOffsetBounds::ParentBySize,
            ParentAnchor::TopLeft,
            ChildAnchor::TopLeft,
        ),
    );
    if extra > 0 {
        let label = format!("+{extra}");
        let badge_w = 10. + label.chars().count() as f32 * 6.;
        let badge = Container::new(
            ConstrainedBox::new(
                Align::new(
                    Text::new(label, appearance.ui_font_family(), 10.)
                        .with_color(
                            appearance
                                .theme()
                                .sub_text_color(appearance.theme().background())
                                .into_solid(),
                        )
                        .finish(),
                )
                .finish(),
            )
            .with_width(badge_w)
            .with_height(14.)
            .finish(),
        )
        .with_background_color(internal_colors::neutral_3(appearance.theme()))
        .with_border(Border::all(1.).with_border_fill(theme_edge(appearance)))
        .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
        .finish();
        stack.add_positioned_child(
            badge,
            OffsetPositioning::offset_from_parent(
                Vector2F::new(3., 3.),
                ParentOffsetBounds::ParentBySize,
                ParentAnchor::BottomRight,
                ChildAnchor::BottomRight,
            ),
        );
    }
    let face = ConstrainedBox::new(stack.finish())
        .with_width(FACE_SIZE)
        .with_height(FACE_SIZE)
        .finish();
    render_face_with_mood(face, mood, appearance)
}

fn theme_edge(appearance: &Appearance) -> ColorU {
    // 浮层描边取列底色（panel 的 `.group-more` 是 `border: var(--color-background)`）
    appearance.theme().background().into_solid()
}

/// 行文本（panel RowText 两行语言）：主名 + tag chip + 预览行。
/// line1 gap 6、line2 margin-top 2（openbot.css `.ob-line1/.ob-line2`）。
fn render_row_texts(
    name: String,
    tag: Option<String>,
    preview: String,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let font = appearance.ui_font_family();
    let title_row = Flex::row()
        .with_spacing(6.)
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_child(
            Text::new(name, font, 14.)
                .with_style(Properties::default().weight(Weight::Semibold))
                .with_color(theme.foreground().into_solid())
                .finish(),
        )
        .with_children(tag.into_iter().map(|tag| {
            Container::new(
                Text::new(tag, font, 11.)
                    .with_color(theme.sub_text_color(theme.background()).into_solid())
                    .finish(),
            )
            .with_padding_left(5.)
            .with_padding_right(5.)
            .with_padding_top(1.)
            .with_padding_bottom(1.)
            .with_background(internal_colors::fg_overlay_1(theme))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.)))
            .finish()
        }))
        .with_main_axis_size(MainAxisSize::Min)
        .finish();
    Flex::column()
        .with_spacing(2.)
        .with_child(title_row)
        .with_child(
            Text::new(preview, font, 11.)
                .with_color(theme.hint_text_color(theme.background()).into_solid())
                .finish(),
        )
        .with_main_axis_size(MainAxisSize::Min)
        .finish()
}

/// 行骨架（panel `.ob-row`/`.ob-main`）：46px 脸 + 两行文本。悬停/按下态来自
/// cute `internal_colors` 叠加档，与 vertical_tabs 的选中语言一致。
/// face/texts 在闭包内现建——`Box<dyn Element>` 不可克隆。
/// `selected` 为真时画持久选中底；点击整行发 `RosterRowClicked(id)`。
fn render_roster_row<F, T>(
    face: F,
    texts: T,
    appearance: &Appearance,
    selected: bool,
    id: String,
) -> Box<dyn Element>
where
    F: FnOnce() -> Box<dyn Element>,
    T: FnOnce() -> Box<dyn Element>,
{
    let theme = appearance.theme();
    let row_state: MouseStateHandle = Default::default();
    Hoverable::new(row_state, move |state| {
        let body = Flex::row()
            .with_spacing(ROSTER_FACE_TEXT_GAP)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(face())
            .with_child(Shrinkable::new(1., texts()).finish())
            .with_main_axis_size(MainAxisSize::Max)
            .finish();
        let mut container = Container::new(
            ConstrainedBox::new(body)
                .with_height(ROSTER_ROW_HEIGHT)
                .finish(),
        )
        .with_uniform_padding(ROSTER_ROW_PADDING)
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)));
        // 选中态 = panel `.ob-row.is-active`（overlay-10）同款轻叠加：fg_overlay_2。
        // 不能用 active_ui_detail——那是亮色主题下近白的主文字填充，深色底上把行洗白、
        // 文字反被吞掉（用户 2026-11-26 截图反馈「选中是白色的，不合适」）。
        if selected || state.is_clicked() {
            container = container.with_background(internal_colors::fg_overlay_2(theme));
        } else if let Some(bg) = roster_row_background(state, theme) {
            container = container.with_background(bg);
        }
        container.finish()
    })
    .with_cursor(Cursor::PointingHand)
    // 按下即选中（panel seat 单选语言）。这里必须**不**包 EventHandler：
    // cuteui 的事件路由只沿「焦点链 ∪ 鼠标按下链」分发（app.rs dispatch_action），
    // 而 ChildView 的可响应性取决于子视图是否 focusable（child_view.rs
    // `can_be_focused`）；名单列无可聚焦视图，EventHandler 挂在行外拿不到
    // LeftMouseDown，点击永远到不了 `RosterRowClicked`——这是「行点击不生效」的根因。
    // Hoverable 的 handler 由框架直接投递，不依赖 responder chain。
    .on_mouse_down(move |ctx, _, _pos| {
        ctx.dispatch_typed_action(LeftPanelAction::RosterRowClicked(id.clone()));
    })
    .finish()
}

/// 角色行（panel SeatRow）：主名=角色名，chip=绑定的 agent 显示名（没绑定就不画，
/// R-2：没有生产者的字段不上界面），预览=角色描述（空则「还没有会话」）。
fn render_role_row(
    role: &Role,
    app: &AppContext,
    appearance: &Appearance,
    selected: bool,
    id: String,
) -> Box<dyn Element> {
    let preview = if role.description.trim().is_empty() {
        "还没有会话".to_string()
    } else {
        role.description.clone()
    };
    let tag = cli_agent_for_id(role.id.as_str()).map(|agent| agent.display_name().to_string());
    let mood = cli_agent_for_id(role.id.as_str())
        .map(|agent| agent_session_mood(app, agent))
        .unwrap_or(RosterMood::Idle);
    render_roster_row(
        || render_role_face(role, mood, appearance),
        || render_row_texts(role.name.clone(), tag.clone(), preview.clone(), appearance),
        appearance,
        selected,
        id,
    )
}

/// 群行（panel GroupRow）：主名=群名，chip=N 人，预览=cwd 末段。
fn render_group_row(
    group: &Group,
    roles_by_agent: &HashMap<String, Role>,
    app: &AppContext,
    appearance: &Appearance,
    selected: bool,
    id: String,
) -> Box<dyn Element> {
    let project = group
        .cwd
        .rsplit('/')
        .find(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| group.cwd.clone());
    let member_count = group.members.len();
    // 群 mood = 成员 agent 名下会话里最紧急的一档（panel moodOfGroup 的最小版）。
    let mood = group
        .members
        .iter()
        .filter_map(|m| cli_agent_for_id(m.agent_id.as_str()))
        .map(|agent| agent_session_mood(app, agent))
        .max_by_key(|mood| match mood {
            RosterMood::Idle => 0,
            RosterMood::Working => 1,
            RosterMood::Waiting => 2,
            RosterMood::Failed => 3,
        })
        .unwrap_or(RosterMood::Idle);
    render_roster_row(
        || render_group_face(group, roles_by_agent, mood, appearance),
        || {
            render_row_texts(
                group.display_name.clone(),
                Some(format!("{member_count} 人")),
                project.clone(),
                appearance,
            )
        },
        appearance,
        selected,
        id,
    )
}

fn empty_hint(
    text: impl Into<std::borrow::Cow<'static, str>>,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    Container::new(
        Text::new(text, appearance.ui_font_family(), 12.)
            .with_color(theme.hint_text_color(theme.background()).into_solid())
            .finish(),
    )
    .with_padding_left(ROSTER_LIST_H_PADDING + 2.)
    .with_padding_top(4.)
    .with_padding_bottom(8.)
    .finish()
}

/// panel `.ob-searchrow`：🔍 图标 + 过滤输入框（吃横向剩余）+ ＋ 新建按钮。
/// 过滤实时生效（见 `roster_query`）；＋ 目前仅呈现 UI，新建落盘不在本次范围。
impl LeftPanelView {
    fn render_search_row(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let icon_color = theme.sub_text_color(theme.background());

        let search_icon = ConstrainedBox::new(Icon::Search.to_cuteui_icon(icon_color).finish())
            .with_height(16.)
            .with_width(16.)
            .finish();

        // ＋ 按钮尺寸（panel `.ob-add` 同款方块），供点击时换算菜单锚点。
        const ADD_BUTTON_SIZE: f32 = 28.;
        let add_button = Hoverable::new(self.roster_add_button_mouse_state.clone(), move |state| {
            let box_ = ConstrainedBox::new(Icon::Plus.to_cuteui_icon(icon_color).finish())
                .with_height(ADD_BUTTON_SIZE)
                .with_width(ADD_BUTTON_SIZE);
            let mut container = Container::new(box_.finish())
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)));
            if let Some(bg) = roster_row_background(state, theme) {
                container = container.with_background(bg);
            }
            container.finish()
        })
        .with_cursor(Cursor::PointingHand)
        .on_click(move |ctx, app, pos| {
            // panel SidebarLists.tsx:469：菜单左缘=按钮右缘-176、顶缘=按钮下缘+6。
            // 点击坐标在按钮内，据此还原按钮矩形；横向再夹进窗口防溢出。
            let menu_width = 176.;
            let button_right = pos.x() + (ADD_BUTTON_SIZE / 2.).min(6.);
            let button_bottom = pos.y() + (ADD_BUTTON_SIZE / 2.).min(6.);
            let window_w = app
                .window_ids()
                .next()
                .and_then(|id| app.window_bounds(&id))
                .map(|rect| rect.size().x())
                .unwrap_or(f32::INFINITY);
            let max_x = (window_w - menu_width - 10.).max(10.);
            let x = (button_right - menu_width).clamp(10., max_x);
            ctx.dispatch_typed_action(LeftPanelAction::ShowAddMenu(Vector2F::new(
                x,
                button_bottom + 6.,
            )));
        })
        .finish();

        Container::new(
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(8.)
                .with_child(search_icon)
                .with_child(
                    Shrinkable::new(1.0, ChildView::new(&self.roster_filter_editor).finish())
                        .finish(),
                )
                .with_child(add_button)
                .with_main_axis_size(MainAxisSize::Max)
                .finish(),
        )
        .with_horizontal_padding(ROSTER_LIST_H_PADDING)
        .with_padding_top(8.)
        .with_padding_bottom(4.)
        .finish()
    }

    /// ＋ 新建弹层（panel AddSeatDialog/CreateGroupForm 的等价式）：覆盖名单区、点外部取消。
    /// Modal 三段式（head/body/actions）。角色走两步流程（PickAgent→PickRole→NewRoleForm），
    /// 群为单页表单（chip-toggle 成员）。真源状态在 LeftPanelView，这里只按步骤分叉渲染。
    fn render_create_form(&self, appearance: &Appearance) -> Box<dyn Element> {
        let Some(kind) = *self.create_form.borrow() else {
            return Empty::new().finish();
        };
        let theme = appearance.theme();
        let font = appearance.ui_font_family();

        // head 标题随形态/步骤而变（panel modal-head）。
        let title: &'static str = match kind {
            CreateKind::Group => "新建群",
            CreateKind::Role => match *self.create_step.borrow() {
                Some(CreateStep::NewRoleForm) => "新建角色",
                _ => "添加座位",
            },
        };

        // ── head：左标题 + 右 × 关闭钮，下方发丝线（panel .modal-head）──
        let close_btn = {
            let state = MouseStateHandle::default();
            Hoverable::new(state, move |st| {
                let mut c = Container::new(
                    ConstrainedBox::new(
                        cuteui::elements::Icon::new(
                            "bundled/svg/x-close.svg",
                            theme.sub_text_color(theme.background()),
                        )
                        .finish(),
                    )
                    .with_width(14.)
                    .with_height(14.)
                    .finish(),
                )
                .with_padding_left(4.)
                .with_padding_right(4.)
                .with_padding_top(2.)
                .with_padding_bottom(2.);
                if st.is_hovered() {
                    c = c.with_background(internal_colors::fg_overlay_1(theme));
                }
                c.with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
                    .finish()
            })
            .with_cursor(Cursor::PointingHand)
            .on_click(move |ctx, _, _| {
                ctx.dispatch_typed_action(LeftPanelAction::CancelCreate);
            })
            .finish()
        };
        let head = Container::new(
            Flex::row()
                .with_main_axis_size(MainAxisSize::Max)
                .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(
                    Text::new(title, font, 15.)
                        .with_style(Properties::default().weight(Weight::Semibold))
                        .with_color(theme.foreground().into_solid())
                        .finish(),
                )
                .with_child(close_btn)
                .finish(),
        )
        .with_padding_left(14.)
        .with_padding_right(14.)
        .with_padding_top(12.)
        .with_padding_bottom(12.)
        .with_border(Border::bottom(1.).with_border_fill(theme.surface_3()))
        .finish();

        // ── body：按步骤/形态分叉（panel .modal-body flex-col gap12 padding14）──
        let body_children: Vec<Box<dyn Element>> = match kind {
            CreateKind::Group => self.build_group_body(appearance),
            CreateKind::Role => match *self.create_step.borrow() {
                Some(CreateStep::PickAgent) => self.build_pick_agent_body(appearance),
                Some(CreateStep::PickRole) => self.build_pick_role_body(appearance),
                Some(CreateStep::NewRoleForm) | None => self.build_role_form_body(appearance),
            },
        };
        let mut body_flex = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_spacing(12.);
        for child in body_children {
            body_flex.add_child(child);
        }
        let body = Container::new(body_flex.finish())
            .with_padding_left(14.)
            .with_padding_right(14.)
            .with_padding_top(14.)
            .with_padding_bottom(14.)
            .finish();

        // ── actions：仅需要提交/取消的步骤出现（panel .modal-actions flex-end gap8）──
        let show_actions = matches!(kind, CreateKind::Group)
            || matches!(*self.create_step.borrow(), Some(CreateStep::NewRoleForm));
        let mut card_flex = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_child(head)
            .with_child(body);
        if show_actions {
            card_flex.add_child(self.render_modal_actions());
        }
        let card = Container::new(card_flex.finish())
            .with_background(theme.surface_1())
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(10.)))
            .with_border(Border::all(1.).with_border_fill(theme.surface_3()))
            .finish();

        // 约束到卡片宽度（FORM_WIDTH），内部字段用 FORM_INNER_WIDTH。
        ConstrainedBox::new(card).with_width(FORM_WIDTH).finish()
    }

    /// 底部动作排（panel .modal-actions）：右对齐 [取消] [保存/建群]。
    /// ChildView 子树沿 responder 链回到 LeftPanelView，无需扩 overlay action。
    fn render_modal_actions(&self) -> Box<dyn Element> {
        let cancel = self.cancel_button.borrow().clone();
        let save = self.save_button.borrow().clone();
        if let (Some(cancel), Some(save)) = (cancel, save) {
            Container::new(
                Flex::row()
                    .with_main_axis_size(MainAxisSize::Max)
                    .with_main_axis_alignment(MainAxisAlignment::End)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_spacing(8.)
                    .with_child(
                        ConstrainedBox::new(ChildView::new(&cancel).finish())
                            .with_width(72.)
                            .with_height(30.)
                            .finish(),
                    )
                    .with_child(
                        ConstrainedBox::new(ChildView::new(&save).finish())
                            .with_width(96.)
                            .with_height(30.)
                            .finish(),
                    )
                    .finish(),
            )
            .with_padding_left(14.)
            .with_padding_right(14.)
            .with_padding_bottom(14.)
            .finish()
        } else {
            Empty::new().finish()
        }
    }

    /// 步骤①：可驱动 agent 列表（panel dock-pick-list，显示名下已占座位数）。
    fn build_pick_agent_body(&self, appearance: &Appearance) -> Vec<Box<dyn Element>> {
        let theme = appearance.theme();
        let font = appearance.ui_font_family();
        let roles = self.roster_snapshot();
        let mut out: Vec<Box<dyn Element>> = Vec::new();
        out.push(render_step_back("选择一个 agent 坐下", None, appearance));
        for agent in enum_iterator::all::<crate::terminal::cli_agent::CLIAgent>() {
            if matches!(agent, crate::terminal::cli_agent::CLIAgent::Unknown) {
                continue;
            }
            let key = agent.to_serialized_name();
            let seats = roles
                .iter()
                .filter(|r| r.id.as_str().split("::").next() == Some(key.as_str()))
                .count();
            out.push(render_agent_pick_row(agent, seats, appearance, theme, font));
        }
        out
    }

    /// 步骤②：选中 agent 名下已有角色 + 「+ 新建角色」。
    fn build_pick_role_body(&self, appearance: &Appearance) -> Vec<Box<dyn Element>> {
        let font = appearance.ui_font_family();
        let theme = appearance.theme();
        let selected = self.selected_agent.borrow().clone();
        let roles = self.roster_snapshot();
        let mut out: Vec<Box<dyn Element>> = Vec::new();
        out.push(render_step_back(
            "换 agent",
            Some(LeftPanelAction::BackToPickAgent),
            appearance,
        ));
        let mut any = false;
        for role in &roles {
            let head = role.id.as_str().split("::").next().unwrap_or("");
            if Some(head) == selected.as_deref() {
                any = true;
                out.push(render_existing_role_row(role, appearance, theme, font));
            }
        }
        if !any {
            out.push(empty_hint(
                "该 agent 还没有角色 · 点下方新建一个",
                appearance,
            ));
        }
        out.push(render_new_role_button(theme, font));
        out
    }

    /// 步骤②b：新建角色表单（名字/描述/人设/颜色 chip）。
    fn build_role_form_body(&self, appearance: &Appearance) -> Vec<Box<dyn Element>> {
        let theme = appearance.theme();
        let font = appearance.ui_font_family();
        let label_color = theme.sub_text_color(theme.background()).into_solid();
        let mut out: Vec<Box<dyn Element>> = Vec::new();
        out.push(render_step_back(
            "回到已有角色",
            Some(LeftPanelAction::BackToPickRole),
            appearance,
        ));
        let field = |label: &'static str,
                     handle: &ViewHandle<EditorView>,
                     height: f32|
         -> Box<dyn Element> {
            Container::new(
                Flex::column()
                    .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .with_child(Text::new(label, font, 12.).with_color(label_color).finish())
                    .with_child(
                        Container::new(
                            ForceWidthBox::new(
                                ConstrainedBox::new(ChildView::new(handle).finish())
                                    .with_height(height)
                                    .finish(),
                            )
                            .with_width(FORM_INNER_WIDTH)
                            .finish(),
                        )
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
                        .with_border(Border::all(1.).with_border_fill(theme.surface_3()))
                        .with_padding_left(8.)
                        .with_padding_right(8.)
                        .with_padding_top(6.)
                        .with_padding_bottom(6.)
                        .finish(),
                    )
                    .with_spacing(4.)
                    .finish(),
            )
            .finish()
        };
        let name = self.role_name_editor.borrow().clone();
        let desc = self.role_desc_editor.borrow().clone();
        let persona = self.role_persona_editor.borrow().clone();
        if let (Some(name), Some(desc), Some(persona)) = (name, desc, persona) {
            out.push(field("角色名", &name, FORM_FIELD_HEIGHT));
            out.push(field("能力描述（可留空）", &desc, FORM_FIELD_HEIGHT));
            out.push(field("人设正文", &persona, FORM_TEXTAREA_HEIGHT));
        }
        // 颜色 chip（panel chips + role-dot）：默认随机、点选改色。
        out.push(
            Container::new(
                Text::new("颜色（决定头像与列表色标）", font, 12.)
                    .with_color(label_color)
                    .finish(),
            )
            .finish(),
        );
        let current_color = *self.role_color.borrow();
        let mut chips = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(8.)
            .with_main_axis_size(MainAxisSize::Min);
        for (idx, color) in cute_agent_group::contract::ROLE_COLORS.iter().enumerate() {
            let dot_state = MouseStateHandle::default();
            let picked = current_color == Some(*color);
            let index = idx as u8;
            let chip = Hoverable::new(dot_state, move |st| {
                let mut c = Container::new(Empty::new().finish())
                    .with_background(role_color_fill(*color))
                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(7.)));
                c = if picked {
                    c.with_border(Border::all(2.).with_border_fill(theme.foreground()))
                } else if st.is_hovered() {
                    c.with_border(Border::all(1.).with_border_fill(theme.surface_3()))
                } else {
                    c
                };
                ConstrainedBox::new(c.finish())
                    .with_width(16.)
                    .with_height(16.)
                    .finish()
            })
            .with_cursor(Cursor::PointingHand)
            .on_click(move |ctx, _, _| {
                ctx.dispatch_typed_action(LeftPanelAction::PickRoleColor(index));
            })
            .finish();
            chips.add_child(chip);
        }
        out.push(chips.finish());
        // 步骤流里选中的 agent（panel：新角色直接绑到该座位）；无选择时走通用提交。
        let selected = self.selected_agent.borrow().clone();
        if let Some(agent_key) = selected {
            let save_state = MouseStateHandle::default();
            let label = crate::terminal::CLIAgent::from_serialized_name(&agent_key)
                .display_name()
                .to_string();
            out.push(
                Container::new(
                    Hoverable::new(save_state, move |st| {
                        let mut c = Container::new(
                            ConstrainedBox::new(
                                Align::new(
                                    Text::new(format!("坐下并保存 · {}", label), font, 13.)
                                        .with_style(Properties::default().weight(Weight::Semibold))
                                        .with_color(theme.accent().into_solid())
                                        .finish(),
                                )
                                .finish(),
                            )
                            .with_height(34.)
                            .finish(),
                        )
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
                        .with_border(Border::all(1.).with_border_fill(theme.surface_3()));
                        if st.is_hovered() {
                            c = c.with_background(internal_colors::fg_overlay_1(theme));
                        }
                        c.finish()
                    })
                    .with_cursor(Cursor::PointingHand)
                    .on_click(move |ctx, _, _| {
                        ctx.dispatch_typed_action(LeftPanelAction::SaveNewRoleForAgent(
                            agent_key.clone(),
                        ));
                    })
                    .finish(),
                )
                .with_padding_top(4.)
                .finish(),
            );
        }
        out
    }

    /// 群表单 body：群名 / 工作目录 / 成员 chip-toggle 横排。
    fn build_group_body(&self, appearance: &Appearance) -> Vec<Box<dyn Element>> {
        let theme = appearance.theme();
        let font = appearance.ui_font_family();
        let label_color = theme.sub_text_color(theme.background()).into_solid();
        let field = |label: &'static str,
                     handle: &ViewHandle<EditorView>,
                     height: f32|
         -> Box<dyn Element> {
            Container::new(
                Flex::column()
                    .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .with_child(Text::new(label, font, 12.).with_color(label_color).finish())
                    .with_child(
                        Container::new(
                            ForceWidthBox::new(
                                ConstrainedBox::new(ChildView::new(handle).finish())
                                    .with_height(height)
                                    .finish(),
                            )
                            .with_width(FORM_INNER_WIDTH)
                            .finish(),
                        )
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
                        .with_border(Border::all(1.).with_border_fill(theme.surface_3()))
                        .with_padding_left(8.)
                        .with_padding_right(8.)
                        .with_padding_top(6.)
                        .with_padding_bottom(6.)
                        .finish(),
                    )
                    .with_spacing(4.)
                    .finish(),
            )
            .finish()
        };
        let mut out: Vec<Box<dyn Element>> = Vec::new();
        let name = self.group_name_editor.borrow().clone();
        let cwd = self.group_cwd_editor.borrow().clone();
        if let (Some(name), Some(cwd)) = (name, cwd) {
            out.push(field("群名", &name, FORM_FIELD_HEIGHT));
            out.push(field("工作目录", &cwd, FORM_FIELD_HEIGHT));
        }
        let checked = self.member_checked.borrow().clone();
        let total = checked.len();
        out.push(
            Container::new(
                Text::new(
                    format!("成员（{total}，最多 10 个，只能选可驱动的 agent）"),
                    font,
                    12.,
                )
                .with_color(label_color)
                .finish(),
            )
            .finish(),
        );
        // panel `.member-picker`：chip 胶囊流式换行。cuteui Flex 不 wrap，按每行 3 个分行铺。
        const CHIPS_PER_ROW: usize = 3;
        let chip_agents: Vec<_> = enum_iterator::all::<crate::terminal::cli_agent::CLIAgent>()
            .filter(|agent| !matches!(agent, crate::terminal::cli_agent::CLIAgent::Unknown))
            .collect();
        for row_agents in chip_agents.chunks(CHIPS_PER_ROW) {
            let mut chips = Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(8.);
            for &agent in row_agents {
                let key = agent.to_serialized_name();
                let on = checked.contains(&key);
                chips.add_child(render_member_chip(agent, key, on, appearance));
            }
            out.push(chips.finish());
        }
        out
    }
}

/// 步骤内「← 回退」链接行（panel AddSeatDialog 的 "← 换 agent"）。`back=true` 时可点，
/// 触发 `action`；`false` 时仅作标题提示（第一步无回退目标）。
fn render_step_back(
    label: &'static str,
    action: Option<LeftPanelAction>,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let font = appearance.ui_font_family();
    let text_color = theme.sub_text_color(theme.background()).into_solid();
    let state = MouseStateHandle::default();
    Hoverable::new(state, move |st| {
        let body = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(4.)
            .with_child(Text::new("←", font, 13.).with_color(text_color).finish())
            .with_child(Text::new(label, font, 13.).with_color(text_color).finish())
            .with_main_axis_size(MainAxisSize::Min)
            .finish();
        let mut c = Container::new(body);
        if st.is_hovered() {
            c = c.with_background(internal_colors::fg_overlay_1(theme));
        }
        c.with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
            .with_padding_left(6.)
            .with_padding_right(6.)
            .with_padding_top(3.)
            .with_padding_bottom(3.)
            .finish()
    })
    .with_cursor(Cursor::PointingHand)
    .on_click(move |ctx, _, _| {
        if let Some(action) = action.clone() {
            ctx.dispatch_typed_action(action);
        }
    })
    .finish()
}

/// 步骤①：单个可驱动 agent 的选择行（品牌脸 + 名字 + 已占座位数）。
fn render_agent_pick_row(
    agent: crate::terminal::CLIAgent,
    seats: usize,
    appearance: &Appearance,
    theme: &cute_core::ui::theme::CuteTheme,
    font: cuteui::fonts::FamilyId,
) -> Box<dyn Element> {
    let key = agent.to_serialized_name();
    let hover_state = MouseStateHandle::default();
    Hoverable::new(hover_state, move |st| {
        let face = brand_face(agent, appearance)
            .unwrap_or_else(|| ghost_seal_face(agent_ghost_seal(agent), FACE_SIZE));
        let row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(ROSTER_FACE_TEXT_GAP)
            .with_child(face)
            .with_child(
                Text::new(agent.display_name(), font, 13.)
                    .with_color(theme.foreground().into_solid())
                    .finish(),
            )
            .with_child(
                Text::new(format!("已占 {seats} 座"), font, 12.)
                    .with_color(theme.hint_text_color(theme.background()).into_solid())
                    .finish(),
            )
            .with_main_axis_size(MainAxisSize::Max)
            .finish();
        let mut c = Container::new(row)
            .with_padding_left(8.)
            .with_padding_right(8.)
            .with_padding_top(6.)
            .with_padding_bottom(6.);
        if st.is_hovered() {
            c = c.with_background(internal_colors::fg_overlay_1(theme));
        }
        c.with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
            .finish()
    })
    .with_cursor(Cursor::PointingHand)
    .on_mouse_down(move |ctx, _, _| {
        ctx.dispatch_typed_action(LeftPanelAction::PickAgentForCreate(key.clone()));
    })
    .finish()
}

/// 步骤②：某已有角色行（幽灵脸 + 名字），点击=直接坐下。
fn render_existing_role_row(
    role: &Role,
    appearance: &Appearance,
    theme: &cute_core::ui::theme::CuteTheme,
    font: cuteui::fonts::FamilyId,
) -> Box<dyn Element> {
    let role_id = role.id.as_str().to_string();
    let role_name = role.name.clone();
    let role_ref = role.clone();
    let hover_state = MouseStateHandle::default();
    Hoverable::new(hover_state, move |st| {
        let face = render_role_face(&role_ref, RosterMood::Idle, appearance);
        let row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(ROSTER_FACE_TEXT_GAP)
            .with_child(face)
            .with_child(
                Text::new(role_name.clone(), font, 13.)
                    .with_color(theme.foreground().into_solid())
                    .finish(),
            )
            .with_main_axis_size(MainAxisSize::Max)
            .finish();
        let mut c = Container::new(row)
            .with_padding_left(8.)
            .with_padding_right(8.)
            .with_padding_top(6.)
            .with_padding_bottom(6.);
        if st.is_hovered() {
            c = c.with_background(internal_colors::fg_overlay_1(theme));
        }
        c.with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
            .finish()
    })
    .with_cursor(Cursor::PointingHand)
    .on_mouse_down(move |ctx, _, _| {
        ctx.dispatch_typed_action(LeftPanelAction::SitExistingRole(role_id.clone()));
    })
    .finish()
}

/// 步骤②：「+ 新建角色」soft 按钮 → SwitchToNewRoleForm。
fn render_new_role_button(
    theme: &cute_core::ui::theme::CuteTheme,
    font: cuteui::fonts::FamilyId,
) -> Box<dyn Element> {
    let label_color = theme.sub_text_color(theme.background()).into_solid();
    let state = MouseStateHandle::default();
    Hoverable::new(state, move |st| {
        let row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(6.)
            .with_child(
                Text::new("+", font, 14.)
                    .with_style(Properties::default().weight(Weight::Semibold))
                    .with_color(label_color)
                    .finish(),
            )
            .with_child(
                Text::new("新建角色", font, 13.)
                    .with_color(label_color)
                    .finish(),
            )
            .with_main_axis_size(MainAxisSize::Min)
            .finish();
        let mut c = Container::new(row)
            .with_border(Border::all(1.).with_border_fill(theme.surface_3()))
            .with_padding_left(10.)
            .with_padding_right(10.)
            .with_padding_top(6.)
            .with_padding_bottom(6.);
        if st.is_hovered() {
            c = c.with_background(internal_colors::fg_overlay_1(theme));
        }
        c.with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
            .finish()
    })
    .with_cursor(Cursor::PointingHand)
    .on_click(move |ctx, _, _| {
        ctx.dispatch_typed_action(LeftPanelAction::SwitchToNewRoleForm);
    })
    .finish()
}

/// 群成员 chip（panel DomainsView `.chip` + `.chip-brand-dot`）：胶囊横排、带品牌色圆点。
fn render_member_chip(
    agent: crate::terminal::CLIAgent,
    key: String,
    on: bool,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let font = appearance.ui_font_family();
    let dot_color = match agent {
        crate::terminal::CLIAgent::Claude => role_color_fill(RoleColor::Red),
        crate::terminal::CLIAgent::Qoder => role_color_fill(RoleColor::Blue),
        _ => role_color_fill(color_for_identity(agent.display_name(), None)),
    };
    let hover_state = MouseStateHandle::default();
    Hoverable::new(hover_state, move |state| {
        let dot = ConstrainedBox::new(
            Container::new(Empty::new().finish())
                .with_background_color(dot_color)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(9999.)))
                .finish(),
        )
        .with_width(8.)
        .with_height(8.)
        .finish();
        let row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(6.)
            .with_child(dot)
            .with_child(
                Text::new(agent.display_name().to_string(), font, 13.)
                    .with_color(theme.foreground().into_solid())
                    .finish(),
            )
            .with_main_axis_size(MainAxisSize::Min)
            .finish();
        let mut container = Container::new(row)
            .with_padding_left(10.)
            .with_padding_right(10.)
            .with_padding_top(4.)
            .with_padding_bottom(4.);
        if on {
            container = container
                .with_background(internal_colors::accent_overlay_2(theme))
                .with_border(Border::all(1.).with_border_fill(theme.accent()));
        } else {
            container = container.with_border(Border::all(1.).with_border_fill(theme.surface_3()));
            if state.is_hovered() {
                container = container.with_background(internal_colors::fg_overlay_1(theme));
            }
        }
        container
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(9999.)))
            .finish()
    })
    .with_cursor(Cursor::PointingHand)
    .on_mouse_down(move |ctx, _, _| {
        ctx.dispatch_typed_action(LeftPanelAction::ToggleMember(key.clone()));
    })
    .finish()
}

/// 整张名单（panel 用户 2026-11-18 收敛：**一列混排、不分组段、不加标题**，
/// 靠头像形状区分身份——方块幽灵=角色、拼格=群）。空态必须给出下一步动作指向。
/// 排序对齐 panel `sortSeats`：working 最前，其余按名字稳定排。
fn render_roster(
    roles: &[Role],
    groups: &[Group],
    app: &AppContext,
    appearance: &Appearance,
    query: &str,
    selected_id: Option<&str>,
) -> Box<dyn Element> {
    // 群成员脸要认领角色色（panel GroupAvatar：seat→role→color）。文件载体的座位键就是
    // 「agent::role」（contract::Seat 的 identity_key 形态）：从角色档案里反查每个 agent
    // 当前绑定的角色，查不到就中性落色——这是推导，不是新造的持久化真相。
    let mut roles_by_agent: HashMap<String, Role> = HashMap::new();
    for role in roles {
        if let Some(agent_id) = role.id.as_str().split("::").next() {
            roles_by_agent
                .entry(agent_id.to_string())
                .or_insert_with(|| role.clone());
        }
    }

    // 过滤判据对齐 panel SidebarLists.tsx:369：大小写不敏感，命中「名字 / 角色描述 /
    // 群名」任一即保留；空查询=全显示。
    let needle = query.trim().to_lowercase();
    let matches = |name: &str, extra: Option<&str>| {
        needle.is_empty()
            || name.to_lowercase().contains(&needle)
            || extra
                .map(|e| e.to_lowercase().contains(&needle))
                .unwrap_or(false)
    };

    let mut column = Flex::column();
    if roles.is_empty() && groups.is_empty() {
        column.add_child(empty_hint(
            "还没有角色或群 · 在 data_dir()/agent_group/{roles,groups}/ 放 .md 定义",
            appearance,
        ));
    }

    enum RosterEntry {
        Role(Role),
        Group(Group),
    }
    let mut entries: Vec<(String, bool, RosterEntry)> = Vec::new();
    for role in roles {
        if !matches(&role.name, Some(&role.description)) {
            continue;
        }
        let working = cli_agent_for_id(role.id.as_str())
            .map(|agent| matches!(agent_session_mood(app, agent), RosterMood::Working))
            .unwrap_or(false);
        entries.push((role.name.clone(), working, RosterEntry::Role(role.clone())));
    }
    // 同 id 只画一次（panel seats 唯一 vs groups 可多份；重复产生的载体不上界面）。
    let mut seen_group_ids: std::collections::HashSet<String> = Default::default();
    for group in groups {
        if !seen_group_ids.insert(group.id.as_str().to_string()) {
            continue;
        }
        if !matches(&group.display_name, None) {
            continue;
        }
        let working = group
            .members
            .iter()
            .filter_map(|m| cli_agent_for_id(m.agent_id.as_str()))
            .any(|agent| matches!(agent_session_mood(app, agent), RosterMood::Working));
        entries.push((
            group.display_name.clone(),
            working,
            RosterEntry::Group(group.clone()),
        ));
    }
    if !needle.is_empty() && entries.is_empty() {
        let msg = format!("没有匹配「{}」的角色或群", query.trim());
        column.add_child(empty_hint(msg, appearance));
    }
    entries.sort_by(|(name_a, work_a, _), (name_b, work_b, _)| {
        work_b.cmp(work_a).then_with(|| name_a.cmp(name_b))
    });
    for (_, _, entry) in entries {
        match entry {
            RosterEntry::Role(role) => column.add_child(render_role_row(
                &role,
                app,
                appearance,
                selected_id == Some(role.id.as_str()),
                role.id.as_str().to_string(),
            )),
            RosterEntry::Group(group) => column.add_child(render_group_row(
                &group,
                &roles_by_agent,
                app,
                appearance,
                selected_id == Some(group.id.as_str()),
                group.id.as_str().to_string(),
            )),
        }
    }
    Container::new(
        column
            .with_spacing(2.)
            .with_main_axis_size(MainAxisSize::Min)
            .finish(),
    )
    .with_horizontal_padding(ROSTER_LIST_H_PADDING)
    .with_padding_bottom(8.)
    .finish()
}
