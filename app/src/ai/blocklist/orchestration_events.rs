#![allow(dead_code)]

use std::collections::{HashMap, HashSet};

use panel_multi_agent_api as api;
use panelui::{Entity, ModelContext, SingletonEntity};
use uuid::Uuid;

use super::history_model::{
    BlocklistAIHistoryEvent, BlocklistAIHistoryModel, ConversationStatusUpdate,
};
use crate::ai::agent::conversation::{AIConversationId, ConversationStatus};
use crate::ai::agent::task::TaskId;
use crate::ai::agent::{
    AIAgentExchangeId, AIAgentInput, AIAgentOutputMessageType, LifecycleEventType,
    ReceivedMessageInput,
};
use crate::ai::agent_group;
use regex;

#[cfg(feature = "task_handoff")]
pub(crate) mod task_handoff;

const MAX_RETRY_ATTEMPTS: i32 = 3;
const MAX_PENDING_LIFECYCLE_EVENTS_PER_TARGET: usize = 200;

/// Stage associated with a lifecycle error detail.
/// This keeps persisted/runtime metadata consistent across API payloads and DB rows.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum LifecycleEventDetailStage {
    Startup,
    Runtime,
}

#[derive(Debug, Clone)]
struct LifecycleSubscriptionRoute {
    target_agent_id: String,
    subscribed_event_types: Option<Vec<LifecycleEventType>>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct LifecycleEventDetailPayload {
    pub(crate) stage: Option<LifecycleEventDetailStage>,
    pub(crate) reason: Option<String>,
    pub(crate) error_message: Option<String>,
    pub(crate) blocked_action: Option<String>,
}

impl LifecycleEventDetailStage {
    /// Canonical lowercase representation used in persistence/API payloads.
    fn as_str(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::Runtime => "runtime",
        }
    }
}

/// Type-specific queued data, including service-generated fields.
#[derive(Debug, Clone)]
pub enum PendingEventDetail {
    Message {
        #[cfg_attr(not(test), allow(dead_code))]
        sequence: i64,
        message_id: String,
        addresses: Vec<String>,
        subject: String,
        message_body: String,
        #[cfg_attr(not(test), allow(dead_code))]
        occurred_at: String,
    },
    Lifecycle {
        event: api::AgentEvent,
    },
}

/// A queued event consumed by the controller.
#[derive(Debug, Clone)]
pub struct PendingEvent {
    pub event_id: String,
    pub source_agent_id: String,
    pub attempt_count: i32,
    pub detail: PendingEventDetail,
}

/// Result returned from lifecycle send operations.
pub enum SendEventResult {
    LifecycleSent,
    LifecycleDropped,
    Error(String),
}

#[derive(Debug)]
pub enum SendMessageResult {
    MessageSent {
        message_id: String,
    },
    /// U5 提议闸：同群交接校验通过，已落为待确认提议（未投递）。
    Proposed,
    Error(String),
}

pub enum OrchestrationEventServiceEvent {
    /// Signals that a conversation may have pending orchestration events
    /// ready to drain.
    EventsReady { conversation_id: AIConversationId },
    #[cfg(feature = "task_handoff")]
    TaskOffersChanged,
}

/// Synchronous state manager for orchestration event queuing, delivery
/// tracking, lifecycle dispatch, and readiness detection.
// TODO(QUALITY-733): Remove the legacy v1 orchestration event-service paths once v2 delivery no
// longer reuses this service for local queueing and controller injection.
pub struct OrchestrationEventService {
    pending_events: HashMap<AIConversationId, Vec<PendingEvent>>,
    awaiting_server_echo_events: HashMap<AIConversationId, Vec<PendingEvent>>,
    lifecycle_subscription_routes: HashMap<AIConversationId, Vec<LifecycleSubscriptionRoute>>,
    conversation_statuses: HashMap<AIConversationId, ConversationStatus>,
    handoff_proposals: Vec<HandoffProposal>,
    #[cfg(feature = "task_handoff")]
    task_offers: HashMap<panel_agent_group::TaskId, task_handoff::TaskOffer>,
    #[cfg(all(feature = "task_handoff", not(target_family = "wasm")))]
    finish_channels: HashMap<AIConversationId, (Uuid, futures::future::AbortHandle)>,
}

/// U5：一条待用户确认的群内交接。内存单例、进程生命周期——与座位角色绑定表同口径
/// （不持久化：跨重启的「幽灵提议」没有可投递的目标会话，落盘只会造出第二处真相）。
#[derive(Clone, Debug, PartialEq)]
pub struct HandoffProposal {
    #[cfg(feature = "task_handoff")]
    pub proposal_id: Uuid,
    pub source_conversation_id: AIConversationId,
    pub target_token: String,
    /// 源会话所属群的 display_name（提议卡展示用；消费侧按成员表反查 group id）。
    pub group_name: String,
    /// 剥离标记后的交接正文。
    pub body: String,
}

impl OrchestrationEventService {
    pub fn new(ctx: &mut ModelContext<Self>) -> Self {
        let history_model = BlocklistAIHistoryModel::handle(ctx);
        ctx.subscribe_to_model(&history_model, move |me, event, ctx| {
            me.handle_history_event(event, ctx);
        });
        Self::new_without_subscriptions()
    }

    fn new_without_subscriptions() -> Self {
        Self {
            pending_events: HashMap::new(),
            awaiting_server_echo_events: HashMap::new(),
            lifecycle_subscription_routes: HashMap::new(),
            conversation_statuses: HashMap::new(),
            handoff_proposals: Vec::new(),
            #[cfg(feature = "task_handoff")]
            task_offers: HashMap::new(),
            #[cfg(all(feature = "task_handoff", not(target_family = "wasm")))]
            finish_channels: HashMap::new(),
        }
    }

    pub fn register_lifecycle_subscription(
        &mut self,
        source_conversation_id: AIConversationId,
        target_agent_id: String,
        subscribed_event_types: Option<Vec<LifecycleEventType>>,
    ) {
        let routes = self
            .lifecycle_subscription_routes
            .entry(source_conversation_id)
            .or_default();
        if let Some(existing_route) = routes
            .iter_mut()
            .find(|route| route.target_agent_id == target_agent_id)
        {
            existing_route.subscribed_event_types = subscribed_event_types;
            return;
        }
        routes.push(LifecycleSubscriptionRoute {
            target_agent_id,
            subscribed_event_types,
        });
    }

    #[allow(deprecated)]
    pub fn emit_child_startup_started(
        &mut self,
        child_conversation_id: AIConversationId,
        ctx: &mut ModelContext<Self>,
    ) {
        let result = self.dispatch_lifecycle_event(
            child_conversation_id,
            LifecycleEventType::Started,
            LifecycleEventDetailPayload::default(),
            ctx,
        );
        self.log_lifecycle_dispatch_result(
            child_conversation_id,
            LifecycleEventType::Started,
            result,
        );
    }

    pub fn emit_child_startup_errored(
        &mut self,
        child_conversation_id: AIConversationId,
        reason: String,
        error_message: String,
        ctx: &mut ModelContext<Self>,
    ) {
        let result = self.dispatch_lifecycle_event(
            child_conversation_id,
            LifecycleEventType::Errored,
            LifecycleEventDetailPayload {
                stage: Some(LifecycleEventDetailStage::Startup),
                reason: Some(reason),
                error_message: Some(error_message),
                blocked_action: None,
            },
            ctx,
        );
        self.log_lifecycle_dispatch_result(
            child_conversation_id,
            LifecycleEventType::Errored,
            result,
        );
    }

    pub fn emit_child_killed(
        &mut self,
        child_conversation_id: AIConversationId,
        ctx: &mut ModelContext<Self>,
    ) -> SendEventResult {
        let (source_agent_id, parent_conversation_id) = {
            let history_model = BlocklistAIHistoryModel::as_ref(ctx);
            let Some(child_conversation) = history_model.conversation(&child_conversation_id)
            else {
                return SendEventResult::Error("Child conversation not found".to_string());
            };
            if !child_conversation.status().is_in_progress() {
                return SendEventResult::LifecycleDropped;
            }
            let Some(source_agent_id) = child_conversation.orchestration_agent_id() else {
                return SendEventResult::Error(
                    "Child conversation has no agent identifier".to_string(),
                );
            };
            let parent_conversation_id =
                child_conversation.parent_conversation_id().or_else(|| {
                    child_conversation
                        .parent_agent_id()
                        .and_then(|agent_id| history_model.conversation_id_for_agent_id(agent_id))
                });
            let Some(parent_conversation_id) = parent_conversation_id else {
                return SendEventResult::LifecycleDropped;
            };
            (source_agent_id, parent_conversation_id)
        };

        let occurred_at = chrono::Utc::now();
        let occurred_at_proto = prost_types::Timestamp {
            seconds: occurred_at.timestamp(),
            nanos: occurred_at.timestamp_subsec_nanos() as i32,
        };
        let event_id = Uuid::new_v4().to_string();
        let event = build_lifecycle_event(
            event_id.clone(),
            source_agent_id.clone(),
            LifecycleEventType::Cancelled,
            occurred_at_proto,
            &LifecycleEventDetailPayload::default(),
        );
        self.enqueue_lifecycle_event(
            parent_conversation_id,
            PendingEvent {
                event_id,
                source_agent_id,
                attempt_count: 0,
                detail: PendingEventDetail::Lifecycle { event },
            },
        );
        ctx.emit(OrchestrationEventServiceEvent::EventsReady {
            conversation_id: parent_conversation_id,
        });
        SendEventResult::LifecycleSent
    }

    fn dispatch_lifecycle_event(
        &mut self,
        source_conversation_id: AIConversationId,
        event_type: LifecycleEventType,
        detail_payload: LifecycleEventDetailPayload,
        ctx: &mut ModelContext<Self>,
    ) -> SendEventResult {
        if event_type == LifecycleEventType::Unspecified {
            return SendEventResult::Error(
                "Cannot send lifecycle event with unspecified type".to_string(),
            );
        }

        let sender_agent_id = {
            let history_model = BlocklistAIHistoryModel::as_ref(ctx);
            let Some(source_conversation) = history_model.conversation(&source_conversation_id)
            else {
                return SendEventResult::Error("Source conversation not found".to_string());
            };
            let Some(sender_agent_id) = source_conversation
                .server_conversation_token()
                .map(|token| token.as_str().to_string())
            else {
                return SendEventResult::Error(
                    "Source conversation has no server token — cannot send events".to_string(),
                );
            };
            sender_agent_id
        };

        let Some(routes) = self
            .lifecycle_subscription_routes
            .get(&source_conversation_id)
        else {
            return SendEventResult::LifecycleDropped;
        };

        let mut resolved_targets = Vec::new();
        {
            let history_model = BlocklistAIHistoryModel::as_ref(ctx);
            for route in routes {
                if !is_subscribed(route.subscribed_event_types.as_deref(), event_type) {
                    continue;
                }
                let Some(conversation_id) =
                    history_model.conversation_id_for_agent_id(&route.target_agent_id)
                else {
                    log::warn!(
                        "OrchestrationEventService: could not resolve lifecycle target {}",
                        route.target_agent_id
                    );
                    continue;
                };
                resolved_targets.push((route.target_agent_id.clone(), conversation_id));
            }
        }

        if resolved_targets.is_empty() {
            return SendEventResult::LifecycleDropped;
        }

        self.send_lifecycle_event(
            &sender_agent_id,
            &resolved_targets,
            event_type,
            &detail_payload,
            ctx,
        )
    }

    pub fn handle_history_event(
        &mut self,
        event: &BlocklistAIHistoryEvent,
        ctx: &mut ModelContext<Self>,
    ) {
        match event {
            BlocklistAIHistoryEvent::UpdatedConversationStatus {
                conversation_id,
                update,
                ..
            } => {
                let is_restored = matches!(update, ConversationStatusUpdate::Restored);
                #[cfg(feature = "task_handoff")]
                if is_restored {
                    self.retire_task_offers(*conversation_id);
                }
                self.on_conversation_status_updated(*conversation_id, is_restored, ctx)
            }
            BlocklistAIHistoryEvent::UpdatedStreamingExchange {
                conversation_id,
                exchange_id,
                ..
            } => self.confirm_delivery_from_exchange(*conversation_id, *exchange_id, ctx),
            BlocklistAIHistoryEvent::StartedNewConversation {
                new_conversation_id,
                ..
            } => self.sync_conversation_status(*new_conversation_id, ctx),
            BlocklistAIHistoryEvent::RestoredConversations {
                conversation_ids, ..
            } => {
                for conversation_id in conversation_ids {
                    self.sync_conversation_status(*conversation_id, ctx);
                    #[cfg(feature = "task_handoff")]
                    self.retire_task_offers(*conversation_id);
                    self.restore_v1_lifecycle_subscription(*conversation_id, ctx);
                }
            }
            BlocklistAIHistoryEvent::RemoveConversation {
                conversation_id, ..
            }
            | BlocklistAIHistoryEvent::DeletedConversation {
                conversation_id, ..
            } => {
                #[cfg(feature = "task_handoff")]
                self.retire_task_offers(*conversation_id);
                self.pending_events.remove(conversation_id);
                self.awaiting_server_echo_events.remove(conversation_id);
                self.lifecycle_subscription_routes.remove(conversation_id);
                self.conversation_statuses.remove(conversation_id);
            }
            _ => {}
        }
    }

    fn log_lifecycle_dispatch_result(
        &self,
        child_conversation_id: AIConversationId,
        event_type: LifecycleEventType,
        result: SendEventResult,
    ) {
        let event_type_name = lifecycle_event_type_name(event_type);
        match result {
            SendEventResult::LifecycleSent => {
                log::debug!(
                    "LIFECYCLE-EVENT-DEBUG: Emitted child lifecycle event: event_type={event_type_name} child_conversation_id={child_conversation_id:?}"
                );
            }
            SendEventResult::LifecycleDropped => {
                log::debug!(
                    "LIFECYCLE-EVENT-DEBUG: Dropped child lifecycle event due to lifecycle subscription filtering: event_type={event_type_name} child_conversation_id={child_conversation_id:?}"
                );
            }
            SendEventResult::Error(error) => {
                log::warn!(
                    "LIFECYCLE-EVENT-WARN: Failed to emit lifecycle event for child agent: event_type={event_type_name} child_conversation_id={child_conversation_id:?} error={error}"
                );
            }
        }
    }

    fn sync_conversation_status(
        &mut self,
        conversation_id: AIConversationId,
        ctx: &ModelContext<Self>,
    ) {
        let Some(conversation) =
            BlocklistAIHistoryModel::as_ref(ctx).conversation(&conversation_id)
        else {
            self.conversation_statuses.remove(&conversation_id);
            return;
        };
        self.conversation_statuses
            .insert(conversation_id, conversation.status().clone());
    }

    fn restore_v1_lifecycle_subscription(
        &mut self,
        source_conversation_id: AIConversationId,
        ctx: &ModelContext<Self>,
    ) {
        // TODO(QUALITY-733): Remove restored v1 lifecycle subscriptions once legacy
        // orchestration lifecycle dispatch is deleted.
        let target_agent_id = {
            let history_model = BlocklistAIHistoryModel::as_ref(ctx);
            let Some(conversation) = history_model.conversation(&source_conversation_id) else {
                return;
            };
            if !conversation.is_child_agent_conversation() {
                return;
            }

            conversation
                .parent_conversation_id()
                .and_then(|parent_id| history_model.conversation(&parent_id))
                .and_then(|parent| parent.orchestration_agent_id())
                .or_else(|| conversation.parent_agent_id().map(str::to_string))
        };

        if let Some(target_agent_id) = target_agent_id {
            self.register_lifecycle_subscription(source_conversation_id, target_agent_id, None);
        }
    }

    fn on_conversation_status_updated(
        &mut self,
        conversation_id: AIConversationId,
        is_restored: bool,
        ctx: &mut ModelContext<Self>,
    ) {
        let (is_child_agent_conversation, current_status, status_error_message) = {
            let Some(conversation) =
                BlocklistAIHistoryModel::as_ref(ctx).conversation(&conversation_id)
            else {
                self.conversation_statuses.remove(&conversation_id);
                return;
            };
            (
                conversation.is_child_agent_conversation(),
                conversation.status().clone(),
                conversation.status_error_message().map(str::to_string),
            )
        };

        let previous_status = self
            .conversation_statuses
            .insert(conversation_id, current_status.clone());
        let has_pending = self
            .pending_events
            .get(&conversation_id)
            .is_some_and(|events| !events.is_empty());
        if !is_restored && matches!(&current_status, ConversationStatus::Success) && has_pending {
            ctx.emit(OrchestrationEventServiceEvent::EventsReady { conversation_id });
        }

        if is_restored || !is_child_agent_conversation {
            return;
        }

        // When v2 is enabled, lifecycle events are delivered via the server
        // event log (poller reports → polls back → enqueues). Skip the v1
        // local dispatch to avoid duplicate delivery.
        // TODO(QUALITY-733): Remove legacy v1 lifecycle dispatch once all child-agent lifecycle
        // events are delivered through the v2 event log.

        #[allow(deprecated)]
        match (previous_status.as_ref(), &current_status) {
            (Some(ConversationStatus::Success), ConversationStatus::InProgress) => {
                let result = self.dispatch_lifecycle_event(
                    conversation_id,
                    LifecycleEventType::Restarted,
                    LifecycleEventDetailPayload::default(),
                    ctx,
                );
                self.log_lifecycle_dispatch_result(
                    conversation_id,
                    LifecycleEventType::Restarted,
                    result,
                );
            }
            (Some(ConversationStatus::Blocked { .. }), ConversationStatus::InProgress) => {
                let result = self.dispatch_lifecycle_event(
                    conversation_id,
                    LifecycleEventType::Restarted,
                    LifecycleEventDetailPayload::default(),
                    ctx,
                );
                self.log_lifecycle_dispatch_result(
                    conversation_id,
                    LifecycleEventType::Restarted,
                    result,
                );
            }
            (Some(ConversationStatus::InProgress), ConversationStatus::Success) => {
                let result = self.dispatch_lifecycle_event(
                    conversation_id,
                    LifecycleEventType::Idle,
                    LifecycleEventDetailPayload::default(),
                    ctx,
                );
                self.log_lifecycle_dispatch_result(
                    conversation_id,
                    LifecycleEventType::Idle,
                    result,
                );
            }
            (Some(ConversationStatus::InProgress), ConversationStatus::Error) => {
                let result = self.dispatch_lifecycle_event(
                    conversation_id,
                    LifecycleEventType::Errored,
                    LifecycleEventDetailPayload {
                        stage: Some(LifecycleEventDetailStage::Runtime),
                        reason: Some("conversation_error".to_string()),
                        error_message: status_error_message,
                        blocked_action: None,
                    },
                    ctx,
                );
                self.log_lifecycle_dispatch_result(
                    conversation_id,
                    LifecycleEventType::Errored,
                    result,
                );
            }
            (
                Some(ConversationStatus::InProgress),
                ConversationStatus::Blocked { blocked_action },
            ) => {
                let result = self.dispatch_lifecycle_event(
                    conversation_id,
                    LifecycleEventType::Blocked,
                    LifecycleEventDetailPayload {
                        stage: None,
                        reason: None,
                        error_message: None,
                        blocked_action: Some(blocked_action.clone()),
                    },
                    ctx,
                );
                self.log_lifecycle_dispatch_result(
                    conversation_id,
                    LifecycleEventType::Blocked,
                    result,
                );
            }
            (Some(ConversationStatus::InProgress), ConversationStatus::Cancelled)
            | (Some(ConversationStatus::Blocked { .. }), ConversationStatus::Cancelled) => {
                let result = self.dispatch_lifecycle_event(
                    conversation_id,
                    LifecycleEventType::Cancelled,
                    LifecycleEventDetailPayload::default(),
                    ctx,
                );
                self.log_lifecycle_dispatch_result(
                    conversation_id,
                    LifecycleEventType::Cancelled,
                    result,
                );
            }
            _ => {}
        }
    }

    /// U5 提议闸：同群校验通过后的交接**不自动转发**，产出一条待确认提议。
    /// 幂等键 = (源会话, 目标 token)：同一接力点重复触发只留一条（1 跳封顶的
    /// 另一面——不递归也不堆重复）。消费口唯一：左栏「确认交接」按钮。
    pub fn record_handoff_proposal(
        &mut self,
        source_conversation_id: AIConversationId,
        target_token: String,
        group_name: String,
        body: String,
    ) {
        if self.handoff_proposals.iter().any(|p| {
            p.source_conversation_id == source_conversation_id && p.target_token == target_token
        }) {
            log::info!("HANDOFF proposal deduped: {target_token} already pending confirmation");
            return;
        }
        self.handoff_proposals.push(HandoffProposal {
            #[cfg(feature = "task_handoff")]
            proposal_id: Uuid::new_v4(),
            source_conversation_id,
            target_token,
            group_name,
            body,
        });
        log::info!("HANDOFF proposed (awaiting user confirmation)");
    }

    /// 只读快照（U5 渲染期采样，判读零复制口径同 probe）。
    pub fn handoff_proposals_snapshot(&self) -> Vec<HandoffProposal> {
        self.handoff_proposals.clone()
    }

    /// 驱动腿断言用：某会话当前排队中的事件数（确认投递的可见证据）。
    #[doc(hidden)]
    pub fn pending_event_count_for(&self, conversation_id: &AIConversationId) -> usize {
        self.pending_events
            .get(conversation_id)
            .map(Vec::len)
            .unwrap_or(0)
    }

    /// Read the queued or delivered body without draining either message queue.
    #[cfg(all(feature = "gui_drive", feature = "task_handoff"))]
    pub(crate) fn probe_message_body(&self, target: AIConversationId, title: &str) -> Option<&str> {
        self.pending_events
            .get(&target)
            .into_iter()
            .flatten()
            .chain(
                self.awaiting_server_echo_events
                    .get(&target)
                    .into_iter()
                    .flatten(),
            )
            .rev()
            .find_map(|event| match &event.detail {
                PendingEventDetail::Message {
                    subject,
                    message_body,
                    ..
                } if subject == title => Some(message_body.as_str()),
                _ => None,
            })
    }

    /// 驱动腿间隔离用：清空全部提议。业务消费口不走这里。
    #[doc(hidden)]
    pub fn reset_handoff_proposals(&mut self) {
        self.handoff_proposals.clear();
    }

    /// 取出并移除某源会话的全部提议（确认即消费；坏目标把提议退回可见、不静默吞）。
    pub fn take_handoff_proposals_for(
        &mut self,
        source_conversation_id: &AIConversationId,
    ) -> Vec<HandoffProposal> {
        let mut taken = Vec::new();
        let mut i = 0;
        while i < self.handoff_proposals.len() {
            if self.handoff_proposals[i].source_conversation_id == *source_conversation_id {
                taken.push(self.handoff_proposals.remove(i));
            } else {
                i += 1;
            }
        }
        taken
    }

    /// Send an orchestration event from `source_conversation_id` to each agent
    /// in `target_agent_ids`. Resolves addresses, queues, and emits
    /// `EventsReady` for each target conversation.
    pub fn send_message(
        &mut self,
        source_conversation_id: AIConversationId,
        target_agent_ids: &[String],
        subject: String,
        message_body: String,
        ctx: &mut ModelContext<Self>,
    ) -> SendMessageResult {
        let (sender_agent_id, resolved_targets) = {
            let history_model = BlocklistAIHistoryModel::as_ref(ctx);
            let Some(source_conversation) = history_model.conversation(&source_conversation_id)
            else {
                let error = "Source conversation not found".to_string();
                self.log_send_message_error(
                    source_conversation_id,
                    target_agent_ids,
                    &subject,
                    &error,
                );
                return SendMessageResult::Error(error);
            };
            let Some(sender_agent_id) = source_conversation
                .server_conversation_token()
                .map(|token| token.as_str().to_string())
            else {
                let error =
                    "Source conversation has no server token — cannot send events".to_string();
                self.log_send_message_error(
                    source_conversation_id,
                    target_agent_ids,
                    &subject,
                    &error,
                );
                return SendMessageResult::Error(error);
            };

            let mut resolved_targets = Vec::new();
            // U4：名字寻址回退。规则本身（`resolve_agent_addresses`）放在 crate 里，
            // `caps_check` 能把它跑全——本仓不写单测，规则留在 UI 循环里就没有可执行证据。
            // 这里只负责喂两个查表闭包：address/token → conversation id。
            // 名册来自持久化的交换记录（重启也在），取数口单点在
            // `BlocklistAIHistoryModel::launched_agents_of_conversation`。
            let roster: Vec<(String, String)> = history_model
                .launched_agents_of_conversation(&source_conversation_id)
                .into_iter()
                .map(|agent| (agent.name, agent.agent_id))
                .collect();
            let resolved = panel_agent_group::persona::resolve_agent_addresses(
                target_agent_ids,
                &roster,
                |address| history_model.conversation_id_for_agent_id(address),
                |token| history_model.conversation_id_for_agent_id(token),
            );
            for (agent_id, target) in target_agent_ids.iter().zip(resolved) {
                match target {
                    Ok(conversation_id) => {
                        resolved_targets.push((agent_id.clone(), conversation_id))
                    }
                    Err(_) => {
                        let error = format!("Unknown agent address: {agent_id}");
                        self.log_send_message_error(
                            source_conversation_id,
                            target_agent_ids,
                            &subject,
                            &error,
                        );
                        return SendMessageResult::Error(error);
                    }
                }
            }
            (sender_agent_id, resolved_targets)
        };

        if resolved_targets.is_empty() {
            let error = "No target agents provided".to_string();
            self.log_send_message_error(source_conversation_id, target_agent_ids, &subject, &error);
            return SendMessageResult::Error(error);
        }

        // U5：[[HANDOFF]] 标记剥离与同群校验。
        let history_model = BlocklistAIHistoryModel::as_ref(ctx);
        let (cleaned_body, handoff_target) =
            strip_handoff_and_validate(&source_conversation_id, &message_body, history_model);

        if let Some((target_member_token, group_name)) = handoff_target {
            // U5 铁律（plan §10）：接力**只提议不自动**。校验通过不代表可以无人值守
            // 起下一跳——现成 CLI 通路硬编码 --dangerously-skip-permissions，自动 spawn
            // 等于每次交接都开一个免审批 agent 进程。改为落一条待确认提议，
            // 由用户在左栏点「确认」后才投递（同群在线目标）或拒绝。
            // 非群会话（group_name 空串）保留旧直投语义：同群闸本来就只对群成员生效，
            // 无群场景没有「免审批开进程」的对象，不强行上闸制造回归。
            if !group_name.is_empty() {
                self.record_handoff_proposal(
                    source_conversation_id,
                    target_member_token,
                    group_name,
                    cleaned_body.clone(),
                );
                #[cfg(feature = "task_handoff")]
                ctx.emit(OrchestrationEventServiceEvent::TaskOffersChanged);
                return SendMessageResult::Proposed;
            }
        }

        self.send_message_event(
            &sender_agent_id,
            &resolved_targets,
            target_agent_ids,
            subject,
            cleaned_body,
            ctx,
        )
    }

    fn send_message_event(
        &mut self,
        sender_agent_id: &str,
        resolved_targets: &[(String, AIConversationId)],
        target_agent_ids: &[String],
        subject: String,
        message_body: String,
        ctx: &mut ModelContext<Self>,
    ) -> SendMessageResult {
        // One logical message fanout maps to many delivery envelopes (message rows).
        // We keep `message_id` stable across targets so dedupe/threading can reason
        // about a single message delivered to multiple recipients.
        let message_id = Uuid::new_v4().to_string();
        let occurred_at = chrono::Utc::now().to_rfc3339();

        for (_, target_conversation_id) in resolved_targets {
            let event_id = Uuid::new_v4().to_string();

            let pending = PendingEvent {
                event_id,
                source_agent_id: sender_agent_id.to_string(),
                attempt_count: 0,
                detail: PendingEventDetail::Message {
                    sequence: 0,
                    message_id: message_id.clone(),
                    addresses: target_agent_ids.to_vec(),
                    subject: subject.clone(),
                    message_body: message_body.clone(),
                    occurred_at: occurred_at.clone(),
                },
            };
            self.pending_events
                .entry(*target_conversation_id)
                .or_default()
                .push(pending);

            // Signal the controller to check this conversation for pending events.
            // The controller will check readiness (ownership, no in-flight) before draining.
            ctx.emit(OrchestrationEventServiceEvent::EventsReady {
                conversation_id: *target_conversation_id,
            });
        }

        SendMessageResult::MessageSent { message_id }
    }

    fn log_send_message_error(
        &self,
        source_conversation_id: AIConversationId,
        target_agent_ids: &[String],
        subject: &str,
        error: &str,
    ) {
        log::warn!(
            "Failed to send child-agent message: source_conversation_id={source_conversation_id:?} target_agent_ids={target_agent_ids:?} subject={subject:?} error={error}"
        );
    }

    /// Broadcast a lifecycle signal to subscribed targets.
    /// Enqueues an in-memory `AgentEvent` for controller delivery.
    fn send_lifecycle_event(
        &mut self,
        sender_agent_id: &str,
        resolved_targets: &[(String, AIConversationId)],
        event_type: LifecycleEventType,
        detail_payload: &LifecycleEventDetailPayload,
        ctx: &mut ModelContext<Self>,
    ) -> SendEventResult {
        if event_type == LifecycleEventType::Unspecified {
            return SendEventResult::Error(
                "Cannot send lifecycle event with unspecified type".to_string(),
            );
        }
        // Use one timestamp for every target in this fanout so all delivered copies of
        // the same logical lifecycle signal carry identical `occurred_at` semantics.
        let occurred_at = chrono::Utc::now();
        let occurred_at_proto = prost_types::Timestamp {
            seconds: occurred_at.timestamp(),
            nanos: occurred_at.timestamp_subsec_nanos() as i32,
        };
        for (_, target_conversation_id) in resolved_targets {
            let event_id = Uuid::new_v4().to_string();
            let agent_event = build_lifecycle_event(
                event_id.clone(),
                sender_agent_id.to_string(),
                event_type,
                occurred_at_proto,
                detail_payload,
            );

            let pending = PendingEvent {
                event_id: event_id.clone(),
                source_agent_id: sender_agent_id.to_string(),
                attempt_count: 0,
                detail: PendingEventDetail::Lifecycle { event: agent_event },
            };
            self.enqueue_lifecycle_event(*target_conversation_id, pending);

            // Signal the controller to check this conversation for pending events.
            ctx.emit(OrchestrationEventServiceEvent::EventsReady {
                conversation_id: *target_conversation_id,
            });
        }
        if resolved_targets.is_empty() {
            SendEventResult::LifecycleDropped
        } else {
            SendEventResult::LifecycleSent
        }
    }

    fn enqueue_lifecycle_event(
        &mut self,
        target_conversation_id: AIConversationId,
        pending: PendingEvent,
    ) {
        // Lifecycle queues are maintained separately per target conversation.
        // Coalescing and cap enforcement happen before queue insertion.
        let dropped_for_cap = {
            let queue = self
                .pending_events
                .entry(target_conversation_id)
                .or_default();
            let _ = coalesce_lifecycle_events(queue, &pending);
            queue.push(pending);
            enforce_lifecycle_queue_cap(queue, MAX_PENDING_LIFECYCLE_EVENTS_PER_TARGET)
        };
        if !dropped_for_cap.is_empty() {
            log::warn!(
                "Dropped {} coalescable lifecycle events due to queue cap for target conversation {target_conversation_id:?}",
                dropped_for_cap.len()
            );
        }
    }

    /// Accepts pre-built events from the v2 streamer and enqueues them
    /// for drain by the controller via the normal v1 path.
    /// Lifecycle events go through coalescing and cap enforcement.
    pub fn enqueue_event_batch(
        &mut self,
        conversation_id: AIConversationId,
        events: Vec<PendingEvent>,
        ctx: &mut ModelContext<Self>,
    ) {
        if events.is_empty() {
            return;
        }
        for event in events {
            if matches!(event.detail, PendingEventDetail::Lifecycle { .. }) {
                self.enqueue_lifecycle_event(conversation_id, event);
            } else {
                self.pending_events
                    .entry(conversation_id)
                    .or_default()
                    .push(event);
            }
        }
        ctx.emit(OrchestrationEventServiceEvent::EventsReady { conversation_id });
    }

    #[cfg(any(test, not(target_family = "wasm")))]
    pub fn has_pending_events(&self, conversation_id: AIConversationId) -> bool {
        self.pending_events
            .get(&conversation_id)
            .is_some_and(|events| !events.is_empty())
    }

    /// Drain and return all pending events for a conversation.
    fn drain_pending_events(&mut self, conversation_id: &AIConversationId) -> Vec<PendingEvent> {
        self.pending_events
            .remove(conversation_id)
            .unwrap_or_default()
    }

    /// Drains pending events for a conversation, resolves the root task ID,
    /// and converts them to AIAgentInput variants ready for injection.
    /// Returns None if there are no events or the conversation cannot be found
    /// (in which case events are requeued automatically).
    pub fn drain_events_for_request(
        &mut self,
        conversation_id: AIConversationId,
        ctx: &mut ModelContext<Self>,
    ) -> Option<(Vec<AIAgentInput>, TaskId)> {
        let inputs = self.drain_and_convert_events(conversation_id);
        if inputs.is_empty() {
            return None;
        }
        let Some(conversation) =
            BlocklistAIHistoryModel::as_ref(ctx).conversation(&conversation_id)
        else {
            self.requeue_awaiting_events(conversation_id, ctx);
            return None;
        };
        Some((inputs, conversation.get_root_task_id().clone()))
    }

    /// Drains pending events for a conversation and converts them to
    /// AIAgentInput variants ready for injection. Moves the drained events
    /// to awaiting_server_echo_events for delivery confirmation.
    fn drain_and_convert_events(&mut self, conversation_id: AIConversationId) -> Vec<AIAgentInput> {
        let deliverable = self.drain_pending_events(&conversation_id);
        if deliverable.is_empty() {
            return vec![];
        }

        let mut messages = Vec::new();
        let mut lifecycle_events = Vec::new();
        for event in &deliverable {
            match &event.detail {
                PendingEventDetail::Message {
                    sequence: _,
                    message_id,
                    addresses,
                    subject,
                    message_body,
                    occurred_at: _,
                } => messages.push(ReceivedMessageInput {
                    message_id: message_id.clone(),
                    sender_agent_id: event.source_agent_id.clone(),
                    addresses: addresses.clone(),
                    subject: subject.clone(),
                    message_body: message_body.clone(),
                }),
                PendingEventDetail::Lifecycle { event } => lifecycle_events.push(event.clone()),
            }
        }

        // Move to awaiting echo for delivery confirmation.
        self.awaiting_server_echo_events
            .entry(conversation_id)
            .or_default()
            .extend(deliverable);

        let mut inputs = Vec::new();
        if !messages.is_empty() {
            inputs.push(AIAgentInput::MessagesReceivedFromAgents { messages });
        }
        if !lifecycle_events.is_empty() {
            inputs.push(AIAgentInput::EventsFromAgents {
                events: lifecycle_events,
            });
        }
        inputs
    }

    /// Moves all awaiting events back to pending for retry after a failed
    /// send attempt. Increments attempt counts and drops events that have
    /// exhausted their retry limit.
    pub fn requeue_awaiting_events(
        &mut self,
        conversation_id: AIConversationId,
        ctx: &mut ModelContext<Self>,
    ) {
        let events = self
            .awaiting_server_echo_events
            .remove(&conversation_id)
            .unwrap_or_default();
        if events.is_empty() {
            return;
        }

        let (retryable, exhausted) =
            increment_attempt_and_partition_by_retry_limit(events, MAX_RETRY_ATTEMPTS);

        if !exhausted.is_empty() {
            #[cfg(feature = "task_handoff")]
            for event in &exhausted {
                if let PendingEventDetail::Message { message_id, .. } = &event.detail {
                    self.expire_undelivered_offer(conversation_id, message_id, ctx);
                }
            }
            log::warn!(
                "Dropping {} orchestration events after exhausting retries",
                exhausted.len()
            );
        }

        if !retryable.is_empty() {
            let queue = self.pending_events.entry(conversation_id).or_default();
            let mut combined = retryable;
            combined.append(queue);
            *queue = combined;

            ctx.emit(OrchestrationEventServiceEvent::EventsReady { conversation_id });
        }
    }

    /// Scans the exchange output for orchestration IDs echoed back by the
    /// server, then clears matching entries from awaiting_server_echo_events.
    fn confirm_delivery_from_exchange(
        &mut self,
        conversation_id: AIConversationId,
        exchange_id: AIAgentExchangeId,
        ctx: &ModelContext<Self>,
    ) {
        if !self
            .awaiting_server_echo_events
            .contains_key(&conversation_id)
        {
            return;
        }

        let Some(conversation) =
            BlocklistAIHistoryModel::as_ref(ctx).conversation(&conversation_id)
        else {
            return;
        };
        let Some(exchange) = conversation.exchange_with_id(exchange_id) else {
            return;
        };

        let mut echoed_message_ids = Vec::new();
        let mut echoed_lifecycle_event_ids = Vec::new();
        if let Some(output) = exchange.output_status.output() {
            for msg in &output.get().messages {
                match &msg.message {
                    AIAgentOutputMessageType::MessagesReceivedFromAgents { messages } => {
                        for received in messages {
                            if !received.message_id.is_empty() {
                                echoed_message_ids.push(received.message_id.clone());
                            }
                        }
                    }
                    AIAgentOutputMessageType::EventsFromAgents { event_ids } => {
                        for id in event_ids {
                            if !id.is_empty() {
                                echoed_lifecycle_event_ids.push(id.clone());
                            }
                        }
                    }
                    AIAgentOutputMessageType::Text(_)
                    | AIAgentOutputMessageType::Reasoning { .. }
                    | AIAgentOutputMessageType::Summarization { .. }
                    | AIAgentOutputMessageType::Subagent(_)
                    | AIAgentOutputMessageType::Action(_)
                    | AIAgentOutputMessageType::TodoOperation(_)
                    | AIAgentOutputMessageType::WebSearch(_)
                    | AIAgentOutputMessageType::WebFetch(_)
                    | AIAgentOutputMessageType::CommentsAddressed { .. }
                    | AIAgentOutputMessageType::DebugOutput { .. }
                    | AIAgentOutputMessageType::ArtifactCreated(_)
                    | AIAgentOutputMessageType::SkillInvoked(_) => {}
                }
            }
        }

        if !echoed_message_ids.is_empty() || !echoed_lifecycle_event_ids.is_empty() {
            self.acknowledge_delivery_from_server_echo(
                conversation_id,
                &echoed_message_ids,
                &echoed_lifecycle_event_ids,
            );
        }
    }

    /// Clears awaiting_server_echo_events entries that match the given IDs.
    fn acknowledge_delivery_from_server_echo(
        &mut self,
        conversation_id: AIConversationId,
        echoed_message_ids: &[String],
        echoed_lifecycle_event_ids: &[String],
    ) {
        if echoed_message_ids.is_empty() && echoed_lifecycle_event_ids.is_empty() {
            return;
        }

        let echoed_message_ids: HashSet<&str> =
            echoed_message_ids.iter().map(String::as_str).collect();
        let echoed_lifecycle_event_ids: HashSet<&str> = echoed_lifecycle_event_ids
            .iter()
            .map(String::as_str)
            .collect();
        let should_remove_entry = {
            let Some(awaiting_events) = self.awaiting_server_echo_events.get_mut(&conversation_id)
            else {
                return;
            };

            awaiting_events.retain(|pending_event| {
                let was_echoed = did_event_round_trip_through_server(
                    pending_event,
                    &echoed_message_ids,
                    &echoed_lifecycle_event_ids,
                );
                !was_echoed
            });

            awaiting_events.is_empty()
        };

        if should_remove_entry {
            self.awaiting_server_echo_events.remove(&conversation_id);
        }
    }
}

/// `None` means \"subscribe to all lifecycle types\" (input omitted).
/// `Some([])` means subscribe to no lifecycle events.
fn is_subscribed(
    subscription: Option<&[LifecycleEventType]>,
    event_type: LifecycleEventType,
) -> bool {
    match subscription {
        None => true,
        Some(subscription) => subscription.contains(&event_type),
    }
}

fn did_event_round_trip_through_server(
    pending_event: &PendingEvent,
    echoed_message_ids: &HashSet<&str>,
    echoed_lifecycle_event_ids: &HashSet<&str>,
) -> bool {
    match &pending_event.detail {
        PendingEventDetail::Message { message_id, .. } => {
            echoed_message_ids.contains(message_id.as_str())
        }
        PendingEventDetail::Lifecycle { event } => {
            echoed_lifecycle_event_ids.contains(event.event_id.as_str())
        }
    }
}

#[allow(deprecated)]
pub(super) fn lifecycle_event_type_name(event_type: LifecycleEventType) -> &'static str {
    match event_type {
        LifecycleEventType::Started => "started",
        LifecycleEventType::Idle => "idle",
        LifecycleEventType::Restarted => "restarted",
        LifecycleEventType::InProgress => "in_progress",
        LifecycleEventType::Succeeded => "succeeded",
        LifecycleEventType::Failed => "failed",
        LifecycleEventType::Errored => "errored",
        LifecycleEventType::Cancelled => "cancelled",
        LifecycleEventType::Blocked => "blocked",
        LifecycleEventType::Unspecified => "unspecified",
    }
}

pub(super) fn build_lifecycle_event(
    event_id: String,
    sender_agent_id: String,
    event_type: LifecycleEventType,
    occurred_at: prost_types::Timestamp,
    detail_payload: &LifecycleEventDetailPayload,
) -> api::AgentEvent {
    // Build the API envelope that is forwarded to recipients and stored in memory.
    // This keeps `occurred_at` attached
    // to the event itself (not inferred at formatting time).
    let detail = lifecycle_event_detail_from_type(event_type, detail_payload);
    api::AgentEvent {
        event_id,
        occurred_at: Some(occurred_at),
        event: Some(api::agent_event::Event::LifecycleEvent(
            api::agent_event::LifecycleEvent {
                sender_agent_id,
                detail,
            },
        )),
    }
}

#[allow(deprecated)]
fn lifecycle_event_detail_from_type(
    event_type: LifecycleEventType,
    detail_payload: &LifecycleEventDetailPayload,
) -> Option<api::agent_event::lifecycle_event::Detail> {
    match event_type {
        LifecycleEventType::InProgress => {
            Some(api::agent_event::lifecycle_event::Detail::InProgress(()))
        }
        LifecycleEventType::Succeeded => {
            Some(api::agent_event::lifecycle_event::Detail::Succeeded(()))
        }
        LifecycleEventType::Failed => Some(api::agent_event::lifecycle_event::Detail::Failed(
            api::agent_event::lifecycle_event::Failed {
                reason: detail_payload.reason.clone().unwrap_or_default(),
                error_message: detail_payload.error_message.clone().unwrap_or_default(),
            },
        )),
        // Legacy variants delegate to their new equivalents.
        LifecycleEventType::Started => {
            Some(api::agent_event::lifecycle_event::Detail::InProgress(()))
        }
        LifecycleEventType::Idle => Some(api::agent_event::lifecycle_event::Detail::Succeeded(())),
        LifecycleEventType::Restarted => {
            Some(api::agent_event::lifecycle_event::Detail::InProgress(()))
        }
        LifecycleEventType::Cancelled => {
            Some(api::agent_event::lifecycle_event::Detail::Cancelled(()))
        }
        LifecycleEventType::Blocked => Some(api::agent_event::lifecycle_event::Detail::Blocked(
            api::agent_event::lifecycle_event::Blocked {
                blocked_action: detail_payload.blocked_action.clone().unwrap_or_default(),
            },
        )),
        LifecycleEventType::Errored => Some(api::agent_event::lifecycle_event::Detail::Errored(
            api::agent_event::lifecycle_event::Errored {
                stage: detail_payload
                    .stage
                    .map(|stage| stage.as_str().to_string())
                    .unwrap_or_default(),
                reason: detail_payload.reason.clone().unwrap_or_default(),
                error_message: detail_payload.error_message.clone().unwrap_or_default(),
            },
        )),
        LifecycleEventType::Unspecified => None,
    }
}

#[allow(deprecated)]
pub(super) fn lifecycle_event_type_from_proto(
    lifecycle_event: &api::agent_event::LifecycleEvent,
) -> api::LifecycleEventType {
    match lifecycle_event.detail.as_ref() {
        Some(api::agent_event::lifecycle_event::Detail::InProgress(_)) => {
            api::LifecycleEventType::InProgress
        }
        Some(api::agent_event::lifecycle_event::Detail::Succeeded(_)) => {
            api::LifecycleEventType::Succeeded
        }
        Some(api::agent_event::lifecycle_event::Detail::Failed(_)) => {
            api::LifecycleEventType::Failed
        }
        // Legacy detail variants map to new types.
        Some(api::agent_event::lifecycle_event::Detail::Started(_)) => {
            api::LifecycleEventType::InProgress
        }
        Some(api::agent_event::lifecycle_event::Detail::Idle(_)) => {
            api::LifecycleEventType::Succeeded
        }
        Some(api::agent_event::lifecycle_event::Detail::Restarted(_)) => {
            api::LifecycleEventType::InProgress
        }
        Some(api::agent_event::lifecycle_event::Detail::Cancelled(_)) => {
            api::LifecycleEventType::Cancelled
        }
        Some(api::agent_event::lifecycle_event::Detail::Blocked(_)) => {
            api::LifecycleEventType::Blocked
        }
        Some(api::agent_event::lifecycle_event::Detail::Errored(_)) => {
            api::LifecycleEventType::Errored
        }
        None => api::LifecycleEventType::Unspecified,
    }
}

/// True when a pending event is a lifecycle succeeded/in_progress event and
/// therefore eligible to be superseded by a newer lifecycle transition from
/// the same sender.
fn is_coalescable_lifecycle_pending_event(event: &PendingEvent) -> bool {
    let PendingEventDetail::Lifecycle { event: agent_event } = &event.detail else {
        return false;
    };
    let Some(api::agent_event::Event::LifecycleEvent(lifecycle_event)) = &agent_event.event else {
        return false;
    };
    matches!(
        lifecycle_event_type_from_proto(lifecycle_event),
        api::LifecycleEventType::Succeeded | api::LifecycleEventType::InProgress
    )
}

fn coalesce_lifecycle_events(
    queue: &mut Vec<PendingEvent>,
    new_event: &PendingEvent,
) -> Vec<String> {
    // Remove older supersedable lifecycle events for the same sender as `new_event`.
    // Returns the removed event IDs for callers that need observability/debug assertions.
    // Only coalesce supersedable lifecycle states (succeeded/in_progress). Critical states
    // like errored/cancelled/blocked are retained so recipients don't lose important
    // transitions.
    let PendingEventDetail::Lifecycle {
        event: new_agent_event,
    } = &new_event.detail
    else {
        return vec![];
    };
    let Some(api::agent_event::Event::LifecycleEvent(new_lifecycle_event)) = &new_agent_event.event
    else {
        return vec![];
    };
    let new_type = lifecycle_event_type_from_proto(new_lifecycle_event);
    if !matches!(
        new_type,
        api::LifecycleEventType::Succeeded | api::LifecycleEventType::InProgress
    ) {
        return vec![];
    }

    let mut removed_event_ids = Vec::new();
    queue.retain(|existing| {
        let PendingEventDetail::Lifecycle {
            event: existing_agent_event,
        } = &existing.detail
        else {
            return true;
        };
        let Some(api::agent_event::Event::LifecycleEvent(existing_lifecycle_event)) =
            &existing_agent_event.event
        else {
            return true;
        };
        let existing_type = lifecycle_event_type_from_proto(existing_lifecycle_event);
        let should_remove = existing_lifecycle_event.sender_agent_id
            == new_lifecycle_event.sender_agent_id
            && matches!(
                existing_type,
                api::LifecycleEventType::Succeeded | api::LifecycleEventType::InProgress
            );
        if should_remove {
            removed_event_ids.push(existing.event_id.clone());
        }
        !should_remove
    });
    removed_event_ids
}

/// Enforce an upper bound on pending lifecycle events while preferentially dropping
/// supersedable lifecycle states first, preserving critical transitions.
fn enforce_lifecycle_queue_cap(
    queue: &mut Vec<PendingEvent>,
    max_pending_lifecycle_events: usize,
) -> Vec<String> {
    let mut dropped_event_ids = Vec::new();
    while count_pending_lifecycle_events(queue) > max_pending_lifecycle_events {
        if let Some(index) = queue
            .iter()
            .position(is_coalescable_lifecycle_pending_event)
        {
            dropped_event_ids.push(queue.remove(index).event_id);
        } else {
            // No coalescable items remain; keep critical events.
            break;
        }
    }
    dropped_event_ids
}

/// Count lifecycle entries in a mixed pending queue (message + lifecycle).
fn count_pending_lifecycle_events(queue: &[PendingEvent]) -> usize {
    queue
        .iter()
        .filter(|event| matches!(event.detail, PendingEventDetail::Lifecycle { .. }))
        .count()
}

/// Increment attempt counts and split events into retryable vs exhausted buckets.
/// Exhaustion is based on `max_retry_attempts` after incrementing this attempt.
fn increment_attempt_and_partition_by_retry_limit(
    mut attempted_events: Vec<PendingEvent>,
    max_retry_attempts: i32,
) -> (Vec<PendingEvent>, Vec<PendingEvent>) {
    for event in &mut attempted_events {
        event.attempt_count += 1;
    }
    attempted_events
        .into_iter()
        .partition(|event| event.attempt_count < max_retry_attempts)
}

impl Default for OrchestrationEventService {
    fn default() -> Self {
        Self::new_without_subscriptions()
    }
}

impl Entity for OrchestrationEventService {
    type Event = OrchestrationEventServiceEvent;
}

impl SingletonEntity for OrchestrationEventService {}

/// U11 驱动入口：S18 腿直调真函数体，判读逻辑零复制（与展示/发送共用）。
#[doc(hidden)]
pub fn strip_handoff_and_validate_public(
    source_conversation_id: &AIConversationId,
    message_body: &str,
    history_model: &BlocklistAIHistoryModel,
) -> (String, Option<(String, String)>) {
    strip_handoff_and_validate(source_conversation_id, message_body, history_model)
}

/// U5/U11：[[HANDOFF]] 标记剥离与同群校验。归属判定只从群载体取（R-1：解析器零自造事实）。
/// 返回 (清洗后的正文, Option<(目标成员 token, 源会话所属群名)>)；目标不在源群成员表里
/// → (原文不剥离, None)，调用方按未知地址走可见错误路径。
fn strip_handoff_and_validate(
    source_conversation_id: &AIConversationId,
    message_body: &str,
    history_model: &BlocklistAIHistoryModel,
) -> (String, Option<(String, String)>) {
    // 正则匹配 [[HANDOFF member=...]]
    let re = regex::Regex::new(r"\[\[HANDOFF\s+member=(\S+)\]\]").unwrap();
    let Some(captures) = re.captures(message_body) else {
        return (message_body.to_string(), None);
    };

    let target_member_token = captures.get(1).unwrap().as_str().to_string();

    // 源 agent 键：优先本会话自己的 server token（send_message 同一口径，
    // :604 sender_agent_id），回退启动名册的裸序列化名。反查群载体：agent 作为
    // 成员出现的群即归属群。未命中任何群（非群会话）→ 跳过同群校验但保留交接
    // （可见日志）——同群约束只对群成员之间的接力生效。
    let own_key = history_model
        .conversation(source_conversation_id)
        .and_then(|c| c.server_conversation_token())
        .map(|t| t.as_str().to_owned());
    let roster_key = history_model
        .launched_agents_of_conversation(source_conversation_id)
        .into_iter()
        .find(|a| a.agent_id == source_conversation_id.to_string())
        .map(|a| a.name);
    let outcome = panel_agent_group::groups_file::load_groups_dir(&agent_group::groups_dir());
    for err in &outcome.errors {
        log::warn!(
            "HANDOFF group check: carrier rejected {}: {}",
            err.path.display(),
            err.reason
        );
    }
    let source_key = own_key.as_deref().or(roster_key.as_deref());
    // 归属判据：**realpath 归一后的 cwd + 成员表**，对齐来源工程
    // `runtime.ts:1013-1019 groupFor(agentId, cwd)`（判据是目录 + 成员，不是界面传来的群）。
    // 会话目录优先取「最近一次交换带的 cwd」，拿不到再退回建档时的 `initial_working_directory`
    // ——同 panel-bk `sessionCwd(id) ?? view.cwd`：群登记的是用户填的原始目录，
    // 会话被挪进隔离工作树时要能回落到那一条。
    //
    // 为什么不能再 `.find()` 取第一个命中：一个 agent 同属两群时，只有读盘序第一个群
    // 拿到路由权，第二个群的接力**永久失败**。这不是假想——实盘 `前端小组`(claude,qoder,trae)
    // 与 `单人组`(qoder) 共含 `qoder`，且两者 cwd 分别是 `…/Study/Panel` 与 `…/Study/panel`，
    // APFS 大小写不敏感 → 同一 inode。realpath 归一后它们**是同一个目录**，
    // 于是这里得到一个必须显式处理的歧义，而不是一个凭运气的答案。
    let source_cwd = history_model
        .conversation(source_conversation_id)
        .and_then(|conversation| {
            conversation
                .current_working_directory()
                .or_else(|| conversation.initial_working_directory())
        });
    let mut source_group = None;
    let mut ambiguous = false;
    if let Some(key) = source_key {
        match panel_agent_group::contract::group_for(
            outcome.groups.iter(),
            key,
            source_cwd.as_deref(),
        ) {
            panel_agent_group::contract::GroupMatch::Found(group) => source_group = Some(group),
            panel_agent_group::contract::GroupMatch::Ambiguous(candidates) => {
                ambiguous = true;
                let count = candidates.len();
                let names: Vec<&str> = candidates.iter().map(|g| g.display_name.as_str()).collect();
                let dirs: Vec<&str> = candidates.iter().map(|g| g.cwd.as_str()).collect();
                log::error!(
                    "HANDOFF aborted: agent '{key}' resolves to {count} groups at the same working \
                     directory — {names:?} (registered cwd {dirs:?}). Ownership by membership is \
                     ambiguous and picking the first one silently is exactly the bug this gate \
                     used to have; give these groups different cwd values before relaying.\n\
                     拒绝路由：一个 agent 同时属于多个群且这些群的 cwd 指向同一目录，\
                     归属判据无法唯一确定，因此本次不剥离标记、不交接；请给这些群配不同的 \
                     工作目录（角色群 → 编辑群 → 工作目录）。"
                );
            }
            panel_agent_group::contract::GroupMatch::None => {}
        }
    }
    // 歧义时**既不剥离标记也不路由**：走下面 `source_group.is_none()` 那条路等于
    // 让同群闸被旁挂，所以这里直接返回，把决定权交回给用户（R-3）。
    if ambiguous {
        return (message_body.to_string(), None);
    }
    // app 是 edition 2021，let 链在这里不可用，用 `Option::zip` 取两个 Some。
    if let Some((group, cwd)) = source_group.zip(source_cwd.as_deref()) {
        if !group.owns_cwd(cwd) {
            // 退回成员表判定这件事必须可见：群的 cwd 对不上会话目录，
            // 说明群档写的是另一条路径（或会话被挪进了隔离工作树）。
            log::warn!(
                "HANDOFF: group '{}' is the only membership match for agent '{:?}' but its \
                 registered cwd {:?} does not match the conversation cwd {cwd:?}; routed by \
                 membership only — check the group's cwd if this relay was not intended.",
                group.display_name,
                source_key,
                group.cwd
            );
        }
    }
    if let Some(group) = source_group {
        let same_group = group
            .members
            .iter()
            .any(|m| m.agent_id.as_str() == target_member_token);
        if !same_group {
            log::warn!(
                "HANDOFF rejected: target '{target_member_token}' not a member of group '{}'",
                group.display_name
            );
            return (message_body.to_string(), None);
        }
    } else {
        log::info!(
            "HANDOFF: source conversation has no group membership; same-group check skipped for '{target_member_token}'"
        );
    }

    // 剥离标记
    let cleaned_body = re.replace_all(message_body, "").trim().to_string();

    (
        cleaned_body,
        Some((
            target_member_token,
            source_group
                .map(|g| g.display_name.clone())
                .unwrap_or_default(),
        )),
    )
}
