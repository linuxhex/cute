//! Agent 工作群侧边栏视图 - 显示群聊和任务列表（右侧面板）
//!
//! 展示 agent 工作群列表，用户可以：
//! - 查看每个工作群的名称、成员数、任务进度
//! - 点击工作群展开查看群内任务列表
//! - 创建新的工作群
//!
//! 数据来自本地存储的 agent_groups 目录下的 JSON 文件。

use std::collections::{HashMap, HashSet};

use cuteui::elements::{
    ClippedScrollStateHandle, ClippedScrollable, ConstrainedBox, Container,
    CornerRadius, CrossAxisAlignment, Element, Empty, Fill, Flex, Hoverable, MainAxisAlignment,
    MainAxisSize, MouseStateHandle, ParentElement, Radius, ScrollbarWidth, Shrinkable, Text,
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

/// 视图渲染用的群状态（**投影**，不是数据源）。
///
/// 权威是名册的 `GroupStatus2`（由群档 `active_tasks` + 活模型运行态派生）；
/// 本枚举只负责"显示成什么颜色/文案"。转换收在 [`GroupStatus::from_roster`] 一处，
/// 视图不许再自己从 JSON 猜状态 —— 那正是上一版"恒为已暂停"的成因。
#[derive(Clone, Debug, PartialEq)]
pub enum GroupStatus {
    /// 进行中 - 蓝色
    Active,
    /// 等待中 - 黄色
    Waiting,
    /// 已完成 - 绿色
    Completed,
    /// 已暂停 - 灰色
    Paused,
}

impl GroupStatus {
    /// 名册状态 → 渲染状态的唯一映射。
    pub fn from_roster(status: crate::workspace::roster::GroupStatus2) -> Self {
        use crate::workspace::roster::GroupStatus2 as R;
        match status {
            R::Running => Self::Active,
            // 有任务待办/进行中：仍算"有活儿"，用同一蓝色语义（视图不区分这两种颜色）
            R::Active => Self::Active,
            // 有失败/被打断 → 黄色求助
            R::Trouble => Self::Waiting,
            R::Completed => Self::Completed,
            R::Idle => Self::Paused,
        }
    }
}

/// Agent 侧边栏视图动作
#[derive(Clone, Debug)]
pub enum AgentGroupSidebarAction {
    /// 点击了某个工作群条目（展开/收起）
    ToggleGroup {
        group_id: String,
    },
    /// 选中某个工作群（查看详情）
    SelectGroup {
        group_id: String,
    },
    /// 点击了某个任务
    SelectTask {
        group_id: String,
        task_id: String,
    },
    /// 创建新工作群
    NewGroup,
    /// 搜索查询变更
    SearchQueryChanged(String),
    /// 右键菜单操作
    ContextMenuAction(AgentGroupContextMenuAction),
}

/// Agent 工作群右键菜单操作
#[derive(Clone, Debug, PartialEq)]
pub enum AgentGroupContextMenuAction {
    /// 显示右键菜单。`position` 为右键处的**指针坐标**（U4）：菜单由父级 RightPanelView
    /// 持有并弹出，需要据此把菜单放在光标处，而不是写死窗口角上。
    ShowMenu {
        group_id: String,
        position: (f32, f32),
    },
    /// 新建工作群
    NewGroup,
    /// 编辑工作群
    EditGroup { group_id: String },
    /// 删除工作群
    DeleteGroup { group_id: String },
    // C1：原 `OpenSettings`（群菜单"设置"+ 空壳 handler）已删除——改名走 EditGroup，
    // 群描述(F4)迁进群 tab 的设置条。
}

/// 工作群条目数据（由 `workspace::roster::RosterGroup` 投影而来，视图不自造字段）。
#[derive(Clone, Debug)]
pub struct GroupEntry {
    /// 存档主键（不可变，A3）—— 寻址/改名/删除都用它，不用展示名。
    pub group_id: String,
    /// 展示名（`display_name` 回落主键后的结果）。
    pub name: String,
    pub description: Option<String>,
    pub avatar_color: ColorU,
    pub status: GroupStatus,
    pub member_count: usize,
    pub task_count: usize,
    pub completed_task_count: usize,
    /// 权威时间（`AgentGroup.updated_at`），不再是文件 mtime。
    pub last_active_time: Option<i64>,
    /// 群头像 2×2 数据源：成员身份记录（名 / 权威色 / 后端 id）。
    /// 直接沿用名册类型，不再投影出一份"只带名字和颜色"的影子副本 ——
    /// 否则小格画不出品牌图标，且又多一份会漂移的口径。空则回退"群名首字母单头像"。
    pub member_avatars: Vec<crate::workspace::roster::RosterMember>,
}
// A2 删除的两个字段：
// - `tasks`：类型 `TaskEntry` 建在零生产者的 `agent_groups/{stem}/tasks/` 上（恒空），
//   且任务列表渲染函数从未被调用。任务事实的权威是群档 `active_tasks`，
//   名册已把它折算成 `task_count` / `completed_task_count`。
// - `unread_count`：写死 0、零读取点（右栏群卡片没有未读渲染路径）。

/// Agent 工作群侧边栏视图
pub struct AgentGroupSidebarView {
    pub groups: Vec<GroupEntry>,
    pub scroll_state: ClippedScrollStateHandle,
    pub item_mouse_states: HashMap<String, MouseStateHandle>,
    pub new_button_mouse_state: MouseStateHandle,
    pub selected_group_id: Option<String>,
    pub expanded_groups: HashSet<String>,
    pub search_query: String,
    pub search_editor: ViewHandle<EditorView>,
}

impl AgentGroupSidebarView {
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
            editor.set_placeholder_text("搜索工作群...", ctx);
            editor
        });

        Self {
            groups: Vec::new(),
            scroll_state: ClippedScrollStateHandle::default(),
            item_mouse_states: HashMap::new(),
            new_button_mouse_state: MouseStateHandle::default(),
            selected_group_id: None,
            expanded_groups: HashSet::new(),
            search_query: String::new(),
            search_editor,
        }
    }

    /// 获取过滤后的群列表
    fn filtered_groups(&self) -> Vec<&GroupEntry> {
        if self.search_query.trim().is_empty() {
            return self.groups.iter().collect();
        }

        let query = self.search_query.to_lowercase();
        self.groups
            .iter()
            .filter(|group| {
                group.name.to_lowercase().contains(&query)
                    || group.description.as_ref().map(|d| d.to_lowercase().contains(&query)).unwrap_or(false)
            })
            .collect()
    }

    /// 加载工作群列表（A2：所有字段来自名册这一唯一权威源）。
    ///
    /// 本函数**不再**：扫盘裸解 JSON、读 `agent_groups/{stem}/tasks/`（该目录零生产者，
    /// 正是上一版"群状态恒为已暂停"的根因）、拿文件 mtime 当活跃时间、
    /// 按群名字符串猜档别、自己哈希头像色。那些逻辑全部收在 `workspace::roster`。
    pub fn load_groups(&mut self, _ctx: &AppContext) {
        let roster = crate::workspace::roster::Roster::load();
        if roster.corrupt_archives > 0 {
            // A0-3：坏档不得静默消失。这里先留下可查的错误日志；UI 可见文案属 X1。
            log::error!(
                "group sidebar: {} 份群存档解析失败，已从列表排除（原始文件未被覆盖）",
                roster.corrupt_archives
            );
        }
        self.groups = roster
            .groups
            .into_iter()
            .map(|g| {
                let member_count = g.members.len();
                GroupEntry {
                    group_id: g.key,
                    name: g.display,
                    description: g.description,
                    avatar_color: g.avatar_color,
                    status: GroupStatus::from_roster(g.status),
                    member_count,
                    task_count: g.task_total,
                    completed_task_count: g.task_done,
                    last_active_time: Some(g.updated_at as i64),
                    // 渲染上限 4（2×2 网格）：与 member_count 同源同批次（同一个
                    // `g.members` 向量），不会再出现"7 成员配 4 头像"两份解析各说各话。
                    member_avatars: g.members.into_iter().take(4).collect(),
                }
            })
            .collect();
        log::info!(
            "group sidebar: 名册载入 {} 个工作群（另有 {} 份单聊档不计入群列表）",
            self.groups.len(),
            roster.conversations.len(),
        );
    }

    // A2：视图侧不再有第二份颜色哈希实现。
    // 颜色的唯一来源是名册：agent 用落盘的 `AgentConfig.avatar_color`，
    // 群在权威字段落地前按主键稳定哈希（`roster::color_from_string`，只此一处）。
    // 此前左栏按文件名哈希、右栏按 agent 名查权威色 → 同一个 agent 两处两种颜色。

    /// 渲染任务进度条（简化版）
    fn render_progress_bar(&self, completed: usize, total: usize, app: &AppContext) -> Box<dyn Element> {
        if total == 0 {
            return Empty::new().finish();
        }

        let theme = Appearance::as_ref(app).theme();
        let font_family = Appearance::as_ref(app).ui_font_family();
        let font_size = Appearance::as_ref(app).ui_font_size();

        let progress_text = format!("{}/{}", completed, total);
        let percentage = (completed as f32 / total as f32 * 100.0) as u32;

        Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(4.0)
            .with_child(
                Text::new_inline(
                    format!("{}%", percentage),
                    font_family,
                    font_size - 4.0,
                )
                .with_color(theme.sub_text_color(theme.background()).into())
                .finish()
            )
            .with_child(
                Text::new_inline(progress_text, font_family, font_size - 4.0)
                    .with_color(theme.sub_text_color(theme.background()).into())
                    .finish()
            )
            .finish()
    }

    /// 渲染状态指示点
    fn render_status_dot(&self, status: &GroupStatus) -> Box<dyn Element> {
        let color = match status {
            GroupStatus::Active => ColorU::new(59, 130, 246, 255),    // 蓝色 - 进行中
            GroupStatus::Waiting => ColorU::new(251, 191, 36, 255),   // 黄色 - 等待中
            GroupStatus::Completed => ColorU::new(34, 197, 94, 255),  // 绿色 - 已完成
            GroupStatus::Paused => ColorU::new(156, 163, 175, 255),   // 灰色 - 已暂停
        };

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

    /// 渲染群条目（参考 rakazo sidebar-roster 设计）
    /// 群头像：成员头像 2×2 拼合。
    /// - 0 成员 → 群名首字母单头像（用群色）。
    /// - 1 成员 → 单格铺满。
    /// - 2/3/4 成员 → 2×2 网格，缺格留底色。
    fn render_group_avatar(
        &self,
        group: &GroupEntry,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let members = &group.member_avatars;

        // 成员格：与左栏 agent 行共用 `agent_icons::backend_tile` ——
        // 有后端品牌 logo 就显示 logo（群头像因此能看出"这个群由哪几家 CLI 组成"），
        // 没有才回退首字母色块。单点实现，两处不再各写一套圆角/底色。
        let mini = |m: &crate::workspace::roster::RosterMember, size: f32| -> Box<dyn Element> {
            crate::workspace::view::agent_icons::backend_tile(
                &m.backend_id,
                &m.name,
                m.color,
                size,
                appearance,
            )
        };

        // 无成员：回退群名首字母单头像。
        if members.is_empty() {
            return Avatar::new(
                AvatarContent::DisplayName(group.name.clone()),
                UiComponentStyles {
                    height: Some(38.0),
                    width: Some(38.0),
                    border_radius: Some(CornerRadius::with_all(Radius::Pixels(10.0))),
                    font_family_id: Some(appearance.ui_font_family()),
                    background: Some(Fill::Solid(group.avatar_color)),
                    font_color: Some(ColorU::white()),
                    ..Default::default()
                },
            )
            .build()
            .finish();
        }

        // 单成员：铺满一格。
        if members.len() == 1 {
            return mini(&members[0], 38.0);
        }

        // 2+ 成员：2×2 网格。每格 17px，格内间距 1，整体外框 38 圆角 + 底色。
        // Container 无 with_width/with_height → 尺寸一律用 ConstrainedBox 兜。
        let cell = 17.0;
        let grid_bg = theme.surface_overlay_1();
        let mut rows = Flex::column().with_spacing(1.0);
        for chunk in members.chunks(2) {
            let mut row = Flex::row().with_spacing(1.0);
            // 每行两格；奇数成员时该行补一格底色占位，保持 2×2 对齐。
            let slots: Vec<Option<&crate::workspace::roster::RosterMember>> =
                vec![chunk.first(), chunk.get(1)];
            for slot in slots {
                match slot {
                    Some(member) => row = row.with_child(mini(member, cell)),
                    None => row = row.with_child(
                        ConstrainedBox::new(
                            Container::new(Empty::new().finish())
                                .with_background(grid_bg)
                                .finish(),
                        )
                        .with_width(cell)
                        .with_height(cell)
                        .finish(),
                    ),
                }
            }
            rows = rows.with_child(row.finish());
        }

        // 2×2 网格放进一个 38×38 圆角容器做群头像（尺寸用 ConstrainedBox 外兜）。
        ConstrainedBox::new(
            Container::new(rows.finish())
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(10.0)))
                .with_background(grid_bg)
                .with_uniform_padding(1.0)
                .finish(),
        )
        .with_width(38.0)
        .with_height(38.0)
        .finish()
    }

    fn render_group_item(
        &self,
        group: &GroupEntry,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let group_id = group.group_id.clone();
        let group_name = group.name.clone();
        let is_selected = Some(&group_id) == self.selected_group_id.as_ref();

        // 头像：成员头像 2×2 拼合（无成员回退群名首字母单头像）。
        let avatar = self.render_group_avatar(group, appearance);

        // 状态指示点
        let status_dot = self.render_status_dot(&group.status);

        // 副标题：成员数 + 任务进度
        let subtitle = if group.task_count > 0 {
            format!("{} 成员 · {}/{} 任务", group.member_count, group.completed_task_count, group.task_count)
        } else {
            format!("{} 成员", group.member_count)
        };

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
                        Text::new_inline(group_name.clone(), font_family, font_size)
                            .with_style(cuteui::fonts::Properties::default().weight(cuteui::fonts::Weight::Medium))
                            .with_color(theme.main_text_color(theme.background()).into())
                            .finish(),
                    )
                    .with_child(
                        Text::new_inline(subtitle, font_family, font_size - 2.0)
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
                .get(&group_id)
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
            let group_id = group_id.clone();
            move |ctx, _, _| {
                log::info!("Agent group sidebar: selecting group {:?}", group_id);
                ctx.dispatch_typed_action(AgentGroupSidebarAction::SelectGroup { group_id: group_id.clone() });
            }
        })
        .on_right_click({
            let group_id = group_id.clone();
            move |ctx, _, position| {
                log::info!("Agent group sidebar: right-click on group {:?}", group_id);
                ctx.dispatch_typed_action(AgentGroupSidebarAction::ContextMenuAction(
                    AgentGroupContextMenuAction::ShowMenu {
                        group_id: group_id.clone(),
                        // 指针坐标交给父级换算（U4）。
                        position: (position.x(), position.y()),
                    },
                ));
            }
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }

    // U2b：`render_new_task_button` 已删除。它从未被 `render` 调用（唯一入口不存在），
    // 且其派发目标 `NewTask` 落到全仓未注册的全局 action 名上（静默 no-op）。
    // 群内任务由「@成员派工」在协作视图里产生，权威是群档的 `AgentGroup.active_tasks`；
    // 在没有任务看板 UI 之前，留一个"新建任务"按钮只会多一个假入口。

    fn render_search_box(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();

        Container::new(
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(8.0)
                .with_child(
                    // Flex::row 会给主轴子元素无限宽约束，EditorView 不支持无限宽（element.rs 会 panic）。
                    // 用 Shrinkable 让搜索框吃满剩余且有限的宽度。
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

    fn render_new_group_button(&self, app: &AppContext) -> Box<dyn Element> {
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
                        Text::new_inline("创建群聊", font_family, font_size)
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
            log::info!("Agent group sidebar: create group requested");
            ctx.dispatch_typed_action(AgentGroupSidebarAction::NewGroup);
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
            "暂无工作群"
        } else {
            "未找到匹配的群"
        };

        let sub_message = if search_query.trim().is_empty() {
            "右键空白处创建新群"
        } else {
            "尝试其他关键词"
        };

        Container::new(
            Flex::column()
                .with_main_axis_alignment(MainAxisAlignment::Center)
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(12.0)
                .with_child(
                    Text::new_inline("👥", font_family, font_size + 12.0)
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
                .finish(),
        )
        .with_vertical_padding(40.0)
        .finish()
    }
}

impl View for AgentGroupSidebarView {
    fn ui_name() -> &'static str {
        "AgentGroupSidebarView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();

        let filtered = self.filtered_groups();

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
                            .map(|group| self.render_group_item(group, app))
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

        // 外层固定三段：搜索框 → 「+ 创建群」→ 列表区。
        // 与左栏对称（需求要求右栏镜像左栏：右键与「+」都能建），
        // 且空列表时同样显示。此前 `render_new_group_button` 从未被调用，
        // 唯一入口只有右键菜单。
        let content = Flex::column()
            .with_main_axis_size(MainAxisSize::Max)
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_spacing(8.0)
            .with_child(self.render_search_box(app))
            .with_child(self.render_new_group_button(app))
            .with_child(Shrinkable::new(1.0, list_area).finish())
            .finish();

        Hoverable::new(MouseStateHandle::default(), move |_| {
            Container::new(content)
                .with_background(theme.surface_1())
                .with_horizontal_padding(8.0)
                .with_vertical_padding(8.0)
                .finish()
        })
        .on_right_click(|ctx, _, position| {
            log::info!("Agent group sidebar: right-click on empty space, show context menu");
            // 空白处右键 → 弹出「群列表菜单」（group_id 为空 = 无选中群，父级据此只给"新建群"项）。
            // 不能直接 dispatch(NewGroup)：那条 action 无人接收（真机日志 "no handlers"），
            // 必须走 ShowMenu，让父级 RightPanelView 填充菜单并弹出。
            ctx.dispatch_typed_action(AgentGroupSidebarAction::ContextMenuAction(
                AgentGroupContextMenuAction::ShowMenu {
                    group_id: String::new(),
                    position: (position.x(), position.y()),
                },
            ));
        })
        .finish()
    }
}

impl Entity for AgentGroupSidebarView {
    type Event = AgentGroupSidebarAction;
}

impl SingletonEntity for AgentGroupSidebarView {}

impl TypedActionView for AgentGroupSidebarView {
    type Action = AgentGroupSidebarAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            AgentGroupSidebarAction::ToggleGroup { group_id } => {
                log::info!("Agent group sidebar: toggling group {:?}", group_id);
                if self.expanded_groups.contains(group_id) {
                    self.expanded_groups.remove(group_id);
                } else {
                    self.expanded_groups.insert(group_id.clone());
                }
                self.selected_group_id = Some(group_id.clone());
            }
            AgentGroupSidebarAction::SelectGroup { group_id } => {
                log::info!("Agent group sidebar: selecting group {:?}", group_id);
                self.selected_group_id = Some(group_id.clone());
                // 打开协作视图的动作在父级 RightPanelView，必须 emit 才能到达
                // （dispatch_typed_action 只触发自身 handle_action，父级 subscribe 收不到）。
                ctx.emit(AgentGroupSidebarAction::SelectGroup { group_id: group_id.clone() });
            }
            AgentGroupSidebarAction::SelectTask { group_id, task_id } => {
                log::info!("Agent group sidebar: selecting task {:?} in group {:?}", task_id, group_id);
                self.selected_group_id = Some(group_id.clone());
                ctx.emit(AgentGroupSidebarAction::SelectTask { group_id: group_id.clone(), task_id: task_id.clone() });
            }
            AgentGroupSidebarAction::NewGroup => {
                log::info!("Agent group sidebar: create new group requested");
                // 建群弹框由父级 RightPanelView 持有并渲染，必须 emit 通知父级。
                ctx.emit(AgentGroupSidebarAction::NewGroup);
            }
            AgentGroupSidebarAction::SearchQueryChanged(query) => {
                log::info!("Agent group sidebar: search query changed to {:?}", query);
                self.search_query = query.clone();
            }
            AgentGroupSidebarAction::ContextMenuAction(menu_action) => {
                match menu_action {
                    AgentGroupContextMenuAction::ShowMenu { group_id, position } => {
                        // 菜单项的填充与弹出都在父级 RightPanelView（group_context_menu），
                        // 侧边栏本身没有菜单视图，必须 emit，否则右键群毫无反应。
                        log::info!("Agent group sidebar: show menu for group {:?}", group_id);
                        ctx.emit(AgentGroupSidebarAction::ContextMenuAction(
                            AgentGroupContextMenuAction::ShowMenu {
                                group_id: group_id.clone(),
                                position: *position,
                            },
                        ));
                    }
                    AgentGroupContextMenuAction::NewGroup => {
                        let action = AgentGroupSidebarAction::NewGroup;
                        ctx.dispatch_typed_action(&action);
                    }
                    AgentGroupContextMenuAction::EditGroup { group_id } => {
                        log::info!("Agent group sidebar: edit group {:?}", group_id);
                    }
                    AgentGroupContextMenuAction::DeleteGroup { group_id } => {
                        log::info!("Agent group sidebar: delete group {:?}", group_id);
                        use std::fs;
                        let groups_dir = crate::pane_group::pane::agent_group_model::groups_dir();
                        let file_path = groups_dir.join(format!("{}.json", group_id));
                        if let Err(e) = fs::remove_file(&file_path) {
                            log::error!("Failed to delete group file: {}", e);
                        } else {
                            self.load_groups(ctx);
                        }
                    }
                    // C1：`OpenSettings` 变体已随群菜单「设置」项删除（改名走 EditGroup，
                    // 群描述 F4 迁进群 tab 设置条）。
                }
            }
        }
        ctx.notify();
    }
}

#[cfg(test)]
mod status_projection_tests {
    use super::GroupStatus;
    use crate::workspace::roster::GroupStatus2 as R;

    /// A2 投影守卫：名册每一种状态都必须映射到有意义的渲染态，
    /// 且**不能**像上一版那样不论输入恒得同一个值。
    #[test]
    fn every_roster_status_projects_to_a_distinct_render_state() {
        assert_eq!(GroupStatus::from_roster(R::Running), GroupStatus::Active);
        assert_eq!(GroupStatus::from_roster(R::Active), GroupStatus::Active);
        assert_eq!(GroupStatus::from_roster(R::Trouble), GroupStatus::Waiting);
        assert_eq!(GroupStatus::from_roster(R::Completed), GroupStatus::Completed);
        assert_eq!(GroupStatus::from_roster(R::Idle), GroupStatus::Paused);

        // 反空转断言：投影必须真的分得开，而不是像上一版那样不论输入恒得同一个值。
        // 注意期望值：Running 与 Active 刻意同为 `Active`（渲染只有 4 态，名册有 5 态），
        // 因此 5 个输入对应 4 个不同输出 —— 这是设计，不是退化。
        let inputs = [R::Running, R::Active, R::Trouble, R::Completed, R::Idle];
        let outputs: Vec<GroupStatus> = inputs.iter().map(|s| GroupStatus::from_roster(*s)).collect();
        let mut distinct = 0usize;
        for (i, a) in outputs.iter().enumerate() {
            if !outputs[..i].iter().any(|b| b == a) {
                distinct += 1;
            }
        }
        assert_eq!(
            distinct, 4,
            "5 个名册状态应投影成 4 种渲染态；实测 {distinct} 种，说明投影退化成常量"
        );
    }
}
