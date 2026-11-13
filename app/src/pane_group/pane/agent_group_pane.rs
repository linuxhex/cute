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
    /// 本 pane 承载的群**存档主键**（A3 后主键不可变；不是展示名）。
    ///
    /// 用途是 S2「同档单实例」：同一份群存档绝不能被两个 `AgentGroupModel` 实例同时持有——
    /// 两边各自 `save_debounced` / `Drop` 都按同名路径**全量覆盖**，会互删消息与成员。
    /// 取值链路与 `snapshot()` 完全同源，避免两处口径不一致。
    pub fn group_name(&self, ctx: &AppContext) -> String {
        self.view
            .as_ref(ctx)
            .child(ctx)
            .as_ref(ctx)
            .group_name()
            .to_string()
    }

    pub fn new(group_name: String, ctx: &mut ViewContext<PaneGroup>) -> Self {
        let agent_group_view =
            ctx.add_typed_action_view(|ctx| AgentGroupView::new(group_name, ctx));
        let pane_configuration = agent_group_view.as_ref(ctx).pane_configuration();
        let pane_view = ctx.add_typed_action_view(|ctx| {
            let pane_id = PaneId::from_agent_group_pane_ctx(ctx);
            PaneView::new(
                pane_id,
                agent_group_view,
                (),
                pane_configuration.clone(),
                ctx,
            )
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
            PaneView::new(
                pane_id,
                agent_group_view,
                (),
                pane_configuration.clone(),
                ctx,
            )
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
        // 群成员/消息由群自己的 JSON 存档恢复（`AgentGroupModel::new` 按群名读取）。
        // 之前这里用 "Group #<pane_node_id>" 占位，而 pane_node_id 恒为 0，
        // 导致所有群恢复成同一个名字、共用同一份存档。
        Ok(Self::new(snapshot.group_name.clone(), ctx))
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

    fn snapshot(&self, ctx: &AppContext) -> LeafContents {
        // 记住这个 pane 属于哪个群。群名是打开其 JSON 存档的唯一键，
        // 丢掉它等于把整个群的成员和消息一起丢掉。
        let group_name = self
            .view
            .as_ref(ctx)
            .child(ctx)
            .as_ref(ctx)
            .group_name()
            .to_string();
        LeafContents::AgentGroup(AgentGroupPaneSnapshot {
            // 真实节点 id 由持久化层在写入时补齐，这里保留字段以兼容既有结构。
            pane_node_id: 0,
            group_name,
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
