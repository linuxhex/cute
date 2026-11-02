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
    MainAxisAlignment, MainAxisSize, Padding, ParentElement, Radius, ScrollbarWidth, Shrinkable, Text,
};
use cuteui::fonts::FamilyId;
use cuteui::ui_components::components::UiComponent;
use cuteui::units::IntoPixels;
use cuteui::{
    AppContext, Element, Entity, FocusContext, ModelHandle, SingletonEntity as _, TypedActionView,
    UpdateModel, View, ViewContext, ViewHandle,
};
use std::borrow::Cow;
use std::time::{Duration, Instant};

use crate::editor::{
    EditorView, Event as EditorEvent, PropagateAndNoOpNavigationKeys, SingleLineEditorOptions,
    TextOptions,
};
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
}

impl AgentGroupView {
    pub fn new(group_name: String, ctx: &mut ViewContext<Self>) -> Self {
        let pane_configuration = ctx.add_model(|_ctx| PaneConfiguration::new("Agent Group"));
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
        ctx.update_model(&self.model, |m, _| {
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

        // 3. 决定谁来回话（P0 路由规则，真源在 crate 的 resolve_dispatch_targets，单测覆盖 TC-01~03）：
        //    - 显式 @all / @所有人 / @全员 → 扇出给全体成员（含协调者）；
        //    - 普通 @(具体成员) → 只打被提及者（不去重，由 dispatch 去重）；
        //    - 无 @ → 只打协调者，禁止无 @ 时扇出全员。
        let targets: Vec<String> = {
            let model = self.model.as_ref(ctx);
            cute_agent_group::resolve_dispatch_targets(
                &trimmed,
                &model.coordinator_id(),
                &model.ordered_member_ids(),
                |name| model.resolve_recipient(name),
            )
        };

        let mut spoken = targets.clone();
        for target in targets {
            self.dispatch_agent_turn(target, trimmed.clone(), 0, &mut spoken, ctx);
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
        depth: usize,
        spoken: &mut Vec<String>,
        ctx: &mut ViewContext<Self>,
    ) {
        // 同一轮里每个成员只发言一次，避免 A→B→A 反复触发。
        spoken.push(recipient.clone());

        // 建任务记录（协调者回合不建任务）。任务板由此可见 Pending/Working/Done。
        let task_id = ctx.update_model(&self.model, |m, _| {
            m.open_task_for(&recipient, trigger.chars().take(80).collect::<String>())
        });

        let (prompt, workspace_dir, bypass, session_id, resuming) = {
            let model = self.model.as_ref(ctx);
            let existing = model.session_id_for(&recipient).map(|s| s.to_string());
            let (sid, resuming) = match existing {
                Some(sid) => (sid, true),
                None => (uuid::Uuid::new_v4().to_string(), false),
            };
            (
                model.build_agent_prompt(&recipient, &trigger),
                model.workspace_dir().to_path_buf(),
                model.bypass_permissions(),
                sid,
                resuming,
            )
        };

        // 首次回合就把 session_id 记下来，后续 `--resume` 才能续上下文。
        // 提前记录而不是等成功：即使本轮失败，下一轮也复用同一 id，避免会话分裂。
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
            "agent_group_dispatch member={recipient} depth={depth} workspace={} bypass={bypass} resuming={resuming} max_inflight={}",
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
                if let Some(reply) = &outcome.text {
                    m.push_agent_reply(&recipient_for_task, reply.clone());
                }
                m.save();
            });
            me.scroll_state.scroll_to(f32::MAX.into_pixels());

            // 取消（用户 Stop）不接力；失败继续走下方兜底——卡住必须有人收口。
            if outcome.cancelled {
                ctx.notify();
                return;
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
            if let Some(reply) = &outcome.text {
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

            // 死链兜底：worker 说完没有 @ 任何人（阻塞/失败/没给下一步），协调者必须出面收口，
            // 不允许对话就此卡住。协调者自己说完没 @ 人则正常结束，避免自我循环。
            // 即使到达 MAX_PEER_HOPS，也允许协调者多走这最后一轮。
            let coordinator_fallback = peers.is_empty()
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

                // 每个被 @ 的成员各起一个回合，prompt 里带上触发它的消息。
                // 后缀用成员名（不是 uuid），并明确禁止复述原文。
                for peer in peers {
                    let peer_trigger = if coordinator_fallback && peer == coordinator_id {
                        format!(
                            "{trigger_for_peers}\n\n\
                             （{sender_name} 未能继续推进——阻塞、失败或没有给出下一步。\
                             请你出面协调：分析卡点、指认下一步负责人，或向用户说明需要什么放行/决策。\
                             不要复述本条提示。）"
                        )
                    } else {
                        format!(
                            "{trigger_for_peers}\n\n\
                             （上一条群消息来自 {sender_name}，它 @ 了你，请针对它的内容回应。\
                             不要复述本条提示或用户原话，直接给出你的回复。）"
                        )
                    };
                    me.dispatch_agent_turn(
                        peer,
                        peer_trigger,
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
        member_id: &str,
        is_user: bool,
        is_coordinator: bool,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let theme = Appearance::as_ref(app).theme();

        // 固定色表：用户中性、协调者 accent（锚点）、worker 按成员分配品牌色。
        let (bg, with_border) = if is_user {
            (cuteui::color::ColorU::new(0x64, 0x74, 0x8B, 255).into(), false)
        } else if is_coordinator {
            (theme.surface_3(), true)
        } else {
            let c = match member_id {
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

        let (is_user, is_coordinator, initial, name_label, msg_member_id) = match &msg.sender {
            MessageSender::User => (true, false, 'U', "You".to_string(), String::new()),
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
                (false, is_coordinator, initial, label, id.clone())
            }
            MessageSender::System => (false, false, 'S', "System".to_string(), String::new()),
        };

        let avatar =
            Self::render_avatar(initial, &msg_member_id, is_user, is_coordinator, app);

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

        // 气泡内容：解析 @ 提及，渲染成高亮标签（像钉钉那样）
        let bubble_content =
            self.render_message_content(&msg.content, bubble_fg.into_solid(), app);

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

        // 扫描文本：遇到 @ 且后面紧跟一个已知成员名/中文标题，就切成高亮片段。
        // 支持「请@前端看下」这种中间没空格的中文写法。
        let chars: Vec<char> = cleaned.chars().collect();
        let mut fragments: Vec<markdown_parser::FormattedTextFragment> = Vec::new();
        let mut buf = String::new();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '@' {
                let rest: String = chars[i + 1..].iter().take(64).collect();
                let matched = aliases.iter().find(|alias| rest.starts_with(alias.as_str()));
                if let Some(alias) = matched {
                    if !buf.is_empty() {
                        fragments.push(markdown_parser::FormattedTextFragment::plain_text(
                            std::mem::take(&mut buf),
                        ));
                    }
                    fragments.push(markdown_parser::FormattedTextFragment::inline_code(format!(
                        "@{alias}"
                    )));
                    i += 1 + alias.chars().count();
                    continue;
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
        let group = &self.model.as_ref(app).group;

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

        let ordered_ids = self.model.as_ref(app).ordered_member_ids();
        for member in ordered_ids
            .iter()
            .filter_map(|id| group.find_member_by_id(id))
        {
            let is_coordinator = matches!(member.role, AgentRole::Coordinator);
            let initial = member.name.chars().next().unwrap_or('A');
            let avatar =
                Self::render_avatar(initial, &member.member_id, false, is_coordinator, app);

            // 状态色语义拆开（ui-ux 修正版）：
            // Working/Spawning→accent；Done→绿；Waiting→弱化（不写文字，避免噪音）；
            // Blocked→warning 黄（#C28000 语义）；Failed→failed_block_color（随主题自适应，色盲可辨）。
            // 注意：theme 的色值是 cute_core::ui::theme::Fill，与本文件 import 的
            // cuteui::elements::Fill（用于 Fill::None）是两个类型，这里用全路径避免歧义。
            let status_color: cute_core::ui::theme::Fill = match member.status {
                AgentStatus::Working | AgentStatus::Spawning => theme.accent(),
                AgentStatus::Done => theme.ui_green_color().into(),
                AgentStatus::Waiting => theme.sub_text_color(theme.background()),
                AgentStatus::Blocked => theme.ui_warning_color().into(),
                AgentStatus::Retiring => theme.sub_text_color(theme.background()),
                AgentStatus::Failed => theme.failed_block_color(),
            };
            // 状态文字：只非 Waiting 才追加可读标签，不只靠颜色传达；Waiting 用弱化色不写文字。
            let status_label: &str = match member.status {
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
            let title = self.model.as_ref(app).member_title(&member.member_id);
            let subtitle = if status_label.is_empty() {
                title
            } else {
                format!("{title} · {status_label}")
            };
            // 状态行配色：Working→accent，Done→绿，Blocked→黄，Failed→红，其余弱化。
            let subtitle_color: cute_core::ui::theme::Fill = match member.status {
                AgentStatus::Working | AgentStatus::Spawning => theme.accent(),
                AgentStatus::Done => theme.ui_green_color().into(),
                AgentStatus::Blocked => theme.ui_warning_color().into(),
                AgentStatus::Failed => theme.failed_block_color(),
                _ => theme.sub_text_color(theme.background()),
            };

            let info_column = Flex::column()
                .with_cross_axis_alignment(CrossAxisAlignment::Start)
                .with_child(
                    Text::new_inline(Cow::Owned(member.name.clone()), FamilyId(0), NAME_FONT_SIZE)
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
            if !matches!(member.status, AgentStatus::Waiting) {
                member_row = member_row.with_child(
                    Container::new(status_dot).with_margin_left(6.).finish(),
                );
            }
            let member_row = member_row.finish();

            // 点击成员 → 把 @成员名 插入输入框（IM 式直接 @）。
            let member_id = member.member_id.clone();
            let clickable_row = EventHandler::new(member_row)
                .on_left_mouse_down(move |ctx, _, _| {
                    ctx.dispatch_typed_action(AgentGroupAction::MentionMember(member_id.clone()));
                    DispatchEventResult::StopPropagation
                })
                .finish();

            column.add_child(
                Container::new(clickable_row)
                    .with_margin_bottom(8.)
                    .finish(),
            );
        }

        // 背景与圆角挪到调用点外层：纵向滚动时面板底色不能跟着内容一起滚走。
        Container::new(column.finish())
            .with_padding(Padding::uniform(12.))
            .finish()
    }
}

impl Entity for AgentGroupView {
    type Event = PaneEvent;
}

#[derive(Debug)]
pub enum AgentGroupAction {
    /// 发送当前输入的消息（备用入口，主流程走 EditorEvent::Enter）。
    SendMessage,
    /// 「停止本轮」：先置 `cancelled` 标志（在飞 Runner 200ms 内察觉后整组 kill 子树），
    /// 再重置 Working 成员 + 活跃任务标 Cancelled + 推系统消息。
    /// kill 子树 → 等 exit → 标 Cancelled → 成员回 Waiting 已闭环（见 §6.4-2），非只清内存态。
    StopRound,
    /// 点击输入框时把焦点交给编辑器。
    FocusEditor,
    /// 点击成员列表里的某人：把 `@成员名` 插入输入框（IM 式直接 @）。
    MentionMember(String),
    /// 点击 @ 补全下拉里的候选。
    SelectMention(usize),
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
            AgentGroupAction::MentionMember(member_id) => {
                let name = self.model.as_ref(ctx).member_name(member_id);
                if !name.is_empty() {
                    self.insert_mention(&name, ctx);
                }
            }
            AgentGroupAction::SelectMention(idx) => {
                self.apply_mention(*idx, ctx);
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
            // 当 view 获得焦点时，转发到输入编辑器
            ctx.focus(&self.input_editor);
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

        // 消息流可滚动（Scrollable 只支持左右 padding，上下用外层 Container 补）
        let messages_scroll = ClippedScrollable::vertical(
            self.scroll_state.clone(),
            Container::new(messages_column.finish())
                .with_padding_top(16.)
                .with_padding_bottom(16.)
                .finish(),
            ScrollbarWidth::Auto,
            theme.disabled_text_color(theme.background()).into(),
            theme.main_text_color(theme.background()).into(),
            Fill::None,
        )
        .with_padding_start(16.)
        .with_padding_end(16.)
        .finish();

        let middle_area = Flex::row()
            .with_main_axis_size(MainAxisSize::Max)
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_child(
                Shrinkable::new(1., messages_scroll).finish(),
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

        Container::new(main_layout.finish())
            .with_background(theme.background())
            .finish()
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
/// - `--session-id <uuid>` 首次开新会话，`--resume <uuid>` 续上下文；
/// - 每个回合是独立进程，`kill_on_drop(true)` + 独立进程组兜底防僵尸；
/// - 超时或取消（Stop / 关页签）时显式 `kill_process_group`，不只标失败文案。
///
/// 运维约定日志字段（target=`agent_group`，供 @qa 证伪 / 本地 `tail`）：
/// `event member cwd bypass resume timeout_secs duration_ms exit_code timed_out stdout_bytes stderr_bytes`。
///
/// `cli` 是实际执行的 harness CLI：生产固定 `"claude"`；集成测试注入 fake 脚本，
/// 规避 600s 超时与联网，同时真机验证整组 kill 不残留派生孙进程。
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
    // 首次用 --session-id 固定会话；后续 --resume 续接，群聊多轮才有记忆。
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
