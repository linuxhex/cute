//! 会话状态的**单一取数源**：横排页签、竖排页签、以及后续的灵动岛都必须走这里。
//!
//! 为什么要单点：`app/src/tab.rs` 的页签指示器曾经只读 `BlocklistAIHistoryModel`
//! （只覆盖 Panel 托管会话），于是终端里手敲 `claude`/`qoder` 这类**外部 CLI agent**
//! 永远解析不出状态，运行中的点环整块消失（回归根因）。而竖排页签的
//! `summary_conversation_status_for_terminal` 早已是正确的取数顺序。两处各写一份
//! 就会漂移，所以把那份正确实现提到这里，两边都调。
//!
//! 能力位标（[`AgentCapability`]）是本模块的第二条硬约束：不同 agent 的事件能力
//! 差别很大——codex 的 OSC-9 通知无法区分类型、一律映射成 `Stop`
//! （见 `terminal/cli_agent_sessions/listener/mod.rs` 的 `CodexSessionHandler`），
//! amp/copilot/goose 等连 handler 都没有。**能力缺失时必须降级显示，禁止猜**，
//! 否则页签上会出现一个永远不会变绿的"等待确认"，比没有状态更糟。

use std::collections::HashMap;
use std::time::Duration;

use panelui::{AppContext, Entity, EntityId, ModelContext, SingletonEntity};

use crate::ai::agent::conversation::ConversationStatus;
use crate::ai::blocklist::{BlocklistAIHistoryEvent, BlocklistAIHistoryModel, ConversationStatusUpdate};
use crate::pane_group::PaneGroup;
use crate::terminal::cli_agent_sessions::listener::{
    agent_supports_rich_status, is_agent_supported,
};
use crate::terminal::cli_agent_sessions::{
    CLIAgentSession, CLIAgentSessionsModel, CLIAgentSessionsModelEvent, ProbeBlockRef,
};
use crate::terminal::model::block::BlockState;
use crate::terminal::view::TerminalView;

/// 某个会话能把状态上报到什么程度。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AgentCapability {
    /// 插件事件流可区分 运行中/等待确认/完成（claude、qoder、gemini、opencode…）。
    pub rich_status: bool,
    /// 有 session handler 但上报不全（codex：所有事件都成 `Stop`，故只有"完成"可信）。
    pub has_handler: bool,
    /// Panel 自己托管的会话或云端任务。
    pub hosted: bool,
    /// 存在 CLI session 但没有任何 handler（仅靠启动命令探测到 agent 在跑）。
    pub command_detected: bool,
}

impl AgentCapability {
    /// 该能力下"等待确认"是否可信。不可信就不渲染该态。
    pub fn can_show_waiting(&self) -> bool {
        self.rich_status
    }

    /// 该能力下"完成"是否可信。命令探测路径没有任何结束事件，不可信。
    pub fn can_show_done(&self) -> bool {
        self.rich_status || self.has_handler || self.hosted
    }

    /// 该能力下"失败"是否可信。CLI 事件流目前没有失败态上报，仅托管会话有。
    pub fn can_show_failed(&self) -> bool {
        self.hosted
    }
}

/// 页签粒度的 agent 状态（由 [`ConversationStatus`] 投影而来，专供页签图形语言）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabAgentStatus {
    /// 运行中：8 点圆环。`spinning == true` 时旋转，否则静态暗显。
    Working { spinning: bool },
    /// 等待用户确认/授权：同一个点环**冻结** + 琥珀色（静态，不吃重绘）。
    Waiting,
    /// 已结束且**尚未被用户查看**：绿色对勾。
    Done,
    /// 失败：红色三角。
    Failed,
    /// 空闲 / 已查看 / 能力不足以下结论：只留去色的 agent 身份图标。
    Idle,
}

/// 单个 terminal view 的状态 + 能力。
#[derive(Clone)]
struct Resolved {
    status: Option<ConversationStatus>,
    capability: AgentCapability,
    terminal_view_id: EntityId,
    /// 该会话当前是否仍真实存在（CLI session 或托管会话）。
    /// `EntityId` 会被 recycle（reviewer 缺陷 2），用它兜住陈旧 latch。
    live: bool,
    /// `status` 是由**块存活证据**折算出来的（命令探测路径），而不是插件事件/托管
    /// 会话直接给出的。只认事件通道的消费方（竖排页签的会话状态）要据此过滤掉它。
    from_probe: bool,
    /// 「结束」有硬证据：钉住的块已 finish。命令探测路径没有 `Stop` 事件、能力闸
    /// （[`AgentCapability::can_show_done`]）也一直是关的，靠这个位才允许亮完成态，
    /// 这样既补上「无插件看不到已结束」，又不放宽通道语义（不拿块证据冒充插件事件）。
    hard_ended: bool,
}

/// 「本轮完成还没被看过」的门闩。
///
/// 为什么不能复用通知中心的未读位（reviewer 缺陷 3 + 4，均已核实）：
/// * `BlocklistAIController::should_trigger_notification()` 在 **app 处于聚焦时
///   直接返回 false**，而 app 聚焦是常态 → 多数 `Success` 根本不会建通知项，
///   ✅ 也就永远不出现；
/// * `Success → InProgress` 会让编排层发 `Restarted`，通知被抑制；即便不抑制，
///   通知项按 origin **去重**，第二轮 `Success` 只会 update 而不是 create，
///   `read_at` 仍非空 → 同一个会话只有一次能亮 ✅。
///
/// 所以这里自建一份按 `terminal_view_id` 记的门闩，由两条既有事件流喂：
/// `Success` 置位，`InProgress/Blocked/Ended` 复位，页签激活时由
/// `workspace/view.rs` 调 [`AgentTabLatchModel::clear`] 复位。
pub struct AgentTabLatchModel {
    /// 「本轮完成未查看」的按面板登记。两种来源必须分开，因为复位条件不同：
    /// - [`PendingDone::Event`]：插件事件 / 托管会话上报的 Success，沿用 HEAD 语义
    ///   （InProgress·Blocked·Ended 复位、激活页签 clear）。
    /// - [`PendingDone::Probe`]：命令探测会话——它没有 Stop 事件，结束证据是「钉住的块
    ///   已 finish」。这种条目必须额外满足：同一面板上开了新会话（`Started`）即作废，
    ///   且每次显示前都要拿存下来的 `ProbeBlockRef` 重新验到同一个块确实已 finish。
    ///   否则 `EntityId` 被 recycle 到别的面板时，会把上一轮的对勾挂到别人脸上。
    pending_done: HashMap<EntityId, PendingDone>,
}

/// 见 [`AgentTabLatchModel::pending_done`]。
#[derive(Clone, Debug)]
pub enum PendingDone {
    Event,
    Probe {
        pin: ProbeBlockRef,
        seen_at: instant::Instant,
    },
}

impl AgentTabLatchModel {
    pub fn new(ctx: &mut ModelContext<Self>) -> Self {
        let pending_done = HashMap::default();

        // CLI agent 事件流
        let sessions_model = CLIAgentSessionsModel::handle(ctx);
        ctx.subscribe_to_model(&sessions_model, move |me, event, _ctx| match event {
            CLIAgentSessionsModelEvent::StatusChanged {
                terminal_view_id,
                status,
                ..
            } => match status {
                crate::terminal::cli_agent_sessions::CLIAgentSessionStatus::Success => {
                    me.pending_done
                        .insert(*terminal_view_id, PendingDone::Event);
                }
                crate::terminal::cli_agent_sessions::CLIAgentSessionStatus::InProgress => {
                    // 新一轮开始：上一轮的 ✅ 立刻失效（reviewer 缺陷 3）
                    me.pending_done.remove(terminal_view_id);
                }
                crate::terminal::cli_agent_sessions::CLIAgentSessionStatus::Blocked { .. } => {
                    me.pending_done.remove(terminal_view_id);
                }
            },
            CLIAgentSessionsModelEvent::Ended {
                terminal_view_id, ..
            } => {
                me.pending_done.remove(terminal_view_id);
            }
            // 同一面板上起了新会话：上一轮「探测会话刚跑完」那条对勾立刻作废。
            // 只清 Probe，不动 Event —— 后者是 HEAD 既有时序（靠 InProgress/Ended 复位），
            // 在这里顺手清掉会改变插件会话的 ✅ 行为。
            CLIAgentSessionsModelEvent::Started {
                terminal_view_id, ..
            } => {
                if matches!(
                    me.pending_done.get(terminal_view_id),
                    Some(PendingDone::Probe { .. })
                ) {
                    me.pending_done.remove(terminal_view_id);
                }
            }
            CLIAgentSessionsModelEvent::InputSessionChanged { .. }
            | CLIAgentSessionsModelEvent::SessionUpdated { .. } => {}
        });

        // 托管会话 / 云端任务事件流
        let history_model = BlocklistAIHistoryModel::handle(ctx);
        ctx.subscribe_to_model(&history_model, move |me, event, _ctx| {
            // Restored 一律忽略：重启/恢复不能凭空造出一个「本轮完成未查看」
            // （reviewer 缺陷 10）
            let BlocklistAIHistoryEvent::UpdatedConversationStatus {
                terminal_view_id,
                update,
                new_status,
                ..
            } = event
            else {
                return;
            };
            if matches!(update, ConversationStatusUpdate::Restored) {
                return;
            }
            match new_status {
                ConversationStatus::Success => {
                    me.pending_done
                        .insert(*terminal_view_id, PendingDone::Event);
                }
                ConversationStatus::InProgress | ConversationStatus::Cancelled => {
                    me.pending_done.remove(terminal_view_id);
                }
                ConversationStatus::Blocked { .. } | ConversationStatus::Error => {}
            }
        });

        Self { pending_done }
    }

    pub fn is_pending(&self, terminal_view_id: EntityId) -> bool {
        self.pending_done.contains_key(&terminal_view_id)
    }

    /// 该面板是否挂着「命令探测会话刚跑完」这条待显示的对勾；是则给出当初钉住的块，
    /// 由调用方**重新验到**该块确实已 finish 才准显示。
    ///
    /// 为什么不直接返回 bool：探测会话随块完成就被 `remove_session`，waterfall 之后再也
    /// 看不到它的会话，只剩这条记录 + 面板上那块历史。重新验块同时兜住两种串味——
    /// 面板被 recycle 后那块历史不属于记录里的会话（id/命令文本对不上），以及块被改写。
    pub fn pending_probe_done(&self, terminal_view_id: EntityId) -> Option<&ProbeBlockRef> {
        match self.pending_done.get(&terminal_view_id) {
            Some(PendingDone::Probe { pin, seen_at })
                if seen_at.elapsed() < PENDING_PROBE_DONE_TTL =>
            {
                Some(pin)
            }
            _ => None,
        }
    }

    /// 命令探测会话的块完成处调用：记下「这个面板、这个块，刚跑完」。
    pub fn mark_probe_done(&mut self, terminal_view_id: EntityId, pin: ProbeBlockRef) {
        let seen_at = instant::Instant::now();
        self.pending_done
            .insert(terminal_view_id, PendingDone::Probe { pin, seen_at });
    }

    /// 用户切到该页签 → ✅ 熄灭。
    ///
    /// 陈旧 `EntityId`（被 recycle 的 pane）无需专门清理：本集合只在
    /// `resolve_tab_status` 命中「当前存活的 agent 会话」时被查询，
    /// 且 `Success/InProgress/Ended` 会持续复位，集合有界。
    pub fn clear(&mut self, terminal_view_id: EntityId) {
        self.pending_done.remove(&terminal_view_id);
    }
}

impl Entity for AgentTabLatchModel {
    type Event = ();
}

impl SingletonEntity for AgentTabLatchModel {}

/// 取数 waterfall 的**唯一内核**：横排页签、竖排页签、灵动岛都从这里取同一份判定，
/// 不再按载体分叉（用户口径：状态永远有载体——窗口可见时页签承载、全部最小化时岛承载，
/// 两处对同一会话必须给出同一个答案）。顺序不可随意调整：
/// 插件事件（最权威）→ 托管/环境会话 → 块存活证据 → 刚结束的块补记 → 无状态。
fn resolve_view_with(terminal_view: &TerminalView, app: &AppContext) -> Resolved {
    let terminal_view_id = terminal_view.id();
    let cli_session = CLIAgentSessionsModel::as_ref(app).session(terminal_view_id);

    let mut capability = AgentCapability::default();
    if let Some(session) = cli_session {
        // 三个位标各自独立取，不能互相推导（reviewer 缺陷 5）：
        // codex 是 has_handler=true + rich_status=false，若用 rich 推 has_handler，
        // codex 的「完成」就永远不可信、圆圈会退化成静态。
        let is_unknown_agent = matches!(session.agent, crate::terminal::CLIAgent::Unknown);
        capability.has_handler = !is_unknown_agent && is_agent_supported(&session.agent);
        capability.rich_status = session.listener.is_some()
            && !is_unknown_agent
            && agent_supports_rich_status(&session.agent);
        capability.command_detected = session.listener.is_none();
    }

    // 1. 插件上报的 CLI agent 事件态（最权威，含 Blocked）
    if capability.rich_status {
        if let Some(session) = cli_session {
            return Resolved {
                status: Some(session.status.to_conversation_status()),
                capability,
                terminal_view_id,
                live: true,
                from_probe: false,
                hard_ended: false,
            };
        }
    }

    // 2. Panel 托管会话 / ambient / 云端任务
    let is_ambient = terminal_view.is_ambient_agent_session(app);
    let has_conversation = terminal_view.selected_conversation_display_title(app).is_some();
    if has_conversation || is_ambient {
        capability.hosted = BlocklistAIHistoryModel::as_ref(app)
            .active_conversation(terminal_view_id)
            .is_some();
        return Resolved {
            status: terminal_view.selected_conversation_status_for_display(app),
            capability,
            terminal_view_id,
            live: true,
            from_probe: false,
            hard_ended: false,
        };
    }

    // 3. 原来这里有一步「有 handler 但上报不全（codex 式）→ 直接读 handler 维护的
    //    status」，现已**整步删除**。删除理由（这是判据可信度问题，不是整理代码）：
    //    codex 的 OSC 9 通知在 handler 里一律折算成 `Stop`（listener/mod.rs 的 try_parse，
    //    测试也钉死了「任何文本都算 Stop」），分不清「进程结束」和「在等你批准」。
    //    采信它会把「要你操作」显示成「已结束」——比虚报运行中更伤，因为你不会再去看它。
    //    而它没有可信事件源时，这一步读到的只是会话创建初值 `InProgress`，会把挂着不动
    //    的会话永久虚报成运行中（实测踩过：岛 29s 不熄灭）。两头都不可信，所以让 codex
    //    落到下面第 4 步的块证据：运行中=块仍 Executing，结束=块 finish。
    //    代价如实说明：codex 从此在页签也显形（运行中 / ✅），这是「两面同源」的必然结果，
    //    不是副作用；它的「待确认」仍然不可得（没有可区分的事件，且不允许猜）。

    // 4. 块证据：判活/判结束只认会话钉住的那个块的存活证据。
    //    准入门槛从「listener 为空」改成「手上有钉住的块」——后者才是「这块面板有可
    //    用的进程级证据」的准确表达，也正好把 codex（有 listener 但事件不可信）纳进来，
    //    同时把 rich 插件会话排除在外（它们的 pin 在接管时已被清掉）。
    //    - 块在 Executing → 进程活着，哪怕整段不吐日志也一直算运行中（修「在跑但
    //      还没刷日志被显示成已结束」）；
    //    - 块已 finish → 结束的硬证据；
    //    - 证据不可信（无 shell 集成等）→ 不猜，落最后一步显示闲置。
    if cli_session.is_some_and(|s| s.probe_block.is_some()) {
        if let Some(session) = cli_session {
            // `quiet` 与块状态在同一次 model 锁里一起算出（见 classify_block），这里不再二次加锁。
            match probe_liveness(terminal_view, session) {
                (ProbeLiveness::Alive, quiet) => {
                    // 块在 Executing（进程还活着）还不够——交互式 claude/qoder/codex 答完一轮
                    // 停在它自己的提示符等输入时，进程不退出、块也不 finish。真正的「还在
                    // 干活」判据是 **PTY 最近有输出字节**：思考/流式/跑工具时屏幕每帧重绘都有
                    // 字节；给出最终答案后静止等输入就不再发字节（光标闪烁不走 PTY）。
                    // 静默超过窗口 → 判本轮结束（对勾），而不是继续转环。
                    return Resolved {
                        status: Some(if quiet {
                            ConversationStatus::Success
                        } else {
                            ConversationStatus::InProgress
                        }),
                        capability,
                        terminal_view_id,
                        live: true,
                        from_probe: true,
                        // 静默收口这条没有插件事件 Stop，靠的是「进程活着但输出停止」，
                        // 归到 hard_ended 让岛/页签放行 ✅。
                        hard_ended: quiet,
                    };
                }
                (ProbeLiveness::Finished, _) => {
                    return Resolved {
                        status: Some(ConversationStatus::Success),
                        capability,
                        terminal_view_id,
                        live: true,
                        from_probe: true,
                        hard_ended: true,
                    };
                }
                (ProbeLiveness::Unknown, _) => {}
            }
        }
    }

    // 5. 「命令探测会话刚跑完」的补记。这类会话随块完成就被 remove_session，上一步之后
    //    waterfall 再也看不到它的会话，不补这一步的话「已结束」在岛和页签上都只会一闪
    //    而过、甚至根本不出现（无插件用户永远看不到自己那轮跑完了）。
    //    证据仍然只认硬事实：块完成处登记过的块身份，且**此刻在这块面板上重新验到**它
    //    确实已 finish（id + 命令文本一致）。重新验块同时兜住两种串味：EntityId 被
    //    recycle 到别的面板、以及该块后来被别的命令改写。
    if cli_session.is_none() {
        let latch = AgentTabLatchModel::as_ref(app);
        if let Some(pin) = latch.pending_probe_done(terminal_view_id) {
            if classify_block(terminal_view, pin).0 == ProbeLiveness::Finished {
                return Resolved {
                    status: Some(ConversationStatus::Success),
                    capability: AgentCapability {
                        command_detected: true,
                        ..Default::default()
                    },
                    terminal_view_id,
                    live: true,
                    from_probe: true,
                    hard_ended: true,
                };
            }
        }
    }

    // 无可信状态：会话还在（闲置的命令探测、能力不足的 agent）→ live 为真，由上层
    // 显示成闲置；会话已不存在 → 不进岛。
    Resolved {
        status: None,
        capability,
        terminal_view_id,
        live: cli_session.is_some(),
        from_probe: false,
        hard_ended: false,
    }
}

/// 页签/竖排页签用的取数入口：`allow_handler_only = false`，保持它们各自既有语义。
fn resolve_terminal_view(terminal_view: &TerminalView, app: &AppContext) -> Resolved {
    resolve_view_with(terminal_view, app)
}

/// 「命令探测会话刚才跑完」这条对勾的存活时长。
///
/// 为什么按时间过期而不只靠页签的「激活即复位」：岛是一条常驻、可扫视的状态条，这个 ✅
/// 的含义只是「刚才那一轮结束了」，属于短暂提示；让它无限期挂到用户去激活那个页签，就会
/// 把一条早就该消失的状态长期占在岛位上（探测会话结束后页签可能再也不会被激活）。120s
/// 覆盖「跑完 → 瞄一眼岛 → 回去看结果」的自然节奏（岛轮询 2s，足够显示几十轮）。
const PENDING_PROBE_DONE_TTL: Duration = Duration::from_secs(120);

/// 块仍 Executing 时，PTY 输出静默多久算「本轮答完、停下等输入」。
///
/// 取 4s：claude/qoder/codex 在思考、流式吐字、跑长工具（`cargo build` 等）期间，屏幕上的
/// spinner/计时器会持续重绘，PTY 字节流间隔远小于此；只有给出最终答案、真正静止下来才会
/// 连续静默超过 4s。太短会把工具间歇误判成结束（就是你最早报的"在跑显示成已结束"），太长
/// 则答完还多转几秒。4s 是这两头的折中。
const PROBE_OUTPUT_QUIET_WINDOW: Duration = Duration::from_secs(4);

/// 灵动岛用的取数入口。与页签**完全同一份判定、同一套显示语义**（用户口径：状态永远有
/// 载体——窗口可见时由页签承载，全部最小化时由岛承载，两处不能给出不同答案）。
fn resolve_island_view(terminal_view: &TerminalView, app: &AppContext) -> Resolved {
    resolve_view_with(terminal_view, app)
}

/// 单 pane 的**事件通道**会话状态，供竖排页签 Summary 行状态前缀使用。
///
/// 保持竖排既有过滤语义：`allow_handler_only=false` 保证 codex 那一步（岛专属）
/// 不会在这里冒出来；命令探测那条是由块证据**折算**的（`from_probe`），不是会话
/// 自己上报的，同样不进这条链。横排页签与灵动岛看的是 [`resolve_agent_status`]，
/// 那边才会用上折算态。
pub fn conversation_status_for_terminal_view(
    terminal_view: &TerminalView,
    app: &AppContext,
) -> Option<ConversationStatus> {
    let resolved = resolve_terminal_view(terminal_view, app);
    if resolved.from_probe {
        None
    } else {
        resolved.status
    }
}

/// 多 pane 聚合优先级：待确认 > 失败 > 运行中 > 完成 > 取消。
/// 与 `ai/blocklist/agent_view/orchestration_pill_bar.rs` 的 pill 排序键保持一致语义。
fn status_priority(status: &ConversationStatus) -> u8 {
    match status {
        ConversationStatus::Blocked { .. } => 0,
        ConversationStatus::Error => 1,
        ConversationStatus::InProgress => 2,
        ConversationStatus::Success => 3,
        ConversationStatus::Cancelled => 4,
    }
}

/// 页签内**所有** terminal pane 取最高优先级的状态。
///
/// 必须是全 pane 而不是仅聚焦 pane：`app/src/tab.rs` 的 `agent_indicator()` 刻意
/// 扫描全部 pane（否则页签非活动时指示器会消失），若状态只看聚焦 pane，
/// 「agent 跑在非聚焦 pane 里」的场景就永远拿不到状态——指示器亮、点环不转。
fn resolve_pane_group(pane_group: &PaneGroup, app: &AppContext) -> Option<Resolved> {
    let mut candidates: Vec<Resolved> = Vec::new();

    if let Some(terminal_view) = pane_group.focused_session_view(app) {
        candidates.push(resolve_terminal_view(terminal_view.as_ref(app), app));
    }
    for pane_id in pane_group.terminal_pane_ids() {
        let Some(terminal_view) = pane_group.terminal_view_from_pane_id(pane_id, app) else {
            continue;
        };
        let resolved = resolve_terminal_view(terminal_view.as_ref(app), app);
        // 聚焦 pane 已被首个分支收录，避免重复参与排序
        if !candidates.iter().any(|c| c.terminal_view_id == resolved.terminal_view_id) {
            candidates.push(resolved);
        }
    }

    // 有真实状态的候选里取最高优先级；全都拿不到状态时，退回「至少有个 agent」的
    // 那个候选（命令探测路径），让上层仍能按启发式显示运行中。
    let best_with_status = candidates
        .iter()
        .filter(|c| c.status.is_some())
        .min_by_key(|c| status_priority(c.status.as_ref().unwrap()));

    best_with_status.cloned().or_else(|| {
        candidates
            .into_iter()
            .find(|c| c.capability.rich_status || c.capability.command_detected)
    })
}

/// 状态的**唯一渲染闸门**：把 waterfall 的结论投影成页签与灵动岛共用的图形语言。
///
/// 过去页签（`resolve_tab_status`）和岛（`resolve_island_status`）各有一份投影逻辑，
/// 岛那份还额外带自己的输出高度基准——同一个会话两处能给出不同结论。现在判定与
/// 投影都收敛到这里，两个界面只剩**收录策略**的差别（横排页签需要「全 None 时退回
/// 命令探测候选」，岛需要「有会话就常驻」）。
///
/// 能力硬闸（[`AgentCapability::can_show_waiting`] / `can_show_done` /
/// `can_show_failed`）全部保留：证据不足以证明「等待/完成/失败」时绝不伪造。
/// 投影入口的**消费面**。判定真源只有一个（[`resolve_view_with`]），两个面吃的是同一份
/// 结论——包括命令探测的块存活证据，页签也照常吃，**不做「页签面把折算态压成闲置」的
/// 短路**：那会把用户批准的「页签与岛共用同一判活真源 + 去掉 `compute_agent_activity`
/// 里对聚焦页签直接 return false」那半条改进一起吃掉，页签上跑着的 agent 会从此永远
/// 不显示在跑。
///
/// 两面**没有任何显示差别**（用户口径：状态永远有载体——窗口可见时页签承载，全部最小化
/// 时岛承载，两处不能给出不同答案）。因此 `hard_ended`（块 finish 这条探测侧结束硬证据）
/// 在页签同样放行：HEAD 一直用 [`AgentCapability::can_show_done`] 把探测会话的 Success
/// 闸掉，代价是「岛不出现时，无插件用户看不见自己那轮跑完了」，这条代价由本次取消。
fn resolve_agent_status(resolved: Option<Resolved>, app: &AppContext) -> TabAgentStatus {
    let Some(resolved) = resolved else {
        return TabAgentStatus::Idle;
    };
    let capability = resolved.capability;
    match resolved.status {
        Some(ConversationStatus::InProgress) => TabAgentStatus::Working {
            // 插件事件在跑 → 转；命令探测的运行态由「钉住的块仍在 Executing」这条硬
            // 证据折算而来 → 也转（用户拍板：拿到结束硬证据之前一律转环，绝不因
            // 「暂时没刷日志」降级成已结束）。
            // codex / 托管会话没有这类证据可用 → 静态暗显（沿用页签既有语义）。
            //
            // 页签侧由此产生两条**本次修复的既定代价**，不是漏改：① 探测会话从「靠每帧
            // 输出高度启发式偶尔亮」变成「块存活就稳定亮/转」；② 聚焦页签的身份图标从
            // 30% 暗显变成全亮——因为 HEAD 的暗显恰恰来自 `compute_agent_activity` 里
            // `is_active_tab() → return false` 那个坑（用户正盯着看的页签反而拿不到证据），
            // 该坑是用户明确要求去掉的，②同源①。
            spinning: capability.rich_status || capability.command_detected,
        },
        Some(ConversationStatus::Blocked { .. }) if capability.can_show_waiting() => {
            TabAgentStatus::Waiting
        }
        // 完成态有两条可信来源：事件通道自己上报的 `Success`（能力闸），或命令探测
        // 钉住的块已 finish（`hard_ended`——这条路径没有 Stop 事件，能力闸本就是关的，
        // 但块 finish 是硬证据，够格）。两条对页签和岛一视同仁。
        Some(ConversationStatus::Success)
            if capability.can_show_done() || resolved.hard_ended =>
        {
            // 两条完成来源的复位语义不同，必须分开：
            // - `hard_ended`（命令探测）：完成是「块 finish / PTY 静默」这类**持续证据**折算
            //   出来的，没有「用户查看过就该灭」这回事——证据说结束就持续显示对勾，用户重新
            //   发问、PTY 又有字节流时，第 4 步会自己把它转回运行中。若这里也套 is_pending，
            //   静默答完的会话因从没写 latch 会掉进 Idle(空心圈)，正是「完成显示成圆」的根因。
            // - `can_show_done`（插件 Stop / 托管）：沿用 HEAD 的一次性门闩——✅ 只亮一轮，
            //   页签激活时 clear 复位。
            if resolved.hard_ended {
                TabAgentStatus::Done
            } else if resolved.live
                && AgentTabLatchModel::as_ref(app).is_pending(resolved.terminal_view_id)
            {
                TabAgentStatus::Done
            } else {
                TabAgentStatus::Idle
            }
        }
        Some(ConversationStatus::Error) if capability.can_show_failed() => TabAgentStatus::Failed,
        // 能力/证据不足以下结论的态（codex 的 Blocked、证据不可信或闲置的命令探测）
        // 一律闲置，不显示假状态。
        //
        // 这里曾对 command_detected 无条件兜底成 Working，把「手敲过 claude 但此刻
        // 闲置」的历史页签点亮并计入岛「运行中 +N」（用户看到的图标变红 / +2 虚报）；
        // 后来改用「输出在涨」这条弱证据，又把「在跑但还没吐日志」误判成已结束。
        // 现在只有第 4 步拿到 `Executing` 硬证据才会走上面的转环分支，两头都不猜。
        Some(_) | None => TabAgentStatus::Idle,
    }
}

/// 页签状态的唯一入口。
///
/// 不再需要调用方传「本轮输出是否在涨」：那种有状态启发式由渲染路径每帧回写基准，
/// 正是页签与岛互相污染源头，已由 [`probe_liveness`] 的只读块证据取代。
pub fn resolve_tab_status(pane_group: &PaneGroup, app: &AppContext) -> TabAgentStatus {
    resolve_agent_status(resolve_pane_group(pane_group, app), app)
}

/// 岛上一条会话的跳转目标。
///
/// 为什么要把定位**在取数时就带出来**、而不是点击时再去找：岛窗是
/// `Borderless | NonactivatingPanel`（见 `objc/window.m` 的 isIslandMode 路径），它
/// 既不是 key window 也不是 main window，任何「当前活动窗口 / 主窗口」推断都会算错
/// 目标窗口；而取数现场（遍历 WorkspaceRegistry）本来手里就握着 window_id，直接带上
/// 最可靠。
#[derive(Copy, Clone, Debug)]
pub struct IslandTarget {
    pub window_id: panelui::WindowId,
    /// 该页签（pane group）的稳定键，与 [`IslandItem::key`] 是同一个 EntityId。
    pub pane_group_id: EntityId,
    /// 具体那个 pane：状态可能来自**非聚焦** pane 里跑的 agent（聚合会扫全部 pane），
    /// 点进去要聚焦的就是它，而不是该页签当前的聚焦 pane。
    pub pane_id: crate::pane_group::PaneId,
}

/// 灵动岛（P3b 物理刘海岛）单条播报数据：`{会话稳定键, 页签标题, 状态, agent 身份图标, 跳转目标}`。
#[derive(Clone)]
pub struct IslandItem {
    /// 会话稳定键（用 pane group 的 EntityId）：控制器据此**对比前后状态**，只在状态**变化**时弹通知。
    pub key: EntityId,
    pub title: String,
    pub status: TabAgentStatus,
    /// 该会话所属 agent 的品牌图标（Claude 日芒 / Qoder / 终端…）。取不到（无授权素材的
    /// agent、或头像类）为 `None`，岛退化为只显示状态图形。
    pub agent_icon: Option<panel_core::ui::icons::Icon>,
    /// 点这一条要跳去的位置；`None` = 没有对应的真实面板（自检 demo 的合成条目），
    /// 岛据此让该行**不可点**，避免跳去一个不存在的位置。
    pub target: Option<IslandTarget>,
}

/// 取某页签（pane group）内**第一个有 agent 的** terminal view 的身份品牌图标，供灵动岛展示。
/// 与页签/竖排一致：聚焦 pane 优先，否则扫全部 terminal pane 找第一个能解析出身份的。
pub fn agent_identity_icon(
    pane_group: &PaneGroup,
    app: &AppContext,
) -> Option<panel_core::ui::icons::Icon> {
    use crate::ui_components::agent_icon::terminal_view_agent_icon_variant;
    use crate::ui_components::icon_with_status::identity_glyph;

    let terminal_view = pane_group
        .focused_session_view(app)
        .or_else(|| {
            pane_group
                .terminal_pane_ids()
                .find_map(|pane_id| pane_group.terminal_view_from_pane_id(pane_id, app))
        })?;
    let variant = terminal_view_agent_icon_variant(terminal_view.as_ref(app), app)?;
    identity_glyph(&variant)
}

/// 岛内播报排序键：待确认 > 失败 > 运行中 > 完成 > 空闲（与竖排/横排一致）。
pub fn island_priority(status: &TabAgentStatus) -> u8 {
    match status {
        TabAgentStatus::Waiting => 0,
        TabAgentStatus::Failed => 1,
        TabAgentStatus::Working { .. } => 2,
        TabAgentStatus::Done => 3,
        TabAgentStatus::Idle => 4,
    }
}

/// 命令探测会话（无插件 listener）的存活证据。
///
/// 这是页签、竖排页签、灵动岛**共用**的唯一判活真源。为什么不能用「输出高度有
/// 没有涨」：agent 思考、执行工具时会终端原地重绘（转轮动画）不涨行数，从启动到
/// 刷出第一行日志之间也没有增量——那条启发式把「在跑但还没吐字」判成已结束（用户
/// 原话：「有些运行在但是还没日志刷出来」）。为什么也不能直接读
/// `CLIAgentSession::status`：命令探测会话创建即 `InProgress`，之后只有插件事件
/// 能改它（`cli_agent_sessions/mod.rs` 的 `apply_event`），没插件就永远停在
/// `InProgress`，挂着不动也会被虚报成运行中（实测：岛 29s 不熄灭）。
///
/// 改成读 shell 集成给的硬证据：会话创建时钉住的那个命令块（`probe_block_id`）——
/// preexec 把它置为 `Executing`（agent 进程活着），命令返回后 finish 置为 `Done*`
/// （结束的硬证据）。**纯只读、无内部状态**，所以任何界面想调几次都行，不会再出现
/// 「两处各存一份基准、互相污染、结论打架」的老问题。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeLiveness {
    /// 钉住的块仍在执行：进程活着的硬证据 → 允许一直显示运行中。
    Alive,
    /// 钉住的块已跑完：结束的硬证据 → 才允许显示完成。
    Finished,
    /// 证据不可信或拿不到（无 shell 集成、恢复出来的历史块、块已被裁掉、状态含糊）
    /// → 一律降级闲置，既不转也不勾，禁止长期虚报运行中。
    Unknown,
}

/// 取命令探测会话的存活证据。只读终端模型，无任何回写。
fn probe_liveness(
    terminal_view: &TerminalView,
    session: &CLIAgentSession,
) -> (ProbeLiveness, bool) {
    match session.probe_block.as_ref() {
        Some(pin) => classify_block(terminal_view, pin),
        None => (ProbeLiveness::Unknown, false),
    }
}

/// 按「块身份」判定它当前反映的是「在跑」「跑完」还是「证据不可信」。
///
/// 判据是**合取式**，四个条件全满足才允许下结论；任一不满足一律 `Unknown`
/// （降级闲置：不转环也不画对勾）。宁可显示「不知道」，也不长期虚报运行中、
/// 更不把「暂时没日志」报成「已结束」。
///
/// 独立成函数是因为两条链要用同一套判据：会话还在时看它钉住的块；会话已随块完成
/// 被移除后（命令探测没有 `Stop` 事件可喂门闩）还要再认一次同一个块，才能让完成态
/// 亮一轮。
fn classify_block(terminal_view: &TerminalView, pin: &ProbeBlockRef) -> (ProbeLiveness, bool) {
    let model = terminal_view.model.lock();
    // 静默判据与块状态在**同一次 model 锁**里一起读，避免每个会话每次轮询锁两次 model
    // （岛 2s 全量扫所有 pane，重复加锁是纯浪费）。bool = PTY 是否已静默超窗口。
    let quiet = model.pty_output_quiet_for(PROBE_OUTPUT_QUIET_WINDOW);
    // 条件①：会话钉住的那个块必须还能在本终端的 blocks() 里查到。
    //   刻意不用 `active_block()`——它等于 `blocks().last()`，块一 finish 就立刻追加
    //   新的提示符块，拿它判活等于永远看不见结束。查不到 → 证据断了，既不能断定
    //   跑完也不能断定在跑。
    let Some(block) = model.block_list().block_with_id(&pin.block_id) else {
        return (ProbeLiveness::Unknown, quiet);
    };
    // 条件②：shell 集成可用。裸 bash/sh、docker attach、su、裸 SSH、无集成的 tmux
    //   不会送 preexec/precmd，块会永远停在 `BeforeExecution` 且永不 finish——这种
    //   块状不能证明任何事。
    let integration_ok = block.is_bootstrapped();
    // 条件③：块种类必须能代表前台命令。恢复出来的历史块（重启/快照）、后台输出块、
    //   Panel 自己插的静态块都不反映当前前台 agent 的进程状态。
    let kind_ok = !block.is_restored() && !block.is_background() && !block.is_static();
    // 条件④：块身份与会话一致。防块被复用/合并后 id 仍命中但内容已换成别的命令——
    //   那就不是在说本会话了，一律不认。
    let identity_ok = block.id() == &pin.block_id && block.command_to_string() == pin.command;

    if !(integration_ok && kind_ok && identity_ok) {
        return (ProbeLiveness::Unknown, quiet);
    }
    match block.state() {
        BlockState::Executing => (ProbeLiveness::Alive, quiet),
        BlockState::DoneWithExecution | BlockState::DoneWithNoExecution => {
            (ProbeLiveness::Finished, quiet)
        }
        // `BeforeExecution` 语义含糊：既可能是「命令已送 pty、preexec 还没回」，
        // 也可能是空闲的提示符块（precmd 会把块置回该态）→ 既不算活也不算结束。
        BlockState::BeforeExecution => (ProbeLiveness::Unknown, quiet),
        // 上面条件③已按 kind_ok 拦掉，这里只为穷尽匹配。
        BlockState::Background | BlockState::Static => (ProbeLiveness::Unknown, quiet),
    }
}

/// 岛版多 pane 聚合：与页签 [`resolve_pane_group`] 走**同一个** `resolve_terminal_view`
/// 取数（判定逻辑只有一份），差别只在**收录策略**：
/// - 页签需要「全都拿不到状态时退回命令探测候选」，好在没有任何可信状态时仍显示身份图标；
/// - 岛按「有会话就常驻」收：`live` 为真即占一条（渲染成闲置），会话结束/页签关闭
///   （`live=false`）才移除。
///
/// 岛以前单独实现过一份 waterfall（还自带输出高度基准），与页签各判各的，同一个会话
/// 两处结论能不一样——那是本次缺陷的结构性根因，现已合并为单一真源。
fn resolve_island_pane_group(
    pane_group: &PaneGroup,
    app: &AppContext,
) -> Option<Resolved> {
    let mut candidates: Vec<Resolved> = Vec::new();

    if let Some(terminal_view) = pane_group.focused_session_view(app) {
        candidates.push(resolve_island_view(terminal_view.as_ref(app), app));
    }
    for pane_id in pane_group.terminal_pane_ids() {
        let Some(terminal_view) = pane_group.terminal_view_from_pane_id(pane_id, app) else {
            continue;
        };
        let resolved = resolve_island_view(terminal_view.as_ref(app), app);
        // 聚焦 pane 已被首个分支收录，避免重复参与排序
        if !candidates
            .iter()
            .any(|c| c.terminal_view_id == resolved.terminal_view_id)
        {
            candidates.push(resolved);
        }
    }

    // 排序按渲染后的优先级（待确认>失败>运行中>完成>闲置）；无可信状态者折算成闲置一起参与。
    candidates.into_iter().filter(|c| c.live).min_by_key(|c| {
        let rendered = resolve_agent_status(Some(c.clone()), app);
        (
            island_priority(&rendered),
            c.status.as_ref().map(status_priority).unwrap_or(u8::MAX),
        )
    })
}

/// 岛上的会话名：与页签**当前显示的名字**完全一致。
/// - 用户手动改过页签名 → 用它；
/// - 竖排页签：取该会话那一行的主标题（与竖排页签同一取值链，hosted 会话显示会话标题、
///   CLI agent 显示定名后的会话名）；
/// - 横排页签：页签名就是 `display_title`（聚焦 pane 的 `preferred_tab_title`）。
fn island_title_matching_tab(
    pane_group: &PaneGroup,
    terminal_view_id: EntityId,
    app: &AppContext,
) -> String {
    use crate::workspace::tab_settings::TabSettings;
    if let Some(custom) = pane_group
        .custom_title(app)
        .filter(|t| !t.trim().is_empty())
    {
        return custom;
    }
    let vertical = panel_core::features::FeatureFlag::VerticalTabs.is_enabled()
        && *TabSettings::as_ref(app).use_vertical_tabs;
    if vertical {
        let view = pane_group
            .terminal_pane_ids()
            .into_iter()
            .filter_map(|pane_id| pane_group.terminal_view_from_pane_id(pane_id, app))
            .find(|v| v.id() == terminal_view_id);
        if let Some(view) = view {
            return crate::workspace::view::terminal_primary_title_for_view(view.as_ref(app), app);
        }
    }
    pane_group.display_title(app)
}

/// 收集**所有窗口**里有 agent 会话的页签，供物理刘海岛播报。
///
/// 取数与页签**完全同源**：同一个 [`resolve_terminal_view`] waterfall + 同一个
/// [`resolve_agent_status`] 渲染闸门（历史上岛另写一份并自持输出高度基准，两处会
/// 对同一会话给出不同结论，已合并）。岛独有的只是 [`resolve_island_pane_group`]
/// 的收录策略：有会话就常驻（哪怕渲染成闲置）。全程只读、无观察基准，所以调用方
/// 不需要再持有任何状态，也就不存在「谁先读谁污染」的问题。
pub fn collect_island_items(app: &AppContext) -> Vec<IslandItem> {
    use crate::workspace::WorkspaceRegistry;

    let mut items: Vec<IslandItem> = Vec::new();
    for (window_id, workspace) in WorkspaceRegistry::as_ref(app).all_workspaces(app) {
        let tab_count = workspace.read(app, |ws, _| ws.tab_count());
        for idx in 0..tab_count {
            let Some(pane_group) =
                workspace.read(app, |ws, _| ws.get_pane_group_view(idx).cloned())
            else {
                continue;
            };
            let resolved = resolve_island_pane_group(pane_group.as_ref(app), app);
            // 「有会话就常驻」：只要该页签存在活动会话（live）就收录，哪怕渲染成闲置
            // （跑完/静默）。无会话的普通 shell 页签 resolved=None → 跳过。
            let Some(resolved) = resolved else {
                continue;
            };
            let terminal_view_id = resolved.terminal_view_id;
            let status = resolve_agent_status(Some(resolved), app);
            let raw = island_title_matching_tab(pane_group.as_ref(app), terminal_view_id, app);
            let title = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            if title.trim().is_empty() {
                continue;
            }
            let agent_icon = agent_identity_icon(pane_group.as_ref(app), app);
            // 把「这条状态是哪个 pane 给出的」翻译成可跳转定位：聚合会扫全部 pane，
            // agent 可能跑在**非聚焦** pane 里，点岛就要落到真正在跑它的那个 pane 上，
            // 而不是该页签当前的聚焦 pane。找不到对应 pane（已被关掉/挪走）就留 None，
            // 该行随即变成不可点，不会跳去一个不存在的位置。
            let target = pane_group
                .as_ref(app)
                .terminal_pane_ids()
                .find(|pane_id| {
                    pane_group
                        .as_ref(app)
                        .terminal_view_from_pane_id(*pane_id, app)
                        .is_some_and(|view| view.id() == terminal_view_id)
                })
                .map(|pane_id| IslandTarget {
                    window_id,
                    pane_group_id: pane_group.id(),
                    pane_id,
                });
            items.push(IslandItem {
                key: pane_group.id(),
                title,
                status,
                agent_icon,
                target,
            });
        }
    }
    items.sort_by_key(|i| island_priority(&i.status));
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_puts_blocked_first() {
        let ordered = [
            ConversationStatus::Cancelled,
            ConversationStatus::Success,
            ConversationStatus::InProgress,
            ConversationStatus::Error,
            ConversationStatus::Blocked {
                blocked_action: "x".into(),
            },
        ]
        .iter()
        .map(status_priority)
        .collect::<Vec<_>>();
        assert_eq!(ordered, vec![4, 3, 2, 1, 0]);
    }

    #[test]
    fn command_detected_cannot_claim_done_or_waiting() {
        let cap = AgentCapability {
            rich_status: false,
            has_handler: false,
            hosted: false,
            command_detected: true,
        };
        assert!(!cap.can_show_waiting());
        assert!(!cap.can_show_done());
        assert!(!cap.can_show_failed());
    }

    #[test]
    fn codex_handler_may_claim_done_but_not_waiting() {
        // codex: 有 handler 但上报不全（OSC-9 一律 Stop）
        let cap = AgentCapability {
            rich_status: false,
            has_handler: true,
            hosted: false,
            command_detected: false,
        };
        assert!(!cap.can_show_waiting(), "codex 不能显示等待确认");
        assert!(cap.can_show_done(), "codex 可以显示完成");
    }
}
