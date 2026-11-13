//! Agent 侧边栏视图 - 显示单个 Agent 列表（左侧面板）
//!
//! 展示独立的 agent 列表，用户可以：
//! - 查看每个 agent 的名称、状态、未读消息数
//! - 点击 agent 展开查看该 agent 下的会话列表
//! - 在 agent 下创建新的会话
//!
//! 数据来自本地 agents 目录下的 JSON 文件。

use std::collections::HashMap;

use cuteui::elements::{
    ClippedScrollStateHandle, ClippedScrollable, Container, CornerRadius, CrossAxisAlignment,
    Element, Empty, Fill, Flex, Hoverable, MainAxisAlignment, MainAxisSize, MouseStateHandle,
    ParentElement, Radius, ScrollbarWidth, Shrinkable, Text,
};
use cuteui::platform::Cursor;
use cuteui::ui_components::components::{UiComponent, UiComponentStyles};
use cuteui::ui_components::text_input::TextInput;
use cuteui::{
    AppContext, Entity, SingletonEntity, TypedActionView, View, ViewContext, ViewHandle,
};
use pathfinder_color::ColorU;

use crate::appearance::Appearance;
use crate::editor::{EditorView, SingleLineEditorOptions, TextOptions};
use crate::ui_components::avatar::{Avatar, AvatarContent};

/// Agent 状态 —— **渲染投影**，不是数据源。
///
/// 权威是名册的两条轴：后端可用性 `AgentAvailability` 与活模型运行态 `RuntimeState`
/// （F2a/F2b）。此前这里只有一个与 crate 同名、值域零交集的枚举，
/// 且唯一生产者只会返回 `Idle/Error/Offline` —— `Online`、`Working` 是**永不可达的死分支**，
/// 图例上有、屏上永远不会出现。现在两条轴合成一个渲染态，`Working` 可被真正点亮。
#[derive(Clone, Debug, PartialEq)]
pub enum AgentStatus {
    /// 空闲待命（可用，但当前没有回合在跑）
    Idle,
    /// 工作中 - 蓝色（来自活模型，存档里读不到）
    Working,
    /// 需登录 - 红色
    NeedsAuth,
    /// 后端未安装 - 深灰
    Offline,
    /// 未绑定后端 - 灰色（既不该说"离线"也不该说"能跑"）
    Unconfigured,
}

impl AgentStatus {
    /// 两条权威轴 → 一个渲染态。运行态优先（正在干活比"装没装"更该被看见）。
    pub fn from_roster(
        availability: crate::workspace::roster::AgentAvailability,
        runtime: crate::workspace::roster::RuntimeState,
    ) -> Self {
        use crate::workspace::roster::{AgentAvailability as A, RuntimeState as R};
        if runtime == R::Running {
            return Self::Working;
        }
        match availability {
            A::Ready => Self::Idle,
            A::NeedsAuth => Self::NeedsAuth,
            A::Missing => Self::Offline,
            A::Unknown => Self::Unconfigured,
        }
    }

    /// 状态文案（单点定义）。渲染处不许再各写一份 `match`——
    /// 此前文案在两个函数里各硬编码一遍，其中一个是死代码，改口径时必然漂移。
    pub fn label(&self) -> &'static str {
        match self {
            Self::Idle => "空闲",
            Self::Working => "运行中",
            Self::NeedsAuth => "需登录",
            Self::Offline => "后端未安装",
            Self::Unconfigured => "未选后端",
        }
    }

    /// 状态点颜色（单点定义）。
    pub fn color(&self) -> pathfinder_color::ColorU {
        use pathfinder_color::ColorU;
        match self {
            // 可用但没在跑：中性灰，不谎报"在线"。
            Self::Idle => ColorU::new(156, 163, 175, 255),
            Self::Working => ColorU::new(59, 130, 246, 255),
            // 需要用户处理（去登录）→ 红色警示。
            Self::NeedsAuth => ColorU::new(239, 68, 68, 255),
            Self::Offline => ColorU::new(107, 114, 128, 255),
            Self::Unconfigured => ColorU::new(156, 163, 175, 255),
        }
    }
}

/// Agent 侧边栏视图动作
#[derive(Clone, Debug)]
pub enum AgentSidebarAction {
    /// 选中某个 agent → 打开与该 agent 的单聊会话
    SelectAgent {
        agent_id: String,
    },
    /// 创建新 Agent
    NewAgent,
    /// 搜索查询变更
    SearchQueryChanged(String),
    /// 右键菜单操作
    ContextMenuAction(AgentContextMenuAction),
}
// U2b 删除的三个 action：`ToggleAgent` / `SelectConversation` / `NewConversation`。
// 它们的唯一派发点位于 `render_conversation_list` 与
// `render_new_conversation_button_for_agent`，而这两个函数从未被 `render` 调用；
// 且 `NewConversation`/`SelectConversation` 的处理里派的是通用 `AddAgentTab`，
// 既不携带 agent_id 也不携带 conversation_id —— 属"看起来能用、实则空转"的半成品，
// 按用户决定（左栏只做 agent 列表）整体移除，而不是留着误导后续维护。

/// Agent 右键菜单操作
#[derive(Clone, Debug)]
pub enum AgentContextMenuAction {
    /// 显示右键菜单。`position` 是右键处的**指针坐标**（U4）：
    /// 菜单归父级 LeftPanelView 持有，父级需据此把菜单弹到光标处，
    /// 而不是像以前那样写死在窗口左上角。
    ShowMenu {
        agent_id: String,
        position: (f32, f32),
    },
    /// 新建 Agent
    NewAgent,
    /// 编辑 Agent
    EditAgent { agent_id: String },
    /// 删除 Agent
    DeleteAgent { agent_id: String },
    // C1：原 `OpenSettings`（菜单"设置"项 + 空壳 handler）已删除——
    // 它承诺打开设置却只 log+选中（R-3 撒谎菜单项），且与「编辑 Agent」重叠。
    // agent 高阶配置（tools/memory_enabled/memory_limit）现归**单聊会话 tab 的设置条**。
}

/// 会话条目数据
/// Agent 条目数据
///
/// U2b 删掉的字段与理由（都是"有写无读"或"源已死"，留着就是假状态）：
/// - `conversations`：来自 `agents/{id}/conversations/`，而 `ConversationStorage::save`
///   全仓零调用 → 恒空。
/// - `unread_count`：原先 = 各会话 unread 之和，而每个加数都写死 0 → 恒 0，且 agent 行
///   根本不渲染徽章。
/// - `last_message_preview`：写死 None，无任何读取点；消息真源在群档 `AgentGroup.messages`。
#[derive(Clone, Debug)]
pub struct AgentEntry {
    pub agent_id: String,
    pub name: String,
    pub description: Option<String>,
    pub avatar_color: ColorU,
    pub status: AgentStatus,
    pub last_message_time: Option<i64>,
    /// 绑定的后端 id（`AgentConfig.model`）。图标用它选品牌 logo（条目 4）：
    /// 有对应 logo 就显示真实 CLI 品牌，没有才回退首字母色块。
    pub backend_id: String,
}

/// Agent 侧边栏视图
pub struct AgentSidebarView {
    pub agents: Vec<AgentEntry>,
    pub scroll_state: ClippedScrollStateHandle,
    pub item_mouse_states: HashMap<String, MouseStateHandle>,
    pub new_button_mouse_state: MouseStateHandle,
    pub selected_agent_id: Option<String>,
    pub search_query: String,
    pub search_editor: ViewHandle<EditorView>,
}
// U2b：`ConversationEntry` 结构体与 `expanded_agents` 字段一并删除 ——
// 左栏只做 agent 列表（用户决定），不存在"展开看会话"这套交互。

impl AgentSidebarView {
    pub fn new(ctx: &mut ViewContext<Self>) -> Self {
        let search_editor = ctx.add_typed_action_view(|ctx| {
            let appearance = Appearance::as_ref(ctx);
            let mut editor = EditorView::single_line(
                SingleLineEditorOptions {
                    text: TextOptions::ui_text(Some(appearance.ui_font_size()), appearance),
                    select_all_on_focus: true,
                    clear_selections_on_blur: true,
                    propagate_and_no_op_vertical_navigation_keys:
                        crate::editor::PropagateAndNoOpNavigationKeys::Always,
                    ..Default::default()
                },
                ctx,
            );
            editor.set_placeholder_text("搜索 Agent...", ctx);
            editor
        });

        Self {
            agents: Vec::new(),
            scroll_state: ClippedScrollStateHandle::default(),
            item_mouse_states: HashMap::new(),
            new_button_mouse_state: MouseStateHandle::default(),
            selected_agent_id: None,
            search_query: String::new(),
            search_editor,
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
                    || agent.description.as_ref().map(|d| d.to_lowercase().contains(&query)).unwrap_or(false)
            })
            .collect()
    }

    /// 加载左栏 agent 列表（A2：字段全部来自名册这一唯一权威源）。
    ///
    /// 本视图**不再**自己 `read_dir` + 裸解 JSON + 按文件名哈希头像色 + 拿 mtime 排序。
    /// 那些逻辑收在 `workspace::roster`：颜色用落盘的 `AgentConfig.avatar_color`、
    /// 排序用 `updated_at`、状态由「后端可用性 + 活模型运行态」两条轴投影。
    pub fn load_agents(&mut self, _ctx: &AppContext) {
        let roster = crate::workspace::roster::Roster::load();
        self.agents = roster
            .agents
            .into_iter()
            .map(|a| AgentEntry {
                agent_id: a.id,
                name: a.name,
                description: a.description,
                avatar_color: a.avatar_color,
                status: AgentStatus::from_roster(a.availability, a.runtime),
                last_message_time: Some(a.updated_at),
                backend_id: a.backend_id,
            })
            .collect();
        // 名册已按权威时间排好序，视图不再二次排序、不再碰 mtime。
        log::info!("agent sidebar: 名册载入 {} 个 agent", self.agents.len());
    }

    /// 渲染 agent 行图标（条目 4）。
    ///
    /// 有后端品牌 logo 时显示 logo —— 图标从此**承载真实信息**（一眼看出这个 agent
    /// 跑在哪家 CLI 上），而不是原来那个与内容无关的随机色块；
    /// 没有对应 logo（grok / hermes / cline …）时才回退首字母色块，如实反映"未知"。
    ///
    /// 具体画法与右栏群头像小格**共用** `agent_icons::backend_tile`（单点实现，
    /// 避免两处圆角/底色/回退口径漂移），尺寸保持原 38x38 以不改动行高。
    fn render_backend_avatar(agent: &AgentEntry, appearance: &Appearance) -> Box<dyn Element> {
        crate::workspace::view::agent_icons::backend_tile(
            &agent.backend_id,
            &agent.name,
            agent.avatar_color,
            38.0,
            appearance,
        )
    }

    /// 渲染状态指示点
    fn render_status_dot(&self, status: &AgentStatus) -> Box<dyn Element> {
        // 颜色取自 `AgentStatus::color()` 单点定义（曾与 label 一起散在多处 match）。
        let color = status.color();

        // 使用 ConstrainedBox 固定大小
        cuteui::elements::ConstrainedBox::new(
            Container::new(Empty::new().finish())
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.0)))
                .with_background(color)
                .finish(),
        )
        .with_min_width(8.0)
        .with_min_height(8.0)
        .with_max_width(8.0)
        .with_max_height(8.0)
        .finish()
    }

    /// 渲染 agent 条目（参考 rakazo sidebar-roster 设计）
    fn render_agent_item(
        &self,
        agent: &AgentEntry,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let agent_id = agent.agent_id.clone();
        let agent_name = agent.name.clone();
        let is_selected = Some(&agent_id) == self.selected_agent_id.as_ref();

        // 图标：优先用所绑后端的**品牌 logo**（条目 4），未知后端才回退「首字母 + 色块」。
        // 尺寸与圆角沿用原 38x38/r10，避免改动行高。
        let avatar = Self::render_backend_avatar(agent, appearance);

        // 状态指示点
        let status_dot = self.render_status_dot(&agent.status);

        // 主行布局：头像 + (名称 + 副标题) + 状态点
        let header_row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(12.0)
            .with_child(avatar)
            .with_child(
                Flex::column()
                    .with_cross_axis_alignment(CrossAxisAlignment::Start)
                    .with_spacing(2.0)
                    .with_main_axis_size(MainAxisSize::Max)
                    .with_child(
                        Text::new_inline(agent_name.clone(), font_family, font_size)
                            .with_style(cuteui::fonts::Properties::default().weight(cuteui::fonts::Weight::Medium))
                            .with_color(theme.main_text_color(theme.background()).into())
                            .finish(),
                    )
                    .with_child(
                        Text::new_inline(
                            // 副标题：有描述用描述，否则用状态文案。
                            // 文案统一走 `AgentStatus::label()` —— 这里曾是第二份硬编码
                            // （"运行中..."/"在线"/"出错"），与状态点口径各写各的。
                            agent
                                .description
                                .clone()
                                .unwrap_or_else(|| agent.status.label().to_string()),
                            font_family,
                            font_size - 2.0,
                        )
                        .with_color(theme.sub_text_color(theme.background()).into())
                        .finish(),
                    )
                    .finish(),
            )
            .with_child(status_dot)
            .finish();

        // 整行可 hover + 点击
        Hoverable::new(
            self.item_mouse_states
                .get(&agent_id)
                .cloned()
                .unwrap_or_default(),
            move |mouse_state| {
                let mut container = Container::new(header_row)
                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(10.0)))
                    .with_horizontal_padding(10.0)
                    .with_vertical_padding(8.0);
                if is_selected {
                    container = container.with_background(theme.surface_overlay_1());
                } else if mouse_state.is_hovered() {
                    container = container.with_background(theme.surface_overlay_1());
                }
                container.finish()
            },
        )
        .on_click({
            let agent_id = agent_id.clone();
            move |ctx, _, _| {
                log::info!("Agent sidebar: selecting agent {:?}", agent_id);
                ctx.dispatch_typed_action(AgentSidebarAction::SelectAgent { agent_id: agent_id.clone() });
            }
        })
        .on_right_click({
            let agent_id = agent_id.clone();
            move |ctx, _, position| {
                log::info!("Agent sidebar: right-click on agent {:?}", agent_id);
                ctx.dispatch_typed_action(AgentSidebarAction::ContextMenuAction(
                    AgentContextMenuAction::ShowMenu {
                        agent_id: agent_id.clone(),
                        // 指针坐标交给父级换算（U4）。
                        position: (position.x(), position.y()),
                    },
                ));
            }
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }

    fn render_search_box(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();

        Container::new(
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(8.0)
                .with_child(
                    // Flex::row 给主轴子元素无限宽约束，EditorView 不支持（element.rs panic）。
                    // Shrinkable 让搜索框吃满剩余有限宽度。非空列表才会渲染搜索框，故有 agent 后才会触发。
                    Shrinkable::new(
                        1.0,
                        TextInput::new(
                            self.search_editor.clone(),
                            UiComponentStyles::default()
                                .set_background(theme.surface_overlay_1().into())
                                .set_border_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
                                .set_border_width(0.0)
                                .set_height(32.0)
                                .set_padding(cuteui::ui_components::components::Coords {
                                    left: 8.0,
                                    top: 0.0,
                                    right: 8.0,
                                    bottom: 0.0,
                                }),
                        )
                        .build()
                        .finish(),
                    )
                    .finish(),
                )
                .finish(),
        )
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
        .with_background(theme.surface_overlay_1())
        .with_horizontal_padding(8.0)
        .with_vertical_padding(4.0)
        .finish()
    }

    fn render_new_agent_button(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        Hoverable::new(self.new_button_mouse_state.clone(), move |_| {
            Container::new(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::Center)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_spacing(8.0)
                    .with_child(
                        Container::new(
                            Text::new_inline("+", font_family, font_size + 2.0)
                                .with_color(ColorU::white().into())
                                .finish(),
                        )
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                        .with_background(theme.accent())
                        .finish()
                    )
                    .with_child(
                        Text::new_inline("创建 Agent", font_family, font_size)
                            .with_color(theme.main_text_color(theme.background()).into())
                            .finish(),
                    )
                    .finish(),
            )
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
            .with_horizontal_padding(12.0)
            .with_vertical_padding(10.0)
            .with_background(theme.surface_overlay_1())
            .finish()
        })
        .on_click(|ctx, _, _| {
            log::info!("Agent sidebar: create agent requested");
            ctx.dispatch_typed_action(AgentSidebarAction::NewAgent);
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
            // 与接进渲染的「+ 创建 Agent」按钮保持一致（以前只写"右键空白处"，
            // 而那时确实也只有右键一个入口）。
            "点上方「+ 创建 Agent」，或右键空白处新建".to_string()
        } else {
            "尝试其他关键词".to_string()
        };

        Container::new(
            Flex::column()
                .with_main_axis_alignment(MainAxisAlignment::Center)
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(12.0)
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

        let filtered = self.filtered_agents();

        // 列表区：无结果显示空态，否则显示可滚动列表。
        let list_area: Box<dyn Element> = if filtered.is_empty() {
            self.render_empty_state(app, &self.search_query)
        } else {
            ClippedScrollable::vertical(
                self.scroll_state.clone(),
                Flex::column()
                    .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .with_spacing(2.0)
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
                Fill::None,
            )
            .with_overlayed_scrollbar()
            .finish()
        };

        // 外层固定三段：搜索框 → 「+ 创建 Agent」→ 列表区（可伸缩）。
        // 需求要求左栏「右键」和「+」都能建 Agent；此前 `render_new_agent_button`
        // 从未被调用（唯一入口只剩右键空白），这里把它接进渲染，并且
        // **空列表时同样显示**——一个 agent 都没有的新用户第一眼就需要它。
        let content = Flex::column()
            .with_main_axis_size(MainAxisSize::Max)
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_spacing(8.0)
            .with_child(self.render_search_box(app))
            .with_child(self.render_new_agent_button(app))
            .with_child(Shrinkable::new(1.0, list_area).finish())
            .finish();

        Hoverable::new(MouseStateHandle::default(), move |_| {
            Container::new(content)
                .with_background(theme.surface_1())
                .with_horizontal_padding(8.0)
                .with_vertical_padding(8.0)
                .finish()
        })
        .on_right_click(|ctx, _, _position| {
            log::info!("Agent sidebar: right-click on empty space, show context menu");
            ctx.dispatch_typed_action(AgentSidebarAction::ContextMenuAction(
                AgentContextMenuAction::NewAgent,
            ));
        })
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
            AgentSidebarAction::SelectAgent { agent_id } => {
                log::info!("Agent sidebar: selecting agent {:?}", agent_id);
                self.selected_agent_id = Some(agent_id.clone());
                // 选中某个 agent → 交给父级 LeftPanelView 打开「与该 agent 的单人群会话」
                // （dispatch_typed_action 只触发自身，父级 subscribe 收不到，必须 emit）。
                ctx.emit(AgentSidebarAction::SelectAgent { agent_id: agent_id.clone() });
            }
            AgentSidebarAction::NewAgent => {
                log::info!("Agent sidebar: create new agent requested");
                // 建 Agent 对话框由父级 LeftPanelView 渲染持有，本视图只负责发起。
                // 必须 ctx.emit：subscribe_to_view 只投递 emit 出的 Event，
                // dispatch_typed_action 仅触发自身 handle_action，父级永远收不到；
                // 旧代码在此直接开 AddAgentTab（聊天 tab），导致"建 agent"名存实亡。
                ctx.emit(AgentSidebarAction::NewAgent);
            }
            AgentSidebarAction::SearchQueryChanged(query) => {
                log::info!("Agent sidebar: search query changed to {:?}", query);
                self.search_query = query.clone();
            }
            AgentSidebarAction::ContextMenuAction(menu_action) => {
                log::info!("Agent sidebar: context menu action {:?}", menu_action);
                // 右键菜单的填充/弹出都在父级 LeftPanelView（show_agent_context_menu），
                // 不 emit 则菜单永不出现——同上，dispatch_typed_action 不会通知父级。
                ctx.emit(AgentSidebarAction::ContextMenuAction(menu_action.clone()));
            }
        }
        ctx.notify();
    }
}

// 工具函数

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

#[cfg(test)]
#[cfg(test)]
mod tests {
    use super::AgentStatus;
    use crate::workspace::roster::{AgentAvailability as A, RuntimeState as R};

    /// 两条轴 → 渲染态的投影守卫。
    ///
    /// 重点盯审计 H15 指出的事：旧实现唯一生产者只会返回 `Idle/Error/Offline`，
    /// `Online`、`Working` 是**永不可达的死分支**（配色写了却永远不上屏）。
    /// 现在 `Working` 必须由运行态真正产出，且每个可达态都要被覆盖。
    #[test]
    fn runtime_axis_can_actually_light_up_working() {
        assert_eq!(
            AgentStatus::from_roster(A::Ready, R::Running),
            AgentStatus::Working,
            "Working 必须真的可达，否则仍是死分支"
        );
        // 运行态优先于可用性：即便后端态一般，正在跑就要显示在跑。
        assert_eq!(AgentStatus::from_roster(A::NeedsAuth, R::Running), AgentStatus::Working);
    }

    #[test]
    fn availability_axis_projects_without_conflating_meanings() {
        assert_eq!(AgentStatus::from_roster(A::Ready, R::Inactive), AgentStatus::Idle);
        assert_eq!(AgentStatus::from_roster(A::NeedsAuth, R::Inactive), AgentStatus::NeedsAuth);
        assert_eq!(AgentStatus::from_roster(A::Missing, R::Inactive), AgentStatus::Offline);
        // 「没绑后端」绝不能被投影成「后端未安装」：前者要用户去选，后者要用户去装。
        assert_eq!(
            AgentStatus::from_roster(A::Unknown, R::Inactive),
            AgentStatus::Unconfigured
        );
    }

    #[test]
    fn every_status_variant_has_a_label_and_is_reachable() {
        // 反向守卫：枚举里不允许存在"有配色有文案但没人能产出"的死态。
        let produced = [
            AgentStatus::from_roster(A::Ready, R::Inactive),
            AgentStatus::from_roster(A::Ready, R::Running),
            AgentStatus::from_roster(A::NeedsAuth, R::Inactive),
            AgentStatus::from_roster(A::Missing, R::Inactive),
            AgentStatus::from_roster(A::Unknown, R::Inactive),
        ];
        for s in produced.iter() {
            assert!(!s.label().is_empty(), "渲染态 {s:?} 必须有文案");
        }
        let all = [
            AgentStatus::Idle,
            AgentStatus::Working,
            AgentStatus::NeedsAuth,
            AgentStatus::Offline,
            AgentStatus::Unconfigured,
        ];
        for a in all.iter() {
            assert!(
                produced.iter().any(|p| p == a),
                "枚举变体 {a:?} 无法由名册任何组合产出 —— 又成了死分支"
            );
        }
    }
}
