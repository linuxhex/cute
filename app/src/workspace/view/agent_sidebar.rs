//! Agent 侧边栏视图 - 类似 OpenBot 的频道列表
//!
//! 展示 agent 工作群列表，用户可以：
//! - 查看每个工作群的名称、成员数、最后活跃时间
//! - 点击工作群切换到该群的对话视图
//! - 创建新的工作群
//!
//! 数据来自本地存储的 agent_groups 目录下的 JSON 文件。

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

use crate::appearance::Appearance;
use crate::terminal::cli_agent::CLIAgent;
use crate::ui_components::avatar::{Avatar, AvatarContent};
use crate::workspace::action::WorkspaceAction;
use cuteui::ui_components::components::UiComponentStyles;
use cuteui::ui_components::components::UiComponent;

/// Agent 侧边栏视图动作
#[derive(Clone, Debug)]
pub enum AgentSidebarAction {
    /// 点击了某个工作群条目
    SelectAgent {
        entry_id: String, // group name
    },
    /// 创建新工作群
    NewConversation,
    /// 搜索查询变更
    SearchQueryChanged(String),
}

/// Agent 工作群条目数据
#[derive(Clone, Debug)]
pub struct AgentEntry {
    pub entry_id: String, // group name as ID
    pub name: String,
    pub avatar_color: ColorU,
    pub last_message_time: Option<i64>,
    pub last_message_preview: Option<String>,
    pub is_active: bool,
    pub member_count: usize, // 群成员数
}

/// Agent 侧边栏视图
pub struct AgentSidebarView {
    pub agents: Vec<AgentEntry>,
    pub scroll_state: ClippedScrollStateHandle,
    pub item_mouse_states: HashMap<String, MouseStateHandle>,
    pub new_button_mouse_state: MouseStateHandle,
    pub selected_entry_id: Option<String>,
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

    /// 从本地 agent_groups 目录加载工作群列表
    pub fn load_agents(&mut self, _ctx: &AppContext) {
        use std::fs;

        let groups_dir = cute_core::paths::data_dir().join("agent_groups");

        // 如果目录不存在，返回空列表
        if !groups_dir.exists() {
            self.agents = Vec::new();
            return;
        }

        // 扫描目录下的所有 .json 文件
        let mut groups = Vec::new();
        if let Ok(entries) = fs::read_dir(&groups_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("json") {
                    // 读取文件内容解析群名
                    if let Ok(content) = fs::read_to_string(&path) {
                        if let Ok(group) = serde_json::from_str::<serde_json::Value>(&content) {
                            let name = group.get("name")
                                .and_then(|n| n.as_str())
                                .unwrap_or("Unknown Group")
                                .to_string();

                            let member_count = group.get("members")
                                .and_then(|m| m.as_object())
                                .map(|m| m.len())
                                .unwrap_or(0);

                            // 从文件名生成稳定的颜色
                            let file_stem = path.file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("default");
                            // 简单的颜色哈希
                            let hash = file_stem.bytes().fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
                            let colors = vec![
                                ColorU::new(99, 102, 241, 255),   // Indigo
                                ColorU::new(236, 72, 153, 255),   // Pink
                                ColorU::new(34, 197, 94, 255),    // Green
                                ColorU::new(251, 146, 60, 255),   // Orange
                                ColorU::new(59, 130, 246, 255),   // Blue
                                ColorU::new(168, 85, 247, 255),   // Purple
                            ];
                            let avatar_color = colors[(hash as usize) % colors.len()];

                            // 获取文件修改时间作为最后活跃时间
                            let last_message_time = fs::metadata(&path)
                                .ok()
                                .and_then(|m| m.modified().ok())
                                .map(|t| t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as i64);

                            groups.push(AgentEntry {
                                entry_id: file_stem.to_string(),
                                name,
                                avatar_color,
                                last_message_time,
                                last_message_preview: Some(format!("{} 个成员", member_count)),
                                is_active: false,
                                member_count,
                            });
                        }
                    }
                }
            }
        }

        // 按最后活跃时间排序（最新的在前）
        groups.sort_by(|a, b| b.last_message_time.cmp(&a.last_message_time));

        self.agents = groups;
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

        let entry_id = agent.entry_id.clone();
        let agent_name = agent.name.clone();
        let avatar_color = agent.avatar_color;
        let is_active = Some(&entry_id) == self.selected_entry_id.as_ref()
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

        // 成员数徽章
        let member_badge = if agent.member_count > 0 {
            let count_text = if agent.member_count > 99 {
                "99+".to_string()
            } else {
                agent.member_count.to_string()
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
                member_badge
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
        .on_click({
            let entry_id = entry_id.clone();
            move |ctx, _, _| {
                log::info!("Agent sidebar: selected entry {:?}", entry_id);
                ctx.dispatch_typed_action(AgentSidebarAction::SelectAgent { entry_id: entry_id.clone() });
            }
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
            log::info!("Agent sidebar: create agent requested");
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
                log::info!("Agent sidebar: selecting group {:?}", entry_id);
                self.selected_entry_id = Some(entry_id.clone());
                // 事件通过 Entity trait 的 Event 机制传递给 left_panel
            }
            AgentSidebarAction::NewConversation => {
                log::info!("Agent sidebar: create agent group requested");
                // 创建新的工作群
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
