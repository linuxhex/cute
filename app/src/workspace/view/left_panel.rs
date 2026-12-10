use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use panel_agent_group::contract::{
    color_for_identity, Group, Role, RoleColor, TaskBoard, TaskStatus,
};
use panel_core::ui::theme::color::internal_colors;
use panel_core::ui::Icon;
use panel_util::path::LineAndColumnArg;
use panelui::assets::asset_cache::AssetSource;
use panelui::elements::{
    resizable_state_handle, Align, Border, CacheOption, ChildAnchor, ChildView, Clipped,
    ClippedScrollStateHandle, ClippedScrollable, ConstrainedBox, Container, CornerRadius,
    CrossAxisAlignment, Dismiss, DragBarSide, Draggable, DraggableState, DropTarget, Element,
    Empty, Fill, Flex, ForceWidthBox, Hoverable, Image, MainAxisAlignment, MainAxisSize,
    MouseState, MouseStateHandle, OffsetPositioning, ParentAnchor, ParentElement,
    ParentOffsetBounds, Radius, Resizable, ResizableStateHandle, SavePosition, ScrollbarWidth,
    Shrinkable, Stack, Text,
};
use panelui::fonts::{Properties, Weight};
use panelui::platform::Cursor;
use panelui::ui_components::components::{Coords, UiComponent, UiComponentStyles};
use panelui::{
    AppContext, Entity, FocusContext, ModelHandle, SingletonEntity, TypedActionView, View,
    ViewContext, ViewHandle, WeakViewHandle,
};
use pathfinder_color::ColorU;
use pathfinder_geometry::vector::Vector2F;

use crate::appearance::Appearance;
use crate::code::buffer_location::LocalOrRemotePath;
#[cfg(feature = "local_fs")]
use crate::coding_panel_enablement_state::CodingPanelEnablementState;
use crate::editor::{EditorOptions, EditorView, TextOptions};
use crate::local_storage_types::{MAX_SIDEBAR_WIDTH_RATIO, MIN_SIDEBAR_WIDTH};
use crate::pane_group::pane::view::header::components::HEADER_EDGE_PADDING;
use crate::pane_group::pane::view::header::PANE_HEADER_HEIGHT;
use crate::pane_group::working_directories::WorkingDirectory;
use crate::pane_group::{PaneGroup, WorkingDirectoriesEvent, WorkingDirectoriesModel};
use crate::settings_view::keybindings::{KeybindingChangedEvent, KeybindingChangedNotifier};
use crate::terminal::resizable_data::{ModalType, ResizableData};
use crate::themes::theme::Fill as ThemeFill;
use crate::ui_components::buttons::{icon_button, icon_button_with_color};
use crate::ui_components::icon_with_status::brand_glyph_face;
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
use panelui::EntityId;

#[derive(Clone, Debug)]
pub enum LeftPanelAction {
    /// 切到名单视图（原 ProjectExplorer 动作位——键绑定/命令语义不变，落点改为名单）。
    ProjectExplorer,
    GlobalSearch {
        entry_focus: GlobalSearchEntryFocus,
    },
    /// 点击名单行（携带角色 id 或群 id）：切换持久选中态。
    RosterRowClicked(String),
    /// 双击名单行（携带角色 id 或群 id）：直接创建新会话 / 打开群消息。
    RosterRowDoubleClicked(String),
    /// ＋ 按钮：请求 Workspace 在指定位置弹出「新建角色 / 新建群」小菜单。
    ShowAddMenu(Vector2F),
    /// 右键名单行：请求 Workspace 弹出行菜单（删除群等）。
    ShowRowMenu {
        id: String,
        position: Vector2F,
    },
    /// ＋ 按钮：打开新建弹层。角色是独立实体（对齐 panel-bk `store.ts:544`），
    /// 建角色直接进表单，不需要先有一个 agent。
    OpenCreate,
    /// ＋ 菜单里点「新建角色 / 新建群」：直接切到对应表单。
    SwitchCreateKind(CreateKind),
    /// ＋ 菜单里点「为已有角色开工」：进「选已有角色」屏（列全部角色）。
    OpenRolePicker,
    /// 弹层里选中某角色 → 进入「为该角色选 agent」屏。
    SeatRoleWithAgent(String),
    /// 步骤「选 agent」：选中某个可驱动 agent，为该角色开会话并绑定认领键。
    PickAgentForCreate(String),
    /// 选角色屏的「← 新建一个角色」：进入建角色表单。
    SwitchToNewRoleForm,
    /// 「← 回到角色列表」回退到选角色屏。
    BackToPickRole,
    /// 取消（关闭弹层，不落盘）。
    CancelCreate,
    /// 提交：读表单字段 → 契约校验 → 写 `.md` 载体 → 刷新名单。
    SubmitCreate,
    /// 群加人：勾选/取消某个候选 agent。
    ToggleMember(String),
    /// 角色表单里「保存角色」：`Some(agent_key)` = 建完立刻在该 agent 下开会话。
    SaveNewRoleForAgent(String),
    /// 角色颜色 chip：按 `ROLE_COLORS` 下标定色（panel 随机默认 + 可点选改）。
    PickRoleColor(u8),
    /// magpie 路由组选择器：选某个路由组或"无"。
    PickMagpieRoute(Option<String>),
    /// 修改角色的自定义会话名称（左侧名单行显示的名称）。
    SetRoleSessionName {
        role_id: String,
        session_name: Option<String>,
    },
    /// 选中群行的删除钮：删 groups/*.md 载体并刷新名单。
    DeleteGroup(String),
    /// 拖拽名单行落到另一行的上/下半：以当前可见序为底插前/插后，切 manual 档落盘。
    RosterRowDropped {
        source_id: String,
        target_id: String,
        before: bool,
    },
    /// 行菜单「改名」：把该行（角色/群）的表单编辑器预填现值并打开弹层。
    OpenRename(String),
    /// 行菜单候选项：把某个活着的 agent 会话加进群（契约校验 + 原子重写载体）。
    AddGroupMember {
        group_id: String,
        agent_key: String,
    },
    /// 行菜单候选项：把某个成员从群里移出（同上；移空也合法，群是数据不是进程）。
    RemoveGroupMember {
        group_id: String,
        member_key: String,
    },
    /// 行菜单「钉住/取消钉住」：翻转该行 key 的钉住态并落盘（panel togglePin 等价）。
    TogglePin(String),
    /// 行菜单「删除角色」：删 roles/*.md 载体档并刷新名单。
    DeleteRole(String),
    /// 任务卡状态钮（U9）：走 dispatch_set_status 真写路径，成功失效缓存、失败 warn 可见。
    TaskStatusStep {
        task_id: String,
        next: TaskStatus,
    },
    /// 展开任务表单；标题必填，任务上下文可选。
    TaskQuickAdd,
    /// 「＋建任务」提交：dispatch_create 落盘（group 用当前选中群真 id）。
    SubmitTaskQuickAdd,
    /// U12：卡片点标题展开/收起详情（纯 UI 偏好不落盘，与折叠同口径）。
    TaskToggleDetail(String),
    /// U12：详情区「挡住某任务」——board.add_dependency 双向边 + 两档原子重写。
    TaskLinkBlock {
        blocker: String,
        blocked: String,
    },
    /// U12：解除一条依赖边（两面一起删）。
    TaskUnlinkBlock {
        blocker: String,
        blocked: String,
    },
    #[cfg(feature = "task_handoff")]
    ConfirmTaskOffer {
        proposal_id: uuid::Uuid,
        task: Box<panel_agent_group::tasks_file::dispatch::Snapshot>,
        target: crate::ai::agent::conversation::AIConversationId,
    },
    /// U5 提议闸：确认一条待确认交接——把剥标正文投递给同群在线目标会话。
    ConfirmHandoff {
        source_conversation_id: crate::ai::agent::conversation::AIConversationId,
        target_token: String,
    },
    /// bot 行行尾 ›：展开/收起「主聊天 + 消息摘要」。纯 UI 偏好不落盘（与折叠同口径）。
    ToggleBotExpand(String),
    /// 群聊发言：以当前选定的**在册成员**身份 append 一行到 `threads/<群主键>.jsonl`，
    /// 写完整档回读自证（读不回来即报错，不许「发送成功」）。
    SendGroupMessage {
        group_id: String,
    },
    /// 群聊发言身份在成员表里循环切换：消息作者必须是群成员，界面必须说清「是谁在说」，
    /// 不许拿用户身份冒充某个 agent。
    CycleGroupAuthor(String),
}

/// 弹层 overlay-view 的动作枚举：overlay 树内元素 dispatch 到这里，
/// overlay 的 handle_action 再转投回 LeftPanelView。
#[derive(Clone, Debug)]
pub enum LeftPanelOverlayAction {
    CancelCreate,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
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
    /// 右键名单行：请在指定位置弹出行菜单（群=改名/加成员/移成员/删除；角色=改名）。
    ShowRowMenu { id: String, position: Vector2F },
    /// 行内容变化（钉住翻转等）：请宿主按当前行重建已打开的行菜单。
    RefreshRowMenu,
    /// 选中 agent 后请求过滤页签：`Some(agent_key)` = 只显示该 agent 的会话，
    /// `None` = 取消过滤，显示所有会话。
    FilterTabsByAgent(Option<String>),
    /// 双击角色行：请求创建指定 agent 的新会话（agent_key 从 role.id 提取）。
    CreateSessionForAgent(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolPanelView {
    /// 名单视图（角色+群混排）——panel roster 复刻后的默认左栏形态。
    /// 目录树已彻底搬到右栏 Directory tab（布局指令：点击/收起按钮同侧）。
    Roster,
    GlobalSearch {
        entry_focus: GlobalSearchEntryFocus,
    },
}

/// Encapsulates the active view state to enforce that all mutations go through
/// `active_view_state::set`, which handles necessary side effects.
mod active_view_state {
    use panelui::ViewContext;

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
        // 让位闸：右栏已接管共享 FileTreeView（开着且停在 Directory tab）时不要抢它的激活位；
        // 右栏没挂载才反激活，避免后台刷新。句柄未接线按保守=让位处理。
        let right_mounts_tree = left_panel
            .right_panel_view
            .as_ref()
            .and_then(|rp| rp.upgrade(ctx))
            .map(|rp| rp.read(ctx, |rp, cx| rp.active_pane_group_mounts_directory(cx)))
            .unwrap_or(false);
        // OMJF-00000：恢复让位闸的调用。原写法调
        // `deactivate_file_tree_view_for_active_pane_group(ctx)`，该方法在本次合并后
        // 已不存在（合并前 gui_drive 层整体丢失，无人发现生产码也缺了这个入口）；
        // 实际可用的是按 pane group 取句柄的 `deactivate_file_tree_view_for_pane_group`。
        if !right_mounts_tree {
            if let Some(pg) = left_panel
                .active_pane_group
                .as_ref()
                .and_then(|pg| pg.upgrade(ctx))
            {
                let pg_id = pg.id();
                left_panel.deactivate_file_tree_view_for_pane_group(pg_id, ctx);
            }
        }
        left_panel.active_view.0 = new_view;
        left_panel.update_button_active_states();
        ctx.notify();
    }
}

#[derive(Clone)]
pub struct ToolbeltButtonConfig {
    pub icon: panel_core::ui::Icon,
    /// Optional icon to use when the given toolbelt option is in an active state.
    pub active_icon: Option<panel_core::ui::Icon>,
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
    /// headless 驱动探测用（gui_drive S5：验证目录按钮已移出工具排），无业务消费方。
    #[doc(hidden)]
    pub toolbelt_buttons: Vec<ToolbeltButtonConfig>,
    active_pane_group: Option<WeakViewHandle<PaneGroup>>,
    /// 右栏句柄（workspace 构造期接线）：让位闸判「右栏是否接管共享目录树」。
    right_panel_view: Option<WeakViewHandle<super::right_panel::RightPanelView>>,
    #[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
    working_directories_model: ModelHandle<WorkingDirectoriesModel>,
    is_agent_management_view_open: bool,
    panel_position: super::PanelPosition,
    roster_add_button_mouse_state: MouseStateHandle,
    /// 当前过滤词，随输入实时刷新；`render(&self)` 只读故用 RefCell 内部可变。
    roster_query: RefCell<String>,
    /// 名单纵向滚动状态（panel `.ob-list{overflow-y:auto}` 的等价式）。
    roster_scroll_state: ClippedScrollStateHandle,
    /// 当前选中条目（角色 id 或群 id）；点击行切换，跨帧持久（区别于 hover）。
    selected_roster_id: RefCell<Option<String>>,
    /// 拖拽排序状态：共享给每行的 Draggable（一次只有一个拖源）。
    roster_drag_state: DraggableState,
    /// 手动序（panel ORDER_KEY 等价）：键 = 角色/群 id；`None` = 文件未读。
    roster_order: RefCell<Option<Vec<String>>>,
    /// 钉住行（panel PIN_KEY 等价）：键 = 角色/群 id，两档排序都恒最前。
    roster_pins: RefCell<Vec<String>>,
    /// 本次渲染的可见序快照（过滤后）：drop 落点以「用户看到的序」为底，
    /// 对齐 panel SidebarLists onRowDrop 的 `items.slice().sort(autoCmp)`。
    roster_visible_keys: RefCell<Vec<String>>,
    /// 名单缓存：避免每帧全量读盘。`None` = 未加载或已失效，渲染时命中则复用、
    /// 未命中才 `load_roster` 并回填；文件变更/增删后由 `invalidate_roster_cache` 置空。
    roster_cache: RefCell<Option<RosterCache>>,
    /// 选中群的任务板快照（U6 载体）：与 roster_cache 同指纹节奏重读；
    /// `tasks_dir` mtime 变化即整表重读（依赖边双向补齐在载体层）。
    tasks_cache: RefCell<Option<TasksCache>>,
    /// 未读计数（key = 行 id）：见 [`RosterUnread`]。渲染期同步刷新，不依赖 roster 文件缓存。
    roster_unread: RefCell<RosterUnread>,
    /// 测试面注入的未读数（headless 无 paint、采样恒 0 时的显式来源）；渲染期并入。
    probe_unread_override: RefCell<RosterUnread>,
    /// 上次渲染的虚拟组头计数（未读总数, 等待数）：驱动断言用。
    roster_head_counts: RefCell<(usize, usize)>,
    /// headless 驱动开关：`probe_seed_activity` 盖过戳后置真，渲染期直算对账腿生效。
    probe_force_activity_chain: Cell<bool>,
    /// 各面板「上轮可见时刻」（terminal view id → 最后 paint 时间）：逐帧采样
    /// `Block::last_painted_at` 的基线。headless 驱动无真实 paint → 恒 None → 计数诚实为 0。
    panel_seen_at: RefCell<HashMap<EntityId, chrono::DateTime<chrono::Local>>>,
    #[cfg(feature = "local_fs")]
    close_button_mouse_state: MouseStateHandle,
    /// ＋ 新建弹层当前形态（panel AddSeatDialog/CreateGroupForm 的等价式）。
    create_form: RefCell<Option<CreateKind>>,
    /// 新建角色的两步流程步骤（仅 Role 分支消费；群表单为 None）。
    create_step: RefCell<Option<CreateStep>>,
    /// 步骤「选 agent」里选中的 agent（`to_serialized_name`），供开会话/认领键用。
    selected_agent: RefCell<Option<String>>,
    /// 「开工」流程里已选定的角色 id（`Role.id`，uuid）；`PickAgentForCreate` 消费它。
    /// 主键与 agent 无关，故这里存 id 而不是 `{agent}::{role}` 复合键。
    seat_role: RefCell<Option<String>>,
    /// 表单字段编辑器：首次打开对应形态时惰性建（`render(&self)` 只读，故用 RefCell 内部可变）。
    role_name_editor: RefCell<Option<ViewHandle<EditorView>>>,
    role_desc_editor: RefCell<Option<ViewHandle<EditorView>>>,
    role_persona_editor: RefCell<Option<ViewHandle<EditorView>>>,
    role_model_editor: RefCell<Option<ViewHandle<EditorView>>>,
    group_name_editor: RefCell<Option<ViewHandle<EditorView>>>,
    group_cwd_editor: RefCell<Option<ViewHandle<EditorView>>>,
    /// 群加人：可选 agent 的勾选集合（键为 `to_serialized_name`）。
    member_checked: RefCell<HashSet<String>>,
    /// 新建角色的颜色选择（panel rColor：默认随机、可点选改）。`None` = 尚未随机定色。
    role_color: RefCell<Option<RoleColor>>,
    /// 新建角色的 magpie 路由组选择（可选）。
    role_magpie_route: RefCell<Option<String>>,
    /// 弹层底部动作按钮句柄（打开弹层时建，避免在只读 render 里建视图）。
    cancel_button: RefCell<Option<ViewHandle<ActionButton>>>,
    save_button: RefCell<Option<ViewHandle<ActionButton>>>,
    /// ＋ 新建弹层的「宿主请求」：面板自身宽度容不下 520px 卡片，故把整窗遮罩的渲染
    /// 责任交给 Workspace 根 Stack（存量全窗模态同款，见 view.rs 的 rewind_confirmation_dialog）。
    /// 这里只存一条请求 + 本面板 id；Workspace 收到后按 id 回读本面板构造 overlay-view，
    /// 收起时同样按 id 卸载。
    create_overlay: RefCell<Option<EntityId>>,
    /// 行菜单「改名」预填的现值（None = 新建流程的空表单）。提交落盘后置回 None，
    /// 避免下一次 ＋ 新建被上一次改名的值污染。
    rename_prefill: RefCell<Option<String>>,
    /// 改名模式的目标行 id（角色 id 或群 id）；Some 时提交走改名分支而非新建。
    rename_target: RefCell<Option<String>>,
    /// U9「＋建任务」表单的标题输入（懒建，提交后清空）。
    task_title_editor: RefCell<Option<ViewHandle<EditorView>>>,
    task_detail_editor: RefCell<Option<ViewHandle<EditorView>>>,
    /// U12：展开详情的任务 id 集合（纯 UI 偏好不落盘，与折叠同口径）。
    task_expanded: RefCell<HashSet<String>>,
    /// 展开的 bot 行 id 集合（截图口径：bot 行可展开出「主聊天」+ 消息摘要行）。
    /// 与 `task_expanded` 同档——纯 UI 偏好，重启不回灌。
    expanded_bots: RefCell<HashSet<String>>,
    /// 群聊输入框（懒建；`render(&self)` 只读，建视图必须走动作路径）。
    group_message_editor: RefCell<Option<ViewHandle<EditorView>>>,
    /// 群聊发言身份（成员键）；`None` = 取该群成员表首个在册成员。
    group_author: RefCell<Option<String>>,
    /// P3 同名群组的「二次确认」令牌：记住刚被拒的名字，同一次弹层里再点一次才放行。
    /// 既不静默覆盖，也不落盘（关掉弹层/换名即失效）。
    group_name_ack: RefCell<Option<String>>,
    /// 群消息线程快照（`threads/<群主键>.jsonl`）：目录指纹未变则复用，避免每帧读盘。
    threads_cache: RefCell<Option<ThreadsCache>>,
    /// 最近一次**用户可见**提示（toast 文案的镜像）。加它的理由不是「给测试用」：
    /// 建群被拒这类结论必须有个可核对的单点，而不是只散在 log 里（发布形态不写日志）。
    last_notice: RefCell<Option<String>>,
}

/// ＋ 新建弹层的两种形态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CreateKind {
    Role,
    Group,
}

/// 新建/开工弹层的分屏（角色是独立实体，座位只在「开工」这一步临时选 agent）。
/// 群表单不用状态机（单页），故仅 Role 分支消费本枚举。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CreateStep {
    /// 截图口径的 bot 二级屏（＋ 菜单收敛成「新建 bot」/「新建群组」两项后，bot 的
    /// 两条路在这里分叉：新建一个 bot，还是给已有 bot 开一条会话）。
    PickBot,
    /// 选可驱动 agent（为某个已存在的角色开一条会话）。
    PickAgent,
    /// 选已有角色：列**全部**角色，不按 agent 过滤。
    PickRole,
    /// 新建角色表单（名字/描述/人设/颜色）。
    NewRoleForm,
}

/// 群消息线程快照：`群 id → 文件序消息`（追加序即时间序，`messages_file` 不再排序）。
/// `fingerprint` = threads 目录最新 mtime（秒）+ `.jsonl` 计数，口径同 [`TasksCache`]。
struct ThreadsCache {
    threads: HashMap<String, Vec<panel_agent_group::GroupMessage>>,
    /// 读档时被拒的线程（逐条原因）——坏行会让该线程**拒绝继续追加**，必须可见。
    errors: Vec<String>,
    fingerprint: (Option<i64>, usize),
}

/// 目录 `.jsonl` 的最新 mtime（秒）+ 文件数；空/不存在 → (None, 0)。
/// 与 [`latest_md_mtime`] 同口径，只是载体换成群消息档。
fn latest_jsonl_mtime(dir: &std::path::Path) -> (Option<i64>, usize) {
    let mut max: Option<i64> = None;
    let mut count = 0usize;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            count += 1;
            if let Ok(meta) = path.metadata() {
                if let Ok(m) = meta.modified() {
                    let secs = m
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    max = Some(max.map(|cur| cur.max(secs)).unwrap_or(secs));
                }
            }
        }
    }
    (max, count)
}

/// 一次名单加载的结果快照（含原始数据与用于失效判定的目录 mtime 指纹）。
struct RosterCache {
    roles: Vec<Role>,
    groups: Vec<Group>,
    /// 上次成功加载时的群目录读取错误（原因逐条）。load 出错时保留旧快照并记下
    /// 错误，供名单区把「坏档」如实展示——不静默退化成空列表。
    group_load_errors: Vec<String>,
    /// roles_dir/groups_dir 各自的最新 mtime（秒），用于低成本判定是否需要重读。
    fingerprint: ((Option<i64>, usize), (Option<i64>, usize)),
}

/// 任务板快照（U6）：整表 + 拒绝原因可见；`fingerprint` = tasks_dir mtime+计数。
struct TasksCache {
    board: TaskBoard,
    errors: Vec<String>,
    fingerprint: (Option<i64>, usize),
    /// 上次重读时的 `.md` 文件名集合（同秒建删的差集对账用）。
    names: RefCell<std::collections::BTreeSet<String>>,
}

/// 目录 `.md` 的最新 mtime（秒）+ 文件数；空/不存在 → (None, 0)。
/// roster 与任务板共用同一指纹口径（mtime 秒粒度撞车靠计数兜底）。
fn latest_md_mtime(dir: &std::path::Path) -> (Option<i64>, usize) {
    let mut max: Option<i64> = None;
    let mut count = 0usize;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            count += 1;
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
    (max, count)
}

/// 未读计数缓存（key = 行 id）：数据源 = 「会话最近一次有活动晚于该面板上轮可见时刻」。
/// headless 驱动没有真实 paint，`last_painted_at` 恒 `None`，此 map 即测试面注入点
/// （`probe_set_unread`）；真实 GUI 下由渲染期刷新。独立于 roster 文件缓存：
/// 名单文件不变时未读数也要逐帧更新。
type RosterUnread = HashMap<String, usize>;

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
        use panelui::keymap::macros::*;
        use panelui::keymap::FixedBinding;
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

        #[cfg(feature = "task_handoff")]
        {
            use crate::ai::blocklist::orchestration_events::{
                OrchestrationEventService, OrchestrationEventServiceEvent,
            };
            ctx.subscribe_to_model(
                &OrchestrationEventService::handle(ctx),
                |me, _, event, ctx| {
                    if matches!(event, OrchestrationEventServiceEvent::TaskOffersChanged) {
                        me.invalidate_roster_cache(ctx);
                    }
                },
            );
        }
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

        let mut view = Self {
            resizable_state_handle,
            active_view: active_view_state::new(active_view),
            toolbelt_buttons,
            active_pane_group: None,
            right_panel_view: None,
            working_directories_model,
            is_agent_management_view_open: false,
            panel_position: super::PanelPosition::Left,
            roster_add_button_mouse_state: Default::default(),
            roster_query: RefCell::new(String::new()),
            roster_scroll_state: ClippedScrollStateHandle::default(),
            selected_roster_id: RefCell::new(None),
            roster_drag_state: DraggableState::default(),
            roster_order: RefCell::new(load_roster_order()),
            roster_pins: RefCell::new(load_roster_pins()),
            roster_visible_keys: RefCell::new(Vec::new()),
            roster_cache: RefCell::new(None),
            tasks_cache: RefCell::new(None),
            roster_unread: RefCell::new(HashMap::new()),
            probe_unread_override: RefCell::new(HashMap::new()),
            roster_head_counts: RefCell::new((0, 0)),
            probe_force_activity_chain: Cell::new(false),
            panel_seen_at: RefCell::new(HashMap::new()),
            #[cfg(feature = "local_fs")]
            close_button_mouse_state: Default::default(),
            create_form: RefCell::new(None),
            create_step: RefCell::new(None),
            selected_agent: RefCell::new(None),
            seat_role: RefCell::new(None),
            role_name_editor: RefCell::new(None),
            role_desc_editor: RefCell::new(None),
            role_model_editor: RefCell::new(None),
            role_persona_editor: RefCell::new(None),
            group_name_editor: RefCell::new(None),
            group_cwd_editor: RefCell::new(None),
            member_checked: RefCell::new(HashSet::new()),
            role_color: RefCell::new(None),
            role_magpie_route: RefCell::new(None),
            cancel_button: RefCell::new(None),
            save_button: RefCell::new(None),
            create_overlay: RefCell::new(None),
            rename_prefill: RefCell::new(None),
            rename_target: RefCell::new(None),
            task_title_editor: RefCell::new(None),
            task_detail_editor: RefCell::new(None),
            task_expanded: RefCell::new(HashSet::new()),
            expanded_bots: RefCell::new(HashSet::new()),
            group_message_editor: RefCell::new(None),
            group_author: RefCell::new(None),
            group_name_ack: RefCell::new(None),
            threads_cache: RefCell::new(None),
            last_notice: RefCell::new(None),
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
    pub fn build_create_overlay(
        &self,
        appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let card = self.render_create_form(appearance, app);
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

    /// headless 驱动（U22b）：当前面板方位（chip 驱动判定的回读面）。
    #[doc(hidden)]
    pub fn panel_position_for_probe(&self) -> super::PanelPosition {
        self.panel_position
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
        pane_group_id: panelui::EntityId,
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
        pane_group_id: panelui::EntityId,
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

    /// 当前 pane group 的左栏是否展开（右栏工具排按钮定向用）。
    pub(crate) fn is_left_panel_open(&self, app: &AppContext) -> bool {
        self.active_pane_group
            .as_ref()
            .and_then(|pane_group| pane_group.upgrade(app))
            .map(|pane_group| pane_group.as_ref(app).left_panel_open)
            .unwrap_or(false)
    }

    /// 注入右栏句柄（workspace 构造期一次性接线）：共享目录树让位闸用。
    pub(crate) fn set_right_panel_view(
        &mut self,
        right_panel: &ViewHandle<super::right_panel::RightPanelView>,
    ) {
        self.right_panel_view = Some(right_panel.downgrade());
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

        // 目录树已彻底搬到右栏 Directory tab：左栏不再喂数据/挂载共享 FileTreeView，
        // 激活位转移由 workspace 侧收敛点处理（deactivate 闸仍保留）。

        ctx.notify();
    }

    pub(crate) fn update_coding_panel_enablement(
        &mut self,
        enablement: CodingPanelEnablementState,
        ctx: &mut ViewContext<Self>,
    ) {
        // OMJF-00000：删除原 `#[cfg(local_fs)] { active_file_tree_view(..) →
        // set_enablement_state }` 段。目录树已归右栏（ad8102788），左栏不再持有它，
        // 且 `active_file_tree_view` 在合并后已不存在；该传播改由
        // `RightPanelView::update_coding_panel_enablement` 承担（见 workspace/view.rs
        // 两处 right_panel_view.update 调用）。这里只剩全局搜索视图的 enablement。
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
    fn load_roster(app: &AppContext) -> (Vec<Role>, Vec<Group>, Vec<String>) {
        let _ = app;
        let roles = crate::ai::agent_group::roles_dir();
        let groups = crate::ai::agent_group::groups_dir();
        let roles_outcome = panel_agent_group::roles_file::load_roles_dir(&roles);
        for error in &roles_outcome.errors {
            log::warn!("角色文件未加载 {}：{}", error.path.display(), error.reason);
        }
        if !roles_outcome.errors.is_empty() {
            log::warn!("角色名单：{}", roles_outcome.summary());
        }
        let groups_outcome = panel_agent_group::groups_file::load_groups_dir(&groups);
        for error in &groups_outcome.errors {
            log::warn!("群文件未加载 {}：{}", error.path.display(), error.reason);
        }
        if !groups_outcome.errors.is_empty() {
            log::warn!("群名单：{}", groups_outcome.summary());
        }
        // 三态语义：读失败 ≠ 没有群。错误如实上抛，旧快照由 roster_cached 保留。
        let group_errors: Vec<String> = groups_outcome
            .errors
            .iter()
            .map(|e| format!("{}：{}", e.path.display(), e.reason))
            .collect();
        (roles_outcome.roles, groups_outcome.groups, group_errors)
    }

    /// 使名单缓存失效（新建/编辑角色或群落盘后调用），下次渲染强制重读。
    pub fn invalidate_roster_cache(&mut self, ctx: &mut ViewContext<Self>) {
        *self.roster_cache.borrow_mut() = None;
        // 任务展开依赖名单验证选中群（selected_group_id），同批失效避免陈旧快照配对。
        *self.tasks_cache.borrow_mut() = None;
        ctx.notify();
    }

    /// U12 复查修正：边变更只动既有档的内容——mtime 秒级粒度 + 文件数不变时，
    /// `tasks_cached` 的 (fp, names) 指纹复原、缓存不会自己失效（同秒连点即 stale）。
    /// roster 不受影响，只清任务板；与状态钮路径同口径的显式失效。
    pub fn invalidate_tasks_cache(&mut self, ctx: &mut ViewContext<Self>) {
        *self.tasks_cache.borrow_mut() = None;
        ctx.notify();
    }

    /// headless 驱动探测：当前手动序（`None` = 无档）。
    #[doc(hidden)]
    pub fn probe_roster_order(&self) -> Option<Vec<String>> {
        self.roster_order.borrow().clone()
    }

    /// 钉住态（钉住表, 该行是否已钉）：行菜单文案与驱动断言共用。
    pub fn pin_state(&self, key: &str) -> (Vec<String>, bool) {
        let pins = self.roster_pins.borrow().clone();
        let is_pinned = pins.iter().any(|k| k == key);
        (pins, is_pinned)
    }

    /// headless 驱动探测：上次渲染的可见序快照。
    #[doc(hidden)]
    pub fn probe_roster_visible_keys(&self) -> Vec<String> {
        self.roster_visible_keys.borrow().clone()
    }

    /// headless 驱动探测：直接设搜索词（渲染期过滤的唯一消费点），让名单只剩目标行。
    /// U20 后顶栏不再挂搜索输入视图，但渲染期过滤链仍是唯一真源，probe 保留。
    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn set_roster_query_for_probe(
        &mut self,
        query: &str,
        ctx: &mut panelui::ViewContext<Self>,
    ) {
        *self.roster_query.borrow_mut() = query.to_string();
        // 不 notify 则窗口无失效标记，build_scene 的 iter==1 兜底帧用的还是旧 render。
        self.invalidate_roster_cache(ctx);
    }

    /// headless 驱动探测：注入未读计数（headless 无真实 paint，走不了渲染期采样）。
    /// 注入值记在 `probe_unread_override`，渲染期采样会并入它（不覆盖），
    /// 这样「注入 → render → 角标在」与真实 GUI 的显示链是同一条。
    #[doc(hidden)]
    pub fn probe_set_unread(&mut self, id: &str, count: usize) {
        if count == 0 {
            self.probe_unread_override.borrow_mut().remove(id);
        } else {
            self.probe_unread_override
                .borrow_mut()
                .insert(id.to_string(), count);
        }
    }

    /// headless 驱动探测：某行当前未读计数。
    #[doc(hidden)]
    pub fn probe_unread(&self, id: &str) -> usize {
        self.roster_unread.borrow().get(id).copied().unwrap_or(0)
    }

    /// headless 驱动探测：名单持久选中行 id（行点击链真值）。
    #[doc(hidden)]
    pub fn probe_selected_roster_id(&self) -> Option<String> {
        self.selected_roster_id.borrow().clone()
    }

    /// headless 驱动探测：新建弹层是否打开（＋菜单→建群表单链对账）。
    #[doc(hidden)]
    pub fn probe_create_overlay_open(&self) -> bool {
        self.create_overlay.borrow().is_some() || self.create_form.borrow().is_some()
    }

    /// headless 驱动强制采样：无真实 paint 时把 `panel_seen_at` 基线回拨并盖一个
    /// 「本轮 paint」戳，让 `refresh_unread` 的未读采样走真实分支（活动>基线→计数、
    /// 可见→清零推进基线）。count==0 即抹掉注入值并把基线推过活动时间。
    /// 仅 `probe_force_activity_chain` 为真时生效；真实 GUI 渲染不经过这里。
    #[doc(hidden)]
    pub fn probe_seed_activity(
        &mut self,
        app: &mut AppContext,
        terminal_view_id: EntityId,
        activity_offset_secs: i64,
        count: usize,
    ) -> Option<usize> {
        use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
        let model = CLIAgentSessionsModel::as_ref(app);
        let (agent_key, session_id) = model
            .all_sessions_with_ids()
            .find(|(id, _)| *id == terminal_view_id)
            .map(|(_, s)| {
                (
                    s.agent.to_serialized_name(),
                    s.session_context.session_id.clone(),
                )
            })?;
        // 借模型 Arc 直接盖戳（与渲染期采样同一对象）：panel_terminal_model 按 id
        // 全窗口扫描，不依赖驱动传入的 window_id。
        let model_arc = Self::panel_terminal_model(app, terminal_view_id)?;
        self.probe_force_activity_chain.set(true);
        {
            let mut guard = model_arc.lock();
            let block = guard.block_list_mut().active_block_mut();
            // 活动 = 末块 completed_ts 现在时；paint = 末块 last_painted_at 回拨到活动之前
            // （采样语义「面板本轮刚画过」由 panel_seen_at 基线单独表达）。
            block.override_completed_ts(chrono::Local::now());
            block.update_last_painted_at(
                chrono::Local::now() - chrono::Duration::seconds(activity_offset_secs),
            );
        }
        if count > 0 {
            // 基线回拨到「活动之前」→ 采样判为未读。
            self.panel_seen_at.borrow_mut().insert(
                terminal_view_id,
                chrono::Local::now() - chrono::Duration::seconds(activity_offset_secs + 1),
            );
        } else {
            // 清零腿：注入值摘掉后，基线推到「活动之后」→ 采样不再计数。
            self.probe_unread_override.borrow_mut().remove(&agent_key);
            if let Some(sid) = &session_id {
                self.probe_unread_override
                    .borrow_mut()
                    .remove(&format!("{agent_key}::{sid}"));
            }
            self.panel_seen_at
                .borrow_mut()
                .insert(terminal_view_id, chrono::Local::now());
        }
        Some(count)
    }

    /// headless 驱动探测：上次渲染的虚拟组头计数（未读总数, 等待数）。
    #[doc(hidden)]
    pub fn probe_roster_head(&self) -> (usize, usize) {
        *self.roster_head_counts.borrow()
    }

    /// 渲染期未读刷新（panel `unreadOf` 的等价式）：某行名下会话「最近一次有活动」晚于
    /// 该面板上轮可见时刻 → 计 1 条未读。数据源全部现成：活动 = 末块 `completed_ts`
    /// （agent 每轮输出完成即盖戳），可见 = `Block::last_painted_at`（仅真实绘制时更新）。
    /// headless 驱动没有 paint → `last_painted_at` 恒 None → 不计数、不伪造；
    /// 测试面走 `probe_set_unread`。采样写的是 RefCell（内部可变性），故 `&self` 可调。
    fn refresh_unread(&self, app: &AppContext) {
        use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
        let model = CLIAgentSessionsModel::as_ref(app);
        // 面板 → 行 key 集合（agent 键 + `{agent}::{session_id}`；角色行按 ::后缀认领）。
        let mut keys_by_panel: HashMap<EntityId, Vec<String>> = HashMap::new();
        for (terminal_view_id, session) in model.all_sessions_with_ids() {
            let agent_key = session.agent.to_serialized_name();
            let keys = keys_by_panel.entry(terminal_view_id).or_default();
            if !keys.contains(&agent_key) {
                keys.push(agent_key.clone());
            }
            if let Some(sid) = &session.session_context.session_id {
                let full = format!("{agent_key}::{sid}");
                if !keys.contains(&full) {
                    keys.push(full);
                }
            }
        }
        let mut unread: RosterUnread = HashMap::new();
        {
            let mut seen = self.panel_seen_at.borrow_mut();
            for (terminal_view_id, keys) in keys_by_panel {
                let last_paint = Self::panel_last_painted(app, terminal_view_id);
                let baseline = seen.get(&terminal_view_id).copied().unwrap_or_else(|| {
                    use chrono::TimeZone;
                    chrono::Local.timestamp(0, 0)
                });
                if let Some(paint) = last_paint {
                    seen.insert(terminal_view_id, paint);
                }
                // 面板可见时即视为已读清零（panel SEEN_KEY 语义）：不再计数，基线推进。
                let Some(_visible) = last_paint else { continue };
                let activity = Self::panel_terminal_model(app, terminal_view_id)
                    .and_then(|m| Self::session_last_activity(&m));
                if let Some(activity) = activity {
                    if activity > baseline {
                        for key in keys {
                            *unread.entry(key).or_insert(0) += 1;
                        }
                    }
                }
            }
        }
        // 测试面注入值并入（真实 GUI 下 override 恒空，不影响采样结果）。
        for (key, count) in self.probe_unread_override.borrow().iter() {
            *unread.entry(key.clone()).or_insert(0) += count;
        }
        *self.roster_unread.borrow_mut() = unread;
    }

    /// 面板终端模型句柄。
    fn panel_terminal_model(
        app: &AppContext,
        terminal_view_id: EntityId,
    ) -> Option<std::sync::Arc<parking_lot::FairMutex<crate::terminal::TerminalModel>>> {
        for window_id in app.window_ids() {
            if let Some(handle) =
                app.view_with_id::<crate::terminal::TerminalView>(window_id, terminal_view_id)
            {
                return Some(handle.read(app, |view, _| view.model.clone()));
            }
        }
        None
    }

    /// 会话最近活动时间：其终端模型末块的输出完成时刻（agent 每轮输出收尾盖戳）。
    fn session_last_activity(
        model: &std::sync::Arc<parking_lot::FairMutex<crate::terminal::TerminalModel>>,
    ) -> Option<chrono::DateTime<chrono::Local>> {
        let guard = model.lock();
        let completed = guard.block_list().active_block().completed_ts()?;
        Some(*completed)
    }

    /// 面板最后可见时刻：取该终端当前活跃块的 `last_painted_at`。
    fn panel_last_painted(
        app: &AppContext,
        terminal_view_id: EntityId,
    ) -> Option<chrono::DateTime<chrono::Local>> {
        for window_id in app.window_ids() {
            if let Some(handle) =
                app.view_with_id::<crate::terminal::TerminalView>(window_id, terminal_view_id)
            {
                return handle.read(app, |view, _| {
                    view.model
                        .lock()
                        .block_list()
                        .active_block()
                        .last_painted_at()
                });
            }
        }
        None
    }

    /// 目录指纹：取 roles_dir/groups_dir 下 `.md` 的最新 mtime（秒）+ 文件数。
    /// 空/不存在 → (None, 0)。用 stat 而非全量解析低成本判定是否需要重读，修每帧读盘；
    /// 计数并入指纹，否则同一秒内新建的文件不会触发重读（mtime 秒粒度撞车）。
    /// **只计不删**：删档会让 mtime 不变、计数差为负被 `max(0)` 抹平——「建了又删」
    /// 的秒窗口内指纹复原，缓存拿旧板（驱动实测坑，S15b 首跑复现）。
    fn roster_fingerprint() -> ((Option<i64>, usize), (Option<i64>, usize)) {
        (
            latest_md_mtime(&crate::ai::agent_group::roles_dir()),
            latest_md_mtime(&crate::ai::agent_group::groups_dir()),
        )
    }

    /// 带缓存的任务板读取（U6 载体）：tasks_dir 指纹未变则复用快照。
    /// 拒绝原因逐条保留可见（R-3），坏档不把整表塌成空。
    fn tasks_cached(&self) -> (TaskBoard, Vec<String>) {
        self.tasks_cached_fresh(false)
    }

    /// U12 复查补强：`fresh=true` 即「本轮判定必须重读载体」——同秒内容级变更
    /// （建边只动既有档，mtime 秒粒度 + 文件数复原）靠显式失效口兜住。
    fn tasks_cached_fresh(&self, fresh: bool) -> (TaskBoard, Vec<String>) {
        let dir = crate::ai::agent_group::tasks_dir();
        let fp = latest_md_mtime(&dir);
        let names: std::collections::BTreeSet<String> = std::fs::read_dir(&dir)
            .into_iter()
            .flat_map(|rd| rd.filter_map(|e| e.ok()))
            .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        // 同秒「建了又删」时 (mtime, count) 会复原，名字差集是唯一的动过痕迹；
        // 每次重读都刷新快照，subset 对账才有效（驱动 S15b 实测形状）。
        let fresh = fresh
            || match self.tasks_cache.borrow().as_ref() {
                Some(cache) if cache.fingerprint == fp => {
                    let prev = cache.names.borrow().clone();
                    !prev.is_subset(&names) || !names.is_subset(&prev)
                }
                _ => true,
            };
        if !fresh {
            let cache = self.tasks_cache.borrow();
            let cache = cache.as_ref().expect("fresh=false 必有缓存");
            return (cache.board.clone(), cache.errors.clone());
        }
        let outcome = panel_agent_group::tasks_file::load_tasks_dir(&dir);
        for error in &outcome.errors {
            let path = error.path.display().to_string();
            log::warn!(
                "任务文件未加载 {}：{}",
                if error.path.as_os_str().is_empty() {
                    "整表"
                } else {
                    &path
                },
                error.reason
            );
        }
        let errors = outcome
            .errors
            .iter()
            .map(|e| e.reason.clone())
            .collect::<Vec<_>>();
        let board = if errors.is_empty() {
            outcome.board
        } else {
            // 有拒绝时保留旧表 + 附新读到的好档（与群档同口径：坏档 ≠ 空列表）。
            let mut merged = self
                .tasks_cache
                .borrow()
                .as_ref()
                .map(|c| c.board.clone())
                .unwrap_or_default();
            for task in outcome.board.tasks.values() {
                merged.insert(task.clone());
            }
            merged
        };
        *self.tasks_cache.borrow_mut() = Some(TasksCache {
            board: board.clone(),
            errors: errors.clone(),
            fingerprint: fp,
            names: RefCell::new(names),
        });
        (board, errors)
    }

    /// 带缓存的群消息线程读取：`threads_dir` 指纹未变则复用快照。
    /// 读的是**载体**（`messages_file::load_thread`），不是内存态——「群里发过什么」的
    /// 真相只有 jsonl 文件，UI 每帧从它派生，才不会出现「界面上有、磁盘上没有」。
    fn threads_cached(
        &self,
    ) -> (
        HashMap<String, Vec<panel_agent_group::GroupMessage>>,
        Vec<String>,
    ) {
        let dir = crate::ai::agent_group::threads_dir();
        let fp = latest_jsonl_mtime(&dir);
        let reuse = self
            .threads_cache
            .borrow()
            .as_ref()
            .is_some_and(|c| c.fingerprint == fp);
        if reuse {
            let cache = self.threads_cache.borrow();
            let cache = cache.as_ref().expect("reuse=true 必有缓存");
            return (cache.threads.clone(), cache.errors.clone());
        }
        let groups: Vec<Group> = self
            .roster_cache
            .borrow()
            .as_ref()
            .map(|c| c.groups.clone())
            .unwrap_or_default();
        let mut threads: HashMap<String, Vec<panel_agent_group::GroupMessage>> = HashMap::new();
        let mut errors: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for group in &groups {
            if !seen.insert(group.id.as_str().to_string()) {
                continue;
            }
            let outcome = panel_agent_group::messages_file::load_thread(&dir, group);
            for error in &outcome.errors {
                errors.push(format!(
                    "{}：第 {} 行 {}",
                    error.path.display(),
                    error.line,
                    error.reason
                ));
            }
            threads.insert(group.id.as_str().to_string(), outcome.messages);
        }
        *self.threads_cache.borrow_mut() = Some(ThreadsCache {
            threads: threads.clone(),
            errors: errors.clone(),
            fingerprint: fp,
        });
        (threads, errors)
    }

    /// 写盘后强制重读线程快照（同秒追加时 mtime 秒粒度可能不变，故直接置空）。
    fn invalidate_threads_cache(&self) {
        *self.threads_cache.borrow_mut() = None;
    }

    /// bot 的「需要你」计数——**只统计本仓真实实体**：
    /// 该 bot 在册的群里、状态 `Pending` 且前置已清、且（未指派 或 指派给这个 bot）的任务，
    /// 就是「等这个 bot 接单」的条数（口径同 `render_group_tasks` 的派工卡判据）。
    /// 没有对应任务就是 0，不摆假数字。
    fn bot_needs_you(
        &self,
        roles: &[Role],
        groups: &[Group],
        board: &TaskBoard,
    ) -> HashMap<String, usize> {
        let mut out: HashMap<String, usize> = HashMap::new();
        for role in roles {
            let mut hits: HashSet<String> = HashSet::new();
            for group in groups {
                if !group_has_role(group, &role.name) {
                    continue;
                }
                for task in board.tasks_in_group(group.thread_id()) {
                    if !matches!(task.status, TaskStatus::Pending) {
                        continue;
                    }
                    if !board.prerequisites_complete(&task.id) {
                        continue;
                    }
                    match task.assignee.as_ref() {
                        None => {
                            hits.insert(task.id.as_str().to_string());
                        }
                        Some(agent) => {
                            if role_owns_member(role.name.as_str(), agent.as_str()) {
                                hits.insert(task.id.as_str().to_string());
                            }
                        }
                    }
                }
            }
            out.insert(role.id.as_str().to_string(), hits.len());
        }
        out
    }

    /// bot 的「主聊天」相对时间来源：该 bot 认领到的会话里**最后一次真实活动时间**
    /// （`Block::completed_ts`，与未读采样同一个时间源）。没有任何真实时间戳的 bot
    /// 不进表——渲染侧据此**不画**时间列，而不是画一个假的「刚刚」。
    fn bot_last_active(&self, app: &AppContext, roles: &[Role]) -> HashMap<String, i64> {
        use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
        let model = CLIAgentSessionsModel::as_ref(app);
        let mut out: HashMap<String, i64> = HashMap::new();
        for (terminal_view_id, session) in model.all_sessions_with_ids() {
            let Some(activity) = Self::panel_terminal_model(app, terminal_view_id)
                .and_then(|m| Self::session_last_activity(&m))
            else {
                continue;
            };
            let millis = activity.timestamp_millis();
            let agent_key = session.agent.to_serialized_name();
            for role in roles {
                let suffix = role_session_key(&role.name);
                if agent_key.ends_with(suffix.as_str())
                    || session_belongs_to_role(&session, &suffix)
                {
                    let entry = out.entry(role.id.as_str().to_string()).or_insert(0);
                    if millis > *entry {
                        *entry = millis;
                    }
                }
            }
        }
        out
    }

    /// 选中群的展开态：`Some(group_id)` 且该群在名单里 → 渲染其任务板。
    /// 折叠是纯 UI 偏好不落盘（真相只有文件载体，避免第二处状态）。
    fn selected_group_id(&self) -> Option<String> {
        let selected = self.selected_roster_id.borrow().clone()?;
        let cache = self.roster_cache.borrow();
        let is_group = cache
            .as_ref()
            .is_some_and(|c| c.groups.iter().any(|g| g.id.as_str() == selected));
        drop(cache);
        is_group.then_some(selected)
    }

    /// headless 驱动探测：选中群展开任务板的渲染真值（可见任务 id / 拒绝原因数）。
    /// 未选中群 = `None`（折叠不渲染，与 render 分支同判据）。
    #[doc(hidden)]
    pub fn probe_group_tasks(&self) -> Option<(Vec<String>, usize)> {
        let group_id = self.selected_group_id()?;
        let (board, errors) = self.tasks_cached();
        let ids = board
            .tasks_in_group(&panel_agent_group::GroupId::from_raw(&group_id))
            .into_iter()
            .map(|t| t.id.as_str().to_owned())
            .collect();
        Some((ids, errors.len()))
    }

    /// 「＋建任务」输入框是否已懒建（U9 驱动断言）。
    pub fn probe_task_form_open(&self) -> bool {
        self.task_title_editor.borrow().is_some()
    }

    #[cfg(feature = "gui_drive")]
    pub fn probe_fill_task_form(&self, title: &str, detail: &str, ctx: &mut ViewContext<Self>) {
        self.prefill_editor(&self.task_title_editor, title, ctx);
        self.prefill_editor(&self.task_detail_editor, detail, ctx);
    }

    /// U12 驱动：某任务详情是否处于展开态。
    pub fn probe_task_expanded(&self, task_id: &str) -> bool {
        self.task_expanded.borrow().contains(task_id)
    }

    /// headless 驱动（U24/U25）：任务卡按钮 hit-test——对 `render_group_tasks` 新建元素树按
    /// 「标题行 + 展开钮字面」配对判命中，再按 `{标题}\n{步进词}` 占位行定位步进钮所在层
    /// 取矩形。构造期无 layout → 矩形 None（环境事实；Hoverable builder 闭包不重跑、钮字面
    /// 不进文本通道，U24 实测坐实）；未命中 → (false, None)。
    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn probe_task_button_rect(
        &self,
        group_id: &str,
        task_title: &str,
        button_text: &str,
        ctx: &panelui::AppContext,
    ) -> ButtonProbeRect {
        let (board, errors) = self.tasks_cached_fresh(true);
        let appearance = Appearance::as_ref(ctx);
        let mut root = render_group_tasks(self, &board, &errors, group_id, appearance, None);
        if !detail_pair_hit(
            &root.debug_text_content().unwrap_or_default(),
            task_title,
            button_text,
        ) {
            return (false, None);
        }
        // 步进钮占位在展开钮之前：按「标题\n步进词」最浅元素即步进钮所在行层。
        let step_word = match board
            .tasks_in_group(&panel_agent_group::GroupId::from_raw(group_id))
            .iter()
            .find(|t| t.title == task_title)
            .map(|t| t.status)
        {
            Some(panel_agent_group::TaskStatus::Pending) => "推进",
            Some(panel_agent_group::TaskStatus::InProgress) => "完成",
            Some(panel_agent_group::TaskStatus::Completed) => "重开",
            _ => return (true, None),
        };
        let step_needle = format!("{task_title}\n{step_word}");
        if !visit_task_buttons(root.as_mut(), &step_needle) {
            return (true, None);
        }
        let rect = match (root.origin(), root.size()) {
            (Some(o), Some(s)) => Some((o.x(), o.y(), s.x(), s.y())),
            _ => None,
        };
        (true, rect)
    }

    /// U12 复查补强：展开区元素级断言——直接调**真实渲染函数体**（判读零复制，口径同
    /// U10 sidecar），返回任务板文本行里命中各标记的行数。载体强制重读
    /// （fresh=true）：同秒内容级边变更的 mtime 秒粒度指纹会复原，这里不靠缓存自愈。
    /// `task_title` 为锚点卡片标题；`blocker_title` 为入边行前缀核对；`detail_literal`
    /// 为详情正文全文字面量（均须与验收种子一致）。
    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn probe_task_card_lines(
        &self,
        group_id: &str,
        task_title: &str,
        blocker_title: &str,
        detail_literal: &str,
        app: &AppContext,
    ) -> TaskCardProbe {
        let (board, errors) = self.tasks_cached_fresh(true);
        let appearance = Appearance::as_ref(app);
        let root = render_group_tasks(self, &board, &errors, group_id, appearance, None);
        collect_task_card_lines(&root, task_title, blocker_title, detail_literal)
    }

    /// 带缓存的名单读取：目录指纹未变则复用快照，变了才 `load_roster` 回填。
    /// mood 仍按实时会话状态在 render 里逐行算，不缓存在此。
    /// 群目录读取出错时保留旧快照 + 记录错误（坏档可见，不空列表）。
    fn roster_cached(&self, app: &AppContext) -> (Vec<Role>, Vec<Group>, Vec<String>) {
        let fp = Self::roster_fingerprint();
        if let Some(cache) = self.roster_cache.borrow().as_ref() {
            if cache.fingerprint == fp {
                return (
                    cache.roles.clone(),
                    cache.groups.clone(),
                    cache.group_load_errors.clone(),
                );
            }
        }
        let (roles, fresh_groups, group_errors) = Self::load_roster(app);
        // 群目录读取有报错时保留旧群快照（坏档 ≠ 空列表），错误照常记录展示。
        let groups = if group_errors.is_empty() {
            fresh_groups
        } else {
            self.roster_cache
                .borrow()
                .as_ref()
                .map(|c| c.groups.clone())
                .unwrap_or(fresh_groups)
        };
        let snapshot = (roles.clone(), groups.clone(), group_errors.clone());
        *self.roster_cache.borrow_mut() = Some(RosterCache {
            roles,
            groups,
            group_load_errors: group_errors,
            fingerprint: fp,
        });
        snapshot
    }

    /// headless 驱动造数入口：确保缓存存在并回写一个测试群（同名旧群先剔除）。
    /// 仅供 gui_drive_probe 注入，验证「群行点击 → 绑定活跃会话」正向链。
    #[doc(hidden)]
    pub fn seed_group_for_probe(&mut self, group: Group) {
        let mut slot = self.roster_cache.borrow_mut();
        let cache = slot.get_or_insert_with(|| RosterCache {
            roles: Vec::new(),
            groups: Vec::new(),
            group_load_errors: Vec::new(),
            fingerprint: ((None, 0), (None, 0)),
        });
        cache
            .groups
            .retain(|g| g.display_name != group.display_name);
        cache.groups.push(group);
    }

    /// 驱动断言用：某角色名当前是否有认领到的活跃会话。
    #[doc(hidden)]
    pub fn probe_role_has_live_session(&self, app: &AppContext, role_name: &str) -> bool {
        let suffix = role_session_key(role_name);
        session_mood_for(app, |s| session_belongs_to_role(s, &suffix)) != RosterMood::Idle
    }

    /// headless 驱动探测：名单缓存快照（选中态 / 缓存是否已清空 / 群名是否在缓存里）。
    #[doc(hidden)]
    pub fn probe_roster_state(&self, group_name: &str) -> (bool, bool, bool) {
        let cache = self.roster_cache.borrow();
        let selected_cleared = self.selected_roster_id.borrow().is_none();
        let cache_empty = cache.is_none();
        let has_group = cache
            .as_ref()
            .is_some_and(|c| c.groups.iter().any(|g| g.display_name == group_name));
        (selected_cleared, cache_empty, has_group)
    }

    /// 只读缓存快照（不触发 load）：两步弹层的 PickAgent/PickRole 屏需要角色列表，
    /// 而 render 阶段只有 `&Appearance`、拿不到 `AppContext`。名单每帧在 `render_roster`
    /// 里经 `roster_cached` 回填，故此处命中缓存即可；极端未命中则返回空（不阻塞渲染）。
    fn roster_snapshot(&self) -> Vec<Role> {
        if let Some(cache) = self.roster_cache.borrow().as_ref() {
            if !cache.roles.is_empty() {
                return cache.roles.clone();
            }
        }
        // 缓存冷（首帧订阅未触发/被失效）时回落磁盘载体：文件是真源，
        // 刚建好的角色不该因为缓存没热就在选择列表里消失。
        let dir = crate::ai::agent_group::roles_dir();
        panel_agent_group::roles_file::load_roles_dir(&dir).roles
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
                    let handle = line_field(ctx, "一句话说明这个 bot 干什么、盯什么");
                    *self.role_desc_editor.borrow_mut() = Some(handle);
                }
                if self.role_model_editor.borrow().is_none() {
                    let handle = line_field(ctx, "模型名（可留空，如 gpt-4o）");
                    *self.role_model_editor.borrow_mut() = Some(handle);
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
                            "这个 bot 是谁、盯什么、怎么干活。开会话时原样追加给 agent。",
                            ctx,
                        );
                        editor
                    });
                    *self.role_persona_editor.borrow_mut() = Some(handle);
                }
            }
            CreateKind::Group => {
                if self.group_name_editor.borrow().is_none() {
                    let handle = line_field(ctx, "群组名");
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
        let model = self
            .role_model_editor
            .borrow()
            .as_ref()
            .map(|h| h.read(ctx, |ed, app| ed.buffer_text(app)))
            .unwrap_or_default();
        // 改名模式：名字必填（契约校验），人设允许留空（set_persona 在改名分支内
        // 自行判空跳过）；新建模式：名字与人设都不能为空。
        let renaming = self.rename_target.borrow().is_some();
        if !renaming && (name.trim().is_empty() || persona.trim().is_empty()) {
            let reason = if name.trim().is_empty() {
                "新建 bot 被拒：名字不能为空"
            } else {
                "新建 bot 被拒：人设正文不能为空（模型要知道这张脸是谁）"
            };
            log::warn!("{}", reason);
            self.toast_error(reason, ctx);
            ctx.notify();
            return;
        }
        if renaming && name.trim().is_empty() {
            let reason = "改名被拒：名字不能为空";
            log::warn!("{}", reason);
            self.toast_error(reason, ctx);
            ctx.notify();
            return;
        }
        // 改名模式（行菜单入口）：id 永不换（座位/会话按 id 指向它），只换名字与正文；
        // 颜色沿用现值，点过 chip 才覆盖。落盘成功后清掉旧文件名（文件名含旧名 slug）。
        let rename_target = self.rename_target.borrow().clone();
        if let Some(target) = rename_target.as_deref() {
            log::info!(
                "改名分支(角色)：target={target} name={:?} persona_len={}",
                name.trim(),
                persona.trim().chars().count()
            );
            let dir = crate::ai::agent_group::roles_dir();
            let outcome = panel_agent_group::roles_file::load_roles_dir(&dir);
            // 档名取**盘上真实文件名**，不按 name+id 现算：没有 `id:` 的老档现算出来的是
            // 「下次写盘会落成的名字」，那个文件此刻并不存在，按它删/改名会静默落空。
            let Some((mut role, old_filename)) = outcome
                .roles
                .into_iter()
                .zip(outcome.files)
                .find(|(r, _)| r.id.as_str() == target)
            else {
                log::warn!("改名角色被拒：角色目录里没有 id={target} 的档（或为坏档）");
                *self.rename_prefill.borrow_mut() = None;
                self.dismiss_create_overlay(ctx);
                ctx.notify();
                return;
            };
            if let Err(e) = role.rename(name.trim()) {
                log::warn!("改名角色契约校验失败：{e}");
                ctx.notify();
                return;
            }
            // 人设留空 = 沿用现值（改名不该把人设清空）。
            if !persona.trim().is_empty() {
                if let Err(e) = role.set_persona(persona.trim()) {
                    log::warn!("改人设契约校验失败：{e}");
                    ctx.notify();
                    return;
                }
            }
            if !description.trim().is_empty() {
                let len = description.trim().chars().count();
                if len > panel_agent_group::contract::ROLE_DESCRIPTION_MAX {
                    log::warn!(
                        "改描述跳过：{} 字超出上限 {}",
                        len,
                        panel_agent_group::contract::ROLE_DESCRIPTION_MAX
                    );
                } else {
                    role.description = description.trim().to_owned();
                }
            }
            // 模型名留空 = 沿用现值（改名不该把已设的模型清空）；填了才 set。
            if !model.trim().is_empty() {
                if let Err(e) = role.set_model(Some(model.trim().to_owned())) {
                    log::warn!("改模型契约校验失败：{e}");
                    ctx.notify();
                    return;
                }
            }
            if let Some(color) = *self.role_color.borrow() {
                role.set_color(color);
            }
            match panel_agent_group::roles_file::write_role_file(&dir, &role) {
                Ok(path) => {
                    let old_path = dir.join(&old_filename);
                    if old_path != path {
                        let _ = std::fs::remove_file(&old_path);
                    }
                    log::info!("已改名角色并落盘 {}", path.display());
                    self.clear_role_fields(ctx);
                    *self.create_form.borrow_mut() = None;
                    *self.create_step.borrow_mut() = None;
                    *self.selected_agent.borrow_mut() = None;
                    *self.rename_target.borrow_mut() = None;
                    *self.rename_prefill.borrow_mut() = None;
                    self.dismiss_create_overlay(ctx);
                    self.invalidate_roster_cache(ctx);
                }
                Err(e) => {
                    log::warn!("角色改名落盘失败 {}：{}", e.path.display(), e.reason);
                    ctx.notify();
                }
            }
            return;
        }
        // 颜色：表单里点选优先；未点过则按「角色名」稳定落色兜底。
        // 不再拼 `{agent}::{随机 uuid}` 当身份输入——那会让同一个名字每次建都换色，
        // 且 agent 键与角色无关（panel-bk `store.ts:544`），拿它定色是假口径。
        let color = self
            .role_color
            .borrow()
            .unwrap_or_else(|| color_for_identity(name.trim(), Some(name.trim())));
        let magpie_route = self.role_magpie_route.borrow().clone();
        match Role::create(panel_agent_group::contract::NewRole {
            name: name.trim().to_owned(),
            description: description.trim().to_owned(),
            persona: persona.trim().to_owned(),
            model: (!model.trim().is_empty()).then(|| model.trim().to_owned()),
            color,
            magpie_route,
            builtin: true,
        }) {
            Ok(role) => {
                let dir = crate::ai::agent_group::roles_dir();
                match panel_agent_group::roles_file::write_role_file(&dir, &role) {
                    Ok(path) => {
                        log::info!("已落盘角色 {}", path.display());
                        self.clear_role_fields(ctx);
                        *self.create_form.borrow_mut() = None;
                        *self.create_step.borrow_mut() = None;
                        self.dismiss_create_overlay(ctx);
                        self.invalidate_roster_cache(ctx);
                        // 「保存并开工」：表单里已选定 agent 就当场为该角色开会话，
                        // 不留下「存了但坐不下」的半成品（旧口径只落盘、agent_key 白传）。
                        if agent_key.is_some() {
                            let role_id = role.id.as_str().to_string();
                            self.start_role_session(&role_id, ctx);
                        } else {
                            *self.selected_agent.borrow_mut() = None;
                        }
                        self.toast_success(format!("bot「{}」已保存", role.name), ctx);
                    }
                    Err(e) => {
                        let reason = format!("保存 bot 失败：{}（{}）", e.reason, e.path.display());
                        log::warn!("{}", reason);
                        self.toast_error(reason, ctx);
                        ctx.notify();
                    }
                }
            }
            Err(e) => {
                let reason = format!("新建 bot 被拒：{e}");
                log::warn!("{}", reason);
                self.toast_error(reason, ctx);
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
            let reason = if name.trim().is_empty() {
                "新建群组被拒：群组名不能为空"
            } else {
                "新建群组被拒：工作目录不能为空"
            };
            log::warn!("{}", reason);
            self.toast_error(reason, ctx);
            ctx.notify();
            return;
        }
        // 改名模式（行菜单入口）：id 永不换、成员原样保留（成员管理走独立动作），
        // 只换展示名/目录；同名前置闸豁免自己。落盘后清掉旧文件名。
        let rename_target = self.rename_target.borrow().clone();
        // ── P3 写侧收口（创建与改名同一判据）────────────────────────────
        // ① 目录先 realpath 归一再写入：归属判据（`Group::owns_cwd`）比较的就是归一串，
        //    写用户敲的原始串会让 `…/Panel` 与 `…/panel`（同一 inode）各自成群，路由当场
        //    返回 `GroupMatch::Ambiguous`。判据**不放松**（那是契约侧的正确行为），
        //    所以只能在写入前把脏数据挡在门外。目录不存在时 `canonical_cwd` 退化为
        //    去尾斜杠，不会因为「目录还没建」就拒用户。
        // ② 归一后与**别的**既有群组指向同一处 → 当场拒绝，错误点名双方群组与目录。
        // ③ 与既有群组同名 → 先明确提示「不会覆盖它」，同一次弹层里再点一次才是确认。
        let trimmed_name = name.trim().to_owned();
        let raw_cwd = cwd.trim();
        let normalized_cwd = panel_agent_group::contract::canonical_cwd(raw_cwd);
        if normalized_cwd != raw_cwd {
            log::info!("群组目录已归一：{raw_cwd} → {normalized_cwd}");
        }
        let verb = if rename_target.is_some() {
            "群组改名"
        } else {
            "新建群组"
        };
        let self_id = rename_target.as_deref();
        let clashes: Vec<String> = crate::ai::agent_group::cwd_conflicts(&normalized_cwd)
            .into_iter()
            .filter(|(id, _, _)| Some(id.as_str()) != self_id)
            .map(|(_, other, other_cwd)| {
                format!(
                    "「{other}」（其载体目录 {}）",
                    panel_agent_group::contract::canonical_cwd(&other_cwd)
                )
            })
            .collect();
        if !clashes.is_empty() {
            let reason = format!(
                "{verb}被拒：目录 {normalized_cwd} 已被群组 {} 占用 · 两个群组指向同一目录会让消息路由歧义（判据不放松），请换一个目录，或改为编辑已有群组",
                clashes.join(" 与 ")
            );
            log::warn!("{}", reason);
            self.toast_error(reason, ctx);
            ctx.notify();
            return;
        }
        let twins: Vec<String> = crate::ai::agent_group::groups_named(&trimmed_name)
            .into_iter()
            .filter(|(id, _)| Some(id.as_str()) != self_id)
            .map(|(id, twin_cwd)| {
                format!(
                    "id={id} 目录={}",
                    panel_agent_group::contract::canonical_cwd(&twin_cwd)
                )
            })
            .collect();
        if !twins.is_empty() {
            let acknowledged = self
                .group_name_ack
                .borrow()
                .as_deref()
                .is_some_and(|ack| ack == trimmed_name.as_str());
            if !acknowledged {
                let reason = format!(
                    "{verb}被拒：已有同名群组（{}）· 不会覆盖它 · 确认要再建一个同名群组，请再点一次「建群组」",
                    twins.join("；")
                );
                log::warn!("{}", reason);
                *self.group_name_ack.borrow_mut() = Some(trimmed_name.clone());
                self.toast_error(reason, ctx);
                ctx.notify();
                return;
            }
            log::info!("同名群组已由用户二次确认：{trimmed_name}");
            *self.group_name_ack.borrow_mut() = None;
        }
        if let Some(target) = rename_target.as_deref() {
            log::info!(
                "改名分支(群)：target={target} name={:?} cwd={:?}",
                name.trim(),
                cwd.trim()
            );
            let dir = crate::ai::agent_group::groups_dir();
            let outcome = panel_agent_group::groups_file::load_groups_dir(&dir);
            // 同上：改名要落到**当前真正存在的那个文件**上，存量裸名档不能按新命名现算。
            let Some((mut group, old_filename)) = outcome
                .groups
                .into_iter()
                .zip(outcome.files)
                .find(|(g, _)| g.id.as_str() == target)
            else {
                log::warn!("改名群被拒：群目录里没有 id={target} 的档（或为坏档）");
                *self.rename_prefill.borrow_mut() = None;
                self.dismiss_create_overlay(ctx);
                ctx.notify();
                return;
            };
            if let Err(e) = group.rename(name.trim()) {
                log::warn!("改名群契约校验失败：{e}");
                ctx.notify();
                return;
            }
            group.cwd = normalized_cwd.clone();
            group.updated_at = panel_agent_group::contract::now_millis();
            match panel_agent_group::groups_file::write_group_file(&dir, &group) {
                Ok(path) => {
                    let old_path = dir.join(&old_filename);
                    if old_path != path {
                        let _ = std::fs::remove_file(&old_path);
                    }
                    log::info!("已改名群并落盘 {}", path.display());
                    self.clear_group_fields(ctx);
                    *self.create_form.borrow_mut() = None;
                    *self.create_step.borrow_mut() = None;
                    *self.selected_agent.borrow_mut() = None;
                    *self.rename_target.borrow_mut() = None;
                    *self.rename_prefill.borrow_mut() = None;
                    self.dismiss_create_overlay(ctx);
                    self.invalidate_roster_cache(ctx);
                }
                Err(e) => {
                    log::warn!("群改名落盘失败 {}：{}", e.path.display(), e.reason);
                    ctx.notify();
                }
            }
            return;
        }
        // 坏档前置闸：坏档时名单显示的是旧快照，此时写入会盖掉用户还没看见的档。
        // **同名的群不再被拒**——对齐 panel-bk（`display_name` 不是唯一键），且载体文件名
        // 是 `{slug}--{id8}.md`（`groups_file::group_filename`），uuid 主键已把两名同群
        // 分到两个文件上，不存在互相覆盖。真正会覆盖的只有「文件名撞上别的 id 的档」，
        // 那在写盘前用同一套 `group_filename` 现算一次就能查出，故这里拦的是路径冲突。
        match crate::ai::agent_group::lookup_group(name.trim()) {
            crate::ai::agent_group::GroupLookup::Broken { reasons } => {
                let reason = format!(
                    "新建群组被拒：群组目录有坏档（{}），先修复再建",
                    reasons.join("；")
                );
                log::warn!("{}", reason);
                self.toast_error(reason, ctx);
                ctx.notify();
                return;
            }
            crate::ai::agent_group::GroupLookup::Found(_)
            | crate::ai::agent_group::GroupLookup::NotFound { .. } => {}
        }
        let checked: Vec<String> = self.member_checked.borrow().iter().cloned().collect();
        // 落盘的是归一串（见上方 P3 注释）；`Group::new` 内部还会过一遍契约校验。
        match Group::new(&trimmed_name, &normalized_cwd) {
            Ok(mut group) => {
                let mut rejected = 0usize;
                for agent in checked {
                    match panel_agent_group::contract::AgentId::build(agent) {
                        Ok(id) => {
                            if group.add_member(id).is_err() {
                                rejected += 1;
                            }
                        }
                        Err(_) => rejected += 1,
                    }
                }
                let dir = crate::ai::agent_group::groups_dir();
                let filename = panel_agent_group::groups_file::group_filename(
                    &group.display_name,
                    group.id.as_str(),
                );
                let target = dir.join(&filename);
                if target.exists() {
                    // 同名同 short-id 的档已存在（手改过文件或 id 截断撞车）：
                    // 覆盖等于把别人的群换成这个，必须停下并说明。
                    let reason = format!(
                        "新建群组被拒：{} 已存在一个同名同 id 的档，请改名后重试",
                        filename
                    );
                    log::warn!("{}", reason);
                    self.toast_error(reason, ctx);
                    ctx.notify();
                    return;
                }
                if rejected > 0 {
                    let reason = format!(
                        "新建群组：{} 个成员超出上限（最多 10）或非法，已跳过",
                        rejected
                    );
                    log::warn!("{}", reason);
                    self.toast_error(reason, ctx);
                }
                match panel_agent_group::groups_file::write_group_file(&dir, &group) {
                    Ok(path) => {
                        log::info!("已落盘群 {}", path.display());
                        *self.group_name_ack.borrow_mut() = None;
                        self.clear_group_fields(ctx);
                        *self.create_form.borrow_mut() = None;
                        *self.create_step.borrow_mut() = None;
                        *self.selected_agent.borrow_mut() = None;
                        self.dismiss_create_overlay(ctx);
                        self.invalidate_roster_cache(ctx);
                        self.toast_success(format!("群组「{}」已保存", group.display_name), ctx);
                    }
                    Err(e) => {
                        let reason = format!("群组落盘失败：{}（{}）", e.reason, e.path.display());
                        log::warn!("{}", reason);
                        self.toast_error(reason, ctx);
                        ctx.notify();
                    }
                }
            }
            Err(e) => {
                let reason = format!("新建群组被拒：{e}");
                log::warn!("{}", reason);
                self.toast_error(reason, ctx);
                ctx.notify();
            }
        }
    }

    /// 清空角色表单（保留编辑器句柄，只清缓冲；颜色回随机默认）。
    fn clear_role_fields(&mut self, ctx: &mut ViewContext<Self>) {
        for slot in [
            &self.role_name_editor,
            &self.role_desc_editor,
            &self.role_model_editor,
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
                rand::thread_rng().gen_range(0..panel_agent_group::contract::ROLE_COLORS.len())
            };
            *self.role_color.borrow_mut() = Some(RoleColor::from_index(idx));
        }
        if let Some(handle) = self.role_name_editor.borrow().clone() {
            ctx.focus(&handle);
        }
    }

    /// 提交按钮文案跟随表单形态（角色=「保存角色」、改名=「保存改名」、群=「建群」）。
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
        // 同名确认令牌跟着表单一起复位：换名再提交必须重新确认一次。
        *self.group_name_ack.borrow_mut() = None;
    }

    /// 右栏目录头行同款按钮，图标换成朝左变体（布局指令：按钮在右侧、方向朝内）。
    pub(crate) fn render_toolbelt_button_flipped(
        button_config: &ToolbeltButtonConfig,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        Self::render_toolbelt_button_inner(
            button_config,
            MouseStateHandle::default(),
            appearance,
            true,
        )
    }

    fn render_toolbelt_button_inner(
        button_config: &ToolbeltButtonConfig,
        mouse_state: MouseStateHandle,
        appearance: &Appearance,
        flip_left: bool,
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
        // 方向变体：名单 Terminal→Folder；搜索 Search→SearchSmall（无朝左字形，取小号变体）。
        let icon = match (flip_left, icon) {
            (true, Icon::Terminal) => Icon::Folder,
            (true, Icon::Search) => Icon::SearchSmall,
            (_, icon) => icon,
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

    /// 面板顶栏右侧按钮组：名单视图 = 搜索输入 + ＋（panel 列顶语言）；
    /// 其余视图 = Close panel。工具排（名单/搜索切换）已归右栏目录头行。
    fn close_button(&self, appearance: &Appearance, app: &AppContext) -> Box<dyn Element> {
        #[cfg(feature = "local_fs")]
        if self.active_view.get() == ToolPanelView::Roster {
            return self.render_roster_header_controls(appearance);
        }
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

    /// 名单顶栏右侧控件：仅 ＋ 按钮（右对齐）。× 按钮已移除（panel 顶栏同样没有收起钮，
    /// 见 SidebarLists.tsx 引入的 lucide 图标里没有 X/PanelLeft），搜索框已按 U20 需求移除
    /// （名单直接全量展示）。
    fn render_roster_header_controls(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let icon_color = theme.sub_text_color(theme.background());

        // ＋ 按钮：尺寸/圆角的真值在模块常量区（panel `.ob-add` 32×32、--radius-md=6）。
        // 原先这里是函数内局部 const，测试取不到，等于「32」没人守——所以提出来由
        // panel_parity_tests 钉住。
        let add_button = Hoverable::new(self.roster_add_button_mouse_state.clone(), move |state| {
            let box_ = ConstrainedBox::new(Icon::Plus.to_panelui_icon(icon_color).finish())
                .with_height(ROSTER_ADD_BUTTON_SIZE)
                .with_width(ROSTER_ADD_BUTTON_SIZE);
            let mut container = Container::new(box_.finish()).with_corner_radius(
                CornerRadius::with_all(Radius::Pixels(ROSTER_ADD_BUTTON_RADIUS)),
            );
            // panel `.ob-add:hover{background: var(--color-overlay-10)}`（openbot.css:148-151）：
            // 顶栏钮吃 overlay-10，与名单行 hover 的 overlay-8 不是同一档，不能共用
            // roster_row_background。
            let hover_bg = (state.is_hovered() || state.is_clicked())
                .then(|| internal_colors::fg_overlay_2(theme));
            if let Some(bg) = hover_bg {
                container = container.with_background(bg);
            }
            container.finish()
        })
        .with_cursor(Cursor::PointingHand)
        .on_click(move |ctx, app, pos| {
            // panel SidebarLists.tsx:469：菜单左缘=按钮右缘-176、顶缘=按钮下缘+6。
            // on_click 的 pos 即窗口坐标（框架不改写事件位置），横向夹进窗口防溢出。
            let menu_width = 176.;
            let button_right = pos.x() + ROSTER_ADD_BUTTON_SIZE / 2.;
            let button_bottom = pos.y() + ROSTER_ADD_BUTTON_SIZE / 2.;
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
        let add_button = SavePosition::new(add_button, LEFT_PANEL_ADD_BUTTON_POSITION_ID).finish();

        Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_main_axis_alignment(MainAxisAlignment::End)
            .with_main_axis_size(MainAxisSize::Max)
            .with_child(add_button)
            .finish()
    }
}

pub const LEFT_PANEL_ADD_BUTTON_POSITION_ID: &str = "left_panel:add_button";
/// U20b：名单行锚点前缀（后接群 id）。顶栏搜索框删除后，拼脸验收需要按行的
/// 实际矩形定位脸区条带——坐标不再写死，面板左右迁移均自适应。
pub const ROSTER_ROW_ANCHOR_PREFIX: &str = "left_panel:roster_row:";

impl Entity for LeftPanelView {
    type Event = LeftPanelEvent;
}

impl LeftPanelView {
    fn update_button_active_states(&mut self) {
        for button in &mut self.toolbelt_buttons {
            button.render_with_active_state = match &button.action {
                LeftPanelAction::ProjectExplorer => self.active_view.get() == ToolPanelView::Roster,
                LeftPanelAction::GlobalSearch { .. } => {
                    matches!(self.active_view.get(), ToolPanelView::GlobalSearch { .. })
                }
                // 名单行点击不是工具排按钮动作，永不高亮。
                LeftPanelAction::RosterRowClicked(_)
                | LeftPanelAction::RosterRowDoubleClicked(_) => false,
                LeftPanelAction::OpenCreate
                | LeftPanelAction::ShowAddMenu(_)
                | LeftPanelAction::SwitchCreateKind(_)
                | LeftPanelAction::OpenRolePicker
                | LeftPanelAction::PickAgentForCreate(_)
                | LeftPanelAction::SwitchToNewRoleForm
                | LeftPanelAction::BackToPickRole
                | LeftPanelAction::SeatRoleWithAgent(_)
                | LeftPanelAction::CancelCreate
                | LeftPanelAction::SubmitCreate
                | LeftPanelAction::ToggleMember(_)
                | LeftPanelAction::SaveNewRoleForAgent(_)
                | LeftPanelAction::PickRoleColor(_)
                | LeftPanelAction::PickMagpieRoute(_)
                | LeftPanelAction::SetRoleSessionName { .. }
                | LeftPanelAction::DeleteGroup(_)
                | LeftPanelAction::ShowRowMenu { .. }
                | LeftPanelAction::OpenRename(_)
                | LeftPanelAction::AddGroupMember { .. }
                | LeftPanelAction::RemoveGroupMember { .. }
                | LeftPanelAction::TogglePin(_)
                | LeftPanelAction::DeleteRole(_)
                | LeftPanelAction::TaskStatusStep { .. }
                | LeftPanelAction::TaskQuickAdd
                | LeftPanelAction::SubmitTaskQuickAdd
                | LeftPanelAction::TaskToggleDetail(_)
                | LeftPanelAction::TaskLinkBlock { .. }
                | LeftPanelAction::TaskUnlinkBlock { .. }
                | LeftPanelAction::ConfirmHandoff { .. }
                | LeftPanelAction::ToggleBotExpand(_)
                | LeftPanelAction::SendGroupMessage { .. }
                | LeftPanelAction::CycleGroupAuthor(_)
                | LeftPanelAction::RosterRowDropped { .. } => false,
                #[cfg(feature = "task_handoff")]
                LeftPanelAction::ConfirmTaskOffer { .. } => false,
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
                // 群行点击 = 绑定活跃成员会话（键与 U4a 名字寻址对齐）。
                // 事件回调只能发普通 typed action（EventContext 无 ViewHandle 更新能力），
                // 群判定在这里用渲染期快照的 id 集合反查。
                let cache = self.roster_cache.borrow();
                let is_group = cache
                    .as_ref()
                    .map(|c| c.groups.iter().any(|g| g.id.as_str() == id.as_str()))
                    .unwrap_or(false);
                let is_role = cache
                    .as_ref()
                    .map(|c| c.roles.iter().any(|r| r.id.as_str() == id.as_str()))
                    .unwrap_or(false);
                drop(cache);
                if is_group {
                    self.bind_group_to_sessions(id, ctx);
                } else if is_role {
                    // panel onFocus：有活会话 → 聚焦该终端；没有则只选中（开新会话是
                    // 另一条链，留给 ＋菜单，避免点击即弹层）。
                    self.focus_role_session(id, ctx);
                }
                ctx.notify();
            }
            LeftPanelAction::RosterRowDoubleClicked(id) => {
                log::info!("🔍 双击事件触发，id={}", id);
                // 双击名单行：角色 → 直接创建新会话；群 → 打开/创建群消息。
                let cache = self.roster_cache.borrow();
                let is_group = cache
                    .as_ref()
                    .map(|c| c.groups.iter().any(|g| g.id.as_str() == id.as_str()))
                    .unwrap_or(false);
                let is_role = cache
                    .as_ref()
                    .map(|c| c.roles.iter().any(|r| r.id.as_str() == id.as_str()))
                    .unwrap_or(false);
                drop(cache);
                log::info!(
                    "🔍 双击判断结果：is_group={}, is_role={}",
                    is_group,
                    is_role
                );
                if is_group {
                    // 双击群行：直接创建新群会话（与单击同口径，都打开群消息）。
                    log::info!("🔍 开始处理群双击");
                    self.open_or_create_group_chat(id, ctx);
                } else if is_role {
                    // 双击角色行：直接创建新会话。
                    log::info!("🔍 开始处理角色双击");
                    self.create_new_session_for_role(id, ctx);
                } else {
                    log::warn!("⚠️ 双击的 id={} 既不是群也不是角色", id);
                }
                ctx.notify();
            }
            LeftPanelAction::ShowAddMenu(position) => {
                ctx.emit(LeftPanelEvent::ShowAddMenu(*position));
            }
            LeftPanelAction::ShowRowMenu { id, position } => {
                // 行菜单只对「名单里真实存在的行」弹出：右键同时选中该行。角色行给
                // 改名/删除（文件载体即真相），群行给改名/成员管理/删除。未知 id
                // （缓存滞后于驱动造数等）不造假入口——宿主保持隐藏。
                *self.selected_roster_id.borrow_mut() = Some(id.clone());
                let cache = self.roster_cache.borrow();
                let known = cache.as_ref().is_some_and(|c| {
                    c.groups.iter().any(|g| g.id.as_str() == id.as_str())
                        || c.roles.iter().any(|r| r.id.as_str() == id.as_str())
                });
                drop(cache);
                if known {
                    ctx.emit(LeftPanelEvent::ShowRowMenu {
                        id: id.clone(),
                        position: *position,
                    });
                }
                ctx.notify();
            }
            LeftPanelAction::RosterRowDropped {
                source_id,
                target_id,
                before,
            } => {
                // panel onRowDrop 等价：首拖以当前可见序为底，splice 后整体落盘切 manual。
                if source_id == target_id {
                    return;
                }
                let base: Vec<String> = match self.roster_order.borrow().as_ref() {
                    Some(order) if !order.is_empty() => order.clone(),
                    _ => self.roster_visible_keys.borrow().clone(),
                };
                let mut next = splice_roster_order(&base, source_id, target_id, *before);
                // 源/目标必须在场：驱动造数绕过 UI 失效链时可见快照会滞后，
                // 兜底直接扫目录读载体（与渲染真源同源）。
                if !next.iter().any(|k| k == source_id) || !next.iter().any(|k| k == target_id) {
                    let (roles, groups, _) = Self::load_roster(ctx);
                    let mut keys: Vec<String> =
                        roles.iter().map(|r| r.id.as_str().to_string()).collect();
                    keys.extend(groups.iter().map(|g| g.id.as_str().to_string()));
                    for key in &keys {
                        if !next.contains(key) {
                            next.push(key.clone());
                        }
                    }
                    next = splice_roster_order(&next, source_id, target_id, *before);
                }
                // 手动档即所见（panel manual 同款）：以本次渲染的可见序为底并入新条目
                // （驱动造数等绕过失效链的写入会让快照滞后），再按落点重排一次。
                {
                    let visible = self.roster_visible_keys.borrow();
                    for key in visible.iter() {
                        if !next.contains(key) {
                            next.push(key.clone());
                        }
                    }
                }
                next = splice_roster_order(&next, source_id, target_id, *before);
                *self.roster_order.borrow_mut() = Some(next.clone());
                save_roster_order(&next);
            }
            LeftPanelAction::OpenCreate => {
                // 截图口径：＋ 菜单只有「新建 bot」「新建群组」两项，bot 的分叉放在这层
                // 二级屏（新建一个 bot / 为已有 bot 开工）。框架侧 `MenuItem::submenu`
                // 已 deprecated 且无渲染路径，故二级做成弹层里的一屏，而不是原生子菜单。
                self.open_bot_picker(ctx);
                self.request_create_overlay(ctx);
                ctx.notify();
            }
            LeftPanelAction::SwitchCreateKind(kind) => {
                let kind = *kind;
                *self.rename_target.borrow_mut() = None;
                *self.rename_prefill.borrow_mut() = None;
                *self.create_form.borrow_mut() = Some(kind);
                *self.seat_role.borrow_mut() = None;
                match kind {
                    CreateKind::Role => {
                        self.open_role_form(ctx);
                        self.request_create_overlay(ctx);
                        ctx.notify();
                    }
                    CreateKind::Group => {
                        // 群表单是单页，无步骤机；确保编辑器就绪并聚焦群名。
                        self.ensure_form_editors(kind, ctx);
                        *self.create_step.borrow_mut() = None;
                        self.set_save_label("建群组", ctx);
                        if let Some(handle) = self.group_name_editor.borrow().clone() {
                            ctx.focus(&handle);
                        }
                        self.request_create_overlay(ctx);
                        ctx.notify();
                    }
                }
            }
            LeftPanelAction::SeatRoleWithAgent(role_id) => {
                // 角色已选定 → 只剩「用哪个 agent 跑它」。座位是渲染层偏好，不落盘。
                *self.seat_role.borrow_mut() = Some(role_id.clone());
                *self.selected_agent.borrow_mut() = None;
                *self.create_step.borrow_mut() = Some(CreateStep::PickAgent);
                self.request_create_overlay(ctx);
                ctx.notify();
            }
            LeftPanelAction::PickAgentForCreate(agent) => {
                *self.selected_agent.borrow_mut() = Some(agent.clone());
                let seat = self.seat_role.borrow().clone();
                match seat.as_deref() {
                    // 已带角色：当场开工，不再回到角色列表。
                    Some(role_id) => self.start_role_session(role_id, ctx),
                    None => {
                        *self.create_step.borrow_mut() = Some(CreateStep::PickRole);
                        ctx.notify();
                    }
                }
            }
            LeftPanelAction::OpenRolePicker => {
                // 「为已有角色开工」：先挑角色，下一步再挑跑它的 agent。
                *self.create_form.borrow_mut() = Some(CreateKind::Role);
                *self.create_step.borrow_mut() = Some(CreateStep::PickRole);
                *self.seat_role.borrow_mut() = None;
                *self.selected_agent.borrow_mut() = None;
                *self.rename_target.borrow_mut() = None;
                *self.rename_prefill.borrow_mut() = None;
                self.request_create_overlay(ctx);
                ctx.notify();
            }
            LeftPanelAction::SwitchToNewRoleForm => {
                self.open_role_form(ctx);
                self.request_create_overlay(ctx);
                ctx.notify();
            }
            LeftPanelAction::BackToPickRole => {
                *self.create_step.borrow_mut() = Some(CreateStep::PickRole);
                *self.rename_target.borrow_mut() = None;
                *self.rename_prefill.borrow_mut() = None;
                self.set_save_label("保存 bot", ctx);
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
                *self.rename_target.borrow_mut() = None;
                *self.rename_prefill.borrow_mut() = None;
                self.dismiss_create_overlay(ctx);
                ctx.notify();
            }
            LeftPanelAction::PickRoleColor(index) => {
                *self.role_color.borrow_mut() = Some(RoleColor::from_index(*index as usize));
                ctx.notify();
            }
            LeftPanelAction::PickMagpieRoute(route) => {
                *self.role_magpie_route.borrow_mut() = route.clone();
                ctx.notify();
            }
            LeftPanelAction::SetRoleSessionName {
                role_id,
                session_name,
            } => {
                self.set_role_session_name(role_id, session_name.clone(), ctx);
            }
            LeftPanelAction::DeleteGroup(id) => {
                self.delete_group(id, ctx);
            }
            LeftPanelAction::OpenRename(id) => {
                self.open_rename(id, ctx);
            }
            LeftPanelAction::AddGroupMember {
                group_id,
                agent_key,
            } => {
                self.mutate_group_members(group_id, Some(agent_key.as_str()), None, ctx);
            }
            LeftPanelAction::RemoveGroupMember {
                group_id,
                member_key,
            } => {
                self.mutate_group_members(group_id, None, Some(member_key.as_str()), ctx);
            }
            LeftPanelAction::DeleteRole(id) => {
                self.delete_row(id, ctx);
            }
            LeftPanelAction::TaskStatusStep { task_id, next } => {
                self.task_status_step(task_id, *next, ctx);
            }
            LeftPanelAction::TaskQuickAdd => {
                // 已有输入框 = 再点一次 → 提交（render 是 &self 建不了视图，首次点击懒建）。
                if self.task_title_editor.borrow().is_some() {
                    self.submit_task_quick_add(ctx);
                } else {
                    self.ensure_task_editor(ctx);
                }
            }
            LeftPanelAction::SubmitTaskQuickAdd => {
                self.submit_task_quick_add(ctx);
            }
            LeftPanelAction::TaskToggleDetail(id) => {
                let mut expanded = std::mem::take(&mut *self.task_expanded.borrow_mut());
                if !expanded.remove(id) {
                    expanded.insert(id.clone());
                }
                *self.task_expanded.borrow_mut() = expanded;
                ctx.notify();
            }
            LeftPanelAction::TaskLinkBlock { blocker, blocked } => {
                self.task_link_block(blocker, blocked, ctx);
            }
            LeftPanelAction::TaskUnlinkBlock { blocker, blocked } => {
                self.task_unlink_block(blocker, blocked, ctx);
            }
            #[cfg(feature = "task_handoff")]
            LeftPanelAction::ConfirmTaskOffer {
                proposal_id,
                task,
                target,
            } => {
                use crate::ai::blocklist::orchestration_events::OrchestrationEventService;
                let result = OrchestrationEventService::handle(ctx).update(ctx, |svc, cx| {
                    svc.confirm_task_offer(*proposal_id, task, *target, cx)
                });
                if let Err(reason) = result {
                    let window = ctx.window_id();
                    crate::workspace::ToastStack::handle(ctx).update(ctx, |toasts, cx| {
                        toasts.add_ephemeral_toast(
                            crate::view_components::DismissibleToast::error(reason),
                            window,
                            cx,
                        );
                    });
                }
                ctx.notify();
            }
            LeftPanelAction::ConfirmHandoff {
                source_conversation_id,
                target_token,
            } => {
                self.confirm_handoff(source_conversation_id, target_token, ctx);
            }
            LeftPanelAction::ToggleBotExpand(id) => {
                // 展开态是纯 UI 偏好（真相只有文件载体），与任务卡折叠同口径。
                let mut expanded = std::mem::take(&mut *self.expanded_bots.borrow_mut());
                if !expanded.remove(id.as_str()) {
                    expanded.insert(id.clone());
                }
                *self.expanded_bots.borrow_mut() = expanded;
                ctx.notify();
            }
            LeftPanelAction::SendGroupMessage { group_id } => {
                self.send_group_message(group_id, ctx);
            }
            LeftPanelAction::CycleGroupAuthor(group_id) => {
                self.cycle_group_author(group_id, ctx);
            }
            LeftPanelAction::TogglePin(key) => {
                let mut pins = std::mem::take(&mut *self.roster_pins.borrow_mut());
                if let Some(at) = pins.iter().position(|k| k == key) {
                    pins.remove(at);
                } else {
                    pins.push(key.clone());
                }
                *self.roster_pins.borrow_mut() = pins.clone();
                save_roster_pins(&pins);
                // 菜单已打开时同步翻转项文案（panel togglePin 的即时反馈）。
                let row_live = self.roster_cache.borrow().as_ref().is_some_and(|c| {
                    c.roles.iter().any(|r| r.id.as_str() == key)
                        || c.groups.iter().any(|g| g.id.as_str() == key)
                });
                if row_live {
                    ctx.emit(LeftPanelEvent::RefreshRowMenu);
                }
                ctx.notify();
            }
        }
    }

    /// 任务卡状态步进（U9）：dispatch_set_status 真写路径，成功失效缓存、失败 warn 可见。
    fn task_status_step(&mut self, task_id: &str, next: TaskStatus, ctx: &mut ViewContext<Self>) {
        let id = match panel_agent_group::TaskId::build(task_id.to_string()) {
            Ok(id) => id,
            Err(e) => {
                log::warn!("任务状态钮被拒（非法 id）：{e}");
                return;
            }
        };
        match crate::ai::agent_group::dispatch_set_status(&id, next) {
            Ok(()) => {
                log::info!("任务 {} 状态已置 {:?}", task_id, next);
                self.invalidate_roster_cache(ctx);
            }
            Err(e) => {
                log::warn!("任务状态落盘失败：{e}");
            }
        }
        ctx.notify();
    }

    /// Lazily create the title and context editors for a new task.
    fn ensure_task_editor(&mut self, ctx: &mut ViewContext<Self>) {
        if self.task_title_editor.borrow().is_some() {
            return;
        }
        let handle = ctx.add_typed_action_view(|ctx| {
            let appearance = Appearance::as_ref(ctx);
            let options = EditorOptions {
                text: TextOptions::ui_text(Some(14.), appearance),
                clear_selections_on_blur: true,
                autogrow: false,
                single_line: true,
                ..Default::default()
            };
            let mut editor = EditorView::new(options, ctx);
            editor.set_placeholder_text("任务标题 · 再点「＋建任务」提交", ctx);
            editor
        });
        *self.task_title_editor.borrow_mut() = Some(handle);
        let detail = ctx.add_typed_action_view(|ctx| {
            let options = EditorOptions {
                text: TextOptions::ui_text(Some(14.), Appearance::as_ref(ctx)),
                clear_selections_on_blur: true,
                autogrow: false,
                single_line: false,
                ..Default::default()
            };
            let mut editor = EditorView::new(options, ctx);
            editor.set_placeholder_text("任务上下文（可选）", ctx);
            editor
        });
        *self.task_detail_editor.borrow_mut() = Some(detail);
    }

    /// 「＋建任务」提交：读标题 → dispatch_create 落盘（真生产者口径，失败 warn 可见）。
    /// U12：详情区「挡住」钮——真写路径 dispatch_add_dependency，成功失效缓存、失败 warn 可见。
    fn task_link_block(&mut self, blocker: &str, blocked: &str, ctx: &mut ViewContext<Self>) {
        let (Ok(b1), Ok(b2)) = (
            panel_agent_group::TaskId::build(blocker.to_string()),
            panel_agent_group::TaskId::build(blocked.to_string()),
        ) else {
            log::warn!("依赖边被拒（非法 id）");
            return;
        };
        match crate::ai::agent_group::dispatch_add_dependency(&b2, &b1) {
            Ok(()) => {
                log::info!("依赖边已落盘：{blocked} 被 {blocker} 挡住");
                self.invalidate_tasks_cache(ctx);
            }
            Err(e) => log::warn!("依赖边落盘失败：{e}"),
        }
        ctx.notify();
    }

    /// U12：解除一条依赖边（两面一起删 + 整表回读自证）。
    fn task_unlink_block(&mut self, blocker: &str, blocked: &str, ctx: &mut ViewContext<Self>) {
        let (Ok(b1), Ok(b2)) = (
            panel_agent_group::TaskId::build(blocker.to_string()),
            panel_agent_group::TaskId::build(blocked.to_string()),
        ) else {
            log::warn!("解除依赖被拒（非法 id）");
            return;
        };
        match crate::ai::agent_group::dispatch_remove_dependency(&b2, &b1) {
            Ok(()) => {
                log::info!("依赖边已解除：{blocked} ⇢ {blocker}");
                self.invalidate_tasks_cache(ctx);
            }
            Err(e) => log::warn!("解除依赖落盘失败：{e}"),
        }
        ctx.notify();
    }

    /// U5 提议闸的确认侧：取出该源会话的待确认交接，目标解析为**在线会话**才投递
    /// （走 send_message 原直投通道——同群校验在提议产生时已过）；解析不到则把提议
    /// 退回（可见 warn，不静默吞）。这里**不起新进程**：免审批 spawn 属独立开关单元
    /// （plan §10 第 2 条），本轮只兑现「点确认后才动」。
    fn confirm_handoff(
        &mut self,
        source_conversation_id: &crate::ai::agent::conversation::AIConversationId,
        target_token: &str,
        ctx: &mut ViewContext<Self>,
    ) {
        use crate::ai::blocklist::orchestration_events::OrchestrationEventService;
        use panelui::SingletonEntity;
        let svc = OrchestrationEventService::handle(ctx);
        let proposals = svc.update(ctx, |svc, _| {
            svc.take_handoff_proposals_for(source_conversation_id)
        });
        if proposals.is_empty() {
            log::warn!("确认交接落空：提议已被消费或不存在");
            ctx.notify();
            return;
        }
        for proposal in proposals {
            if proposal.target_token != target_token {
                // 同源的其它提议不属于本次点击的对象，退回原位。
                svc.update(ctx, |svc, _| {
                    svc.record_handoff_proposal(
                        proposal.source_conversation_id,
                        proposal.target_token.clone(),
                        proposal.group_name.clone(),
                        proposal.body.clone(),
                    );
                });
                continue;
            }
            let target_conv =
                crate::ai::blocklist::history_model::BlocklistAIHistoryModel::handle(ctx)
                    .read(ctx, |hm, _| {
                        hm.conversation_id_for_agent_id(&proposal.target_token)
                    });
            let Some(target_conv) = target_conv else {
                log::warn!(
                    "HANDOFF confirm deferred: target '{}' has no live conversation",
                    proposal.target_token
                );
                svc.update(ctx, |svc, _| {
                    svc.record_handoff_proposal(
                        proposal.source_conversation_id,
                        proposal.target_token.clone(),
                        proposal.group_name.clone(),
                        proposal.body.clone(),
                    );
                });
                continue;
            };
            let body = proposal.body.clone();
            let subject = format!("HANDOFF from {}", proposal.source_conversation_id);
            let result = svc.update(ctx, |svc, mctx| {
                svc.send_message(
                    proposal.source_conversation_id,
                    &[proposal.target_token.clone()],
                    subject,
                    body,
                    mctx,
                )
            });
            log::info!("HANDOFF confirmed -> delivered to live target: {result:?}");
        }
        ctx.notify();
    }

    fn submit_task_quick_add(&mut self, ctx: &mut ViewContext<Self>) {
        let Some(group_id) = self.selected_group_id() else {
            log::warn!("建任务被拒：未选中群");
            return;
        };
        let title = self
            .task_title_editor
            .borrow()
            .as_ref()
            .map(|h| h.read(ctx, |ed, app| ed.buffer_text(app)))
            .unwrap_or_default();
        if title.trim().is_empty() {
            log::warn!("建任务被拒：标题为空");
            ctx.notify();
            return;
        }
        let detail = self
            .task_detail_editor
            .borrow()
            .as_ref()
            .map(|h| h.read(ctx, |ed, app| ed.buffer_text(app)))
            .unwrap_or_default();
        let task = match panel_agent_group::GroupId::build(group_id.clone()).and_then(|gid| {
            panel_agent_group::Task::new(title.trim(), detail.trim_end(), Some(gid))
        }) {
            Ok(task) => task,
            Err(error) => {
                log::warn!("建任务被拒：{error}");
                ctx.notify();
                return;
            }
        };
        match crate::ai::agent_group::dispatch_create(&task) {
            Ok(path) => {
                log::info!("已建任务 {} → {}", task.id.as_str(), path.display());
                self.task_title_editor.borrow_mut().take();
                self.task_detail_editor.borrow_mut().take();
                self.invalidate_roster_cache(ctx);
            }
            Err(e) => {
                log::warn!("建任务落盘失败：{e}");
            }
        }
        ctx.notify();
    }

    /// 选中群的消息流区块：读 `threads/<群主键>.jsonl`（磁盘真相，不是内存副本）+ 发言入口。
    /// 输入框在动作里懒建（render 只有 &self），故首轮只有「写消息」入口。
    fn build_group_chat_block(
        &self,
        group: &Group,
        messages: &[panel_agent_group::GroupMessage],
        errors: &[String],
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font = appearance.ui_font_family();
        let gid = group.id.as_str().to_string();
        let head_color = theme.sub_text_color(theme.background()).into_solid();
        let mut column = Flex::column()
            .with_spacing(4.)
            .with_main_axis_size(MainAxisSize::Min);
        let author = self
            .group_author
            .borrow()
            .clone()
            .or_else(|| {
                group
                    .members
                    .first()
                    .map(|m| m.agent_id.as_str().to_string())
            })
            .unwrap_or_default();
        column.add_child(
            Flex::row()
                .with_spacing(6.)
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(
                    Text::new("群组消息", font, 11.)
                        .with_style(Properties::default().weight(Weight::Semibold))
                        .with_color(head_color)
                        .finish(),
                )
                .with_child(
                    Text::new(messages.len().to_string(), font, 11.)
                        .with_color(head_color)
                        .finish(),
                )
                .with_child(Shrinkable::new(1., Empty::new().finish()).finish())
                .with_child(render_group_author_toggle(
                    gid.clone(),
                    author.clone(),
                    appearance,
                ))
                .finish(),
        );
        for reason in errors {
            column.add_child(empty_hint(format!("消息文件有问题：{reason}"), appearance));
        }
        if messages.is_empty() && errors.is_empty() {
            column.add_child(empty_hint("这个群组还没有消息", appearance));
        }
        // 最近 6 条，正序读（截图的会话摘要语言：作者 + 正文 + 相对时间）。
        for message in messages.iter().rev().take(6).rev() {
            let who = message
                .role_name
                .as_deref()
                .unwrap_or_else(|| message.author.as_str());
            column.add_child(
                Flex::row()
                    .with_spacing(6.)
                    .with_cross_axis_alignment(CrossAxisAlignment::Start)
                    .with_child(
                        Text::new(format!("{who}:"), font, 11.)
                            .with_color(theme.foreground().into_solid())
                            .finish(),
                    )
                    .with_child(
                        Shrinkable::new(
                            1.,
                            Text::new(message_summary(&message.body), font, 11.)
                                .with_color(head_color)
                                .finish(),
                        )
                        .finish(),
                    )
                    .with_child(
                        Text::new(relative_time_cn(message.created_at), font, 11.)
                            .with_color(theme.hint_text_color(theme.background()).into_solid())
                            .finish(),
                    )
                    .finish(),
            );
        }
        let editor = self.group_message_editor.borrow().clone();
        let send_state: MouseStateHandle = Default::default();
        let submit_state: MouseStateHandle = Default::default();
        match editor {
            Some(handle) => column.add_child(
                Flex::row()
                    .with_spacing(6.)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(
                        ForceWidthBox::new(
                            ConstrainedBox::new(ChildView::new(&handle).finish())
                                .with_height(24.)
                                .finish(),
                        )
                        .with_width(GROUP_COMPOSER_WIDTH)
                        .finish(),
                    )
                    .with_child(
                        Hoverable::new(submit_state, |_| {
                            Text::new("发送", font, 11.)
                                .with_color(ColorU::new(0x00, 0x8e, 0x41, 0xff))
                                .finish()
                        })
                        .with_cursor(Cursor::PointingHand)
                        .on_click(move |ctx, _, _| {
                            ctx.dispatch_typed_action(LeftPanelAction::SendGroupMessage {
                                group_id: gid.clone(),
                            });
                        })
                        .finish(),
                    )
                    .finish(),
            ),
            None => column.add_child(
                Hoverable::new(send_state, |_| {
                    Text::new("＋ 写消息", font, 11.)
                        .with_color(ColorU::new(0xa5, 0xd5, 0xfe, 0xff))
                        .finish()
                })
                .with_cursor(Cursor::PointingHand)
                .on_click(move |ctx, _, _| {
                    ctx.dispatch_typed_action(LeftPanelAction::SendGroupMessage {
                        group_id: gid.clone(),
                    });
                })
                .finish(),
            ),
        }
        Container::new(column.finish())
            .with_horizontal_padding(ROSTER_LIST_H_PADDING)
            .with_padding_top(4.)
            .with_padding_bottom(6.)
            .finish()
    }

    /// 发言身份切换（「以 X 发言」→ 下一位在册成员）。作者必须是群成员，
    /// 否则契约侧 `has_member` 直接拒——这里只在在册名单里轮转。
    fn cycle_group_author(&mut self, group_id: &str, ctx: &mut ViewContext<Self>) {
        let groups: Vec<Group> = self
            .roster_cache
            .borrow()
            .as_ref()
            .map(|c| c.groups.clone())
            .unwrap_or_default();
        let Some(group) = groups.iter().find(|g| g.id.as_str() == group_id) else {
            return;
        };
        if group.members.is_empty() {
            *self.group_author.borrow_mut() = None;
            ctx.notify();
            return;
        }
        let keys: Vec<String> = group
            .members
            .iter()
            .map(|m| m.agent_id.as_str().to_string())
            .collect();
        let current = self
            .group_author
            .borrow()
            .clone()
            .or_else(|| keys.first().cloned())
            .unwrap_or_default();
        let next = keys
            .iter()
            .position(|k| k == &current)
            .map(|at| keys[(at + 1) % keys.len()].clone())
            .unwrap_or_else(|| keys[0].clone());
        *self.group_author.borrow_mut() = Some(next);
        ctx.notify();
    }

    /// 群发言写路径：懒建输入框 → 有框则读正文 → `append_group_message` 落盘，
    /// 落盘函数内部自带「整文件回读须命中该行」的自证，读不回来就报错不装成功。
    fn send_group_message(&mut self, group_id: &str, ctx: &mut ViewContext<Self>) {
        if self.group_message_editor.borrow().is_none() {
            let handle = ctx.add_typed_action_view(|ctx| {
                let appearance = Appearance::as_ref(ctx);
                let options = EditorOptions {
                    text: TextOptions::ui_text(Some(14.), appearance),
                    clear_selections_on_blur: true,
                    autogrow: false,
                    single_line: true,
                    ..Default::default()
                };
                let mut editor = EditorView::new(options, ctx);
                editor.set_placeholder_text("群组消息 · 再点「发送」落盘", ctx);
                editor
            });
            *self.group_message_editor.borrow_mut() = Some(handle);
            ctx.notify();
            return;
        }
        let body = self
            .group_message_editor
            .borrow()
            .as_ref()
            .map(|h| h.read(ctx, |ed, app| ed.buffer_text(app)))
            .unwrap_or_default();
        if body.trim().is_empty() {
            self.toast_error("消息为空，未落盘", ctx);
            ctx.notify();
            return;
        }
        let groups: Vec<Group> = self
            .roster_cache
            .borrow()
            .as_ref()
            .map(|c| c.groups.clone())
            .unwrap_or_default();
        let Some(group) = groups.iter().find(|g| g.id.as_str() == group_id) else {
            self.toast_error("群组已不在名单里，未落盘", ctx);
            return;
        };
        let author = self
            .group_author
            .borrow()
            .clone()
            .or_else(|| {
                group
                    .members
                    .first()
                    .map(|m| m.agent_id.as_str().to_string())
            })
            .unwrap_or_default();
        match crate::ai::agent_group::append_group_message(group, &author, body.trim_end()) {
            Ok((path, lines)) => {
                log::info!("群消息已落盘并回读命中：{}（{} 行）", path.display(), lines);
                self.toast_success(
                    format!("已发送 · 回读 {} 行 @ {}", lines, path.display()),
                    ctx,
                );
                if let Some(handle) = self.group_message_editor.borrow().clone() {
                    handle.update(ctx, |ed, cx| {
                        ed.set_buffer_text("", cx);
                    });
                }
                self.invalidate_threads_cache();
                self.invalidate_roster_cache(ctx);
            }
            Err(error) => {
                log::warn!("群消息落盘失败：{error}");
                self.toast_error(format!("发送失败：{error}"), ctx);
            }
        }
        ctx.notify();
    }

    /// 群行点击 → 把「群名@cwd末段」写进群内 agent 活跃会话的座位绑定键。
    /// 与 U4a 名字寻址同键法（成员 agent_id 即该串），消费者按同一 key 反查；
    /// 落盘走 SessionRoleModel（terminal_view_id → 键名），面板卸载时由既有 unbind 清理。
    fn bind_group_to_sessions(&mut self, group_id: &str, ctx: &mut ViewContext<Self>) {
        let groups: Vec<Group> = self
            .roster_cache
            .borrow()
            .as_ref()
            .map(|c| c.groups.clone())
            .unwrap_or_default();
        let Some(group) = groups.iter().find(|g| g.id.as_str() == group_id) else {
            return;
        };
        let project = group
            .cwd
            .rsplit('/')
            .find(|s| !s.is_empty())
            .unwrap_or(group.cwd.as_str());
        let binding_key = format!("{}@{}", group.display_name, project);
        use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
        let sessions = CLIAgentSessionsModel::as_ref(ctx);
        // (terminal view id, agent key)：只绑当前活着的成员会话。
        let targets: Vec<(panelui::EntityId, String)> = sessions
            .all_sessions_with_ids()
            .filter_map(|(terminal_view_id, s)| {
                let key = s.agent.to_serialized_name();
                group
                    .members
                    .iter()
                    .any(|m| m.agent_id.as_str() == key)
                    .then_some((terminal_view_id, key))
            })
            .collect();
        if targets.is_empty() {
            log::info!("群「{}」暂无活跃成员会话，未写入绑定", group.display_name);
            ctx.notify();
            return;
        }
        let model = crate::ai::agent_group::bindings::SessionRoleModel::handle(ctx);
        let mut bound = 0usize;
        model.update(ctx, |m, _| {
            for (terminal_view_id, _) in &targets {
                m.record_display_binding(*terminal_view_id, binding_key.clone());
                bound += 1;
            }
        });
        log::info!(
            "群组「{}」已绑定 {} 个活跃会话（键={}）",
            group.display_name,
            bound,
            binding_key
        );
        ctx.notify();
    }

    /// 把一条结果摆到用户眼前。弹层里的成败只写 log 等于静默失败
    /// （`realpkg-defects.md` P0-3 的病灶之一就是「所有拒绝只走 log::warn」）。
    fn toast(
        &self,
        toast: crate::view_components::DismissibleToast<crate::workspace::WorkspaceAction>,
        ctx: &mut ViewContext<Self>,
    ) {
        // 镜像一份到视图态：toast 会自己消失，驱动/验收需要在任意时刻读到
        // 「最近一次用户可见结论」，否则「界面有反馈」这件事根本无从证伪。
        *self.last_notice.borrow_mut() = Some(toast.summary());
        let window = ctx.window_id();
        crate::workspace::ToastStack::handle(ctx).update(ctx, |toasts, cx| {
            toasts.add_ephemeral_toast(toast, window, cx);
        });
    }

    fn toast_error(&self, message: impl Into<String>, ctx: &mut ViewContext<Self>) {
        self.toast(
            crate::view_components::DismissibleToast::error(message.into()),
            ctx,
        );
    }

    fn toast_success(&self, message: impl Into<String>, ctx: &mut ViewContext<Self>) {
        self.toast(
            crate::view_components::DismissibleToast::success(message.into()),
            ctx,
        );
    }

    /// 按 id 取角色：缓存命中优先，未命中回落磁盘载体（缓存冷/写盘后未刷新时
    /// 不能让「刚建的角色」查不到）。
    fn role_by_id(&self, role_id: &str) -> Option<Role> {
        if let Some(role) = self
            .roster_cache
            .borrow()
            .as_ref()
            .and_then(|c| c.roles.iter().find(|r| r.id.as_str() == role_id).cloned())
        {
            return Some(role);
        }
        let dir = crate::ai::agent_group::roles_dir();
        panel_agent_group::roles_file::load_roles_dir(&dir)
            .roles
            .into_iter()
            .find(|r| r.id.as_str() == role_id)
    }

    /// 进入「新建 bot」二级屏（＝ ＋ 菜单 bot 项的落点）。不预建表单编辑器：
    /// 二级屏只是分叉，选「新建一个 bot」时才由 `open_role_form` 建并聚焦。
    fn open_bot_picker(&mut self, _ctx: &mut ViewContext<Self>) {
        *self.create_form.borrow_mut() = Some(CreateKind::Role);
        *self.create_step.borrow_mut() = Some(CreateStep::PickBot);
        *self.seat_role.borrow_mut() = None;
        *self.selected_agent.borrow_mut() = None;
        *self.rename_target.borrow_mut() = None;
        *self.rename_prefill.borrow_mut() = None;
    }

    /// 进入「新建角色」表单：角色是独立实体，不依赖先有一个 agent，
    /// 因此这是 `＋菜单「新建角色」` 与弹层里「+ 新建角色」的共用入口。
    fn open_role_form(&mut self, ctx: &mut ViewContext<Self>) {
        *self.create_form.borrow_mut() = Some(CreateKind::Role);
        *self.create_step.borrow_mut() = Some(CreateStep::NewRoleForm);
        *self.seat_role.borrow_mut() = None;
        *self.selected_agent.borrow_mut() = None;
        *self.rename_target.borrow_mut() = None;
        *self.rename_prefill.borrow_mut() = None;
        self.ensure_form_editors(CreateKind::Role, ctx);
        self.set_save_label("保存 bot", ctx);
        self.focus_role_name(ctx);
    }

    /// 步骤②选定 agent 后为该角色开工：把该 agent 名下**未认领**会话绑到
    /// `{agent}::{角色名}`（与 U4a send_message / 群绑定同法）；一个都没有就请求
    /// Workspace 新建该 agent 的会话。无选中 agent（绕过步骤①直发）→ 如实拒绝并提示。
    fn start_role_session(&mut self, role_id: &str, ctx: &mut ViewContext<Self>) {
        let Some(agent_key) = self.selected_agent.borrow().clone() else {
            let reason = format!("开工被拒：还没选定可驱动的 agent（role={role_id}）");
            log::warn!("{}", reason);
            self.toast_error(reason, ctx);
            return;
        };
        let Some(role) = self.role_by_id(role_id) else {
            let reason = format!("开工被拒：bot 名单里没有 id={role_id} 的档");
            log::warn!("{}", reason);
            self.toast_error(reason, ctx);
            *self.create_form.borrow_mut() = None;
            *self.create_step.borrow_mut() = None;
            *self.selected_agent.borrow_mut() = None;
            self.dismiss_create_overlay(ctx);
            ctx.notify();
            return;
        };
        let suffix = role_session_key(&role.name);
        let owned = format!("{agent_key}{suffix}");
        use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
        let targets: Vec<panelui::EntityId> = CLIAgentSessionsModel::as_ref(ctx)
            .all_sessions_with_ids()
            .filter(|(_, s)| {
                s.agent.to_serialized_name() == agent_key && !session_belongs_to_role(s, &suffix)
            })
            .map(|(id, _)| id)
            .collect();
        if targets.is_empty() {
            log::info!(
                "角色「{}」在 agent「{agent_key}」名下无未认领会话，请求新建会话（键={owned}）",
                role.name
            );
            ctx.emit(LeftPanelEvent::CreateSessionForAgent(agent_key));
        } else {
            let model = crate::ai::agent_group::bindings::SessionRoleModel::handle(ctx);
            let count = targets.len();
            let binding_key = owned.clone();
            model.update(ctx, move |m, _| {
                for terminal_view_id in &targets {
                    m.record_display_binding(*terminal_view_id, binding_key.clone());
                }
            });
            log::info!(
                "开工：角色「{}」已绑定 {count} 个会话（键={owned}）",
                role.name
            );
        }
        *self.selected_roster_id.borrow_mut() = Some(role.id.as_str().to_string());
        *self.create_form.borrow_mut() = None;
        *self.create_step.borrow_mut() = None;
        *self.seat_role.borrow_mut() = None;
        *self.selected_agent.borrow_mut() = None;
        self.dismiss_create_overlay(ctx);
        ctx.notify();
    }

    fn focus_role_session(&mut self, role_id: &str, ctx: &mut ViewContext<Self>) {
        let Some(role) = self.role_by_id(role_id) else {
            return;
        };

        use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
        let suffix = role_session_key(&role.name);
        // agent 取**会话真值**，不取 `role.id` 前缀：角色主键与 agent 无关（对齐
        // panel-bk `store.ts:544`），自建角色的 id 是 uuid，按前缀解析必然解析不出。
        let target = CLIAgentSessionsModel::as_ref(ctx)
            .all_sessions_with_ids()
            .find(|(_, s)| session_belongs_to_role(s, &suffix))
            .map(|(id, s)| (id, seat_base(&s.agent.to_serialized_name()).to_string()));

        match target {
            Some((target, agent_key)) => {
                // 有活跃会话：发送页签过滤事件 + 聚焦
                ctx.emit(LeftPanelEvent::FilterTabsByAgent(Some(agent_key)));
                ctx.dispatch_typed_action_deferred(WorkspaceAction::FocusTerminalViewInWorkspace {
                    terminal_view_id: target,
                });
            }
            None => {
                // 没有活跃会话：创建新会话
                log::debug!("角色「{}」暂无活跃会话，创建新会话", role.name);
                self.create_new_session_for_role(role_id, ctx);
            }
        }
    }

    /// 为角色创建新会话（双击角色行时调用）。角色不绑 agent，
    /// 因此 agent 取「本次流程已选定的 agent」，没有就退回选 agent 那一步，
    /// 不再从 `role.id` 里 `split("::")` 猜（角色主键是 uuid，猜不出）。
    /// 双击角色行：有活跃会话就聚焦，没有就为该角色开一条。
    /// agent 取「本次流程已选定的 agent」→「该角色已有会话的 agent 真值」→
    /// 两者都没有时**不编造默认 agent**，改为打开「选可驱动 agent」屏让用户选。
    fn create_new_session_for_role(&mut self, role_id: &str, ctx: &mut ViewContext<Self>) {
        let Some(role) = self.role_by_id(role_id) else {
            let reason = format!("开工被拒：bot 名单里没有 id={role_id} 的档");
            log::warn!("{}", reason);
            self.toast_error(reason, ctx);
            return;
        };
        use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
        let suffix = role_session_key(&role.name);
        let agent_key = self.selected_agent.borrow().clone().or_else(|| {
            CLIAgentSessionsModel::as_ref(ctx)
                .all_sessions_with_ids()
                .find(|(_, s)| session_belongs_to_role(s, &suffix))
                .map(|(_, s)| seat_base(&s.agent.to_serialized_name()).to_string())
        });
        match agent_key {
            Some(agent_key) => {
                *self.selected_agent.borrow_mut() = Some(agent_key.clone());
                ctx.emit(LeftPanelEvent::CreateSessionForAgent(agent_key.clone()));
                log::info!(
                    "已请求为角色「{}」(agent={agent_key}) 创建新会话",
                    role.name
                );
            }
            None => {
                log::info!(
                    "角色「{}」无可推断的 agent，转入「选可驱动 agent」",
                    role.name
                );
                ctx.dispatch_typed_action_deferred(LeftPanelAction::SeatRoleWithAgent(
                    role.id.as_str().to_string(),
                ));
            }
        }
    }

    /// 双击群行 = 打开这个群的落地页。
    /// 旧口径写成「打开群消息」，实际只取 `members.first()` 开一条会话、既不带
    /// `group.cwd` 也不碰其余成员（`realpkg-defects.md` P0-6）——那是在开一个
    /// 与群无关的单人会话。这里改成群的真落地页：选中该行展开群任务板（本 fork
    /// 现有的群视图）、按群目录开一个工作页签把 cwd 带下去、再给在册成员打群绑定键。
    /// **群聊天载体（成员间消息流）本轮不实现**：它需要 `GroupWire.threadId` 等价字段，
    /// 而该契约由并行 agent 在 `crates/panel_agent_group` 定义，此处不私造第二套格式。
    fn open_or_create_group_chat(&mut self, group_id: &str, ctx: &mut ViewContext<Self>) {
        let groups: Vec<Group> = self
            .roster_cache
            .borrow()
            .as_ref()
            .map(|c| c.groups.clone())
            .unwrap_or_default();
        let Some(group) = groups.iter().find(|g| g.id.as_str() == group_id).cloned() else {
            let reason = format!("打开群组被拒：群组目录里没有 id={group_id} 的档");
            log::warn!("{}", reason);
            self.toast_error(reason, ctx);
            return;
        };
        *self.selected_roster_id.borrow_mut() = Some(group.id.as_str().to_string());
        let cwd = std::path::PathBuf::from(group.cwd.trim());
        if cwd.is_absolute() {
            ctx.dispatch_typed_action_deferred(WorkspaceAction::OpenDirectoryInNewTab {
                path: cwd,
            });
        } else {
            log::warn!(
                "群「{}」的 cwd 不是绝对路径（{:?}），未开工作页签",
                group.display_name,
                group.cwd
            );
        }
        self.bind_group_to_sessions(group_id, ctx);
        log::info!(
            "打开群组「{}」落地页（cwd={}，成员 {} 人）",
            group.display_name,
            group.cwd,
            group.members.len()
        );
        ctx.notify();
    }

    /// 删除群：文件载体是真源（U4b），删档即删群。先重读磁盘拿**当前真值**再定位
    /// 文件名（缓存快照可能过期，按旧名删会留幽灵档）；坏档拒绝时如实中止。
    fn delete_group(&mut self, group_id: &str, ctx: &mut ViewContext<Self>) {
        let dir = crate::ai::agent_group::groups_dir();
        let outcome = panel_agent_group::groups_file::load_groups_dir(&dir);
        let Some(idx) = outcome
            .groups
            .iter()
            .position(|g| g.id.as_str() == group_id)
        else {
            log::warn!("删除群被拒：群目录里没有 id={group_id} 的群（或为坏档）");
            ctx.notify();
            return;
        };
        let group = &outcome.groups[idx];
        // 删的是**盘上那个文件**：存量裸名档按新命名现算会得到不存在的文件名，删除静默落空。
        let Some(filename) = outcome.files.get(idx) else {
            log::warn!("删除群被拒：id={group_id} 在加载结果里没有对应档名（群/档名错位）");
            ctx.notify();
            return;
        };
        let path = dir.join(filename);
        match std::fs::remove_file(&path).map_err(|e| e.to_string()) {
            Ok(()) => {
                log::info!("已删除群 {}（{}）", group.display_name, path.display());
                *self.selected_roster_id.borrow_mut() = None;
                self.invalidate_roster_cache(ctx);
            }
            Err(e) => {
                log::warn!("删除群「{}」失败：{e}", group.display_name);
            }
        }
        ctx.notify();
    }

    /// 行菜单「改名」：按 id 现读磁盘真值（与 delete_group 同口径），把现值预填进
    /// 对应表单并打开弹层。角色走 NewRoleForm 屏（名字+人设可编辑，描述沿用现值）；
    /// 群走单页表单（成员勾选清空——改名不动成员，成员管理是独立动作）。
    fn open_rename(&mut self, id: &str, ctx: &mut ViewContext<Self>) {
        let dir_roles = crate::ai::agent_group::roles_dir();
        let loaded = panel_agent_group::roles_file::load_roles_dir(&dir_roles);
        if let Some(role) = loaded.roles.into_iter().find(|r| r.id.as_str() == id) {
            *self.rename_target.borrow_mut() = Some(id.to_string());
            *self.rename_prefill.borrow_mut() = Some(role.name.clone());
            *self.create_form.borrow_mut() = Some(CreateKind::Role);
            *self.create_step.borrow_mut() = Some(CreateStep::NewRoleForm);
            // 改名不隐含「该角色属于某个 agent」：角色主键是 uuid，从前缀解析只会
            // 把 uuid 当 agent 名渲染出一个假按钮。清空座位选择，改完名 stays agent-agnostic。
            *self.selected_agent.borrow_mut() = None;
            *self.seat_role.borrow_mut() = None;
            *self.role_color.borrow_mut() = Some(role.color);
            self.ensure_form_editors(CreateKind::Role, ctx);
            self.set_save_label("保存改名", ctx);
            self.prefill_editor(&self.role_name_editor, &role.name, ctx);
            self.prefill_editor(&self.role_desc_editor, &role.description, ctx);
            if let Some(model) = role.model.as_deref() {
                self.prefill_editor(&self.role_model_editor, model, ctx);
            }
            self.prefill_editor(&self.role_persona_editor, &role.persona, ctx);
            self.request_create_overlay(ctx);
            ctx.notify();
            return;
        }
        let dir_groups = crate::ai::agent_group::groups_dir();
        if let Some(group) = panel_agent_group::groups_file::load_groups_dir(&dir_groups)
            .groups
            .into_iter()
            .find(|g| g.id.as_str() == id)
        {
            *self.rename_target.borrow_mut() = Some(id.to_string());
            *self.rename_prefill.borrow_mut() = Some(group.display_name.clone());
            *self.create_form.borrow_mut() = Some(CreateKind::Group);
            *self.create_step.borrow_mut() = None;
            self.ensure_form_editors(CreateKind::Group, ctx);
            self.set_save_label("保存改名", ctx);
            self.prefill_editor(&self.group_name_editor, &group.display_name, ctx);
            self.prefill_editor(&self.group_cwd_editor, &group.cwd, ctx);
            self.member_checked.borrow_mut().clear();
            self.request_create_overlay(ctx);
            ctx.notify();
            return;
        }
        log::warn!("改名被拒：名单载体里没有 id={id} 的角色或群");
        ctx.notify();
    }

    /// 修改角色的自定义会话名称（左侧名单行显示的名称）。
    /// 直接读写磁盘载体，不改角色名本身。
    fn set_role_session_name(
        &mut self,
        role_id: &str,
        session_name: Option<String>,
        ctx: &mut ViewContext<Self>,
    ) {
        let dir_roles = crate::ai::agent_group::roles_dir();
        let loaded = panel_agent_group::roles_file::load_roles_dir(&dir_roles);
        let Some(mut role) = loaded.roles.into_iter().find(|r| r.id.as_str() == role_id) else {
            log::warn!("设置会话名称被拒：名单载体里没有 id={role_id} 的角色");
            ctx.notify();
            return;
        };
        // 设置或清除 session_name
        role.session_name = session_name.filter(|v| !v.trim().is_empty());
        // 原子写回磁盘
        match panel_agent_group::roles_file::write_role_file(&dir_roles, &role) {
            Ok(path) => {
                log::info!(
                    "已更新角色「{}」的会话名称为 {:?} → {}",
                    role.name,
                    role.session_name,
                    path.display()
                );
            }
            Err(e) => {
                log::warn!("写入角色文件失败：{e}");
            }
        }
        ctx.notify();
    }

    /// 把编辑器缓冲整体设为给定文本（改名预填用；空文本跳过避免无谓 undo 记录）。
    fn prefill_editor(
        &self,
        slot: &RefCell<Option<ViewHandle<EditorView>>>,
        text: &str,
        ctx: &mut ViewContext<Self>,
    ) {
        if text.is_empty() {
            return;
        }
        if let Some(handle) = slot.borrow().as_ref() {
            let handle = handle.clone();
            let text = text.to_string();
            handle.update(ctx, move |ed, ed_ctx| ed.set_buffer_text(&text, ed_ctx));
        }
    }

    /// 群成员变更（加/移共用）：现读磁盘真值 → 契约校验 → 原子重写载体 → 失效缓存。
    /// `add`=Some(k)` 加入该 agent；`remove`=Some(k)` 移出该成员；两者互斥由调用方保证。
    /// 失败一律 log::warn 可见降级（R-3），不静默吞。
    fn mutate_group_members(
        &mut self,
        group_id: &str,
        add: Option<&str>,
        remove: Option<&str>,
        ctx: &mut ViewContext<Self>,
    ) {
        let dir = crate::ai::agent_group::groups_dir();
        let outcome = panel_agent_group::groups_file::load_groups_dir(&dir);
        let Some(mut group) = outcome
            .groups
            .into_iter()
            .find(|g| g.id.as_str() == group_id)
        else {
            log::warn!("群成员变更被拒：群目录里没有 id={group_id} 的群（或为坏档）");
            ctx.notify();
            return;
        };
        if let Some(key) = add {
            match panel_agent_group::contract::AgentId::build(key) {
                Ok(id) => match group.add_member(id) {
                    Ok(panel_agent_group::contract::Membership::Added) => {}
                    Ok(panel_agent_group::contract::Membership::Already) => {
                        log::info!("群「{}」已含成员 {key}，未重复添加", group.display_name);
                        ctx.notify();
                        return;
                    }
                    Err(e) => {
                        log::warn!("加成员被拒：{e}");
                        ctx.notify();
                        return;
                    }
                },
                Err(e) => {
                    log::warn!("加成员被拒（非法 agent id）：{e}");
                    ctx.notify();
                    return;
                }
            }
        }
        if let Some(key) = remove {
            match panel_agent_group::contract::AgentId::build(key) {
                Ok(id) => {
                    if group.remove_member(&id).is_err() {
                        log::info!("群「{}」没有成员 {key}，无需移出", group.display_name);
                        ctx.notify();
                        return;
                    }
                }
                Err(e) => {
                    log::warn!("移成员被拒（非法 agent id）：{e}");
                    ctx.notify();
                    return;
                }
            }
        }
        match panel_agent_group::groups_file::write_group_file(&dir, &group) {
            Ok(path) => {
                log::info!("群成员变更已落盘 {}", path.display());
                self.invalidate_roster_cache(ctx);
            }
            Err(e) => {
                log::warn!("群成员变更落盘失败 {}：{}", e.path.display(), e.reason);
            }
        }
        ctx.notify();
    }

    /// 行菜单候选数据（workspace 宿主构建菜单用）：`(当前成员键, 可加入的活会话 agent 键)`。
    /// 现读磁盘真值（与 delete_group 同口径，缓存可能滞后）；非群 id → None。
    pub fn group_menu_state(
        &self,
        group_id: &str,
        app: &panelui::AppContext,
    ) -> Option<(Vec<String>, Vec<String>)> {
        let dir = crate::ai::agent_group::groups_dir();
        let outcome = panel_agent_group::groups_file::load_groups_dir(&dir);
        let group = outcome.groups.iter().find(|g| g.id.as_str() == group_id)?;
        let members: Vec<String> = group
            .members
            .iter()
            .map(|m| m.agent_id.as_str().to_string())
            .collect();
        use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
        let model = CLIAgentSessionsModel::as_ref(app);
        let mut candidates: Vec<String> = Vec::new();
        for key in model.all_sessions().map(|s| s.agent.to_serialized_name()) {
            if !members.contains(&key) && !candidates.contains(&key) {
                candidates.push(key);
            }
        }
        Some((members, candidates))
    }

    /// 名单里真实存在的角色 id 集合（改名目标判定 + 驱动断言用）。
    pub fn role_ids_snapshot(&self) -> Vec<String> {
        self.roster_cache
            .borrow()
            .as_ref()
            .map(|c| c.roles.iter().map(|r| r.id.as_str().to_string()).collect())
            .unwrap_or_default()
    }

    /// 删档链（`panel removeBot/removeGroup` 的载体等价）：按 id 现读磁盘真值，删**加载结果里
    /// 那个真实档名**（存量裸名档按 `--{id8}` 现算会得到不存在的文件，静默落空 = 用户以为删了）。
    /// 档不存在时如实报错，不当成功。
    pub fn delete_row(&mut self, id: &str, ctx: &mut ViewContext<Self>) {
        let roles_dir = crate::ai::agent_group::roles_dir();
        let loaded = panel_agent_group::roles_file::load_roles_dir(&roles_dir);
        if let Some(idx) = loaded.roles.iter().position(|r| r.id.as_str() == id) {
            let role = &loaded.roles[idx];
            let Some(filename) = loaded.files.get(idx) else {
                log::warn!("删除被拒：id={id} 在加载结果里没有对应档名（角色/档名错位）");
                ctx.notify();
                return;
            };
            let path = roles_dir.join(filename);
            let existed = path.exists();
            let removed = existed && std::fs::remove_file(&path).is_ok();
            if existed {
                match removed {
                    true => log::info!("已删除 bot {}（{}）", role.name, path.display()),
                    false => {
                        log::warn!("删除 bot「{}」失败：文件仍在 {}", role.name, path.display());
                        ctx.notify();
                        return;
                    }
                }
            } else {
                log::warn!("删除 bot 被拒：档名 {} 在磁盘上不存在", path.display());
                ctx.notify();
                return;
            }
            *self.selected_roster_id.borrow_mut() = None;
            self.invalidate_roster_cache(ctx);
            ctx.emit(LeftPanelEvent::RefreshRowMenu);
            ctx.notify();
            return;
        }
        log::warn!("删除被拒：角色载体里没有 id={id} 的角色");
        ctx.notify();
    }

    #[doc(hidden)]
    pub fn probe_rename_target(&self) -> Option<String> {
        self.rename_target.borrow().clone()
    }

    #[doc(hidden)]
    pub fn probe_rename_prefill(&self) -> Option<String> {
        self.rename_prefill.borrow().clone()
    }

    /// 驱动探测：角色表单（名字, 人设）当前缓冲。编辑器未建 → 空串。
    #[doc(hidden)]
    pub fn probe_role_form_text(&self, app: &panelui::AppContext) -> (String, String) {
        let read = |slot: &RefCell<Option<ViewHandle<EditorView>>>| {
            slot.borrow()
                .as_ref()
                .map(|h| h.read(app, |ed, ctx| ed.buffer_text(ctx)))
                .unwrap_or_default()
        };
        (
            read(&self.role_name_editor),
            read(&self.role_persona_editor),
        )
    }

    /// 驱动探测：角色「模型」行当前缓冲（U21 model 表单入口验收腿用）。
    #[doc(hidden)]
    pub fn probe_role_model_text(&self, app: &panelui::AppContext) -> String {
        self.role_model_editor
            .borrow()
            .as_ref()
            .map(|h| h.read(app, |ed, ctx| ed.buffer_text(ctx)))
            .unwrap_or_default()
    }

    /// 驱动探测：群表单（群名, 目录）当前缓冲。编辑器未建 → 空串。
    #[doc(hidden)]
    pub fn probe_group_form_text(&self, app: &panelui::AppContext) -> (String, String) {
        let read = |slot: &RefCell<Option<ViewHandle<EditorView>>>| {
            slot.borrow()
                .as_ref()
                .map(|h| h.read(app, |ed, ctx| ed.buffer_text(ctx)))
                .unwrap_or_default()
        };
        (read(&self.group_name_editor), read(&self.group_cwd_editor))
    }

    /// 驱动写入：整体替换角色名/群名缓冲（改名提交链）。
    #[doc(hidden)]
    pub fn set_role_name_text(&mut self, text: &str, ctx: &mut ViewContext<Self>) {
        if let Some(handle) = self.role_name_editor.borrow().clone() {
            let text = text.to_string();
            handle.update(ctx, move |ed, ed_ctx| ed.set_buffer_text(&text, ed_ctx));
        }
    }

    #[doc(hidden)]
    pub fn set_group_name_text(&mut self, text: &str, ctx: &mut ViewContext<Self>) {
        if let Some(handle) = self.group_name_editor.borrow().clone() {
            let text = text.to_string();
            handle.update(ctx, move |ed, ed_ctx| ed.set_buffer_text(&text, ed_ctx));
        }
    }

    /// 驱动写入：整体替换群组「工作目录」缓冲（P3 归一与冲突闸的验收入口）。
    #[doc(hidden)]
    pub fn set_group_cwd_text(&mut self, text: &str, ctx: &mut ViewContext<Self>) {
        if let Some(handle) = self.group_cwd_editor.borrow().clone() {
            let text = text.to_string();
            handle.update(ctx, move |ed, ed_ctx| ed.set_buffer_text(&text, ed_ctx));
        }
    }

    /// 驱动读取：最近一次**用户可见**结论（toast 正文镜像）。
    /// 「拒绝只在 log 里」等于没拒绝——发布形态根本不写日志。
    #[doc(hidden)]
    pub fn probe_last_notice(&self) -> Option<String> {
        self.last_notice.borrow().clone()
    }

    /// 驱动读取：当前展开的 bot 行 id（› 的开合状态）。
    #[doc(hidden)]
    pub fn probe_expanded_bots(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.expanded_bots.borrow().iter().cloned().collect();
        ids.sort();
        ids
    }

    /// 驱动读取：bot 行派生量（`(bot_id, 需要你条数, 最后活动毫秒, 摘要条数)`）。
    /// 走的是渲染同一个计算函数，不是另写一份口径——数字必须能对得上屏。
    #[doc(hidden)]
    pub fn probe_bot_derived(&self, app: &AppContext) -> Vec<(String, usize, i64, usize)> {
        let (roles, groups) = self
            .roster_cache
            .borrow()
            .as_ref()
            .map(|c| (c.roles.clone(), c.groups.clone()))
            .unwrap_or_default();
        let (board, _) = self.tasks_cached();
        let needs_you = self.bot_needs_you(&roles, &groups, &board);
        let last_active = self.bot_last_active(app, &roles);
        let (threads, _) = self.threads_cached();
        let mut out = Vec::new();
        for role in &roles {
            let id = role.id.as_str().to_string();
            let msgs = threads
                .values()
                .flatten()
                .filter(|m| m.role_name.as_deref() == Some(role.name.as_str()))
                .count();
            out.push((
                id.clone(),
                needs_you.get(id.as_str()).copied().unwrap_or(0),
                last_active.get(id.as_str()).copied().unwrap_or(0),
                msgs,
            ));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// 驱动读取：某群线程的磁盘真相（`(作者, 署名 bot, 正文, 毫秒)`，文件序）。
    /// 直接调 `load_thread`——验收要的是「盘上有没有」，不是「内存里有没有」。
    #[doc(hidden)]
    pub fn probe_group_thread(&self, group_id: &str) -> Vec<(String, String, String, i64)> {
        let dir = crate::ai::agent_group::threads_dir();
        let groups = self
            .roster_cache
            .borrow()
            .as_ref()
            .map(|c| c.groups.clone())
            .unwrap_or_default();
        let Some(group) = groups.iter().find(|g| g.id.as_str() == group_id) else {
            return Vec::new();
        };
        panel_agent_group::messages_file::load_thread(&dir, group)
            .messages
            .into_iter()
            .map(|m| {
                (
                    m.author.as_str().to_string(),
                    m.role_name.clone().unwrap_or_default(),
                    m.body.clone(),
                    m.created_at,
                )
            })
            .collect()
    }

    /// 驱动读取：群消息输入框是否已建（懒建路径的二段式判据）。
    #[doc(hidden)]
    pub fn probe_group_editor_open(&self) -> bool {
        self.group_message_editor.borrow().is_some()
    }

    /// 驱动读取：群组创建守卫的**两侧**证据——`(最近一次用户可见结论, 同名确认闸是否已放行)`。
    /// 两个键都不是新造的业务字段，就是界面自己写、自己用的那份：
    /// `last_notice` 是 toast 正文镜像（「拒绝」那一半），`group_name_ack` 是同名确认
    /// 待确认态（第二次点击才为真）。P3 断言「拒绝可见」与「确认后才落子」都读这里。
    #[doc(hidden)]
    pub fn probe_group_guard(&self) -> (Option<String>, bool) {
        (
            self.last_notice.borrow().clone(),
            self.group_name_ack.borrow().is_some(),
        )
    }

    /// 驱动写入：群消息输入框文本。
    #[doc(hidden)]
    pub fn set_group_message_text(&mut self, text: &str, ctx: &mut ViewContext<Self>) {
        if let Some(handle) = self.group_message_editor.borrow().clone() {
            let text = text.to_string();
            handle.update(ctx, move |ed, ed_ctx| ed.set_buffer_text(&text, ed_ctx));
        }
    }

    #[doc(hidden)]
    pub fn set_role_persona_text(&mut self, text: &str, ctx: &mut ViewContext<Self>) {
        if let Some(handle) = self.role_persona_editor.borrow().clone() {
            let text = text.to_string();
            handle.update(ctx, move |ed, ed_ctx| ed.set_buffer_text(&text, ed_ctx));
        }
    }

    /// 驱动写入：整体替换角色「模型」行缓冲（U21 model 表单入口验收腿用）。
    #[doc(hidden)]
    pub fn set_role_model_text(&mut self, text: &str, ctx: &mut ViewContext<Self>) {
        if let Some(handle) = self.role_model_editor.borrow().clone() {
            let text = text.to_string();
            handle.update(ctx, move |ed, ed_ctx| ed.set_buffer_text(&text, ed_ctx));
        }
    }

    pub fn on_left_panel_visibility_changed(
        &self,
        _is_now_open: bool,
        _ctx: &mut ViewContext<Self>,
    ) {
        self.update_active_file_tree_subscription_state(_ctx);
    }

    fn deactivate_file_tree_view_for_pane_group(
        &self,
        pane_group_id: panelui::EntityId,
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

        // 让位闸（S6e 的语义本体，OMJF-00000 补回）：目录树已归右栏 Directory 标签，
        // 激活位真源在右栏。右栏正接管时左栏**完全不写**这个位——否则左栏只是切个
        // 视图（Roster/GlobalSearch），就会按自己的 `left_panel_open` 把右栏刚设好的
        // active 抹成 false，这正是 1f65bed85「右栏接管时左栏切视图不再抢激活位」
        // 要防的事。此前这里写的是 `active_view == ToolPanelView::ProjectExplorer`，
        // 而 ad8102788 把该变体改成名单（Roster）后这个判据已失效但留在码里。
        // 判据用 `right_panel_view` 字段——其声明注释本就写着「让位闸判右栏是否接管」。
        let right_mounts_tree = self
            .right_panel_view
            .as_ref()
            .and_then(|rp| rp.upgrade(ctx))
            .map(|rp| rp.read(ctx, |rp, cx| rp.active_pane_group_mounts_directory(cx)))
            .unwrap_or(false);
        if right_mounts_tree {
            return;
        }

        let is_visible = active_pane_group.as_ref(ctx).left_panel_open;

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
                ToolPanelView::Roster => {
                    // 名单列无可聚焦视图，不抢焦点。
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
        // U5 提议闸：渲染期只读采样待确认交接（内存单例，零自造事实 R-1）。
        let handoff_proposals: Vec<crate::ai::blocklist::orchestration_events::HandoffProposal> = {
            use crate::ai::blocklist::orchestration_events::OrchestrationEventService;
            use panelui::SingletonEntity;
            let svc = OrchestrationEventService::handle(app);
            svc.read(app, |svc, _| svc.handoff_proposals_snapshot())
        };

        // 工具排已整体搬去右栏目录头行（RightPanelView::render_left_panel_toolbelt）；
        // 名单视图顶栏右侧 = 搜索输入+＋，其余视图 = Close panel。
        #[cfg(feature = "local_fs")]
        let roster_header = self.active_view.get() == ToolPanelView::Roster;
        #[cfg(feature = "local_fs")]
        let header_right = self.close_button(appearance, app);

        let content_area: Box<dyn Element> = match self.active_view.get() {
            ToolPanelView::Roster => {
                // 名单 = 角色区 + 群区（panel SidebarLists 的 roster 语言），文件载体为真源。
                // 搜索行已并入面板顶栏（工具带在右栏目录头行，同排不重复）。
                let query = self.roster_query.borrow().clone();
                let (roles, groups, group_errors) = self.roster_cached(app);
                // 未读采样先于 clone（渲染期快照，panel unreadOf 等价）。render 是 &self，
                // 采样写的是两个 RefCell（内部可变性），经视图句柄的 mut 借用进入。
                self.refresh_unread(app);
                let selected = self.selected_roster_id.borrow().clone();
                // 选中群的任务板展开（U6）：只读渲染文件载体；折叠态纯 UI。
                let tasks_block = self.selected_group_id().map(|group_id| {
                    let (board, task_errors) = self.tasks_cached();
                    // render 只有 &AppContext：建不了输入视图，传 None；懒建走动作路径。
                    let mut ctx: Option<&mut ViewContext<Self>> = None;
                    render_group_tasks(
                        self,
                        &board,
                        &task_errors,
                        &group_id,
                        appearance,
                        ctx.as_deref_mut(),
                    )
                });
                let mut visible_keys = Vec::new();
                let mut head_counts = (0usize, 0usize);
                let unread = self.roster_unread.borrow().clone();
                // 截图派生量（全部有真实来源，缺就是缺，不摆假数字）：
                // · needs_you ← tasks 载体的待接单任务；
                // · last_active ← 会话块的真实活动时间戳；
                // · bot_messages ← threads/<群主键>.jsonl 里该 bot 署过名的消息。
                // · hints（截图的 💡 列）：**本仓没有对应实体**（无建议/提示类载体），
                //   按诚实性要求画 0，不伪造计数——见交付报告同节。
                let (board, _task_errors) = self.tasks_cached();
                let needs_you = self.bot_needs_you(&roles, &groups, &board);
                let last_active = self.bot_last_active(app, &roles);
                let (threads, thread_errors) = self.threads_cached();
                let mut bot_messages: HashMap<String, Vec<(String, i64)>> = HashMap::new();
                for msgs in threads.values() {
                    for message in msgs {
                        if let Some(name) = message.role_name.as_deref() {
                            bot_messages
                                .entry(name.to_string())
                                .or_default()
                                .push((message.body.clone(), message.created_at));
                        }
                    }
                }
                for list in bot_messages.values_mut() {
                    list.sort_by(|a, b| b.1.cmp(&a.1));
                    list.truncate(4);
                }
                let expanded = self.expanded_bots.borrow().clone();
                let derived = RosterDerived {
                    needs_you: &needs_you,
                    last_active: &last_active,
                    bot_messages: &bot_messages,
                    expanded: &expanded,
                };
                // 选中群的消息流区块（载体 = threads/<群主键>.jsonl，读的是磁盘不是内存）。
                let chat_block = self.selected_group_id().and_then(|group_id| {
                    let group = groups.iter().find(|g| g.id.as_str() == group_id)?.clone();
                    let messages = threads.get(group_id.as_str()).cloned().unwrap_or_default();
                    Some(self.build_group_chat_block(&group, &messages, &thread_errors, appearance))
                });
                let roster = render_roster(
                    &roles,
                    &groups,
                    &group_errors,
                    app,
                    appearance,
                    &query,
                    selected.as_deref(),
                    Some(RosterRowDrag {
                        state: self.roster_drag_state.clone(),
                        order: self.roster_order.borrow().clone().unwrap_or_default(),
                    }),
                    &mut visible_keys,
                    &unread,
                    &self.roster_pins.borrow(),
                    &mut head_counts,
                    tasks_block,
                    &handoff_proposals,
                    &derived,
                    chat_block,
                    #[cfg(feature = "task_handoff")]
                    selected
                        .as_ref()
                        .filter(|_| !handoff_proposals.is_empty())
                        .map(|_| self.tasks_cached().0),
                );
                *self.roster_visible_keys.borrow_mut() = visible_keys;
                *self.roster_head_counts.borrow_mut() = head_counts;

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

                Shrinkable::new(1.0, scrollable).finish()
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
            // 名单视图：搜索行整宽占满头行（panel .ob-searchrow）。不能用 Max flex
            // 嵌进 SpaceBetween 行——layout 先给子元素无限约束，Shrinkable(1.0) 会炸。
            let header_row = if roster_header {
                // panel `.ob-searchrow{padding: 2px 10px 12px}`：左右 10、底 12；
                // 行高吃 PANE_HEADER_HEIGHT（34）≈ ob-head 的 32+2。
                Container::new(
                    ConstrainedBox::new(self.render_roster_header_controls(appearance))
                        .with_height(PANE_HEADER_HEIGHT)
                        .finish(),
                )
                .with_padding_left(10.)
                .with_padding_right(HEADER_EDGE_PADDING)
                .with_padding_bottom(ROSTER_SEARCHROW_BOTTOM)
                .finish()
            } else {
                Container::new(
                    ConstrainedBox::new(
                        Flex::row()
                            .with_main_axis_size(MainAxisSize::Max)
                            .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                            .with_cross_axis_alignment(CrossAxisAlignment::Center)
                            .with_child(Shrinkable::new(1.0, Flex::row().finish()).finish())
                            .with_child(header_right)
                            .finish(),
                    )
                    .with_height(PANE_HEADER_HEIGHT)
                    .finish(),
                )
                .with_padding_left(10.)
                .with_padding_right(HEADER_EDGE_PADDING)
                .finish()
            };

            Flex::column()
                .with_child(header_row)
                .with_child(content_area)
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

        if panelui::platform::is_mobile_device() {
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

/// panel `.ob-main`：min-height 62px（内容区 62 - 8×2 = 46，正好容纳 46px 头像，
/// 无需为此压缩行高——压缩只会让行高与注释里的真值脱钩）。
const ROSTER_ROW_HEIGHT: f32 = 62.;
/// panel `.ob-searchrow{padding: 2px 10px 12px}` + `.ob-head/.ob-list`（hairline 后
/// 首行贴边）：搜索头行底缘到第一行名单顶缘的间距。
const ROSTER_SEARCHROW_BOTTOM: f32 = 12.;
/// panel `.ob-list` padding 0 **8px** 8px；`.ob-row` 自身不再吃横向 padding。
const ROSTER_LIST_H_PADDING: f32 = 8.;
/// panel `.ob-add`：32×32 方块（openbot.css:136-138），圆角 `--radius-md` = 6
/// （tokens.css:83）。它是顶栏唯一控件，尺寸错一分，「新建」浮层的锚点
/// （panel `r.right-176 / r.bottom+6`）就跟着错位，所以与行高同级放常量区、
/// 交给 panel_parity_tests 钉住，不再窝在函数里当局部 const。
const ROSTER_ADD_BUTTON_SIZE: f32 = 24.;
const ROSTER_ADD_BUTTON_RADIUS: f32 = 6.;
/// 名单行文字档：panel `.ob-name` 14px / `.ob-chip` 11px / `.ob-line2` 12px
/// （openbot.css:320-329、330-342、361-370）。
const ROSTER_NAME_FONT: f32 = 14.;
const ROSTER_CHIP_FONT: f32 = 11.;
const ROSTER_PREVIEW_FONT: f32 = 12.;
/// panel `.ob-chip{border-radius: var(--radius-sm)}` = 4px（tokens.css:82）。
const ROSTER_CHIP_RADIUS: f32 = 4.;
/// panel `.ob-line1{gap: 6px}` 与 `.ob-line2{margin-top: 2px}`。
const ROSTER_LINE1_GAP: f32 = 6.;
const ROSTER_LINE2_TOP: f32 = 2.;
/// 段标题（截图「Bots」/「群组」行）右端图标钮边长。
const ROSTER_HEAD_ICON_SIZE: f32 = 16.;
/// bot 展开子项（主聊天 / 消息摘要）的图标尺寸与缩进：比行脸小一档，
/// 视觉上明确「是子项不是同级行」。
const ROSTER_CHILD_ICON_SIZE: f32 = 16.;
const ROSTER_CHILD_INDENT: f32 = ROSTER_LIST_H_PADDING + FACE_SIZE;
/// bot 展开子项锚点前缀（驱动侧按 id 定位矩形/存在性，口径与行锚点一致）。
pub const ROSTER_BOT_HOME_ANCHOR: &str = "left_panel:bot_home:";
pub const ROSTER_BOT_MESSAGE_ANCHOR: &str = "left_panel:bot_message:";
/// 群消息「以 X 发言」身份钮锚点前缀（后接群 id）：驱动断言身份确实轮转过。
pub const GROUP_AUTHOR_ANCHOR: &str = "left_panel:group_author:";
/// 群消息区块的输入框宽（同任务快建输入框口径，吃有限宽约束防无限宽 panic）。
const GROUP_COMPOSER_WIDTH: f32 = 220.;
/// 摘要行正文截断长度（按字素簇截，不切进中文字节）。
const ROSTER_MESSAGE_SUMMARY_CHARS: usize = 28;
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
/// panel `.group-avatar`：gap **1px**（views.css:304）；n3 首脸跨行。
const GROUP_GAP: f32 = 1.;

/// 供 headless 驱动实测对账的只读口径：行矩形应等于「行高 + 2×行内边距」
/// （`SavePosition` 包在吃 padding 的 Container 外层，见 render_roster_row 末尾）。
///
/// 存在的意义是把**声明值**交给渲染层证据去撞：常量改成 58 会被 panel_parity_tests
/// 拦住，而「padding 其实没算进行矩形」这类合成口径错只有真帧能发现。业务代码勿用。
#[cfg(feature = "gui_drive")]
#[doc(hidden)]
pub(crate) fn roster_row_metrics() -> (f32, f32) {
    (ROSTER_ROW_HEIGHT, ROSTER_ROW_PADDING)
}

/// 顶栏 ＋ 的声明口径 (边长, 圆角)，同理由驱动对账真帧。
#[cfg(feature = "gui_drive")]
#[doc(hidden)]
pub(crate) fn roster_add_button_metrics() -> (f32, f32) {
    (ROSTER_ADD_BUTTON_SIZE, ROSTER_ADD_BUTTON_RADIUS)
}

/// 名单几何与 panel 真值的对齐闸门。
///
/// 为什么放在 crate 内而不是 `app/tests/`：`view` 侧这些常量是私有的，而
/// `left_panel` 模块是 `pub(crate)`，集成测试根本引不到——原先那份
/// `app/tests/left_panel_visual_test.rs` 因此只能拿字面量断言字面量
/// （`let x = 58.0; assert_eq!(x, 58.0)`），常量怎么改它都绿，属于假测试。
/// 断言必须贴着实值打，才有「改了口径就有人拦」的作用。
///
/// 真值来源：`~/Study/panel/src/theme/openbot.css`、`views.css`、`tokens.css`。
#[cfg(test)]
mod panel_parity_tests {
    use super::*;

    /// panel `.ob-main`：min-height 62、padding 8、gap 8。
    #[test]
    fn roster_row_matches_ob_main() {
        assert_eq!(ROSTER_ROW_HEIGHT, 62.);
        assert_eq!(ROSTER_ROW_PADDING, 8.);
        // 内容区必须刚好容纳 46px 脸：62 - 8×2 = 46，这才是「不裁头像」的真实理由，
        // 不需要靠压缩行高来腾空间。
        assert_eq!(ROSTER_ROW_HEIGHT - ROSTER_ROW_PADDING * 2., FACE_SIZE);
        assert_eq!(ROSTER_FACE_TEXT_GAP, 8.);
    }

    /// panel `.ob-face*`：46px + radius-lg 10；状态点 11px。
    #[test]
    fn roster_face_matches_ob_face() {
        assert_eq!(FACE_SIZE, 46.);
        assert_eq!(FACE_RADIUS, 10.);
        assert_eq!(MOOD_DOT, 11.);
    }

    /// panel `.group-avatar{gap: 1px}`（views.css:304）。
    #[test]
    fn group_avatar_gap_matches() {
        assert_eq!(GROUP_GAP, 1.);
    }

    /// panel `.ob-add`：32×32、圆角 `--radius-md`（openbot.css:136-142 + tokens.css:83）。
    #[test]
    fn add_button_matches_ob_add() {
        assert_eq!(ROSTER_ADD_BUTTON_SIZE, 32.);
        assert_eq!(ROSTER_ADD_BUTTON_RADIUS, 6.);
    }

    /// panel 名单行文字档：`.ob-name` 14 / `.ob-chip` 11 + radius-sm 4 / `.ob-line2` 12 +
    /// margin-top 2、`.ob-line1` gap 6。字号以前是散在 render 里的裸字面量，改的人看不见
    /// 真值出处，所以和几何同级收进常量区。
    #[test]
    fn row_text_type_matches_ob_text() {
        assert_eq!(ROSTER_NAME_FONT, 14.);
        assert_eq!(ROSTER_CHIP_FONT, 11.);
        assert_eq!(ROSTER_PREVIEW_FONT, 12.);
        assert_eq!(ROSTER_CHIP_RADIUS, 4.);
        assert_eq!(ROSTER_LINE1_GAP, 6.);
        assert_eq!(ROSTER_LINE2_TOP, 2.);
    }

    /// panel `.ob-list{padding: 0 8px 8px}`、`.ob-searchrow{padding: 2px 10px 12px}`。
    #[test]
    fn list_and_searchrow_padding_matches() {
        assert_eq!(ROSTER_LIST_H_PADDING, 8.);
        assert_eq!(ROSTER_SEARCHROW_BOTTOM, 12.);
    }
}

/// 角色八色原始层（panel `themes/midnight.css --p-role-*`）。名单顺序与
/// `contract::ROLE_COLORS` 一致——变体下标即色板下标，两边一起改才不会换脸。
pub(crate) fn role_color_fill(color: RoleColor) -> ColorU {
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

/// 选中群的任务板展开（panel GroupView「任务」页签 + TaskBoard 的紧凑等价）：
/// 数据真源是 `tasks/*.md`（U6 载体）；U9 起状态钮与建任务接 dispatch_* 真写路径，
/// blocked 不给手动入口——被挡只由契约边推导，不从 UI 反推第二处状态真相。
/// 状态色照 panel `.task-item.is-*`（左描边语义色）。
fn render_group_tasks(
    me: &LeftPanelView,
    board: &TaskBoard,
    errors: &[String],
    group_id: &str,
    appearance: &Appearance,
    ctx: Option<&mut ViewContext<LeftPanelView>>,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let font = appearance.ui_font_family();
    let mut tasks: Vec<_> = board
        .tasks_in_group(&panel_agent_group::GroupId::from_raw(group_id))
        .into_iter()
        .cloned()
        .collect();
    // 未完成在前、同级按标题稳定序（BTreeMap 原序不表达优先级）。
    tasks.sort_by(|a, b| {
        let rank = |t: &panel_agent_group::Task| match t.status {
            TaskStatus::InProgress => 0,
            TaskStatus::Blocked => 1,
            TaskStatus::Pending => 2,
            TaskStatus::Completed => 3,
        };
        rank(a).cmp(&rank(b)).then_with(|| a.title.cmp(&b.title))
    });
    let mut column = Flex::column().with_spacing(6.);
    for reason in errors {
        column.add_child(empty_hint(format!("任务文件有问题：{reason}"), appearance));
    }
    let head_color = theme.sub_text_color(theme.background()).into_solid();
    column.add_child(
        Container::new(
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(
                    Text::new("任务", font, 11.)
                        .with_style(Properties::default().weight(Weight::Semibold))
                        .with_color(head_color)
                        .finish(),
                )
                .with_child(Shrinkable::new(1., Empty::new().finish()).finish())
                .with_child(
                    Text::new(tasks.len().to_string(), font, 11.)
                        .with_color(head_color)
                        .finish(),
                )
                .finish(),
        )
        .with_uniform_padding(4.)
        .finish(),
    );
    if tasks.is_empty() && errors.is_empty() {
        column.add_child(empty_hint(
            "这个群组还没有任务 · 点「＋建任务」直接建，或在 data_dir()/agent_group/tasks/ 放 .md",
            appearance,
        ));
        let add_state: MouseStateHandle = Default::default();
        column.add_child(
            Hoverable::new(add_state, |_| {
                Text::new("＋ 建任务", font, 11.)
                    .with_color(ColorU::new(0xa5, 0xd5, 0xfe, 0xff))
                    .finish()
            })
            .with_cursor(Cursor::PointingHand)
            .on_click(move |ctx, _, _| {
                ctx.dispatch_typed_action(LeftPanelAction::TaskQuickAdd);
            })
            .finish(),
        );
    }
    // 「＋建任务」展开态：标题输入 + 提交钮（render 是 &self，编辑器在动作里懒建）。
    let quick_add = me.task_title_editor.borrow().clone();
    if let Some(editor) = quick_add {
        let submit_state: MouseStateHandle = Default::default();
        column.add_child(
            Flex::row()
                .with_spacing(6.)
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(
                    // 编辑器必须吃有限宽约束（render_create_form 同款）：裸 ChildView 在
                    // Flex 行内拿无限宽 → buffer 元素 "infinite width constraint" panic。
                    ForceWidthBox::new(
                        ConstrainedBox::new(ChildView::new(&editor).finish())
                            .with_height(24.)
                            .finish(),
                    )
                    .with_width(180.)
                    .finish(),
                )
                .with_child(
                    Hoverable::new(submit_state, |_| {
                        Text::new("建", font, 11.)
                            .with_color(ColorU::new(0x00, 0x8e, 0x41, 0xff))
                            .finish()
                    })
                    .with_cursor(Cursor::PointingHand)
                    .on_click(move |ctx, _, _| {
                        ctx.dispatch_typed_action(LeftPanelAction::SubmitTaskQuickAdd);
                    })
                    .finish(),
                )
                .finish(),
        );
    }
    if let Some(editor) = me.task_detail_editor.borrow().as_ref() {
        column.add_child(
            ForceWidthBox::new(
                ConstrainedBox::new(ChildView::new(editor).finish())
                    .with_height(64.)
                    .finish(),
            )
            .with_width(180.)
            .finish(),
        );
    }
    for task in &tasks {
        let status_color = match task.status {
            TaskStatus::InProgress => ColorU::new(0xa5, 0xd5, 0xfe, 0xff),
            TaskStatus::Blocked => ColorU::new(0xc2, 0x80, 0x00, 0xff),
            TaskStatus::Completed => ColorU::new(0x00, 0x8e, 0x41, 0xff),
            TaskStatus::Pending => theme_edge(appearance),
        };
        let label = match task.status {
            TaskStatus::InProgress => "进行中",
            TaskStatus::Blocked => "被挡",
            TaskStatus::Completed => "已完成",
            TaskStatus::Pending => "待办",
        };
        let mut lines = Flex::column().with_spacing(2.);
        // 状态步进钮（U9）：pending→in_progress→completed 正向推进；completed 行给
        // 「重开」。blocked **不给手动入口**——被挡只由契约边推导（open_blockers），
        // 从 UI 手设会造出第二处状态真相（恒显 Paused 教训）。
        let next_status = match task.status {
            TaskStatus::Pending => Some((TaskStatus::InProgress, "推进")),
            TaskStatus::InProgress => Some((TaskStatus::Completed, "完成")),
            TaskStatus::Blocked => None,
            TaskStatus::Completed => Some((TaskStatus::Pending, "重开")),
        };
        let expanded = me.task_expanded.borrow().contains(task.id.as_str());
        let title_row = {
            let mut row = Flex::row()
                .with_spacing(6.)
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(
                    Text::new(label, font, 11.)
                        .with_color(if task.status == TaskStatus::Pending {
                            head_color
                        } else {
                            status_color
                        })
                        .finish(),
                )
                .with_child(
                    Text::new(task.title.clone(), font, 12.)
                        .with_style(Properties::default().weight(Weight::Medium))
                        .with_color(theme.foreground().into_solid())
                        .finish(),
                );
            if let Some(a) = task.assignee.as_ref() {
                row.add_child(
                    Text::new(a.as_str().to_string(), font, 11.)
                        .with_color(head_color)
                        .finish(),
                );
            }
            if let Some((next, word)) = next_status {
                let step_state: MouseStateHandle = Default::default();
                let id = task.id.as_str().to_string();
                row.add_child(Shrinkable::new(1., Empty::new().finish()).finish());
                #[cfg_attr(not(feature = "gui_drive"), allow(unused_mut))]
                let mut step_btn = Hoverable::new(step_state, move |state| {
                    Text::new(word, font, 11.)
                        .with_color(if state.is_hovered() {
                            theme.foreground().into_solid()
                        } else {
                            head_color
                        })
                        .finish()
                })
                .with_cursor(Cursor::PointingHand)
                .on_click(move |ctx, _, _| {
                    ctx.dispatch_typed_action(LeftPanelAction::TaskStatusStep {
                        task_id: id.clone(),
                        next,
                    });
                })
                .finish();
                // U25：按钮锚点（post-paint 几何/点击定位；word 克隆仅供锚点 id，不进闭包）。
                #[cfg(feature = "gui_drive")]
                {
                    step_btn = anchor_task_button(step_btn, task.id.as_str(), word);
                }
                row.add_child(step_btn);
            }
            // In-progress tasks have a recovery action, even if they have no detail text.
            let has_more = task.status == TaskStatus::InProgress
                || !task.detail.trim().is_empty()
                || !task.blocks.is_empty()
                || !board.open_blockers(&task.id).is_empty();
            if has_more {
                let dstate: MouseStateHandle = Default::default();
                let did = task.id.as_str().to_string();
                let dword = if expanded { "收起" } else { "详情" };
                #[cfg_attr(not(feature = "gui_drive"), allow(unused_mut))]
                let mut detail_btn = Hoverable::new(dstate, move |s| {
                    Text::new(dword, font, 11.)
                        .with_color(if s.is_hovered() {
                            theme.foreground().into_solid()
                        } else {
                            head_color
                        })
                        .finish()
                })
                .with_cursor(Cursor::PointingHand)
                .on_click(move |ctx, _, _| {
                    ctx.dispatch_typed_action(LeftPanelAction::TaskToggleDetail(did.clone()));
                })
                .finish();
                // U25：展开钮锚点（同 step_btn 口径）。
                #[cfg(feature = "gui_drive")]
                {
                    detail_btn = anchor_task_button(detail_btn, task.id.as_str(), dword);
                }
                row.add_child(detail_btn);
            }
            row.with_main_axis_size(MainAxisSize::Max).finish()
        };
        lines.add_child(title_row);
        // 入边（被挡于）：open_blockers 有真生产者（契约边），展开态每条给「解除」。
        let blockers = board.open_blockers(&task.id);
        if !blockers.is_empty() {
            let names = blockers
                .iter()
                .map(|b| {
                    board
                        .get(b)
                        .map(|t| t.title.clone())
                        .unwrap_or_else(|| b.to_string())
                })
                .collect::<Vec<_>>()
                .join("、");
            lines.add_child(
                Text::new(format!("被挡于 {names}"), font, 11.)
                    .with_color(ColorU::new(0xc2, 0x80, 0x00, 0xff))
                    .finish(),
            );
            if expanded {
                for b in &blockers {
                    let bid = b.to_string();
                    let unlink = link_action_row(
                        format!("解除 · {bid}"),
                        font,
                        appearance,
                        LeftPanelAction::TaskUnlinkBlock {
                            blocker: bid.clone(),
                            blocked: task.id.as_str().to_string(),
                        },
                    );
                    #[cfg(feature = "gui_drive")]
                    let unlink =
                        anchor_task_button(unlink, task.id.as_str(), &format!("解除 · {bid}"));
                    lines.add_child(unlink);
                }
            }
        }
        // U12 详情展开：detail 正文（载体有真生产者：Task::new/表单）+ 出边清单。
        if expanded {
            if task.status == TaskStatus::InProgress {
                let button = link_action_row(
                    "退回待办".to_owned(),
                    font,
                    appearance,
                    LeftPanelAction::TaskStatusStep {
                        task_id: task.id.as_str().to_owned(),
                        next: TaskStatus::Pending,
                    },
                );
                #[cfg(feature = "gui_drive")]
                let button = anchor_task_button(button, task.id.as_str(), "退回待办");
                lines.add_child(button);
            }
            if !task.detail.trim().is_empty() {
                lines.add_child(
                    Text::new(task.detail.trim().to_string(), font, 11.)
                        .with_color(theme.sub_text_color(theme.background()).into_solid())
                        .finish(),
                );
            }
            let downstream: Vec<String> = task
                .blocks
                .iter()
                .filter_map(|d| board.get(d).map(|t| t.title.clone()))
                .collect();
            if downstream.is_empty() {
                lines.add_child(
                    Text::new("未挡住任何任务", font, 11.)
                        .with_color(theme.sub_text_color(theme.background()).into_solid())
                        .finish(),
                );
            } else {
                for dtitle in downstream {
                    lines.add_child(
                        Text::new(format!("挡住 · {dtitle}"), font, 11.)
                            .with_color(ColorU::new(0xc2, 0x80, 0x00, 0xff))
                            .finish(),
                    );
                }
            }
            // 建边入口：同群其他未展开行已收进候选；自环由契约拒（R-3 可见 warn）。
            let candidates: Vec<(String, String)> = tasks
                .iter()
                .filter(|o| o.id != task.id)
                .map(|o| (o.id.as_str().to_string(), o.title.clone()))
                .collect();
            for (cid, ctitle) in candidates {
                lines.add_child(link_action_row(
                    format!("设为挡住 · {ctitle}"),
                    font,
                    appearance,
                    LeftPanelAction::TaskLinkBlock {
                        blocker: task.id.as_str().to_string(),
                        blocked: cid,
                    },
                ));
            }
        }
        column.add_child(
            Container::new(lines.finish())
                .with_padding_left(8.)
                .with_padding_right(8.)
                .with_padding_top(7.)
                .with_padding_bottom(7.)
                .with_background(internal_colors::fg_overlay_1(theme))
                .with_border(Border::left(2.).with_border_fill(status_color))
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
                .finish(),
        );
    }
    Container::new(column.finish())
        .with_horizontal_padding(ROSTER_LIST_H_PADDING)
        .with_padding_bottom(8.)
        .finish()
}

/// U24：任务卡按钮下探——按 dispatch 链同构的无条件子节点遍历，找「debug 文本含
/// {标题}\n{按钮}」的**最浅**元素（父行命中、再深不再命中的即钮所在层）。返回是否命中。
#[cfg(feature = "gui_drive")]
fn visit_task_buttons(el: &mut dyn panelui::Element, needle: &str) -> bool {
    if !el.debug_text_content().is_some_and(|t| t.contains(needle)) {
        return false;
    }
    let mut hit = false;
    el.probe_visit_children(&mut |child| {
        if !hit && visit_task_buttons(child, needle) {
            hit = true;
        }
    });
    !hit
}

/// U25：任务卡按钮 hit-test 返回值别名（结构命中 + 构造期矩形；复杂元组类型进别名，
/// clippy `type_complexity` 存量口径）。
#[cfg(feature = "gui_drive")]
pub type ButtonProbeRect = (bool, Option<(f32, f32, f32, f32)>);

/// U25：详情展开钮配对判据——**行独立成对**。Hoverable builder 闭包构造期不执行（U24
/// 坐实），钮字面不进 debug 文本通道；且 Flex::row 的 debug 聚合以空格连接子文本、只有
/// Vertical flex 才用 `\n`（flex/mod.rs:548），故「标题\n按钮」跨行永不成立。判据改为：
/// 存在某文本行含 `{task_title}`，且该行除标题外**不含任何步进钮占位词**（推进/完成/重开）
/// ——即该行是纯标题行，其右侧本应挂 has_more 展开钮。折叠/展开态下 has_more 行恒满足；
/// 无 has_more 的行同样满足此文本判据（因钮字面根本不进通道），故本函数只作结构在场性
/// 粗筛，真正的「有/无展开钮」区分由调用方结合锚点矩形（post-paint）与状态机往返坐实。
#[cfg(feature = "gui_drive")]
fn detail_pair_hit(text: &str, task_title: &str, _word: &str) -> bool {
    const STEP_WORDS: [&str; 3] = ["推进", "完成", "重开"];
    text.split('\n')
        .any(|line| line.contains(task_title) && !STEP_WORDS.iter().any(|s| line.contains(s)))
}

/// U12 复查：`probe_task_card_lines` 的卡片文本命中计数（各标记命中的行数）。
/// 计数口径是**整棵任务板渲染树**（探针为只读 AppContext，拿不到窗口实体去取输入行
/// 现值；验收种子的标题带「[验收]」唯一前缀，跨卡串计不可能）。
#[cfg(feature = "gui_drive")]
#[derive(Debug)]
pub struct TaskCardProbe {
    pub joined_len: usize,
    pub anchor_hit: bool,
    pub detail: usize,
    pub blocks: usize,
    pub blocked_names: usize,
    pub unlink: usize,
    pub link_candidates: usize,
}

/// 渲染树文本行收集：走 panelui_core 的测试专用通道 `Element::debug_text_content`
/// （`cfg(any(test, feature = "test-util"))`；app 的 gui_drive feature 已打开
/// panelui/test-util）。
/// 该通道构造期即可用（不依赖 layout），Vertical flex 以 `\n` 聚合子文本。
/// 判读零复制：标记词与渲染代码同源——出边行 `挡住 · {title}`、入边行 `被挡于 {names}`
/// （names 即 blocker 的 title）、解除钮行 `解除 · {blocker_id}`、候选行
/// `设为挡住 · {title}`；detail 正文由调用方传入字面量。
#[cfg(feature = "gui_drive")]
fn collect_task_card_lines(
    root: &Box<dyn Element>,
    task_title: &str,
    blocker_title: &str,
    detail_literal: &str,
) -> TaskCardProbe {
    let joined = root.debug_text_content().unwrap_or_default();
    let texts: Vec<&str> = joined.split('\n').collect();
    // 锚点：目标卡标题行（标题行独立成 Text，DOM 先于其展开区）。
    let anchor_hit = texts.iter().any(|t| t.contains(task_title));
    let count = |marker: &str| texts.iter().filter(|t| t.starts_with(marker)).count();
    TaskCardProbe {
        joined_len: joined.len(),
        anchor_hit,
        blocks: count("挡住 · "),
        blocked_names: count(&format!("被挡于 {blocker_title}")),
        unlink: count("解除 · "),
        link_candidates: count("设为挡住 · "),
        detail: count(detail_literal),
    }
}

/// U12：详情区的可点边动作行（解除/设为挡住），样式同状态步进钮。
fn link_action_row(
    label: String,
    font: panelui::fonts::FamilyId,
    appearance: &Appearance,
    action: LeftPanelAction,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let head_color = theme.sub_text_color(theme.background()).into_solid();
    let state: MouseStateHandle = Default::default();
    Hoverable::new(state, move |s| {
        Text::new(label.clone(), font, 11.)
            .with_color(if s.is_hovered() {
                theme.foreground().into_solid()
            } else {
                head_color
            })
            .finish()
    })
    .with_cursor(Cursor::PointingHand)
    .on_click(move |ctx, _, _| ctx.dispatch_typed_action(action.clone()))
    .finish()
}

/// U5 提议闸的待确认交接卡：「等你处理」语言 + 目标 token + 正文摘要（首行截 40 字）
/// +「确认交接」按钮。只画真提议（R-1），确认走 ConfirmHandoff → send_message 直投通道。
fn render_handoff_card(
    proposal: &crate::ai::blocklist::orchestration_events::HandoffProposal,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let font = appearance.ui_font_family();
    let head_color = theme.sub_text_color(theme.background()).into_solid();
    let first_line = proposal
        .body
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(40)
        .collect::<String>();
    Flex::column()
        .with_spacing(2.)
        .with_child(
            Text::new(
                format!("等你处理 · 交接给 {}", proposal.target_token),
                font,
                11.,
            )
            .with_style(Properties::default().weight(Weight::Semibold))
            .with_color(ColorU::new(0xc2, 0x80, 0x00, 0xff))
            .finish(),
        )
        .with_child(
            Text::new(first_line, font, 11.)
                .with_color(head_color)
                .finish(),
        )
        .with_child(link_action_row(
            "确认交接".to_owned(),
            font,
            appearance,
            LeftPanelAction::ConfirmHandoff {
                source_conversation_id: proposal.source_conversation_id,
                target_token: proposal.target_token.clone(),
            },
        ))
        .finish()
}

/// mood 四态色（panel openbot.css `.ob-face-dot`：working=info 蓝、waiting=warn 琥珀、
/// failed=danger 红、idle=text-tertiary 灰）。
fn mood_color(mood: RosterMood, theme: &panel_core::ui::theme::PanelTheme) -> ColorU {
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
    theme: &panel_core::ui::theme::PanelTheme,
) -> Option<ThemeFill> {
    if state.is_clicked() {
        Some(internal_colors::accent_overlay_2(theme))
    } else if state.is_hovered() {
        // panel `.ob-row:hover{background: var(--color-overlay-8)}`（openbot.css:200 +
        // tokens.css:61，ink 基 8%）。cute 的 fg_overlay 阶梯是 5/10/15/20…
        // （color.rs:592-615），没有 8 档：取 fg_overlay_1(5%) 几乎看不见，取
        // fg_overlay_2(10%) 又和选中态撞色（`.ob-row.is-active` 正是 overlay-10）。
        // 所以按真值直接吃 8%，两态才分得开。
        Some(theme.foreground().with_opacity(8))
    } else {
        None
    }
}

/// panel `.ob-face-letter`：46×46、radius-lg、`background: var(--color-overlay-15)`、
/// 主文本色（openbot.css:254-262；空群占位脸）。
fn letter_face(letter: String, appearance: &Appearance) -> Box<dyn Element> {
    let theme = appearance.theme();
    Container::new(face_letter(
        letter,
        FACE_SIZE,
        appearance.ui_font_family(),
        theme.foreground().into_solid(),
    ))
    // overlay-15 == fg_overlay_3（foreground 15%，color.rs:600）；原先用 overlay-10 偏浅。
    .with_background(internal_colors::fg_overlay_3(theme))
    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(FACE_RADIUS)))
    .finish()
}

// OMJF-00000：删除 `ghost_seal_path` / `ghost_seal_for_identity` / `agent_ghost_seal`
// / `ghost_seal_face` / `role_ghost_face` 整条换色剪影通路。它们是 panel-bk
// `gen-seals.mjs`「同一只 logo 穿不同工服」的移植，在 cute 侧的净效果是让左栏所有品牌
// 共用一张脸 + 无资产时靠 FNV 散列现造身份色 —— 用户 2026-12-06 明确否掉：
// 「左侧侧边栏都不是应用图标，这个不对」「左侧的头像和群头像不能有兜底」。
// 现在统一走 `CLIAgent::icon()` 真品牌表 + `brand_glyph_face` 单点。

fn face_letter(
    letter: String,
    size: f32,
    font_family: panelui::fonts::FamilyId,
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

/// 座位成员键（`agent::role`）→ 品牌序列化名；裸键原样返回。
fn seat_base(agent_id: &str) -> &str {
    agent_id.split_once("::").map_or(agent_id, |(b, _)| b)
}

/// 当前活着的会话里某 agent 的 mood（panel `moodOfSeat` 的最小版：名下会话有
/// InProgress→working、Blocked→waiting，其余 idle）。生产者 = `CLIAgentSessionsModel`
/// （插件上报或命令探测），无活跃会话的行诚实显示 idle——不编状态。
/// `key` 非空时只算序列化名匹配该 key 的会话（群绑定按成员寻址），空串=不限。
fn agent_session_mood(app: &AppContext, agent: crate::terminal::CLIAgent, key: &str) -> RosterMood {
    session_mood_for(app, |s| {
        s.agent == agent && (key.is_empty() || s.agent.to_serialized_name() == key)
    })
}

#[cfg_attr(not(feature = "local_fs"), allow(dead_code))]
/// mood 判定核心：扫活跃会话取最紧急一档。谓词决定「哪些会话算这个条目的」。
fn session_mood_for<P>(app: &AppContext, matches_session: P) -> RosterMood
where
    P: Fn(&crate::terminal::cli_agent_sessions::CLIAgentSession) -> bool,
{
    use crate::terminal::cli_agent_sessions::{CLIAgentSessionStatus, CLIAgentSessionsModel};
    let model = CLIAgentSessionsModel::as_ref(app);
    let mut mood = RosterMood::Idle;
    for session in model.all_sessions() {
        if !matches_session(session) {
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

/// 角色行的会话归属键：`Role.id` 是随机生成、不落盘的（roles/*.md 按 frontmatter
/// `name` 逐字匹配，见 roles_file），所以身份锚在**名字**上。建群时成员写成
/// `{agent}::{角色名}`（submit_group_create），U4a send_message 也按该形态解析——
/// 这里用同一判据把会话认领给角色行。
fn role_session_key(role_name: &str) -> String {
    format!("::{role_name}")
}

/// 群成员表里是否有这个 bot：成员键形态是 `{agent}::{bot名}`（建群写侧
/// `submit_group_create`）或裸 `{agent}`（vendor 成员，不指向任何 bot 档案）。
/// 裸键与「名字恰好等于 bot 名」的畸形键都按名字尾段判，口径与
/// [`session_belongs_to_role`] 一致——同一判据不在 UI 里写两遍。
fn group_has_role(group: &Group, role_name: &str) -> bool {
    group
        .members
        .iter()
        .any(|m| role_owns_member(role_name, m.agent_id.as_str()))
}

/// 某个成员/指派键是否属于这个 bot。
fn role_owns_member(role_name: &str, member_key: &str) -> bool {
    member_key == role_name
        || member_key
            .rsplit("::")
            .next()
            .is_some_and(|tail| tail == role_name)
}

/// 相对时间（截图口径「6小时 / 1天」）。**输入必须是真实时间戳**：
/// bot 行取会话最后活动时间或载体 `updated_at`，消息行取 `created_at`。
/// 拿不到时间戳的调用方应当**不画**这一列，而不是画一个「刚刚」。
fn relative_time_cn(millis: i64) -> String {
    let now = panel_agent_group::contract::now_millis();
    let delta = now.saturating_sub(millis).max(0);
    let mins = delta / 60_000;
    if mins < 1 {
        return "刚刚".to_string();
    }
    if mins < 60 {
        return format!("{mins}分钟");
    }
    let hours = mins / 60;
    if hours < 24 {
        return format!("{hours}小时");
    }
    let days = hours / 24;
    if days < 30 {
        return format!("{days}天");
    }
    let months = days / 30;
    if months < 12 {
        return format!("{months}个月");
    }
    format!("{}年", months / 12)
}

/// 消息摘要：压掉换行、按字素簇截断（中文不能按字节切，会 panic/乱码）。
/// 只做展示裁剪，正文原文仍以 `threads/*.jsonl` 为准。
fn message_summary(body: &str) -> String {
    let flat: String = body
        .char_indices()
        .map(|(_, c)| {
            if c == '\n' || c == '\r' || c == '\t' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let flat = flat.trim();
    let count = flat.chars().count();
    if count <= ROSTER_MESSAGE_SUMMARY_CHARS {
        return flat.to_string();
    }
    let cut: String = flat.chars().take(ROSTER_MESSAGE_SUMMARY_CHARS).collect();
    format!("{cut}…")
}

/// 会话是否归属某角色名（认领判据与 U4a `{agent}::{角色名}` 对齐）。
fn session_belongs_to_role(
    s: &crate::terminal::cli_agent_sessions::CLIAgentSession,
    suffix: &str,
) -> bool {
    s.agent.to_serialized_name().ends_with(suffix)
        || s.session_context
            .project
            .as_deref()
            .is_some_and(|p| p.ends_with(suffix))
        || s.session_context
            .cwd
            .as_deref()
            .is_some_and(|c| c.contains(suffix))
}

// ---------------------------------------------------------------------------
// 角色头像 / 群头像：**应用图标换色**（`seal-<色>.png`）
// ---------------------------------------------------------------------------
//
// 口径（用户三次同一句话，别再改第四种）：
// - 2026-11-15「角色头像为什么不用给你的应用的图，改颜色呢，你自己做的不好看」
// - 2026-11-20「群和 agent 角色的头像太丑了，不是给你应用图标了吗，照着应用图标一样换换颜色」
//   （落进 panel-bk `src/app/agentAvatar.ts` 头注释）
// - 2026-12-08「角色头像和群头像用应用图标，只是改不同颜色」
//
// 2026-12-06 的 `b283da1c4` 把这两处换成厂商品牌 logo（Claude/Codex/Qoder/Trae 的 SVG），
// 那是把「应用图标」读成了「品牌图标」，与上面三句话相反——本轮改回。
// **品牌 logo 仍然保留在「选 agent」的地方**（agent 挑选行、坐下流程行、页签上的 agent
// 图标）：那里回答的是「这是哪个 CLI」，不是「这个角色长什么样」。
//
// 资产来源：`panel-bk/src/assets/avatars/ghost-<色>.png` 的**逐字节拷贝**。转色由 bk 的
// `scripts/gen-avatars.mjs` 从 `buildResources/icon.png` 做（只转色相、保留每像素饱和度与
// 明度，所以高光/暗部/投影一起跟着走）。本仓不自建转色管线——2026-12-05 的图标口径就是
// 「直取 bk 产物、不重采样、不加处理」（`script/generate_icons.py` 同源），
// 漂移由 `python3 script/verify_role_faces.py` 拦（实测我们自制的旧版 8/8 字节不同，
// 且右下角带白色弧边）。

/// 八色 → 头像资产，**唯一一张表**（色名对应关系照 panel-bk `agentAvatar.ts:84-87`
/// 的 `GHOST_OF`：red→coral、orange→amber、yellow→sand、green→lime、blue→azure、
/// purple→violet、pink→rose、cyan→teal）。
pub(crate) fn role_face_seal(color: RoleColor) -> &'static str {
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

/// 身份展示色（**单点**）：角色档案色优先；没有角色上下文时按 panel-bk
/// `agentAvatar.ts:16-19 + ghostFor` 的同一条规则落色——已知 agent 恒定色
/// （claude→Red、qoder→Blue），其余按身份键稳定散列（`color_for_identity`，
/// 不用随机数、不用列表下标）。
///
/// 抽出来之前这条规则在 `render_member_chip` 里内联写了一份；头像与 chip 圆点
/// 必须同色，否则同一个成员在群脸格子和在 chip 上是两种颜色——那是两处真相。
pub(crate) fn identity_display_color(agent_key: &str, role: Option<&Role>) -> RoleColor {
    if let Some(role) = role {
        return role.color;
    }
    match cli_agent_for_id(agent_key) {
        Some(crate::terminal::CLIAgent::Claude) => RoleColor::Red,
        Some(crate::terminal::CLIAgent::Qoder) => RoleColor::Blue,
        // 其余（含未知 agent id）按身份键稳定散列：输入就是成员键原文，与
        // `color_for_identity` 的键口径一致，chip 圆点和群格脸才不会两色。
        _ => color_for_identity(agent_key, None),
    }
}

/// 角色行的头像：一张换色应用图标，contain 进 `size`×`size`。
fn seal_face(seal: &'static str, size: f32) -> Box<dyn Element> {
    ConstrainedBox::new(
        Image::new(AssetSource::Bundled { path: seal }, CacheOption::BySize)
            .contain()
            .finish(),
    )
    .with_width(size)
    .with_height(size)
    .finish()
}

/// Match panel-bk's `.group-face` cover sizing and clip to each cell before
/// compositing the group, so a tall cell never paints over its neighbors.
fn seal_cell(seal: &'static str, w: f32, h: f32) -> Box<dyn Element> {
    let image = Image::new(AssetSource::Bundled { path: seal }, CacheOption::Original)
        .cover()
        .finish();
    Clipped::new(
        ConstrainedBox::new(image)
            .with_width(w)
            .with_height(h)
            .finish(),
    )
    .finish()
}

/// 品牌图标脸：吃 `CLIAgent::icon()` 这张真授权表（Claude sunburst / Qoder /
/// OpenAI / Cursor / Trae / Gemini…），用 `brand_glyph_face` 以单色字形画进中性圆底。
///
/// OMJF-00000（用户 2026-12-06 拍板「左侧侧边栏要应用图标」）：此前本函数无条件
/// 返回 `agent_ghost_seal_face` → `seal-*.png`，而 seal 档是「同一只 logo 穿不同工服」
/// 的换色剪影，导致左栏所有品牌看起来共用一张脸。
///
/// 颜色口径：`role_color` 传已落盘的角色身份色（plan.md §3「身份色给 logo」）；
/// 没有角色上下文（如 agent 挑选列表）时传 `None` → 用主题主文字色，**不现算散列色**
/// （R-1：临时散列色没有真生产者，属于造数据）。
///
/// 返回 `None` = 该 agent 无授权品牌资产（Hermes / Vibe / Unknown）。调用方必须
/// **不画脸**，禁止再落回换色剪影或首字母（plan.md「无能力就不画控件」）。
/// OMJF-00000：左栏脸的**有无判据**（生产单点，供 `brand_face` 与验收腿共用，
/// 不是测试平行实现）。真值唯一来自 `CLIAgent::icon()` 授权表——改造前这里恒为
/// `Some(换色剪影)`，所以「无授权品牌就不画」必须能被断言钉住。
pub(crate) fn brand_face_decidable(agent: crate::terminal::CLIAgent) -> bool {
    agent.icon().is_some()
}

fn brand_face(
    agent: crate::terminal::CLIAgent,
    role_color: Option<RoleColor>,
    size: f32,
    appearance: &Appearance,
) -> Option<Box<dyn Element>> {
    let glyph = agent.icon()?;
    let theme = appearance.theme();
    let color = match role_color {
        Some(color) => role_color_fill(color),
        None => theme.main_text_color(theme.background()).into_solid(),
    };
    Some(brand_glyph_face(glyph, color, size, theme))
}

/// 角色行的脸（panel `avatarSrcFor` 分层）：自定义头像 > 厂商官方图标 > 品牌幽灵转色 PNG。
/// cute 暂无头像上传生产者，第一层直通；没有来源的图不画（不猜品牌）。
fn render_role_face(
    role: &Role,
    _agent: Option<crate::terminal::CLIAgent>,
    mood: RosterMood,
    appearance: &Appearance,
) -> Box<dyn Element> {
    // OMJF-00000（2026-12-08 改回，口径见文件上方「角色头像 / 群头像」段）：
    // 脸 = **应用图标换色**，色取 `role.color`（八色单点、已落盘）。
    // 角色行一定有角色档案，所以这里不需要 agent——Hermes/Vibe 这类无品牌资产的
    // agent 也照样有脸，这正是用户要的「同一只幽灵穿不同工服」。
    // 不再画厂商品牌 logo（那是 2026-12-06 `b283da1c4` 读错口径引入的），
    // 也不落首字母占位（`_agent` 参数保留只为调用方签名稳定）。
    render_face_with_mood(
        seal_face(role_face_seal(role.color), FACE_SIZE),
        mood,
        appearance,
    )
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

/// 群成员使用与角色行同源的换色应用图标。
fn member_face(agent_id: &str, role: Option<&Role>, w: f32, h: f32) -> Box<dyn Element> {
    let color = identity_display_color(seat_base(agent_id), role);
    seal_cell(role_face_seal(color), w, h)
}

/// 群头像最多显示四个成员格，更多成员由右下角「+N」标记。
fn render_group_face(
    group: &Group,
    roles_by_agent: &HashMap<String, Role>,
    mood: RosterMood,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let half = (FACE_SIZE - GROUP_GAP) / 2.;
    let cell = |member_index: usize, w: f32, h: f32| -> Box<dyn Element> {
        // 每格 = 换色应用图标（`member_face` 单点）。色取成员角色档案色；成员键里
        // 没有角色时按身份键稳定散列（与 chip 圆点同源）。圆角与底色由外层网格框负责，
        // 越出格子的部分被裁掉，布局不错位。
        let agent_id = group.members[member_index].agent_id.as_str();
        // 认领键有两种现存形态：`{agent}::{角色名}`（角色座位）与裸 `{agent}`（vendor 成员）。
        // 前者查尾段，后者整串查——都查不到才回落品牌色。
        let role = match agent_id.split_once("::") {
            Some((_, tail)) => roles_by_agent.get(tail),
            None => roles_by_agent.get(agent_id),
        };
        member_face(agent_id, role, w, h)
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

/// 未读角标（panel RowFace `.ob-face-badge`：>9 → "9+"）。叠在脸位右上——mood 点占
/// 右下（BottomRight），互不打架。计数来自渲染期快照（见 [`RosterUnread`]）。
fn with_unread_badge(
    face: Box<dyn Element>,
    unread: usize,
    appearance: &Appearance,
) -> Box<dyn Element> {
    if unread == 0 {
        return face;
    }
    let label = if unread > 9 {
        "9+".to_string()
    } else {
        unread.to_string()
    };
    let badge_w = 8. + label.chars().count() as f32 * 6.;
    let badge = ConstrainedBox::new(
        Container::new(
            Align::new(
                Text::new(label, appearance.ui_font_family(), 10.)
                    .with_color(appearance.theme().background().into_solid())
                    .finish(),
            )
            .finish(),
        )
        .with_background_color(ColorU::new(0xe2, 0x60, 0x5a, 0xff))
        .with_border(Border::all(1.).with_border_fill(theme_edge(appearance)))
        .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
        .finish(),
    )
    .with_width(badge_w)
    .with_height(16.)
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
        badge,
        OffsetPositioning::offset_from_parent(
            Vector2F::new(-2., -2.),
            ParentOffsetBounds::ParentBySize,
            ParentAnchor::TopRight,
            ChildAnchor::TopRight,
        ),
    );
    ConstrainedBox::new(stack.finish())
        .with_width(FACE_SIZE)
        .with_height(FACE_SIZE)
        .finish()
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
        .with_spacing(ROSTER_LINE1_GAP)
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_child(
            Text::new(name, font, ROSTER_NAME_FONT)
                .with_style(Properties::default().weight(Weight::Semibold))
                .with_color(theme.foreground().into_solid())
                .finish(),
        )
        .with_children(tag.into_iter().map(|tag| {
            Container::new(
                Text::new(tag, font, ROSTER_CHIP_FONT)
                    // panel `.ob-chip{color: var(--color-text-secondary)}`（openbot.css:330-342）
                    // ——chip 是次要信息，不能吃 foreground（那是 `.ob-name` 的档位）。
                    .with_color(theme.sub_text_color(theme.background()).into_solid())
                    .finish(),
            )
            // panel `.ob-chip{padding: 1px 5px; border-radius: var(--radius-sm)}`。
            .with_padding_left(5.)
            .with_padding_right(5.)
            .with_padding_top(1.)
            .with_padding_bottom(1.)
            // panel `.ob-chip{background: var(--color-overlay-10)}`：fg_overlay_2 就是
            // foreground 10%（color.rs:596），与真值同档；overlay-8 的 fg_overlay_1(5%) 偏浅。
            .with_background(internal_colors::fg_overlay_2(theme))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(ROSTER_CHIP_RADIUS)))
            .finish()
        }))
        .with_main_axis_size(MainAxisSize::Min)
        .finish();
    Flex::column()
        .with_spacing(ROSTER_LINE2_TOP)
        .with_child(title_row)
        .with_child(
            // panel `.ob-line2`：12px + --color-text-secondary（不是 hint/tertiary 档）。
            Text::new(preview, font, ROSTER_PREVIEW_FONT)
                .with_color(theme.sub_text_color(theme.background()).into_solid())
                .finish(),
        )
        .with_main_axis_size(MainAxisSize::Min)
        .finish()
}

/// 行骨架（panel `.ob-row`/`.ob-main`）：46px 脸 + 两行文本。悬停/按下态来自
/// cute `internal_colors` 叠加档，与 vertical_tabs 的选中语言一致。
/// face/texts 在闭包内现建——`Box<dyn Element>` 不可克隆。
/// `selected` 为真时画持久选中底；点击整行发 `RosterRowClicked(id)`；
/// 右键发 `ShowRowMenu`（panel onCtx：菜单宿主在 Workspace）。
fn render_roster_row<F, T, L>(
    face: F,
    texts: T,
    appearance: &Appearance,
    selected: bool,
    id: String,
    drag: Option<&RosterRowDrag>,
    unread: usize,
    trailing: L,
) -> Box<dyn Element>
where
    F: FnOnce() -> Box<dyn Element>,
    T: FnOnce() -> Box<dyn Element>,
    L: Fn() -> Option<Box<dyn Element>>,
{
    let theme = appearance.theme();
    let row_state: MouseStateHandle = Default::default();
    let row: Box<dyn Element> = Hoverable::new(row_state, move |state| {
        let mut main = Flex::row()
            .with_spacing(ROSTER_FACE_TEXT_GAP)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(with_unread_badge(face(), unread, appearance))
            .with_child(Shrinkable::new(1., texts()).finish());
        // 右端控件（bot 行的展开 ›）吃固定宽，不进 Shrinkable，否则文字区被挤没。
        if let Some(tail) = trailing() {
            main.add_child(tail);
        }
        let body = main.with_main_axis_size(MainAxisSize::Max).finish();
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
    // panelui 的事件路由只沿「焦点链 ∪ 鼠标按下链」分发（app.rs dispatch_action），
    // 而 ChildView 的可响应性取决于子视图是否 focusable（child_view.rs
    // `can_be_focused`）；名单列无可聚焦视图，EventHandler 挂在行外拿不到
    // LeftMouseDown，点击永远到不了 `RosterRowClicked`——这是「行点击不生效」的根因。
    // Hoverable 的 handler 由框架直接投递，不依赖 responder chain。
    .on_mouse_down({
        let id = id.clone();
        move |ctx, _, _pos| {
            ctx.dispatch_typed_action(LeftPanelAction::RosterRowClicked(id.clone()));
        }
    })
    .on_double_click({
        let id = id.clone();
        move |ctx, _, _pos| {
            ctx.dispatch_typed_action(LeftPanelAction::RosterRowDoubleClicked(id.clone()));
        }
    })
    .on_right_click({
        let id = id.clone();
        move |ctx, _, pos| {
            ctx.dispatch_typed_action(LeftPanelAction::ShowRowMenu {
                id: id.clone(),
                position: pos,
            });
        }
    })
    .finish();
    let anchor_id = id.clone();
    let row = match drag {
        None => row,
        Some(drag) => {
            let source = id.clone();
            let target = RosterRowDropTargetData { key: id };
            // panel dragProps 等价：整行可拖 + 自身是落点（最小面积规则保证命中最近行）。
            let target_for_drop = RosterRowDropTargetData {
                key: target.key.clone(),
            };
            let draggable = Draggable::new(drag.state.clone(), row)
                .with_keep_original_visible(true)
                .on_drop(move |ctx, _, drag_rect, _| {
                    let height = drag_rect.height();
                    let before = if height > 0. {
                        drag_rect.center().y() < drag_rect.origin().y() + height / 2.
                    } else {
                        true
                    };
                    ctx.dispatch_typed_action(LeftPanelAction::RosterRowDropped {
                        source_id: source.clone(),
                        target_id: target_for_drop.key.clone(),
                        before,
                    });
                })
                .finish();
            DropTarget::new(draggable, target).finish()
        }
    };
    // U20b：行锚点（后接行 id）。顶栏搜索框删除后，拼脸验收按本矩形定位脸区
    // 条带——坐标不写死，面板左右迁移均自适应。
    SavePosition::new(
        row,
        format!("{ROSTER_ROW_ANCHOR_PREFIX}{anchor_id}").as_str(),
    )
    .finish()
}

/// U25：任务卡按钮锚点 id 前缀（后接 `任务id:钮字面`）。渲染层与驱动层共用同一构造
/// 口径，判读零复制；同任务内钮字面唯一（推进/完成/重开互斥、详情/收起互斥），跨任务
/// 由 id 隔离。只有驱动需要定位锚点，故与 `anchor_task_button` 同门，避免 release 侧
/// 出现无人使用的常量。
#[cfg(feature = "gui_drive")]
pub const TASK_BUTTON_ANCHOR_PREFIX: &str = "left_panel:task_btn:";

/// U25：给任务卡按钮套位置锚点（post-paint 几何断言与合成点击定位用；平台陈旧矩形行为
/// 见 U23b 教训——锚点只作定位/几何判据，存在性由结构下探腿负责）。
#[cfg(feature = "gui_drive")]
fn anchor_task_button(el: Box<dyn Element>, task_id: &str, word: &str) -> Box<dyn Element> {
    SavePosition::new(
        el,
        format!("{TASK_BUTTON_ANCHOR_PREFIX}{task_id}:{word}").as_str(),
    )
    .finish()
}

/// bot 行（截图口径）：头像 + 名字 + 次行「N 个需要你」，右端 › 展开/收起。
/// 内部字段仍是 `Role`（契约不改名），用户可见文案一律 bot。
/// 次行计数来自 `bot_needs_you`（tasks 载体的待接单任务）；为 0 时回落角色描述，
/// 描述也空才写「暂无需要你处理的待办」——没有来源的数字不上屏（R-2）。
/// 截图右侧的 💡 列**不画**：本仓没有「建议/提示」类实体，画出来只能是伪造计数。
fn render_role_row(
    role: &Role,
    app: &AppContext,
    appearance: &Appearance,
    selected: bool,
    id: String,
    drag: Option<&RosterRowDrag>,
    unread: usize,
    needs_you: usize,
    expanded: bool,
) -> Box<dyn Element> {
    let preview = if role.description.trim().is_empty() {
        "还没有会话".to_string()
    } else {
        role.description.clone()
    };
    let second_line = if needs_you > 0 {
        format!("{needs_you} 个需要你")
    } else if role.description.trim().is_empty() {
        "暂无需要你处理的待办".to_string()
    } else {
        preview
    };
    // 优先显示自定义会话名称，其次显示角色名
    let display_name = role
        .session_name
        .clone()
        .unwrap_or_else(|| role.name.clone());
    // CLIAgent 是 Copy（cli_agent.rs:143），查一次供 tag / mood / 脸三处共用，
    // 不再三次走 `cli_agent_for_id` 查表。
    let role_agent = cli_agent_for_id(role.id.as_str());
    let tag = role_agent.map(|agent| agent.display_name().to_string());
    let mood = role_agent
        .map(|agent| agent_session_mood(app, agent, role.id.as_str()))
        .unwrap_or(RosterMood::Idle);
    render_roster_row(
        || render_role_face(role, role_agent, mood, appearance),
        || {
            render_row_texts(
                display_name.clone(),
                tag.clone(),
                second_line.clone(),
                appearance,
            )
        },
        appearance,
        selected,
        id.clone(),
        drag,
        unread,
        bot_row_trailing(id.clone(), expanded, appearance),
    )
}

/// bot 行的右端控件构造器（`render_roster_row` 每帧重建，故传闭包而非现成 Box）。
fn bot_row_trailing<'a>(
    id: String,
    expanded: bool,
    appearance: &'a Appearance,
) -> impl Fn() -> Option<Box<dyn Element>> + 'a {
    move || Some(render_bot_expand_toggle(id.clone(), expanded, appearance))
}

/// bot 行右端的展开钮（截图 › ）。展开态换 ⌄，两态都是真图标而非文本猜测。
/// 事件走 `Hoverable::on_mouse_down`（名单无可聚焦视图，EventHandler 收不到，
/// 见 `render_roster_row` 的根因注释）；同时整行按下会选中该 bot，两者不冲突。
fn render_bot_expand_toggle(
    id: String,
    expanded: bool,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let state: MouseStateHandle = Default::default();
    let icon = if expanded {
        icons::Icon::ChevronDown
    } else {
        icons::Icon::ChevronRight
    };
    Hoverable::new(state, move |_state| {
        ConstrainedBox::new(
            icon.to_panelui_icon(theme.sub_text_color(theme.background()))
                .finish(),
        )
        .with_height(16.)
        .with_width(16.)
        .finish()
    })
    .with_cursor(Cursor::PointingHand)
    .on_mouse_down(move |ctx, _, _pos| {
        ctx.dispatch_typed_action(LeftPanelAction::ToggleBotExpand(id.clone()));
    })
    .finish()
}

/// 段标题（截图 `.ob-head` 版）：标题 + 右端控件（🔍 可选、＋ 必给动作）。
/// `with_search` = bot 段（搜索入口走既有全局搜索动作，不自建第二处搜索状态）。
fn roster_section_head(
    label: &str,
    with_search: bool,
    appearance: &Appearance,
    plus_action: Option<LeftPanelAction>,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let font = appearance.ui_font_family();
    let head_color = theme.sub_text_color(theme.background()).into_solid();
    let mut row = Flex::row()
        .with_spacing(6.)
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_child(
            Text::new(label.to_string(), font, 12.)
                .with_style(Properties::default().weight(Weight::Semibold))
                .with_color(head_color)
                .finish(),
        )
        .with_child(Shrinkable::new(1., Empty::new().finish()).finish());
    if with_search {
        let state: MouseStateHandle = Default::default();
        row.add_child(
            Hoverable::new(state, move |_| {
                ConstrainedBox::new(
                    icons::Icon::Search
                        .to_panelui_icon(theme.sub_text_color(theme.background()))
                        .finish(),
                )
                .with_height(ROSTER_HEAD_ICON_SIZE)
                .with_width(ROSTER_HEAD_ICON_SIZE)
                .finish()
            })
            .with_cursor(Cursor::PointingHand)
            .on_click(move |ctx, _, _pos| {
                ctx.dispatch_typed_action(LeftPanelAction::GlobalSearch {
                    entry_focus: GlobalSearchEntryFocus::QueryEditor,
                });
            })
            .finish(),
        );
    }
    if let Some(action) = plus_action {
        let state: MouseStateHandle = Default::default();
        row.add_child(
            Hoverable::new(state, move |_| {
                ConstrainedBox::new(
                    icons::Icon::Plus
                        .to_panelui_icon(theme.sub_text_color(theme.background()))
                        .finish(),
                )
                .with_height(ROSTER_HEAD_ICON_SIZE)
                .with_width(ROSTER_HEAD_ICON_SIZE)
                .finish()
            })
            .with_cursor(Cursor::PointingHand)
            .on_click(move |ctx, _app, _pos| {
                // ＋ 的动作是「打开新建面板」（不带菜单位置），与顶栏钮的菜单不同源；
                // 位置参数只在 ShowAddMenu 里有意义，这里按动作原样投递。
                ctx.dispatch_typed_action(action.clone());
            })
            .finish(),
        );
    }
    Container::new(row.finish())
        .with_padding_left(ROSTER_LIST_H_PADDING + 2.)
        .with_padding_right(ROSTER_LIST_H_PADDING + 2.)
        .with_padding_top(6.)
        .with_padding_bottom(2.)
        .finish()
}

/// 段间分隔（截图 bot 段与项目/群组段之间的细线）。
fn roster_section_divider(appearance: &Appearance) -> Box<dyn Element> {
    let theme = appearance.theme();
    Container::new(
        ConstrainedBox::new(Empty::new().finish())
            .with_height(1.)
            .finish(),
    )
    .with_horizontal_padding(ROSTER_LIST_H_PADDING)
    .with_padding_top(4.)
    .with_padding_bottom(2.)
    .with_background(internal_colors::fg_overlay_2(theme))
    .finish()
}

/// bot 展开态第一子项（截图 🏠「主聊天」+ 相对时间 + ›）。
/// 相对时间只在有真实时间戳时画（会话块 `completed_ts`），缺就缺、不编「刚刚」。
/// 点击 = 该 bot 的双击语义（打开主聊天会话）。
fn render_bot_main_chat_row(
    role: &Role,
    derived: &RosterDerived<'_>,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let font = appearance.ui_font_family();
    let id = role.id.as_str().to_string();
    let when = derived
        .last_active
        .get(id.as_str())
        .copied()
        .map(relative_time_cn)
        .unwrap_or_default();
    let state: MouseStateHandle = Default::default();
    let row = Hoverable::new(state, move |state| {
        let mut line = Flex::row()
            .with_spacing(6.)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                ConstrainedBox::new(
                    icons::Icon::MessageChatSquare
                        .to_panelui_icon(theme.sub_text_color(theme.background()))
                        .finish(),
                )
                .with_height(ROSTER_CHILD_ICON_SIZE)
                .with_width(ROSTER_CHILD_ICON_SIZE)
                .finish(),
            )
            .with_child(
                Text::new("主聊天", font, 12.)
                    .with_color(theme.foreground().into_solid())
                    .finish(),
            )
            .with_child(Shrinkable::new(1., Empty::new().finish()).finish());
        if !when.is_empty() {
            line.add_child(
                Text::new(when.clone(), font, 11.)
                    .with_color(theme.hint_text_color(theme.background()).into_solid())
                    .finish(),
            );
        }
        line.add_child(
            ConstrainedBox::new(
                icons::Icon::ChevronRight
                    .to_panelui_icon(theme.hint_text_color(theme.background()))
                    .finish(),
            )
            .with_height(14.)
            .with_width(14.)
            .finish(),
        );
        let mut container = Container::new(line.finish())
            .with_padding_left(ROSTER_CHILD_INDENT)
            .with_padding_right(ROSTER_LIST_H_PADDING + 2.)
            .with_padding_top(5.)
            .with_padding_bottom(5.)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)));
        if state.is_hovered() || state.is_clicked() {
            container = container.with_background(internal_colors::fg_overlay_2(theme));
        }
        container.finish()
    })
    .with_cursor(Cursor::PointingHand)
    .on_mouse_down({
        let id = id.clone();
        move |ctx, _, _pos| {
            ctx.dispatch_typed_action(LeftPanelAction::RosterRowClicked(id.clone()));
        }
    })
    .on_double_click({
        let id = id.clone();
        move |ctx, _, _pos| {
            ctx.dispatch_typed_action(LeftPanelAction::RosterRowDoubleClicked(id.clone()));
        }
    })
    .finish();
    SavePosition::new(row, format!("{ROSTER_BOT_HOME_ANCHOR}{id}").as_str()).finish()
}

/// bot 展开态的消息摘要行（截图 💬「<bot名>: 摘要」+ 相对时间）。
/// 来源 = threads/<群主键>.jsonl 中该 bot 署名的消息，正文截断、时间来自 created_at。
fn render_bot_message_row(
    role: &Role,
    body: &str,
    millis: i64,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let font = appearance.ui_font_family();
    let id = role.id.as_str().to_string();
    let summary = message_summary(body);
    let label = format!("{}: {}", role.name, summary);
    let when = relative_time_cn(millis);
    let state: MouseStateHandle = Default::default();
    let row = Hoverable::new(state, move |state| {
        let line = Flex::row()
            .with_spacing(6.)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                ConstrainedBox::new(
                    icons::Icon::MessageText
                        .to_panelui_icon(theme.sub_text_color(theme.background()))
                        .finish(),
                )
                .with_height(ROSTER_CHILD_ICON_SIZE)
                .with_width(ROSTER_CHILD_ICON_SIZE)
                .finish(),
            )
            .with_child(
                Shrinkable::new(
                    1.,
                    Text::new(label.clone(), font, 12.)
                        .with_color(theme.sub_text_color(theme.background()).into_solid())
                        .finish(),
                )
                .finish(),
            )
            .with_child(
                Text::new(when.clone(), font, 11.)
                    .with_color(theme.hint_text_color(theme.background()).into_solid())
                    .finish(),
            )
            .finish();
        let mut container = Container::new(line)
            .with_padding_left(ROSTER_CHILD_INDENT)
            .with_padding_right(ROSTER_LIST_H_PADDING + 2.)
            .with_padding_top(4.)
            .with_padding_bottom(4.)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)));
        if state.is_hovered() || state.is_clicked() {
            container = container.with_background(internal_colors::fg_overlay_2(theme));
        }
        container.finish()
    })
    .with_cursor(Cursor::PointingHand)
    .on_mouse_down({
        let id = id.clone();
        move |ctx, _, _pos| {
            ctx.dispatch_typed_action(LeftPanelAction::RosterRowClicked(id.clone()));
        }
    })
    .finish();
    SavePosition::new(row, format!("{ROSTER_BOT_MESSAGE_ANCHOR}{id}").as_str()).finish()
}

/// 群行（panel GroupRow）：主名=群名，chip=N 人，预览=cwd 末段。
fn render_group_row(
    group: &Group,
    roles_by_agent: &HashMap<String, Role>,
    app: &AppContext,
    appearance: &Appearance,
    selected: bool,
    id: String,
    drag: Option<&RosterRowDrag>,
    unread: usize,
) -> Box<dyn Element> {
    let project = group
        .cwd
        .rsplit('/')
        .find(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| group.cwd.clone());
    let member_count = group.members.len();
    // 群 mood = 成员 agent 名下会话里最紧急的一档（panel moodOfGroup 的最小版）。
    // 座位键 `Claude::角色` 的品牌段是 Claude，mood 按基名认领。
    let mood = group
        .members
        .iter()
        .filter_map(|m| {
            cli_agent_for_id(seat_base(m.agent_id.as_str()))
                .map(|agent| (agent, m.agent_id.as_str()))
        })
        .map(|(agent, key)| agent_session_mood(app, agent, key))
        .max_by_key(|mood| match mood {
            RosterMood::Idle => 0,
            RosterMood::Working => 1,
            RosterMood::Waiting => 2,
            RosterMood::Failed => 3,
        })
        .unwrap_or(RosterMood::Idle);
    render_roster_row(
        || {
            let face = render_group_face(group, roles_by_agent, mood, appearance);
            if !selected {
                return face;
            }
            // 选中群行：脸右侧浮现删除钮（panel removeGroup 的紧凑等价）。
            let gid = group.id.as_str().to_string();
            Flex::row()
                .with_spacing(ROSTER_FACE_TEXT_GAP) // 8px，与头像-文字间距一致
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(face)
                .with_child(render_group_delete_button(gid, appearance))
                .with_main_axis_size(MainAxisSize::Min)
                .finish()
        },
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
        drag,
        unread,
        no_row_trailing,
    )
}

/// `render_roster_row` 的「无右端控件」占位（群行不需要展开钮）。
fn no_row_trailing() -> Option<Box<dyn Element>> {
    None
}

/// 选中群行的删除钮。按钮回调只有 EventContext/&AppContext（无 ViewHandle 更新能力），
/// 故走 typed action → LeftPanelView.handle_action 的既有链。
fn render_group_delete_button(group_id: String, appearance: &Appearance) -> Box<dyn Element> {
    let theme = appearance.theme();
    let state: MouseStateHandle = Default::default();
    // 默认态用 sub_text_color（低饱和度灰色），不抢眼
    let icon_color = theme.sub_text_color(theme.background());
    icon_button_with_color(appearance, icons::Icon::Trash, false, state, icon_color)
        .build()
        .on_click(move |ctx, _, _| {
            ctx.dispatch_typed_action(LeftPanelAction::DeleteGroup(group_id.clone()));
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
}

/// 发言身份钮：明说「现在是以谁的身份在说」。作者必须是该群在册成员
/// （契约侧 `Group::has_member` 会拒非成员），所以这里只在成员名单里轮转，
/// 展示键的尾段（`{agent}::{bot名}` → bot 名），与列表其余地方的认领口径一致。
fn render_group_author_toggle(
    group_id: String,
    author: String,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let shown = author.rsplit("::").next().unwrap_or(author.as_str());
    let anchor_key = group_id.clone();
    let state: MouseStateHandle = Default::default();
    SavePosition::new(
        Hoverable::new(state, move |state| {
            let mut box_ = Container::new(
                Text::new(format!("以 {shown} 发言"), appearance.ui_font_family(), 11.)
                    .with_color(theme.sub_text_color(theme.background()).into_solid())
                    .finish(),
            )
            .with_padding_left(5.)
            .with_padding_right(5.)
            .with_padding_top(1.)
            .with_padding_bottom(1.)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(ROSTER_CHIP_RADIUS)));
            if state.is_hovered() || state.is_clicked() {
                box_ = box_.with_background(internal_colors::fg_overlay_2(theme));
            }
            box_.finish()
        })
        .with_cursor(Cursor::PointingHand)
        .on_click(move |ctx, _, _| {
            ctx.dispatch_typed_action(LeftPanelAction::CycleGroupAuthor(group_id.clone()));
        })
        .finish(),
        format!("{GROUP_AUTHOR_ANCHOR}{anchor_key}").as_str(),
    )
    .finish()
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

impl LeftPanelView {
    /// ＋ 新建弹层（panel AddSeatDialog/CreateGroupForm 的等价式）：覆盖名单区、点外部取消。
    /// Modal 三段式（head/body/actions）。角色走两步流程（PickAgent→PickRole→NewRoleForm），
    /// 群为单页表单（chip-toggle 成员）。真源状态在 LeftPanelView，这里只按步骤分叉渲染。
    fn render_create_form(&self, appearance: &Appearance, app: &AppContext) -> Box<dyn Element> {
        let Some(kind) = *self.create_form.borrow() else {
            return Empty::new().finish();
        };
        let theme = appearance.theme();
        let font = appearance.ui_font_family();

        // head 标题随形态/步骤而变（panel modal-head）；改名模式覆盖为「重命名」。
        // 「添加座位」不再作为任何一屏的标题——座位是渲染层偏好（panel-bk 的
        // `UiStore.tsx` localStorage），产品语义是「角色 agent」。
        let renaming = self.rename_target.borrow().is_some();
        let title: &'static str = if renaming {
            "重命名"
        } else {
            match kind {
                CreateKind::Group => "新建群组",
                CreateKind::Role => match *self.create_step.borrow() {
                    Some(CreateStep::NewRoleForm) => "新建 bot",
                    Some(CreateStep::PickBot) => "新建 bot",
                    Some(CreateStep::PickRole) => "为已有 bot 开工",
                    _ => "选可驱动的 agent",
                },
            }
        };

        // ── head：左标题 + 右 × 关闭钮，下方发丝线（panel .modal-head）──
        let close_btn = {
            let state = MouseStateHandle::default();
            Hoverable::new(state, move |st| {
                let mut c = Container::new(
                    ConstrainedBox::new(
                        panelui::elements::Icon::new(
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
            CreateKind::Group => self.build_group_body(appearance, app),
            CreateKind::Role => match *self.create_step.borrow() {
                Some(CreateStep::PickAgent) => self.build_pick_agent_body(appearance, app),
                Some(CreateStep::PickBot) => self.build_pick_bot_body(appearance),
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

    /// 步骤「选可驱动 agent」：agent 列表 + 名下已占座位数（panel dock-pick-list）。
    /// 座位数按 `SessionRoleModel` 的认领键统计——它是进程内唯一座位真源；
    /// 旧口径拿 `role.id.split("::")` 计数，而角色主键与 agent 无关（uuid），恒为 0。
    fn build_pick_agent_body(
        &self,
        appearance: &Appearance,
        app: &AppContext,
    ) -> Vec<Box<dyn Element>> {
        let theme = appearance.theme();
        let font = appearance.ui_font_family();
        let seat_keys: Vec<String> =
            crate::ai::agent_group::bindings::SessionRoleModel::handle(app)
                .read(app, |m, _| m.bindings())
                .into_iter()
                .map(|(_, key)| key)
                .collect();
        let mut out: Vec<Box<dyn Element>> = Vec::new();
        out.push(render_step_back(
            "回到 bot 列表",
            Some(LeftPanelAction::BackToPickRole),
            appearance,
        ));
        for agent in enum_iterator::all::<crate::terminal::cli_agent::CLIAgent>() {
            if matches!(agent, crate::terminal::CLIAgent::Unknown) {
                continue;
            }
            let key = agent.to_serialized_name();
            let seats = seat_keys.iter().filter(|k| seat_base(k) == key).count();
            out.push(render_agent_pick_row(agent, seats, appearance, theme, font));
        }
        out
    }

    /// ＋ 菜单 bot 项的二级屏（截图里 bot 带 ›）：两条路——新建一个 bot，或给已有 bot
    /// 开一条会话。内部实体仍叫 Role/AgentId，界面口径是 bot。
    fn build_pick_bot_body(&self, appearance: &Appearance) -> Vec<Box<dyn Element>> {
        let mut out: Vec<Box<dyn Element>> = Vec::new();
        out.push(render_bot_option_row(
            icons::Icon::Plus,
            "新建 bot",
            "给它名字、描述、人设，之后随时开工",
            LeftPanelAction::SwitchToNewRoleForm,
            "new",
            appearance,
        ));
        out.push(render_bot_option_row(
            icons::Icon::Terminal,
            "为已有 bot 开工",
            "挑一个 bot，再挑跑它的 agent",
            LeftPanelAction::OpenRolePicker,
            "start",
            appearance,
        ));
        out
    }

    /// 步骤「选已有角色」：列**全部**角色，不按 agent 过滤（角色是独立实体，
    /// 对齐 panel-bk `store.ts:544`；绑到哪个 agent 是下一步的事）。
    fn build_pick_role_body(&self, appearance: &Appearance) -> Vec<Box<dyn Element>> {
        let font = appearance.ui_font_family();
        let theme = appearance.theme();
        let roles = self.roster_snapshot();
        let mut out: Vec<Box<dyn Element>> = Vec::new();
        out.push(render_step_back(
            "新建一个 bot",
            Some(LeftPanelAction::SwitchToNewRoleForm),
            appearance,
        ));
        for role in &roles {
            out.push(render_existing_role_row(role, appearance, theme, font));
        }
        if roles.is_empty() {
            out.push(empty_hint("还没有 bot · 点上方新建一个", appearance));
        }
        out
    }

    /// 步骤②b：新建角色表单（名字/描述/人设/颜色 chip）。
    fn build_role_form_body(&self, appearance: &Appearance) -> Vec<Box<dyn Element>> {
        let theme = appearance.theme();
        let font = appearance.ui_font_family();
        let label_color = theme.sub_text_color(theme.background()).into_solid();
        let mut out: Vec<Box<dyn Element>> = Vec::new();
        out.push(render_step_back(
            "回到已有 bot",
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
        let model = self.role_model_editor.borrow().clone();
        let persona = self.role_persona_editor.borrow().clone();
        if let (Some(name), Some(desc), Some(model), Some(persona)) = (name, desc, model, persona) {
            out.push(field("bot 名字", &name, FORM_FIELD_HEIGHT));
            out.push(field("能力描述（可留空）", &desc, FORM_FIELD_HEIGHT));
            out.push(field("模型（可留空）", &model, FORM_FIELD_HEIGHT));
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
        for (idx, color) in panel_agent_group::contract::ROLE_COLORS.iter().enumerate() {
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
        // magpie 路由组选择器（可选）
        let current_route = self.role_magpie_route.borrow().clone();
        let routes = load_magpie_routes();
        if !routes.is_empty() {
            out.push(
                Container::new(
                    Text::new("magpie 路由组（可选）", font, 12.)
                        .with_color(label_color)
                        .finish(),
                )
                .finish(),
            );
            let mut route_chips = Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(8.)
                .with_main_axis_size(MainAxisSize::Min);
            // "无" 选项
            let none_state = MouseStateHandle::default();
            let none_picked = current_route.is_none();
            let none_chip = Hoverable::new(none_state, move |st| {
                let mut c = Container::new(
                    ConstrainedBox::new(
                        Align::new(
                            Text::new("无", font, 12.)
                                .with_color(if none_picked {
                                    theme.accent().into_solid()
                                } else {
                                    label_color
                                })
                                .finish(),
                        )
                        .finish(),
                    )
                    .with_height(28.)
                    .finish(),
                )
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
                .with_border(Border::all(1.).with_border_fill(theme.surface_3()))
                .with_uniform_padding(8.);
                if none_picked || st.is_hovered() {
                    c = c.with_background(internal_colors::fg_overlay_1(theme));
                }
                c.finish()
            })
            .with_cursor(Cursor::PointingHand)
            .on_click(move |ctx, _, _| {
                ctx.dispatch_typed_action(LeftPanelAction::PickMagpieRoute(None));
            })
            .finish();
            route_chips.add_child(none_chip);
            for (route_id, route_name) in &routes {
                let chip_state = MouseStateHandle::default();
                let picked = current_route.as_deref() == Some(route_id.as_str());
                let rid = route_id.clone();
                let rname = route_name.clone();
                let chip = Hoverable::new(chip_state, move |st| {
                    let mut c = Container::new(
                        ConstrainedBox::new(
                            Align::new(
                                Text::new(rname.clone(), font, 12.)
                                    .with_color(if picked {
                                        theme.accent().into_solid()
                                    } else {
                                        label_color
                                    })
                                    .finish(),
                            )
                            .finish(),
                        )
                        .with_height(28.)
                        .finish(),
                    )
                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
                    .with_border(Border::all(1.).with_border_fill(theme.surface_3()))
                    .with_uniform_padding(8.);
                    if picked || st.is_hovered() {
                        c = c.with_background(internal_colors::fg_overlay_1(theme));
                    }
                    c.finish()
                })
                .with_cursor(Cursor::PointingHand)
                .on_click(move |ctx, _, _| {
                    ctx.dispatch_typed_action(LeftPanelAction::PickMagpieRoute(Some(rid.clone())));
                })
                .finish();
                route_chips.add_child(chip);
            }
            out.push(route_chips.finish());
        }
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
                                    Text::new(format!("开工并保存 · {}", label), font, 13.)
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
    fn build_group_body(&self, appearance: &Appearance, app: &AppContext) -> Vec<Box<dyn Element>> {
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
            out.push(field("群组名", &name, FORM_FIELD_HEIGHT));
            out.push(field("工作目录", &cwd, FORM_FIELD_HEIGHT));
        }
        let checked = self.member_checked.borrow().clone();
        // 计数按契约上限（`MEMBER_LIMIT`）夹住：勾选集合是用户可点出来的状态，
        // 超出上限时字面写「13，最多 10 个」是自相矛盾的假文案（真拦在写盘那步）。
        let total = checked.len().min(panel_agent_group::contract::MEMBER_LIMIT);
        out.push(
            Container::new(
                Text::new(
                    format!(
                        "成员（{total}/{}，只能选可驱动的 agent）",
                        panel_agent_group::contract::MEMBER_LIMIT
                    ),
                    font,
                    12.,
                )
                .with_color(label_color)
                .finish(),
            )
            .finish(),
        );
        // panel `.member-picker`：chip 胶囊流式换行。panelui Flex 不 wrap，按每行 3 个分行铺。
        const CHIPS_PER_ROW: usize = 3;
        // 候选 = 内置枚举（去掉 `Unknown` 这个占位值）**并上**当前有活跃会话、但序列化名
        // 不在枚举里的 agent（用户自配的 CLI）。只列枚举会把 `gemini` 这类真实存在的
        // agent 整类排除在建群成员之外。
        let mut chip_keys: Vec<String> =
            enum_iterator::all::<crate::terminal::cli_agent::CLIAgent>()
                .filter(|agent| !matches!(agent, crate::terminal::cli_agent::CLIAgent::Unknown))
                .map(|agent| agent.to_serialized_name())
                .collect();
        use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
        for key in CLIAgentSessionsModel::as_ref(app)
            .all_sessions()
            .filter_map(|s| {
                let name = s.agent.to_serialized_name();
                (!name.is_empty() && cli_agent_for_id(&name).is_none()).then_some(name)
            })
        {
            if !chip_keys.contains(&key) {
                chip_keys.push(key);
            }
        }
        for row_keys in chip_keys.chunks(CHIPS_PER_ROW) {
            let mut chips = Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(8.);
            for key in row_keys {
                let agent = crate::terminal::CLIAgent::from_serialized_name(key);
                let on = checked.contains(key);
                chips.add_child(render_member_chip(agent, key.clone(), on, appearance));
            }
            out.push(chips.finish());
        }
        out
    }
}

/// 步骤内「← 回退」链接行（panel AddSeatDialog 的 "← 换 agent"）。`back=true` 时可点，
/// 触发 `action`；`false` 时仅作标题提示（第一步无回退目标）。
/// ＋ 弹层二级屏选项行的锚点前缀（后接选项尾段：new/start）。
pub const CREATE_BOT_OPTION_ANCHOR: &str = "left_panel:create_bot_option:";

/// 二级屏的一条选项：图标 + 主名 + 副说明 + 右端 ›，整行可点。
/// 事件走 `Hoverable::on_mouse_down`（同名单行的根因口径：无可聚焦视图时
/// EventHandler 收不到按下）。锚点供驱动定位与真点击。
fn render_bot_option_row(
    icon: icons::Icon,
    label: &'static str,
    hint: &'static str,
    action: LeftPanelAction,
    anchor_tail: &'static str,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let font = appearance.ui_font_family();
    let state: MouseStateHandle = Default::default();
    let row = Hoverable::new(state, move |st| {
        let body = Flex::row()
            .with_spacing(8.)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                ConstrainedBox::new(
                    icon.to_panelui_icon(theme.sub_text_color(theme.background()))
                        .finish(),
                )
                .with_height(ROSTER_CHILD_ICON_SIZE)
                .with_width(ROSTER_CHILD_ICON_SIZE)
                .finish(),
            )
            .with_child(
                Flex::column()
                    .with_spacing(2.)
                    .with_child(
                        Text::new(label, font, 13.)
                            .with_style(Properties::default().weight(Weight::Semibold))
                            .with_color(theme.foreground().into_solid())
                            .finish(),
                    )
                    .with_child(
                        Text::new(hint, font, 11.)
                            .with_color(theme.sub_text_color(theme.background()).into_solid())
                            .finish(),
                    )
                    .with_main_axis_size(MainAxisSize::Min)
                    .finish(),
            )
            .with_child(Shrinkable::new(1., Empty::new().finish()).finish())
            .with_child(
                ConstrainedBox::new(
                    icons::Icon::ChevronRight
                        .to_panelui_icon(theme.hint_text_color(theme.background()))
                        .finish(),
                )
                .with_height(14.)
                .with_width(14.)
                .finish(),
            )
            .with_main_axis_size(MainAxisSize::Max)
            .finish();
        let mut c = Container::new(body)
            .with_padding_left(8.)
            .with_padding_right(8.)
            .with_padding_top(7.)
            .with_padding_bottom(7.)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.)))
            .with_border(Border::all(1.).with_border_fill(theme.surface_3()));
        if st.is_hovered() || st.is_clicked() {
            c = c.with_background(internal_colors::fg_overlay_2(theme));
        }
        c.finish()
    })
    .with_cursor(Cursor::PointingHand)
    .on_mouse_down(move |ctx, _, _| ctx.dispatch_typed_action(action.clone()))
    .finish();
    SavePosition::new(
        row,
        format!("{CREATE_BOT_OPTION_ANCHOR}{anchor_tail}").as_str(),
    )
    .finish()
}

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
    theme: &panel_core::ui::theme::PanelTheme,
    font: panelui::fonts::FamilyId,
) -> Box<dyn Element> {
    let key = agent.to_serialized_name();
    let hover_state = MouseStateHandle::default();
    Hoverable::new(hover_state, move |st| {
        // OMJF-00000：无授权品牌的 agent（Hermes/Vibe）**不画脸**，只留同尺寸空槽
        // 对齐文字——此前 `unwrap_or_else(ghost_seal_face(agent_ghost_seal(..)))`
        // 会给它现造一个散列换色剪影，属于冒充。挑选列表无角色上下文，色传 None
        // → 吃主题主文字色（不临时散列造身份色，R-1）。
        let face = brand_face(agent, None, FACE_SIZE, appearance).unwrap_or_else(|| {
            ConstrainedBox::new(Empty::new().finish())
                .with_width(FACE_SIZE)
                .with_height(FACE_SIZE)
                .finish()
        });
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

/// 步骤②：某已有角色行（真品牌 logo 脸 + 名字），点击=直接坐下。
fn render_existing_role_row(
    role: &Role,
    appearance: &Appearance,
    theme: &panel_core::ui::theme::PanelTheme,
    font: panelui::fonts::FamilyId,
) -> Box<dyn Element> {
    let role_id = role.id.as_str().to_string();
    let role_name = role.name.clone();
    let role_ref = role.clone();
    let hover_state = MouseStateHandle::default();
    Hoverable::new(hover_state, move |st| {
        // 与名单角色行同口径：脸取该角色绑定的 agent 品牌 logo，无授权资产则不画。
        let face = render_role_face(
            &role_ref,
            cli_agent_for_id(role_ref.id.as_str()),
            RosterMood::Idle,
            appearance,
        );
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
        ctx.dispatch_typed_action(LeftPanelAction::SeatRoleWithAgent(role_id.clone()));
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
    // 与群格脸同一个 `identity_display_color`、同一个键原文做输入，
    // 否则同一成员在格子里和在 chip 上是两种颜色——那是两处真相。
    let _ = agent;
    let dot_color = role_color_fill(identity_display_color(seat_base(&key), None));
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
/// 手动序载体：`<data_dir>/agent_group/roster_order.json`（panel localStorage ORDER_KEY
/// 的文件等价式——cute 的名单真相本来就是文件载体，不另开存储通道）。
fn roster_order_path() -> PathBuf {
    panel_core::paths::data_dir()
        .join("agent_group")
        .join("roster_order.json")
}

fn load_roster_order() -> Option<Vec<String>> {
    let raw = std::fs::read_to_string(roster_order_path()).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_roster_order(order: &[String]) {
    let path = roster_order_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match serde_json::to_vec_pretty(order) {
        Ok(bytes) => {
            if let Err(e) = std::fs::write(&path, bytes) {
                log::warn!("名单手动序落盘失败 {}：{}", path.display(), e);
            }
        }
        Err(e) => log::warn!("名单手动序序列化失败：{e}"),
    }
}

fn roster_pins_path() -> PathBuf {
    panel_core::paths::data_dir()
        .join("agent_group")
        .join("roster_pins.json")
}

fn load_roster_pins() -> Vec<String> {
    let raw = std::fs::read_to_string(roster_pins_path()).unwrap_or_default();
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_roster_pins(pins: &[String]) {
    let path = roster_pins_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match serde_json::to_vec_pretty(pins) {
        Ok(bytes) => {
            if let Err(e) = std::fs::write(&path, bytes) {
                log::warn!("名单钉住表落盘失败 {}：{}", path.display(), e);
            }
        }
        Err(e) => log::warn!("名单钉住表序列化失败：{e}"),
    }
}

/// panel SidebarLists onRowDrop 同款：以可见序为底，源摘出后插到目标前/后。
fn splice_roster_order(base: &[String], source: &str, target: &str, before: bool) -> Vec<String> {
    let mut base: Vec<String> = base.to_vec();
    if let Some(from) = base.iter().position(|k| k == source) {
        base.remove(from);
    }
    match base.iter().position(|k| k == target) {
        Some(at) => {
            let at = if before { at } else { at + 1 };
            base.insert(at, source.to_string());
        }
        None => base.push(source.to_string()),
    }
    base
}

/// 行拖拽落点数据（DropTargetData）：键 = 角色/群 id。
#[derive(Debug)]
struct RosterRowDropTargetData {
    key: String,
}

impl panelui::elements::DropTargetData for RosterRowDropTargetData {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// 名单行的拖拽接线参数（共享状态 + 当前手动序）。
struct RosterRowDrag {
    state: DraggableState,
    order: Vec<String>,
}

/// 虚拟组头（panel `.ob-head`）：细体标签 + 右端计数；warn 档取等待色。
fn roster_head(label: &str, count: usize, appearance: &Appearance, warn: bool) -> Box<dyn Element> {
    let theme = appearance.theme();
    let text_color = if warn {
        ColorU::new(0xc2, 0x80, 0x00, 0xff)
    } else {
        theme.sub_text_color(theme.background()).into_solid()
    };
    Container::new(
        Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                Text::new(label.to_string(), appearance.ui_font_family(), 12.)
                    .with_color(text_color)
                    .finish(),
            )
            .with_child(Shrinkable::new(1., Empty::new().finish()).finish())
            .with_child(
                Text::new(count.to_string(), appearance.ui_font_family(), 12.)
                    .with_color(text_color)
                    .finish(),
            )
            .finish(),
    )
    .with_uniform_padding(4.)
    .finish()
}

/// 名单渲染的派生量（截图对齐：bot 行的「N 个需要你」、展开态的主聊天与消息摘要）。
/// 每一项都必须来自真实载体/会话；没有来源的字段由渲染侧**不画**，不填假值。
struct RosterDerived<'a> {
    /// 角色 id → 待接单任务数（`bot_needs_you`）。
    needs_you: &'a HashMap<String, usize>,
    /// 角色 id → 会话最后活动时间（毫秒）；缺 = 无真实时间戳 → 不画相对时间。
    last_active: &'a HashMap<String, i64>,
    /// bot 名 → 最近 4 条群消息摘要（正文, 毫秒），按时间倒序。
    bot_messages: &'a HashMap<String, Vec<(String, i64)>>,
    /// 展开的 bot 行 id。
    expanded: &'a HashSet<String>,
}

fn render_roster(
    roles: &[Role],
    groups: &[Group],
    group_errors: &[String],
    app: &AppContext,
    appearance: &Appearance,
    query: &str,
    selected_id: Option<&str>,
    drag: Option<RosterRowDrag>,
    visible_keys_out: &mut Vec<String>,
    unread: &RosterUnread,
    pins: &[String],
    head_counts_out: &mut (usize, usize),
    tasks_block: Option<Box<dyn Element>>,
    handoff_proposals: &[crate::ai::blocklist::orchestration_events::HandoffProposal],
    derived: &RosterDerived<'_>,
    chat_block: Option<Box<dyn Element>>,
    #[cfg(feature = "task_handoff")] offer_tasks: Option<TaskBoard>,
) -> Box<dyn Element> {
    // 展开块在行循环后追加，先留在这里（Box 只能 move 一次）。
    let mut tasks_block = tasks_block;
    let mut chat_block = chat_block;
    // 群成员脸要认领角色色（panel GroupAvatar：seat→role→color）。座位认领键的形态是
    // `{agent}::{角色名}`（`role_session_key`/U4a send_message 同法），所以索引必须按
    // **角色名**建；按 `role.id` 建在角色主键改成 uuid 后恒查不中，成员脸全部回落品牌色。
    // 兼容历史 `{agent}::{role_id}` 形态：那种键的尾段就是 id，同表里共存。
    let mut roles_by_agent: HashMap<String, Role> = HashMap::new();
    for role in roles {
        roles_by_agent
            .entry(role.name.clone())
            .or_insert_with(|| role.clone());
        roles_by_agent
            .entry(role.id.as_str().to_string())
            .or_insert_with(|| role.clone());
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
    // 坏档如实展示（三态：读失败 ≠ 没有群）；有错误时保留的是旧快照，行照常渲染。
    for reason in group_errors {
        column.add_child(empty_hint(format!("群组文件有问题：{reason}"), appearance));
    }
    if roles.is_empty() && groups.is_empty() && group_errors.is_empty() {
        column.add_child(empty_hint(
            "还没有 bot 或群组 · 在 data_dir()/agent_group/{roles,groups}/ 放 .md 定义",
            appearance,
        ));
    }

    enum RosterEntry {
        Role(Role),
        Group(Group),
    }
    struct EntryMeta {
        working: bool,
        waiting: bool,
    }
    let mut entries: Vec<(String, EntryMeta, RosterEntry)> = Vec::new();
    for role in roles {
        if !matches(&role.name, Some(&role.description)) {
            continue;
        }
        let mood = cli_agent_for_id(role.id.as_str())
            .map(|agent| agent_session_mood(app, agent, role.id.as_str()))
            .unwrap_or(RosterMood::Idle);
        entries.push((
            role.name.clone(),
            EntryMeta {
                working: matches!(mood, RosterMood::Working),
                waiting: matches!(mood, RosterMood::Waiting),
            },
            RosterEntry::Role(role.clone()),
        ));
    }
    // 群行：文件载体是真源（U4b），名字寻址消费者已接好（U4a）——这里补 UI 侧闭环。
    // 同 id 只画一次；绑定键 = 「群名@cwd末段」（AgentId 契约允许 @，与会话序列化名对齐）。
    let mut seen_group_ids: HashSet<String> = HashSet::new();
    for group in groups {
        if !seen_group_ids.insert(group.id.as_str().to_string()) {
            continue;
        }
        if !matches(&group.display_name, None) {
            continue;
        }
        let mood = group
            .members
            .iter()
            .filter_map(|m| {
                cli_agent_for_id(seat_base(m.agent_id.as_str()))
                    .map(|agent| (agent, m.agent_id.as_str()))
            })
            .map(|(agent, member_key)| agent_session_mood(app, agent, member_key))
            .max_by_key(|mood| match mood {
                RosterMood::Idle => 0,
                RosterMood::Working => 1,
                RosterMood::Waiting => 2,
                RosterMood::Failed => 3,
            })
            .unwrap_or(RosterMood::Idle);
        entries.push((
            group.display_name.clone(),
            EntryMeta {
                working: matches!(mood, RosterMood::Working),
                waiting: matches!(mood, RosterMood::Waiting),
            },
            RosterEntry::Group(group.clone()),
        ));
    }
    if !needle.is_empty() && entries.is_empty() {
        let msg = format!("没有匹配「{}」的 bot 或群组", query.trim());
        column.add_child(empty_hint(msg, appearance));
    }
    // 钉住最前（panel rank：pins → 0，两档通用），其余维持自动序。
    let pinned = |name: &str, key: &str| pins.iter().any(|k| k == name || k == key);
    entries.sort_by(|(name_a, a, e_a), (name_b, b, e_b)| {
        let ka = match e_a {
            RosterEntry::Role(r) => r.id.as_str(),
            RosterEntry::Group(g) => g.id.as_str(),
        };
        let kb = match e_b {
            RosterEntry::Role(r) => r.id.as_str(),
            RosterEntry::Group(g) => g.id.as_str(),
        };
        pinned(name_a, ka)
            .cmp(&pinned(name_b, kb))
            .reverse()
            .then_with(|| b.working.cmp(&a.working))
            .then_with(|| name_a.cmp(name_b))
    });
    // manual 档：钉住最前，其余完全按拖出来的顺序（panel SidebarLists.tsx:397 同款；
    // 未知 id（新建/刚解锁）沉底，等首次拖动自然并入）。
    if let Some(order) = drag.as_ref().map(|d| d.order.clone()) {
        if !order.is_empty() {
            let pos = |key: &str| order.iter().position(|k| k == key).unwrap_or(order.len());
            entries.sort_by(|(name_a, _, a), (name_b, _, b)| {
                let ka = match a {
                    RosterEntry::Role(r) => r.id.as_str(),
                    RosterEntry::Group(g) => g.id.as_str(),
                };
                let kb = match b {
                    RosterEntry::Role(r) => r.id.as_str(),
                    RosterEntry::Group(g) => g.id.as_str(),
                };
                pinned(name_a, ka)
                    .cmp(&pinned(name_b, kb))
                    .reverse()
                    .then_with(|| pos(ka).cmp(&pos(kb)))
                    .then_with(|| name_a.cmp(name_b))
            });
        }
    }
    // 截图口径是「Bots」段在上、「群组」段在下，两段各自有序、互不穿插。上面的排序是
    // 一张混合名单（钉住/活跃优先 + 名字序），直接渲染会让群行夹在 bot 行中间，
    // 于是再按「是否群行」做一次稳定排序：段内顺序完全保留，只把两段分开。
    entries.sort_by(|(_, _, a), (_, _, b)| match (a, b) {
        (RosterEntry::Group(_), RosterEntry::Role(_)) => std::cmp::Ordering::Greater,
        (RosterEntry::Role(_), RosterEntry::Group(_)) => std::cmp::Ordering::Less,
        _ => std::cmp::Ordering::Equal,
    });
    // 可见序快照 = 最终显示序（manual 档排序之后）：drop 以此为底，即拖即所见
    // （panel onRowDrop 同源）。
    *visible_keys_out = entries
        .iter()
        .map(|(_, _, entry)| match entry {
            RosterEntry::Role(role) => role.id.as_str().to_string(),
            RosterEntry::Group(group) => group.id.as_str().to_string(),
        })
        .collect();
    // 虚拟组头（panel SidebarLists.tsx:508-515）：空查询且有行时，未读总数 /
    // 等待数 >0 各出一条计数头；搜索时压掉（过滤结果自己就是答案）。
    if needle.is_empty() && !entries.is_empty() {
        let unread_total: usize = entries
            .iter()
            .map(|(_, _, entry)| match entry {
                RosterEntry::Role(role) => unread.get(role.id.as_str()).copied().unwrap_or(0),
                RosterEntry::Group(group) => unread.get(group.id.as_str()).copied().unwrap_or(0),
            })
            .sum();
        let waiting_count =
            entries.iter().filter(|(_, meta, _)| meta.waiting).count() + handoff_proposals.len();
        *head_counts_out = (unread_total, waiting_count);
        if unread_total > 0 {
            column.add_child(roster_head("未读", unread_total, appearance, false));
        }
        if waiting_count > 0 {
            column.add_child(roster_head("等你处理", waiting_count, appearance, true));
        }
    }
    let row_drag = drag.as_ref().map(|d| RosterRowDrag {
        state: d.state.clone(),
        order: d.order.clone(),
    });
    // 分区标题（截图口径）：bot 段标题「Bots」带 🔍 与 ＋，群组段标题「群组」带 ＋。
    // 标题只在**该段真有行**时出现——空段挂标题等于给用户一个点不开的入口。
    let mut bots_headed = false;
    let mut groups_headed = false;
    for (_, _, entry) in entries {
        match &entry {
            RosterEntry::Role(_) if !bots_headed => {
                bots_headed = true;
                column.add_child(roster_section_head(
                    "Bots",
                    true,
                    appearance,
                    Some(LeftPanelAction::OpenCreate),
                ));
            }
            RosterEntry::Group(_) if !groups_headed => {
                if bots_headed {
                    column.add_child(roster_section_divider(appearance));
                }
                groups_headed = true;
                column.add_child(roster_section_head(
                    "群组",
                    false,
                    appearance,
                    Some(LeftPanelAction::SwitchCreateKind(CreateKind::Group)),
                ));
            }
            _ => {}
        }
        let row_unread = match &entry {
            RosterEntry::Role(role) => unread.get(role.id.as_str()).copied().unwrap_or(0),
            RosterEntry::Group(group) => unread.get(group.id.as_str()).copied().unwrap_or(0),
        };
        match entry {
            RosterEntry::Role(role) => {
                let rid = role.id.as_str().to_string();
                // 选中即展开（截图里选中的 bot 就带子项），› 可再单独展开/收起。
                let expanded =
                    derived.expanded.contains(rid.as_str()) || selected_id == Some(rid.as_str());
                column.add_child(render_role_row(
                    &role,
                    app,
                    appearance,
                    selected_id == Some(role.id.as_str()),
                    rid.clone(),
                    row_drag.as_ref(),
                    row_unread,
                    derived.needs_you.get(rid.as_str()).copied().unwrap_or(0),
                    expanded,
                ));
                if expanded {
                    column.add_child(render_bot_main_chat_row(&role, derived, appearance));
                    if let Some(messages) = derived.bot_messages.get(role.name.as_str()) {
                        for (body, millis) in messages {
                            column.add_child(render_bot_message_row(
                                &role, body, *millis, appearance,
                            ));
                        }
                    }
                }
            }
            RosterEntry::Group(group) => {
                column.add_child(render_group_row(
                    &group,
                    &roles_by_agent,
                    app,
                    appearance,
                    selected_id == Some(group.id.as_str()),
                    group.id.as_str().to_string(),
                    row_drag.as_ref(),
                    row_unread,
                ));
                // 选中群的展开块紧跟该行（panel GroupView 展开态的紧凑等价）。
                if selected_id == Some(group.id.as_str()) {
                    if let Some(block) = tasks_block.take() {
                        column.add_child(block);
                    }
                    if let Some(block) = chat_block.take() {
                        column.add_child(block);
                    }
                }
                // U5 提议闸：该群成员被交接点名的待确认卡，紧跟群行（不要求选中——
                // 提议是「等你处理」，藏在选中态后面就失去提醒意义）。
                for proposal in handoff_proposals.iter().filter(|p| {
                    group
                        .members
                        .iter()
                        .any(|m| m.agent_id.as_str() == p.target_token)
                }) {
                    column.add_child(render_handoff_card(proposal, appearance));
                    #[cfg(feature = "task_handoff")]
                    if selected_id == Some(group.id.as_str())
                        && group.display_name == proposal.group_name
                    {
                        use crate::ai::blocklist::BlocklistAIHistoryModel;
                        let history = BlocklistAIHistoryModel::as_ref(app);
                        if let (Some(board), Some(target)) = (
                            &offer_tasks,
                            history.conversation_id_for_agent_id(&proposal.target_token),
                        ) {
                            if history.terminal_view_id_for_conversation(&target).is_some() {
                                for task in
                                    board.tasks_in_group(&group.id).into_iter().filter(|t| {
                                        t.status == TaskStatus::Pending
                                            && t.session_id.is_none()
                                            && board.prerequisites_complete(&t.id)
                                    })
                                {
                                    use panel_agent_group::tasks_file::{dispatch, task_filename};
                                    let path = crate::ai::agent_group::tasks_dir()
                                        .join(task_filename(&task.title, task.id.as_str()));
                                    let Ok(snapshot) = dispatch::read(&path) else {
                                        continue;
                                    };
                                    if snapshot.task.id != task.id
                                        || snapshot.task.group_id.as_ref() != Some(&group.id)
                                        || snapshot.task.status != TaskStatus::Pending
                                        || snapshot.task.session_id.is_some()
                                        || snapshot.attribution.as_ref().is_some_and(|a| {
                                            matches!(
                                                a.phase,
                                                dispatch::Phase::Accepted
                                                    | dispatch::Phase::Finished
                                            )
                                        })
                                    {
                                        continue;
                                    }
                                    let detail = snapshot.task.detail.trim();
                                    if !detail.is_empty() {
                                        let mut chars = detail.chars();
                                        let mut preview: String = chars
                                            .by_ref()
                                            .take(96)
                                            .map(|ch| if ch == '\n' { ' ' } else { ch })
                                            .collect();
                                        if chars.next().is_some() {
                                            preview.push('…');
                                        }
                                        let theme = appearance.theme();
                                        column.add_child(
                                            Text::new(
                                                format!("任务上下文 · {preview}"),
                                                appearance.ui_font_family(),
                                                11.,
                                            )
                                            .with_color(
                                                theme
                                                    .sub_text_color(theme.background())
                                                    .into_solid(),
                                            )
                                            .finish(),
                                        );
                                    }
                                    column.add_child(link_action_row(
                                        format!("确认转交任务「{}」", snapshot.task.title),
                                        appearance.ui_font_family(),
                                        appearance,
                                        LeftPanelAction::ConfirmTaskOffer {
                                            proposal_id: proposal.proposal_id,
                                            task: Box::new(snapshot),
                                            target,
                                        },
                                    ));
                                }
                            }
                        }
                    }
                }
            }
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

/// 读取 magpie 的路由组列表（从 ~/.config/magpie/providers.json）。
/// 返回 (id, name) 列表，只包含有 chat 字段的 provider。
fn load_magpie_routes() -> Vec<(String, String)> {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/Users/caomunian".to_string());
    let path = std::path::PathBuf::from(home).join(".config/magpie/providers.json");
    match std::fs::read_to_string(&path) {
        Ok(content) => {
            match serde_json::from_str::<serde_json::Value>(&content) {
                Ok(json) => {
                    if let Some(providers) = json.get("providers").and_then(|v| v.as_array()) {
                        providers
                            .iter()
                            .filter_map(|p| {
                                let id = p.get("id")?.as_str()?.to_string();
                                let name = p
                                    .get("name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(&id)
                                    .to_string();
                                // 只包含有 chat 字段的 provider（即路由组）
                                if p.get("chat").is_some() {
                                    Some((id, name))
                                } else {
                                    None
                                }
                            })
                            .collect()
                    } else {
                        Vec::new()
                    }
                }
                Err(e) => {
                    log::warn!("解析 magpie providers.json 失败：{}", e);
                    Vec::new()
                }
            }
        }
        Err(e) => {
            log::debug!("读取 magpie providers.json 失败：{}", e);
            Vec::new()
        }
    }
}
