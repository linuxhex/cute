//! 会话状态的**单一取数源**：横排页签、竖排页签、以及后续的灵动岛都必须走这里。
//!
//! 为什么要单点：`app/src/tab.rs` 的页签指示器曾经只读 `BlocklistAIHistoryModel`
//! （只覆盖 Cute 托管会话），于是终端里手敲 `claude`/`qoder` 这类**外部 CLI agent**
//! 永远解析不出状态，运行中的点环整块消失（回归根因）。而竖排页签的
//! `summary_conversation_status_for_terminal` 早已是正确的取数顺序。两处各写一份
//! 就会漂移，所以把那份正确实现提到这里，两边都调。
//!
//! 能力位标（[`AgentCapability`]）是本模块的第二条硬约束：不同 agent 的事件能力
//! 差别很大——codex 的 OSC-9 通知无法区分类型、一律映射成 `Stop`
//! （见 `terminal/cli_agent_sessions/listener/mod.rs` 的 `CodexSessionHandler`），
//! amp/copilot/goose 等连 handler 都没有。**能力缺失时必须降级显示，禁止猜**，
//! 否则页签上会出现一个永远不会变绿的"等待确认"，比没有状态更糟。

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use cuteui::{AppContext, Entity, EntityId, ModelContext, SingletonEntity};

use crate::ai::agent::conversation::ConversationStatus;
use crate::ai::blocklist::{BlocklistAIHistoryEvent, BlocklistAIHistoryModel, ConversationStatusUpdate};
use crate::pane_group::PaneGroup;
use crate::terminal::cli_agent_sessions::listener::{
    agent_supports_rich_status, is_agent_supported,
};
use crate::terminal::cli_agent_sessions::{CLIAgentSessionsModel, CLIAgentSessionsModelEvent};
use crate::terminal::view::TerminalView;

/// 某个会话能把状态上报到什么程度。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AgentCapability {
    /// 插件事件流可区分 运行中/等待确认/完成（claude、qoder、gemini、opencode…）。
    pub rich_status: bool,
    /// 有 session handler 但上报不全（codex：所有事件都成 `Stop`，故只有"完成"可信）。
    pub has_handler: bool,
    /// Cute 自己托管的会话或云端任务。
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
    pending_done: HashSet<EntityId>,
}

impl AgentTabLatchModel {
    pub fn new(ctx: &mut ModelContext<Self>) -> Self {
        let pending_done = HashSet::default();

        // CLI agent 事件流
        let sessions_model = CLIAgentSessionsModel::handle(ctx);
        ctx.subscribe_to_model(&sessions_model, move |me, event, _ctx| match event {
            CLIAgentSessionsModelEvent::StatusChanged {
                terminal_view_id,
                status,
                ..
            } => match status {
                crate::terminal::cli_agent_sessions::CLIAgentSessionStatus::Success => {
                    me.pending_done.insert(*terminal_view_id);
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
            CLIAgentSessionsModelEvent::Started { .. }
            | CLIAgentSessionsModelEvent::InputSessionChanged { .. }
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
                    me.pending_done.insert(*terminal_view_id);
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
        self.pending_done.contains(&terminal_view_id)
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

/// 取数 waterfall。**这是竖排页签原先那份实现的搬移**，顺序不可随意调整：
/// 插件事件（最权威）→ 托管/环境会话 → 无状态。
fn resolve_terminal_view(terminal_view: &TerminalView, app: &AppContext) -> Resolved {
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
            };
        }
    }

    // 2. Cute 托管会话 / ambient / 云端任务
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
        };
    }

    // 3. 只剩命令探测：没有可用状态，但确实有个 agent 挂着
    Resolved {
        status: None,
        capability,
        terminal_view_id,
        live: cli_session.is_some(),
    }
}

/// 单 pane 会话状态，取数 waterfall 与竖排页签原 `summary_conversation_status_for_terminal`
/// **逐字等价**（插件事件 → 托管/ambient → None）。竖排页签改为调用此函数即消除双实现，
/// 且**不改变竖排现有过滤语义**（命令探测/无 handler 者仍返回 None，不会凭空多出指示器）。
pub fn conversation_status_for_terminal_view(
    terminal_view: &TerminalView,
    app: &AppContext,
) -> Option<ConversationStatus> {
    resolve_terminal_view(terminal_view, app).status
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

/// 页签状态的唯一入口。
///
/// `agent_activity` 来自 `tab.rs` 的 `compute_agent_activity()`：它是**有状态**的
/// 输出高度增长启发式（`check_and_update_output_height` 会回写比较基准），且
/// `render_indicator` 每帧会跑 full + compact 两个 layout 变体，所以必须在每帧
/// 外层算一次再传进来，绝不能在本函数内调用。
pub fn resolve_tab_status(
    pane_group: &PaneGroup,
    agent_activity: bool,
    app: &AppContext,
) -> TabAgentStatus {
    let Some(resolved) = resolve_pane_group(pane_group, app) else {
        return TabAgentStatus::Idle;
    };

    let capability = resolved.capability;
    match resolved.status {
        Some(ConversationStatus::InProgress) => TabAgentStatus::Working {
            // 插件事件已明确在跑 → 直接转；仅命令探测 → 由输出增长启发式决定
            spinning: capability.rich_status || agent_activity,
        },
        Some(ConversationStatus::Blocked { .. }) if capability.can_show_waiting() => {
            TabAgentStatus::Waiting
        }
        Some(ConversationStatus::Success) if capability.can_show_done() => {
            // ✅ 只亮一轮：由 AgentTabLatchModel 记「本轮完成未查看」，
            // 页签激活时复位（见 workspace/view.rs 的 clear 调用）。
            if resolved.live
                && AgentTabLatchModel::as_ref(app).is_pending(resolved.terminal_view_id)
            {
                TabAgentStatus::Done
            } else {
                TabAgentStatus::Idle
            }
        }
        Some(ConversationStatus::Error) if capability.can_show_failed() => TabAgentStatus::Failed,
        // 能力不足以下结论的态（如 codex 的 Blocked、命令探测的 Success/Error）
        // 一律退回「运行中/空闲」，不显示假状态。
        //
        // 降级硬规则（analysis §3.4/§6「能力缺失时降级，禁止猜」）：命令探测路径
        // **没有插件事件、没有可信结束态**，只有「本轮输出确实在增长」(`agent_activity`)
        // 这一条真实产出证据时才算运行中；否则一律 Idle。此前对 command_detected 无条件
        // 兜底成 `Working{spinning:false}`，会让手敲过 claude/qoder 但此刻闲置的历史页签
        // 被点亮成品牌色 logo + 计入灵动岛「运行中 +N」——即用户看到的「图标变红 / +2 虚报」。
        Some(_) => {
            if capability.command_detected && agent_activity {
                TabAgentStatus::Working { spinning: true }
            } else {
                TabAgentStatus::Idle
            }
        }
        None => {
            if capability.command_detected && agent_activity {
                TabAgentStatus::Working { spinning: true }
            } else {
                TabAgentStatus::Idle
            }
        }
    }
}

/// 灵动岛（P3b 物理刘海岛）单条播报数据：`{会话稳定键, 页签标题, 状态, agent 身份图标}`。
#[derive(Clone)]
pub struct IslandItem {
    /// 会话稳定键（用 pane group 的 EntityId）：控制器据此**对比前后状态**，只在状态**变化**时弹通知。
    pub key: EntityId,
    pub title: String,
    pub status: TabAgentStatus,
    /// 该会话所属 agent 的品牌图标（Claude 日芒 / Qoder / 终端…）。取不到（无授权素材的
    /// agent、或头像类）为 `None`，岛退化为只显示状态图形。
    pub agent_icon: Option<cute_core::ui::icons::Icon>,
}

/// 取某页签（pane group）内**第一个有 agent 的** terminal view 的身份品牌图标，供灵动岛展示。
/// 与页签/竖排一致：聚焦 pane 优先，否则扫全部 terminal pane 找第一个能解析出身份的。
pub fn agent_identity_icon(
    pane_group: &PaneGroup,
    app: &AppContext,
) -> Option<cute_core::ui::icons::Icon> {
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

/// 命令探测会话「运行态」的显示平滑窗口：最后一次观察到输出增长后的保持时长。
/// agent 在思考/执行工具时终端原地重绘（转轮动画）不涨行数，跨观察点高度可能
/// 不变；靠这个窗口沿用刚才的真实增长证据跨过输出间歇，避免岛上运行条闪烁。
const ISLAND_ACTIVITY_GRACE: Duration = Duration::from_secs(8);

/// 命令探测会话「是否在产出」的岛侧观察状态（岛自持，零副作用）。
///
/// 为什么不读/不写 `CLIAgentSession::last_output_height`：那是**页签的**基准——
/// `tab.rs::compute_agent_activity` 每帧回写，且活动页签永不回写（用户正盯着看的
/// 页签提前 return），岛读它拿不到可靠基准；岛若调 `check_and_update_output_height`
/// 则会污染页签基准（当初岛恒判 Idle、以及「绝不能让岛直接调该启发式」的根因）。
/// 所以岛自己记「上次观察到的高度」，只写自己的表，对会话状态零改动。
pub struct IslandOutputObservation {
    /// terminal_view_id → 上次岛观察到的输出内容高度（px）。
    last_heights: HashMap<EntityId, f64>,
    /// terminal_view_id → 上次判定「正在产出」的时刻（显示平滑用）。
    last_working_at: HashMap<EntityId, Instant>,
}

impl IslandOutputObservation {
    pub fn new() -> Self {
        Self {
            last_heights: HashMap::new(),
            last_working_at: HashMap::new(),
        }
    }

    /// 会话结束后清观察状态：EntityId 会被 recycle（同 `AgentTabLatchModel` 的
    /// 陈旧 id 防护），残留基准会误配给复用同 id 的新会话。
    pub fn forget(&mut self, terminal_view_id: EntityId) {
        self.last_heights.remove(&terminal_view_id);
        self.last_working_at.remove(&terminal_view_id);
    }

    /// 观察一次命令探测会话是否正在产出。只读终端内容，只写自己的表。
    ///
    /// 判据与页签同源：`active_block` 的输出内容高度跨观察点增长 = agent 正在
    /// 产出（`check_and_update_output_height` 的同款阈值）。首轮只记基准不下
    /// 结论——启动时屏幕上的高度可能是启动前的历史输出，不构成「正在产出」
    /// 的证据（岛绝不虚报的底线）。
    pub fn observe_output_activity(&mut self, terminal_view: &TerminalView) -> bool {
        let current_height = terminal_view
            .model
            .lock()
            .block_list()
            .active_block()
            .output_grid_full_content_height()
            .as_f64();
        let id = terminal_view.id();
        let working = match self.last_heights.get(&id) {
            Some(last) => (current_height - *last).abs() > 0.001,
            None => false,
        };
        self.last_heights.insert(id, current_height);
        if working {
            self.last_working_at.insert(id, Instant::now());
        }
        working
            || self
                .last_working_at
                .get(&id)
                .is_some_and(|t| t.elapsed() < ISLAND_ACTIVITY_GRACE)
    }
}

/// 岛专用：单个 terminal view 的状态解析（岛版 waterfall，全程无副作用）。
///
/// 与页签版 [`resolve_terminal_view`] 的差异——岛能力放宽、页签语义不动：
/// 1. 新增第 3 步 has_handler 且 listener 在场的分支（codex 式会话）：页签版因
///    rich_status 门槛在第 1 步跳过 codex，第 3 步又拿不到状态，兜底更因
///    command_detected=false（codex 有 listener）选不中 → codex 状态永久 None、
///    页签/岛全链路不可见。岛直接读 handler 事件流维护的 `session.status`：
///    InProgress（handler 在场且未收到完成通知）与 Success（OSC 9 → Stop）都有
///    真实事件证据；Blocked 对 codex 不可信（can_show_waiting 不含 has_handler），
///    由渲染闸门退回 Idle。注意该分支要求 listener 在场——纯命令探测会话
///    （claude 无插件）虽也 has_handler=true，但必须走第 4 步的输出观察。
/// 2. 第 4 步命令探测改用 [`IslandOutputObservation`] 的无副作用观察（高度跨
///    观察点增长），替代页签的有状态输出高度启发式（岛不能碰会话里的基准）。
fn resolve_island_terminal_view(
    terminal_view: &TerminalView,
    observation: &mut IslandOutputObservation,
    app: &AppContext,
) -> Resolved {
    let terminal_view_id = terminal_view.id();
    let cli_session = CLIAgentSessionsModel::as_ref(app).session(terminal_view_id);

    let mut capability = AgentCapability::default();
    if let Some(session) = cli_session {
        let is_unknown_agent = matches!(session.agent, crate::terminal::CLIAgent::Unknown);
        capability.has_handler = !is_unknown_agent && is_agent_supported(&session.agent);
        capability.rich_status = session.listener.is_some()
            && !is_unknown_agent
            && agent_supports_rich_status(&session.agent);
        capability.command_detected = session.listener.is_none();
    }

    // 1. 插件上报的 CLI agent 事件态（最权威，与页签第 1 步同）
    if capability.rich_status {
        if let Some(session) = cli_session {
            return Resolved {
                status: Some(session.status.to_conversation_status()),
                capability,
                terminal_view_id,
                live: true,
            };
        }
    }

    // 2. Cute 托管会话 / ambient / 云端任务（与页签第 2 步同）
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
        };
    }

    // 3. has_handler 且 listener 在场（codex 式会话：有事件通道但上报不全）：
    //    handler 事件流维护的 status 是真实证据（页签版无此步）。注意 has_handler
    //    的语义是「agent 受支持且非 Unknown」，**不等于真的有 handler**——命令探测
    //    的 claude/gemini 等同样是 has_handler=true 但 listener 为 None，必须留给
    //    第 4 步的输出观察判定；否则这里会读到会话创建时的 InProgress 初值，把
    //    「挂着没产出」的会话永久虚报成运行中（实测踩中：岛 29s 不熄灭）。
    if capability.has_handler
        && !capability.rich_status
        && cli_session.is_some_and(|s| s.listener.is_some())
    {
        if let Some(session) = cli_session {
            return Resolved {
                status: Some(session.status.to_conversation_status()),
                capability,
                terminal_view_id,
                live: true,
            };
        }
    }

    // 4. 命令探测：只有「输出高度跨观察点增长」这一条真实产出证据才进岛
    if capability.command_detected
        && cli_session.is_some()
        && observation.observe_output_activity(terminal_view)
    {
        return Resolved {
            status: Some(ConversationStatus::InProgress),
            capability,
            terminal_view_id,
            live: true,
        };
    }

    // 可信状态拿不到（闲置命令探测 / 无 handler 会话）→ 不进岛
    Resolved {
        status: None,
        capability,
        terminal_view_id,
        live: cli_session.is_some(),
    }
}

/// 岛版多 pane 聚合：与页签 [`resolve_pane_group`] 同序（聚焦 pane 优先 + 全 pane
/// 扫描、按状态优先级取最优），但没有页签的「全 None 时退回命令探测候选」兜底——
/// 岛对命令探测的证据已在第 4 步折算成 status，全 None 即无可信状态，一律不进岛。
fn resolve_island_pane_group(
    pane_group: &PaneGroup,
    observation: &mut IslandOutputObservation,
    app: &AppContext,
) -> Option<Resolved> {
    let mut candidates: Vec<Resolved> = Vec::new();

    if let Some(terminal_view) = pane_group.focused_session_view(app) {
        candidates.push(resolve_island_terminal_view(
            terminal_view.as_ref(app),
            observation,
            app,
        ));
    }
    for pane_id in pane_group.terminal_pane_ids() {
        let Some(terminal_view) = pane_group.terminal_view_from_pane_id(pane_id, app) else {
            continue;
        };
        let resolved = resolve_island_terminal_view(terminal_view.as_ref(app), observation, app);
        // 聚焦 pane 已被首个分支收录，避免重复参与排序（也避免重复观察）
        if !candidates
            .iter()
            .any(|c| c.terminal_view_id == resolved.terminal_view_id)
        {
            candidates.push(resolved);
        }
    }

    // 「有会话就常驻」：收录判据从「有可信 status」放宽为「会话真实存在」（live）。
    // 停掉/闲置的命令探测、跑完回 Idle 的插件会话，只要 CLI session / hosted 会话还在，
    // 就继续占一条（Idle 态）；仅当会话结束/页签关闭（live=false）才移除。
    // 排序按岛渲染后的优先级（待确认>失败>运行中>完成>空闲），None 折算成 Idle 一起参与。
    candidates
        .into_iter()
        .filter(|c| c.live)
        .min_by_key(|c| {
            let rendered = resolve_island_status(Some(c.clone()), app);
            (
                island_priority(&rendered),
                c.status.as_ref().map(status_priority).unwrap_or(u8::MAX),
            )
        })
}

/// 岛专用的状态渲染闸门。能力硬闸全部保留（can_show_waiting/done/failed，
/// 绝不在无能力时伪造 等待/完成/失败），放宽的只是「什么都不显示」这一层：
/// 可信状态已在 [`resolve_island_terminal_view`] 折算完成，这里只做能力门控的
/// 图形语言映射。Success 的 ✅ 与页签共用 [`AgentTabLatchModel`]（只亮一轮）。
fn resolve_island_status(resolved: Option<Resolved>, app: &AppContext) -> TabAgentStatus {
    let Some(resolved) = resolved else {
        return TabAgentStatus::Idle;
    };
    let capability = resolved.capability;
    match resolved.status {
        Some(ConversationStatus::InProgress) => TabAgentStatus::Working {
            // 插件事件流在跑 → 转；命令探测的运行态由观察证据折算而来 → 转；
            // has_handler（codex）/托管会话无增长证据 → 静态暗显（页签同款语义）。
            spinning: capability.rich_status || capability.command_detected,
        },
        Some(ConversationStatus::Blocked { .. }) if capability.can_show_waiting() => {
            TabAgentStatus::Waiting
        }
        Some(ConversationStatus::Success) if capability.can_show_done() => {
            if resolved.live
                && AgentTabLatchModel::as_ref(app).is_pending(resolved.terminal_view_id)
            {
                TabAgentStatus::Done
            } else {
                TabAgentStatus::Idle
            }
        }
        Some(ConversationStatus::Error) if capability.can_show_failed() => TabAgentStatus::Failed,
        // 能力不足以下结论的态（codex 的 Blocked、命令探测的 Success/Error）一律 Idle。
        Some(_) | None => TabAgentStatus::Idle,
    }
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
    let vertical = cute_core::features::FeatureFlag::VerticalTabs.is_enabled()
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

/// 收集**所有窗口**里有可信 agent 状态的页签，供物理刘海岛播报。
///
/// 取数走岛专用 waterfall（[`resolve_island_pane_group`] + [`resolve_island_status`]），
/// 不复用页签的 `resolve_tab_status`：页签的 `agent_activity` 是「输出增长」的
/// **有状态**启发式（`check_and_update_output_height` 会回写比较基准），岛跨窗口
/// 聚合再调一次会污染页签基准。岛版用自持观察（[`IslandOutputObservation`]）替代，
/// 能力硬闸（can_show_waiting/done/failed）与页签完全一致——「绝不虚报等待/完成」
/// 的底线不变，放开的只是命令探测/has_handler 会话「什么都不显示」这一层。
/// 观察状态由调用方（岛控制器）持有并在会话结束时清理。
pub fn collect_island_items(
    app: &AppContext,
    observation: &mut IslandOutputObservation,
) -> Vec<IslandItem> {
    use crate::workspace::WorkspaceRegistry;

    let mut items: Vec<IslandItem> = Vec::new();
    for (_window_id, workspace) in WorkspaceRegistry::as_ref(app).all_workspaces(app) {
        let tab_count = workspace.read(app, |ws, _| ws.tab_count());
        for idx in 0..tab_count {
            let Some(pane_group) = workspace.read(app, |ws, _| {
                ws.get_pane_group_view(idx).cloned()
            }) else {
                continue;
            };
            let resolved = resolve_island_pane_group(pane_group.as_ref(app), observation, app);
            // 「有会话就常驻」：只要该页签存在活动会话（live）就收录，哪怕渲染成 Idle
            // （跑完/闲置）。无会话的普通 shell 页签 resolved=None → 跳过。
            let Some(resolved) = resolved else {
                continue;
            };
            let terminal_view_id = resolved.terminal_view_id;
            let status = resolve_island_status(Some(resolved), app);
            let raw = island_title_matching_tab(pane_group.as_ref(app), terminal_view_id, app);
            let title = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            if title.trim().is_empty() {
                continue;
            }
            let agent_icon = agent_identity_icon(pane_group.as_ref(app), app);
            items.push(IslandItem {
                key: pane_group.id(),
                title,
                status,
                agent_icon,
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
