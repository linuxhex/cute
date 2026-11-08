//! Agent 侧边栏视图 - 类似 OpenBot 的频道列表
//!
//! 展示可用的 agent/会话列表，用户可以：
//! - 查看每个 agent 的头像、名称、最后消息时间、预览
//! - 点击 agent 切换到该会话
//! - 在选中的 agent 下创建新会话（按钮在顶部 harness 下新建）
//!
//! 数据来自 `AgentConversationsModel`（真实 agent 会话），不再使用示例数据。

use std::collections::HashMap;

use cute_cli::agent::Harness;
use cuteui::elements::{
    ClippedScrollStateHandle, ClippedScrollable, Container,
    CornerRadius, CrossAxisAlignment, Element, Flex, Hoverable, MainAxisAlignment,
    MainAxisSize, MouseStateHandle, ParentElement, Radius, ScrollbarWidth, Shrinkable, Text,
};
use cuteui::platform::Cursor;
use cuteui::{
    AppContext, Entity, SingletonEntity, TypedActionView, View, ViewContext,
};
use pathfinder_color::ColorU;

use crate::ai::agent_conversations_model::{
    AgentConversationEntry, AgentConversationEntryId, AgentConversationsModel,
    AgentConversationNavigationSubject, AgentManagementFilters, ArtifactFilter, CreatedOnFilter,
    CreatorFilter, OwnerFilter, SourceFilter, StatusFilter,
};
use crate::appearance::Appearance;
use crate::terminal::cli_agent::CLIAgent;
use crate::workspace::action::WorkspaceAction;

/// Agent 侧边栏视图动作
#[derive(Clone, Debug)]
pub enum AgentSidebarAction {
    /// 点击了某个 agent / 会话条目
    SelectAgent {
        entry_id: AgentConversationEntryId,
    },
    /// 创建新会话
    NewConversation,
}

/// Agent 条目数据（从 AgentConversationsModel 映射而来）
#[derive(Clone, Debug)]
pub struct AgentEntry {
    pub entry_id: AgentConversationEntryId,
    pub name: String,
    pub avatar_color: ColorU,
    pub last_message_time: Option<i64>,
    pub last_message_preview: Option<String>,
    pub is_active: bool,
    pub unread_count: usize,
}

/// Agent 侧边栏视图
pub struct AgentSidebarView {
    pub agents: Vec<AgentEntry>,
    pub scroll_state: ClippedScrollStateHandle,
    pub item_mouse_states: HashMap<AgentConversationEntryId, MouseStateHandle>,
    pub new_button_mouse_state: MouseStateHandle,
    pub selected_entry_id: Option<AgentConversationEntryId>,
}

impl AgentSidebarView {
    pub fn new() -> Self {
        Self {
            agents: Vec::new(),
            scroll_state: ClippedScrollStateHandle::default(),
            item_mouse_states: HashMap::new(),
            new_button_mouse_state: MouseStateHandle::default(),
            selected_entry_id: None,
        }
    }

    /// 从 AgentConversationsModel 加载真实的 agent 会话列表
    pub fn load_agents(&mut self, ctx: &AppContext) {
        let model = AgentConversationsModel::as_ref(ctx);
        let entries = model.get_entries(
            &AgentManagementFilters {
                owners: OwnerFilter::PersonalOnly,
                status: StatusFilter::All,
                source: SourceFilter::All,
                created_on: CreatedOnFilter::All,
                creator: CreatorFilter::All,
                artifact: ArtifactFilter::All,
                environment: Default::default(),
                harness: Default::default(),
            },
            ctx,
        );

        self.agents = entries
            .into_iter()
            .filter(|entry| entry.capabilities.can_open)
            .map(|entry| Self::entry_to_agent_entry(entry))
            .collect();
    }

    fn entry_to_agent_entry(
        entry: AgentConversationEntry,
    ) -> AgentEntry {
        let harness = entry.display.harness;
        let avatar_color = harness_color(harness);
        let name = entry
            .display
            .title
            .clone();
        let preview = entry.display.initial_query.clone();
        let last_updated = entry.display.last_updated;
        let last_message_time = Some(last_updated.timestamp_millis());
        let entry_id = entry.id;

        AgentEntry {
            entry_id,
            name,
            avatar_color,
            last_message_time,
            last_message_preview: preview,
            is_active: false,
            unread_count: 0,
        }
    }

    fn render_agent_item(
        &self,
        agent: &AgentEntry,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let time_text = agent
            .last_message_time
            .map(|ts| format_time_ago(now_ms().saturating_sub(ts as u64)))
            .unwrap_or_default();

        let preview_text = agent.last_message_preview.clone().unwrap_or_default();

        let entry_id = agent.entry_id;
        let agent_name = agent.name.clone();
        let agent_name_first_char = agent
            .name
            .chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "?".to_string());
        let avatar_color = agent.avatar_color;
        let is_active = Some(entry_id) == self.selected_entry_id
            || agent.is_active;

        // Create the row outside the closure so Text elements live long enough
        // Text::new_inline takes impl Into<Cow<'static, str>>, so we pass owned Strings
        let row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(12.0)
            .with_child(
                Container::new(
                    Flex::row()
                        .with_main_axis_alignment(MainAxisAlignment::Center)
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_child(
                            Text::new_inline(
                                agent_name_first_char.clone(),
                                font_family,
                                font_size,
                            )
                            .with_color(ColorU::white().into())
                            .finish(),
                        )
                        .finish(),
                )
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
                .with_background(cuteui::elements::Fill::Solid(avatar_color))
                .finish(),
            )
            .with_child(
                Flex::column()
                    .with_cross_axis_alignment(CrossAxisAlignment::Start)
                    .with_spacing(2.0)
                    .with_child(
                        Flex::row()
                            .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                            .with_child(
                                Text::new_inline(
                                    agent_name.clone(),
                                    font_family,
                                    font_size,
                                )
                                .with_color(theme.main_text_color(theme.background()).into())
                                .finish(),
                            )
                            .with_child(
                                Flex::row()
                                    .with_spacing(8.0)
                                    .with_child(
                                        Text::new_inline(
                                            time_text.clone(),
                                            font_family,
                                            font_size - 2.0,
                                        )
                                        .with_color(theme.sub_text_color(theme.background()).into())
                                        .finish(),
                                    )
                                    .with_child(
                                        // 设置按钮
                                        Container::new(
                                            Text::new_inline("⚙", font_family, font_size - 1.0)
                                                .with_color(theme.sub_text_color(theme.background()).into())
                                                .finish(),
                                        )
                                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.0)))
                                        .with_uniform_padding(4.0)
                                        .finish(),
                                    )
                                    .finish(),
                            )
                            .finish(),
                    )
                    .with_child(
                        Text::new_inline(
                            preview_text.clone(),
                            font_family,
                            font_size - 1.0,
                        )
                        .with_color(theme.sub_text_color(theme.background()).into())
                        .finish(),
                    )
                    .finish(),
            )
            .finish();

        Hoverable::new(
            self.item_mouse_states
                .get(&agent.entry_id)
                .cloned()
                .unwrap_or_default(),
            move |_| {
                let mut container = Container::new(row)
                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                    .with_horizontal_padding(8.0)
                    .with_vertical_padding(8.0);
                if is_active {
                    container = container.with_background(theme.surface_overlay_1());
                }
                container.finish()
            },
        )
        .on_click(move |ctx, _, _| {
            log::info!("Agent sidebar: selected entry {:?}", entry_id);
            ctx.dispatch_typed_action(AgentSidebarAction::SelectAgent { entry_id });
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }

    fn render_new_conversation_button(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        Hoverable::new(self.new_button_mouse_state.clone(), move |_| {
            Container::new(
                Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_spacing(8.0)
                    .with_child(
                        Container::new(
                            Flex::row()
                                .with_main_axis_alignment(MainAxisAlignment::Center)
                                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                .with_child(
                                    Text::new_inline(
                                        "+",
                                        font_family,
                                        font_size + 2.0,
                                    )
                                    .with_color(ColorU::white().into())
                                    .finish(),
                                )
                                .finish(),
                        )
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
                        .with_background(theme.accent())
                        .finish(),
                    )
                    .with_child(
                        Text::new_inline(
                            "新会话",
                            font_family,
                            font_size,
                        )
                        .with_color(theme.main_text_color(theme.background()).into())
                        .finish(),
                    )
                    .finish(),
            )
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
            .with_horizontal_padding(8.0)
            .with_vertical_padding(8.0)
            .with_background(theme.surface_overlay_1())
            .finish()
        })
        .on_click(|ctx, _, _| {
            log::info!("Agent sidebar: new conversation requested");
            ctx.dispatch_typed_action(AgentSidebarAction::NewConversation);
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }
}

impl View for AgentSidebarView {
    fn ui_name() -> &'static str {
        "AgentSidebarView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let scrollable_agents = ClippedScrollable::vertical(
            self.scroll_state.clone(),
            Flex::column()
                .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
                .with_spacing(4.0)
                .with_children(
                    self.agents
                        .iter()
                        .map(|agent| self.render_agent_item(agent, app))
                        .collect::<Vec<_>>(),
                )
                .finish(),
            ScrollbarWidth::Custom(4.0),
            theme.nonactive_ui_detail().into(),
            theme.active_ui_detail().into(),
            cuteui::elements::Fill::None,
        )
        .with_overlayed_scrollbar()
        .finish();

        let content = Flex::column()
            .with_main_axis_size(MainAxisSize::Max)
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_spacing(8.0)
            .with_child(
                // 标题栏
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(
                        Text::new_inline(
                            "Agent",
                            font_family,
                            font_size + 1.0,
                        )
                        .with_color(theme.main_text_color(theme.background()).into())
                        .finish(),
                    )
                    .with_child(
                        // 设置按钮
                        Container::new(
                            Flex::row()
                                .with_main_axis_alignment(MainAxisAlignment::Center)
                                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                .with_child(
                                    Text::new_inline(
                                        "⚙",
                                        font_family,
                                        font_size,
                                    )
                                    .with_color(theme.sub_text_color(theme.background()).into())
                                    .finish(),
                                )
                                .finish(),
                        )
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.0)))
                        .finish(),
                    )
                    .finish(),
            )
            .with_child(Shrinkable::new(1.0, scrollable_agents).finish())
            .with_child(self.render_new_conversation_button(app))
            .finish();

        Container::new(content)
            .with_background(theme.surface_1())
            .with_horizontal_padding(8.0)
            .with_vertical_padding(8.0)
            .finish()
    }
}

impl Entity for AgentSidebarView {
    type Event = AgentSidebarAction;
}

impl SingletonEntity for AgentSidebarView {}

impl TypedActionView for AgentSidebarView {
    type Action = AgentSidebarAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            AgentSidebarAction::SelectAgent { entry_id } => {
                log::info!("Agent sidebar: navigating to entry {:?}", entry_id);
                self.selected_entry_id = Some(*entry_id);
                // 导航到选中的会话
                if let Some(open_action) = AgentConversationsModel::resolve_open_action(
                    AgentConversationNavigationSubject::Entry(*entry_id),
                    None,
                    ctx,
                ) {
                    ctx.dispatch_global_action("root_view:workspace_action", open_action);
                }
            }
            AgentSidebarAction::NewConversation => {
                log::info!("Agent sidebar: new conversation requested");
                // 在当前 harness 下新建会话（类似 OpenBot 点击 + 号）
                ctx.dispatch_global_action(
                    "root_view:workspace_action",
                    WorkspaceAction::AddAgentTab,
                );
            }
        }
        ctx.notify();
    }
}

// 工具函数

/// 根据 harness 返回品牌色，用于头像背景
fn harness_color(harness: Option<Harness>) -> ColorU {
    match harness.and_then(CLIAgent::from_harness) {
        Some(agent) => agent.brand_color().unwrap_or_else(|| {
            ColorU::new(128, 128, 128, 255)
        }),
        None => ColorU::new(128, 128, 128, 255),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn format_time_ago(ms: u64) -> String {
    let seconds = ms / 1000;
    let minutes = seconds / 60;
    let hours = minutes / 60;
    let days = hours / 24;

    if days > 0 {
        format!("{}天前", days)
    } else if hours > 0 {
        format!("{}小时前", hours)
    } else if minutes > 0 {
        format!("{}分钟前", minutes)
    } else {
        "刚刚".to_string()
    }
}
