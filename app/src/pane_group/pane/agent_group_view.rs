// Agent Group Chat View — 群聊界面（pm + 多 worker）
//
// 布局：
// ┌─────────────────────────────────────────┐
// │  消息流（头像 + 名字 + 气泡，可滚动）      │
// ├─────────────────────────────────────────┤
// │  输入框（TextInput 包裹 EditorView）      │
// └─────────────────────────────────────────┘
//
// 键盘输入方案：
// 用 `appearance.ui_builder().text_input()` 包裹 EditorView（与 ExecutionProfileEditorView 一致）。
// 该 TextInput 内部用 `ChildView::new(&self.editor)` 渲染编辑器，能正确建立子视图关系，
// 焦点和键盘事件（Enter / Backspace / 字符）都能路由到编辑器。
// on_focus / focus_contents 把焦点转发到 input_editor。

use cute_agent_group::{AgentRole, AgentStatus, MessageChannel, MessageSender};

/// 群时间线最多渲染最近多少条（组播 + 私聊合并后）。
/// 列表没有虚拟滚动，全量渲染会随会话变长线性变卡；配合「滚动保留最新」的产品取向，
/// 只渲染最近一段，历史仍完整落盘。120 ≈ 一屏多页可读窗口，比 300 少约 60% 节点。
const TIMELINE_MESSAGE_LIMIT: usize = 120;

/// 单个成员忙碌时最多排队多少条待处理消息；超出后丢弃最旧的一条。
const MAX_PENDING_TURNS_PER_MEMBER: usize = 20;

/// 单条消息渲染所需的成员展示信息，每帧预算一次，避免逐条消息查 model。
struct MemberRenderInfo {
    name: String,
    title: String,
    is_coordinator: bool,
    role_base: String,
    initial: char,
    /// 成员使用的 harness 类型（"claude" / "openbot" / "codex" ...），用于头像/标识着色。
    harness_type: String,
}

use crate::util::bindings::CustomAction;
use cute_core::ui::appearance::Appearance;
use cuteui::clipboard::ClipboardContent;
use cuteui::elements::{
    resizable_state_handle, Border, ChildAnchor, ClippedScrollStateHandle, ClippedScrollable,
    ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, DispatchEventResult, DragBarSide,
    Empty, EventHandler, Fill, Flex, FormattedTextElement, MainAxisAlignment, MainAxisSize,
    OffsetPositioning, Padding, ParentAnchor, ParentElement, ParentOffsetBounds, Radius,
    Resizable, ResizableStateHandle, SavePosition, ScrollbarWidth, Shrinkable, Stack, Text,
};
use cuteui::fonts::FamilyId;
use cuteui::keymap::FixedBinding;
use cuteui::ui_components::components::UiComponent;
use cuteui::units::IntoPixels;
use cuteui::{
    AppContext, Element, Entity, FocusContext, ModelHandle, SingletonEntity as _, TypedActionView,
    UpdateModel, UpdateView, View, ViewContext, ViewHandle,
};
use pathfinder_geometry::vector::vec2f;
use std::borrow::Cow;
use std::collections::HashMap;

use crate::editor::{
    EditorView, Event as EditorEvent, PlainTextEditorViewAction, PropagateAndNoOpNavigationKeys,
    SingleLineEditorOptions, TextOptions,
};
use crate::menu::{Menu, MenuItem, MenuItemFields};
use crate::pane_group::focus_state::PaneFocusHandle;
use crate::pane_group::pane::agent_group_model::AgentGroupModel;
use crate::pane_group::pane::view;
use crate::pane_group::{BackingView, PaneConfiguration, PaneEvent};
use cute_editor::editor::NavigationKey;

/// 根据回复里的 @ 目标判定消息通道（V3 a2a 路由）+ 返回去重后的目标列表。
///
/// 一次性解析「走哪个通道」和「投递给谁」，供 dispatch 回调调用，避免
/// 内联重算 targets 又与 channel 判定分离导致双写。
///
/// - 0 个 @  → Broadcast（结论/汇报/回复用户），targets 空
/// - 1 个 @  → Direct（a2a 定向私聊），targets=[该目标]
/// - 2+ 个 @ → Broadcast（多目标=群发，避免扇出），targets=[全部]
///   （注：2+ 当前仍按 Broadcast 进群聊；多 @ 私聊扇出由调用方按 targets
///    逐个 push_direct 决定，与 channel 是否为 Direct 解耦——见 dispatch 注释。）
/// - @all    → Broadcast
///
/// sender_id 过滤自指 @（pm 回复里残留 @pm 自己），不算进目标数。
/// 同一目标被 @ 多次只算一个。
fn route_channel(
    mentions: &[String],
    model: &AgentGroupModel,
    sender_id: &str,
) -> (MessageChannel, Vec<String>) {
    let mut targets: Vec<String> = mentions
        .iter()
        .filter_map(|name| model.resolve_recipient(name))
        .filter(|id| id != sender_id)
        .collect();
    targets.sort();
    targets.dedup();
    let channel = match targets.len() {
        1 => MessageChannel::Direct,
        _ => MessageChannel::Broadcast,
    };
    (channel, targets)
}

/// 去掉消息里的围栏和加粗标记，但保留行内 `code`。
/// 群聊里贴代码路径/命令时反引号是信息的一部分，剥掉反而难读；
/// 只剥 ``` 围栏和 ** 加粗（群聊气泡里不需要这些视觉装饰）。
fn strip_markdown(content: &str) -> String {
    content.replace("```", "").replace("**", "")
}

/// 判断回复是否在无脑复读 trigger（典型：「继续」→「继续」）。
/// 提取输入框末尾正在输入的 `@前缀`：最后一个 @ 之后到末尾没有空白字符，才算在打 @。
fn trailing_mention_query(text: &str) -> Option<String> {
    let at = text.rfind('@')?;
    let after = &text[at + 1..];
    if after.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    Some(after.to_string())
}

/// 把输入框末尾的 `@前缀` 替换为 `@插入文本 `。
fn replace_trailing_mention(text: &str, insert: &str) -> String {
    let mut next = match text.rfind('@') {
        Some(at) => text[..at].to_string(),
        None => text.to_string(),
    };
    next.push('@');
    next.push_str(insert);
    next.push(' ');
    next
}

/// 聊天字体大小。
const BODY_FONT_SIZE: f32 = 13.;
/// 成员名字字体大小。
const NAME_FONT_SIZE: f32 = 12.;
/// 头像直径（像素）。
const AVATAR_SIZE: f32 = 28.;
/// 输入框最大高度（像素），超出后内部滚动。
/// 60px ≈ 3 行文本，够用又不抢消息区空间（之前 120px 会超过成员侧栏高度）。
const MAX_INPUT_HEIGHT: f32 = 60.;

/// Agent Group Chat 视图
pub struct AgentGroupView {
    pane_configuration: ModelHandle<PaneConfiguration>,
    focus_handle: Option<PaneFocusHandle>,
    group_name: String,
    model: ModelHandle<AgentGroupModel>,
    /// 聊天输入编辑器（可聚焦，接收键盘事件）。
    input_editor: ViewHandle<EditorView>,
    /// 消息流滚动状态（自动滚到底部）。
    scroll_state: ClippedScrollStateHandle,
    /// 成员侧栏滚动状态（成员多、窗口矮时纵向滚动，不自动滚底）。
    sidebar_scroll_state: ClippedScrollStateHandle,
    /// 成员侧栏可调整宽度状态（拖拽调整宽度，同 workspace left_panel）。
    sidebar_resizable_state: ResizableStateHandle,
    /// 输入框里正在输入的 @ 查询（Some 时展示补全下拉）。
    mention_query: Option<String>,
    /// 当前 @ 补全候选 (插入文本, 展示文案)。
    mention_candidates: Vec<(String, String)>,
    /// 补全下拉当前高亮项。
    mention_selected: usize,
    /// 同时允许在飞的 claude CLI 上限。pm再 @ 后本轮并发不超过此值；
    /// 超出排队而不是直接拒绝，避免用户看到大片 Blocked。
    inflight_semaphore: std::sync::Arc<tokio::sync::Semaphore>,
    /// 取消标志：Stop 按钮 / 关页签时置 true，所有在飞 Runner 检查后自杀。
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// 首次渲染滚底标志：打开页签时展示最新消息，只触发一次。
    initial_scroll_done: std::cell::Cell<bool>,
    /// 消息流选中状态（让聊天内容可选中复制，同 AI block 的做法）。
    message_selection_handle: cuteui::elements::SelectionHandle,
    /// 消息流当前选中文本（SelectableArea 回调捕获；Cmd/Ctrl+C 时写剪贴板）。
    selected_text: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    /// 成员右键菜单（Menu 系统，without_item_action_dispatch 模式同 branch_selector）。
    context_menu: ViewHandle<Menu<AgentGroupAction>>,
    /// 视图根 SavePosition ID：右键菜单按「成员行坐标 - 视图根原点」定位。
    context_menu_position_id: String,
    /// 右键菜单打开标志 + 相对视图根的坐标 + 目标成员 member_id。
    context_menu_open: bool,
    context_menu_position: (f32, f32),
    context_menu_target_member: Option<String>,
    /// 本条消息待发送的截图附件绝对路径（粘贴截图产生，发送后清空）。
    pending_image_paths: Vec<String>,
    /// 成员已在 Working 时，用户/@peer 再点名的排队请求。
    /// key=member_id；当前回合结束后按 FIFO 弹出再开一轮，避免同 session 并行 --resume。
    pending_turns: std::collections::HashMap<String, Vec<(String, Option<String>)>>,
    /// 消息过滤：Some(member_id) 时只显示该成员的消息（需求 2.3）。
    /// 过滤是临时动作，不持久化。
    message_filter: Option<String>,
    /// 已展开的折叠消息 id 集合（System/TaskDispatch 默认折叠，点击展开）。
    /// 折叠状态不持久化：每次进群默认全折叠（PRD 已定）。
    expanded_folded_ids: std::collections::HashSet<String>,
    /// Done 列是否展开全部（需求 1.6，默认截断 10 条）。
    done_expanded: bool,
    /// 用户向上滚动期间未读的新 Error 计数（需求 2.3：不打断滚动，指示区跳数字）。
    /// 用户在底部时新 Error 直接随流出现，计数保持 0。
    unread_error_count: u32,
    /// 最近一条 Error 消息 id：点击「⚠ 新 Error ×N」时滚到它。
    latest_error_message_id: Option<String>,
}

/// 排队回合的合并语义（纯函数，便于测试）：
/// 把 drain 时取出的整队 `queue` 合并成一次回合的 prompt。
/// - `is_pm`：pm 用「汇总收口」措辞，worker 用「一并处理」措辞。
/// - 空队列返回 None（调用方不派回合）；单条不包壳，原样发出。
/// - 多条按入队顺序（FIFO）用 `---` 连接——乱序到达指入队顺序，
///   这里保证合并结果与入队顺序一致、确定性可断言。
fn merge_pending_turns(queue: &[(String, Option<String>)], is_pm: bool) -> Option<String> {
    match queue.len() {
        0 => None,
        1 => Some(queue[0].0.clone()),
        _ => {
            let combined = queue
                .iter()
                .map(|(t, _)| t.clone())
                .collect::<Vec<_>>()
                .join("\n\n---\n\n");
            Some(if is_pm {
                format!(
                    "（以下是你缺席期间群里的多条汇报，请一并阅读后做一次汇总收口，\
                     不要逐条回复）\n{}",
                    combined
                )
            } else {
                format!(
                    "（以下是你忙碌期间收到的多条消息，请一并处理后回复一次，\
                     不要逐条回复）\n{}",
                    combined
                )
            })
        }
    }
}

#[cfg(test)]
mod merge_tests {
    use super::merge_pending_turns;

    /// 同 key（同成员）多条排队：全部保留、按 FIFO 顺序合并，不丢不重。
    #[test]
    fn merges_same_member_queue_in_fifo_order() {
        let queue = vec![
            ("第一条".to_string(), None),
            ("第二条".to_string(), None),
            ("第三条".to_string(), None),
        ];
        let merged = merge_pending_turns(&queue, false).unwrap();
        assert!(merged.contains("第一条"));
        assert!(merged.contains("第二条"));
        assert!(merged.contains("第三条"));
        // FIFO：第一条在第二条前面。
        let (i1, i2) = (
            merged.find("第一条").unwrap(),
            merged.find("第二条").unwrap(),
        );
        assert!(i1 < i2);
        // worker 措辞。
        assert!(merged.contains("一并处理后回复一次"));
    }

    /// pm 队列用「汇总收口」措辞，与 worker 区分。
    #[test]
    fn pm_queue_uses_converge_wording() {
        let queue = vec![("汇报A".to_string(), None), ("汇报B".to_string(), None)];
        let merged = merge_pending_turns(&queue, true).unwrap();
        assert!(merged.contains("汇总收口"));
        assert!(!merged.contains("一并处理后回复一次"));
    }

    /// 空队列：不产生回合（None），不产生空 prompt 副作用。
    #[test]
    fn empty_queue_yields_none() {
        assert!(merge_pending_turns(&[], false).is_none());
        assert!(merge_pending_turns(&[], true).is_none());
    }

    /// 单条：不包壳原样发出，避免给单条消息强加「多条」语境。
    #[test]
    fn single_item_passes_through_unwrapped() {
        let queue = vec![("唯一的消息".to_string(), Some("hint".to_string()))];
        assert_eq!(merge_pending_turns(&queue, false).unwrap(), "唯一的消息");
    }

    /// 乱序到达（入队顺序即到达顺序）：合并结果与到达顺序一致，确定性可断言。
    /// 到达 C→A→B 时合并文本必须是 C 在前、B 在后。
    #[test]
    fn out_of_order_arrival_preserves_arrival_order() {
        let queue = vec![
            ("C".to_string(), None),
            ("A".to_string(), None),
            ("B".to_string(), None),
        ];
        let merged = merge_pending_turns(&queue, false).unwrap();
        let (ic, ia, ib) = (
            merged.find("C").unwrap(),
            merged.find("A").unwrap(),
            merged.find("B").unwrap(),
        );
        assert!(ic < ia && ia < ib);
    }

    /// 队列上限语义的另一半在 dispatch 侧（MAX_PENDING_TURNS_PER_MEMBER 溢出丢最旧），
    /// 这里锁住「丢最旧后合并结果不再包含被丢消息」的配合语义。
    #[test]
    fn overflow_drops_oldest_before_merge() {
        let mut queue: Vec<(String, Option<String>)> =
            (0..20).map(|i| (format!("msg-{i}"), None)).collect();
        // 模拟 dispatch 侧溢出：丢队头（最旧）再入队。
        if queue.len() >= 20 {
            queue.remove(0);
        }
        queue.push(("msg-new".to_string(), None));
        let merged = merge_pending_turns(&queue, false).unwrap();
        assert!(!merged.contains("msg-0")); // 被丢的最旧消息不出现
        assert!(merged.contains("msg-1")); // 次旧保留
        assert!(merged.contains("msg-new"));
    }
}

/// 注册 Cmd/Ctrl+C → CopySelection。
/// 必须走 FixedBinding：消息区选中后焦点常在输入框，子树 EventHandler 收不到 keydown。
pub fn init(app: &mut AppContext) {
    use cuteui::keymap::macros::*;
    app.register_fixed_bindings([FixedBinding::custom(
        CustomAction::Copy,
        AgentGroupAction::CopySelection,
        "Copy",
        id!(AgentGroupView::ui_name()) & !id!("IMEOpen"),
    )]);
}

impl AgentGroupView {
    pub fn new(group_name: String, ctx: &mut ViewContext<Self>) -> Self {
        let pane_configuration = ctx.add_model(|_ctx| PaneConfiguration::new("Agent Team"));
        let model = ctx.add_model(|_ctx| AgentGroupModel::new(group_name.clone()));

        // 创建聊天输入编辑器：复用 SearchBar 的 proven 模式（SingleLineEditorOptions）。
        // soft_wrap 打开：长文本自动换行，配合 MAX_INPUT_HEIGHT 形成多行输入框；
        // Enter 发送、Shift+Enter 换行（见 handle_editor_event）。
        // propagate_and_no_op_vertical_navigation_keys::Always：方向键被编辑器正确处理，
        // 但 @ 补全下拉打开时，上下键在候选间移动（见 handle_editor_event 的 Navigate 分支）。
        let input_editor = ctx.add_typed_action_view(|ctx| {
            let appearance = Appearance::as_ref(ctx);
            let options = SingleLineEditorOptions {
                text: TextOptions::ui_text(Some(BODY_FONT_SIZE), appearance),
                propagate_and_no_op_vertical_navigation_keys:
                    PropagateAndNoOpNavigationKeys::Always,
                soft_wrap: true, // 多行输入框：长消息自动换行，不再被单行截断
                // 粘贴托管：让 EditorView 不自己处理剪贴板（否则截图剪贴板被它先读、
                // 插入空文本后 emit Paste，与本 View 的 handle_paste 抢编辑器状态，
                // 导致截图粘贴失败）。和终端 input.rs 同源——delegate=true 后只 emit
                // Event::Paste，由 handle_paste 全权接管：先插文本、再处理图片。
                delegate_paste_handling: true,
                ..Default::default()
            };
            EditorView::single_line(options, ctx)
        });

        // 设置占位符文本：
        // 默认找 pm（项目管理）；@某人 指定；@all/全员 才广播 —— 与 send_current_message 的目标解析一致。
        input_editor.update(ctx, |editor, ctx| {
            editor.set_placeholder_text(
                "默认找 pm（项目管理）；@某人 指定；@all/全员 才广播（Enter 发送 / Shift+Enter 换行）",
                ctx,
            );
        });

        // 订阅编辑器事件（Enter 发送消息）
        ctx.subscribe_to_view(&input_editor, |me, _, event, ctx| {
            me.handle_editor_event(event, ctx);
        });

        // max_inflight 以 model 为唯一真源；Config 改动后下次新建页签生效（P1 再做热更新）。
        let max_inflight = model.as_ref(ctx).max_inflight().max(1);

        // 成员右键菜单：Menu 只 emit Event 不 dispatch action（PaneView 的 Action 类型
        // 是 PaneAction，收不了 AgentGroupAction），选中项在订阅回调里手动 handle_action。
        let context_menu = ctx.add_typed_action_view(|ctx| {
            let theme = Appearance::as_ref(ctx).theme();
            Menu::new()
                .with_width(180.0)
                .with_border(Border::all(1.0).with_border_color(theme.outline().into()))
                .with_drop_shadow()
                .prevent_interaction_with_other_elements()
                .without_item_action_dispatch()
        });
        ctx.subscribe_to_view(&context_menu, |me, _, event, ctx| {
            me.handle_member_menu_event(event, ctx);
        });

        Self {
            pane_configuration,
            focus_handle: None,
            group_name,
            model,
            input_editor,
            scroll_state: Default::default(),
            sidebar_scroll_state: Default::default(),
            sidebar_resizable_state: resizable_state_handle(220.0),
            mention_query: None,
            mention_candidates: Vec::new(),
            mention_selected: 0,
            inflight_semaphore: std::sync::Arc::new(tokio::sync::Semaphore::new(max_inflight)),
            cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            initial_scroll_done: std::cell::Cell::new(false),
            message_selection_handle: Default::default(),
            selected_text: std::sync::Arc::new(std::sync::Mutex::new(None)),
            context_menu,
            context_menu_position_id: format!("agent_group_{}", uuid::Uuid::new_v4()),
            context_menu_open: false,
            context_menu_position: (0., 0.),
            context_menu_target_member: None,
            pending_image_paths: Vec::new(),
            pending_turns: std::collections::HashMap::new(),
            message_filter: None,
            expanded_folded_ids: std::collections::HashSet::new(),
            done_expanded: false,
            unread_error_count: 0,
            latest_error_message_id: None,
        }
    }

    pub fn new_with_greeting(group_name: String, ctx: &mut ViewContext<Self>) -> Self {
        Self::new(group_name, ctx)
    }

    pub fn pane_configuration(&self) -> ModelHandle<PaneConfiguration> {
        self.pane_configuration.clone()
    }

    /// 群名。它是群 JSON 存档的文件名键，快照/恢复都靠它定位同一个群。
    pub fn group_name(&self) -> &str {
        &self.group_name
    }

    /// 处理编辑器事件（输入 @ 补全 / Enter 发送 / 上下键选候选）。
    fn handle_editor_event(&mut self, event: &EditorEvent, ctx: &mut ViewContext<Self>) {
        match event {
            EditorEvent::Enter => {
                // 补全下拉打开时，Enter 是「选中当前候选」，不是发送消息。
                if self.mention_query.is_some() && !self.mention_candidates.is_empty() {
                    self.apply_mention(self.mention_selected, ctx);
                    return;
                }
                self.send_current_message(ctx);
            }
            EditorEvent::ShiftEnter | EditorEvent::AltEnter | EditorEvent::CtrlEnter => {
                // 多行输入：这些组合键让编辑器插入换行，不触发发送。
                // 编辑器内部已处理换行，这里只需吞掉，避免走到 _ => 引发意外。
                ctx.notify();
            }
            EditorEvent::Navigate(nav) => {
                // 补全下拉打开时，上下键在候选间移动，而不是移动光标。
                if self.mention_query.is_some() && !self.mention_candidates.is_empty() {
                    match nav {
                        NavigationKey::Up => {
                            if self.mention_selected > 0 {
                                self.mention_selected -= 1;
                            } else {
                                self.mention_selected = self.mention_candidates.len() - 1;
                            }
                            ctx.notify();
                        }
                        NavigationKey::Down => {
                            if self.mention_selected + 1 < self.mention_candidates.len() {
                                self.mention_selected += 1;
                            } else {
                                self.mention_selected = 0;
                            }
                            ctx.notify();
                        }
                        NavigationKey::Tab => {
                            self.apply_mention(self.mention_selected, ctx);
                        }
                        _ => {}
                    }
                }
            }
            EditorEvent::Edited(_) => {
                // 每次编辑后检查输入框末尾是否正在打 @，实时刷新候选。
                self.refresh_mention_query(ctx);
            }
            EditorEvent::Escape => {
                if self.mention_query.is_some() {
                    self.mention_query = None;
                    self.mention_candidates.clear();
                    ctx.notify();
                }
            }
            EditorEvent::Paste => {
                // 编辑器默认粘贴已处理文本；这里只接管剪贴板里的截图：
                // 每张存到 <workspace>/.agent-team-media/ 并插入 [截图N] 占位 token。
                self.handle_paste(ctx);
            }
            EditorEvent::Activate => {
                // 点击编辑器时 EditorView 已自行聚焦；这里不要调用 focus_self()，
                // 否则会把焦点从编辑器抢回父视图，导致后续按键收不到。
                ctx.notify();
            }
            _ => {}
        }
    }

    /// 检查输入框末尾是否为一个未完成的 `@前缀`，是则刷新补全候选。
    fn refresh_mention_query(&mut self, ctx: &mut ViewContext<Self>) {
        let text = self.input_editor.as_ref(ctx).buffer_text(ctx);
        let query = trailing_mention_query(&text);
        // 每敲一个字符都会走到这里；只有补全状态真的变了才触发整树重渲染，
        // 否则普通打字（不含 @）也会无谓地重建整条消息列表。
        let before_query = self.mention_query.clone();
        let before_candidates = self.mention_candidates.clone();
        match query {
            Some(q) => {
                let candidates = self.model.as_ref(ctx).mention_candidates(&q);
                if candidates.is_empty() {
                    self.mention_query = None;
                    self.mention_candidates.clear();
                } else {
                    // 候选变化时把高亮重置到第一项
                    if self.mention_query.as_deref() != Some(q.as_str()) {
                        self.mention_selected = 0;
                    }
                    self.mention_query = Some(q);
                    self.mention_candidates = candidates;
                }
            }
            None => {
                self.mention_query = None;
                self.mention_candidates.clear();
            }
        }
        if self.mention_query != before_query || self.mention_candidates != before_candidates {
            ctx.notify();
        }
    }

    /// 选中第 idx 个候选：把输入框末尾的 `@前缀` 替换成 `@名字 `，并关闭补全。
    fn apply_mention(&mut self, idx: usize, ctx: &mut ViewContext<Self>) {
        let Some((insert, _label)) = self.mention_candidates.get(idx).cloned() else {
            return;
        };
        let text = self.input_editor.as_ref(ctx).buffer_text(ctx);
        let next = replace_trailing_mention(&text, &insert);
        self.input_editor
            .update(ctx, |editor, ctx| editor.set_buffer_text(&next, ctx));
        self.mention_query = None;
        self.mention_candidates.clear();
        self.mention_selected = 0;
        ctx.focus(&self.input_editor);
        ctx.notify();
    }

    /// 粘贴托管入口（EditorView 设了 delegate_paste_handling=true，只 emit 不自处理）。
    /// 和终端 input.rs 的 process_paste_event 同源思路：
    ///   1. 先按 should_insert_text_on_paste 把纯文本插进输入框（用户复制文字粘贴的常态）；
    ///   2. 再处理剪贴板里的图片数据——每张存到 `<workspace>/.agent-team-media/`，
    ///      插入 `[截图N]` 占位 token，发送时把路径附进 trigger 让 agent 用 Read 看。
    /// 之前 delegate=false 时 EditorView 先插空文本再 emit，与本函数抢编辑器状态，
    /// 导致截图粘贴失败；纯文本粘贴因 `has_image_data()=false → return` 被整段丢弃。
    fn handle_paste(&mut self, ctx: &mut ViewContext<Self>) {
        let content = ctx.clipboard().read();

        // 1) 纯文本优先插入：should_insert_text_on_paste 判定剪贴板没有图片/路径，
        //    或有混合内容时返回 true——与终端行为一致，保证普通文字粘贴可用。
        //    （clone 文本：后续图片处理还要借 content，不能整值 move。）
        if cuteui::clipboard::should_insert_text_on_paste(&content) {
            let text = content.plain_text.clone();
            if !text.is_empty() {
                self.input_editor.update(ctx, |editor, ctx| {
                    editor.user_initiated_insert(&text, PlainTextEditorViewAction::Paste, ctx);
                });
            }
        }

        // 2) 截图：剪贴板有图片数据 → 存盘 + 插 [截图N] token。
        if !content.has_image_data() {
            ctx.notify();
            return;
        }
        let images = content.images.unwrap_or_default();
        let workspace = self.model.as_ref(ctx).workspace_dir().to_path_buf();
        let mut inserted = String::new();
        for img in images {
            let ext = match img.mime_type.as_str() {
                "image/jpeg" => "jpg",
                "image/gif" => "gif",
                "image/webp" => "webp",
                "image/tiff" => "tiff",
                _ => "png",
            };
            let dir = workspace.join(".agent-team-media");
            if let Err(e) = std::fs::create_dir_all(&dir) {
                log::warn!(target: "agent_group", "agent_group_paste_image_dir_failed err={e}");
                continue;
            }
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or_default();
            let path = dir.join(format!("paste-{ts}.{}", ext));
            if let Err(e) = std::fs::write(&path, &img.data) {
                log::warn!(target: "agent_group", "agent_group_paste_image_write_failed err={e}");
                continue;
            }
            self.pending_image_paths.push(path.display().to_string());
            let n = self.pending_image_paths.len();
            inserted.push_str(&format!("[截图{n}] "));
            log::info!(
                target: "agent_group",
                "agent_group_paste_image_saved path={} bytes={}",
                path.display(),
                img.data.len()
            );
        }
        if !inserted.is_empty() {
            self.input_editor.update(ctx, |editor, ctx| {
                editor.user_initiated_insert(&inserted, PlainTextEditorViewAction::Paste, ctx);
            });
        }
        ctx.notify();
    }

    /// 发送输入框里的消息，并异步请求真实 agent（本地 claude CLI）回复。
    fn send_current_message(&mut self, ctx: &mut ViewContext<Self>) {
        let buffer_text = self.input_editor.as_ref(ctx).buffer_text(ctx);
        let trimmed = buffer_text.trim().to_string();
        if trimmed.is_empty() {
            return;
        }

        // 1. 把用户消息推进群消息流，并解析出收件人
        // 新一轮发送：清掉上一次的取消标志，允许新回合 spawn。
        self.cancelled
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let image_paths = std::mem::take(&mut self.pending_image_paths);
        ctx.update_model(&self.model, |m, _| {
            m.set_pending_images(image_paths.clone());
            m.input_buffer = trimmed.clone();
            m.send_user_message();
        });

        // 用户消息落盘，保证关掉页签后聊天记录还在。
        ctx.update_model(&self.model, |m, _| m.save_debounced());

        // 2. 清空输入框并收起 @ 补全，滚动到底部
        self.mention_query = None;
        self.mention_candidates.clear();
        self.input_editor.update(ctx, |editor, ctx| {
            editor.clear_buffer_and_reset_undo_stack(ctx);
        });
        self.scroll_state.scroll_to(f32::MAX.into_pixels());

        // 3. 决定谁来回话（路由规则）：
        //    - 无 @ → 只派 pm：实测单个 claude -p 要 7~13s，全员扇出 8 个排队 40s+ 太卡。
        //      pm 拿到后自行分析、按职责 @ 相关角色，轻且快。
        //    - @all / @所有人 / @全员 → 扇出全体（用户显式要大家都看）。
        //    - @(具体成员) → 只打被提及者，且去掉 pm（pm 不转发用户消息）。
        let coordinator_id = self.model.as_ref(ctx).coordinator_id();
        let mentions = cute_agent_group::parse_mentions(&trimmed);
        let is_broadcast = cute_agent_group::is_broadcast_mention(&trimmed);
        let mentions_hit = mentions
            .iter()
            .any(|name| name != "all" && name != "所有人" && name != "全员");
        let mut targets: Vec<String> = {
            let model = self.model.as_ref(ctx);
            // 广播优先：与 crate 的 `resolve_dispatch_targets` 契约保持一致。
            // 此前这里先判具体 @，导致 `@all @frontend` 只发给 frontend、不广播——
            // 同一语义在 crate 和 view 两处实现分叉。
            if is_broadcast {
                model.ordered_member_ids()
            } else if mentions_hit {
                mentions
                    .iter()
                    .filter_map(|name| model.resolve_recipient(name))
                    .collect()
            } else {
                // 无 @：只派助理（原协调者角色，改助理定位）——用户唯一接口，
                // 助理分工、跟进、汇总结果反馈用户；过程由助理和成员自行安排。
                vec![coordinator_id.clone()]
            }
        };
        if mentions_hit && !is_broadcast {
            // 用户明确 @ 了具体人：去掉 pm，避免 pm 复读用户消息。
            // 广播场景（含 `@all @frontend` 这种混写）保留 pm：广播语义是"全员都看"。
            targets.retain(|id| *id != coordinator_id);
            // 若去掉后空了（@ 的人没命中任何成员），仍回落 pm 兜底。
            if targets.is_empty() {
                targets.push(coordinator_id);
            }
        }

        // 带截图时把文件路径附进 trigger：agent 用 Read 工具就能看图（气泡里只显示缩略图）。
        let trigger = if image_paths.is_empty() {
            trimmed.clone()
        } else {
            let mut t = trimmed.clone();
            t.push_str("\n\n（用户随消息附带了截图，已保存到本地：");
            for p in &image_paths {
                t.push_str(&format!("\n- {p}"));
            }
            t.push_str("\n请先用 Read 工具查看这些图片再回答。）");
            t
        };

        let mut spoken = targets.clone();
        for target in targets {
            self.dispatch_agent_turn(target, trigger.clone(), None, 0, &mut spoken, ctx);
        }
    }

    /// 发起一个 agent 回合（V3 a2a 重构）。
    ///
    /// 核心变化：不再广播扇出 + peer 接力。回复路由由 `route_channel` 判定：
    /// - 回复里 @ 了恰好 1 个人 → Whisper（a2a 私聊），只投递给目标并触发其回合；
    /// - 没 @ 或多 @ → Broadcast（群聊时间线），不触发任何人（结论不接力）。
    ///
    /// 保留：忙则排队、ack 3s（仅用户回合）、inflight_semaphore、cancelled、5s 去重（lib 层）。
    /// 删除：reply_pushed CAS、coordinator_reentries、pm_queue_overrun、norm()、
    ///       is_echo_of_trigger、peer 接力段、自指 @ 剔除——a2a 自然收敛，不需要这些补丁。
    fn dispatch_agent_turn(
        &mut self,
        recipient: String,
        trigger: String,
        routing_hint: Option<String>,
        depth: usize,
        _spoken: &mut Vec<String>,
        ctx: &mut ViewContext<Self>,
    ) {
        // 忙着就排队：成员已 Working/Spawning 时不能并行跑同一成员，
        // 否则会互相踩上下文。当前回合结束后再开（用户 @ 必达）。
        let already_busy = {
            let model = self.model.as_ref(ctx);
            model
                .group
                .find_member_by_id(&recipient)
                .map(|m| matches!(m.status, AgentStatus::Working | AgentStatus::Spawning))
                .unwrap_or(false)
        };
        if already_busy {
            let queue = self.pending_turns.entry(recipient.clone()).or_default();
            // 队列有上限：出队时会合并成一次回合，无上限会让拼出来的 prompt 无限膨胀。
            if queue.len() >= MAX_PENDING_TURNS_PER_MEMBER {
                let dropped = queue.remove(0);
                log::warn!(
                    target: "agent_group",
                    "agent_group_turn_queue_overflow member={recipient} dropped_head={:?}",
                    dropped.0.chars().take(40).collect::<String>()
                );
            }
            queue.push((trigger, routing_hint));
            log::info!(
                target: "agent_group",
                "agent_group_turn_queued member={recipient} depth={depth} queue_len={}",
                self.pending_turns.get(&recipient).map(|q| q.len()).unwrap_or(0)
            );
            ctx.notify();
            return;
        }

        // 建任务记录（任务板可见 Pending/Working/Done），同时准备会话 id。
        let (task_id, session) = ctx.update_model(&self.model, |m, _| {
            let task_id = m.open_task_for(&recipient, trigger.chars().take(80).collect::<String>());
            // 会话复用：首回合生成并记录 id（`--session-id`），后续回合续接（`--resume`）。
            // 不这么做的话每个回合都是全新 CLI 冷启动，首响要等 7~13s。
            let session = match m.session_id_for(&recipient).map(str::to_string) {
                Some(id) => (id, false),
                None => {
                    let id = uuid::Uuid::new_v4().to_string();
                    m.record_session_id(&recipient, id.clone());
                    (id, true)
                }
            };
            (task_id, Some(session))
        });

        // 构造 prompt（极简模板）+ 工作目录 + bypass。
        // bypass 按角色区分：pm（coordinator）不 bypass——pm 只派活不该看代码/跑命令，
        // 无 bypass 时 claude -p 工具调用要走权限弹窗，非交互模式下弹不了，pm 只能纯文本
        // 快速回复派活决策（3~5s）。worker 仍 bypass，要真的调工具干活。
        let (prompt, workspace_dir, bypass, harness_type) = {
            let model = self.model.as_ref(ctx);
            let member = model.group.find_member_by_id(&recipient);
            let is_coordinator = member
                .map(|m| matches!(m.role, cute_agent_group::AgentRole::Coordinator))
                .unwrap_or(false);
            let ht = member
                .map(|m| m.harness_type.clone())
                .unwrap_or_else(|| "claude".to_string());
            let bypass = model.bypass_permissions() && !is_coordinator;
            (
                model.build_agent_prompt_with_routing(
                    &recipient,
                    &trigger,
                    routing_hint.as_deref(),
                ),
                model.workspace_dir().to_path_buf(),
                bypass,
                ht,
            )
        };

        // 新鲜度检查（简化 Freshness Gate）：lag 过大只打日志，不阻塞——
        // 上下文注入时自然拿最新的，这里只是观测点。
        let lag = self.model.as_ref(ctx).group.freshness_lag(&recipient);
        if lag > 20 {
            log::warn!(
                target: "agent_group",
                "freshness_stale agent={recipient} lag={lag}"
            );
        }
        // dispatch 时标记该 agent 已看到当前 seq。
        ctx.update_model(&self.model, |m, _| {
            m.set_member_status(&recipient, AgentStatus::Working);
            m.group.mark_seen(&recipient);
            // 开始跟踪执行过程（用于详细展示）
            m.start_execution_tracking(&recipient, &prompt);
        });
        self.scroll_state.scroll_to(f32::MAX.into_pixels());
        ctx.notify();

        log::info!(
            target: "agent_group",
            "agent_group_dispatch member={recipient} depth={depth} backend={harness_type} workspace={} bypass={bypass} prompt_chars={}",
            workspace_dir.display(),
            prompt.chars().count(),
        );

        let model_handle = self.model.clone();
        let semaphore = self.inflight_semaphore.clone();
        let cancelled = self.cancelled.clone();
        let recipient_for_task = recipient.clone();
        let recipient_for_runner = recipient.clone();
        let task_id_for_cb = task_id.clone();
        // 回调幂等闸：cuteui 的 ctx.spawn 完成回调可能被框架重放（多次触发），
        // 不挡会导致同一回复被 push 多次（archive 里 Whisper 消息重复的根因）。
        // CAS false→true：只有第一遍回调能进路由逻辑，后续直接跳过。
        // 这不是业务补丁，是对框架回调语义的适配。
        let reply_handled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

        // 3s ack 已移除：用户要结果不要过程播报；且多轮触发时它会反复插
        // 「收到，正在看，稍后回复」（存档里同一句话出现 13 次），刷屏根因。

        ctx.spawn(
            async move {
                let permit = match semaphore.acquire_owned().await {
                    Ok(permit) => permit,
                    Err(_) => return AgentRunOutcome::cancelled(),
                };
                if cancelled.load(std::sync::atomic::Ordering::SeqCst) {
                    drop(permit);
                    return AgentRunOutcome::cancelled();
                }
                let outcome = run_agent_cli(
                    harness_type,
                    recipient_for_runner,
                    prompt,
                    workspace_dir,
                    bypass,
                    session,
                    cancelled.clone(),
                )
                .await;
                drop(permit);
                outcome
            },
            move |me, outcome, ctx| {
                // 回调幂等闸：CAS false→true，只有第一遍回调能进路由，防框架重放导致重复 push。
                let first_fire = reply_handled.compare_exchange(
                    false, true,
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                ).is_ok();
                if !first_fire {
                    log::warn!(
                        target: "agent_group",
                        "agent_group_callback_replay member={} task_id={:?} text_len={}",
                        recipient_for_task,
                        task_id_for_cb,
                        outcome.text.as_ref().map(|s| s.len()).unwrap_or(0),
                    );
                    me.scroll_state.scroll_to(f32::MAX.into_pixels());
                    ctx.notify();
                    return;
                }

                // 终态回写：成功→Completed，超时/错误→Failed，取消→Cancelled。
                let task_status = if outcome.cancelled {
                    cute_agent_group::TaskStatus::Cancelled
                } else if outcome.timed_out || outcome.exit_code.map_or(true, |c| c != 0) {
                    cute_agent_group::TaskStatus::Failed
                } else {
                    cute_agent_group::TaskStatus::Completed
                };
                // 关任务：普通 agent 完成不 push "pm 强制收口" 系统消息——
                // override_by_coordinator 只在 pm 主动验收 override 时才该是 true，
                // 写死 true 会导致每次 agent 回复都刷一条系统消息，淹没真实对话。
                ctx.update_model(&model_handle, |m, _| {
                    // 存储执行步骤到模型（用于详细展示）
                    m.finish_execution_tracking(
                        &recipient_for_task,
                        outcome.text.clone(),
                        outcome.exit_code,
                        outcome.timed_out,
                        outcome.cancelled,
                        outcome.execution_steps,
                    );
                    m.close_task_with_handoff(
                        task_id_for_cb.as_deref(),
                        task_status,
                        &recipient_for_task,
                        Vec::new(),
                        &[],
                        false,
                    );
                    m.save_debounced();
                });
                me.scroll_state.scroll_to(f32::MAX.into_pixels());

                // 取消（用户 Stop）不接力、不弹排队；清掉积压，避免幽灵回合。
                if outcome.cancelled {
                    me.pending_turns.remove(&recipient_for_task);
                    ctx.notify();
                    return;
                }

                // ===== V3 a2a 路由：route_channel 一次解析 channel + targets =====
                // a2a 往返 depth 上限：worker→worker 到此转 pm 收尾，不死掉。
                // pm 自身不受此限（pm 是收敛点）。提到外层供 converge 判定和 drain 共用。
                // depth=3：pm→worker→worker 三跳足够覆盖正常协作往返，
                // 超过 3 跳基本是踢皮球空转，转 pm 收口。
                const A2A_DEPTH_LIMIT: usize = 3;
                let reply_text = outcome.text.as_deref().unwrap_or("").to_string();
                if reply_text.trim().is_empty() {
                    // 空回复不路由，直接 drain 排队。
                } else {
                    // SPAWN 扩编协议（仅 pm）：回复里单独一行「SPAWN:<role>」时自动加人。
                    // pm 的 prompt 已授权它在人手不够时扩编；这里把协议接线到
                    // spawn_worker_with_feedback（成功/失败都会在群里推系统消息）。
                    let is_pm_sender = me
                        .model
                        .as_ref(ctx)
                        .group
                        .find_member_by_id(&recipient_for_task)
                        .is_some_and(|m| matches!(m.role, cute_agent_group::AgentRole::Coordinator));
                    if is_pm_sender {
                        for line in reply_text.lines() {
                            let line = line.trim();
                            if let Some(role) = line.strip_prefix("SPAWN:") {
                                let role = role.trim();
                                if !role.is_empty() {
                                    log::info!(
                                        target: "agent_group_scale",
                                        "agent_group_spawn_from_pm role={role}"
                                    );
                                    ctx.update_model(&me.model, |m, _| {
                                        m.spawn_worker_with_feedback(role);
                                        m.save_debounced();
                                    });
                                }
                            }
                        }
                    }

                    let mentions = cute_agent_group::parse_mentions(&reply_text);
                    let model = me.model.as_ref(ctx);
                    // 一次性解析（去重、排除自指）：
                    // - Direct（恰好 1 个目标）→ 只进私聊库，不进群聊时间线。
                    // - Broadcast（0 个或多目标）→ 进群聊时间线；多目标时再逐个 Whisper 扇出。
                    // 这是重构的核心契约：Direct 私聊绝不双写进群聊。
                    let (channel, targets) = route_channel(&mentions, model, &recipient_for_task);

                    log::info!(
                        target: "agent_group",
                        "agent_group_route member={recipient_for_task} depth={depth} mentions={:?} channel={:?} targets={:?}",
                        mentions, channel, targets
                    );

                    // pm 收敛模式已移除：pm @ worker 正常 dispatch 让 worker 干活，
                    // 不再因为 depth 过 cap 就拦死 pm 的派活。
                    // 防循环靠 depth cap（worker→worker 到上限转 pm 收口）+ pm 不被 worker @ 触发，
                    // 不需要额外拦 pm 自己的 @。


                    if targets.is_empty() {
                        // Broadcast：进群聊时间线（纯结论/汇报/回复用户）。
                        ctx.update_model(&me.model, |m, _| {
                            m.push_agent_reply(&recipient_for_task, reply_text.clone());
                            m.save_debounced();
                        });
                        // pm 无 @ 的回复视为给用户的结论，不追问——nudge 追问会让 pm
                        // 复读自己的上一条回复（用户看到两条一样的消息），且 pm 的
                        // prompt 已写明「要么 @ 人派活要么说我来协调」，无需强制。
                    } else {
                        // @ 了成员 → 真人团队模式：消息照常进群聊时间线（工作对话
                        // 公开在群里说），路由上仍定向触发被 @ 的人干活。
                        // pm 一次 @ 多人时，每人都被触发并开始干活。
                        //
                        // 收敛策略：pm 是收敛中枢，不是硬 cap。
                        // - worker 纯汇报（只 @pm）→ 放行触发 pm，pm 思考后汇总给用户或继续派活。
                        // - worker 踢皮球（@pm 又 @ 别人）→ 挡掉 pm，只 dispatch 其他 worker。
                        //   pm 不参与 worker 间技术扯皮。
                        // - worker→worker 往返设 depth 上限，到顶转 pm 收尾（不死掉）：
                        //   复杂问题需要多轮发散探索，不能一刀切砍死；到顶时把讨论交给 pm 汇总。
                        // - pm 不受 depth 限制（pm 是收敛点），但 pm→pm 自指已排除，pm 到顶自然停。
                        // 本轮 @ 的非 pm 目标数：>0 表示 sender 在踢皮球（不止向 pm 汇报）。
                        let pm_id = me.model.as_ref(ctx).coordinator_id();
                        let non_pm_targets: Vec<&String> = targets
                            .iter()
                            .filter(|t| **t != pm_id)
                            .collect();
                        let is_pure_report = non_pm_targets.is_empty(); // 只 @pm，纯汇报
                        // 消息进群聊时间线（公开说，只推一次），再逐个触发被 @ 的人。
                        ctx.update_model(&me.model, |m, _| {
                            m.push_agent_reply(&recipient_for_task, reply_text.clone());
                            m.save_debounced();
                        });
                        for target_id in &targets {
                            let target_is_pm = target_id == &pm_id;
                            // pm 触发规则：
                            // 纯汇报（只 @pm）→ 放行，pm 思考汇总。
                            // 踢皮球（@pm 又 @ 别人）→ 挡掉 pm，pm 不参与 worker 扯皮。
                            if target_is_pm && !is_pure_report {
                                log::info!(
                                    target: "agent_group",
                                    "agent_group_pm_skipped_pingpong sender={recipient_for_task} depth={depth}"
                                );
                                continue;
                            }
                            // worker→worker 到 depth 上限：转 pm 收尾，不死掉。
                            // pm 自身不受限（pm 是收敛点，到顶也允许做最后汇总）。
                            if !target_is_pm && depth + 1 >= A2A_DEPTH_LIMIT {
                                log::info!(
                                    target: "agent_group",
                                    "agent_group_a2a_depth_capped sender={recipient_for_task} target={target_id} depth={depth} → 转pm收尾"
                                );
                                // 把 worker 的讨论结论交给 pm 做最终汇总。
                                let converge_trigger = format!(
                                    "（群里成员已讨论 {depth} 轮，这是最后一条结论）\n\
                                     来自 {sender} 的结论：{conclusion}\n\n\
                                     请你作为 pm 汇总本次讨论的结果，给用户一个清晰的结论。\
                                     不要再 @ 别人派活，直接总结。",
                                    depth = depth,
                                    sender = recipient_for_task,
                                    conclusion = reply_text.chars().take(400).collect::<String>(),
                                );
                                let mut converge_spoken = Vec::new();
                                me.dispatch_agent_turn(
                                    pm_id.clone(),
                                    converge_trigger,
                                    None,
                                    depth + 1,
                                    &mut converge_spoken,
                                    ctx,
                                );
                                continue;
                            }
                            // a2a trigger：告诉目标这是群里谁发给他的私聊。
                            // sender 可能是 pm（派活）也可能是 worker（协作），按实际 sender 标注。
                            // pm 收 worker 汇报时不加前缀——pm 是协调者，直接看内容即可，
                            // 加前缀 pm 会复读前缀污染群聊。
                            let sender_name = me
                                .model
                                .as_ref(ctx)
                                .group
                                .find_member_by_id(&recipient_for_task)
                                .map(|m| m.name.clone())
                                .unwrap_or_else(|| recipient_for_task.clone());
                            // 内部路由提示走 routing_hint，只进目标的 prompt，
                            // 不拼进 trigger——trigger 会被当作任务描述推进群聊/私聊时间线，
                            // 拼进去会让用户看到「（这是群里 pm 发给你的私聊消息…）」这种内部话术。
                            let a2a_hint = if target_is_pm {
                                None
                            } else {
                                Some(format!(
                                    "这是群里 {sender} 发给你的私聊消息，请你据此回应或执行",
                                    sender = sender_name,
                                ))
                            };
                            let mut next_spoken = Vec::new();
                            me.dispatch_agent_turn(
                                target_id.clone(),
                                reply_text.clone(),
                                a2a_hint,
                                depth + 1,
                                &mut next_spoken,
                                ctx,
                            );
                        }
                    }
                }
                me.scroll_state.scroll_to(f32::MAX.into_pixels());

                // ===== drain 排队 =====
                // 两种排队都弹：
                // 1. depth=0（用户直接 @ 时成员正忙攒下的）→ 用户 @ 必达，逐条弹。
                // 2. pm 的队列 → worker 汇报时 pm 正忙会攒队列。pm 空了把队列里所有
                //    汇报**合并成一次 converge** dispatch，让 pm 做一次汇总收口——
                //    逐条弹会让 pm 对每条汇报各发一次相似汇总，刷屏且重复。
                // worker（非 pm）的 depth>0 排队回合是过时的 a2a 往返，全清掉——
                // 否则 worker 完成后弹自己的排队，又 @ pm/别人，pm 不回，worker 又排队...
                // 无限自循环。
                let pm_id = me.model.as_ref(ctx).coordinator_id();
                let recipient_is_pm = recipient_for_task == pm_id;
                // pm 刚做完收口（depth>0）时，队列里是收口期间攒的过时汇报——
                // pm 已经收过口了，再 drain 会让 pm 对过时汇报又发一轮相似收口，刷屏。
                // 清掉队列，pm 收口到此为止；只有 pm 响应用户新消息（depth=0）才 drain。
                if recipient_is_pm && depth > 0 {
                    // pm depth>0：清掉过时队列，不 drain。
                    me.pending_turns.remove(&recipient_for_task);
                } else if depth == 0 || recipient_is_pm {
                    if let Some(queue) = me.pending_turns.remove(&recipient_for_task) {
                        // 队列多条：合并成一次回合，避免逐条弹导致刷屏/自循环。
                        // 此前只有 pm 走合并，worker 在 depth=0 时只弹第一条、其余被
                        // `remove` 整队摘走后静默丢弃——用户连续 @ 同一成员时消息会凭空消失。
                        // 合并语义抽成纯函数 merge_pending_turns（见 mod merge_tests）。
                        if let Some(converge) = merge_pending_turns(&queue, recipient_is_pm) {
                            let routing_hint = if queue.len() > 1 {
                                None
                            } else {
                                queue.first().and_then(|(_, h)| h.clone())
                            };
                            let drain_depth = if queue.len() > 1 {
                                depth.max(1)
                            } else if recipient_is_pm && depth == 0 {
                                // pm 弹队列做汇总时用 depth+1（a2a 上下文，不走 nudge 追问）。
                                1
                            } else {
                                depth
                            };
                            let mut drain_spoken = Vec::new();
                            me.dispatch_agent_turn(
                                recipient_for_task,
                                converge,
                                routing_hint,
                                drain_depth,
                                &mut drain_spoken,
                                ctx,
                            );
                        }
                    }
                } else {
                    // worker 的过时 a2a 排队：清掉防自循环。
                    me.pending_turns.remove(&recipient_for_task);
                }
                ctx.notify();
            },
        );
    }

    /// 把 `@成员名 ` 追加到当前输入框末尾，并把焦点交还编辑器（点击成员时调用）。
    fn insert_mention(&mut self, name: &str, ctx: &mut ViewContext<Self>) {
        let current = self.input_editor.as_ref(ctx).buffer_text(ctx);
        // 已有内容时补一个空格，避免和前面的文字粘连
        let mention = if current.is_empty() || current.ends_with(' ') {
            format!("@{name} ")
        } else {
            format!(" @{name} ")
        };
        let next = format!("{current}{mention}");
        self.input_editor
            .update(ctx, |editor, ctx| editor.set_buffer_text(&next, ctx));
        ctx.focus(&self.input_editor);
        ctx.notify();
    }

    /// 在 RGB 基础上按色相偏移调整颜色（hue_shift 单位为度，正数顺时针）。
    /// 用于在 role_base 品牌色基础上区分不同 harness 的成员，无需新增常量表。
    /// 实现：转 HSL → 偏移 H → 转回 RGB，保持 S/L 不变。
    fn shift_color_hue(c: cuteui::color::ColorU, hue_shift: i32) -> cuteui::color::ColorU {
        if hue_shift == 0 {
            return c;
        }
        let (r, g, b) = (c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let l = (max + min) / 2.0;
        let (h, s) = if (max - min).abs() < 1e-6 {
            (0.0, 0.0) // 灰阶无色相，偏移无意义
        } else {
            let d = max - min;
            let s = if l > 0.5 {
                d / (2.0 - max - min)
            } else {
                d / (max + min)
            };
            let h = if (max - min).abs() < 1e-6 {
                0.0
            } else if max == r {
                ((g - b) / d + (if g < b { 6.0 } else { 0.0 })) / 6.0
            } else if max == g {
                ((b - r) / d + 2.0) / 6.0
            } else {
                ((r - g) / d + 4.0) / 6.0
            };
            (h, s)
        };
        let h2 = ((h * 360.0 + hue_shift as f32) % 360.0 + 360.0) % 360.0;
        // HSL → RGB
        let c2 = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let x = c2 * (1.0 - ((h2 / 60.0) % 2.0 - 1.0).abs());
        let m = l - c2 / 2.0;
        let (r2, g2, b2) = match (h2 / 60.0) as i32 {
            0 => (c2, x, 0.0),
            1 => (x, c2, 0.0),
            2 => (0.0, c2, x),
            3 => (0.0, x, c2),
            4 => (x, 0.0, c2),
            _ => (c2, 0.0, x),
        };
        cuteui::color::ColorU::new(
            ((r2 + m) * 255.0).clamp(0.0, 255.0) as u8,
            ((g2 + m) * 255.0).clamp(0.0, 255.0) as u8,
            ((b2 + m) * 255.0).clamp(0.0, 255.0) as u8,
            255,
        )
    }

    /// 渲染头像：圆形背景 + 首字母。
    /// 按 member_id 查固定色表（ui-ux 规范），协调者额外加 2px 描边作为唯一指挥锚点。
    /// 用户用中性 slate（#64748B），worker 按成员分配品牌色；前景按底色反算（theme.font_color），
    /// 保证浅色/深色主题下首字母对比度都满足 12px 正文 4.5:1。
    /// harness_type 影响头像底色家族：claude 用本色，openbot 用蓝、codex 用青绿，
    /// 让不同 harness 的成员在协作界面中一眼可辨。
    fn render_avatar(
        initial: char,
        role_base: &str,
        is_user: bool,
        is_coordinator: bool,
        harness_type: &str,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let theme = Appearance::as_ref(app).theme();

        // 固定色表：用户中性、协调者 accent（锚点）、worker 按 role_base 分配品牌色。
        // 副本（qa-2）与基底（qa）同色家族——按 role_base 查，不按 member_id（uuid）match，
        // 否则所有 worker 都掉灰 0x606060（既有 bug，扩编前就是错的）。
        // harness 色家族：在 role_base 品牌色基础上按 harness 微调明度，使同一角色、不同
        // harness 的成员可辨（如 claude 的 architect 与 openbot 的 architect 不撞色）。
        let (bg, with_border) = if is_user {
            (
                cuteui::color::ColorU::new(0x64, 0x74, 0x8B, 255).into(),
                false,
            )
        } else if is_coordinator {
            (theme.surface_3(), true)
        } else {
            let base_c = match role_base {
                "product-manager" => cuteui::color::ColorU::new(0xA7, 0x8B, 0xFA, 255),
                "architect" => cuteui::color::ColorU::new(0x38, 0xBD, 0xF8, 255),
                "ui-ux" => cuteui::color::ColorU::new(0xF4, 0x72, 0xB6, 255),
                "frontend" => cuteui::color::ColorU::new(0x34, 0xD3, 0x99, 255),
                "backend" => cuteui::color::ColorU::new(0xFB, 0x92, 0x3C, 255),
                "devops" => cuteui::color::ColorU::new(0x2D, 0xD4, 0xBF, 255),
                "qa" => cuteui::color::ColorU::new(0xFB, 0xBF, 0x24, 255),
                _ => cuteui::color::ColorU::new(0x60, 0x60, 0x60, 255),
            };
            // harness 偏移：用 harness 名 hash 出一个稳定的色相微调（±18），避免引入新常量表。
            let hue_shift = match harness_type {
                "openbot" => 28i32,
                "codex" => -24i32,
                "cursor" => 12i32,
                "qoder" => -12i32,
                _ => 0i32,
            };
            let c = Self::shift_color_hue(base_c, hue_shift);
            (c.into(), false)
        };

        // 前景色必须按底色自动选黑白：浅色主题下 background() 是白色，
        // 直接用它会在亮色头像上写出白字（qa 黄底 1.67:1，不可读）。
        let bg_solid: cuteui::color::ColorU = bg.into_solid();
        let fg = theme.font_color(bg_solid);
        let centered = Flex::row()
            .with_main_axis_size(MainAxisSize::Max)
            .with_main_axis_alignment(MainAxisAlignment::Center)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                Text::new_inline(
                    Cow::Owned(initial.to_uppercase().to_string()),
                    FamilyId(0),
                    NAME_FONT_SIZE,
                )
                .with_color(fg.into_solid())
                .finish(),
            )
            .finish();

        let mut container = Container::new(centered)
            .with_background(bg)
            .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)));
        // 协调者 surface_3 实心 + accent 2px 描边：不再和用户气泡抢 accent 实心块，
        // 指挥锚点靠描边识别（ui-ux 黄牌③）。
        if with_border {
            container = container
                .with_border(cuteui::elements::Border::all(2.).with_border_fill(theme.accent()));
        }
        ConstrainedBox::new(container.finish())
            .with_width(AVATAR_SIZE)
            .with_height(AVATAR_SIZE)
            .finish()
    }

    /// 渲染单条消息：头像 + (名字 + 气泡) 的行布局。    /// 渲染单条消息：头像 + (名字 + 气泡) 的行布局。
    fn render_message(
        &self,
        msg: &cute_agent_group::GroupMessage,
        app: &AppContext,
        aliases: &[String],
        member_info: &HashMap<String, MemberRenderInfo>,
    ) -> Box<dyn Element> {
        let theme = Appearance::as_ref(app).theme();
        let group = &self.model.as_ref(app).group;

        let (is_user, is_coordinator, initial, name_label, role_base, harness_type) = match &msg.sender {
            MessageSender::User => (true, false, 'U', "You".to_string(), "user".to_string(), "user".to_string()),
            MessageSender::Agent(id) => {
                // 用预建表，O(1) 查询，避免每条消息都 find_member_by_id + member_title。
                let info = member_info.get(id);
                let name = info.map(|i| i.name.clone()).unwrap_or_else(|| id.clone());
                let is_coordinator = info.map(|i| i.is_coordinator).unwrap_or(false);
                let initial = info.map(|i| i.initial).unwrap_or('A');
                let title = info.map(|i| i.title.clone()).unwrap_or_default();
                let label = if title.is_empty() {
                    name.clone()
                } else {
                    format!("{name} · {title}")
                };
                let base = info
                    .map(|i| i.role_base.clone())
                    .unwrap_or_else(|| "agent".to_string());
                let harness = info
                    .map(|i| i.harness_type.clone())
                    .unwrap_or_else(|| "claude".to_string());
                (false, is_coordinator, initial, label, base, harness)
            }
            MessageSender::System => (
                false,
                false,
                'S',
                "System".to_string(),
                "system".to_string(),
                "system".to_string(),
            ),
        };

        let avatar = Self::render_avatar(initial, &role_base, is_user, is_coordinator, &harness_type, app);

        // Direct（私聊）消息：名字行加「🤫 对 X 说」标识，气泡用略深背景区分。
        let is_whisper = msg.channel == cute_agent_group::MessageChannel::Direct;
        let whisper_target_name = if is_whisper {
            member_info
                .get(&msg.recipient_id)
                .map(|i| i.name.clone())
                .unwrap_or_else(|| msg.recipient_id.clone())
        } else {
            String::new()
        };
        let display_label = if is_whisper {
            format!("🤫 {} 对 {} 说", name_label, whisper_target_name)
        } else {
            name_label
        };

        // 名字 + 气泡 纵向排列
        let mut content = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Start);

        content.add_child(
            Container::new(
                Text::new_inline(Cow::Owned(display_label), FamilyId(0), NAME_FONT_SIZE)
                    .with_color(theme.sub_text_color(theme.background()).into_solid())
                    .finish(),
            )
            .with_margin_bottom(0.)
            .finish(),
        );

        // 气泡：用户靠右用 accent，其他人靠左用 surface_2；私聊用 surface_3（略深）区分。
        let bubble_bg = if is_user {
            theme.accent()
        } else if is_whisper {
            theme.surface_3()
        } else {
            theme.surface_2()
        };
        let bubble_fg = if is_user {
            theme.background()
        } else {
            theme.foreground()
        };

        // 气泡内容：解析 @ 提及，渲染成高亮标签（像钉钉那样）；
        // 带截图时在文字下方放缩略图（点不开大图，P1 再接 Lightbox）。
        let text_content =
            self.render_message_content(&msg.content, bubble_fg.into_solid(), app, aliases);
        let bubble_content: Box<dyn cuteui::Element> = if msg.image_paths.is_empty() {
            text_content
        } else {
            let mut col = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Start);
            col.add_child(text_content);
            for path in &msg.image_paths {
                col.add_child(Self::render_image_thumbnail(path, app));
            }
            col.finish()
        };

        // 气泡不能包 EventHandler：EventHandler 不转发 as_selectable_element，
        // 会把 SelectableArea 到 FormattedTextElement 的选区链切断。
        let bubble = Container::new(bubble_content)
            .with_padding(Padding::uniform(10.))
            .with_background(bubble_bg)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(10.)))
            .finish();

        content.add_child(Container::new(bubble).with_margin_top(4.).finish());

        // 消息行：直接作为 messages_column（Stretch，宽度受限）的子元素，
        // 自身有有限宽度，才能安全使用 Shrinkable 让气泡文字自动换行。
        // 用户消息靠右对齐，其他靠左。
        let alignment = if is_user {
            MainAxisAlignment::End
        } else {
            MainAxisAlignment::Start
        };

        let row = Flex::row()
            .with_main_axis_size(MainAxisSize::Max)
            .with_main_axis_alignment(alignment)
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_child(Container::new(avatar).with_margin_right(10.).finish())
            .with_child(Shrinkable::new(1., content.finish()).finish());

        Container::new(row.finish())
            .with_margin_bottom(12.)
            .finish()
    }

    /// 渲染消息里的截图缩略图（LocalFile 走 Image 缓存，高度 140，圆角 8）。
    fn render_image_thumbnail(path: &str, app: &AppContext) -> Box<dyn cuteui::Element> {
        use cuteui::assets::asset_cache::AssetSource;
        use cuteui::image_cache::CacheOption;
        let appearance = Appearance::as_ref(app);
        let placeholder = cuteui::elements::Text::new(
            Cow::Borrowed("🖼️"),
            appearance.ui_font_family(),
            NAME_FONT_SIZE,
        )
        .finish();
        let image = cuteui::elements::Image::new(
            AssetSource::LocalFile {
                path: path.to_string(),
            },
            CacheOption::BySize,
        )
        .contain()
        .before_load(placeholder)
        .with_corner_radius(cuteui::elements::CornerRadius::with_all(
            cuteui::elements::Radius::Pixels(8.),
        ));
        ConstrainedBox::new(Box::new(image))
            .with_height(140.)
            .with_max_width(320.)
            .finish()
    }

    /// 渲染消息内容：把有效的 @ 提及渲染成高亮标签（像钉钉那样），其余文字正常显示。
    /// 用 FormattedTextElement 的 inline_code 片段实现——它自带背景色，且能整体自动换行，
    /// 不像 Flex::row 拼 token 那样不会换行。
    fn render_message_content(
        &self,
        content: &str,
        fg: cuteui::color::ColorU,
        app: &AppContext,
        aliases: &[String],
    ) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let cleaned = strip_markdown(content);

        // 扫描文本：遇到 @ 且后面（允许最多 4 个 emoji/空格装饰）紧跟已知成员名/中文标题，
        // 或括号里写了真名（`@⚙️ 后端工程师 (backend)`），就切成高亮片段。
        // 与 crate 的 scan_mention_tokens 保持同一套容错规则（路由与高亮不能分叉）。
        let chars: Vec<char> = cleaned.chars().collect();
        let mut fragments: Vec<markdown_parser::FormattedTextFragment> = Vec::new();
        let mut buf = String::new();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '@' {
                // 装饰字符：非名字字符（emoji/符号/空白），最多 4 个，遇到名字字符或括号即停。
                let mut j = i + 1;
                let mut deco = String::new();
                while j < chars.len()
                    && deco.chars().count() < 4
                    && !chars[j].is_alphanumeric()
                    && chars[j] != '-'
                    && chars[j] != '_'
                    && chars[j] != '('
                    && chars[j] != '（'
                {
                    deco.push(chars[j]);
                    j += 1;
                }
                // 情形 A：装饰后直接是别名（@⚙️ 后端工程师 → 后端工程师）。
                let rest: String = chars[j..].iter().take(64).collect();
                let matched = aliases
                    .iter()
                    .find(|alias| rest.starts_with(alias.as_str()));
                if let Some(alias) = matched {
                    if !buf.is_empty() {
                        fragments.push(markdown_parser::FormattedTextFragment::plain_text(
                            std::mem::take(&mut buf),
                        ));
                    }
                    fragments.push(markdown_parser::FormattedTextFragment::inline_code(
                        format!("@{deco}{alias}"),
                    ));
                    i = j + alias.chars().count();
                    continue;
                }
                // 情形 B：括号真名（@架构师（architect） / @🔧 测试工程师 (qa)）。
                if j < chars.len() && (chars[j] == '(' || chars[j] == '（') {
                    let close = if chars[j] == '(' { ')' } else { '）' };
                    let mut inner = String::new();
                    let mut k = j + 1;
                    while k < chars.len() && chars[k] != close && inner.chars().count() < 64 {
                        inner.push(chars[k]);
                        k += 1;
                    }
                    let inner_alias = aliases.iter().find(|a| a.as_str() == inner.trim()).cloned();
                    if let Some(alias) = inner_alias {
                        if !buf.is_empty() {
                            fragments.push(markdown_parser::FormattedTextFragment::plain_text(
                                std::mem::take(&mut buf),
                            ));
                        }
                        // 高亮整段（含括号），视觉上是一个完整 @ token。
                        let end = (k + 1).min(chars.len());
                        let whole: String = chars[i..end].iter().collect();
                        fragments.push(markdown_parser::FormattedTextFragment::inline_code(whole));
                        i = end;
                        continue;
                    }
                }
            }
            buf.push(chars[i]);
            i += 1;
        }
        if !buf.is_empty() {
            fragments.push(markdown_parser::FormattedTextFragment::plain_text(buf));
        }

        let formatted =
            markdown_parser::FormattedText::new([markdown_parser::FormattedTextLine::Line(
                fragments,
            )]);
        FormattedTextElement::new(
            formatted,
            BODY_FONT_SIZE,
            appearance.ui_font_family(),
            appearance.monospace_font_family(),
            fg,
            Default::default(),
        )
        // @提及 用微信式高亮：蓝字、无底色（用户气泡 accent 底上不糊）。
        // 必须显式 set_selectable(true)：FormattedTextElement 默认不可选，
        // 否则外面包了 SelectableArea 也选不中聊天内容（Text 默认可选，无此问题）。
        .set_selectable(true)
        .with_inline_code_properties(
            Some(cuteui::color::ColorU::new(0x1D, 0x6F, 0xEB, 255)),
            None,
        )
        .finish()
    }

    /// 渲染 @ 补全下拉：列出候选成员，点击即可插入 `@名字`。
    fn render_mention_popup(&self, app: &AppContext) -> Box<dyn Element> {
        let theme = Appearance::as_ref(app).theme();
        let mut column = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Stretch);

        for (idx, (_insert, label)) in self.mention_candidates.iter().enumerate() {
            let is_selected = idx == self.mention_selected;
            let row_bg = if is_selected {
                theme.surface_2()
            } else {
                theme.surface_1()
            };
            let row = Container::new(
                Text::new_inline(Cow::Owned(label.clone()), FamilyId(0), BODY_FONT_SIZE)
                    .with_color(theme.foreground().into_solid())
                    .finish(),
            )
            .with_padding(Padding::uniform(8.))
            .with_background(row_bg)
            .finish();

            let clickable = EventHandler::new(row)
                .on_left_mouse_down(move |ctx, _, _| {
                    ctx.dispatch_typed_action(AgentGroupAction::SelectMention(idx));
                    DispatchEventResult::StopPropagation
                })
                .finish();
            column.add_child(clickable);
        }

        Container::new(column.finish())
            .with_margin_left(16.)
            .with_margin_right(16.)
            .with_margin_bottom(4.)
            .with_background(theme.surface_1())
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.)))
            .finish()
    }

    /// 渲染成员列表（右侧窄栏，带头像 + 状态点）。
    fn render_members_sidebar(&self, app: &AppContext) -> Box<dyn Element> {
        let theme = Appearance::as_ref(app).theme();

        let mut column = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Start);

        column.add_child(
            Container::new(
                Text::new_inline(Cow::Borrowed("成员"), FamilyId(0), NAME_FONT_SIZE)
                    .with_color(theme.sub_text_color(theme.background()).into_solid())
                    .finish(),
            )
            .with_margin_bottom(10.)
            .finish(),
        );

        // 唯一数据源 roster_items()：排序（副本紧随基底）/标题/状态/忙碌态全在里面，
        // 不再 ordered_ids + find_member 二次拼接——两处数据源迟早漂移。
        for item in self.model.as_ref(app).roster_items() {
            let is_coordinator = item.role_base == "coordinator";
            let initial = item.name.chars().next().unwrap_or('A');
            let avatar = Self::render_avatar(initial, &item.role_base, false, is_coordinator, &item.harness_type, app);

            // 状态色语义拆开（ui-ux 修正版）：
            // Working/Spawning→accent；Done→绿；Waiting→弱化（不写文字，避免噪音）；
            // Blocked→warning 黄（#C28000 语义）；Failed→failed_block_color（随主题自适应，色盲可辨）。
            // 注意：theme 的色值是 cute_core::ui::theme::Fill，与本文件 import 的
            // cuteui::elements::Fill（用于 Fill::None）是两个类型，这里用全路径避免歧义。
            let status_color: cute_core::ui::theme::Fill = match item.status {
                AgentStatus::Working | AgentStatus::Spawning => theme.accent(),
                AgentStatus::Done => theme.ui_green_color().into(),
                AgentStatus::Waiting => theme.sub_text_color(theme.background()),
                AgentStatus::Blocked => theme.ui_warning_color().into(),
                AgentStatus::Retiring => theme.sub_text_color(theme.background()),
                AgentStatus::Failed => theme.failed_block_color(),
            };
            // 状态文字：只非 Waiting 才追加可读标签，不只靠颜色传达；Waiting 用弱化色不写文字。
            let status_label: &str = match item.status {
                AgentStatus::Working | AgentStatus::Spawning => "工作中",
                AgentStatus::Done => "完成",
                AgentStatus::Waiting => "",
                AgentStatus::Blocked => "阻塞",
                AgentStatus::Retiring => "回收中",
                AgentStatus::Failed => "失败",
            };

            // 状态点（小圆点叠在头像右下角，这里简化为头像右侧一个小圆）
            let status_dot = ConstrainedBox::new(
                Container::new(Empty::new().finish())
                    .with_background(status_color)
                    .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
                    .finish(),
            )
            .with_width(8.)
            .with_height(8.)
            .finish();

            // 角色标题（协调者 / 产品经理 / 前端工程师 ...）+ 非 Waiting 状态文字。
            // 当 harness 不是默认 claude 时，追加 harness 标识（如 OpenBot / Codex）。
            // 当成员正在工作时，显示当前执行步骤（如"调用工具: Read"）。
            let title = item.title.clone();
            let harness_suffix = if item.harness_type != "claude" && !item.harness_type.is_empty() {
                format!(" [{}]", item.harness_type)
            } else {
                String::new()
            };
            // 获取当前执行步骤（如果有）
            let current_step = self.model.as_ref(app).get_current_step(&item.member_id);
            let subtitle = if matches!(item.status, AgentStatus::Working | AgentStatus::Spawning) {
                // 工作中：显示当前步骤
                if let Some(step) = current_step {
                    format!("{title}{harness_suffix} · {step}")
                } else if status_label.is_empty() {
                    format!("{title}{harness_suffix}")
                } else {
                    format!("{title}{harness_suffix} · {status_label}")
                }
            } else if status_label.is_empty() {
                format!("{title}{harness_suffix}")
            } else {
                format!("{title}{harness_suffix} · {status_label}")
            };
            // 状态行配色：Working→accent，Done→绿，Blocked→黄，Failed→红，其余弱化。
            let subtitle_color: cute_core::ui::theme::Fill = match item.status {
                AgentStatus::Working | AgentStatus::Spawning => theme.accent(),
                AgentStatus::Done => theme.ui_green_color().into(),
                AgentStatus::Blocked => theme.ui_warning_color().into(),
                AgentStatus::Failed => theme.failed_block_color(),
                _ => theme.sub_text_color(theme.background()),
            };

            let info_column = Flex::column()
                .with_cross_axis_alignment(CrossAxisAlignment::Start)
                .with_child(
                    Text::new_inline(Cow::Owned(item.name.clone()), FamilyId(0), NAME_FONT_SIZE)
                        .with_color(theme.foreground().into_solid())
                        .finish(),
                )
                .with_child(
                    Text::new_inline(Cow::Owned(subtitle), FamilyId(0), 10.)
                        .with_color(subtitle_color.into_solid())
                        .finish(),
                )
                .finish();

            let mut member_row = Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(Container::new(avatar).with_margin_right(8.).finish())
                .with_child(info_column);
            // Waiting 不画状态点：8 人 Waiting 整列静态，不堆灰点噪音（ui-ux 黄牌④）。
            if !matches!(item.status, AgentStatus::Waiting) {
                member_row =
                    member_row.with_child(Container::new(status_dot).with_margin_left(6.).finish());
            }
            let member_row = member_row.finish();

            // 点击成员 → 在该成员下新建独立会话（OpenBot 风格 + 新会话按钮）。
            // 右键成员 → 打开成员菜单（新建副本 / 回收实例，出口按 instance_index 收窄）。
            let member_id = item.member_id.clone();
            let member_id_for_menu = item.member_id.clone();
            let root_position_id = self.context_menu_position_id.clone();
            let clickable_row = EventHandler::new(member_row)
                .on_left_mouse_down(move |ctx, _, _| {
                    ctx.dispatch_typed_action(AgentGroupAction::NewConversationWithMember(member_id.clone()));
                    DispatchEventResult::StopPropagation
                })
                .on_right_mouse_down(move |event, _, pos| {
                    // 换算成相对视图根的坐标，供 Stack 叠加定位（同 branch_selector）。
                    let offset = if let Some(root_bounds) =
                        event.element_position_by_id(&root_position_id)
                    {
                        pos - root_bounds.origin()
                    } else {
                        pos
                    };
                    event.dispatch_typed_action(AgentGroupAction::OpenMemberContextMenu {
                        member_id: member_id_for_menu.clone(),
                        position: (offset.x(), offset.y()),
                    });
                    DispatchEventResult::StopPropagation
                })
                .finish();

            // 副本缩进：instance_index>1 的实例整行左缩 16px，视觉上「从属基底」；
            // 排序已由 roster_items 保证副本紧随基底，缩进只补最后一块层级感。
            let indent = if item.instance_index > 1 { 16. } else { 0. };
            column.add_child(
                Container::new(clickable_row)
                    .with_margin_left(indent)
                    .with_margin_bottom(8.)
                    .finish(),
            );
        }

        // 背景与圆角挪到调用点外层：纵向滚动时面板底色不能跟着内容一起滚走。
        Container::new(column.finish())
            .with_padding(Padding::uniform(12.))
            .finish()
    }

    /// 处理成员右键菜单 Menu 系统的事件（同 branch_selector 的 without_item_action_dispatch 模式）。
    fn handle_member_menu_event(
        &mut self,
        event: &crate::menu::Event,
        ctx: &mut ViewContext<Self>,
    ) {
        use crate::menu::Event;
        match event {
            Event::Close { via_select_item: _ } => {
                self.close_member_context_menu(ctx);
            }
            Event::ItemSelected => {
                // 取选中菜单项的 action，手动走 handle_action（Menu 自身不 dispatch）。
                let menu = self.context_menu.as_ref(ctx);
                if let Some(menu_item) = menu.selected_item() {
                    if let Some(action) = menu_item.item_on_select_action() {
                        self.handle_action(action, ctx);
                    }
                }
                self.close_member_context_menu(ctx);
            }
            Event::ItemHovered => {}
        }
    }

    /// 关闭成员右键菜单并清目标。
    fn close_member_context_menu(&mut self, ctx: &mut ViewContext<Self>) {
        if self.context_menu_open || self.context_menu_target_member.is_some() {
            self.context_menu_open = false;
            self.context_menu_target_member = None;
            ctx.notify();
        }
    }

    /// 按右键目标构建菜单项（出口收窄，层级判断在这里而不是报错）：
    /// 基底 worker（instance_index==1）→「新建副本」；副本（>1）→「回收实例」；
    /// 协调者 → 空菜单（OpenMemberContextMenu 处不弹）。
    /// 两层硬限制只动这一个条件：将来要三层嵌套，Model 层不用改。
    fn build_member_menu_items(&self, app: &AppContext) -> Vec<MenuItem<AgentGroupAction>> {
        let mut items = Vec::new();
        let Some(target_id) = self.context_menu_target_member.as_deref() else {
            return items;
        };
        let Some(item) = self
            .model
            .as_ref(app)
            .roster_items()
            .into_iter()
            .find(|i| i.member_id == target_id)
        else {
            return items;
        };
        if item.instance_index == 1 && item.role_base != "coordinator" {
            items.push(
                MenuItemFields::new(format!("新建 {} 副本", item.name))
                    .with_on_select_action(AgentGroupAction::SpawnWorker(item.role_base.clone()))
                    .into_item(),
            );
        } else if item.instance_index > 1 {
            items.push(
                MenuItemFields::new(format!("回收 {}", item.name))
                    .with_on_select_action(AgentGroupAction::DespawnWorker(item.name.clone()))
                    .into_item(),
            );
        }
        items
    }
}

impl Entity for AgentGroupView {
    type Event = PaneEvent;
}

#[derive(Debug, Clone)]
pub enum AgentGroupAction {
    /// 发送当前输入的消息（备用入口，主流程走 EditorEvent::Enter）。
    SendMessage,
    /// 「停止本轮」：先置 `cancelled` 标志（在飞 Runner 200ms 内察觉后整组 kill 子树），
    /// 再重置 Working 成员 + 活跃任务标 Cancelled + 推系统消息。
    /// kill 子树 → 等 exit → 标 Cancelled → 成员回 Waiting 已闭环（见 §6.4-2），非只清内存态。
    StopRound,
    /// 点击输入框时把焦点交给编辑器。
    FocusEditor,
    /// 消息区产生选区时把焦点留在本 View（让 FixedBinding Cmd/Ctrl+C 能命中）。
    FocusSelf,
    /// 点击成员列表里的某人：把 `@成员名` 插入输入框（IM 式直接 @）。
    MentionMember(String),
    /// 点击成员列表里的某人：在该成员下新建独立会话（OpenBot 风格 + 新会话按钮）。
    NewConversationWithMember(String),
    /// 点击 @ 补全下拉里的候选。
    SelectMention(usize),
    /// 消息流选中状态下 Cmd/Ctrl+C 或右键：把选中内容写剪贴板。
    /// 双条件红线在 keydown 侧拦截（编辑器有焦点时事件穿透），这里只做兜底。
    CopySelection,
    /// 右键成员行 → 打开上下文菜单（position 为相对视图根的坐标）。
    OpenMemberContextMenu {
        member_id: String,
        position: (f32, f32),
    },
    /// 点击菜单外任意处 / Esc 关闭成员右键菜单。
    CloseMemberContextMenu,
    /// 菜单项：以 role_base 扩编一个 worker 副本（底层走 spawn_worker）。
    SpawnWorker(String),
    /// 菜单项：回收一个 worker 副本实例（底层走 despawn_worker）。
    DespawnWorker(String),
    /// 需求 2.3：点击过滤条成员名 → 只看该成员；重复点击同一成员 = 清除过滤。
    ToggleMessageFilter(String),
    /// 需求 2.3：点击「✕ 清除过滤」显式入口。
    ClearMessageFilter,
    /// 需求 2.2：点击折叠行展开/收起全文。
    ToggleFoldedMessage(String),
    /// 需求 1.6：Done 列「展开全部 (N)」/「收起」。
    ToggleDoneExpanded,
    /// 需求 2.3：点击「⚠ 新 Error ×N」→ 清零计数并滚到最近 Error。
    JumpToLatestError,
    /// 需求 1.5：空态「派一个任务试试」→ 聚焦输入框（不代发消息）。
    FocusInputForDispatch,
}

impl TypedActionView for AgentGroupView {
    type Action = AgentGroupAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            AgentGroupAction::SendMessage => {
                // 与 EditorEvent::Enter 走同一条 dispatch 路径：
                // 读输入框 → 推消息 → 解析收件人 → dispatch agent 回合 → 清空输入框。
                // 之前这里只调 send_user_message，既没读输入框也没 dispatch，是半残入口。
                self.send_current_message(ctx);
            }
            AgentGroupAction::StopRound => {
                // 取消本轮：先置取消标志（在飞 Runner 200ms 内察觉并整组 kill），
                // 再重置 Working 成员 + 活跃任务标 Cancelled + 推系统消息。
                // 标志置位后新一轮发送会重新清 false，不会误伤下一条消息。
                self.cancelled
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                // 停止本轮时一并清掉积压排队，避免 Stop 后幽灵回合一个个弹出来。
                self.pending_turns.clear();
                let any_working =
                    {
                        let model = self.model.as_ref(ctx);
                        model.group.members.values().any(|m| {
                            matches!(m.status, AgentStatus::Working | AgentStatus::Spawning)
                        })
                    };
                if !any_working {
                    // 没人在工作就不重复推系统消息，避免刷屏。
                    ctx.notify();
                    return;
                }
                ctx.update_model(&self.model, |m, _| m.stop_current_round());
                ctx.update_model(&self.model, |m, _| m.save_debounced());
                self.scroll_state.scroll_to(f32::MAX.into_pixels());
                ctx.notify();
            }
            AgentGroupAction::FocusEditor => {
                ctx.focus(&self.input_editor);
                ctx.notify();
            }
            AgentGroupAction::FocusSelf => {
                // 选中消息后把焦点留在本 View：FixedBinding(Cmd/Ctrl+C) 依赖 AgentGroupView 上下文。
                ctx.focus_self();
                ctx.notify();
            }
            AgentGroupAction::MentionMember(member_id) => {
                let name = self.model.as_ref(ctx).member_name(member_id);
                if !name.is_empty() {
                    self.insert_mention(&name, ctx);
                }
            }
            AgentGroupAction::NewConversationWithMember(member_id) => {
                // OpenBot 风格：点击成员 → 在该成员下新建独立会话
                log::info!(
                    "agent_group_new_conversation_with_member member_id={}",
                    member_id
                );
                // 派发全局 action 创建新 agent tab（独立会话）
                ctx.dispatch_global_action(
                    "root_view:workspace_action",
                    crate::workspace::WorkspaceAction::AddAgentTab,
                );
            }
            AgentGroupAction::SelectMention(idx) => {
                self.apply_mention(*idx, ctx);
            }
            AgentGroupAction::CopySelection => {
                // 消息区有选区就写剪贴板。不再因输入框焦点而跳过——
                // 选中后 focus_self 把焦点留在 AgentGroupView，FixedBinding 才能命中；
                // 若仍拦「编辑器有焦点」会永远复制失败。
                let text = self
                    .selected_text
                    .lock()
                    .expect("selection mutex poisoned")
                    .clone()
                    .unwrap_or_default();
                if !text.is_empty() {
                    ctx.clipboard().write(ClipboardContent::plain_text(text));
                    log::info!(target: "agent_group", "agent_group_selection_copied");
                }
            }
            AgentGroupAction::OpenMemberContextMenu {
                member_id,
                position,
            } => {
                self.context_menu_target_member = Some(member_id.clone());
                self.context_menu_position = *position;
                // 出口收窄：无可用菜单项（如右键协调者）就不弹，而不是弹空菜单。
                let menu_items = self.build_member_menu_items(ctx);
                if menu_items.is_empty() {
                    self.context_menu_target_member = None;
                    return;
                }
                self.context_menu_open = true;
                ctx.update_view(&self.context_menu, |menu, view_ctx| {
                    menu.set_items(menu_items, view_ctx);
                });
                ctx.focus(&self.context_menu);
                ctx.notify();
            }
            AgentGroupAction::CloseMemberContextMenu => {
                self.close_member_context_menu(ctx);
            }
            AgentGroupAction::SpawnWorker(role_base) => {
                let base = role_base.clone();
                ctx.update_model(&self.model, |m, _| {
                    m.spawn_worker_with_feedback(&base);
                });
                self.close_member_context_menu(ctx);
                self.scroll_state.scroll_to(f32::MAX.into_pixels());
                ctx.notify();
            }
            AgentGroupAction::DespawnWorker(instance) => {
                let name = instance.clone();
                ctx.update_model(&self.model, |m, _| {
                    m.despawn_worker_with_feedback(&name);
                });
                self.close_member_context_menu(ctx);
                self.scroll_state.scroll_to(f32::MAX.into_pixels());
                ctx.notify();
            }
            AgentGroupAction::ToggleMessageFilter(member_id) => {
                // 重复点击同一成员 = 切回全部（快捷路径，但过滤条仍有显式 ✕ 入口）。
                self.message_filter = if self.message_filter.as_deref() == Some(member_id.as_str())
                {
                    None
                } else {
                    Some(member_id.clone())
                };
                ctx.notify();
            }
            AgentGroupAction::ClearMessageFilter => {
                self.message_filter = None;
                ctx.notify();
            }
            AgentGroupAction::ToggleFoldedMessage(message_id) => {
                if !self.expanded_folded_ids.remove(message_id.as_str()) {
                    self.expanded_folded_ids.insert(message_id.clone());
                }
                ctx.notify();
            }
            AgentGroupAction::ToggleDoneExpanded => {
                self.done_expanded = !self.done_expanded;
                ctx.notify();
            }
            AgentGroupAction::JumpToLatestError => {
                // 清零 + 滚到最近一条 Error。Error 永不折叠，滚到底部区即可定位。
                self.unread_error_count = 0;
                self.scroll_state.scroll_to(f32::MAX.into_pixels());
                ctx.notify();
            }
            AgentGroupAction::FocusInputForDispatch => {
                ctx.focus(&self.input_editor);
                ctx.notify();
            }
        }
    }
}

impl View for AgentGroupView {
    fn ui_name() -> &'static str {
        "AgentGroupView"
    }

    fn on_focus(&mut self, focus_ctx: &FocusContext, ctx: &mut ViewContext<Self>) {
        if focus_ctx.is_self_focused() {
            // 消息区有选区时保持焦点在本 View（FixedBinding Cmd+C 依赖 AgentGroupView 上下文）；
            // 无选区才把焦点转给输入框，方便打字。
            let has_selection = self
                .selected_text
                .lock()
                .expect("selection mutex poisoned")
                .as_deref()
                .is_some_and(|t| !t.is_empty());
            if !has_selection {
                ctx.focus(&self.input_editor);
            }
            ctx.notify();
        }
    }

    fn render(&self, app: &AppContext) -> Box<dyn cuteui::Element> {
        // 首次渲染时滚到底部：打开页签时展示最新群消息。
        // 用 Cell 标志位控制只触发一次，避免用户手动滚动后被重置。
        if !self.initial_scroll_done.get() {
            self.scroll_state.scroll_to(f32::MAX.into_pixels());
            self.initial_scroll_done.set(true);
        }

        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let model = self.model.as_ref(app);
        let group = &model.group;

        // 主容器：Flex column，填满 pane
        let mut main_layout = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_main_axis_size(MainAxisSize::Max);

        // 顶栏状态条：左显「工作中 N · 等待 M · 失败 K」。
        // 无活跃任务时只显示「等待中」，不塞空看板。
        let (n_working, n_waiting, n_failed) =
            group
                .members
                .values()
                .fold((0u32, 0u32, 0u32), |(w, a, f), m| match m.status {
                    AgentStatus::Working | AgentStatus::Spawning => (w + 1, a, f),
                    AgentStatus::Waiting => (w, a + 1, f),
                    AgentStatus::Failed => (w, a, f + 1),
                    _ => (w, a, f),
                });
        let status_text = if n_working == 0 && n_failed == 0 {
            "等待中".to_string()
        } else {
            format!("工作中 {n_working} · 等待 {n_waiting} · 失败 {n_failed}")
        };

        // 协作模式 + harness 分布：让多 harness 协作在顶栏一眼可见。
        // 模式：协调者模式（固定 1 协调者 + N worker）/ 对等模式（预留，当前仅协调者模式）。
        // harness 分布：统计各 harness 成员数，按数量降序展示（如 "Claude ×5 · OpenBot ×2"）。
        let mut harness_counts: std::collections::HashMap<&str, u32> = std::collections::HashMap::new();
        for m in group.members.values() {
            *harness_counts.entry(&m.harness_type).or_insert(0) += 1;
        }
        let mut harness_parts: Vec<_> = harness_counts.into_iter().collect();
        harness_parts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let harness_dist: String = harness_parts
            .iter()
            .map(|(h, n)| {
                let label = match *h {
                    "claude" => "Claude",
                    "openbot" => "OpenBot",
                    "codex" => "Codex",
                    "cursor" => "Cursor",
                    "qoder" => "Qoder",
                    other => other,
                };
                format!("{label} ×{n}")
            })
            .collect::<Vec<_>>()
            .join(" · ");
        let top_bar_text = if harness_dist.is_empty() {
            format!("协调者模式 · {status_text}")
        } else {
            format!("协调者模式 · {harness_dist} · {status_text}")
        };

        let top_bar = Container::new(
            Text::new_inline(Cow::Owned(top_bar_text), FamilyId(0), NAME_FONT_SIZE)
                .with_color(theme.sub_text_color(theme.background()).into_solid())
                .finish(),
        )
        .with_padding(Padding::uniform(4.))
        .finish();
        main_layout.add_child(ConstrainedBox::new(top_bar).with_height(30.).finish());

        // 中间区域：Flex row（消息流 + 成员侧栏）
        // 消息流占主要空间，成员侧栏固定窄宽
        // Stretch 让每条消息拿到有限宽度，气泡文字才能自动换行
        let mut messages_column =
            Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Stretch);

        // 时间线 = Broadcast 组播 + Direct 私聊，按 seq 合并后取最近若干条。
        // Direct 消息用弱化样式（「🤫 对 X 说」+ 深色气泡）展示，既不打断主线，
        // 又能让用户看到 agent 之间的协作过程——此前它们只写进 direct_conversations、
        // 从不参与渲染，界面表现就是"agent 在干活但没有反应"。
        // 别名表 + 成员信息表每帧只算一次：逐条消息重复 find_member / member_title
        // 是长会话渲染的主要常数开销之一。
        let model = self.model.as_ref(app);
        let mention_aliases = model.mention_aliases();
        let member_info: HashMap<String, MemberRenderInfo> = group
            .members
            .values()
            .map(|m| {
                let title = model.member_title(&m.member_id);
                let is_coordinator = matches!(m.role, AgentRole::Coordinator);
                let base = if is_coordinator {
                    "coordinator".to_string()
                } else {
                    cute_agent_group::role_base_of(&m.name).to_string()
                };
                let initial = m.name.chars().next().unwrap_or('A');
                (
                    m.member_id.clone(),
                    MemberRenderInfo {
                        name: m.name.clone(),
                        title,
                        is_coordinator,
                        role_base: base,
                        initial,
                        harness_type: m.harness_type.clone(),
                    },
                )
            })
            .collect();
        for msg in group.timeline_messages(TIMELINE_MESSAGE_LIMIT) {
            messages_column.add_child(self.render_message(
                msg,
                app,
                &mention_aliases,
                &member_info,
            ));
        }

        // 选区链：SelectableArea 的 child 必须实现 SelectableElement。
        // ClippedScrollable 没实现 → 不能包在外面；把 SelectableArea 放进滚动容器里，
        // 直接包消息列（Container/Flex 都实现了 SelectableElement）。
        // NewScrollable 虽实现 SelectableElement，但和本面板的 scroll_to / 布局不兼容
        // （卡顿 + 打不开最新消息），所以继续用 ClippedScrollable。
        // 选中后把焦点留在 AgentGroupView：FixedBinding(Cmd/Ctrl+C) 依赖本 View 的 keymap 上下文；
        // 若焦点仍在输入框，复制快捷键永远进不了 AgentGroupAction::CopySelection。
        let messages_content = {
            let semantic_selection = cute_core::semantic_selection::SemanticSelection::as_ref(app);
            let selected_text_slot = self.selected_text.clone();
            cuteui::elements::SelectableArea::new(
                self.message_selection_handle.clone(),
                move |args, ctx, _| {
                    *selected_text_slot.lock().expect("selection mutex poisoned") =
                        args.selection.clone();
                    if args.selection.as_deref().is_some_and(|t| !t.is_empty()) {
                        ctx.dispatch_typed_action(AgentGroupAction::FocusSelf);
                    }
                },
                Container::new(messages_column.finish())
                    .with_padding_top(16.)
                    .with_padding_bottom(16.)
                    .finish(),
            )
            .with_word_boundaries_policy(semantic_selection.word_boundary_policy())
            .with_smart_select_fn(semantic_selection.smart_select_fn())
            .on_selection_updated(|ctx, _| {
                ctx.dispatch_typed_action(AgentGroupAction::FocusSelf);
            })
            .finish()
        };

        let messages_scroll = ClippedScrollable::vertical(
            self.scroll_state.clone(),
            messages_content,
            ScrollbarWidth::Auto,
            theme.disabled_text_color(theme.background()).into(),
            theme.main_text_color(theme.background()).into(),
            Fill::None,
        )
        .with_padding_start(16.)
        .with_padding_end(16.)
        .finish();

        // 右键复制当前选区（Cmd/Ctrl+C 走 FixedBinding，见 init）。
        let messages_area = {
            let selected_text = self.selected_text.clone();
            EventHandler::new(messages_scroll)
                .on_right_mouse_down(move |ctx, _app, _position| {
                    let has_selection = selected_text
                        .lock()
                        .expect("selection mutex poisoned")
                        .as_deref()
                        .is_some_and(|t| !t.is_empty());
                    if !has_selection {
                        return DispatchEventResult::PropagateToParent;
                    }
                    ctx.dispatch_typed_action(AgentGroupAction::CopySelection);
                    DispatchEventResult::StopPropagation
                })
                .finish()
        };

        // 底部输入框：放在消息列内部，宽度与消息区一致，
        // 不再整行铺到右侧成员栏下面（否则窗口宽时输入框看起来过宽）。
        let text_input = appearance
            .ui_builder()
            .text_input(self.input_editor.clone())
            .build()
            .finish();

        // 点击输入框任意位置都聚焦到编辑器（兜底，确保即使自动聚焦失败也能输入）
        let clickable_input = EventHandler::new(
            ConstrainedBox::new(text_input)
                .with_max_height(MAX_INPUT_HEIGHT)
                .finish(),
        )
        .on_left_mouse_down(|ctx, _, _| {
            ctx.dispatch_typed_action(AgentGroupAction::FocusEditor);
            DispatchEventResult::StopPropagation
        })
        .finish();

        let input_area = Container::new(clickable_input)
            .with_padding_left(16.)
            .with_padding_right(16.)
            .with_padding_top(8.)
            .with_padding_bottom(12.)
            .with_background(theme.background())
            .finish();

        // 消息列：消息区（占满剩余高度）+ @补全下拉 + 输入框，作为一个整体与成员栏并排。
        let mut conversation_column = Flex::column()
            .with_main_axis_size(MainAxisSize::Max)
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch);
        conversation_column.add_child(Shrinkable::new(1., messages_area).finish());
        if self.mention_query.is_some() && !self.mention_candidates.is_empty() {
            conversation_column.add_child(self.render_mention_popup(app));
        }
        conversation_column.add_child(input_area);

        let middle_area = Flex::row()
            .with_main_axis_size(MainAxisSize::Max)
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            // OpenBot 风格：成员列表在左侧（像频道列表），可拖拽调整宽度
            .with_child({
                let sidebar_content = Container::new(
                    ClippedScrollable::vertical(
                        self.sidebar_scroll_state.clone(),
                        self.render_members_sidebar(app),
                        ScrollbarWidth::Auto,
                        theme.disabled_text_color(theme.background()).into(),
                        theme.main_text_color(theme.background()).into(),
                        Fill::None,
                    )
                    .finish(),
                )
                .with_margin_right(8.)
                .with_background(theme.surface_1())
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.)))
                .finish();

                // 可拖拽调整宽度（同 workspace left_panel 的 Resizable 逻辑）
                let sidebar_resizable_state = self.sidebar_resizable_state.clone();
                Resizable::new(sidebar_resizable_state, sidebar_content)
                    .with_dragbar_side(DragBarSide::Right)
                    .on_resize(move |ctx, _| {
                        ctx.notify();
                    })
                    .with_bounds_callback(Box::new(|window_size| {
                        let min_width = 180.0;
                        let max_width = (window_size.x() * 0.3).max(min_width);
                        (min_width, max_width)
                    }))
                    .finish()
            })
            .with_child(Shrinkable::new(1., conversation_column.finish()).finish());

        // 消息区+输入框整体占满中间所有剩余高度；成员栏在左侧（OpenBot 风格）。
        main_layout.add_child(Shrinkable::new(1., middle_area.finish()).finish());

        // 菜单打开时点击视图任意处先关菜单（同 branch_selector 的 click-catcher）。
        let base = if self.context_menu_open {
            EventHandler::new(
                Container::new(main_layout.finish())
                    .with_background(theme.background())
                    .finish(),
            )
            .on_left_mouse_down(|ctx, _, _| {
                ctx.dispatch_typed_action(AgentGroupAction::CloseMemberContextMenu);
                DispatchEventResult::PropagateToParent
            })
            .finish()
        } else {
            Container::new(main_layout.finish())
                .with_background(theme.background())
                .finish()
        };

        // SavePosition 保存视图根位置，供成员行右键计算相对坐标（同 branch_selector）。
        let positioned = SavePosition::new(base, &self.context_menu_position_id).finish();

        // 右键菜单叠加：Stack + 相对视图根坐标定位（同 branch_selector 的 Menu 模式）。
        if self.context_menu_open {
            let menu_pos = vec2f(self.context_menu_position.0, self.context_menu_position.1);
            let mut stack = Stack::new();
            stack.add_child(positioned);
            stack.add_positioned_overlay_child(
                cuteui::elements::ChildView::new(&self.context_menu).finish(),
                OffsetPositioning::offset_from_parent(
                    menu_pos,
                    ParentOffsetBounds::WindowByPosition,
                    ParentAnchor::TopLeft,
                    ChildAnchor::TopLeft,
                ),
            );
            stack.finish()
        } else {
            positioned
        }
    }
}

impl Drop for AgentGroupView {
    fn drop(&mut self) {
        // 关页签 / 切走：置取消标志，让在飞 Runner 的 poll_cancelled 察觉后整组 kill。
        // kill_on_drop(true) 在 future 被取消时也会兜底 SIGKILL，这里双保险。
        self.cancelled
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl BackingView for AgentGroupView {
    type PaneHeaderOverflowMenuAction = ();
    type CustomAction = ();
    type AssociatedData = ();

    fn handle_pane_header_overflow_menu_action(
        &mut self,
        _action: &Self::PaneHeaderOverflowMenuAction,
        _ctx: &mut ViewContext<Self>,
    ) {
    }

    fn close(&mut self, ctx: &mut ViewContext<Self>) {
        ctx.dispatch_typed_action(&PaneEvent::Close);
    }

    fn focus_contents(&mut self, ctx: &mut ViewContext<Self>) {
        // 把焦点移交给输入编辑器
        ctx.focus(&self.input_editor);
    }

    /// 群聊界面不需要 pane 内部标题栏（页签本身已经显示组名），隐藏它避免重复。
    fn should_render_header(&self, _app: &AppContext) -> bool {
        false
    }

    fn render_header_content(
        &self,
        _ctx: &view::HeaderRenderContext<'_>,
        _app: &AppContext,
    ) -> view::HeaderContent {
        view::HeaderContent::simple(&self.group_name)
    }

    fn set_focus_handle(&mut self, focus_handle: PaneFocusHandle, _ctx: &mut ViewContext<Self>) {
        self.focus_handle = Some(focus_handle);
    }
}

/// 单次 agent CLI 回合的执行结果。
struct AgentRunOutcome {
    /// 回复文本（失败时是给用户的短错误串）。
    text: Option<String>,
    /// 进程退出码；无法启动 / 超时被杀时为 None。
    exit_code: Option<i32>,
    /// 是否因超时被强制终止。
    timed_out: bool,
    /// 是否因用户取消（Stop / 关页签）被强制终止。
    cancelled: bool,
    /// 详细执行步骤（从 stream-json 输出解析）。
    execution_steps: Vec<crate::pane_group::pane::agent_group_model::ExecutionStep>,
}

impl AgentRunOutcome {
    fn cancelled() -> Self {
        Self {
            text: None,
            exit_code: None,
            timed_out: false,
            cancelled: true,
            execution_steps: Vec::new(),
        }
    }
}

/// 轮询取消标志；200ms 一次，足够及时且几乎无开销。
async fn poll_cancelled(cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>) {
    loop {
        if cancelled.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

/// 整组 SIGKILL：`process_group(0)` 让子进程成为组长，负 pid 即杀整个进程组，
/// 能一并清掉 claude 派生的子命令，避免关页签后残留僵尸。
#[cfg(unix)]
fn kill_process_group(pid: Option<u32>) {
    if let Some(pid) = pid {
        unsafe {
            libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
fn kill_process_group(_pid: Option<u32>) {}

/// 解析 stream-json 输出，提取执行步骤和最终文本。
///
/// stream-json 格式每行一个 JSON 对象，事件类型包括：
/// - `{"type": "assistant", "message": {"content": [{"type": "thinking", "thinking": "..."}]}}`
/// - `{"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "...", "input": {...}}]}}`
/// - `{"type": "tool_result", "content": [...]}`
/// - `{"type": "result", "result": "..."}`
///
/// 返回 (最终文本, 执行步骤列表)。
fn parse_stream_json_output(
    stdout: &[u8],
) -> (
    Option<String>,
    Vec<crate::pane_group::pane::agent_group_model::ExecutionStep>,
) {
    use crate::pane_group::pane::agent_group_model::ExecutionStep;

    let output = String::from_utf8_lossy(stdout);
    let mut final_text = String::new();
    let mut steps = Vec::new();
    let mut last_tool_name: Option<String> = None;
    let mut last_tool_start_ms: u64 = 0;

    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        // 尝试解析为 JSON
        let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
            // 非 JSON 行，可能是纯文本输出（回落模式）
            if !line.starts_with('{') {
                final_text.push_str(line);
                final_text.push('\n');
            }
            continue;
        };

        let event_type = event.get("type").and_then(|v| v.as_str()).unwrap_or("");

        match event_type {
            "assistant" => {
                // 解析 assistant 消息中的 content 数组
                if let Some(content) = event
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_array())
                {
                    for item in content {
                        let item_type = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
                        match item_type {
                            "thinking" => {
                                if let Some(thinking) = item.get("thinking").and_then(|t| t.as_str())
                                {
                                    // 只记录非空的思考内容，截断到 500 字符
                                    let truncated: String = thinking.chars().take(500).collect();
                                    if !truncated.trim().is_empty() {
                                        steps.push(ExecutionStep::thinking(truncated));
                                    }
                                }
                            }
                            "tool_use" => {
                                let tool_name = item
                                    .get("name")
                                    .and_then(|n| n.as_str())
                                    .unwrap_or("unknown")
                                    .to_string();
                                let tool_input = item
                                    .get("input")
                                    .map(|i| i.to_string())
                                    .unwrap_or_default();
                                last_tool_name = Some(tool_name.clone());
                                last_tool_start_ms = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_millis() as u64)
                                    .unwrap_or(0);
                                steps.push(ExecutionStep::tool_use(tool_name, tool_input));
                            }
                            "text" => {
                                if let Some(text) = item.get("text").and_then(|t| t.as_str()) {
                                    final_text.push_str(text);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            "tool_result" | "tool_result_output" => {
                // 工具执行结果
                let output_text = event
                    .get("content")
                    .map(|c| {
                        if let Some(s) = c.as_str() {
                            s.to_string()
                        } else {
                            c.to_string()
                        }
                    })
                    .unwrap_or_default();
                let duration_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0)
                    - last_tool_start_ms;
                let tool_name = last_tool_name.take().unwrap_or_else(|| "unknown".to_string());
                steps.push(ExecutionStep::tool_result(tool_name, output_text, duration_ms));
            }
            "result" => {
                // 最终结果
                if let Some(result) = event.get("result").and_then(|r| r.as_str()) {
                    if final_text.is_empty() {
                        final_text = result.to_string();
                    }
                }
            }
            "error" => {
                // 错误事件
                let error_msg = event
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|m| m.as_str())
                    .unwrap_or("未知错误");
                steps.push(ExecutionStep::error(error_msg.to_string()));
            }
            _ => {}
        }
    }

    let text = if final_text.trim().is_empty() {
        None
    } else {
        Some(final_text.trim().to_string())
    };
    (text, steps)
}

/// 调用本地真实 agent CLI（claude -p）获取回复。
///
/// 这里不用模板/模拟，而是把构造好的提示词交给真实的 Claude Code CLI 执行，
/// 因此每个成员的回复都来自真实模型推理。
///
/// 执行模型（P0）：
/// - 每次 one-shot `claude -p`（无 --session-id / --resume）：上下文由 app 层控制，
///   每个 agent 加载自己在群里的最近 3 条对话，不会因历史累积卡死。
/// - 超时 60s：one-shot 冷启动 7~13s + 推理，60s 够正常回复；超时 kill 标 Failed。
/// - 每个回合是独立进程，`kill_on_drop(true)` + 独立进程组兜底防僵尸；
/// - 超时或取消（Stop / 关页签）时显式 `kill_process_group`，不只标失败文案。
///
/// 运维约定日志字段（target=`agent_group`）：
/// `event member cwd bypass timeout_secs duration_ms exit_code timed_out stdout_bytes stderr_bytes`。
async fn run_agent_cli(
    harness_type: String,
    member: String,
    prompt: String,
    workspace_dir: std::path::PathBuf,
    bypass: bool,
    // (session_id, 是否新建)。None 表示后端不支持会话或调用方未提供。
    session: Option<(String, bool)>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> AgentRunOutcome {
    use crate::pane_group::pane::agent_group_model::agent_group_cli_timeout_secs;
    use std::process::Stdio;
    use std::sync::atomic::Ordering;
    use std::time::Instant;
    use tokio::process::Command;

    if cancelled.load(Ordering::SeqCst) {
        return AgentRunOutcome::cancelled();
    }

    // 按 harness_type 选 CLI 后端（claude/codex/trae），构造对应参数。
    // harness_type 含路径分隔符时视为可执行文件路径直接拉起——
    // tc07 等进程管理测试用 fake CLI 脚本路径走真实 spawn/kill 链路。
    let is_path = harness_type.contains('/');
    let backend = cute_agent_group::backend_for(&harness_type);
    let binary = if is_path {
        harness_type.clone()
    } else {
        backend.binary().to_string()
    };
    // 会话复用：首回合 `--session-id` 新建，后续 `--resume` 续接。
    // 每回合仍起独立进程（隔离崩溃/kill），但省掉 CLI 冷启动。
    // 如果后端支持详细执行跟踪，使用 stream-json 输出格式。
    let use_detailed = backend.supports_detailed_execution();
    let args = match session.as_ref() {
        Some((id, is_new)) => {
            let spec = cute_agent_group::SessionSpec {
                id,
                resume: !*is_new,
            };
            if use_detailed {
                backend.build_args_with_session_detailed(&prompt, bypass, Some(spec))
            } else {
                backend.build_args_with_session(&prompt, bypass, Some(spec))
            }
        }
        None => {
            if use_detailed {
                backend.build_args_detailed(&prompt, bypass)
            } else {
                backend.build_args(&prompt, bypass)
            }
        }
    };

    let started = Instant::now();
    let started_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mut cmd = Command::new(&binary);
    for arg in &args {
        cmd.arg(arg);
    }
    // OpenBot 没有独立二进制，通过 Claude Code SDK 代理启动：注入 SDK 标识，
    // 让 claude 以 OpenBot 客户端身份拉起 agent 进程（与当前运行时一致）。
    if harness_type == "openbot" {
        cmd.env("CLAUDE_AGENT_SDK_CLIENT_APP", "openbot/0.1.0");
        cmd.env("CLAUDE_CODE_ENTRYPOINT", "openbot");
    }
    cmd.current_dir(&workspace_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Child 被 drop（view 关闭 / future 取消）时自动 SIGKILL，防止后台残留。
    cmd.kill_on_drop(true);
    #[cfg(unix)]
    {
        // 独立进程组，便于整组 kill（含 claude 派生的子命令）。
        // tokio::process::Command 自带 process_group，无需 CommandExt trait。
        cmd.process_group(0);
    }

    // 结构化 spawn 事件（devops/qa 契约，字段名锁死）：
    log::info!(
        target: "agent_group",
        "agent_launch_intent{{member_id={member},pid=-1,cwd={},started_at={started_at_ms},bypass={bypass}}}",
        workspace_dir.display(),
    );

    let child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            let duration_ms = started.elapsed().as_millis();
            log::error!(
                target: "agent_group",
                "agent_group_cli_spawn_failed member={member} cwd={} bypass={bypass} duration_ms={duration_ms} err={e}",
                workspace_dir.display()
            );
            log::info!(
                target: "agent_group",
                "agent_exit{{member_id={member},pid=-1,exit_code=-1,duration_ms={duration_ms},timed_out=false,truncated_stderr_bytes=0}}",
            );
            return AgentRunOutcome {
                text: Some(format!("⚠️ 无法启动 claude CLI：{e}")),
                exit_code: None,
                timed_out: false,
                cancelled: false,
                execution_steps: Vec::new(),
            };
        }
    };
    // process_group(0) 下 pgid == pid；留作取消/超时整组 kill。
    let pgid = child.id();
    // 真实 pid 到手，补一条精确 spawn（覆盖上面 pid=-1 的占位，便于 grep 统计）。
    log::info!(
        target: "agent_group",
        "agent_spawn{{member_id={member},pid={},cwd={},started_at={started_at_ms},bypass={bypass}}}",
        pgid.map(|p| p as i64).unwrap_or(-1),
        workspace_dir.display(),
    );

    // 运行时生效的超时（env CUTE_AGENT_GROUP_CLI_TIMEOUT_SECS 覆盖；0 = 禁用超时，仅本地联调/演示）。
    let timeout_secs = agent_group_cli_timeout_secs();
    let timeout_dur = if timeout_secs == 0 {
        std::time::Duration::from_secs(u64::MAX) // 视为永久，下方用 child.wait() 直等（见 End 分支）
    } else {
        std::time::Duration::from_secs(timeout_secs)
    };

    /// 本回合的终止方式。
    enum End {
        Finished(std::io::Result<std::process::Output>),
        Timeout,
        Cancelled,
    }

    let end = if timeout_secs == 0 {
        // 超时禁用（仅本地联调/演示）：直等子进程，但仍响应 Stop 取消。
        tokio::select! {
            out = child.wait_with_output() => End::Finished(out),
            _ = poll_cancelled(cancelled.clone()) => End::Cancelled,
        }
    } else {
        tokio::select! {
            res = tokio::time::timeout(timeout_dur, child.wait_with_output()) => match res {
                Ok(out) => End::Finished(out),
                Err(_) => End::Timeout,
            },
            _ = poll_cancelled(cancelled.clone()) => End::Cancelled,
        }
    };

    match end {
        End::Finished(Ok(out)) => {
            let duration_ms = started.elapsed().as_millis();
            let exit_code = out.status.code().unwrap_or(-1);
            // stderr 是否因进气泡被截断（最多 200 字符），记下丢弃字节数供 qa/前端。
            let stderr_bytes = out.stderr.len();

            // 根据是否使用详细输出模式解析 stdout
            let (text, execution_steps, truncated_stderr_bytes) = if use_detailed {
                // stream-json 模式：解析结构化事件
                let (parsed_text, steps) = parse_stream_json_output(&out.stdout);
                let (text, trunc_bytes) = if let Some(t) = parsed_text {
                    (Some(t), 0usize)
                } else {
                    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    if err.is_empty() {
                        (Some("（agent 没有返回内容）".to_string()), 0usize)
                    } else {
                        let kept: String = err.chars().take(200).collect();
                        let kept_bytes = kept.as_bytes().len();
                        let truncated = stderr_bytes.saturating_sub(kept_bytes);
                        (Some(format!("⚠️ agent 执行失败：{kept}")), truncated)
                    }
                };
                (text, steps, trunc_bytes)
            } else {
                // 普通文本模式：直接读取 stdout
                let stdout_text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let (text, trunc_bytes) = if !stdout_text.is_empty() {
                    (Some(stdout_text), 0usize)
                } else {
                    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    if err.is_empty() {
                        (Some("（agent 没有返回内容）".to_string()), 0usize)
                    } else {
                        let kept: String = err.chars().take(200).collect();
                        let kept_bytes = kept.as_bytes().len();
                        let truncated = stderr_bytes.saturating_sub(kept_bytes);
                        (Some(format!("⚠️ agent 执行失败：{kept}")), truncated)
                    }
                };
                (text, Vec::new(), trunc_bytes)
            };

            // 结构化 exit 事件（devops/qa 契约，字段名锁死）：
            //   agent_exit{member_id,pid,exit_code,duration_ms,timed_out,truncated_stderr_bytes}
            log::info!(
                target: "agent_group",
                "agent_exit{{member_id={member},pid={},exit_code={exit_code},duration_ms={duration_ms},timed_out=false,truncated_stderr_bytes={truncated_stderr_bytes},execution_steps={}}}",
                pgid.map(|p| p as i64).unwrap_or(-1),
                execution_steps.len(),
            );
            AgentRunOutcome {
                text,
                exit_code: Some(exit_code),
                timed_out: false,
                cancelled: false,
                execution_steps,
            }
        }
        End::Finished(Err(e)) => {
            let duration_ms = started.elapsed().as_millis();
            log::error!(
                target: "agent_group",
                "agent_group_cli_wait_failed member={member} cwd={} bypass={bypass} duration_ms={duration_ms} err={e}",
                workspace_dir.display()
            );
            log::info!(
                target: "agent_group",
                "agent_exit{{member_id={member},pid={},exit_code=-1,duration_ms={duration_ms},timed_out=false,truncated_stderr_bytes=0}}",
                pgid.map(|p| p as i64).unwrap_or(-1),
            );
            AgentRunOutcome {
                text: Some(format!("⚠️ agent 执行失败：{e}")),
                exit_code: None,
                timed_out: false,
                cancelled: false,
                execution_steps: Vec::new(),
            }
        }
        End::Timeout => {
            // 超时：整组 kill，绝不能留 claude 在后台跑。
            kill_process_group(pgid);
            let duration_ms = started.elapsed().as_millis();
            log::error!(
                target: "agent_group",
                "agent_group_cli_timeout member={member} cwd={} bypass={bypass} duration_ms={duration_ms} timeout_secs={timeout_secs} timed_out=true killed=true",
                workspace_dir.display()
            );
            log::info!(
                target: "agent_group",
                "agent_exit{{member_id={member},pid={},exit_code=-1,duration_ms={duration_ms},timed_out=true,truncated_stderr_bytes=0}}",
                pgid.map(|p| p as i64).unwrap_or(-1),
            );
            AgentRunOutcome {
                text: Some(format!("⚠️ agent 响应超时（{timeout_secs}s），已强制终止")),
                exit_code: None,
                timed_out: true,
                cancelled: false,
                execution_steps: Vec::new(),
            }
        }
        End::Cancelled => {
            kill_process_group(pgid);
            log::warn!(
                target: "agent_group",
                "agent_group_cli_cancelled member={member} cwd={} duration_ms={} killed=true",
                workspace_dir.display(),
                started.elapsed().as_millis()
            );
            log::info!(
                target: "agent_group",
                "agent_exit{{member_id={member},pid={},exit_code=-1,duration_ms={},timed_out=false,truncated_stderr_bytes=0}}",
                pgid.map(|p| p as i64).unwrap_or(-1),
                started.elapsed().as_millis(),
            );
            AgentRunOutcome::cancelled()
        }
    }
}

/// TC-07 真机集成测试（qa 门禁）：真实拉起 harness CLI 子进程（默认 claude，可注入 fake）→
/// 等价按下 Stop → `ps` 复核整组（含派生孙进程）无残留。
///
/// **为什么必须真机 spawn**：`run_agent_cli` 在 app 层持有 tokio `Child` 句柄，取消链路
/// `poll_cancelled → kill_process_group` 只有真正 spawn 进程才能被执行。unit mock 只能验
/// `AgentRunOutcome` 字段，验不了 macOS 上「`process_group(0)` ⇒ pgid == pid」这个前提，
/// 所以本用例直接 spawn 真实进程组，不许用假进程替代。
///
/// **为什么可注入 CLI**：原版写死拉真 `claude`，在没有 claude CLI 或 CI 离线环境会直接 FAIL，
/// 进不了常规回归（qa 卡我的点正是“只有审查没有实测”）。改为注入 `cli` 参数后：
/// - 回归/离线环境注入一个会 `fork` 孙进程的 fake sh 脚本，秒级、不联网、真走 darwin
///   进程组 kill 路径，验证「负 pid 整组 kill 清掉 claude 派生的子命令」这一核心命题；
/// - 真机联调仍可用默认 `"claude"` 跑长链路（见 `tc07_stop_kills_real_claude` 注释引导）。
///
/// 跑法：`cargo test -p cute --lib tc07 -- --nocapture`
#[cfg(test)]
mod tc07_cancel_real_process {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// `ps` 快照：(pid, pgid, stat, command)。僵尸进程（stat 以 Z 开头）不算存活残留。
    fn ps_snapshot() -> Vec<(u32, u32, String, String)> {
        let out = std::process::Command::new("ps")
            .args(["-axo", "pid=,pgid=,stat=,command="])
            .output()
            .expect("ps 执行失败");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let mut it = line.split_whitespace();
                let pid = it.next()?.parse::<u32>().ok()?;
                let pgid = it.next()?.parse::<u32>().ok()?;
                let stat = it.next()?.to_string();
                let cmd = it.collect::<Vec<_>>().join(" ");
                Some((pid, pgid, stat, cmd))
            })
            .filter(|(_, _, stat, _)| !stat.starts_with('Z'))
            .collect()
    }

    /// 写一个会 `fork` 孙进程的 fake CLI 脚本：精确模拟真实 claude 派生子命令
    /// （如读写文件/跑命令的子进程）的行为——孙进程也加入同一进程组，
    /// 只有整组 kill 才能清掉；单 kill 父进程会残留。
    fn write_fake_cli(dir: &std::path::Path, marker: &str) -> std::path::PathBuf {
        let script = dir.join(format!("fake_claude_{marker}.sh"));
        let mut f = std::fs::File::create(&script).expect("写 fake CLI 失败");
        // 忽略 SIGTERM（只接受 SIGKILL），且派生一个长期孙进程，
        // 模拟 claude 子命令；孙进程用同一 marker，便于 ps 复核。
        writeln!(f, "#!/bin/sh").unwrap();
        writeln!(
            f,
            "# 忽略 SIGTERM，仅 SIGKILL 能终止；模拟 claude 派生子命令"
        )
        .unwrap();
        writeln!(f, "trap '' TERM").unwrap();
        writeln!(
            f,
            "(\n  while true; do\n    echo child {marker}\n    sleep 0.2\n  done\n) &"
        )
        .unwrap();
        writeln!(f, "while true; do sleep 0.2; done").unwrap();
        drop(f);
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .expect("chmod fake CLI 失败");
        script
    }

    /// 核心命题：拉起 fake CLI（会派生孙进程）→ 按 Stop → 整组 kill 后
    /// 父进程与派生孙进程全部无残留，且 pgid == pid 成立。
    #[tokio::test]
    async fn tc07_stop_kills_real_process_group() {
        let tmp = std::env::temp_dir().join(format!("tc07_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).expect("建临时目录失败");
        let cli = write_fake_cli(&tmp, "tc07");
        let marker = cli.to_string_lossy().to_string();

        let cancelled = Arc::new(AtomicBool::new(false));
        let before = ps_snapshot()
            .iter()
            .filter(|(_, _, _, c)| c.contains(&marker))
            .count();
        assert_eq!(before, 0, "测试前不应有同名 fake CLI 残留");

        let handle = tokio::spawn(run_agent_cli(
            cli.to_string_lossy().to_string(),
            "backend".to_string(),
            "回答两个字：收到".to_string(),
            std::env::current_dir().expect("current_dir"),
            false,
            None,
            cancelled.clone(),
        ));

        // 等子进程出现（最多 10s），用 marker 精确匹配，不受其它进程干扰。
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut found = None;
        while Instant::now() < deadline {
            if let Some(p) = ps_snapshot()
                .into_iter()
                .find(|(_, _, _, c)| c.contains(&marker))
            {
                found = Some(p);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let (pid, pgid, _, cmdline) =
            found.unwrap_or_else(|| panic!("10s 内未观察到 fake CLI 子进程，marker={marker}"));
        eprintln!("[TC-07] 拉起成功 pid={pid} pgid={pgid} cmd={cmdline}");
        assert_eq!(
            pgid, pid,
            "process_group(0) 下 pgid 必须 == pid，否则负 pid 整组 kill 会杀错组"
        );

        // 等价按下 Stop：置取消标志，poll_cancelled 200ms 内察觉后整组 SIGKILL。
        cancelled.store(true, Ordering::SeqCst);

        let outcome = tokio::time::timeout(Duration::from_secs(15), handle)
            .await
            .expect("Stop 后 15s 内 runner 应结束")
            .expect("runner 任务不应 panic");
        assert!(outcome.cancelled, "Stop 后 outcome 必须是 cancelled");
        assert!(!outcome.timed_out, "取消路径不应标记 timed_out");
        assert!(
            outcome.exit_code.is_none(),
            "被 kill 的进程不应有 exit_code"
        );

        // ps 复核：本进程组（含 fake CLI 派生的孙进程）不得有残留。
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let leftovers: Vec<_> = ps_snapshot()
                .into_iter()
                .filter(|(_, g, _, _)| *g == pgid)
                .collect();
            if leftovers.is_empty() {
                break;
            }
            if Instant::now() >= deadline {
                panic!("Stop 后 10s 仍有残留进程: {leftovers:?}");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        // 兜底：全表也不该再有带本 marker 的进程（父 + 孙）。
        let still = ps_snapshot()
            .into_iter()
            .filter(|(_, _, _, c)| c.contains(&marker))
            .count();
        assert_eq!(still, 0, "Stop 后仍残留带 marker 的进程");

        eprintln!("[TC-07] Stop 后复核通过：进程组 {pgid}（父+孙）已清空");
    }

    /// 真机长链路冒烟引导（默认拉真实 claude，需要本机 CLI + 联网，不进常规回归）：
    ///
    /// ```text
    /// CLAUDE_BIN=claude cargo test -p cute --lib tc07_stop_kills_real_claude -- --nocapture --ignored
    /// ```
    ///
    /// 把下面 `cli` 换成本机 `claude` 绝对路径即可复现原“真拉 claude”的端到端验证；
    /// 因为依赖外部 CLI 与 600s 超时，默认 `#[ignore]`，由 qa 在真机环境手动放行。
    #[tokio::test]
    #[ignore = "需要本机 claude CLI 与联网，真机冒烟由 qa 手动跑"]
    async fn tc07_stop_kills_real_claude() {
        let cli = std::env::var("CLAUDE_BIN").unwrap_or_else(|_| "claude".to_string());
        let ver = std::process::Command::new(&cli)
            .arg("--version")
            .output()
            .expect("本机找不到 claude CLI，真机冒烟需 CLAUDE_BIN=claude");
        assert!(ver.status.success(), "claude --version 失败: {ver:?}");

        let cancelled = Arc::new(AtomicBool::new(false));
        let handle = tokio::spawn(run_agent_cli(
            cli,
            "backend".to_string(),
            "回答两个字：收到".to_string(),
            std::env::current_dir().expect("current_dir"),
            true,
            None,
            cancelled.clone(),
        ));
        let deadline = Instant::now() + Duration::from_secs(30);
        // one-shot 无 session_id，用 prompt 关键字匹配真实 claude 子进程。
        let prompt_marker = "回答两个字：收到";
        let mut found = None;
        while Instant::now() < deadline {
            if let Some(p) = ps_snapshot()
                .into_iter()
                .find(|(_, _, _, c)| c.contains(prompt_marker))
            {
                found = Some(p);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let (pid, pgid, _, _) = found
            .unwrap_or_else(|| panic!("30s 内未观察到真实 claude 子进程，marker={prompt_marker}"));
        assert_eq!(pgid, pid, "process_group(0) 下 pgid 必须 == pid");
        cancelled.store(true, Ordering::SeqCst);
        let outcome = tokio::time::timeout(Duration::from_secs(15), handle)
            .await
            .expect("Stop 后 15s 内 runner 应结束")
            .expect("runner 任务不应 panic");
        assert!(outcome.cancelled, "Stop 后 outcome 必须是 cancelled");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let leftovers: Vec<_> = ps_snapshot()
                .into_iter()
                .filter(|(_, g, _, _)| *g == pgid)
                .collect();
            if leftovers.is_empty() {
                break;
            }
            if Instant::now() >= deadline {
                panic!("Stop 后 10s 仍有残留进程: {leftovers:?}");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        eprintln!("[TC-07] 真机 claude 长链路 Stop 复核通过：进程组 {pgid} 已清空");
    }
}
