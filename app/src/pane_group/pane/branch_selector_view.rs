use std::path::PathBuf;

use pathfinder_geometry::vector::vec2f;
use warp_core::ui::appearance::Appearance;
use warpui::elements::{
    Border, ChildAnchor, ClippedScrollable, Container, ConstrainedBox, CornerRadius,
    CrossAxisAlignment, DispatchEventResult, Empty, EventHandler, Fill, Flex,
    MainAxisAlignment, OffsetPositioning, ParentAnchor, ParentElement, ParentOffsetBounds,
    Radius, ScrollbarWidth, Stack, Text,
};
use warpui::fonts::{FamilyId, Properties, Weight};
use warpui::{
    AppContext, Element, Entity, ModelHandle, SingletonEntity as _, TypedActionView, View, ViewContext,
};

use crate::pane_group::focus_state::PaneFocusHandle;
use crate::pane_group::pane::view;
use crate::pane_group::{BackingView, PaneConfiguration, PaneEvent};
use crate::themes::theme::WarpTheme;
use crate::workspace::branch_selector::{
    BranchInfo, BranchSelectorState, ChangedFile, FileDiff, FileStatus, DiffLineType,
};

// ElementFill 是 Fill 的别名，用于 ClippedScrollable
type ElementFill = Fill;

/// 将 git log --graph 输出的图形字符转换为更美观的显示形式
fn convert_graph_to_display(graph: &str) -> String {
    graph
        .chars()
        .map(|c| match c {
            '*' => '●',
            '|' => '│',
            '\\' => '╲',
            '/' => '╱',
            '_' => '─',
            '.' => '·',
            'o' => '○',
            c => c,
        })
        .collect()
}

#[derive(Debug, Clone)]
pub enum BranchSelectorViewEvent {
    Pane(PaneEvent),
    BranchSelected { index: usize },
    CommitSelected { commit_index: usize },
    FileSelected { file_index: usize },
    CloseRequested,
    SwitchBranch { branch_name: String },
    MergeBranch { branch_name: String },
    DeleteBranch { branch_name: String },
}

impl Entity for BranchSelectorView {
    type Event = BranchSelectorViewEvent;
}

pub struct BranchSelectorView {
    pane_configuration: ModelHandle<PaneConfiguration>,
    focus_handle: Option<PaneFocusHandle>,
    pub state: BranchSelectorState,
}

impl BranchSelectorView {
    pub fn new(ctx: &mut ViewContext<Self>) -> Self {
        let pane_configuration = ctx.add_model(|_ctx| {
            let config = PaneConfiguration::new("Git Branches");
            config
        });

        Self {
            pane_configuration,
            focus_handle: None,
            state: BranchSelectorState::new(),
        }
    }

    pub fn pane_configuration(&self) -> ModelHandle<PaneConfiguration> {
        self.pane_configuration.clone()
    }

    pub fn set_repo_path(&mut self, repo_path: PathBuf, ctx: &mut ViewContext<Self>) {
        self.state.repo_path = Some(repo_path);
        ctx.notify();
    }

    pub fn set_branches(&mut self, branches: Vec<BranchInfo>, current_branch: Option<String>, ctx: &mut ViewContext<Self>) {
        self.state.branches = branches;
        self.state.current_branch = current_branch.clone();

        // 自动选中当前分支
        if let Some(ref current) = current_branch {
            if let Some(idx) = self.state.branches.iter().position(|b| &b.name == current && !b.is_remote) {
                self.state.select_branch(idx);
            }
        }

        ctx.notify();
    }

    pub fn select_branch(&mut self, index: usize, ctx: &mut ViewContext<Self>) {
        self.state.select_branch(index);
        ctx.notify();
    }

    pub fn select_commit(&mut self, commit_index: usize, ctx: &mut ViewContext<Self>) {
        self.state.select_commit(commit_index);
        ctx.notify();
    }

    pub fn select_file(&mut self, file_index: usize, ctx: &mut ViewContext<Self>) {
        self.state.select_file(file_index);
        ctx.notify();
    }

    pub fn set_changed_files(&mut self, files: Vec<ChangedFile>, ctx: &mut ViewContext<Self>) {
        self.state.changed_files = files;
        ctx.notify();
    }

    pub fn open_diff_viewer(&mut self, diff: FileDiff, ctx: &mut ViewContext<Self>) {
        self.state.open_diff_viewer(diff);
        ctx.notify();
    }

    pub fn close_diff_viewer(&mut self, ctx: &mut ViewContext<Self>) {
        self.state.close_diff_viewer();
        ctx.notify();
    }

    fn render_content(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let mut content = Flex::column();

        // 头部：标题 + 当前分支
        let mut header_row = Flex::row()
            .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
            .with_cross_axis_alignment(CrossAxisAlignment::Center);

        let mut header_left = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(16.0);

        header_left.add_child(
            Text::new("Git Branches".to_string(), font_family, font_size * 1.3)
                .with_color(theme.foreground().into_solid())
                .with_style(Properties::default().weight(Weight::Bold))
                .finish(),
        );

        if let Some(current) = &self.state.current_branch {
            header_left.add_child(
                Container::new(
                    Flex::row()
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_spacing(8.0)
                        .with_child(
                            Text::new("●".to_string(), font_family, font_size * 0.7)
                                .with_color(theme.ansi_fg_green())
                                .finish(),
                        )
                        .with_child(
                            Text::new(current.clone(), font_family, font_size)
                                .with_color(theme.foreground().into_solid())
                                .finish(),
                        )
                        .finish(),
                )
                .with_background(theme.surface_2())
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
                .with_padding_top(6.0)
                .with_padding_bottom(6.0)
                .with_padding_left(12.0)
                .with_padding_right(12.0)
                .finish(),
            );
        }

        header_row.add_child(Container::new(header_left.finish()).finish());

        // 关闭按钮 - 始终显示
        header_row.add_child(
            EventHandler::new(
                Container::new(
                    Text::new("×".to_string(), font_family, font_size * 1.4)
                        .with_color(theme.foreground().into_solid())
                        .finish(),
                )
                .with_padding_top(4.0)
                .with_padding_bottom(4.0)
                .with_padding_left(12.0)
                .with_padding_right(12.0)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                .finish(),
            )
            .on_left_mouse_down(|ctx, _, _| {
                ctx.dispatch_typed_action(BranchSelectorAction::Close);
                DispatchEventResult::StopPropagation
            })
            .finish(),
        );

        content.add_child(
            Container::new(header_row.finish())
                .with_border(Border::bottom(1.0).with_border_fill(theme.outline()))
                .with_padding_top(16.0)
                .with_padding_bottom(16.0)
                .with_padding_left(20.0)
                .with_padding_right(20.0)
                .finish(),
        );

        // 主体：三栏布局
        let mut body = Flex::row();

        // 左栏：分支列表
        let left_column = self.render_branch_list(theme, font_family, font_size);
        body.add_child(
            Container::new(left_column)
                .with_border(Border::right(1.0).with_border_fill(theme.outline()))
                .with_padding_top(16.0)
                .with_padding_bottom(16.0)
                .with_padding_left(20.0)
                .with_padding_right(12.0)
                .finish(),
        );

        // 中栏：分支详情
        let middle_column = self.render_branch_detail(theme, font_family, font_size);
        body.add_child(
            Container::new(middle_column)
                .with_border(Border::right(1.0).with_border_fill(theme.outline()))
                .with_padding_top(16.0)
                .with_padding_bottom(16.0)
                .with_padding_left(16.0)
                .with_padding_right(16.0)
                .finish(),
        );

        // 右栏：改动文件列表
        let right_column = self.render_file_list(theme, font_family, font_size);
        body.add_child(
            Container::new(right_column)
                .with_padding_top(16.0)
                .with_padding_bottom(16.0)
                .with_padding_left(12.0)
                .with_padding_right(20.0)
                .finish(),
        );

        content.add_child(
            Container::new(body.finish())
                .with_padding_top(8.0)
                .with_padding_bottom(8.0)
                .finish(),
        );

        // Diff视图（如果打开）
        if self.state.diff_viewer_open {
            if let Some(diff) = &self.state.current_diff {
                let diff_content = self.render_diff(diff, theme, font_family, font_size);
                content.add_child(
                    Container::new(diff_content)
                        .with_padding_top(12.0)
                        .with_padding_left(20.0)
                        .with_padding_right(20.0)
                        .finish(),
                );
            }
        }

        // 右键菜单
        let mut result = Container::new(content.finish())
            .with_background(theme.surface_1())
            .finish();

        if self.state.context_menu_open {
            if let Some(target_branch) = self.state.context_menu_target() {
                let menu_items = self.state.available_context_menu_items();
                let menu_x = self.state.context_menu_position.0;
                let menu_y = self.state.context_menu_position.1;

                let mut menu_column = Flex::column().with_spacing(2.0);

                for item in menu_items {
                    match item {
                        crate::workspace::branch_selector::ContextMenuItem::SwitchToBranch => {
                            let bn = target_branch.name.clone();
                            menu_column.add_child(
                                EventHandler::new(
                                    Container::new(
                                        Flex::row()
                                            .with_spacing(10.0)
                                            .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                            .with_child(
                                                Container::new(
                                                    Text::new("⎇".to_string(), font_family, font_size * 0.9)
                                                        .with_color(theme.ansi_fg_blue())
                                                        .finish(),
                                                )
                                                .with_padding_right(4.0)
                                                .finish(),
                                            )
                                            .with_child(
                                                Text::new("切换到此分支".to_string(), font_family, font_size * 0.9)
                                                    .with_color(theme.foreground().into_solid())
                                                    .finish(),
                                            )
                                            .finish(),
                                    )
                                    .with_padding_top(8.0)
                                    .with_padding_bottom(8.0)
                                    .with_padding_left(14.0)
                                    .with_padding_right(14.0)
                                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                                    .finish(),
                                )
                                .on_left_mouse_down(move |ctx, _, _| {
                                    ctx.dispatch_typed_action(BranchSelectorAction::SwitchToBranch(bn.clone()));
                                    ctx.dispatch_typed_action(BranchSelectorAction::CloseContextMenu);
                                    DispatchEventResult::StopPropagation
                                })
                                .finish(),
                            );
                        }
                        crate::workspace::branch_selector::ContextMenuItem::MergeIntoCurrent => {
                            let bn = target_branch.name.clone();
                            menu_column.add_child(
                                EventHandler::new(
                                    Container::new(
                                        Flex::row()
                                            .with_spacing(10.0)
                                            .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                            .with_child(
                                                Container::new(
                                                    Text::new("⊕".to_string(), font_family, font_size * 0.9)
                                                        .with_color(theme.ansi_fg_green())
                                                        .finish(),
                                                )
                                                .with_padding_right(4.0)
                                                .finish(),
                                            )
                                            .with_child(
                                                Text::new("合并到当前分支".to_string(), font_family, font_size * 0.9)
                                                    .with_color(theme.foreground().into_solid())
                                                    .finish(),
                                            )
                                            .finish(),
                                    )
                                    .with_padding_top(8.0)
                                    .with_padding_bottom(8.0)
                                    .with_padding_left(14.0)
                                    .with_padding_right(14.0)
                                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                                    .finish(),
                                )
                                .on_left_mouse_down(move |ctx, _, _| {
                                    ctx.dispatch_typed_action(BranchSelectorAction::MergeBranch(bn.clone()));
                                    ctx.dispatch_typed_action(BranchSelectorAction::CloseContextMenu);
                                    DispatchEventResult::StopPropagation
                                })
                                .finish(),
                            );
                        }
                        crate::workspace::branch_selector::ContextMenuItem::CreateNewBranch => {
                            let bn = target_branch.name.clone();
                            menu_column.add_child(
                                EventHandler::new(
                                    Container::new(
                                        Flex::row()
                                            .with_spacing(10.0)
                                            .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                            .with_child(
                                                Container::new(
                                                    Text::new("+".to_string(), font_family, font_size * 0.9)
                                                        .with_color(theme.ansi_fg_green())
                                                        .finish(),
                                                )
                                                .with_padding_right(4.0)
                                                .finish(),
                                            )
                                            .with_child(
                                                Text::new("从此创建新分支".to_string(), font_family, font_size * 0.9)
                                                    .with_color(theme.foreground().into_solid())
                                                    .finish(),
                                            )
                                            .finish(),
                                    )
                                    .with_padding_top(8.0)
                                    .with_padding_bottom(8.0)
                                    .with_padding_left(14.0)
                                    .with_padding_right(14.0)
                                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                                    .finish(),
                                )
                                .on_left_mouse_down(move |ctx, _, _| {
                                    log::info!("Create new branch from: {}", bn);
                                    ctx.dispatch_typed_action(BranchSelectorAction::CloseContextMenu);
                                    DispatchEventResult::StopPropagation
                                })
                                .finish(),
                            );
                        }
                        crate::workspace::branch_selector::ContextMenuItem::DeleteBranch => {
                            let bn = target_branch.name.clone();
                            menu_column.add_child(
                                EventHandler::new(
                                    Container::new(
                                        Flex::row()
                                            .with_spacing(10.0)
                                            .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                            .with_child(
                                                Container::new(
                                                    Text::new("×".to_string(), font_family, font_size * 0.9)
                                                        .with_color(theme.ansi_fg_red())
                                                        .finish(),
                                                )
                                                .with_padding_right(4.0)
                                                .finish(),
                                            )
                                            .with_child(
                                                Text::new("删除分支".to_string(), font_family, font_size * 0.9)
                                                    .with_color(theme.ansi_fg_red())
                                                    .finish(),
                                            )
                                            .finish(),
                                    )
                                    .with_padding_top(8.0)
                                    .with_padding_bottom(8.0)
                                    .with_padding_left(14.0)
                                    .with_padding_right(14.0)
                                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                                    .finish(),
                                )
                                .on_left_mouse_down(move |ctx, _, _| {
                                    ctx.dispatch_typed_action(BranchSelectorAction::DeleteBranch(bn.clone()));
                                    ctx.dispatch_typed_action(BranchSelectorAction::CloseContextMenu);
                                    DispatchEventResult::StopPropagation
                                })
                                .finish(),
                            );
                        }
                        _ => continue,
                    }
                }

                let context_menu = Container::new(menu_column.finish())
                    .with_background(theme.surface_1())
                    .with_border(Border::all(1.0).with_border_fill(theme.outline()))
                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
                    .with_padding_top(4.0)
                    .with_padding_bottom(4.0)
                    .finish();

                let mut stack = Stack::new();
                stack.add_child(result);
                stack.add_positioned_overlay_child(
                    context_menu,
                    OffsetPositioning::offset_from_parent(
                        vec2f(menu_x, menu_y),
                        ParentOffsetBounds::WindowByPosition,
                        ParentAnchor::TopLeft,
                        ChildAnchor::TopLeft,
                    ),
                );
                result = stack.finish();
            }
        }

        result
    }

    fn render_branch_list(&self, theme: &WarpTheme, font_family: FamilyId, font_size: f32) -> Box<dyn Element> {
        let mut left_column = Flex::column();

        let branch_count = self.state.branches.len();
        let local_count = self.state.branches.iter().filter(|b| !b.is_remote).count();
        let remote_count = branch_count - local_count;

        // 标题栏
        left_column.add_child(
            Container::new(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(
                        Text::new("分支".to_string(), font_family, font_size * 1.1)
                            .with_color(theme.foreground().into_solid())
                            .with_style(Properties::default().weight(Weight::Bold))
                            .finish(),
                    )
                    .with_child(
                        Text::new(format!("{} 本地 / {} 远程", local_count, remote_count), font_family, font_size * 0.85)
                            .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                            .finish(),
                    )
                    .finish(),
            )
            .with_padding_bottom(12.0)
            .finish(),
        );

        // 按远端分组：本地分支在前，然后是各远端的分支
        let mut grouped_branches: Vec<(String, Vec<(usize, &BranchInfo)>)> = Vec::new();

        // 收集本地分支
        let local_branches: Vec<(usize, &BranchInfo)> = self.state.branches.iter()
            .enumerate()
            .filter(|(_, b)| !b.is_remote)
            .collect();
        if !local_branches.is_empty() {
            grouped_branches.push(("本地".to_string(), local_branches));
        }

        // 收集各远端的分支
        let remotes: std::collections::HashSet<String> = self.state.branches.iter()
            .filter_map(|b| b.remote_name.clone())
            .collect();
        for remote in remotes.into_iter().collect::<Vec<_>>() {
            let remote_branches: Vec<(usize, &BranchInfo)> = self.state.branches.iter()
                .enumerate()
                .filter(|(_, b)| b.remote_name.as_ref() == Some(&remote))
                .collect();
            if !remote_branches.is_empty() {
                grouped_branches.push((remote.clone(), remote_branches));
            }
        }

        let mut branch_list = Flex::column().with_spacing(4.0);

        for (group_name, branches_in_group) in grouped_branches {
            // 分组标题
            let is_local = group_name == "本地";
            branch_list.add_child(
                Container::new(
                    Flex::row()
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_spacing(6.0)
                        .with_child(
                            Text::new(if is_local { "📁" } else { "🌐" }, font_family, font_size * 0.9)
                                .finish(),
                        )
                        .with_child(
                            Text::new(group_name.clone(), font_family, font_size * 0.9)
                                .with_color(if is_local { theme.ansi_fg_green() } else { theme.ansi_fg_blue() })
                                .with_style(Properties::default().weight(Weight::Semibold))
                                .finish(),
                        )
                        .with_child(
                            Text::new(format!("({})", branches_in_group.len()), font_family, font_size * 0.8)
                                .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                                .finish(),
                        )
                        .finish(),
                )
                .with_padding_top(10.0)
                .with_padding_bottom(6.0)
                .finish(),
            );

            // 该组的分支列表
            for (idx, branch) in branches_in_group {
                let is_selected = self.state.selected_branch_index == Some(idx);
                let is_current = branch.is_current;

                let bg_color = if is_selected {
                    theme.accent_overlay()
                } else {
                    theme.surface_1()
                };

                let mut branch_item = Flex::column().with_spacing(4.0);

                // 第一行：分支名 + 状态
                let mut row1 = Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_spacing(8.0);

                // 当前分支标记
                if is_current {
                    row1.add_child(
                        Container::new(
                            Text::new("●".to_string(), font_family, font_size * 0.7)
                                .with_color(theme.ansi_fg_green())
                                .finish(),
                        )
                        .finish(),
                    );
                }

                // 分支名称
                row1.add_child(
                    Text::new(branch.name.clone(), font_family, font_size)
                        .with_color(if is_current {
                            theme.ansi_fg_green()
                        } else {
                            theme.foreground().into_solid()
                        })
                        .with_style(if is_current {
                            Properties::default().weight(Weight::Bold)
                        } else {
                            Properties::default()
                        })
                        .finish(),
                );

                branch_item.add_child(row1.finish());

                // 第二行：提交信息
                if let Some(commit) = &branch.last_commit {
                    let mut row2 = Flex::row()
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_spacing(6.0);

                    let hash_short: String = commit.hash.chars().take(7).collect();
                    row2.add_child(
                        Text::new(hash_short, font_family, font_size * 0.8)
                            .with_color(theme.ansi_fg_yellow())
                            .finish(),
                    );

                    let msg = if commit.message.len() > 25 {
                        format!("{}...", &commit.message.chars().take(25).collect::<String>())
                    } else {
                        commit.message.clone()
                    };
                    row2.add_child(
                        Text::new(msg, font_family, font_size * 0.85)
                            .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                            .finish(),
                    );

                    row2.add_child(
                        Text::new(commit.timestamp.format("%m-%d").to_string(), font_family, font_size * 0.75)
                            .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                            .finish(),
                    );

                    branch_item.add_child(row2.finish());
                }

                let branch_container = EventHandler::new(
                    Container::new(branch_item.finish())
                        .with_background(bg_color)
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                        .with_padding_top(6.0)
                        .with_padding_bottom(6.0)
                        .with_padding_left(10.0)
                        .with_padding_right(10.0)
                        .finish(),
                )
                .on_left_mouse_down(move |ctx, _, _| {
                    ctx.dispatch_typed_action(BranchSelectorAction::SelectBranch(idx));
                    DispatchEventResult::StopPropagation
                })
                .on_right_mouse_down(move |ctx, _, pos| {
                    ctx.dispatch_typed_action(BranchSelectorAction::OpenContextMenu { branch_index: idx, position: pos });
                    DispatchEventResult::StopPropagation
                })
                .finish();

                branch_list.add_child(branch_container);
            }
        }

        left_column.add_child(Container::new(branch_list.finish()).with_padding_top(4.0).finish());

        let left_scrollable = ClippedScrollable::vertical(
            self.state.branch_scroll_state.clone(),
            left_column.finish(),
            ScrollbarWidth::Custom(6.0),
            theme.nonactive_ui_detail().into(),
            theme.active_ui_detail().into(),
            ElementFill::None,
        )
        .with_overlayed_scrollbar()
        .finish();

        ConstrainedBox::new(left_scrollable)
            .with_min_width(200.0)
            .finish()
    }

    fn render_branch_detail(&self, theme: &WarpTheme, font_family: FamilyId, font_size: f32) -> Box<dyn Element> {
        let mut middle_column = Flex::column();

        if let Some(selected_idx) = self.state.selected_branch_index {
            if let Some(branch) = self.state.branches.get(selected_idx) {
                // 分支类型标签
                let branch_type = if branch.is_remote {
                    format!("远程分支 · {}", branch.remote_name.as_deref().unwrap_or("unknown"))
                } else {
                    "本地分支".to_string()
                };
                middle_column.add_child(
                    Container::new(
                        Text::new(branch_type, font_family, font_size * 0.9)
                            .with_color(theme.ansi_fg_blue())
                            .finish(),
                    )
                    .with_padding_bottom(8.0)
                    .finish(),
                );

                // 分支名称
                middle_column.add_child(
                    Text::new(branch.name.clone(), font_family, font_size * 1.2)
                        .with_color(theme.foreground().into_solid())
                        .with_style(Properties::default().weight(Weight::Bold))
                        .finish(),
                );

                // 完整名称（远程分支显示）
                if branch.is_remote {
                    middle_column.add_child(
                        Text::new(branch.full_name.clone(), font_family, font_size * 0.9)
                            .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                            .finish(),
                    );
                }

                // 最后提交信息
                if let Some(commit) = &branch.last_commit {
                    middle_column.add_child(
                        Container::new(Empty::new().finish()).with_padding_top(12.0).finish(),
                    );

                    middle_column.add_child(
                        Text::new("最新提交".to_string(), font_family, font_size * 0.9)
                            .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                            .with_style(Properties::default().weight(Weight::Semibold))
                            .finish(),
                    );

                    middle_column.add_child(
                        Container::new(Empty::new().finish()).with_padding_top(6.0).finish(),
                    );

                    let hash_short: String = commit.hash.chars().take(7).collect();
                    middle_column.add_child(
                        Text::new(format!("{} {}", hash_short, commit.message), font_family, font_size)
                            .with_color(theme.foreground().into_solid())
                            .finish(),
                    );

                    middle_column.add_child(
                        Container::new(
                            Text::new(
                                format!("{} · {} <{}>", commit.timestamp.format("%Y-%m-%d %H:%M"), commit.author, commit.author_email),
                                font_family,
                                font_size * 0.9,
                            )
                            .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                            .finish(),
                        )
                        .with_padding_top(4.0)
                        .finish(),
                    );
                }

                // 领先/落后状态
                if branch.ahead > 0 || branch.behind > 0 {
                    middle_column.add_child(
                        Container::new(Empty::new().finish()).with_padding_top(10.0).finish(),
                    );

                    let mut status_row = Flex::row().with_spacing(16.0);

                    if branch.ahead > 0 {
                        status_row.add_child(
                            Container::new(
                                Flex::row()
                                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                    .with_spacing(4.0)
                                    .with_child(
                                        Text::new("↑".to_string(), font_family, font_size * 0.9)
                                            .with_color(theme.ansi_fg_green())
                                            .finish(),
                                    )
                                    .with_child(
                                        Text::new(format!("{} 领先", branch.ahead), font_family, font_size * 0.9)
                                            .with_color(theme.ansi_fg_green())
                                            .finish(),
                                    )
                                    .finish(),
                            )
                            .with_background(theme.surface_2())
                            .with_padding_top(4.0)
                            .with_padding_bottom(4.0)
                            .with_padding_left(8.0)
                            .with_padding_right(8.0)
                            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.0)))
                            .finish(),
                        );
                    }

                    if branch.behind > 0 {
                        status_row.add_child(
                            Container::new(
                                Flex::row()
                                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                    .with_spacing(4.0)
                                    .with_child(
                                        Text::new("↓".to_string(), font_family, font_size * 0.9)
                                            .with_color(theme.ansi_fg_yellow())
                                            .finish(),
                                    )
                                    .with_child(
                                        Text::new(format!("{} 落后", branch.behind), font_family, font_size * 0.9)
                                            .with_color(theme.ansi_fg_yellow())
                                            .finish(),
                                    )
                                    .finish(),
                            )
                            .with_background(theme.surface_2())
                            .with_padding_top(4.0)
                            .with_padding_bottom(4.0)
                            .with_padding_left(8.0)
                            .with_padding_right(8.0)
                            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.0)))
                            .finish(),
                        );
                    }

                    middle_column.add_child(status_row.finish());
                }

                // 最近提交列表
                if !branch.recent_commits.is_empty() {
                    middle_column.add_child(
                        Container::new(Empty::new().finish()).with_padding_top(16.0).finish(),
                    );

                    middle_column.add_child(
                        Text::new(format!("提交历史 ({})", branch.recent_commits.len()), font_family, font_size)
                            .with_color(theme.foreground().into_solid())
                            .with_style(Properties::default().weight(Weight::Semibold))
                            .finish(),
                    );

                    middle_column.add_child(
                        Container::new(Empty::new().finish()).with_padding_top(8.0).finish(),
                    );

                    for (commit_idx, commit) in branch.recent_commits.iter().enumerate() {
                        let hash_short: String = commit.hash.chars().take(7).collect();

                        let mut commit_item = Flex::column().with_spacing(6.0);

                        // 第一行：hash + 时间
                        let mut commit_header = Flex::row()
                            .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                            .with_cross_axis_alignment(CrossAxisAlignment::Center);

                        let mut left_part = Flex::row()
                            .with_cross_axis_alignment(CrossAxisAlignment::Center)
                            .with_spacing(8.0);

                        if let Some(graph_line) = &commit.graph_line {
                            let graph_text = convert_graph_to_display(graph_line);
                            left_part.add_child(
                                Text::new(graph_text, font_family, font_size * 0.85)
                                    .with_color(theme.ansi_fg_cyan())
                                    .finish(),
                            );
                        }

                        left_part.add_child(
                            Text::new(hash_short.to_string(), font_family, font_size * 0.9)
                                .with_color(theme.ansi_fg_yellow())
                                .with_style(Properties::default().weight(Weight::Bold))
                                .finish(),
                        );

                        commit_header.add_child(left_part.finish());

                        commit_header.add_child(
                            Text::new(
                                commit.timestamp.format("%m-%d %H:%M").to_string(),
                                font_family,
                                font_size * 0.8,
                            )
                            .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                            .finish(),
                        );

                        commit_item.add_child(commit_header.finish());

                        // 第二行：提交消息
                        let msg = if commit.message.len() > 50 {
                            format!("{}...", commit.message.chars().take(50).collect::<String>())
                        } else {
                            commit.message.clone()
                        };
                        commit_item.add_child(
                            Text::new(msg, font_family, font_size * 0.95)
                                .with_color(theme.foreground().into_solid())
                                .finish(),
                        );

                        // 第三行：作者信息
                        commit_item.add_child(
                            Text::new(
                                format!("by {}", commit.author),
                                font_family,
                                font_size * 0.8,
                            )
                            .with_color(theme.ansi_fg_cyan())
                            .finish(),
                        );

                        let is_selected_commit = self.state.selected_commit_index == Some(commit_idx);
                        let commit_bg_color = if is_selected_commit {
                            theme.accent_overlay()
                        } else {
                            theme.surface_1()
                        };

                        let commit_container = EventHandler::new(
                            Container::new(commit_item.finish())
                                .with_background(commit_bg_color)
                                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                                .with_padding_top(8.0)
                                .with_padding_bottom(8.0)
                                .with_padding_left(10.0)
                                .with_padding_right(10.0)
                                .finish(),
                        )
                        .on_left_mouse_down(move |ctx, _, _| {
                            ctx.dispatch_typed_action(BranchSelectorAction::SelectCommit(commit_idx));
                            DispatchEventResult::StopPropagation
                        })
                        .finish();

                        middle_column.add_child(commit_container);

                        if commit_idx < branch.recent_commits.len() - 1 {
                            middle_column.add_child(
                                Container::new(Empty::new().finish()).with_padding_top(4.0).finish(),
                            );
                        }
                    }
                }
            }
        } else {
            middle_column.add_child(
                Text::new("选择一个分支查看详情".to_string(), font_family, font_size * 0.9)
                    .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                    .finish(),
            );
        }

        let middle_scrollable = ClippedScrollable::vertical(
            self.state.detail_scroll_state.clone(),
            middle_column.finish(),
            ScrollbarWidth::Custom(6.0),
            theme.nonactive_ui_detail().into(),
            theme.active_ui_detail().into(),
            ElementFill::None,
        )
        .with_overlayed_scrollbar()
        .finish();

        ConstrainedBox::new(middle_scrollable)
            .with_min_width(320.0)
            .finish()
    }

    fn render_file_list(&self, theme: &WarpTheme, font_family: FamilyId, font_size: f32) -> Box<dyn Element> {
        let mut right_column = Flex::column();

        // 判断是否选择了分支或提交
        let has_selection = self.state.selected_branch_index.is_some();

        if has_selection {
            let file_count = self.state.changed_files.len();

            // 标题显示当前查看的内容
            let title = if self.state.selected_commit_index.is_some() {
                "提交改动文件".to_string()
            } else {
                "分支改动文件".to_string()
            };

            right_column.add_child(
                Text::new(format!("{} ({})", title, file_count), font_family, font_size)
                    .with_color(theme.foreground().into_solid())
                    .with_style(Properties::default().weight(Weight::Semibold))
                    .finish(),
            );

            right_column.add_child(
                Container::new(Empty::new().finish()).with_padding_top(8.0).finish(),
            );

            if file_count == 0 {
                // 没有改动文件时显示提示
                right_column.add_child(
                    Text::new("无改动文件".to_string(), font_family, font_size * 0.95)
                        .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                        .finish(),
                );
            } else {
                for file_idx in 0..file_count {
                    if let Some(file) = self.state.changed_files.get(file_idx) {
                        let is_selected_file = self.state.selected_file_index == Some(file_idx);

                        let bg_color = if is_selected_file {
                            theme.accent_overlay()
                        } else {
                            theme.surface_1()
                        };

                        let (status_color, status_char) = match file.status {
                            FileStatus::Modified => (theme.ansi_fg_yellow(), 'M'),
                            FileStatus::Added => (theme.ansi_fg_green(), 'A'),
                            FileStatus::Deleted => (theme.ansi_fg_red(), 'D'),
                            FileStatus::Renamed => (theme.ansi_fg_blue(), 'R'),
                        };

                        let mut file_item = Flex::row()
                            .with_cross_axis_alignment(CrossAxisAlignment::Center)
                            .with_spacing(8.0);

                        // 状态标记
                        file_item.add_child(
                            Container::new(
                                Text::new(status_char.to_string(), font_family, font_size)
                                    .with_color(status_color)
                                    .with_style(Properties::default().weight(Weight::Bold))
                                    .finish(),
                            )
                            .with_padding_right(4.0)
                            .finish(),
                        );

                        // 文件路径
                        file_item.add_child(
                            Text::new(file.path.clone(), font_family, font_size)
                                .with_color(theme.foreground().into_solid())
                                .finish(),
                        );

                        // 增删行数
                        if file.additions > 0 || file.deletions > 0 {
                            let mut stats = Flex::row().with_spacing(4.0);
                            if file.additions > 0 {
                                stats.add_child(
                                    Text::new(format!("+{}", file.additions), font_family, font_size * 0.85)
                                        .with_color(theme.ansi_fg_green())
                                        .finish(),
                                );
                            }
                            if file.deletions > 0 {
                                stats.add_child(
                                    Text::new(format!("-{}", file.deletions), font_family, font_size * 0.85)
                                        .with_color(theme.ansi_fg_red())
                                        .finish(),
                                );
                            }
                            file_item.add_child(stats.finish());
                        }

                        let file_container = EventHandler::new(
                            Container::new(file_item.finish())
                                .with_background(bg_color)
                                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                                .with_padding_top(8.0)
                                .with_padding_bottom(8.0)
                                .with_padding_left(12.0)
                                .with_padding_right(12.0)
                                .finish(),
                        )
                        .on_left_mouse_down(move |ctx, _, _| {
                            ctx.dispatch_typed_action(BranchSelectorAction::SelectFile(file_idx));
                            DispatchEventResult::StopPropagation
                        })
                        .finish();

                        right_column.add_child(file_container);
                    }
                }
            }
        } else {
            right_column.add_child(
                Text::new("改动文件".to_string(), font_family, font_size)
                    .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                    .with_style(Properties::default().weight(Weight::Semibold))
                    .finish(),
            );

            right_column.add_child(
                Container::new(Empty::new().finish()).with_padding_top(8.0).finish(),
            );

            right_column.add_child(
                Text::new("选择分支或提交查看改动".to_string(), font_family, font_size * 0.95)
                    .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                    .finish(),
            );
        }

        let right_scrollable = ClippedScrollable::vertical(
            self.state.file_scroll_state.clone(),
            right_column.finish(),
            ScrollbarWidth::Custom(6.0),
            theme.nonactive_ui_detail().into(),
            theme.active_ui_detail().into(),
            ElementFill::None,
        )
        .with_overlayed_scrollbar()
        .finish();

        ConstrainedBox::new(right_scrollable)
            .with_min_width(200.0)
            .finish()
    }

    fn render_diff(&self, diff: &FileDiff, theme: &WarpTheme, font_family: FamilyId, font_size: f32) -> Box<dyn Element> {
        let mut diff_column = Flex::column();

        diff_column.add_child(
            Container::new(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_child(
                        Text::new(format!("Diff: {}", diff.file_path), font_family, font_size * 1.0)
                            .with_color(theme.foreground().into_solid())
                            .with_style(Properties::default().weight(Weight::Semibold))
                            .finish(),
                    )
                    .with_child(
                        EventHandler::new(
                            Container::new(
                                Text::new("×".to_string(), font_family, font_size * 1.2)
                                    .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                                    .finish(),
                            )
                            .with_padding_left(8.0)
                            .with_padding_right(8.0)
                            .finish(),
                        )
                        .on_left_mouse_down(|ctx, _, _| {
                            ctx.dispatch_typed_action(BranchSelectorAction::Close);
                            DispatchEventResult::StopPropagation
                        })
                        .finish(),
                    )
                    .finish(),
            )
            .with_padding_bottom(8.0)
            .with_border(Border::bottom(1.0).with_border_fill(theme.outline()))
            .finish(),
        );

        let mut diff_content = Flex::column();
        for hunk in &diff.hunks {
            diff_content.add_child(
                Container::new(
                    Text::new(
                        format!(
                            "@@ -{},{} +{},{} @@",
                            hunk.old_start, hunk.old_count,
                            hunk.new_start, hunk.new_count
                        ),
                        font_family,
                        font_size * 0.8
                    )
                    .with_color(theme.ansi_fg_blue())
                    .finish(),
                )
                .with_background(theme.surface_2())
                .with_padding_left(8.0)
                .with_padding_top(2.0)
                .with_padding_bottom(2.0)
                .finish(),
            );

            for line in &hunk.lines {
                let bg_color: Fill = match line.line_type {
                    DiffLineType::Context => {
                        theme.surface_1().into()
                    }
                    DiffLineType::Delete => {
                        theme.ansi_bg_red().into()
                    }
                    DiffLineType::Add => {
                        theme.ansi_bg_green().into()
                    }
                };
                let (text_color, prefix) = match line.line_type {
                    DiffLineType::Context => {
                        (theme.foreground().into_solid(), " ")
                    }
                    DiffLineType::Delete => {
                        (theme.ansi_fg_red(), "-")
                    }
                    DiffLineType::Add => {
                        (theme.ansi_fg_green(), "+")
                    }
                };

                let line_num_text = match (&line.old_line, &line.new_line) {
                    (Some(old), Some(new)) => format!("{:4} {:4} ", old, new),
                    (Some(old), None) => format!("{:4}     ", old),
                    (None, Some(new)) => format!("     {:4} ", new),
                    (None, None) => "          ".to_string(),
                };

                let mut line_row = Flex::row().with_spacing(4.0);

                line_row.add_child(
                    Text::new(line_num_text, font_family, font_size * 0.75)
                        .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                        .finish(),
                );

                let line_text = format!("{}{}", prefix, line.content);
                line_row.add_child(
                    Text::new(line_text, font_family, font_size * 0.85)
                        .with_color(text_color)
                        .finish(),
                );

                diff_content.add_child(
                    Container::new(line_row.finish())
                        .with_background(bg_color)
                        .with_padding_left(8.0)
                        .with_padding_right(8.0)
                        .with_padding_top(1.0)
                        .with_padding_bottom(1.0)
                        .finish(),
                );
            }
        }

        let diff_scrollable = ClippedScrollable::vertical(
            self.state.diff_scroll_state.clone(),
            diff_content.finish(),
            ScrollbarWidth::Custom(6.0),
            theme.nonactive_ui_detail().into(),
            theme.active_ui_detail().into(),
            ElementFill::None,
        )
        .with_overlayed_scrollbar()
        .finish();

        diff_column.add_child(diff_scrollable);

        diff_column.finish()
    }
}

impl View for BranchSelectorView {
    fn ui_name() -> &'static str {
        "BranchSelectorView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        self.render_content(appearance)
    }
}

impl BackingView for BranchSelectorView {
    type PaneHeaderOverflowMenuAction = ();
    type CustomAction = ();
    type AssociatedData = ();

    fn handle_pane_header_overflow_menu_action(
        &mut self,
        _action: &Self::PaneHeaderOverflowMenuAction,
        _ctx: &mut ViewContext<Self>,
    ) {}

    fn close(&mut self, ctx: &mut ViewContext<Self>) {
        ctx.emit(BranchSelectorViewEvent::Pane(PaneEvent::Close));
    }

    fn focus_contents(&mut self, _ctx: &mut ViewContext<Self>) {}

    fn render_header_content(
        &self,
        _ctx: &view::HeaderRenderContext<'_>,
        _app: &AppContext,
    ) -> view::HeaderContent {
        view::HeaderContent::simple("Git Branches")
    }

    fn set_focus_handle(&mut self, focus_handle: PaneFocusHandle, _ctx: &mut ViewContext<Self>) {
        self.focus_handle = Some(focus_handle);
    }
}

#[derive(Debug, Clone)]
pub enum BranchSelectorAction {
    SelectBranch(usize),
    SelectCommit(usize),
    SelectFile(usize),
    Close,
    OpenContextMenu {
        branch_index: usize,
        position: pathfinder_geometry::vector::Vector2F,
    },
    CloseContextMenu,
    SwitchToBranch(String),
    MergeBranch(String),
    DeleteBranch(String),
}

impl TypedActionView for BranchSelectorView {
    type Action = BranchSelectorAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            BranchSelectorAction::SelectBranch(index) => {
                self.select_branch(*index, ctx);
                ctx.emit(BranchSelectorViewEvent::BranchSelected { index: *index });
            }
            BranchSelectorAction::SelectCommit(commit_index) => {
                self.select_commit(*commit_index, ctx);
                ctx.emit(BranchSelectorViewEvent::CommitSelected { commit_index: *commit_index });
            }
            BranchSelectorAction::SelectFile(file_index) => {
                self.select_file(*file_index, ctx);
                ctx.emit(BranchSelectorViewEvent::FileSelected { file_index: *file_index });
            }
            BranchSelectorAction::Close => {
                self.close(ctx);
            }
            BranchSelectorAction::OpenContextMenu { branch_index, position } => {
                self.state.open_context_menu(position.x(), position.y(), *branch_index);
                ctx.notify();
            }
            BranchSelectorAction::CloseContextMenu => {
                self.state.close_context_menu();
                ctx.notify();
            }
            BranchSelectorAction::SwitchToBranch(branch_name) => {
                ctx.emit(BranchSelectorViewEvent::SwitchBranch { branch_name: branch_name.clone() });
            }
            BranchSelectorAction::MergeBranch(branch_name) => {
                ctx.emit(BranchSelectorViewEvent::MergeBranch { branch_name: branch_name.clone() });
            }
            BranchSelectorAction::DeleteBranch(branch_name) => {
                ctx.emit(BranchSelectorViewEvent::DeleteBranch { branch_name: branch_name.clone() });
            }
        }
    }
}
