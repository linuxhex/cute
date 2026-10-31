// Agent Group Chat View — 群聊界面 BackingView 实现
//
// 设计要点：
// - 一个群（AgentGroup）默认只有一个协调者（coordinator），由 Claude Code agent 担任
// - 协调者根据用户需求动态创建不限数量的 worker
// - 所有成员共享同一个 git worktree（WorktreeMode::Shared）

use cuteui::{AppContext, Element, Entity, ModelHandle, TypedActionView, View, ViewContext, ViewHandle};

use crate::pane_group::focus_state::PaneFocusHandle;
use crate::pane_group::pane::view;
use crate::pane_group::{BackingView, PaneConfiguration, PaneEvent};

/// Agent Group Chat 视图
pub struct AgentGroupView {
    pane_configuration: ModelHandle<PaneConfiguration>,
    focus_handle: Option<PaneFocusHandle>,
    group_name: String,
}

impl AgentGroupView {
    pub fn new(group_name: String, ctx: &mut ViewContext<Self>) -> Self {
        let pane_configuration = ctx.add_model(|_ctx| PaneConfiguration::new("Agent Group"));
        Self {
            pane_configuration,
            focus_handle: None,
            group_name,
        }
    }

    pub fn new_with_greeting(group_name: String, ctx: &mut ViewContext<Self>) -> Self {
        let pane_configuration = ctx.add_model(|_ctx| PaneConfiguration::new("Agent Group"));
        Self {
            pane_configuration,
            focus_handle: None,
            group_name,
        }
    }

    pub fn pane_configuration(&self) -> ModelHandle<PaneConfiguration> {
        self.pane_configuration.clone()
    }
}

impl Entity for AgentGroupView {
    type Event = PaneEvent;
}

#[derive(Debug)]
pub enum AgentGroupAction {}

impl TypedActionView for AgentGroupView {
    type Action = AgentGroupAction;

    fn handle_action(&mut self, _action: &Self::Action, _ctx: &mut ViewContext<Self>) {
    }
}

impl View for AgentGroupView {
    fn ui_name() -> &'static str {
        "AgentGroupView"
    }

    fn render(&self, _app: &AppContext) -> Box<dyn Element> {
        use cuteui::elements::{Container, Padding, Text};
        use cuteui::fonts::FamilyId;
        use std::borrow::Cow;

        // 当前是简化版 UI：显示群信息和协调者问候
        // TODO(agent-group): 实现完整的群聊 UI
        // - 消息列表（协调者 + worker 对话）
        // - 输入框（默认发给协调者，可 @worker）
        // - Agent 状态栏（协调者 + worker 列表 + 状态）

        let greeting = "👋 Hello! I'm your coordinator agent.\n\n\
            I can help you orchestrate tasks across multiple worker agents.\n\n\
            Default skills: cwork-do, cwork-implement, cwork-bug, cwork-test, cwork-deploy\n\n\
            Tell me what you'd like to build!";

        Container::new(
            Text::new_inline(
                Cow::Owned(format!(
                    "🤖 Agent Group: {}\n\n\
                     Coordinator: Ready\n\n\
                     {}\n\n\
                     Chat UI coming soon...",
                    self.group_name,
                    greeting
                )),
                FamilyId(0),
                16.,
            )
            .finish(),
        )
        .with_padding(Padding::uniform(20.))
        .finish()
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

    fn focus_contents(&mut self, _ctx: &mut ViewContext<Self>) {
        // TODO: focus input field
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
