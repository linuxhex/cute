// Agent Group Chat View — 群聊界面（协调者 + 多 worker）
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

use cute_agent_group::{AgentRole, AgentStatus, MessageSender};
use cute_core::ui::appearance::Appearance;
use cuteui::elements::{
    ClippedScrollStateHandle, ClippedScrollable, ConstrainedBox, Container, CornerRadius,
    CrossAxisAlignment, DispatchEventResult, Empty, EventHandler, Fill, Flex, FormattedTextElement,
    Border, ChildAnchor, MainAxisAlignment, MainAxisSize, OffsetPositioning, Padding, ParentAnchor,
    ParentElement,
    ParentOffsetBounds, Radius, SavePosition, ScrollbarWidth, Shrinkable, Stack, Text,
};
use cuteui::fonts::FamilyId;
use cuteui::ui_components::components::UiComponent;
use cuteui::units::IntoPixels;
use cuteui::clipboard::ClipboardContent;
use pathfinder_geometry::vector::vec2f;
use cuteui::{
    AppContext, Element, Entity, FocusContext, ModelHandle, SingletonEntity as _, TypedActionView,
    UpdateModel, UpdateView, View, ViewContext, ViewHandle,
};
use cuteui::keymap::FixedBinding;
use crate::util::bindings::CustomAction;
use std::borrow::Cow;
use std::time::{Duration, Instant};

use crate::editor::{
    EditorView, Event as EditorEvent, PlainTextEditorViewAction, PropagateAndNoOpNavigationKeys,
    SingleLineEditorOptions, TextOptions,
};
use crate::menu::{Menu, MenuItem, MenuItemFields};
use cute_editor::editor::NavigationKey;
use crate::pane_group::focus_state::PaneFocusHandle;
use crate::pane_group::pane::agent_group_model::AgentGroupModel;
use crate::pane_group::pane::view;
use crate::pane_group::{BackingView, PaneConfiguration, PaneEvent};

/// 去掉消息里的围栏和加粗标记，但保留行内 `code`。
/// 群聊里贴代码路径/命令时反引号是信息的一部分，剥掉反而难读；
/// 只剥 ``` 围栏和 ** 加粗（群聊气泡里不需要这些视觉装饰）。
fn strip_markdown(content: &str) -> String {
    content.replace("```", "").replace("**", "")
}

/// 判断回复是否在无脑复读 trigger（典型：「继续」→「继续」）。
/// 去掉空白与 @提及后，若剩余正文与 trigger 实质相同，就视为复读——
/// 这种气泡没有信息量，不应进群聊，也不应再当 peer trigger 往下传。
fn is_echo_of_trigger(trigger: &str, reply: &str) -> bool {
    let normalize = |s: &str| -> String {
        let without_mentions: String = s
            .split_whitespace()
            .filter(|tok| !tok.starts_with('@'))
            .collect::<Vec<_>>()
            .join("");
        without_mentions
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '（' && *c != '）' && *c != '(' && *c != ')')
            .collect()
    };
    let t = normalize(trigger);
    let r = normalize(reply);
    !t.is_empty() && !r.is_empty() && t == r
}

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
const MAX_INPUT_HEIGHT: f32 = 120.;
/// agent 间 @ 触发链的最大深度（用户消息算深度 0），防止互相 @ 形成死循环。
const MAX_PEER_HOPS: usize = 2;
/// 同一轮里协调者允许被 worker 反问/汇报再入的最大次数。
/// 不限次会 A↔协调者 互相 @ 打转；太小会漏掉后到的完成汇报（两个 worker 先后
/// 报完成时，第 3 次起就被吞），对话死链。实测 2 不够，取 4。
const MAX_COORDINATOR_REENTRIES: usize = 4;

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
    /// 输入框里正在输入的 @ 查询（Some 时展示补全下拉）。
    mention_query: Option<String>,
    /// 当前 @ 补全候选 (插入文本, 展示文案)。
    mention_candidates: Vec<(String, String)>,
    /// 补全下拉当前高亮项。
    mention_selected: usize,
    /// 同时允许在飞的 claude CLI 上限。协调者再 @ 后本轮并发不超过此值；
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
                ..Default::default()
            };
            EditorView::single_line(options, ctx)
        });

        // 设置占位符文本：
        // 默认找协调者；@某人 指定；@all/全员 才广播 —— 与 send_current_message 的目标解析一致。
        input_editor.update(ctx, |editor, ctx| {
            editor.set_placeholder_text(
                "默认找协调者；@某人 指定；@all/全员 才广播（Enter 发送 / Shift+Enter 换行）",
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
        }
    }

    pub fn new_with_greeting(group_name: String, ctx: &mut ViewContext<Self>) -> Self {
        Self::new(group_name, ctx)
    }

    pub fn pane_configuration(&self) -> ModelHandle<PaneConfiguration> {
        self.pane_configuration.clone()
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
        ctx.notify();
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

    /// 处理粘贴事件里的截图（文本粘贴由编辑器默认行为处理，不在这里重复插入）：
    /// 剪贴板有截图 → 每张存到 `<workspace>/.agent-team-media/`，插入 `[截图N]` 占位 token。
    fn handle_paste(&mut self, ctx: &mut ViewContext<Self>) {
        let content = ctx.clipboard().read();
        if !content.has_image_data() {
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
        ctx.update_model(&self.model, |m, _| m.save());

        // 2. 清空输入框并收起 @ 补全，滚动到底部
        self.mention_query = None;
        self.mention_candidates.clear();
        self.input_editor.update(ctx, |editor, ctx| {
            editor.clear_buffer_and_reset_undo_stack(ctx);
        });
        self.scroll_state.scroll_to(f32::MAX.into_pixels());

        // 3. 决定谁来回话（路由规则）：
        //    - 无 @ → 只派协调者：实测单个 claude -p 要 7~13s，全员扇出 8 个排队 40s+ 太卡。
        //      协调者拿到后自行分析、按职责 @ 相关角色，轻且快。
        //    - @all / @所有人 / @全员 → 扇出全体（用户显式要大家都看）。
        //    - @(具体成员) → 只打被提及者，且去掉协调者（协调者不转发用户消息）。
        let coordinator_id = self.model.as_ref(ctx).coordinator_id();
        let mentions = cute_agent_group::parse_mentions(&trimmed);
        let is_broadcast = cute_agent_group::is_broadcast_mention(&trimmed);
        let mentions_hit = mentions
            .iter()
            .any(|name| name != "all" && name != "所有人" && name != "全员");
        let mut targets: Vec<String> = {
            let model = self.model.as_ref(ctx);
            if mentions_hit {
                mentions
                    .iter()
                    .filter_map(|name| model.resolve_recipient(name))
                    .collect()
            } else if is_broadcast {
                model.ordered_member_ids()
            } else {
                // 无 @：只派协调者，由它分析后 @ 相关角色。
                vec![coordinator_id.clone()]
            }
        };
        if mentions_hit {
            // 用户明确 @ 了具体人：去掉协调者，避免协调者复读用户消息。
            targets.retain(|id| *id != coordinator_id);
            // 若去掉后空了（@ 的人没命中任何成员），仍回落协调者兜底。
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

    /// 发起一个 agent 回合：调用真实 CLI 拿回复，再根据回复里的 @ 触发群内其他成员
    /// （agent 之间可以在群里互相发消息）。depth 限制链路长度，避免互相 @ 死循环。
    ///
    /// 执行链（P0）：
    /// 1. 建立 `AgentTask`（worker 回合；协调者回合不建任务，只标 Working）；
    /// 2. 取/分配该成员的稳定 session_id（首次 `--session-id`，后续 `--resume`）；
    /// 3. 通过 `inflight_semaphore` 排队，超出 max_inflight 的回合等待而非拒绝；
    /// 4. `run_agent_cli` 用 Child 句柄执行，超时/取消显式 kill 整个进程组；
    /// 5. 完成→`Completed`、失败/超时→`Failed`，回写成员状态并落盘。
    fn dispatch_agent_turn(
        &mut self,
        recipient: String,
        trigger: String,
        routing_hint: Option<String>,
        depth: usize,
        spoken: &mut Vec<String>,
        ctx: &mut ViewContext<Self>,
    ) {
        // 同一轮里每个成员只发言一次，避免 A→B→A 反复触发。
        spoken.push(recipient.clone());

        // 忙着就排队：成员已 Working/Spawning 时不能并行 --resume 同一 session，
        // 否则会挂死或互相踩上下文。当前回合结束后再开（用户 @ 必达）。
        let already_busy = {
            let model = self.model.as_ref(ctx);
            model
                .group
                .find_member_by_id(&recipient)
                .map(|m| {
                    matches!(m.status, AgentStatus::Working | AgentStatus::Spawning)
                })
                .unwrap_or(false)
        };
        if already_busy {
            // 静默排队：不打 System 提示（用户不需要看到「已排队」文案）。
            // 当前回合结束（close_task 回调）后自动弹出再开一轮。
            self.pending_turns
                .entry(recipient.clone())
                .or_default()
                .push((trigger, routing_hint));
            log::info!(
                target: "agent_group",
                "agent_group_turn_queued member={recipient} depth={depth} queue_len={}",
                self.pending_turns.get(&recipient).map(|q| q.len()).unwrap_or(0)
            );
            ctx.notify();
            return;
        }

        // 建任务记录（协调者回合不建任务）。任务板由此可见 Pending/Working/Done。
        // 任务摘要只用 trigger，不含 routing_hint——hint 是内部指令，不能出现在任务板/UI。
        let task_id = ctx.update_model(&self.model, |m, _| {
            m.open_task_for(&recipient, trigger.chars().take(80).collect::<String>())
        });

        // 会话记忆：用 --resume 续接每个 agent 自己的会话历史（打开群时能接上之前聊的）。
        // 超时 30s：历史太长导致卡住时强制 kill 标 Failed，Failed 时 clear_session_id
        // 重新开新会话，不会因坏会话永久卡死。
        let (prompt, workspace_dir, bypass, session_id, resuming) = {
            let model = self.model.as_ref(ctx);
            let existing = model.session_id_for(&recipient).map(|s| s.to_string());
            let (sid, resuming) = match existing {
                Some(sid) => (sid, true),
                None => (uuid::Uuid::new_v4().to_string(), false),
            };
            (
                model.build_agent_prompt_with_routing(
                    &recipient,
                    &trigger,
                    routing_hint.as_deref(),
                ),
                model.workspace_dir().to_path_buf(),
                model.bypass_permissions(),
                sid,
                resuming,
            )
        };

        // 首次回合记录 session_id，后续才能 --resume 续上下文。
        // 失败/取消时 close_task 会 clear_session_id，下一轮重新开新会话。
        if !resuming {
            let sid = session_id.clone();
            let recipient_for_sid = recipient.clone();
            ctx.update_model(&self.model, |m, _| {
                m.record_session_id(&recipient_for_sid, sid);
            });
        }

        // 标记该成员为「工作中」，侧边栏可看出谁在干活
        ctx.update_model(&self.model, |m, _| {
            m.set_member_status(&recipient, AgentStatus::Working);
        });
        self.scroll_state.scroll_to(f32::MAX.into_pixels());
        ctx.notify();

        log::info!(
            target: "agent_group",
            "agent_group_dispatch member={recipient} depth={depth} workspace={} bypass={bypass} max_inflight={}",
            workspace_dir.display(),
            self.inflight_semaphore.available_permits() + 0usize,
        );

        let model_handle = self.model.clone();
        let spoken_snapshot = spoken.clone();
        let trigger_for_peers = trigger.clone();
        let semaphore = self.inflight_semaphore.clone();
        let cancelled = self.cancelled.clone();
        let recipient_for_task = recipient.clone();
        let recipient_for_runner = recipient.clone();
        let task_id_for_cb = task_id.clone();

        // 3s ack：CLI 没在 3s 内返回真回复，就先以该成员身份回一句固定的「收到，正在看，稍后回复。」
        // 不把 trigger 原文当任务描述复读（用户发「继续」→ ack 成「正在处理：继续」很傻）。
        // 真回复到了再补上；CAS 标志防重复推。
        let ack_sent = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ack_member_id = recipient.clone();
        let ack_model = self.model.clone();
        let ack_sent_for_timer = ack_sent.clone();
        ctx.spawn(
            async move {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                // CAS false→true：只有第一个到的（定时器 or outcome）能成功。
                ack_sent_for_timer
                    .compare_exchange(false, true, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst)
                    .is_ok()
            },
            move |me, ack_due, ctx| {
                if !ack_due {
                    return;
                }
                ctx.update_model(&ack_model, |m, _| {
                    m.push_agent_reply(&ack_member_id, "收到，正在看，稍后回复。".to_string());
                });
                me.scroll_state.scroll_to(f32::MAX.into_pixels());
                ctx.notify();
            },
        );

        ctx.spawn(
            async move {
                // max_inflight 排队：名额满时在这里 await，而不是把成员标 Blocked。
                // 取消后直接返回，不再抢名额。
                let permit = match semaphore.acquire_owned().await {
                    Ok(permit) => permit,
                    Err(_) => {
                        return AgentRunOutcome::cancelled();
                    }
                };
                if cancelled.load(std::sync::atomic::Ordering::SeqCst) {
                    drop(permit);
                    return AgentRunOutcome::cancelled();
                }
                let outcome = run_agent_cli(
                    "claude".to_string(),
                    recipient_for_runner,
                    prompt,
                    workspace_dir,
                    bypass,
                    session_id,
                    resuming,
                    cancelled.clone(),
                )
                .await;
                drop(permit);
                outcome
            },
            move |me, outcome, ctx| {
            // 真回复到了：抢先把 ack 标志置 true，挡掉 3s 定时器的重复 ack。
            let _ = ack_sent.compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            );
            // 终态回写：成功→Completed，超时/错误→Failed，取消→Cancelled。
            let task_status = if outcome.cancelled {
                cute_agent_group::TaskStatus::Cancelled
            } else if outcome.timed_out || outcome.exit_code.map_or(true, |c| c != 0) {
                cute_agent_group::TaskStatus::Failed
            } else {
                cute_agent_group::TaskStatus::Completed
            };
            ctx.update_model(&model_handle, |m, _| {
                m.close_task(task_id_for_cb.as_deref(), task_status, &recipient_for_task);
                // 复读 trigger（如用户说「继续」、agent 也只回「继续」）不进群聊——
                // 没信息量，还会被下一跳 peer 当成 trigger 继续无脑转发。
                if let Some(reply) = &outcome.text {
                    if !is_echo_of_trigger(&trigger_for_peers, reply) {
                        m.push_agent_reply(&recipient_for_task, reply.clone());
                    } else {
                        log::info!(
                            target: "agent_group",
                            "agent_group_echo_suppressed member={recipient_for_task} trigger_chars={}",
                            trigger_for_peers.chars().count()
                        );
                    }
                }
                m.save();
            });
            me.scroll_state.scroll_to(f32::MAX.into_pixels());

            // 取消（用户 Stop）不接力、也不弹排队；清掉该成员积压，避免 Stop 后幽灵回合。
            if outcome.cancelled {
                me.pending_turns.remove(&recipient_for_task);
                ctx.notify();
                return;
            }

            // 当前回合结束：若有排队点名（用户/@peer 在其 Working 时发来的），立刻弹一个再开。
            // 每次只弹一个，避免同 session 并行；剩下的等下一轮 close_task 再弹。
            if let Some(queue) = me.pending_turns.get_mut(&recipient_for_task) {
                if let Some((queued_trigger, queued_hint)) = queue.first().cloned() {
                    queue.remove(0);
                    if queue.is_empty() {
                        me.pending_turns.remove(&recipient_for_task);
                    }
                    let mut drain_spoken = spoken_snapshot.clone();
                    me.dispatch_agent_turn(
                        recipient_for_task.clone(),
                        queued_trigger,
                        queued_hint,
                        depth, // 排队回合沿用原 depth，不额外占 hop
                        &mut drain_spoken,
                        ctx,
                    );
                }
            }

            // 从回复里解析 @其他成员，触发对方在群里发言（agent 间互发消息）。
            // 原则：被 @ 就要有响应——worker 之间不再按 spoken 去重（去重会吞掉
            // 后到的点名，比如 A 已发言又被 B 点名）；死循环由 MAX_PEER_HOPS
            // 深度上限兜住。协调者额外限再入次数，防止多人齐 @ 协调者打转。
            let model = me.model.as_ref(ctx);
            let coordinator_id = model.coordinator_id();
            let sender_name = model.member_name(&recipient);
            let coordinator_reentries = spoken_snapshot
                .iter()
                .filter(|id| **id == coordinator_id)
                .count();
            drop(model);

            let mut peers: Vec<String> = Vec::new();
            // 复读 trigger 的回复当空：既不进群聊，也不拿去 @ 下家，否则「继续」会一直被转发。
            let reply_for_peers = outcome
                .text
                .as_ref()
                .filter(|r| !is_echo_of_trigger(&trigger_for_peers, r));
            if let Some(reply) = reply_for_peers {
                if depth < MAX_PEER_HOPS {
                    let model = me.model.as_ref(ctx);
                    for name in cute_agent_group::parse_mentions(reply) {
                        if let Some(peer_id) = model.resolve_recipient(&name) {
                            if peer_id == recipient || peers.contains(&peer_id) {
                                continue;
                            }
                            if peer_id == coordinator_id
                                && coordinator_reentries >= MAX_COORDINATOR_REENTRIES
                            {
                                continue;
                            }
                            peers.push(peer_id);
                        }
                    }
                }
            }

            // 死链兜底：worker 说完没有 @ 任何人、且本轮不是「用户直接 @ 的那一跳」时，
            // 才让协调者出面收口。depth==0 是用户直接发起的回合——被 @ 的人回完没 @ 别人
            // 是正常的（用户问 architect、architect 答了就结束），不该被当死链让协调者转发一遍。
            // 协调者自己说完没 @ 人则正常结束，避免自我循环。
            let coordinator_fallback = peers.is_empty()
                && depth > 0
                && recipient != coordinator_id
                && coordinator_reentries < MAX_COORDINATOR_REENTRIES;
            if coordinator_fallback {
                peers.push(coordinator_id.clone());
            }

            if peers.is_empty() {
                ctx.notify();
            } else {
                // 先把本批 peer 全部记进 spoken，避免 peer 之间互相 @ 造成重复触发
                let mut next_spoken = spoken_snapshot.clone();
                next_spoken.extend(peers.iter().cloned());

                // peer 的 trigger = 刚发出的这条群消息（本回合有效 reply）。
                // 绝不能传最初用户短句（如「继续」）——那会让被 @ 的人无脑复读。
                // 无有效 reply（失败/复读被压制）才回落原始 trigger，并靠 routing_hint 说明卡点。
                let peer_trigger = reply_for_peers
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| trigger_for_peers.clone());

                for peer in peers {
                    let routing_hint = if coordinator_fallback && peer == coordinator_id {
                        Some(format!(
                            "{sender_name} 未能继续推进——阻塞、失败、复读或没有给出下一步。\
                             请你出面协调：分析卡点、指认下一步负责人，或向用户说明需要什么放行/决策。\
                             不要复述本条路由指令，也不要只回「继续」。"
                        ))
                    } else {
                        Some(format!(
                            "上一条群消息来自 {sender_name}，它 @ 了你，请针对它的内容回应。\
                             不要复述本条路由指令或用户原话，不要只回「继续」，直接给出你的回复。"
                        ))
                    };
                    me.dispatch_agent_turn(
                        peer,
                        peer_trigger.clone(),
                        routing_hint,
                        depth + 1,
                        &mut next_spoken.clone(),
                        ctx,
                    );
                }
                ctx.notify();
            }
        });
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

    /// 渲染头像：圆形背景 + 首字母。
    /// 按 member_id 查固定色表（ui-ux 规范），协调者额外加 2px 描边作为唯一指挥锚点。
    /// 用户用中性 slate（#64748B），worker 按成员分配品牌色；前景按底色反算（theme.font_color），
    /// 保证浅色/深色主题下首字母对比度都满足 12px 正文 4.5:1。
    fn render_avatar(
        initial: char,
        role_base: &str,
        is_user: bool,
        is_coordinator: bool,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let theme = Appearance::as_ref(app).theme();

        // 固定色表：用户中性、协调者 accent（锚点）、worker 按 role_base 分配品牌色。
        // 副本（qa-2）与基底（qa）同色家族——按 role_base 查，不按 member_id（uuid）match，
        // 否则所有 worker 都掉灰 0x606060（既有 bug，扩编前就是错的）。
        let (bg, with_border) = if is_user {
            (cuteui::color::ColorU::new(0x64, 0x74, 0x8B, 255).into(), false)
        } else if is_coordinator {
            (theme.surface_3(), true)
        } else {
            let c = match role_base {
                "product-manager" => cuteui::color::ColorU::new(0xA7, 0x8B, 0xFA, 255),
                "architect" => cuteui::color::ColorU::new(0x38, 0xBD, 0xF8, 255),
                "ui-ux" => cuteui::color::ColorU::new(0xF4, 0x72, 0xB6, 255),
                "frontend" => cuteui::color::ColorU::new(0x34, 0xD3, 0x99, 255),
                "backend" => cuteui::color::ColorU::new(0xFB, 0x92, 0x3C, 255),
                "devops" => cuteui::color::ColorU::new(0x2D, 0xD4, 0xBF, 255),
                "qa" => cuteui::color::ColorU::new(0xFB, 0xBF, 0x24, 255),
                _ => cuteui::color::ColorU::new(0x60, 0x60, 0x60, 255),
            };
            (c.into(), false)
        };

        // 前景色必须按底色自动选黑白：浅色主题下 background() 是白色，
        // 直接用它会在亮色头像上写出白字（qa 黄底 1.67:1，不可读）。
        let fg = theme.font_color(bg.into_solid());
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

    /// 渲染单条消息：头像 + (名字 + 气泡) 的行布局。
    fn render_message(&self, msg: &cute_agent_group::GroupMessage, app: &AppContext) -> Box<dyn Element> {
        let theme = Appearance::as_ref(app).theme();
        let group = &self.model.as_ref(app).group;

        let (is_user, is_coordinator, initial, name_label, msg_member_id, role_base) = match &msg.sender {
            MessageSender::User => (true, false, 'U', "You".to_string(), String::new(), "user".to_string()),
            MessageSender::Agent(id) => {
                let member = group.find_member_by_id(id);
                let name = member.map(|m| m.name.clone()).unwrap_or_else(|| id.clone());
                let is_coordinator = member
                    .map(|m| matches!(m.role, AgentRole::Coordinator))
                    .unwrap_or(false);
                let initial = name.chars().next().unwrap_or('A');
                // 名字行显示：name · 角色标题。harness 段已砍——8 个成员全是 claude，写出来是纯噪音，且和侧栏砍 harness 的方向一致。
                let title = self.model.as_ref(app).member_title(id);
                let label = format!("{name} · {title}");
                // 头像色按 role_base：副本 qa-2 与基底 qa 同色家族（ui-ux 第 1 条）。
                let base = if is_coordinator {
                    "coordinator".to_string()
                } else {
                    cute_agent_group::role_base_of(&name).to_string()
                };
                (false, is_coordinator, initial, label, id.clone(), base)
            }
            MessageSender::System => (false, false, 'S', "System".to_string(), String::new(), "system".to_string()),
        };

        let avatar = Self::render_avatar(initial, &role_base, is_user, is_coordinator, app);

        // 名字 + 气泡 纵向排列
        let mut content = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Start);

        content.add_child(
            Container::new(
                Text::new_inline(Cow::Owned(name_label), FamilyId(0), NAME_FONT_SIZE)
                    .with_color(theme.sub_text_color(theme.background()).into_solid())
                    .finish(),
            )
            .with_margin_bottom(0.)
            .finish(),
        );

        // 气泡：用户靠右用 accent，其他人靠左用 surface_2
        let bubble_bg = if is_user { theme.accent() } else { theme.surface_2() };
        let bubble_fg = if is_user {
            theme.background()
        } else {
            theme.foreground()
        };

        // 气泡内容：解析 @ 提及，渲染成高亮标签（像钉钉那样）；
        // 带截图时在文字下方放缩略图（点不开大图，P1 再接 Lightbox）。
        let text_content = self.render_message_content(&msg.content, bubble_fg.into_solid(), app);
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

        content.add_child(
            Container::new(bubble)
                .with_margin_top(4.)
                .finish(),
        );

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
            .with_child(
                Container::new(avatar)
                    .with_margin_right(10.)
                    .finish(),
            )
            .with_child(Shrinkable::new(1., content.finish()).finish());

        Container::new(row.finish())
            .with_margin_bottom(12.)
            .finish()
    }

    /// 渲染消息里的截图缩略图（LocalFile 走 Image 缓存，高度 140，圆角 8）。
    fn render_image_thumbnail(path: &str, app: &AppContext) -> Box<dyn cuteui::Element> {
        use cuteui::assets::asset_cache::AssetSource;
        use cuteui::image_cache::CacheOption;
        use cuteui::image_cache;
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
    ) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let cleaned = strip_markdown(content);
        let aliases = self.model.as_ref(app).mention_aliases();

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
                let matched = aliases.iter().find(|alias| rest.starts_with(alias.as_str()));
                if let Some(alias) = matched {
                    if !buf.is_empty() {
                        fragments.push(markdown_parser::FormattedTextFragment::plain_text(
                            std::mem::take(&mut buf),
                        ));
                    }
                    fragments.push(markdown_parser::FormattedTextFragment::inline_code(format!(
                        "@{deco}{alias}"
                    )));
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
                    let inner_alias = aliases
                        .iter()
                        .find(|a| a.as_str() == inner.trim())
                        .cloned();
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

        let formatted = markdown_parser::FormattedText::new([markdown_parser::FormattedTextLine::Line(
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
        .with_inline_code_properties(Some(cuteui::color::ColorU::new(0x1D, 0x6F, 0xEB, 255)), None)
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
            let avatar = Self::render_avatar(initial, &item.role_base, false, is_coordinator, app);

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
            // 不再拼 harness 段：8 个成员全是 claude，写出来是纯噪音，且 220px 限宽下放不下。
            let title = item.title.clone();
            let subtitle = if status_label.is_empty() {
                title
            } else {
                format!("{title} · {status_label}")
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
                member_row = member_row.with_child(
                    Container::new(status_dot).with_margin_left(6.).finish(),
                );
            }
            let member_row = member_row.finish();

            // 点击成员 → 把 @成员名 插入输入框（IM 式直接 @）。
            // 右键成员 → 打开成员菜单（新建副本 / 回收实例，出口按 instance_index 收窄）。
            let member_id = item.member_id.clone();
            let member_id_for_menu = item.member_id.clone();
            let root_position_id = self.context_menu_position_id.clone();
            let clickable_row = EventHandler::new(member_row)
                .on_left_mouse_down(move |ctx, _, _| {
                    ctx.dispatch_typed_action(AgentGroupAction::MentionMember(member_id.clone()));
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
    fn handle_member_menu_event(&mut self, event: &crate::menu::Event, ctx: &mut ViewContext<Self>) {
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
                let any_working = {
                    let model = self.model.as_ref(ctx);
                    model
                        .group
                        .members
                        .values()
                        .any(|m| matches!(m.status, AgentStatus::Working | AgentStatus::Spawning))
                };
                if !any_working {
                    // 没人在工作就不重复推系统消息，避免刷屏。
                    ctx.notify();
                    return;
                }
                ctx.update_model(&self.model, |m, _| m.stop_current_round());
                ctx.update_model(&self.model, |m, _| m.save());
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
            AgentGroupAction::OpenMemberContextMenu { member_id, position } => {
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
        let (n_working, n_waiting, n_failed) = group.members.values().fold(
            (0u32, 0u32, 0u32),
            |(w, a, f), m| match m.status {
                AgentStatus::Working | AgentStatus::Spawning => (w + 1, a, f),
                AgentStatus::Waiting => (w, a + 1, f),
                AgentStatus::Failed => (w, a, f + 1),
                _ => (w, a, f),
            },
        );
        let status_text = if n_working == 0 && n_failed == 0 {
            "等待中".to_string()
        } else {
            format!("工作中 {n_working} · 等待 {n_waiting} · 失败 {n_failed}")
        };

        let top_bar = Container::new(
            Text::new_inline(Cow::Owned(status_text), FamilyId(0), NAME_FONT_SIZE)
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

        for msg in &group.messages {
            messages_column.add_child(self.render_message(msg, app));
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

        let middle_area = Flex::row()
            .with_main_axis_size(MainAxisSize::Max)
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_child(
                Shrinkable::new(1., messages_area).finish(),
            )
            .with_child(
                // 侧栏限宽 220px + 纵向滚动（ui-ux 规范）：
                // 成员多或窗口矮时底部成员不再被裁掉且滚得到。
                ConstrainedBox::new(
                    Container::new(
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
                    .with_margin_left(0.)
                    .with_background(theme.surface_1())
                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.)))
                    .finish(),
                )
                .with_width(220.)
                .finish(),
            );

        // 消息区占满中间所有剩余高度；底部输入框固定高度
        main_layout.add_child(Shrinkable::new(1., middle_area.finish()).finish());

        // 输入框上方的 @ 补全下拉（打字 @ 时实时出现）
        if self.mention_query.is_some() && !self.mention_candidates.is_empty() {
            main_layout.add_child(self.render_mention_popup(app));
        }

        // 底部：输入框 —— 用 ui_builder().text_input() 包裹 EditorView
        // 这是 ExecutionProfileEditorView 验证过可工作的模式：
        // TextInput 内部用 ChildView::new(&editor) 渲染，焦点和键盘事件路由正确。
        let text_input = appearance
            .ui_builder()
            .text_input(self.input_editor.clone())
            .build()
            .finish();

        // 点击输入框任意位置都聚焦到编辑器（兜底，确保即使自动聚焦失败也能输入）
        let clickable_input = EventHandler::new(
            ConstrainedBox::new(text_input).with_max_height(MAX_INPUT_HEIGHT).finish(),
        )
        .on_left_mouse_down(|ctx, _, _| {
            ctx.dispatch_typed_action(AgentGroupAction::FocusEditor);
            DispatchEventResult::StopPropagation
        })
        .finish();

        main_layout.add_child(
            Container::new(clickable_input)
                .with_padding_left(16.)
                .with_padding_right(16.)
                .with_padding_top(8.)
                .with_padding_bottom(12.)
                .with_background(theme.background())
                .finish(),
        );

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
}

impl AgentRunOutcome {
    fn cancelled() -> Self {
        Self {
            text: None,
            exit_code: None,
            timed_out: false,
            cancelled: true,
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

/// 调用本地真实 agent CLI（claude -p）获取回复。
///
/// 这里不用模板/模拟，而是把构造好的提示词交给真实的 Claude Code CLI 执行，
/// 因此每个成员的回复都来自真实模型推理。
///
/// 执行模型（P0）：
/// - `--session-id <uuid>` 首次开新会话，`--resume <uuid>` 续上下文（每个 agent 自己的记忆）；
/// - 超时 30s：历史太长卡住时强制 kill 标 Failed，Failed 时 clear_session_id 重开新会话；
/// - 每个回合是独立进程，`kill_on_drop(true)` + 独立进程组兜底防僵尸；
/// - 超时或取消（Stop / 关页签）时显式 `kill_process_group`，不只标失败文案。
///
/// 运维约定日志字段（target=`agent_group`，供 @qa 证伪 / 本地 `tail`）：
/// `event member cwd bypass resume timeout_secs duration_ms exit_code timed_out stdout_bytes stderr_bytes`。
async fn run_agent_cli(
    cli: String,
    member: String,
    prompt: String,
    workspace_dir: std::path::PathBuf,
    bypass: bool,
    session_id: String,
    resuming: bool,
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

    let started = Instant::now();
    let started_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mut cmd = Command::new(&cli);
    cmd.arg("-p");
    // 首次 --session-id 开新会话；后续 --resume 续接，agent 有自己的记忆。
    let session_flag = if resuming { "--resume" } else { "--session-id" };
    cmd.arg(session_flag).arg(&session_id);
    if bypass {
        // bypassPermissions：群里的 agent 需要真正调用 cwork 技能（技能内部会读写文件、跑命令），
        // 非交互模式下无法回答权限弹窗，因此联调时显式放行。
        // 运维底线：默认关；只有联调显式置 true 才放行，且此时强制同时满足
        // max_inflight + 关页签杀子树 + 结构化运行日志。禁止再回到「写死 true」。
        cmd.arg("--permission-mode").arg("bypassPermissions");
    }
    cmd.arg(&prompt)
        .current_dir(&workspace_dir)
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
    //   agent_spawn{member_id,pid,cwd,session_id,started_at,bypass,resume}
    // qa 用 `grep 'agent_spawn{'` 按 pid 去重数在飞 claude 进程数。
    // pid 在 spawn 成功后才可知（进程组 0 下 pgid==pid），所以先打一条**不同事件名**的
    // 意图日志 agent_launch_intent——不能也叫 agent_spawn，否则 pid=-1 占位会污染 qa 的计数。
    log::info!(
        target: "agent_group",
        "agent_launch_intent{{member_id={member},pid=-1,cwd={},session_id={session_id},started_at={started_at_ms},bypass={bypass},resume={resuming}}}",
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
            };
        }
    };
    // process_group(0) 下 pgid == pid；留作取消/超时整组 kill。
    let pgid = child.id();
    // 真实 pid 到手，补一条精确 spawn（覆盖上面 pid=-1 的占位，便于 grep 统计）。
    log::info!(
        target: "agent_group",
        "agent_spawn{{member_id={member},pid={},cwd={},session_id={session_id},started_at={started_at_ms},bypass={bypass},resume={resuming}}}",
        pgid.unwrap_or(0),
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
            let stdout_text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let (text, truncated_stderr_bytes) = if !stdout_text.is_empty() {
                (Some(stdout_text), 0usize)
            } else {
                // stderr 截断到 200 字符，避免整段堆栈灌进气泡。
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if err.is_empty() {
                    (Some("（agent 没有返回内容）".to_string()), 0usize)
                } else {
                    let kept: String = err.chars().take(200).collect();
                    let kept_bytes = kept.as_bytes().len();
                    let truncated = stderr_bytes.saturating_sub(kept_bytes);
                    (
                        Some(format!("⚠️ agent 执行失败：{kept}")),
                        truncated,
                    )
                }
            };
            // 结构化 exit 事件（devops/qa 契约，字段名锁死）：
            //   agent_exit{member_id,pid,exit_code,duration_ms,timed_out,truncated_stderr_bytes}
            log::info!(
                target: "agent_group",
                "agent_exit{{member_id={member},pid={},exit_code={exit_code},duration_ms={duration_ms},timed_out=false,truncated_stderr_bytes={truncated_stderr_bytes}}}",
                pgid.unwrap_or(0),
            );
            AgentRunOutcome {
                text,
                exit_code: Some(exit_code),
                timed_out: false,
                cancelled: false,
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
                pgid.unwrap_or(0),
            );
            AgentRunOutcome {
                text: Some(format!("⚠️ agent 执行失败：{e}")),
                exit_code: None,
                timed_out: false,
                cancelled: false,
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
                pgid.unwrap_or(0),
            );
            AgentRunOutcome {
                text: Some(format!(
                    "⚠️ agent 响应超时（{timeout_secs}s），已强制终止"
                )),
                exit_code: None,
                timed_out: true,
                cancelled: false,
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
                pgid.unwrap_or(0),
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
        writeln!(f, "# 忽略 SIGTERM，仅 SIGKILL 能终止；模拟 claude 派生子命令").unwrap();
        writeln!(f, "trap '' TERM").unwrap();
        writeln!(f, "(\n  while true; do\n    echo child {marker}\n    sleep 0.2\n  done\n) &").unwrap();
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

        let session_id = uuid::Uuid::new_v4().to_string();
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
            session_id.clone(),
            false,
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
        let (pid, pgid, _, cmdline) = found
            .unwrap_or_else(|| panic!("10s 内未观察到 fake CLI 子进程，marker={marker}"));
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
        assert!(outcome.exit_code.is_none(), "被 kill 的进程不应有 exit_code");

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

        let session_id = uuid::Uuid::new_v4().to_string();
        let cancelled = Arc::new(AtomicBool::new(false));
        let handle = tokio::spawn(run_agent_cli(
            cli,
            "backend".to_string(),
            "回答两个字：收到".to_string(),
            std::env::current_dir().expect("current_dir"),
            true,
            session_id.clone(),
            false,
            cancelled.clone(),
        ));
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut found = None;
        while Instant::now() < deadline {
            if let Some(p) = ps_snapshot()
                .into_iter()
                .find(|(_, _, _, c)| c.contains(&session_id))
            {
                found = Some(p);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let (pid, pgid, _, _) = found
            .unwrap_or_else(|| panic!("30s 内未观察到真实 claude 子进程，session_id={session_id}"));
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
