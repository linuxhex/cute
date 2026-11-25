use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use cute_agent_group::contract::color_for_identity;
use cute_agent_group::{Group, Role, RoleColor};
use cute_core::ui::Icon;
use cute_core::ui::theme::{color::internal_colors, Fill as ThemeFill};
use cute_util::path::LineAndColumnArg;
use cuteui::assets::asset_cache::AssetSource;
use cuteui::elements::{
    Align, Border, CacheOption, ChildAnchor, ChildView, Clipped, ClippedScrollStateHandle, ClippedScrollable,
    ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, Dismiss,
    DragBarSide, Element, Empty, Fill, Flex, ForceWidthBox, Hoverable, Image, MainAxisSize,
    MainAxisAlignment, MouseState, MouseStateHandle, OffsetPositioning, ParentAnchor, ParentElement,
    ParentOffsetBounds, Radius, Resizable, ResizableStateHandle, ScrollbarWidth, Shrinkable, Stack,
    Text, resizable_state_handle,
};
use cuteui::fonts::{Properties, Weight};
use cuteui::platform::Cursor;
use cuteui::{
    AppContext, Entity, EntityId, FocusContext, ModelHandle, SingletonEntity, TypedActionView, View,
    ViewContext, ViewHandle, WeakViewHandle,
};
use pathfinder_color::ColorU;
use pathfinder_geometry::vector::Vector2F;

use crate::appearance::Appearance;
use crate::code::buffer_location::LocalOrRemotePath;
use crate::coding_panel_enablement_state::CodingPanelEnablementState;
use crate::editor::{EditorOptions, EditorView, Event as EditorEvent, TextOptions};
use crate::local_storage_types::panel::{MAX_SIDEBAR_WIDTH_RATIO, MIN_SIDEBAR_WIDTH};
use crate::pane_group::working_directories::WorkingDirectory;
use crate::pane_group::{PaneGroup, WorkingDirectoriesEvent, WorkingDirectoriesModel};
use crate::settings_view::keybindings::{KeybindingChangedEvent, KeybindingChangedNotifier};
use crate::terminal::resizable_data::{ModalType, ResizableData};
use crate::util::bindings::keybinding_name_to_display_string;
use crate::view_components::action_button::{
    ActionButton, PrimaryTheme, SecondaryTheme,
};
#[cfg(feature = "local_fs")]
use crate::util::file::external_editor::EditorSettings;
use crate::util::openable_file_type::FileTarget;
#[cfg(feature = "local_fs")]
use crate::util::openable_file_type::resolve_file_target_with_editor_choice;
use crate::workspace::view::global_search::view::{
    Event as GlobalSearchViewEvent, GlobalSearchEntryFocus, GlobalSearchView,
};
use crate::workspace::view::{
    LEFT_PANEL_GLOBAL_SEARCH_BINDING_NAME, LEFT_PANEL_PROJECT_EXPLORER_BINDING_NAME,
    OPEN_GLOBAL_SEARCH_BINDING_NAME, TOGGLE_PROJECT_EXPLORER_BINDING_NAME,
};

#[derive(Clone, Debug)]
pub enum LeftPanelAction {
    ProjectExplorer,
    GlobalSearch { entry_focus: GlobalSearchEntryFocus },
    /// 点击名单行（携带角色 id 或群 id）：切换持久选中态。
    RosterRowClicked(String),
    /// ＋ 按钮：打开新建弹层。
    OpenCreate,
    /// 弹层里切换「新建角色」/「新建群」。
    SwitchCreateKind(CreateKind),
    /// 清空角色表单（名字+人设）。
    ClearRoleFields,
    /// 清空群表单（群名+目录+成员勾选）。
    ClearGroupFields,
    /// 取消（关闭弹层，不落盘）。
    CancelCreate,
    /// 提交：读表单字段 → 契约校验 → 写 `.md` 载体 → 刷新名单。
    SubmitCreate,
    /// 群加人：勾选/取消某个候选 agent。
    ToggleMember(String),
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolPanelView {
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
    /// ＋ 新建弹层当前形态（panel AddSeatDialog/CreateGroupForm 的等价式）。
    create_form: RefCell<Option<CreateKind>>,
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]pub(crate) enum CreateKind {
    Role,
    Group,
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
                let text = me.roster_filter_editor.read(ctx, |ed, ctx| ed.buffer_text(ctx));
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
            create_form: RefCell::new(None),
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
    /// 沿用存量全窗模态写法（mode_selector.rs:400-410 / rewind_confirmation_dialog），
    /// 但把 scrim+card 提到窗口尺寸，使 520px 卡片不再被窄面板裁切。
    pub fn build_create_overlay(&self, appearance: &Appearance) -> Box<dyn Element> {
        let card = self.render_create_form(appearance);
        // Dismiss 的 scrim 点击回调在 overlay 自己的 view_stack 顶触发，dispatch 沿
        // overlay→Workspace→root 路由；overlay 的 handle_action 负责转投回面板。
        Container::new(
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

        // 目录树的所有权已搬到右栏（Directory tab）；左栏不再创建/喂数据/激活文件树，
        // 只保留名单 + 搜索行。这里仅记录 active pane group 供 GlobalSearch 与过滤使用。
        self.active_pane_group = Some(pane_group.downgrade());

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

        ctx.notify();
    }

    pub fn update_coding_panel_enablement(
        &mut self,
        enablement: CodingPanelEnablementState,
        ctx: &mut ViewContext<Self>,
    ) {
        // 文件树的 enablement 现由右栏负责；左栏只维护 GlobalSearch。

        if let Some(global_search_view) = self.active_global_search_view(ctx) {
            global_search_view.update(ctx, |view, view_ctx| {
                view.set_enablement_state(enablement, view_ctx);
            });
        }
    }

    pub fn focus_active_view_on_entry(&mut self, ctx: &mut ViewContext<Self>) {
        match self.active_view.get() {
            ToolPanelView::ProjectExplorer => {
                // 名单列无独立可聚焦视图（目录树已归右栏）；进入即保持面板可见即可。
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
                ActionButton::new("取消", SecondaryTheme).on_click(move |ctx| {
                    ctx.dispatch_typed_action(LeftPanelAction::CancelCreate)
                })
            });
            *self.cancel_button.borrow_mut() = Some(handle);
        }
        if self.save_button.borrow().is_none() {
            let handle = ctx.add_typed_action_view(move |_| {
                ActionButton::new("保存", PrimaryTheme).on_click(move |ctx| {
                    ctx.dispatch_typed_action(LeftPanelAction::SubmitCreate)
                })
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
                        editor.set_placeholder_text("这个角色是谁、盯什么、怎么干活。开会话时原样追加给 agent。", ctx);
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
                let color = self
                    .role_color
                    .borrow()
                    .unwrap_or_else(|| color_for_identity(name.trim(), None));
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
            CreateKind::Group => {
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
    fn focus_role_name(&mut self, ctx: &mut ViewContext<Self>) {        if self.role_color.borrow().is_none() {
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
                LeftPanelAction::GlobalSearch { .. } => {
                    matches!(self.active_view.get(), ToolPanelView::GlobalSearch { .. })
                }
                // 名单行点击不是工具排按钮动作，永不高亮。
                LeftPanelAction::RosterRowClicked(_) => false,
                LeftPanelAction::OpenCreate
                | LeftPanelAction::SwitchCreateKind(_)
                | LeftPanelAction::ClearRoleFields
                | LeftPanelAction::ClearGroupFields
                | LeftPanelAction::CancelCreate
                | LeftPanelAction::SubmitCreate
                | LeftPanelAction::ToggleMember(_)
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
                // 目录树已迁至右栏，此处仅切到名单视图；force_open 对 ProjectExplorer 无副作用。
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
            LeftPanelAction::OpenCreate => {
                *self.create_form.borrow_mut() = Some(CreateKind::Role);
                self.ensure_form_editors(CreateKind::Role, ctx);
                self.set_save_label("建好并坐下", ctx);
                self.focus_role_name(ctx);
                self.request_create_overlay(ctx);
                ctx.notify();
            }
            LeftPanelAction::SwitchCreateKind(kind) => {
                let kind = *kind;
                *self.create_form.borrow_mut() = Some(kind);
                self.ensure_form_editors(kind, ctx);
                match kind {
                    CreateKind::Role => {
                        self.set_save_label("建好并坐下", ctx);
                        self.focus_role_name(ctx);
                    }
                    CreateKind::Group => {
                        self.set_save_label("建群", ctx);
                        if let Some(handle) = self.group_name_editor.borrow().clone() {
                            ctx.focus(&handle);
                        }
                    }
                }
                self.request_create_overlay(ctx);
                ctx.notify();
            }
            LeftPanelAction::ClearRoleFields => {
                self.clear_role_fields(ctx);
                ctx.notify();
            }
            LeftPanelAction::ClearGroupFields => {
                self.clear_group_fields(ctx);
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
            LeftPanelAction::CancelCreate => {
                *self.create_form.borrow_mut() = None;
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
                ToolPanelView::ProjectExplorer => {
                    // 名单列无可聚焦视图（目录树已归右栏），不抢焦点。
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

        let content_area: Box<dyn Element> = match self.active_view.get() {
            ToolPanelView::ProjectExplorer => {
                // 名单 = 角色区 + 群区（panel SidebarLists 的 roster 语言），文件载体为真源。
                // panel 的列顶是搜索行（🔍 输入 ＋），目录树已搬到右栏，这里只留名单。
                let query = self.roster_query.borrow().clone();
                let (roles, groups) = self.roster_cached(app);
                let selected = self.selected_roster_id.borrow().clone();
                let roster =
                    render_roster(&roles, &groups, app, appearance, &query, selected.as_deref());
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

        let panel_content = Container::new({
            // panel 的名单列顶没有工具排/关闭钮（收起走顶栏同一键），这里对齐去掉 header_row。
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
/// 弹层 tab 胶囊宽度。
const FORM_TAB_WIDTH: f32 = 96.;
/// 弹层单行字段盒高度（编辑器必须拿有限约束，见 render_create_form）。
const FORM_FIELD_HEIGHT: f32 = 56.;
/// 弹层多行字段盒高度（panel textarea rows=4）。
const FORM_TEXTAREA_HEIGHT: f32 = 96.;
/// panel `.ob-main`：padding 8px、gap 8px。
const ROSTER_ROW_PADDING: f32 = 8.;
const ROSTER_FACE_TEXT_GAP: f32 = 8.;
/// panel `.ob-face` / `.ob-face-img`：46px，圆角 radius-lg。
const FACE_SIZE: f32 = 46.;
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

/// panel `avatarSrcFor` 无官方图标时的「角色色幽灵」：角色色底 + 白首字母。
fn role_ghost_face(letter: String, color: ColorU, appearance: &Appearance) -> Box<dyn Element> {
    Container::new(face_letter(
        letter,
        FACE_SIZE,
        appearance.ui_font_family(),
        ColorU::white(),
    ))
    .with_background_color(color)
    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(FACE_RADIUS)))
    .finish()
}

/// 首字母回落（panel `avatarFallbackLetter`：取不到就 '?'）。
fn fallback_letter(name: &str) -> String {
    name.chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string())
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
/// 底板用该 agent 的**固定配色**（panel AGENT_HUE：claude→red、qoder→blue；其余按
/// 身份稳定散列）——SVG 画布盖不住异色底，这里只做同色系深色衬底，不重绘品牌图形。
fn brand_face(agent: crate::terminal::CLIAgent) -> Option<Box<dyn Element>> {
    let icon = agent.icon()?;
    let path: &'static str = icon.into();
    let base = match agent {
        crate::terminal::CLIAgent::Claude => role_color_fill(RoleColor::Red),
        crate::terminal::CLIAgent::Qoder => role_color_fill(RoleColor::Blue),
        _ => role_color_fill(color_for_identity(agent.display_name(), None)),
    };
    // 衬底压暗到 ~55% 亮度，让品牌色的图标本体浮出来（panel 幽灵 PNG 的底板同源档）。
    let tile = ColorU::new(
        (base.r as f32 * 0.55) as u8,
        (base.g as f32 * 0.55) as u8,
        (base.b as f32 * 0.55) as u8,
        0xff,
    );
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

/// 角色行的脸：agent_id 命中已知 CLI 走品牌图标，否则落角色色幽灵
/// （panel avatarSrcFor 分层，没有生产者给图时不画没有来源的图标）。
fn render_role_face(role: &Role, mood: RosterMood, appearance: &Appearance) -> Box<dyn Element> {
    let inner = match cli_agent_for_id(role.id.as_str()) {
        Some(agent) => brand_face(agent).unwrap_or_else(|| {
            role_ghost_face(
                fallback_letter(&role.name),
                role_color_fill(role.color),
                appearance,
            )
        }),
        None => role_ghost_face(
            fallback_letter(&role.name),
            role_color_fill(role.color),
            appearance,
        ),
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

/// 成员格（panel `.group-face` 的幽灵档）：稳定身份色底 + 白色眼睛对。
/// 形状差异由 hue 决定（四色一组分三种眼形），同一身份永远同一张脸。
fn ghost_cell(hue_index: usize, w: f32, h: f32) -> Box<dyn Element> {
    let color = role_color_fill(RoleColor::from_index(hue_index));
    let eye = MOOD_DOT.max(w.min(h) * 0.13);
    let gap = eye * 1.6;
    let eyes_row = Flex::row()
        .with_spacing(gap)
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_children((0..2).map(|_| {
            ConstrainedBox::new(
                Container::new(Empty::new().finish())
                    .with_background_color(ColorU::white())
                    .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
                    .finish(),
            )
            .with_width(eye)
            .with_height(if hue_index % 3 == 0 { eye } else { eye * 1.6 })
            .finish()
        }))
        .with_main_axis_size(MainAxisSize::Min)
        .finish();
    Container::new(
        ConstrainedBox::new(Align::new(eyes_row).finish())
            .with_width(w)
            .with_height(h)
            .finish(),
    )
    .with_background_color(color)
    .finish()
}

/// 成员格的落色：先按 (agent, 角色) 契约散列；若该 agent 有品牌且行里给了角色色，
/// 吃角色色（panel GroupAvatar：hue = role?.color ?? null，颜色变体幽灵）。
fn member_hue(agent_id: &str, role: Option<&Role>) -> usize {
    match role {
        Some(role) => role.color as usize,
        None => color_for_identity(agent_id, None) as usize,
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
            .and_then(brand_face)
        {
            // 品牌脸撑满格子（panel 的 .group-face 是 cover 裁切，圆角由外层负责）。
            return ConstrainedBox::new(face)
                .with_width(w)
                .with_height(h)
                .finish();
        }
        ghost_cell(member_hue(agent_id, role), w, h)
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
    let hoverable = Hoverable::new(row_state, move |state| {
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
        // 选中态优先于 hover 态：持久底色用 active_ui_detail，未选中才走 hover 叠加。
        if selected || state.is_clicked() {
            container = container.with_background(ThemeFill::Solid(ColorU::from(
                theme.active_ui_detail(),
            )));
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
    .finish();

    hoverable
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

fn empty_hint(text: impl Into<std::borrow::Cow<'static, str>>, appearance: &Appearance) -> Box<dyn Element> {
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

        let add_button = Hoverable::new(self.roster_add_button_mouse_state.clone(), move |state| {
            let box_ = ConstrainedBox::new(Icon::Plus.to_cuteui_icon(icon_color).finish())
                .with_height(28.)
                .with_width(28.);
            let mut container = Container::new(box_.finish())
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)));
            if let Some(bg) = roster_row_background(state, theme) {
                container = container.with_background(bg);
            }
            container.finish()
        })
        .with_cursor(Cursor::PointingHand)
        .on_click(|ctx, _, _pos| {
            ctx.dispatch_typed_action(LeftPanelAction::OpenCreate);
        })
        .finish();

        Container::new(
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(8.)
                .with_child(search_icon)
                .with_child(Shrinkable::new(1.0, ChildView::new(&self.roster_filter_editor).finish()).finish())
                .with_child(add_button)
                .with_main_axis_size(MainAxisSize::Max)
                .finish(),
        )
        .with_horizontal_padding(ROSTER_LIST_H_PADDING)
        .with_padding_top(8.)
        .with_padding_bottom(4.)
        .finish()
    }

    /// ＋ 新建弹层（panel AddSeatDialog/CreateGroupForm 的等价式）：覆盖名单区、
    /// 点外部取消。角色表单=名字+人设；群表单=群名+目录+成员勾选（`MEMBER_LIMIT` 由契约兜底）。
    fn render_create_form(&self, appearance: &Appearance) -> Box<dyn Element> {
        let Some(kind) = *self.create_form.borrow() else {
            return Empty::new().finish();
        };
        let theme = appearance.theme();
        let font = appearance.ui_font_family();
        let label_color = theme.sub_text_color(theme.background()).into_solid();

        // `multi` = 人设正文（panel textarea rows=4）：更高、占位不抢行。
        let field = |label: &'static str,
                     handle: &ViewHandle<EditorView>,
                     height: f32|
         -> Box<dyn Element> {
            Container::new(
                Flex::column()
                    .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .with_child(
                        Text::new(label, font, 12.)
                            .with_color(label_color)
                            .finish(),
                    )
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
            .with_padding_bottom(10.)
            .finish()
        };

        // 标题排（panel modal-head）：左标题 + 右 × 关闭钮。
        let close_btn = {
            let state = MouseStateHandle::default();
            Hoverable::new(state, move |st| {
                let mut c = Container::new(
                    ConstrainedBox::new(
                        cuteui::elements::Icon::new("bundled/svg/x-close.svg", theme.sub_text_color(theme.background()))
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
        let mut form = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_child(
                Flex::row()
                    .with_main_axis_size(MainAxisSize::Max)
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(
                        Text::new(
                            match kind {
                                CreateKind::Role => "新建角色",
                                CreateKind::Group => "新建群",
                            },
                            font,
                            15.,
                        )
                        .with_style(Properties::default().weight(Weight::Semibold))
                        .with_color(theme.foreground().into_solid())
                        .finish(),
                    )
                    .with_child(close_btn)
                    .finish(),
            );

        // 顶部：类型切换 tab（新建角色 / 新建群）。清空动作放在底部动作排左侧。
        let tab = |label: &'static str, target: CreateKind, active: bool| -> Box<dyn Element> {
            let state = MouseStateHandle::default();
            Hoverable::new(state, move |st| {
                let mut c = Container::new(
                    ConstrainedBox::new(
                        Text::new(label, font, 13.)
                            .with_style(Properties::default().weight(Weight::Semibold))
                            .with_color(if active || st.is_hovered() {
                                theme.foreground().into_solid()
                            } else {
                                label_color
                            })
                            .finish(),
                    )
                    .with_width(FORM_TAB_WIDTH)
                    .finish(),
                )
                .with_padding_left(10.)
                .with_padding_right(10.)
                .with_padding_top(4.)
                .with_padding_bottom(4.);
                if active {
                    c = c.with_background(internal_colors::fg_overlay_1(theme));
                }
                c.with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
                    .finish()
            })
            .with_cursor(Cursor::PointingHand)
            .on_click(move |ctx, _, _| {
                ctx.dispatch_typed_action(LeftPanelAction::SwitchCreateKind(target));
            })
            .finish()
        };
        form.add_child(
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(6.)
                .with_child(tab("新建角色", CreateKind::Role, matches!(kind, CreateKind::Role)))
                .with_child(tab("新建群", CreateKind::Group, matches!(kind, CreateKind::Group)))
                .with_main_axis_size(MainAxisSize::Max)
                .finish(),
        );

        match kind {
            CreateKind::Role => {
                let name = self.role_name_editor.borrow().clone();
                let desc = self.role_desc_editor.borrow().clone();
                let persona = self.role_persona_editor.borrow().clone();
                if let (Some(name), Some(desc), Some(persona)) = (name, desc, persona) {
                    form.add_child(field("角色名", &name, FORM_FIELD_HEIGHT));
                    form.add_child(field("能力描述（可留空）", &desc, FORM_FIELD_HEIGHT));
                    form.add_child(field("人设正文", &persona, FORM_TEXTAREA_HEIGHT));
                }
                // 颜色（panel chips + role-dot）：默认随机、点选改色，落盘进 .md。
                let current_color = *self.role_color.borrow();
                form.add_child(
                    Container::new(
                        Text::new("颜色（决定头像与列表色标）", font, 12.)
                            .with_color(label_color)
                            .finish(),
                    )
                    .with_padding_bottom(4.)
                    .finish(),
                );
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
                form.add_child(
                    Container::new(chips.finish())
                        .with_padding_bottom(6.)
                        .finish(),
                );
            }
            CreateKind::Group => {
                let name = self.group_name_editor.borrow().clone();
                let cwd = self.group_cwd_editor.borrow().clone();
                if let (Some(name), Some(cwd)) = (name, cwd) {
                    form.add_child(field("群名", &name, FORM_FIELD_HEIGHT));
                    form.add_child(field("工作目录", &cwd, FORM_FIELD_HEIGHT));
                }
                // 成员勾选：候选来自 CLIAgent 枚举（排除 Unknown），显示 N/上限。
                let checked = self.member_checked.borrow().clone();
                let total = checked.len();
                form.add_child(
                    Container::new(
                        Text::new(format!("成员（{total}）"), font, 12.)
                            .with_color(label_color)
                            .finish(),
                    )
                    .with_padding_bottom(4.)
                    .finish(),
                );
                for agent in enum_iterator::all::<crate::terminal::cli_agent::CLIAgent>() {
                    if matches!(agent, crate::terminal::cli_agent::CLIAgent::Unknown) {
                        continue;
                    }
                    let key = agent.to_serialized_name();
                    let on = checked.contains(&key);
                    form.add_child(render_member_toggle(
                        agent.display_name().to_string(),
                        key,
                        on,
                        appearance,
                    ));
                }
            }
        }

        // 底部动作排：左=清空，右=取消 / 保存（句柄在打开弹层时已建好，这里只读）。
        let clear = {
            let state = MouseStateHandle::default();
            Hoverable::new(state, move |st| {
                let mut c = Container::new(
                    ConstrainedBox::new(
                        Text::new("清空", font, 13.)
                            .with_color(label_color)
                            .finish(),
                    )
                    .with_width(52.)
                    .finish(),
                )
                .with_padding_left(8.)
                .with_padding_right(8.)
                .with_padding_top(4.)
                .with_padding_bottom(4.);
                if st.is_hovered() {
                    c = c.with_background(internal_colors::fg_overlay_1(theme));
                }
                c.with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
                    .finish()
            })
            .with_cursor(Cursor::PointingHand)
            .on_click(move |ctx, _, _| match kind {
                CreateKind::Role => ctx.dispatch_typed_action(LeftPanelAction::ClearRoleFields),
                CreateKind::Group => ctx.dispatch_typed_action(LeftPanelAction::ClearGroupFields),
            })
            .finish()
        };
        let cancel = self.cancel_button.borrow().clone();
        let save = self.save_button.borrow().clone();
        if let (Some(cancel), Some(save)) = (cancel, save) {
            form.add_child(
                Container::new(
                    Flex::row()
                        .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                        .with_main_axis_size(MainAxisSize::Max)
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_spacing(8.)
                        .with_child(clear)
                        .with_child(
                            Flex::row()
                                .with_main_axis_size(MainAxisSize::Min)
                                .with_spacing(8.)
                                .with_child(
                                    ConstrainedBox::new(ChildView::new(&cancel).finish())
                                        .with_width(72.)
                                        .with_height(30.)
                                        .finish(),
                                )
                                .with_child(
                                    ConstrainedBox::new(ChildView::new(&save).finish())
                                        .with_width(72.)
                                        .with_height(30.)
                                        .finish(),
                                )
                                .finish(),
                        )
                        .finish(),
                )
                .with_padding_top(6.)
                .finish(),
            );
        }

        // 卡片按内容自然取宽（存量对话框同款：只钉高不钉宽），由弹层基座居中、Clipped 裁边。
        let card = Container::new(form.finish())
            .with_background(theme.surface_1())
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(10.)))
            .with_border(Border::all(1.).with_border_fill(theme.surface_3()))
            .with_padding_left(16.)
            .with_padding_right(16.)
            .with_padding_top(14.)
            .with_padding_bottom(14.)
            .finish();

        // 卡片本身不再包 Dismiss：遮罩层（render 的 Container>Align>Dismiss）统一承接
        // 「点外部取消」，与存量模态（mode_selector）一致。
        card
    }
}

/// 成员勾选行（点击切换 `member_checked`）。
fn render_member_toggle(
    display: String,
    key: String,
    on: bool,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let font = appearance.ui_font_family();
    let hover_state = MouseStateHandle::default();
    Hoverable::new(hover_state, move |state| {
        // 勾选盒：14×14，选中=accent 实底描边，未选=surface_3 描边。
        let checkbox = ConstrainedBox::new(
            Container::new(Empty::new().finish())
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(3.)))
                .with_border(Border::all(1.).with_border_fill(if on {
                    theme.accent()
                } else {
                    theme.surface_3()
                }))
                .with_background(if on {
                    theme.accent()
                } else {
                    ThemeFill::black().with_opacity(0)
                })
                .finish(),
        )
        .with_width(14.)
        .with_height(14.)
        .finish();
        // chip（panel `.chip`）：整行高胶囊；名字吃剩余宽、放不下裁切不溢出。
        let mut row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(8.)
            .with_child(checkbox)
            .with_main_axis_size(MainAxisSize::Min);
        if FORM_INNER_WIDTH > 46. {
            row.add_child(
                Clipped::new(
                    ConstrainedBox::new(
                        Text::new(display.clone(), font, 13.)
                            .with_color(theme.foreground().into_solid())
                            .soft_wrap(false)
                            .finish(),
                    )
                    .with_width(FORM_INNER_WIDTH - 46.)
                    .finish(),
                )
                .finish(),
            );
        } else {
            row.add_child(
                Text::new(display.clone(), font, 13.)
                    .with_color(theme.foreground().into_solid())
                    .finish(),
            );
        }
        let mut container = Container::new(row.finish())
            .with_padding_left(8.)
            .with_padding_right(8.)
            .with_padding_top(4.)
            .with_padding_bottom(4.);
        if on {
            container = container.with_background(internal_colors::fg_overlay_2(theme));
        } else if state.is_hovered() {
            container = container.with_background(internal_colors::fg_overlay_1(theme));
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
            || extra.map(|e| e.to_lowercase().contains(&needle)).unwrap_or(false)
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
        entries.push((group.display_name.clone(), working, RosterEntry::Group(group.clone())));
    }
    if !needle.is_empty() && entries.is_empty() {
        let msg = format!("没有匹配「{}」的角色或群", query.trim());
        column.add_child(empty_hint(msg, appearance));
    }
    entries.sort_by(|(name_a, work_a, _), (name_b, work_b, _)| {
        work_b
            .cmp(work_a)
            .then_with(|| name_a.cmp(name_b))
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
