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

use crate::editor::{
    EditorView, Event as EditorEvent, PropagateAndNoOpNavigationKeys, SingleLineEditorOptions,
    TextOptions,
};
use crate::pane_group::focus_state::PaneFocusHandle;
use crate::pane_group::pane::agent_group_model::AgentGroupModel;
use crate::pane_group::pane::view;
use crate::pane_group::{BackingView, PaneConfiguration, PaneEvent};

/// 去掉消息里的简单 Markdown 标记（**、`、代码围栏），群聊里以纯文本展示更干净。
fn strip_markdown(content: &str) -> String {
    content
        .replace("```", "")
        .replace("**", "")
        .replace('`', "")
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
    /// 输入框里正在输入的 @ 查询（Some 时展示补全下拉）。
    mention_query: Option<String>,
    /// 当前 @ 补全候选 (插入文本, 展示文案)。
    mention_candidates: Vec<(String, String)>,
    /// 补全下拉当前高亮项。
    mention_selected: usize,
}

impl AgentGroupView {
    pub fn new(group_name: String, ctx: &mut ViewContext<Self>) -> Self {
        let pane_configuration = ctx.add_model(|_ctx| PaneConfiguration::new("Agent Group"));
        let model = ctx.add_model(|_ctx| AgentGroupModel::new(group_name.clone()));

        // 创建聊天输入编辑器：复用 SearchBar 的 proven 模式（SingleLineEditorOptions）。
        // 关键点：propagate_and_no_op_vertical_navigation_keys::Always，
        // 让方向键等导航键被编辑器正确处理而非向上传播导致焦点丢失。
        let input_editor = ctx.add_typed_action_view(|ctx| {
            let appearance = Appearance::as_ref(ctx);
            let options = SingleLineEditorOptions {
                text: TextOptions::ui_text(Some(BODY_FONT_SIZE), appearance),
                propagate_and_no_op_vertical_navigation_keys:
                    PropagateAndNoOpNavigationKeys::Always,
                soft_wrap: false, // 单行输入框不需要自动换行
                ..Default::default()
            };
            EditorView::single_line(options, ctx)
        });

        // 设置占位符文本
        input_editor.update(ctx, |editor, ctx| {
            editor.set_placeholder_text("输入消息，按 Enter 发送，@worker 指定接收者...", ctx);
        });

        // 订阅编辑器事件（Enter 发送消息）
        ctx.subscribe_to_view(&input_editor, |me, _, event, ctx| {
            me.handle_editor_event(event, ctx);
        });

        Self {
            pane_configuration,
            focus_handle: None,
            group_name,
            model,
            input_editor,
            scroll_state: Default::default(),
            mention_query: None,
            mention_candidates: Vec::new(),
            mention_selected: 0,
        }
    }

    pub fn new_with_greeting(group_name: String, ctx: &mut ViewContext<Self>) -> Self {
        Self::new(group_name, ctx)
    }

    pub fn pane_configuration(&self) -> ModelHandle<PaneConfiguration> {
        self.pane_configuration.clone()
    }

    /// 处理编辑器事件（输入 @ 补全 / Enter 发送）。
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

        // 3. 决定谁来回话：
        //    - 消息里 @ 了具体成员 → 只有被 @ 的人回答；
        //    - 没 @ 任何人（问的是全群，比如「每个人在干嘛」）→ 群里每个人都各自回答，
        //      而不是让协调者一个人代答。
        let targets: Vec<String> = {
            let model = self.model.as_ref(ctx);
            let mentioned: Vec<String> = cute_agent_group::parse_mentions(&trimmed)
                .iter()
                .filter_map(|name| model.resolve_recipient(name))
                .collect();
            if mentioned.is_empty() {
                model.ordered_member_ids()
            } else {
                mentioned
            }
        };

        let mut spoken = targets.clone();
        for target in targets {
            self.dispatch_agent_turn(target, trimmed.clone(), 0, &mut spoken, ctx);
        }
    }

    /// 发起一个 agent 回合：调用真实 CLI 拿回复，再根据回复里的 @ 触发群内其他成员
    /// （agent 之间可以在群里互相发消息）。depth 限制链路长度，避免互相 @ 死循环。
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

        let prompt = {
            let model = self.model.as_ref(ctx);
            model.build_agent_prompt(&recipient, &trigger)
        };

        // 标记该成员为「工作中」，侧边栏可看出谁在干活
        ctx.update_model(&self.model, |m, _| {
            m.set_member_status(&recipient, AgentStatus::Working);
        });
        self.scroll_state.scroll_to(f32::MAX.into_pixels());
        ctx.notify();

        let model_handle = self.model.clone();
        let spoken_snapshot = spoken.clone();
        let trigger_for_peers = trigger.clone();
        ctx.spawn(run_agent_cli(prompt), move |me, reply, ctx| {
            // 回复落地：成员回到「等待」，内容追加进群消息流
            ctx.update_model(&model_handle, |m, _| {
                m.set_member_status(&recipient, AgentStatus::Waiting);
                if let Some(reply) = &reply {
                    m.push_agent_reply(&recipient, reply.clone());
                }
                m.save();
            });
            me.scroll_state.scroll_to(f32::MAX.into_pixels());

            // 从回复里解析 @其他成员，触发对方在群里发言（agent 间互发消息）
            let mut peers: Vec<String> = Vec::new();
            if let Some(reply) = &reply {
                if depth < MAX_PEER_HOPS {
                    let model = me.model.as_ref(ctx);
                    for name in cute_agent_group::parse_mentions(reply) {
                        if let Some(peer_id) = model.resolve_recipient(&name) {
                            if peer_id != recipient
                                && !spoken_snapshot.contains(&peer_id)
                                && !peers.contains(&peer_id)
                            {
                                peers.push(peer_id);
                            }
                        }
                    }
                }
            }

            if peers.is_empty() {
                ctx.notify();
            } else {
                // 先把本批 peer 全部记进 spoken，避免 peer 之间互相 @ 造成重复触发
                let mut next_spoken = spoken_snapshot.clone();
                next_spoken.extend(peers.iter().cloned());

                // 每个被 @ 的成员各起一个回合，prompt 里带上触发它的消息
                for peer in peers {
                    let peer_trigger = format!(
                        "{trigger_for_peers}\n\n（上一条群消息来自 {recipient}，它 @ 了你，请针对它的内容回应）"
                    );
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
    /// 协调者用 accent 色，worker 用 surface_2 描边色，用户用 accent 的柔和变体。
    fn render_avatar(initial: char, is_user: bool, is_coordinator: bool, app: &AppContext) -> Box<dyn Element> {
        let theme = Appearance::as_ref(app).theme();
        let (bg, fg) = if is_user {
            (theme.accent(), theme.background())
        } else if is_coordinator {
            (theme.accent(), theme.background())
        } else {
            (theme.surface_2(), theme.foreground())
        };

        // 头像内容（首字母）在圆形内居中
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

        ConstrainedBox::new(
            Container::new(centered)
                .with_background(bg)
                .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
                .finish(),
        )
        .with_width(AVATAR_SIZE)
        .with_height(AVATAR_SIZE)
        .finish()
    }

    /// 渲染单条消息：头像 + (名字 + 气泡) 的行布局。
    fn render_message(&self, msg: &cute_agent_group::GroupMessage, app: &AppContext) -> Box<dyn Element> {
        let theme = Appearance::as_ref(app).theme();
        let group = &self.model.as_ref(app).group;

        let (is_user, is_coordinator, initial, name_label) = match &msg.sender {
            MessageSender::User => (true, false, 'U', "You".to_string()),
            MessageSender::Agent(id) => {
                let member = group.find_member_by_id(id);
                let name = member.map(|m| m.name.clone()).unwrap_or_else(|| id.clone());
                let is_coordinator = member
                    .map(|m| matches!(m.role, AgentRole::Coordinator))
                    .unwrap_or(false);
                let initial = name.chars().next().unwrap_or('A');
                // 名字行显示：name · 角色标题 · harness，让每个 agent 的身份一目了然。
                let title = self.model.as_ref(app).member_title(id);
                let harness = member
                    .map(|m| m.harness_type.clone())
                    .unwrap_or_else(|| "claude".to_string());
                let label = format!("{name} · {title} · {harness}");
                (false, is_coordinator, initial, label)
            }
            MessageSender::System => (false, false, 'S', "System".to_string()),
        };

        let avatar = Self::render_avatar(initial, is_user, is_coordinator, app);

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
                Text::new_inline(Cow::Borrowed("Members"), FamilyId(0), NAME_FONT_SIZE)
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
            let avatar = Self::render_avatar(initial, false, is_coordinator, app);

            let is_working = matches!(member.status, AgentStatus::Working | AgentStatus::Spawning);
            let status_color = match member.status {
                AgentStatus::Working | AgentStatus::Spawning => theme.accent(),
                AgentStatus::Done => theme.foreground(),
                AgentStatus::Waiting => theme.sub_text_color(theme.background()),
                AgentStatus::Blocked | AgentStatus::Failed => theme.accent(),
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

            // 角色标题（协调者 / 产品经理 / 前端工程师 ...）+ harness 标识（claude）
            let title = self.model.as_ref(app).member_title(&member.member_id);
            let harness = self.model.as_ref(app).harness_of(&member.member_id);
            let subtitle = if is_working {
                format!("{title} · {harness} · 工作中…")
            } else {
                format!("{title} · {harness}")
            };
            let subtitle_color = if is_working {
                theme.accent()
            } else {
                theme.sub_text_color(theme.background())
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

            let member_row = Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(Container::new(avatar).with_margin_right(8.).finish())
                .with_child(info_column)
                .with_child(
                    Container::new(status_dot).with_margin_left(6.).finish(),
                );

            // 点击成员 → 把 @成员名 插入输入框（IM 式直接 @）。
            let member_id = member.member_id.clone();
            let clickable_row = EventHandler::new(member_row.finish())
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

        Container::new(column.finish())
            .with_padding(Padding::uniform(12.))
            .with_background(theme.surface_1())
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.)))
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
                ctx.update_model(&self.model, |m, _| {
                    m.send_user_message();
                });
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
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let model = self.model.as_ref(app);
        let group = &model.group;

        // 主容器：Flex column，填满 pane
        let mut main_layout = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_main_axis_size(MainAxisSize::Max);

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
                Container::new(self.render_members_sidebar(app))
                    .with_margin_left(0.)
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

/// 调用本地真实 agent CLI（claude -p）获取回复。
///
/// 这里不用模板/模拟，而是把构造好的提示词交给真实的 Claude Code CLI 执行，
/// 因此每个成员的回复都来自真实模型推理。
async fn run_agent_cli(prompt: String) -> Option<String> {
    use crate::pane_group::pane::agent_group_model::WORKSPACE_DIR;
    use std::process::Stdio;
    use tokio::process::Command;

    // 把工作目录固定到 code-projects，让 agent 能真实读写工程代码。
    // claude CLI 没有 --cwd 参数，用 Command::current_dir 让进程以该目录为 cwd 启动。
    //
    // --permission-mode bypassPermissions：群里的 agent 需要真正调用 cwork 技能
    // （技能内部会读写文件、跑命令），非交互模式下无法回答权限弹窗，因此这里显式放行。
    // 注意：这会让 agent 在 code-projects 目录下可自由执行命令，属于本机开发工具的使用场景。
    let output = Command::new("claude")
        .arg("-p")
        .arg("--permission-mode")
        .arg("bypassPermissions")
        .arg(&prompt)
        .current_dir(WORKSPACE_DIR)
        .stdin(Stdio::null())
        .output();

    // agent 可能真正执行 cwork 技能（读写代码、跑命令），耗时较长，给 10 分钟上限。
    match tokio::time::timeout(std::time::Duration::from_secs(600), output).await {
        Ok(Ok(out)) => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !text.is_empty() {
                Some(text)
            } else {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                Some(if err.is_empty() {
                    "（agent 没有返回内容）".to_string()
                } else {
                    format!("⚠️ agent 执行失败：{err}")
                })
            }
        }
        Ok(Err(e)) => Some(format!("⚠️ 无法启动 claude CLI：{e}")),
        Err(_) => Some("⚠️ agent 响应超时（600s）".to_string()),
    }
}
