use panel_agent_group::{
    tasks_file,
    tasks_file::dispatch::{self, Snapshot},
    Task, TaskId, TaskStatus,
};
use panel_cli::harness_support::TaskStatus as FinishStatus;
use panelui::{AppContext, EntityId, ModelContext, SingletonEntity};
use uuid::Uuid;

use super::{
    AIConversationId, BlocklistAIHistoryModel, OrchestrationEventService,
    OrchestrationEventServiceEvent, SendMessageResult,
};
use crate::ai::{agent_group, ambient_agent_types::AmbientAgentTaskId};

#[cfg(not(target_family = "wasm"))]
pub(crate) mod local_finish;

/// Snapshot from the host terminal that owns a child callback, taken at registration.
/// No component is deserialized from a message or CLI argument.
pub(crate) struct HostTaskRun {
    conversation: AIConversationId,
    view: EntityId,
    run: AmbientAgentTaskId,
    controller: panelui::WeakModelHandle<crate::ai::blocklist::BlocklistAIController>,
}

impl HostTaskRun {
    pub(crate) fn capture(
        terminal: &crate::terminal::TerminalView,
        ctx: &AppContext,
    ) -> Option<Self> {
        let controller = terminal.ai_controller();
        let origin = Self {
            conversation: terminal.active_conversation_id(ctx)?,
            view: terminal.view_id(),
            run: controller.as_ref(ctx).get_ambient_agent_task_id()?,
            controller: controller.downgrade(),
        };
        origin.is_live(ctx).then_some(origin)
    }

    fn is_live(&self, ctx: &AppContext) -> bool {
        let history = BlocklistAIHistoryModel::as_ref(ctx);
        history.terminal_view_id_for_conversation(&self.conversation) == Some(self.view)
            && history
                .conversation(&self.conversation)
                .and_then(|c| c.task_id())
                == Some(self.run)
            && self
                .controller
                .upgrade(ctx)
                .is_some_and(|c| c.as_ref(ctx).get_ambient_agent_task_id() == Some(self.run))
    }
}

pub(super) struct TaskOffer {
    target: AIConversationId,
    view: EntityId,
    message_id: String,
    dispatch: Uuid,
    path: std::path::PathBuf,
    task: Task,
    accepted_run: Option<HostTaskRun>,
}

impl TaskOffer {
    fn matches_pending_receiver(
        &self,
        attempt: Uuid,
        message: &str,
        target: AIConversationId,
        view: EntityId,
    ) -> bool {
        self.accepted_run.is_none()
            && self.target == target
            && self.view == view
            && self.message_id == message
            && self.dispatch == attempt
    }
}

impl OrchestrationEventService {
    pub(crate) fn confirm_task_offer(
        &mut self,
        proposal_id: Uuid,
        reviewed: &Snapshot,
        target: AIConversationId,
        ctx: &mut ModelContext<Self>,
    ) -> Result<(), String> {
        let index = self
            .handoff_proposals
            .iter()
            .position(|p| p.proposal_id == proposal_id)
            .ok_or("交接提议已失效")?;
        let proposal = &self.handoff_proposals[index];
        let history = BlocklistAIHistoryModel::as_ref(ctx);
        let view = history
            .terminal_view_id_for_conversation(&target)
            .ok_or("接收会话已离线")?;
        if history.conversation_id_for_agent_id(&proposal.target_token) != Some(target) {
            return Err("接收会话已变更".into());
        }
        let sender = history
            .conversation(&proposal.source_conversation_id)
            .and_then(|c| c.server_conversation_token())
            .ok_or("发送会话已离线")?
            .as_str()
            .to_owned();
        let task = &reviewed.task;
        let path =
            agent_group::tasks_dir().join(tasks_file::task_filename(&task.title, task.id.as_str()));
        let groups = panel_agent_group::groups_file::load_groups_dir(&agent_group::groups_dir());
        let eligible = groups.groups.iter().any(|g| {
            Some(&g.id) == task.group_id.as_ref()
                && g.display_name == proposal.group_name
                && [&sender, &proposal.target_token].iter().all(|token| {
                    g.members
                        .iter()
                        .any(|m| m.agent_id.as_str() == token.as_str())
                })
        });
        if !eligible || task.status != TaskStatus::Pending || task.session_id.is_some() {
            return Err("任务或群成员已变更，请重新选择".into());
        }
        let dispatch =
            dispatch::offer(&path, reviewed, &format!("panel:{target}")).map_err(|e| e.reason)?;
        self.task_offers.remove(&task.id);
        let token = proposal.target_token.clone();
        // The reviewed task is the source of shared context, even when the handoff
        // comes from a conversation that never contained the task's full brief.
        let context = if task.detail.trim().is_empty() {
            String::new()
        } else {
            format!("任务上下文：\n{}\n\n", task.detail)
        };
        let body = format!(
            "{context}转办说明：\n{}\n\nLocal task completion: use \"$OZ_CLI\" harness-support finish-task --dispatch-id {dispatch} --status success --summary <summary> after acceptance.",
            proposal.body,
        );
        let result = self.send_message_event(
            &sender,
            &[(token.clone(), target)],
            &[token],
            task.title.clone(),
            body,
            ctx,
        );
        let SendMessageResult::MessageSent { message_id } = result else {
            ctx.emit(OrchestrationEventServiceEvent::TaskOffersChanged);
            return Err(format!(
                "派工 {dispatch} 已保存，投递失败：{result:?}。请重新审核以替换此派工。"
            ));
        };
        self.task_offers.insert(
            task.id.clone(),
            TaskOffer {
                target,
                view,
                message_id,
                dispatch,
                accepted_run: None,
                task: task.clone(),
                path,
            },
        );
        self.handoff_proposals.remove(index);
        ctx.emit(OrchestrationEventServiceEvent::TaskOffersChanged);
        Ok(())
    }

    pub(crate) fn offers_for(
        &self,
        target: AIConversationId,
        view: EntityId,
    ) -> impl Iterator<Item = (&Task, Uuid, &str)> {
        self.task_offers
            .values()
            .filter(move |o| o.accepted_run.is_none() && o.target == target && o.view == view)
            .map(|o| (&o.task, o.dispatch, o.message_id.as_str()))
    }

    pub(super) fn expire_undelivered_offer(
        &mut self,
        conversation: AIConversationId,
        message_id: &str,
        ctx: &mut ModelContext<Self>,
    ) {
        let before = self.task_offers.len();
        self.task_offers.retain(|_, offer| {
            offer.accepted_run.is_some()
                || offer.target != conversation
                || offer.message_id != message_id
        });
        if self.task_offers.len() != before {
            ctx.emit(OrchestrationEventServiceEvent::TaskOffersChanged);
        }
    }

    pub(super) fn retire_task_offers(&mut self, target: AIConversationId) {
        #[cfg(not(target_family = "wasm"))]
        if let Some((_, handle)) = self.finish_channels.remove(&target) {
            handle.abort();
        }
        self.task_offers.retain(|_, offer| offer.target != target);
    }

    pub(crate) fn decline_task_offer(
        &mut self,
        task_id: &TaskId,
        attempt: Uuid,
        message_id: &str,
        target: AIConversationId,
        view: EntityId,
        ctx: &mut ModelContext<Self>,
    ) -> Result<(), String> {
        let offer = self.task_offers.get(task_id).ok_or("派工已失效")?;
        let live_view =
            BlocklistAIHistoryModel::as_ref(ctx).terminal_view_id_for_conversation(&target);
        if !offer.matches_pending_receiver(attempt, message_id, target, view)
            || live_view != Some(view)
        {
            return Err("此派工不属于当前会话".into());
        }
        dispatch::decline(&offer.path, task_id, attempt, &format!("panel:{target}"))
            .map_err(|e| e.reason)?;
        self.task_offers.remove(task_id);
        ctx.emit(OrchestrationEventServiceEvent::TaskOffersChanged);
        Ok(())
    }

    pub(crate) fn accept_task_offer(
        &mut self,
        task_id: &TaskId,
        attempt: Uuid,
        message_id: &str,
        target: AIConversationId,
        view: EntityId,
        origin: Option<HostTaskRun>,
        ctx: &mut ModelContext<Self>,
    ) -> Result<(), String> {
        let history = BlocklistAIHistoryModel::as_ref(ctx);
        let offer = self.task_offers.get_mut(task_id).ok_or("派工已失效")?;
        if !offer.matches_pending_receiver(attempt, message_id, target, view)
            || history.terminal_view_id_for_conversation(&target) != Some(view)
        {
            return Err("此派工不属于当前会话".into());
        }
        dispatch::accept(&offer.path, task_id, attempt, &format!("panel:{target}"))
            .map_err(|e| e.reason)?;
        if let Some(origin) =
            origin.filter(|o| o.conversation == target && o.view == view && o.is_live(ctx))
        {
            offer.accepted_run = Some(origin);
        } else {
            // A receiver without a host run can still finish manually.
            self.task_offers.remove(task_id);
        }
        ctx.emit(OrchestrationEventServiceEvent::TaskOffersChanged);
        Ok(())
    }

    /// Local host callback for a successful structured finish_task. The transport must supply
    /// its own captured origin out of band. A missing, expired or replayed receipt is inert.
    pub(crate) fn finish_accepted_task(
        &mut self,
        origin: Option<&HostTaskRun>,
        task_id: &TaskId,
        attempt: Uuid,
        status: FinishStatus,
        ctx: &mut ModelContext<Self>,
    ) -> Result<bool, String> {
        let Some(origin) = origin else {
            return Ok(false);
        };
        let Some(offer) = self.task_offers.get_mut(task_id) else {
            return Ok(false);
        };
        if status != FinishStatus::Success
            || offer.target != origin.conversation
            || offer.view != origin.view
            || offer.accepted_run.as_ref().is_none_or(|accepted| {
                accepted.run != origin.run
                    || accepted.controller.upgrade(ctx) != origin.controller.upgrade(ctx)
            })
            || offer.dispatch != attempt
            || !origin.is_live(ctx)
        {
            return Ok(false);
        }
        let changed = dispatch::finish(
            &offer.path,
            task_id,
            attempt,
            &format!("panel:{}", origin.conversation),
        )
        .map_err(|e| e.reason)?;
        if changed {
            self.task_offers.remove(task_id);
            ctx.emit(OrchestrationEventServiceEvent::TaskOffersChanged);
        }
        Ok(changed)
    }
}
