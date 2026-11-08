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
    Border, ClippedScrollStateHandle, ClippedScrollable, Container,
    CornerRadius, CrossAxisAlignment, Element, Empty, Flex, Hoverable, MainAxisAlignment,
    MainAxisSize, MouseStateHandle, ParentElement, Radius, ScrollbarWidth, Shrinkable, Stack, Text,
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
use crate::ui_components::avatar::{Avatar, AvatarContent};
use crate::workspace::action::WorkspaceAction;
use cuteui::ui_components::components::UiComponentStyles;
use cuteui::ui_components::components::UiComponent;

/// Agent 侧边栏视图动作
#[derive(Clone, Debug)]
pub enum AgentSidebarAction {
    /// 点击了某个 agent / 会话条目
    SelectAgent {
        entry_id: AgentConversationEntryId,
    },
    /// 创建新会话
    NewConversation,
    /// 搜索查询变更
    SearchQueryChanged(String),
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
    pub search_query: String,
}

impl AgentSidebarView {
    pub fn new() -> Self {
        Self {
            agents: Vec::new(),
            scroll_state: ClippedScrollStateHandle::default(),
            item_mouse_states: HashMap::new(),
            new_button_mouse_state: MouseStateHandle::default(),
            selected_entry_id: None,
            search_query: String::new(),
        }
    }

    /// 获取过滤后的 agent 列表（根据搜索查询）
    fn filtered_agents(&self) -> Vec<&AgentEntry> {
        if self.search_query.trim().is_empty() {
            return self.agents.iter().collect();
        }

        let query = self.search_query.to_lowercase();
        self.agents
            .iter()
            .filter(|agent| {
                agent.name.to_lowercase().contains(&query)
                    || agent
                        .last_message_preview
                        .as_ref()
                        .map(|p| p.to_lowercase().contains(&query))
                        .unwrap_or(false)
            })
            .collect()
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
        let avatar_color = agent.avatar_color;
        let is_active = Some(entry_id) == self.selected_entry_id
            || agent.is_active;

        // 使用 Avatar 组件渲染头像（带品牌色背景的首字母）
        let avatar = Avatar::new(
            AvatarContent::DisplayName(agent_name.clone()),
            UiComponentStyles {
                height: Some(32.0),
                width: Some(32.0),
                border_radius: Some(CornerRadius::with_all(Radius::Pixels(16.0))),
                background: Some(cuteui::elements::Fill::Solid(avatar_color)),
                font_color: Some(ColorU::white()),
                ..Default::default()
            },
        ).build().finish();

        // 状态指示器（在线/离线绿点）
        let status_dot = Container::new(Empty::new().finish())
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.0)))
            .with_background(if agent.is_active {
                cuteui::elements::Fill::Solid(ColorU::new(34, 197, 94, 255)) // green-500
            } else {
                cuteui::elements::Fill::Solid(ColorU::new(156, 163, 175, 255)) // gray-400
            })
            .with_border(Border::all(1.5).with_border_fill(theme.background()))
            .finish();

        // 未读计数徽章
        let unread_badge = if agent.unread_count > 0 {
            let count_text = if agent.unread_count > 99 {
                "99+".to_string()
            } else {
                agent.unread_count.to_string()
            };
            Container::new(
                Text::new_inline(
                    count_text,
                    font_family,
                    font_size - 3.0,
                )
                .with_color(ColorU::white().into())
                .finish(),
            )
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
            .with_background(theme.accent())
            .with_horizontal_padding(4.0)
            .with_vertical_padding(2.0)
            .finish()
        } else {
            Empty::new().finish()
        };

        // Create the row outside the closure so Text elements live long enough
        // Text::new_inline takes impl Into<Cow<'static, str>>, so we pass owned Strings
        let row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(12.0)
            .with_child(
                // 头像 + 状态指示器
                cuteui::elements::Stack::new()
                    .with_child(avatar)
                    .with_child(status_dot)
                    .finish()
            )
            .with_child(
                // 未读徽章
                unread_badge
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

    fn render_search_box(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let search_text = if self.search_query.is_empty() {
            "搜索 Agent...".to_string()
        } else {
            self.search_query.clone()
        };

        Container::new(
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(8.0)
                .with_child(
                    Text::new_inline("🔍", font_family, font_size)
                        .with_color(theme.sub_text_color(theme.background()).into())
                        .finish(),
                )
                .with_child(
                    Text::new_inline(
                        search_text,
                        font_family,
                        font_size,
                    )
                    .with_color(if self.search_query.is_empty() {
                        theme.sub_text_color(theme.background()).into()
                    } else {
                        theme.main_text_color(theme.background()).into()
                    })
                    .finish(),
                )
                .finish(),
        )
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
        .with_background(theme.surface_overlay_1())
        .with_horizontal_padding(8.0)
        .with_vertical_padding(6.0)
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
                            "创建 Agent",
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

    fn render_empty_state(&self, app: &AppContext, search_query: &str) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let message = if search_query.trim().is_empty() {
            "暂无 Agent"
        } else {
            "未找到匹配的 Agent"
        };

        let sub_message = if search_query.trim().is_empty() {
            "点击下方按钮创建新会话"
        } else {
            "尝试其他关键词"
        };

        Container::new(
            Flex::column()
                .with_main_axis_alignment(MainAxisAlignment::Center)
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(12.0)
                .with_child(
                    Text::new_inline("🔍", font_family, font_size + 8.0)
                        .with_color(theme.sub_text_color(theme.background()).into())
                        .finish(),
                )
                .with_child(
                    Text::new_inline(message, font_family, font_size)
                        .with_color(theme.main_text_color(theme.background()).into())
                        .finish(),
                )
                .with_child(
                    Text::new_inline(sub_message, font_family, font_size - 1.0)
                        .with_color(theme.sub_text_color(theme.background()).into())
                        .finish(),
                )
                // 空状态也显示创建按钮
                .with_child(self.render_new_conversation_button(app))
                .finish(),
        )
        .with_vertical_padding(40.0)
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

        // 搜索输入框
        let search_box = self.render_search_box(app);

        let filtered = self.filtered_agents();

        // 空状态提示（搜索无结果时）
        let content = if filtered.is_empty() {
            self.render_empty_state(app, &self.search_query)
        } else {
            let scrollable_agents = ClippedScrollable::vertical(
                self.scroll_state.clone(),
                Flex::column()
                    .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .with_spacing(4.0)
                    .with_children(
                        filtered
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

            Flex::column()
                .with_main_axis_size(MainAxisSize::Max)
                .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
                .with_spacing(8.0)
                .with_child(
                    // 标题栏 + agent 计数
                    Flex::row()
                        .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_child(
                            Flex::row()
                                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                .with_spacing(8.0)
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
                                    // 计数徽章
                                    Container::new(
                                        Text::new_inline(
                                            format!("{}/{}", filtered.len(), self.agents.len()),
                                            font_family,
                                            font_size - 2.0,
                                        )
                                        .with_color(theme.sub_text_color(theme.background()).into())
                                        .finish(),
                                    )
                                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
                                    .with_background(theme.surface_overlay_1())
                                    .with_horizontal_padding(6.0)
                                    .with_vertical_padding(2.0)
                                    .finish(),
                                )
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
                .with_child(search_box)
                .with_child(Shrinkable::new(1.0, scrollable_agents).finish())
                .with_child(self.render_new_conversation_button(app))
                .finish()
        };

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
            AgentSidebarAction::SearchQueryChanged(query) => {
                log::info!("Agent sidebar: search query changed to {:?}", query);
                self.search_query = query.clone();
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
