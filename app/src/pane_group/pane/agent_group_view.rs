// Agent Group Chat View — 像群里多人聊天一样的群聊界面
//
// 布局：
// ┌─────────────────────────────┬──────────┐
// │  消息气泡流（用户/协调者/worker）│ 成员列表 │
// │                              │ + 状态   │
// ├─────────────────────────────┴──────────┤
// │  输入框（打字 + Enter 发送，@worker 指定） │
// └─────────────────────────────────────────┘

use cute_agent_group::{AgentRole, AgentStatus, MessageSender, MessageType};
use cute_core::ui::appearance::Appearance;
use cuteui::elements::{
    Container, CornerRadius, CrossAxisAlignment, DispatchEventResult, EventHandler, Fill, Flex,
    Padding, ParentElement, Radius, Text,
};
use cuteui::fonts::FamilyId;
use cuteui::{
    AppContext, Element, Entity, EventContext, ModelAsRef, ModelHandle, SingletonEntity as _,
    TypedActionView, UpdateModel, View, ViewContext,
};
use std::borrow::Cow;

use crate::pane_group::focus_state::PaneFocusHandle;
use crate::pane_group::pane::agent_group_model::AgentGroupModel;
use crate::pane_group::pane::view;
use crate::pane_group::{BackingView, PaneConfiguration, PaneEvent};

/// Agent Group Chat 视图
pub struct AgentGroupView {
    pane_configuration: ModelHandle<PaneConfiguration>,
    focus_handle: Option<PaneFocusHandle>,
    group_name: String,
    model: ModelHandle<AgentGroupModel>,
}

impl AgentGroupView {
    pub fn new(group_name: String, ctx: &mut ViewContext<Self>) -> Self {
        let pane_configuration = ctx.add_model(|_ctx| PaneConfiguration::new("Agent Group"));
        let model = ctx.add_model(|_ctx| AgentGroupModel::new(group_name.clone()));
        Self {
            pane_configuration,
            focus_handle: None,
            group_name,
            model,
        }
    }

    pub fn new_with_greeting(group_name: String, ctx: &mut ViewContext<Self>) -> Self {
        Self::new(group_name, ctx)
    }

    pub fn pane_configuration(&self) -> ModelHandle<PaneConfiguration> {
        self.pane_configuration.clone()
    }
}

impl Entity for AgentGroupView {
    type Event = PaneEvent;
}

#[derive(Debug)]
pub enum AgentGroupAction {
    /// 更新输入框内容（追加字符）。
    AppendChar(char),
    /// 删除输入框最后一个字符。
    Backspace,
    /// 发送当前输入的消息。
    SendMessage,
}

impl TypedActionView for AgentGroupView {
    type Action = AgentGroupAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            AgentGroupAction::AppendChar(c) => {
                ctx.update_model(&self.model, |m, _| {
                    m.input_buffer.push(*c);
                });
            }
            AgentGroupAction::Backspace => {
                ctx.update_model(&self.model, |m, _| {
                    m.input_buffer.pop();
                });
            }
            AgentGroupAction::SendMessage => {
                ctx.update_model(&self.model, |m, _| {
                    m.send_user_message();
                });
            }
        }
        ctx.notify();
    }
}

impl View for AgentGroupView {
    fn ui_name() -> &'static str {
        "AgentGroupView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn cuteui::Element> {
        let theme = Appearance::as_ref(app).theme();
        let model = self.model.as_ref(app);
        let group = &model.group;

        // ===== 左侧：消息区 =====
        let mut messages_flex = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Start);

        for msg in group.messages.iter() {
            let (sender_label, bubble_color) = match &msg.sender {
                MessageSender::User => ("You".to_string(), theme.accent()),
                MessageSender::Agent(id) => {
                    let name = group
                        .find_member_by_id(id)
                        .map(|m| m.name.clone())
                        .unwrap_or_else(|| "Agent".to_string());
                    let is_coord = group.coordinator_id == *id;
                    let color = if is_coord {
                        theme.accent()
                    } else {
                        theme.surface_2()
                    };
                    (format!("@{}", name), color)
                }
                MessageSender::System => ("System".to_string(), theme.surface_2()),
            };

            let prefix = match msg.message_type {
                MessageType::TaskDispatch => "📋 ",
                MessageType::TaskComplete => "✅ ",
                MessageType::Error => "❌ ",
                MessageType::System => "ℹ️ ",
                MessageType::Chat => "",
            };

            let text = format!("{}: {}{}", sender_label, prefix, msg.content);

            let bubble = Container::new(
                Text::new_inline(Cow::Owned(text), FamilyId(0), 14.)
                    .with_color(theme.foreground().into_solid())
                    .finish(),
            )
            .with_padding(Padding::uniform(8.))
            .with_background(bubble_color)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.)))
            .finish();

            messages_flex.add_child(bubble);
        }

        let messages_area = Container::new(messages_flex.finish())
            .with_padding(Padding::uniform(8.))
            .finish();

        // ===== 右侧：成员列表 =====
        let mut members_flex = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Start);

        members_flex.add_child(
            Container::new(
                Text::new_inline(Cow::Borrowed("Members"), FamilyId(0), 13.)
                    .with_color(theme.sub_text_color(theme.background()).into_solid())
                    .finish(),
            )
            .with_padding(Padding::uniform(6.))
            .finish(),
        );

        for member in group.members.values() {
            let status_icon = member.status.icon();
            let role_tag = if member.role == AgentRole::Coordinator {
                " [coord]"
            } else {
                ""
            };
            let line = format!(
                "{} {} {}{}",
                status_icon, member.name, member.harness_type, role_tag
            );
            members_flex.add_child(
                Container::new(
                    Text::new_inline(Cow::Owned(line), FamilyId(0), 13.)
                        .with_color(theme.foreground().into_solid())
                        .finish(),
                )
                .with_padding(Padding::uniform(4.))
                .finish(),
            );
        }

        members_flex.add_child(
            Container::new(
                Text::new_inline(Cow::Owned(group.status_summary()), FamilyId(0), 12.)
                    .with_color(theme.sub_text_color(theme.background()).into_solid())
                    .finish(),
            )
            .with_padding(Padding::uniform(6.))
            .finish(),
        );

        let members_panel = Container::new(members_flex.finish())
            .with_padding(Padding::uniform(8.))
            .with_background(theme.surface_1())
            .finish();

        // ===== 顶部行：消息 + 成员 =====
        let mut main_row = Flex::row().with_cross_axis_alignment(CrossAxisAlignment::Stretch);
        main_row.add_child(messages_area);
        main_row.add_child(members_panel);

        let mut outer = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Stretch);
        outer.add_child(main_row.finish());

        // ===== 底部：输入框 =====
        let input_text = if model.input_buffer.is_empty() {
            "Type a message… (Enter to send, @worker to mention)".to_string()
        } else {
            model.input_buffer.clone()
        };
        let input_display = Container::new(
            Text::new_inline(Cow::Owned(format!("> {}", input_text)), FamilyId(0), 14.)
                .with_color(theme.foreground().into_solid())
                .finish(),
        )
        .with_padding(Padding::uniform(8.))
        .with_background(theme.surface_2())
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
        .finish();

        // 用 EventHandler 捕获键盘输入
        let input_handler = EventHandler::new(input_display)
            .on_keydown(move |ctx: &mut EventContext, _app, keystroke| {
                let key = &keystroke.key;
                if key == "backspace" {
                    ctx.dispatch_typed_action(AgentGroupAction::Backspace);
                } else if key == "enter" {
                    ctx.dispatch_typed_action(AgentGroupAction::SendMessage);
                } else if key.len() == 1 {
                    let c = key.chars().next().unwrap();
                    ctx.dispatch_typed_action(AgentGroupAction::AppendChar(c));
                }
                DispatchEventResult::StopPropagation
            })
            .finish();

        outer.add_child(input_handler);

        Container::new(outer.finish())
            .with_padding(Padding::uniform(8.))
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

    fn focus_contents(&mut self, _ctx: &mut ViewContext<Self>) {}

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

// 引用 AgentStatus 以避免未使用警告（图标方法用到它）。
#[allow(dead_code)]
fn _use_agent_status(_: AgentStatus) {}
