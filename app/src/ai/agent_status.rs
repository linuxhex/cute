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

use std::collections::HashSet;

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

/// 收集**所有窗口**里有可信 agent 状态的页签，供物理刘海岛播报。
///
/// 为什么这里 `agent_activity` 恒传 `false`：岛跨所有窗口取数，而
/// `resolve_tab_status` 的 `agent_activity` 是「输出增长」这一**有状态**启发式
/// （`check_and_update_output_height` 会回写比较基准），只能由页签自身每帧算一次，
/// 岛再算一次会污染页签基准。传 `false` 的净效果是：只有 `command_detected` 猜测态
/// 降级为 Idle 而不进岛——这正是用户要的「岛绝不虚报运行中 +N」，插件上报的
/// claude/qoder/gemini 运行态仍照常进入。
pub fn collect_island_items(app: &AppContext) -> Vec<IslandItem> {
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
            let status = resolve_tab_status(pane_group.as_ref(app), false, app);
            if status == TabAgentStatus::Idle {
                continue;
            }
            let raw = pane_group.as_ref(app).display_title(app);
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
