// Agent Group Chat Pane — 协调者 + 动态 worker 的群聊界面
//
// 设计要点：
// - 一个群（AgentGroup）默认只有一个协调者（coordinator），由 Claude Code agent 担任
// - 协调者根据用户需求动态创建不限数量的 worker
// - 所有成员共享同一个 git worktree（WorktreeMode::Shared）

use cuteui::{AppContext, ModelHandle, View, ViewContext, ViewHandle};

use super::PaneId;
use crate::app_state::{AgentGroupPaneSnapshot, LeafContents};
use crate::pane_group::pane::agent_group_view::AgentGroupView;
use crate::pane_group::pane::{ShareableLink, ShareableLinkError};
use crate::pane_group::{BackingView, PaneConfiguration, PaneContent, PaneGroup, PaneView};

/// Agent Group Chat Pane — 实现 PaneContent trait
pub struct AgentGroupPane {
    view: ViewHandle<PaneView<AgentGroupView>>,
    pane_configuration: ModelHandle<PaneConfiguration>,
}

impl AgentGroupPane {
    pub fn new(group_name: String, ctx: &mut ViewContext<PaneGroup>) -> Self {
        let agent_group_view =
            ctx.add_typed_action_view(|ctx| AgentGroupView::new(group_name, ctx));
        let pane_configuration = agent_group_view.as_ref(ctx).pane_configuration();
        let pane_view = ctx.add_typed_action_view(|ctx| {
            let pane_id = PaneId::from_agent_group_pane_ctx(ctx);
            PaneView::new(pane_id, agent_group_view, (), pane_configuration.clone(), ctx)
        });
        Self {
            view: pane_view,
            pane_configuration,
        }
    }

    pub fn new_with_greeting(group_name: String, ctx: &mut ViewContext<PaneGroup>) -> Self {
        let agent_group_view =
            ctx.add_typed_action_view(|ctx| AgentGroupView::new_with_greeting(group_name, ctx));
        let pane_configuration = agent_group_view.as_ref(ctx).pane_configuration();
        let pane_view = ctx.add_typed_action_view(|ctx| {
            let pane_id = PaneId::from_agent_group_pane_ctx(ctx);
            PaneView::new(pane_id, agent_group_view, (), pane_configuration.clone(), ctx)
        });
        Self {
            view: pane_view,
            pane_configuration,
        }
    }

    pub fn restore(
        snapshot: &AgentGroupPaneSnapshot,
        ctx: &mut ViewContext<PaneGroup>,
    ) -> Result<Self, anyhow::Error> {
        // TODO(agent-group): 从 DB 恢复群状态（成员、消息、worktree）
        // 现在用占位名称
        Ok(Self::new(
            format!("Group #{}", snapshot.pane_node_id),
            ctx,
        ))
    }
}

impl PaneContent for AgentGroupPane {
    fn id(&self) -> PaneId {
        PaneId::from_agent_group_pane_view(&self.view)
    }

    fn attach(
        &self,
        _group: &PaneGroup,
        focus_handle: crate::pane_group::focus_state::PaneFocusHandle,
        ctx: &mut ViewContext<PaneGroup>,
    ) {
        self.view
            .update(ctx, |view, ctx| view.set_focus_handle(focus_handle, ctx));
        let child = self.view.as_ref(ctx).child(ctx);

        let pane_id = self.id();
        ctx.subscribe_to_view(&child, move |pane_group, _, event, ctx| {
            pane_group.handle_pane_event(pane_id, event, ctx);
        });
    }

    fn detach(
        &self,
        _group: &PaneGroup,
        _detach_type: super::DetachType,
        ctx: &mut ViewContext<PaneGroup>,
    ) {
        let child = self.view.as_ref(ctx).child(ctx);
        ctx.unsubscribe_to_view(&child);
    }

    fn snapshot(&self, _ctx: &AppContext) -> LeafContents {
        // TODO(agent-group): 保存群状态到 DB
        LeafContents::AgentGroup(AgentGroupPaneSnapshot {
            pane_node_id: 0, // placeholder
        })
    }

    fn has_application_focus(&self, ctx: &mut ViewContext<PaneGroup>) -> bool {
        self.view.is_self_or_child_focused(ctx)
    }

    fn focus(&self, ctx: &mut ViewContext<PaneGroup>) {
        self.view
            .as_ref(ctx)
            .child(ctx)
            .update(ctx, BackingView::focus_contents)
    }

    fn shareable_link(
        &self,
        _ctx: &mut ViewContext<PaneGroup>,
    ) -> Result<ShareableLink, ShareableLinkError> {
        Ok(ShareableLink::Base)
    }

    fn pane_configuration(&self) -> ModelHandle<PaneConfiguration> {
        self.pane_configuration.clone()
    }

    fn is_pane_being_dragged(&self, ctx: &AppContext) -> bool {
        self.view.as_ref(ctx).is_being_dragged()
    }
}
