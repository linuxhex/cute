use std::cell::RefCell;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use pathfinder_color::ColorU;
use pathfinder_geometry::vector::vec2f;
use cute_core::ui::appearance::Appearance;
use cuteui::elements::{
    Border, ChildAnchor, ChildView, ClippedScrollable, ConstrainedBox, Container, CornerRadius,
    CrossAxisAlignment, DispatchEventResult, Empty, EventHandler, Fill, Flex, Hoverable,
    MainAxisSize, MainAxisAlignment, MouseStateHandle, OffsetPositioning, ParentAnchor,
    ParentElement, ParentOffsetBounds, Padding, Radius, Rect, SavePosition, Scrollable,
    ScrollableElement, ScrollbarWidth, Shrinkable, Stack, Text, UniformList,
};
use cuteui::fonts::{FamilyId, Properties, Weight};
use cuteui::ui_components::components::{UiComponent, UiComponentStyles};
use cuteui::{
    AppContext, Element, Entity, EventContext, ModelHandle,
    SingletonEntity as _, TypedActionView,
    UpdateView, View, ViewContext, ViewHandle,
};

use crate::menu::{Menu, MenuItem, MenuItemFields};
use crate::pane_group::focus_state::PaneFocusHandle;
use crate::pane_group::pane::view;
use crate::pane_group::{BackingView, PaneConfiguration, PaneEvent};
use crate::themes::theme::CuteTheme;
use crate::ui_components::avatar::{Avatar, AvatarContent};
use crate::util::time_format::format_approx_duration_from_now;
use crate::workspace::branch_selector::{
    BranchInfo, BranchSelectorState, ChangedFile, CommitInfo, DiffLineType, FileDiff, FileStatus,
};

// ElementFill 是 Fill 的别名，用于 ClippedScrollable
type ElementFill = Fill;

/// Branch graph colors for different lanes
fn graph_color_for_lane(lane: usize) -> ColorU {
    let colors = [
        ColorU::new(0, 186, 255, 255),   // Blue
        ColorU::new(255, 123, 114, 255),  // Red/Coral
        ColorU::new(57, 211, 83, 255),    // Green
        ColorU::new(255, 189, 64, 255),   // Orange
        ColorU::new(187, 134, 252, 255),  // Purple
        ColorU::new(0, 217, 191, 255),    // Teal
    ];
    colors[lane % colors.len()]
}

/// 三次贝塞尔曲线插值
fn cubic_bezier(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let u = 1.0 - t;
    u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
}

/// A segment in a single graph row, parsed from `git log --graph` output.
/// Each lane column (2 chars wide) maps to one segment.
#[derive(Debug, Clone)]
enum GraphSegment {
    /// Vertical line through this lane
    Vertical { lane: usize },
    /// Commit dot (asterisk) in this lane
    Commit { lane: usize },
    /// Diagonal going right-down: `\` (from this lane to lane+1)
    DiagonalRight { lane: usize },
    /// Diagonal going left-down: `/` (from lane+1 to this lane)
    DiagonalLeft { lane: usize },
    /// Horizontal line connecting lane and lane+1
    Horizontal { lane: usize },
}

/// Parse a single graph line string into a list of segments.
///
/// Git log --graph output format uses 2-char wide columns per lane.
/// Column positions: 0-1 = lane 0, 2-3 = lane 1, 4-5 = lane 2, etc.
/// The primary character is at the even index (0, 2, 4, ...).
/// Some characters like `\` and `/` appear in the odd position (1, 3, 5, ...)
/// because they connect adjacent lanes — they belong to the lane on their left.
fn parse_graph_line(graph: &str) -> Vec<GraphSegment> {
    let chars: Vec<char> = graph.chars().collect();
    let mut segments = Vec::new();

    // Process each 2-char column
    let mut lane = 0;
    let mut ci = 0;
    while ci < chars.len() {
        let c1 = if ci < chars.len() { chars[ci] } else { ' ' };
        let c2 = if ci + 1 < chars.len() { chars[ci + 1] } else { ' ' };

        match c1 {
            '*' => {
                // Commit dot in this lane; c2 can be ' ' or '|'
                segments.push(GraphSegment::Commit { lane });
            }
            '|' => {
                // Vertical line in this lane
                // c2 could be '\' or '`' (fork/split going right from this lane)
                // or '/' or '\'' (merge coming from the right)
                // or ' ' (plain vertical)
                if c2 == '\\' || c2 == '`' {
                    // Fork: this lane has vertical + a branch going right
                    segments.push(GraphSegment::Vertical { lane });
                    // The diagonal starts at this lane going right — it will be
                    // drawn as a diagonal from (lane_x, y_mid) to (lane_x(lane+1), y_bottom)
                    segments.push(GraphSegment::DiagonalRight { lane });
                } else if c2 == '/' || c2 == '\'' {
                    // Merge: vertical + a branch coming from the right
                    segments.push(GraphSegment::Vertical { lane });
                    segments.push(GraphSegment::DiagonalLeft { lane });
                } else {
                    segments.push(GraphSegment::Vertical { lane });
                }
            }
            '\\' | '`' => {
                // Diagonal going right from this lane (appears at even position after |)
                segments.push(GraphSegment::DiagonalRight { lane });
            }
            '/' => {
                // Diagonal going left — merges into this lane
                segments.push(GraphSegment::DiagonalLeft { lane });
            }
            '\'' => {
                // Same as / in some git graph styles
                segments.push(GraphSegment::DiagonalLeft { lane });
            }
            '_' | '-' => {
                // Horizontal connector
                segments.push(GraphSegment::Horizontal { lane });
            }
            ' ' | '.' | 'o' | '+' => {
                // Space or minor characters — check c2 for diagonals
                // A '/' at c2 position means a merge diagonal that belongs to this lane
                if c2 == '/' || c2 == '\'' {
                    segments.push(GraphSegment::DiagonalLeft { lane });
                } else if c2 == '\\' || c2 == '`' {
                    segments.push(GraphSegment::DiagonalRight { lane });
                }
                // Otherwise nothing in this lane
            }
            _ => {
                // Unknown char — skip
            }
        }

        lane += 1;
        ci += 2;
    }

    segments
}

/// Pre-compute all graph segments for each commit row.
/// Handles parsing git graph lines and absorbing pure-graph rows between commits.
/// git log --graph (without --first-parent) already produces full branch curves,
/// so we don't need to manually add merge curves.
fn compute_all_segments(branch: &BranchInfo) -> Vec<Vec<GraphSegment>> {
    let mut all_segments: Vec<Vec<GraphSegment>> = Vec::new();

    for (commit_idx, _commit) in branch.recent_commits.iter().enumerate() {
        let graph_row_idx = branch.commit_row_indices.get(commit_idx).copied().unwrap_or(commit_idx);

        let graph_line = branch.graph_lines.get(graph_row_idx)
            .map(|g| g.as_str())
            .unwrap_or("");
        let mut segments = parse_graph_line(graph_line);

        // Absorb pure-graph rows between this commit and the next
        let next_graph_row_idx = if commit_idx + 1 < branch.recent_commits.len() {
            branch.commit_row_indices.get(commit_idx + 1).copied().unwrap_or(graph_row_idx + 1)
        } else {
            branch.graph_lines.len()
        };

        for between_idx in (graph_row_idx + 1)..next_graph_row_idx {
            if let Some(between_line) = branch.graph_lines.get(between_idx) {
                for seg in parse_graph_line(between_line) {
                    match seg {
                        GraphSegment::Vertical { lane: _ }
                        | GraphSegment::DiagonalRight { lane: _ }
                        | GraphSegment::DiagonalLeft { lane: _ } => {
                            let already_has = segments.iter().any(|s|
                                std::mem::discriminant(s) == std::mem::discriminant(&seg)
                                && match (s, &seg) {
                                    (GraphSegment::Vertical { lane: a }, GraphSegment::Vertical { lane: b }) => a == b,
                                    (GraphSegment::DiagonalRight { lane: a }, GraphSegment::DiagonalRight { lane: b }) => a == b,
                                    (GraphSegment::DiagonalLeft { lane: a }, GraphSegment::DiagonalLeft { lane: b }) => a == b,
                                    _ => false,
                                }
                            );
                            if !already_has {
                                segments.push(seg);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        all_segments.push(segments);
    }

    all_segments
}

/// Build the graph slice for a SINGLE commit row (y_offset = 0).
///
/// The commit list is virtualized with `UniformList`, so every row renders its
/// own graph independently. Because lane colors are stable per lane
/// (`graph_color_for_lane`), the vertical slices of the same lane on adjacent
/// rows line up into a visually continuous line.
fn build_row_graph_stack(
    segments: &[GraphSegment],
    is_merge: bool,
    is_head: bool,
    row_height: f32,
    lane_spacing: f32,
    graph_col_width: f32,
    theme: &CuteTheme,
) -> Box<dyn Element> {
    let lw = 2.0;
    let half_lw = lw / 2.0;
    let normal_dot_size = 6.0;
    let merge_dot_size = 8.0;

    fn lane_x(lane: usize, lane_spacing: f32) -> f32 {
        8.0 + lane as f32 * lane_spacing + lane_spacing / 2.0
    }

    let mut stack = Stack::new();
    let dot_y = row_height * 0.5;

    for seg in segments {
        match seg {
            GraphSegment::Vertical { lane } => {
                let x = lane_x(*lane, lane_spacing);
                let color = graph_color_for_lane(*lane);

                let line_rect = Rect::new()
                    .with_background(Fill::Solid(color))
                    .finish();
                let constrained_line = ConstrainedBox::new(line_rect)
                    .with_min_width(lw)
                    .with_max_width(lw)
                    .with_min_height(row_height)
                    .with_max_height(row_height)
                    .finish();
                stack = stack.with_positioned_child(
                    constrained_line,
                    OffsetPositioning::offset_from_parent(
                        vec2f(x - half_lw, 0.0),
                        ParentOffsetBounds::Unbounded,
                        ParentAnchor::TopLeft,
                        ChildAnchor::TopLeft,
                    ),
                );
            }
            GraphSegment::Commit { lane } => {
                let x = lane_x(*lane, lane_spacing);
                let color = graph_color_for_lane(*lane);
                let dot_size = if is_merge { merge_dot_size } else { normal_dot_size };

                // Vertical line through commit
                let line_rect = Rect::new()
                    .with_background(Fill::Solid(color))
                    .finish();
                let constrained_line = ConstrainedBox::new(line_rect)
                    .with_min_width(lw)
                    .with_max_width(lw)
                    .with_min_height(row_height)
                    .with_max_height(row_height)
                    .finish();
                stack = stack.with_positioned_child(
                    constrained_line,
                    OffsetPositioning::offset_from_parent(
                        vec2f(x - half_lw, 0.0),
                        ParentOffsetBounds::Unbounded,
                        ParentAnchor::TopLeft,
                        ChildAnchor::TopLeft,
                    ),
                );

                // HEAD 外圈高亮（先画，位于 dot 下层，accent_overlay 半透明形成圆环）
                if is_head {
                    let ring_size = dot_size + 6.0;
                    let ring_rect = Rect::new()
                        .with_background(theme.accent_overlay())
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(ring_size / 2.0)))
                        .finish();
                    let constrained_ring = ConstrainedBox::new(ring_rect)
                        .with_min_width(ring_size)
                        .with_max_width(ring_size)
                        .with_min_height(ring_size)
                        .with_max_height(ring_size)
                        .finish();
                    stack = stack.with_positioned_child(
                        constrained_ring,
                        OffsetPositioning::offset_from_parent(
                            vec2f(x - ring_size / 2.0, dot_y - ring_size / 2.0),
                            ParentOffsetBounds::Unbounded,
                            ParentAnchor::TopLeft,
                            ChildAnchor::TopLeft,
                        ),
                    );
                }

                // Commit dot
                let dot_rect = Rect::new()
                    .with_background(Fill::Solid(color))
                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(dot_size / 2.0)))
                    .finish();
                let constrained_dot = ConstrainedBox::new(dot_rect)
                    .with_min_width(dot_size)
                    .with_max_width(dot_size)
                    .with_min_height(dot_size)
                    .with_max_height(dot_size)
                    .finish();
                stack = stack.with_positioned_child(
                    constrained_dot,
                    OffsetPositioning::offset_from_parent(
                        vec2f(x - dot_size / 2.0, dot_y - dot_size / 2.0),
                        ParentOffsetBounds::Unbounded,
                        ParentAnchor::TopLeft,
                        ChildAnchor::TopLeft,
                    ),
                );
            }
            GraphSegment::DiagonalRight { lane } => {
                let x1 = lane_x(*lane, lane_spacing);
                let x2 = lane_x(*lane + 1, lane_spacing);
                let color = graph_color_for_lane(*lane);

                let dy = row_height;
                let steps = (dy / 1.5).ceil().max(4.0) as usize;

                for i in 0..steps {
                    let t0 = i as f32 / steps as f32;
                    let t1 = (i + 1) as f32 / steps as f32;

                    let sx = cubic_bezier(x1, x1, x2, x2, t0);
                    let sy = cubic_bezier(0.0, dy * 0.5, dy * 0.5, dy, t0);
                    let ey = cubic_bezier(0.0, dy * 0.5, dy * 0.5, dy, t1);

                    let sh = (ey - sy).max(0.5);

                    let seg_rect = Rect::new()
                        .with_background(Fill::Solid(color))
                        .finish();
                    let constrained_seg = ConstrainedBox::new(seg_rect)
                        .with_min_width(lw)
                        .with_max_width(lw)
                        .with_min_height(sh)
                        .with_max_height(sh)
                        .finish();
                    stack = stack.with_positioned_child(
                        constrained_seg,
                        OffsetPositioning::offset_from_parent(
                            vec2f(sx - half_lw, sy),
                            ParentOffsetBounds::Unbounded,
                            ParentAnchor::TopLeft,
                            ChildAnchor::TopLeft,
                        ),
                    );
                }
            }
            GraphSegment::DiagonalLeft { lane } => {
                let x1 = lane_x(*lane + 1, lane_spacing);
                let x2 = lane_x(*lane, lane_spacing);
                let color = graph_color_for_lane(*lane + 1);

                let dy = row_height;
                let steps = (dy / 1.5).ceil().max(4.0) as usize;

                for i in 0..steps {
                    let t0 = i as f32 / steps as f32;
                    let t1 = (i + 1) as f32 / steps as f32;

                    let sx = cubic_bezier(x1, x1, x2, x2, t0);
                    let sy = cubic_bezier(0.0, dy * 0.5, dy * 0.5, dy, t0);
                    let ey = cubic_bezier(0.0, dy * 0.5, dy * 0.5, dy, t1);

                    let sh = (ey - sy).max(0.5);

                    let seg_rect = Rect::new()
                        .with_background(Fill::Solid(color))
                        .finish();
                    let constrained_seg = ConstrainedBox::new(seg_rect)
                        .with_min_width(lw)
                        .with_max_width(lw)
                        .with_min_height(sh)
                        .with_max_height(sh)
                        .finish();
                    stack = stack.with_positioned_child(
                        constrained_seg,
                        OffsetPositioning::offset_from_parent(
                            vec2f(sx - half_lw, sy),
                            ParentOffsetBounds::Unbounded,
                            ParentAnchor::TopLeft,
                            ChildAnchor::TopLeft,
                        ),
                    );
                }
            }
            GraphSegment::Horizontal { lane } => {
                let x1 = lane_x(*lane, lane_spacing);
                let x2 = lane_x(*lane + 1, lane_spacing);
                let color = graph_color_for_lane(*lane);

                let h_rect = Rect::new()
                    .with_background(Fill::Solid(color))
                    .finish();
                let constrained_h = ConstrainedBox::new(h_rect)
                    .with_min_width(x2 - x1 + lw)
                    .with_max_width(x2 - x1 + lw)
                    .with_min_height(lw)
                    .with_max_height(lw)
                    .finish();
                stack = stack.with_positioned_child(
                    constrained_h,
                    OffsetPositioning::offset_from_parent(
                        vec2f(x1 - half_lw, dot_y - half_lw),
                        ParentOffsetBounds::Unbounded,
                        ParentAnchor::TopLeft,
                        ChildAnchor::TopLeft,
                    ),
                );
            }
        }
    }

    ConstrainedBox::new(stack.finish())
        .with_min_width(graph_col_width)
        .with_max_width(graph_col_width)
        .with_min_height(row_height)
        .with_max_height(row_height)
        .finish()
}

/// 提交列表的不可变快照，clone 一份进 `UniformList` builder 闭包。
/// theme / font 在 builder 内通过 appearance 现取，这里只存数据与渲染参数。
struct CommitListSnapshot {
    commits: Vec<CommitInfo>,
    all_segments: Vec<Vec<GraphSegment>>,
    is_merge_flags: Vec<bool>,
    selected_commit_index: Option<usize>,
    graph_col_width: f32,
    row_height: f32,
    lane_spacing: f32,
    font_family: FamilyId,
    font_size: f32,
}

/// 截断提交消息到指定字符数（按 char 计数，避免截断多字节字符）
fn truncate_msg(msg: &str, max_chars: usize) -> String {
    let chars: Vec<char> = msg.chars().collect();
    if chars.len() > max_chars {
        format!("{}…", chars.iter().take(max_chars).collect::<String>())
    } else {
        msg.to_string()
    }
}

/// 作者邮箱简单哈希，用于给头像分配稳定的 lane 颜色
fn lane_for_email(email: &str) -> usize {
    let mut h: u32 = 0;
    for b in email.bytes() {
        h = h.wrapping_mul(31).wrapping_add(b as u32);
    }
    (h as usize) % 6
}

/// 渲染单个 ref 装饰胶囊（HEAD / 分支 / 标签）
fn render_ref_badge(
    ref_str: &str,
    theme: &CuteTheme,
    font_family: FamilyId,
    font_size: f32,
) -> Box<dyn Element> {
    let is_head = ref_str.contains("HEAD");
    let is_tag = ref_str.starts_with("tag:");
    // 显示文本：去掉 "tag:" 前缀；"HEAD -> main" 用箭头更紧凑
    let label = if is_tag {
        ref_str.trim_start_matches("tag:").trim().to_string()
    } else {
        ref_str.replace(" -> ", " → ")
    };

    let (bg, fg): (Fill, ColorU) = if is_head {
        (theme.accent_overlay().into(), theme.ansi_fg_green())
    } else if is_tag {
        (theme.surface_3().into(), theme.ansi_fg_yellow())
    } else {
        (theme.surface_2().into(), theme.foreground().into_solid())
    };

    let mut text = Text::new(label, font_family, font_size * 0.7).with_color(fg);
    if is_head {
        text = text.with_style(Properties::default().weight(Weight::Bold));
    }

    Container::new(text.finish())
        .with_background(bg)
        .with_padding_left(4.0)
        .with_padding_right(4.0)
        .with_padding_top(1.0)
        .with_padding_bottom(1.0)
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(3.0)))
        .finish()
}

/// 渲染作者首字母头像（背景色由邮箱哈希决定，保证稳定）
fn render_author_avatar(
    author: &str,
    email: &str,
    appearance: &Appearance,
    font_size: f32,
) -> Box<dyn Element> {
    let bg_color = graph_color_for_lane(lane_for_email(email));
    let size = (font_size * 1.5).max(14.0);
    Avatar::new(
        AvatarContent::DisplayName(author.to_string()),
        UiComponentStyles {
            width: Some(size),
            height: Some(size),
            border_radius: Some(CornerRadius::with_all(Radius::Percentage(50.))),
            font_family_id: Some(appearance.ui_font_family()),
            font_weight: Some(Weight::Bold),
            background: Some(Fill::Solid(bg_color)),
            font_size: Some(size * 0.5),
            font_color: Some(ColorU::new(255, 255, 255, 255)),
            ..Default::default()
        },
    )
    .build()
    .finish()
}

/// 渲染单个提交行（`UniformList` 的一个等高 item）。
/// 左侧：该行的分支图片段；右侧：IDEA 风格紧凑双行提交信息。
fn render_commit_row(
    snapshot: &CommitListSnapshot,
    idx: usize,
    appearance: &Appearance,
    position_id: &str,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let font_family = snapshot.font_family;
    let font_size = snapshot.font_size;
    let row_height = snapshot.row_height;
    let commit = match snapshot.commits.get(idx) {
        Some(c) => c,
        None => return Empty::new().finish(),
    };
    let is_merge = snapshot.is_merge_flags.get(idx).copied().unwrap_or(false);
    let is_head = commit.is_head;
    let is_selected = snapshot.selected_commit_index == Some(idx);

    // 左侧：单行分支图
    let graph = build_row_graph_stack(
        snapshot
            .all_segments
            .get(idx)
            .map(|v| v.as_slice())
            .unwrap_or(&[]),
        is_merge,
        is_head,
        row_height,
        snapshot.lane_spacing,
        snapshot.graph_col_width,
        theme,
    );

    // 右侧：提交信息（紧凑双行）
    let mut info = Flex::column().with_spacing(2.0);

    // 行1：提交消息 + refs 胶囊
    let mut row1 = Flex::row()
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_spacing(6.0);
    row1.add_child(
        Text::new(truncate_msg(&commit.message, 48), font_family, font_size * 0.9)
            .with_color(theme.foreground().into_solid())
            .finish(),
    );
    for r in commit.refs.iter().take(3) {
        row1.add_child(render_ref_badge(r, theme, font_family, font_size));
    }
    info.add_child(row1.finish());

    // 行2：头像 + 作者 · 相对时间 ... hash(右对齐)
    let mut row2 = Flex::row()
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_spacing(5.0);
    row2.add_child(render_author_avatar(
        &commit.author,
        &commit.author_email,
        appearance,
        font_size,
    ));
    row2.add_child(
        Text::new(commit.author.clone(), font_family, font_size * 0.72)
            .with_color(theme.ansi_fg_cyan())
            .finish(),
    );
    row2.add_child(
        Text::new("·".to_string(), font_family, font_size * 0.72)
            .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
            .finish(),
    );
    row2.add_child(
        Text::new(
            format_approx_duration_from_now(commit.timestamp),
            font_family,
            font_size * 0.72,
        )
        .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
        .finish(),
    );
    // 弹性间距，把 hash 推到右侧
    row2.add_child(Shrinkable::new(1.0, Empty::new().finish()).finish());
    let hash_short: String = commit.hash.chars().take(7).collect();
    let hash_color = if is_merge {
        theme.ansi_fg_magenta()
    } else {
        theme.ansi_fg_yellow()
    };
    row2.add_child(
        Text::new(hash_short, font_family, font_size * 0.72)
            .with_color(hash_color)
            .with_style(Properties::default().weight(Weight::Bold))
            .finish(),
    );
    info.add_child(row2.finish());

    let info_padded = Container::new(info.finish())
        .with_padding_left(6.0)
        .with_padding_top(2.0)
        .with_padding_bottom(2.0)
        .finish();

    // 整行：graph + info
    let mut row = Flex::row()
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_spacing(0.0);
    row.add_child(graph);
    row.add_child(Shrinkable::new(1.0, info_padded).finish());

    // 选中背景（覆盖整行）
    let bg: Fill = if is_selected {
        theme.accent_overlay().into()
    } else {
        Fill::None
    };
    let row_container = Container::new(row.finish())
        .with_background(bg)
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.0)))
        .finish();

    // 交互：左键选中，右键菜单
    let position_id_for_closure = position_id.to_string();
    let interactive = EventHandler::new(row_container)
        .on_left_mouse_down(move |ctx, _, _| {
            ctx.dispatch_typed_action(BranchSelectorAction::SelectCommit(idx));
            DispatchEventResult::StopPropagation
        })
        .on_right_mouse_down(move |event: &mut EventContext, _, pos| {
            let offset =
                if let Some(parent_bounds) = event.element_position_by_id(&position_id_for_closure) {
                    pos - parent_bounds.origin()
                } else {
                    pos
                };
            event.dispatch_typed_action(BranchSelectorAction::OpenCommitContextMenu {
                commit_index: idx,
                position: offset,
            });
            DispatchEventResult::StopPropagation
        })
        .finish();

    // 固定行高，保证 UniformList 等高
    ConstrainedBox::new(interactive)
        .with_min_height(row_height)
        .with_max_height(row_height)
        .finish()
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
    OpenDiffRequested,
    CreateBranchFromCommit { base_ref: String },
    ViewCommitDetails { commit_hash: String },
    ResetToCommit { commit_hash: String },
    CherryPick { commit_hash: String },
    OpenInEditor { file_path: String },
    ViewFileHistory { file_path: String },
    ViewInBrowser { branch_name: String },
}

impl Entity for BranchSelectorView {
    type Event = BranchSelectorViewEvent;
}

pub struct BranchSelectorView {
    pane_configuration: ModelHandle<PaneConfiguration>,
    focus_handle: Option<PaneFocusHandle>,
    pub state: BranchSelectorState,
    /// Unique ID used to position this view for context menu positioning
    position_id: String,
    /// Mouse state handles for file list items (to track click_count across renders)
    file_mouse_states: RefCell<Vec<MouseStateHandle>>,
    /// Context menu using the Menu system
    context_menu: ViewHandle<Menu<BranchSelectorAction>>,
}

impl BranchSelectorView {
    pub fn new(ctx: &mut ViewContext<Self>) -> Self {
        let pane_configuration = ctx.add_model(|_ctx| {
            let config = PaneConfiguration::new("Git Branches");
            config
        });

        // Create context menu using the Menu system with better styling
        // 使用 without_item_action_dispatch() 让Menu只emit Event，不dispatch action
        // 因为PaneView的Action类型是PaneAction，无法接收BranchSelectorAction
        let context_menu = ctx.add_typed_action_view(|ctx| {
            let theme = Appearance::as_ref(ctx).theme();
            Menu::new()
                .with_width(200.0)
                .with_border(Border::all(1.0).with_border_color(theme.outline().into()))
                .with_drop_shadow()
                .prevent_interaction_with_other_elements()
                .without_item_action_dispatch()
        });
        ctx.subscribe_to_view(&context_menu, |me, _, event, ctx| {
            me.handle_menu_action(event, ctx);
        });

        Self {
            pane_configuration,
            focus_handle: None,
            state: BranchSelectorState::new(),
            position_id: format!("branch_selector_{}", uuid::Uuid::new_v4()),
            file_mouse_states: RefCell::new(Vec::new()),
            context_menu,
        }
    }

    pub fn pane_configuration(&self) -> ModelHandle<PaneConfiguration> {
        self.pane_configuration.clone()
    }

    pub fn set_repo_path(&mut self, repo_path: PathBuf, ctx: &mut ViewContext<Self>) {
        self.state.repo_path = Some(repo_path);
        ctx.notify();
    }

    pub fn set_branches(
        &mut self,
        branches: Vec<BranchInfo>,
        current_branch: Option<String>,
        ctx: &mut ViewContext<Self>,
    ) {
        self.state.branches = branches;
        self.state.current_branch = current_branch.clone();

        // 自动选中当前分支（不清空 changed_files）
        if let Some(ref current) = current_branch {
            if let Some(idx) = self
                .state
                .branches
                .iter()
                .position(|b| &b.name == current && !b.is_remote)
            {
                // 直接设置索引，不清空 changed_files
                if idx < self.state.branches.len() {
                    self.state.selected_branch_index = Some(idx);
                    self.state.selected_commit_index = None;
                    // 不清空 changed_files，让调用方决定是否加载
                }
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

    /// Handle Menu system events
    fn handle_menu_action(&mut self, event: &crate::menu::Event, ctx: &mut ViewContext<Self>) {
        use crate::menu::Event;
        match event {
            Event::Close { via_select_item: _ } => {
                self.state.close_context_menu();
                ctx.notify();
            }
            Event::ItemSelected => {
                // 获取选中的菜单项并手动执行其action
                let menu = self.context_menu.as_ref(ctx);
                let selected_item = menu.selected_item();
                if let Some(menu_item) = selected_item {
                    let action = menu_item.item_on_select_action();
                    if let Some(action) = action {
                        // 直接调用handle_action
                        self.handle_action(action, ctx);
                    }
                }
                self.state.close_context_menu();
                ctx.notify();
            }
            Event::ItemHovered => {}
        }
    }

    /// Build menu items for the context menu
    fn build_menu_items(&self) -> Vec<MenuItem<BranchSelectorAction>> {
        let mut items = Vec::new();

        for item in self.state.available_context_menu_items() {
            match item {
                crate::workspace::branch_selector::ContextMenuItem::SwitchToBranch => {
                    if let Some(target_branch) = self.state.context_menu_target() {
                        let bn = target_branch.name.clone();
                        items.push(
                            MenuItemFields::new("切换到此分支")
                                .with_on_select_action(BranchSelectorAction::SwitchToBranch(bn))
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::MergeIntoCurrent => {
                    if let Some(target_branch) = self.state.context_menu_target() {
                        let bn = target_branch.name.clone();
                        items.push(
                            MenuItemFields::new("合并到当前分支")
                                .with_on_select_action(BranchSelectorAction::MergeBranch(bn))
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::CreateNewBranch => {
                    if let Some(target_branch) = self.state.context_menu_target() {
                        let bn = target_branch.name.clone();
                        items.push(
                            MenuItemFields::new("从此创建新分支")
                                .with_on_select_action(
                                    BranchSelectorAction::OpenCreateBranchModal { base_ref: bn },
                                )
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::DeleteBranch => {
                    if let Some(target_branch) = self.state.context_menu_target() {
                        let bn = target_branch.name.clone();
                        items.push(
                            MenuItemFields::new("删除分支")
                                .with_on_select_action(BranchSelectorAction::DeleteBranch(bn))
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::ViewCommitDetails => {
                    if let Some(commit) = self.state.context_menu_commit() {
                        let hash = commit.hash.clone();
                        let short_hash = if hash.len() > 7 { &hash[..7] } else { &hash };
                        items.push(
                            MenuItemFields::new(format!("查看提交: {}", short_hash))
                                .with_on_select_action(BranchSelectorAction::ViewCommitDetails(
                                    hash,
                                ))
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::CreateBranchFromCommit => {
                    if let Some(commit) = self.state.context_menu_commit() {
                        let hash = commit.hash.clone();
                        let short_hash = if hash.len() > 7 { &hash[..7] } else { &hash };
                        items.push(
                            MenuItemFields::new(format!("从此提交创建分支 ({})", short_hash))
                                .with_on_select_action(
                                    BranchSelectorAction::OpenCreateBranchModal { base_ref: hash },
                                )
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::ResetToCommit => {
                    if let Some(commit) = self.state.context_menu_commit() {
                        let hash = commit.hash.clone();
                        items.push(
                            MenuItemFields::new("重置到此提交")
                                .with_on_select_action(BranchSelectorAction::ResetToCommit(hash))
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::CherryPick => {
                    if let Some(commit) = self.state.context_menu_commit() {
                        let hash = commit.hash.clone();
                        items.push(
                            MenuItemFields::new("Cherry Pick")
                                .with_on_select_action(BranchSelectorAction::CherryPick(hash))
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::CopyCommitHash => {
                    if let Some(commit) = self.state.context_menu_commit() {
                        let hash = commit.hash.clone();
                        items.push(
                            MenuItemFields::new("复制提交哈希")
                                .with_on_select_action(BranchSelectorAction::CopyCommitHash(hash))
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::ViewDiff => {
                    if let Some(_file) = self.state.context_menu_file() {
                        items.push(
                            MenuItemFields::new("查看 Diff")
                                .with_on_select_action(BranchSelectorAction::OpenDiffViewer)
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::OpenInEditor => {
                    if let Some(file) = self.state.context_menu_file() {
                        let path = file.path.clone();
                        items.push(
                            MenuItemFields::new("在编辑器中打开")
                                .with_on_select_action(BranchSelectorAction::OpenInEditor(path))
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::CopyFilePath => {
                    if let Some(file) = self.state.context_menu_file() {
                        let path = file.path.clone();
                        items.push(
                            MenuItemFields::new("复制文件路径")
                                .with_on_select_action(BranchSelectorAction::CopyFilePath(path))
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::ViewFileHistory => {
                    if let Some(file) = self.state.context_menu_file() {
                        let path = file.path.clone();
                        items.push(
                            MenuItemFields::new("查看文件历史")
                                .with_on_select_action(BranchSelectorAction::ViewFileHistory(path))
                                .into_item(),
                        );
                    }
                }
                crate::workspace::branch_selector::ContextMenuItem::ViewInBrowser => {
                    if let Some(target_branch) = self.state.context_menu_target() {
                        let bn = target_branch.name.clone();
                        items.push(
                            MenuItemFields::new("在浏览器中查看")
                                .with_on_select_action(BranchSelectorAction::ViewInBrowser(bn))
                                .into_item(),
                        );
                    }
                }
                _ => continue,
            }
        }

        items
    }

    fn render_content(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let mut content = Flex::column()
            .with_main_axis_size(MainAxisSize::Max);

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

        // 关闭按钮 - 始终显示，带背景色
        header_row.add_child(
            EventHandler::new(
                Container::new(
                    Text::new("×".to_string(), font_family, font_size * 1.3)
                        .with_color(theme.foreground().into_solid())
                        .finish(),
                )
                .with_background(theme.surface_2())
                .with_padding_top(4.0)
                .with_padding_bottom(4.0)
                .with_padding_left(10.0)
                .with_padding_right(10.0)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(5.0)))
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

        // 主体：三栏布局 - 设置最小宽度确保三栏都能显示
        let mut body = Flex::row();

        // 左栏：分支列表 (最小280px)
        let left_column = self.render_branch_list(theme, font_family, font_size, &self.position_id);
        body.add_child(
            Shrinkable::new(
                1.0,
                ConstrainedBox::new(
                    Container::new(left_column)
                        .with_border(Border::right(1.0).with_border_fill(theme.outline()))
                        .with_padding_top(16.0)
                        .with_padding_bottom(16.0)
                        .with_padding_left(20.0)
                        .with_padding_right(12.0)
                        .finish(),
                )
                .with_min_width(280.0)
                .finish(),
            )
            .finish(),
        );

        // 中栏：分支详情 (最小400px)
        let middle_column =
            self.render_branch_detail(theme, font_family, font_size, &self.position_id);
        body.add_child(
            Shrinkable::new(
                1.0,
                ConstrainedBox::new(
                    Container::new(middle_column)
                        .with_border(Border::right(1.0).with_border_fill(theme.outline()))
                        .with_padding_top(16.0)
                        .with_padding_bottom(16.0)
                        .with_padding_left(16.0)
                        .with_padding_right(16.0)
                        .finish(),
                )
                .with_min_width(400.0)
                .finish(),
            )
            .finish(),
        );

        // 右栏：改动文件列表 (最小280px)
        let right_column = self.render_file_list(theme, font_family, font_size, &self.position_id);
        body.add_child(
            Shrinkable::new(
                1.0,
                ConstrainedBox::new(
                    Container::new(right_column)
                        .with_padding_top(16.0)
                        .with_padding_bottom(16.0)
                        .with_padding_left(12.0)
                        .with_padding_right(20.0)
                        .finish(),
                )
                .with_min_width(280.0)
                .finish(),
            )
            .finish(),
        );

        content.add_child(
            Shrinkable::new(
                1.0,
                Container::new(body.finish())
                    .with_padding_top(8.0)
                    .with_padding_bottom(8.0)
                    .finish(),
            )
            .finish(),
        );

        // 主内容 - 点击时关闭菜单
        let main_content = EventHandler::new(
            Container::new(content.finish())
                .with_background(theme.surface_1())
                .finish(),
        )
        .on_left_mouse_down(|ctx, _, _| {
            ctx.dispatch_typed_action(BranchSelectorAction::CloseContextMenu);
            DispatchEventResult::PropagateToParent
        })
        .finish();

        // 用 SavePosition 包裹主内容，保存位置供右键菜单定位使用
        let positioned_content = SavePosition::new(main_content, &self.position_id).finish();

        // 构建最终内容（可能包含Diff Modal或文件历史Modal）
        let final_content = if self.state.diff_viewer_open {
            if let Some(diff) = &self.state.current_diff {
                // Diff Modal弹窗 - 全屏覆盖
                let diff_modal = self.render_diff_modal(diff, theme, font_family, font_size);

                let mut stack = Stack::new();
                stack.add_child(positioned_content);
                // Diff Modal作为全屏覆盖层
                stack.add_positioned_overlay_child(
                    diff_modal,
                    OffsetPositioning::offset_from_parent(
                        vec2f(0.0, 0.0),
                        ParentOffsetBounds::WindowByPosition,
                        ParentAnchor::TopLeft,
                        ChildAnchor::TopLeft,
                    ),
                );
                stack.finish()
            } else {
                positioned_content
            }
        } else if self.state.file_history_open {
            // 文件历史Modal弹窗
            let history_modal = self.render_file_history_modal(theme, font_family, font_size);

            let mut stack = Stack::new();
            stack.add_child(positioned_content);
            stack.add_positioned_overlay_child(
                history_modal,
                OffsetPositioning::offset_from_parent(
                    vec2f(0.0, 0.0),
                    ParentOffsetBounds::WindowByPosition,
                    ParentAnchor::TopLeft,
                    ChildAnchor::TopLeft,
                ),
            );
            stack.finish()
        } else if self.state.create_branch_modal_open {
            // 创建分支Modal弹窗
            let create_branch_modal =
                self.render_create_branch_modal(theme, font_family, font_size);

            let mut stack = Stack::new();
            stack.add_child(positioned_content);
            stack.add_positioned_overlay_child(
                create_branch_modal,
                OffsetPositioning::offset_from_parent(
                    vec2f(0.0, 0.0),
                    ParentOffsetBounds::WindowByPosition,
                    ParentAnchor::TopLeft,
                    ChildAnchor::TopLeft,
                ),
            );
            stack.finish()
        } else {
            positioned_content
        };

        // 右键菜单叠加 - 使用 Menu 系统
        if self.state.context_menu_open {
            // 菜单位置：使用保存的相对坐标
            let menu_pos = vec2f(
                self.state.context_menu_position.0,
                self.state.context_menu_position.1,
            );

            // 使用 Stack 来叠加右键菜单
            let mut stack = Stack::new();
            stack.add_child(final_content);
            // 使用 ChildView 渲染 Menu
            stack.add_positioned_overlay_child(
                ChildView::new(&self.context_menu).finish(),
                OffsetPositioning::offset_from_parent(
                    menu_pos,
                    ParentOffsetBounds::WindowByPosition,
                    ParentAnchor::TopLeft,
                    ChildAnchor::TopLeft,
                ),
            );
            stack.finish()
        } else {
            final_content
        }
    }

    /// Render Diff as a full-screen modal overlay
    fn render_diff_modal(
        &self,
        diff: &FileDiff,
        theme: &CuteTheme,
        font_family: FamilyId,
        font_size: f32,
    ) -> Box<dyn Element> {
        // 全屏背景层
        let mut modal_content = Flex::column();

        // 标题栏
        let mut header = Flex::row()
            .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
            .with_cross_axis_alignment(CrossAxisAlignment::Center);

        header.add_child(
            Text::new(
                format!("Diff: {}", diff.file_path),
                font_family,
                font_size * 1.2,
            )
            .with_color(theme.foreground().into_solid())
            .with_style(Properties::default().weight(Weight::Bold))
            .finish(),
        );

        // 关闭按钮
        header.add_child(
            EventHandler::new(
                Container::new(
                    Text::new("×".to_string(), font_family, font_size * 1.5)
                        .with_color(theme.foreground().into_solid())
                        .finish(),
                )
                .with_padding_left(12.0)
                .with_padding_right(12.0)
                .with_padding_top(6.0)
                .with_padding_bottom(6.0)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                .finish(),
            )
            .on_left_mouse_down(|ctx, _, _| {
                ctx.dispatch_typed_action(BranchSelectorAction::CloseDiffViewer);
                DispatchEventResult::StopPropagation
            })
            .finish(),
        );

        modal_content.add_child(
            Container::new(header.finish())
                .with_padding_top(16.0)
                .with_padding_bottom(16.0)
                .with_padding_left(24.0)
                .with_padding_right(24.0)
                .with_border(Border::bottom(1.0).with_border_fill(theme.outline()))
                .finish(),
        );

        // 判断是否为图片
        if diff.is_binary {
            // 图片 Diff 视图
            let mut diff_content = Flex::column().with_spacing(16.0);

            if let Some(ref image_path) = diff.image_local_path {
                // 显示图片路径信息
                diff_content.add_child(
                    Container::new(
                        Flex::column()
                            .with_spacing(8.0)
                            .with_child(
                                Text::new(
                                    "📷 图片文件".to_string(),
                                    font_family,
                                    font_size * 1.1,
                                )
                                .with_color(theme.foreground().into_solid())
                                .with_style(Properties::default().weight(Weight::Bold))
                                .finish(),
                            )
                            .with_child(
                                Text::new(
                                    image_path.clone(),
                                    font_family,
                                    font_size * 0.9,
                                )
                                .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                                .finish(),
                            )
                            .finish(),
                    )
                    .with_padding(Padding::uniform(32.0))
                    .finish(),
                );
            } else {
                // 无法获取本地路径时显示提示
                diff_content.add_child(
                    Container::new(
                        Text::new(
                            format!("图片文件: {}", diff.file_path),
                            font_family,
                            font_size,
                        )
                        .with_color(theme.foreground().into_solid())
                        .finish(),
                    )
                    .with_padding(Padding::uniform(32.0))
                    .finish(),
                );
            }

            modal_content.add_child(diff_content.finish());
        } else {
            // 文本 Diff 视图 - 根据文件大小选择显示方式
            let mut diff_content = Flex::column();

            // 检查文件大小，大文件只显示hunks以提升性能
            let should_show_full_file = if let Some(ref content) = diff.new_content {
                content.lines().count() < 500 // 小于500行才显示完整文件
            } else if let Some(ref content) = diff.old_content {
                content.lines().count() < 500
            } else {
                false
            };

            // 如果有完整文件内容且文件不大，显示整个文件并高亮修改部分
            if should_show_full_file {
                if let Some(ref content) = diff.new_content {
                    // 显示新版本文件内容（包含修改）
                    let lines: Vec<&str> = content.lines().collect();

                    // 构建行号到hunk的映射，用于高亮显示
                    let mut modified_lines = std::collections::HashSet::new();
                    for hunk in &diff.hunks {
                        for line in &hunk.lines {
                            if let Some(new_ln) = line.new_line {
                                modified_lines.insert(new_ln as usize);
                            }
                        }
                    }

                    // 显示所有行，并高亮修改的部分
                    for (line_idx, line_text) in lines.iter().enumerate() {
                        let line_number = line_idx + 1;

                        // 查找这一行对应的 diff 类型
                        let mut line_type = DiffLineType::Context;
                        for hunk in &diff.hunks {
                            for hunk_line in &hunk.lines {
                                if hunk_line.new_line == Some(line_number as u32) {
                                    line_type = hunk_line.line_type.clone();
                                    break;
                                }
                            }
                        }

                        let bg_color: Fill = match line_type {
                            DiffLineType::Context => theme.surface_1().into(),
                            DiffLineType::Delete => theme.ansi_bg_red().into(),
                            DiffLineType::Add => theme.ansi_bg_green().into(),
                        };
                        let text_color = match line_type {
                            DiffLineType::Context => theme.foreground().into_solid(),
                            DiffLineType::Delete => theme.ansi_fg_red(),
                            DiffLineType::Add => theme.ansi_fg_green(),
                        };

                        let line_num_text = format!("{:4} ", line_number);

                        let mut line_row = Flex::row().with_spacing(8.0);
                        line_row.add_child(
                            Text::new(line_num_text, font_family, font_size * 0.8)
                                .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                                .finish(),
                        );
                        line_row.add_child(
                            Text::new(line_text.to_string(), font_family, font_size * 0.9)
                                .with_color(text_color)
                                .finish(),
                        );

                        diff_content.add_child(
                            Container::new(line_row.finish())
                                .with_background(bg_color)
                                .with_padding_left(12.0)
                                .with_padding_right(12.0)
                                .with_padding_top(2.0)
                                .with_padding_bottom(2.0)
                                .finish(),
                        );
                    }
                } else if let Some(ref content) = diff.old_content {
                    // 如果只有旧版本，显示旧版本
                    let lines: Vec<&str> = content.lines().collect();

                    for (line_idx, line_text) in lines.iter().enumerate() {
                        let line_number = line_idx + 1;
                        let line_num_text = format!("{:4} ", line_number);

                        let mut line_row = Flex::row().with_spacing(8.0);
                        line_row.add_child(
                            Text::new(line_num_text, font_family, font_size * 0.8)
                                .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                                .finish(),
                        );
                        line_row.add_child(
                            Text::new(line_text.to_string(), font_family, font_size * 0.9)
                                .with_color(theme.foreground().into_solid())
                                .finish(),
                        );

                        diff_content.add_child(
                            Container::new(line_row.finish())
                                .with_background(ElementFill::Solid(theme.surface_1().into_solid()))
                                .with_padding_left(12.0)
                                .with_padding_right(12.0)
                                .with_padding_top(2.0)
                                .with_padding_bottom(2.0)
                                .finish(),
                        );
                    }
                }
            } else {
                // 大文件或没有完整内容，显示传统的hunk视图（性能更好）
                if let Some(ref content) = diff.new_content {
                    // 显示文件大小提示
                    let line_count = content.lines().count();
                    diff_content.add_child(
                        Container::new(
                            Text::new(
                                format!("文件较大（{}行），仅显示修改部分", line_count),
                                font_family,
                                font_size * 0.85,
                            )
                            .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                            .finish(),
                        )
                        .with_background(theme.surface_2())
                        .with_padding_left(12.0)
                        .with_padding_top(4.0)
                        .with_padding_bottom(4.0)
                        .finish(),
                    );
                }

                for hunk in &diff.hunks {
                    diff_content.add_child(
                        Container::new(
                            Text::new(
                                format!(
                                    "@@ -{},{} +{},{} @@",
                                    hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
                                ),
                                font_family,
                                font_size * 0.85,
                            )
                            .with_color(theme.ansi_fg_blue())
                            .finish(),
                        )
                        .with_background(theme.surface_2())
                        .with_padding_left(12.0)
                        .with_padding_top(4.0)
                        .with_padding_bottom(4.0)
                        .finish(),
                    );

                    for line in &hunk.lines {
                        let bg_color: Fill = match line.line_type {
                            DiffLineType::Context => theme.surface_1().into(),
                            DiffLineType::Delete => theme.ansi_bg_red().into(),
                            DiffLineType::Add => theme.ansi_bg_green().into(),
                        };
                        let (text_color, prefix) = match line.line_type {
                            DiffLineType::Context => (theme.foreground().into_solid(), " "),
                            DiffLineType::Delete => (theme.ansi_fg_red(), "-"),
                            DiffLineType::Add => (theme.ansi_fg_green(), "+"),
                        };

                        let line_num_text = match (&line.old_line, &line.new_line) {
                            (Some(old), Some(new)) => format!("{:4} {:4} ", old, new),
                            (Some(old), None) => format!("{:4}     ", old),
                            (None, Some(new)) => format!("     {:4} ", new),
                            (None, None) => "          ".to_string(),
                        };

                        let mut line_row = Flex::row().with_spacing(8.0);
                        line_row.add_child(
                            Text::new(line_num_text, font_family, font_size * 0.8)
                                .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                                .finish(),
                        );

                        let line_text = format!("{}{}", prefix, line.content);
                        line_row.add_child(
                            Text::new(line_text, font_family, font_size * 0.9)
                                .with_color(text_color)
                                .finish(),
                        );

                        diff_content.add_child(
                            Container::new(line_row.finish())
                                .with_background(bg_color)
                                .with_padding_left(12.0)
                                .with_padding_right(12.0)
                                .with_padding_top(2.0)
                                .with_padding_bottom(2.0)
                                .finish(),
                        );
                    }
                }
            }

            // 可滚动的Diff内容区域
            let diff_scrollable = ClippedScrollable::vertical(
                self.state.diff_scroll_state.clone(),
                diff_content.finish(),
                ScrollbarWidth::Custom(8.0),
                theme.nonactive_ui_detail().into(),
                theme.active_ui_detail().into(),
                ElementFill::None,
            )
            .with_overlayed_scrollbar()
            .finish();

            modal_content.add_child(
                Shrinkable::new(
                    1.0,
                    Container::new(diff_scrollable)
                        .with_padding_top(8.0)
                        .with_padding_left(24.0)
                        .with_padding_right(24.0)
                        .finish(),
                )
                .finish(),
            );
        }

        // Modal容器 - 居中显示，带阴影
        let modal_container = Container::new(modal_content.finish())
            .with_background(theme.background())
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(12.0)))
            .with_border(Border::all(1.0).with_border_fill(theme.outline()))
            .with_padding_top(16.0)
            .with_padding_bottom(16.0)
            .finish();

        // 使用ConstrainedBox设置Modal的最小尺寸
        let sized_modal = ConstrainedBox::new(modal_container)
            .with_min_width(900.0)
            .with_min_height(600.0)
            .finish();

        // 直接返回Modal内容，不需要额外的遮罩层
        sized_modal
    }

    /// Render File History as a full-screen modal overlay
    fn render_file_history_modal(
        &self,
        theme: &CuteTheme,
        font_family: FamilyId,
        font_size: f32,
    ) -> Box<dyn Element> {
        let mut modal_content = Flex::column();

        // 标题栏
        let mut header = Flex::row()
            .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
            .with_cross_axis_alignment(CrossAxisAlignment::Center);

        let title = if let Some(ref file_path) = self.state.file_history_title {
            format!("文件历史: {}", file_path)
        } else {
            "文件历史".to_string()
        };

        header.add_child(
            Text::new(title, font_family, font_size * 1.2)
                .with_color(theme.foreground().into_solid())
                .with_style(Properties::default().weight(Weight::Bold))
                .finish(),
        );

        // 关闭按钮
        header.add_child(
            EventHandler::new(
                Container::new(
                    Text::new("×".to_string(), font_family, font_size * 1.5)
                        .with_color(theme.foreground().into_solid())
                        .finish(),
                )
                .with_padding_left(12.0)
                .with_padding_right(12.0)
                .with_padding_top(6.0)
                .with_padding_bottom(6.0)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                .finish(),
            )
            .on_left_mouse_down(|ctx, _, _| {
                ctx.dispatch_typed_action(BranchSelectorAction::CloseFileHistory);
                DispatchEventResult::StopPropagation
            })
            .finish(),
        );

        modal_content.add_child(
            Container::new(header.finish())
                .with_padding_top(16.0)
                .with_padding_bottom(16.0)
                .with_padding_left(24.0)
                .with_padding_right(24.0)
                .with_border(Border::bottom(1.0).with_border_fill(theme.outline()))
                .finish(),
        );

        // 历史记录列表
        let mut history_content = Flex::column().with_spacing(8.0);

        if self.state.file_history.is_empty() {
            history_content.add_child(
                Text::new("无提交历史".to_string(), font_family, font_size)
                    .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                    .finish(),
            );
        } else {
            for entry in &self.state.file_history {
                let mut entry_row = Flex::column().with_spacing(4.0);

                // 第一行：hash + 时间
                let mut header_row = Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center);

                let hash_short: String = entry.hash.chars().take(7).collect();
                header_row.add_child(
                    Text::new(hash_short.clone(), font_family, font_size * 0.9)
                        .with_color(theme.ansi_fg_yellow())
                        .with_style(Properties::default().weight(Weight::Bold))
                        .finish(),
                );

                header_row.add_child(
                    Text::new(
                        entry.timestamp.format("%Y-%m-%d %H:%M").to_string(),
                        font_family,
                        font_size * 0.8,
                    )
                    .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                    .finish(),
                );

                entry_row.add_child(header_row.finish());

                // 第二行：提交消息
                entry_row.add_child(
                    Text::new(entry.message.clone(), font_family, font_size * 0.95)
                        .with_color(theme.foreground().into_solid())
                        .finish(),
                );

                // 第三行：作者
                entry_row.add_child(
                    Text::new(format!("by {}", entry.author), font_family, font_size * 0.8)
                        .with_color(theme.ansi_fg_cyan())
                        .finish(),
                );

                history_content.add_child(
                    Container::new(entry_row.finish())
                        .with_background(theme.surface_2())
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                        .with_padding_top(8.0)
                        .with_padding_bottom(8.0)
                        .with_padding_left(12.0)
                        .with_padding_right(12.0)
                        .finish(),
                );
            }
        }

        // 可滚动的历史记录区域
        let history_scrollable = ClippedScrollable::vertical(
            self.state.file_history_scroll_state.clone(),
            history_content.finish(),
            ScrollbarWidth::Custom(8.0),
            theme.nonactive_ui_detail().into(),
            theme.active_ui_detail().into(),
            ElementFill::None,
        )
        .with_overlayed_scrollbar()
        .finish();

        modal_content.add_child(
            Shrinkable::new(
                1.0,
                Container::new(history_scrollable)
                    .with_padding_top(8.0)
                    .with_padding_left(24.0)
                    .with_padding_right(24.0)
                    .finish(),
            )
            .finish(),
        );

        // Modal容器
        let modal_container = Container::new(modal_content.finish())
            .with_background(theme.background())
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(12.0)))
            .with_border(Border::all(1.0).with_border_fill(theme.outline()))
            .with_padding_top(16.0)
            .with_padding_bottom(16.0)
            .finish();

        // 设置Modal的最小尺寸
        let sized_modal = ConstrainedBox::new(modal_container)
            .with_min_width(700.0)
            .with_min_height(500.0)
            .finish();

        // 直接返回Modal内容
        sized_modal
    }

    /// Render Create Branch Modal
    fn render_create_branch_modal(
        &self,
        theme: &CuteTheme,
        font_family: FamilyId,
        font_size: f32,
    ) -> Box<dyn Element> {
        let mut modal_content = Flex::column().with_spacing(16.0);

        // 标题
        let title = if let Some(ref base_ref) = self.state.create_branch_base_ref {
            let short_ref = if base_ref.len() > 12 {
                &base_ref[..12]
            } else {
                base_ref
            };
            format!("从 {} 创建新分支", short_ref)
        } else {
            "创建新分支".to_string()
        };

        modal_content.add_child(
            Text::new(title, font_family, font_size * 1.2)
                .with_color(theme.foreground().into_solid())
                .with_style(Properties::default().weight(Weight::Bold))
                .finish(),
        );

        // 输入提示
        modal_content.add_child(
            Text::new("请输入新分支名称:".to_string(), font_family, font_size)
                .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                .finish(),
        );

        // 输入框文本
        let input_text = if self.state.create_branch_input.is_empty() {
            "输入分支名称...".to_string()
        } else {
            self.state.create_branch_input.clone()
        };
        let input_text_color = if self.state.create_branch_input.is_empty() {
            theme.sub_text_color(theme.surface_1()).into_solid()
        } else {
            theme.foreground().into_solid()
        };

        // 输入框容器 - 仅显示，键盘事件由外层 Modal 处理
        // 使用固定宽度，不随内容变化
        let input_container = Container::new(
            Text::new(input_text, font_family, font_size)
                .with_color(input_text_color)
                .finish(),
        )
        .with_background(theme.surface_2())
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
        .with_border(Border::all(1.0).with_border_fill(theme.accent()))
        .with_padding_top(10.0)
        .with_padding_bottom(10.0)
        .with_padding_left(12.0)
        .with_padding_right(12.0)
        .finish();

        // 固定宽度的输入框
        let fixed_width_input = ConstrainedBox::new(input_container)
            .with_min_width(300.0)
            .finish();

        modal_content.add_child(fixed_width_input);

        // 按钮行
        let mut button_row = Flex::row()
            .with_main_axis_alignment(MainAxisAlignment::End)
            .with_spacing(12.0);

        // 取消按钮
        button_row.add_child(
            EventHandler::new(
                Container::new(
                    Text::new("取消".to_string(), font_family, font_size)
                        .with_color(theme.foreground().into_solid())
                        .finish(),
                )
                .with_background(theme.surface_2())
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                .with_padding_top(8.0)
                .with_padding_bottom(8.0)
                .with_padding_left(16.0)
                .with_padding_right(16.0)
                .finish(),
            )
            .on_left_mouse_down(|ctx, _, _| {
                ctx.dispatch_typed_action(BranchSelectorAction::CloseCreateBranchModal);
                DispatchEventResult::StopPropagation
            })
            .finish(),
        );

        // 创建按钮
        let can_create = !self.state.create_branch_input.is_empty();
        let create_btn_color = if can_create {
            theme.accent()
        } else {
            theme.surface_2()
        };

        button_row.add_child(
            EventHandler::new(
                Container::new(
                    Text::new("创建".to_string(), font_family, font_size)
                        .with_color(if can_create {
                            theme.background().into_solid()
                        } else {
                            theme.sub_text_color(theme.surface_1()).into_solid()
                        })
                        .finish(),
                )
                .with_background(create_btn_color)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                .with_padding_top(8.0)
                .with_padding_bottom(8.0)
                .with_padding_left(16.0)
                .with_padding_right(16.0)
                .finish(),
            )
            .on_left_mouse_down(move |ctx, _, _| {
                ctx.dispatch_typed_action(BranchSelectorAction::ConfirmCreateBranch);
                DispatchEventResult::StopPropagation
            })
            .finish(),
        );

        modal_content.add_child(button_row.finish());

        // 捕获当前输入值用于键盘处理
        let current_input_value = self.state.create_branch_input.clone();

        // Modal容器 - 包裹在 EventHandler 中以处理键盘输入
        let modal_container = Container::new(modal_content.finish())
            .with_background(theme.background())
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(12.0)))
            .with_border(Border::all(1.0).with_border_fill(theme.outline()))
            .with_padding_top(24.0)
            .with_padding_bottom(24.0)
            .with_padding_left(24.0)
            .with_padding_right(24.0)
            .finish();

        // 设置Modal的最小尺寸
        let sized_modal = ConstrainedBox::new(modal_container)
            .with_min_width(400.0)
            .finish();

        // 用 EventHandler 包裹整个 Modal 以捕获键盘事件
        let modal_with_keyboard = EventHandler::new(sized_modal)
            .on_keydown(move |ctx, _, keystroke| {
                let key = &keystroke.key;

                // 处理各种按键
                if key == "backspace" {
                    // 删除最后一个字符
                    let new_input = if current_input_value.len() > 0 {
                        current_input_value[..current_input_value.len() - 1].to_string()
                    } else {
                        current_input_value.clone()
                    };
                    ctx.dispatch_typed_action(BranchSelectorAction::UpdateCreateBranchInput {
                        input: new_input,
                    });
                    DispatchEventResult::StopPropagation
                } else if key == "enter" {
                    // 确认创建
                    ctx.dispatch_typed_action(BranchSelectorAction::ConfirmCreateBranch);
                    DispatchEventResult::StopPropagation
                } else if key == "escape" {
                    // 取消
                    ctx.dispatch_typed_action(BranchSelectorAction::CloseCreateBranchModal);
                    DispatchEventResult::StopPropagation
                } else if key.len() == 1 {
                    // 单字符输入（过滤掉不合法的分支名字符）
                    let c = key.chars().next().unwrap();
                    if c.is_alphanumeric() || c == '-' || c == '_' || c == '/' || c == '.' {
                        let new_input = format!("{}{}", current_input_value, c);
                        ctx.dispatch_typed_action(BranchSelectorAction::UpdateCreateBranchInput {
                            input: new_input,
                        });
                    }
                    DispatchEventResult::StopPropagation
                } else {
                    DispatchEventResult::PropagateToParent
                }
            })
            .finish();

        modal_with_keyboard
    }

    fn render_branch_list(
        &self,
        theme: &CuteTheme,
        font_family: FamilyId,
        font_size: f32,
        position_id: &str,
    ) -> Box<dyn Element> {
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
                        Text::new(
                            format!("{} 本地 / {} 远程", local_count, remote_count),
                            font_family,
                            font_size * 0.85,
                        )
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
        let local_branches: Vec<(usize, &BranchInfo)> = self
            .state
            .branches
            .iter()
            .enumerate()
            .filter(|(_, b)| !b.is_remote)
            .collect();
        if !local_branches.is_empty() {
            grouped_branches.push(("本地".to_string(), local_branches));
        }

        // 收集各远端的分支（使用 BTreeSet 保证顺序稳定）
        let remotes: std::collections::BTreeSet<String> = self
            .state
            .branches
            .iter()
            .filter_map(|b| b.remote_name.clone())
            .collect();
        for remote in remotes.into_iter() {
            let remote_branches: Vec<(usize, &BranchInfo)> = self
                .state
                .branches
                .iter()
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
                            Text::new(
                                if is_local { "📁" } else { "🌐" },
                                font_family,
                                font_size * 0.9,
                            )
                            .finish(),
                        )
                        .with_child(
                            Text::new(group_name.clone(), font_family, font_size * 0.9)
                                .with_color(if is_local {
                                    theme.ansi_fg_green()
                                } else {
                                    theme.ansi_fg_blue()
                                })
                                .with_style(Properties::default().weight(Weight::Semibold))
                                .finish(),
                        )
                        .with_child(
                            Text::new(
                                format!("({})", branches_in_group.len()),
                                font_family,
                                font_size * 0.8,
                            )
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
                let position_id_for_closure = position_id.to_string();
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
                            Text::new("●".to_string(), font_family, font_size * 0.8)
                                .with_color(theme.ansi_fg_green())
                                .finish(),
                        )
                        .finish(),
                    );
                }

                // 分支名称 - 字体加大
                row1.add_child(
                    Text::new(branch.name.clone(), font_family, font_size * 1.05)
                        .with_color(if is_current {
                            theme.ansi_fg_green()
                        } else {
                            theme.foreground().into_solid()
                        })
                        .with_style(if is_current {
                            Properties::default().weight(Weight::Bold)
                        } else {
                            Properties::default().weight(Weight::Medium)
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
                        format!(
                            "{}...",
                            &commit.message.chars().take(25).collect::<String>()
                        )
                    } else {
                        commit.message.clone()
                    };
                    row2.add_child(
                        Text::new(msg, font_family, font_size * 0.85)
                            .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                            .finish(),
                    );

                    row2.add_child(
                        Text::new(
                            commit.timestamp.format("%m-%d").to_string(),
                            font_family,
                            font_size * 0.75,
                        )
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
                .on_right_mouse_down(move |event: &mut EventContext, _, pos| {
                    // 获取父元素位置，计算相对偏移
                    let offset = if let Some(parent_bounds) =
                        event.element_position_by_id(&position_id_for_closure)
                    {
                        pos - parent_bounds.origin()
                    } else {
                        pos
                    };
                    event.dispatch_typed_action(BranchSelectorAction::OpenBranchContextMenu {
                        branch_index: idx,
                        position: offset,
                    });
                    DispatchEventResult::StopPropagation
                })
                .finish();

                branch_list.add_child(branch_container);
            }
        }

        left_column.add_child(
            Container::new(branch_list.finish())
                .with_padding_top(4.0)
                .finish(),
        );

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

    fn render_branch_detail(
        &self,
        theme: &CuteTheme,
        font_family: FamilyId,
        font_size: f32,
        position_id: &str,
    ) -> Box<dyn Element> {
        let mut middle_column = Flex::column().with_main_axis_size(MainAxisSize::Max);

        if let Some(selected_idx) = self.state.selected_branch_index {
            if let Some(branch) = self.state.branches.get(selected_idx) {
                // 标题：提交历史
                middle_column.add_child(
                    Text::new("提交历史".to_string(), font_family, font_size * 1.1)
                        .with_color(theme.foreground().into_solid())
                        .with_style(Properties::default().weight(Weight::Bold))
                        .finish(),
                );

                // 领先/落后状态
                if branch.ahead > 0 || branch.behind > 0 {
                    middle_column.add_child(
                        Container::new(Empty::new().finish())
                            .with_padding_top(10.0)
                            .finish(),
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
                                        Text::new(
                                            format!("{} 领先", branch.ahead),
                                            font_family,
                                            font_size * 0.9,
                                        )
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
                                        Text::new(
                                            format!("{} 落后", branch.behind),
                                            font_family,
                                            font_size * 0.9,
                                        )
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

                // 最近提交列表 — UniformList 虚拟化（只渲染可见行）+ IDEA 风格紧凑双行
                if !branch.recent_commits.is_empty() {
                    let lane_spacing = font_size * 1.1;
                    let row_height = font_size * 4.2;

                    let max_lanes = branch
                        .graph_lines
                        .iter()
                        .map(|g| (g.chars().count() + 1) / 2)
                        .max()
                        .unwrap_or(0);
                    let graph_col_width = 8.0 + max_lanes as f32 * lane_spacing + 4.0;

                    // 快照：clone 一份数据进 UniformList builder 闭包
                    let snapshot = Arc::new(CommitListSnapshot {
                        commits: branch.recent_commits.clone(),
                        all_segments: compute_all_segments(branch),
                        is_merge_flags: branch
                            .recent_commits
                            .iter()
                            .map(|c| c.is_merge)
                            .collect(),
                        selected_commit_index: self.state.selected_commit_index,
                        graph_col_width,
                        row_height,
                        lane_spacing,
                        font_family,
                        font_size,
                    });
                    let num_commits = branch.recent_commits.len();
                    let position_id_owned = position_id.to_string();

                    let list = UniformList::new(
                        self.state.commit_list_state.clone(),
                        num_commits,
                        move |range: Range<usize>, app: &AppContext| {
                            let appearance = Appearance::as_ref(app);
                            range
                                .map(|idx| {
                                    render_commit_row(&snapshot, idx, appearance, &position_id_owned)
                                })
                                .collect::<Vec<_>>()
                                .into_iter()
                        },
                    )
                    .finish_scrollable();

                    let scrollable = Scrollable::vertical(
                        self.state.commit_scroll_state.clone(),
                        list,
                        ScrollbarWidth::Auto,
                        theme.nonactive_ui_detail().into(),
                        theme.active_ui_detail().into(),
                        Fill::None,
                    )
                    .with_overlayed_scrollbar()
                    .finish();

                    middle_column.add_child(
                        Shrinkable::new(
                            1.0,
                            Container::new(scrollable)
                                .with_padding_top(8.0)
                                .finish(),
                        )
                        .finish(),
                    );
                }
            }
        } else {
            middle_column.add_child(
                Text::new(
                    "选择一个分支查看详情".to_string(),
                    font_family,
                    font_size * 0.9,
                )
                .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                .finish(),
            );
        }

        ConstrainedBox::new(middle_column.finish())
            .with_min_width(320.0)
            .finish()
    }

    fn render_file_list(
        &self,
        theme: &CuteTheme,
        font_family: FamilyId,
        font_size: f32,
        position_id: &str,
    ) -> Box<dyn Element> {
        let mut right_column = Flex::column();

        // 判断是否选择了提交
        let has_commit = self.state.selected_commit_index.is_some();

        if has_commit {
            let file_count = self.state.changed_files.len();

            // 确保 file_mouse_states 有足够的元素
            {
                let mut states = self.file_mouse_states.borrow_mut();
                while states.len() < file_count {
                    states.push(MouseStateHandle::default());
                }
            }

            right_column.add_child(
                Text::new(
                    format!("提交改动 ({})", file_count),
                    font_family,
                    font_size,
                )
                .with_color(theme.foreground().into_solid())
                .with_style(Properties::default().weight(Weight::Semibold))
                .finish(),
            );

            right_column.add_child(
                Container::new(Empty::new().finish())
                    .with_padding_top(8.0)
                    .finish(),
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
                    let position_id_for_closure = position_id.to_string();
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
                                    Text::new(
                                        format!("+{}", file.additions),
                                        font_family,
                                        font_size * 0.85,
                                    )
                                    .with_color(theme.ansi_fg_green())
                                    .finish(),
                                );
                            }
                            if file.deletions > 0 {
                                stats.add_child(
                                    Text::new(
                                        format!("-{}", file.deletions),
                                        font_family,
                                        font_size * 0.85,
                                    )
                                    .with_color(theme.ansi_fg_red())
                                    .finish(),
                                );
                            }
                            file_item.add_child(stats.finish());
                        }

                        // 使用 Hoverable 支持双击，然后包裹在 EventHandler 中处理右键
                        // 使用持久化的 MouseStateHandle，确保 click_count 在多次渲染间保持
                        let states = self.file_mouse_states.borrow();
                        let mouse_state = if file_idx < states.len() {
                            states[file_idx].clone()
                        } else {
                            // 如果索引超出范围，创建新的（这种情况不应该发生，但作为保护）
                            MouseStateHandle::default()
                        };
                        drop(states); // 释放 borrow
                        let file_idx_for_click = file_idx;
                        let file_idx_for_dbl = file_idx;
                        let file_idx_for_ctx = file_idx;

                        let file_hoverable = Hoverable::new(mouse_state.clone(), |_| {
                            Container::new(file_item.finish())
                                .with_background(bg_color)
                                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                                .with_padding_top(8.0)
                                .with_padding_bottom(8.0)
                                .with_padding_left(12.0)
                                .with_padding_right(12.0)
                                .finish()
                        })
                        .on_click(move |ctx, _, _| {
                            ctx.dispatch_typed_action(BranchSelectorAction::SelectFile(
                                file_idx_for_click,
                            ));
                        })
                        .on_double_click(move |ctx, _, _| {
                            // 双击打开 diff 视图（显示文件改动差异）
                            ctx.dispatch_typed_action(BranchSelectorAction::SelectFile(
                                file_idx_for_dbl,
                            ));
                            ctx.dispatch_typed_action(BranchSelectorAction::OpenDiffViewer);
                        })
                        .finish();

                        // 右键菜单使用单独的 EventHandler 包裹
                        // 注意：不使用 with_always_handle()，让 Hoverable 正常处理事件
                        let file_with_context_menu = EventHandler::new(file_hoverable)
                            .on_right_mouse_down(move |event: &mut EventContext, _, pos| {
                                // 获取父元素位置，计算相对偏移
                                let offset = if let Some(parent_bounds) =
                                    event.element_position_by_id(&position_id_for_closure)
                                {
                                    pos - parent_bounds.origin()
                                } else {
                                    pos
                                };
                                event.dispatch_typed_action(
                                    BranchSelectorAction::OpenFileContextMenu {
                                        file_index: file_idx_for_ctx,
                                        position: offset,
                                    },
                                );
                                DispatchEventResult::StopPropagation
                            })
                            .finish();

                        right_column.add_child(file_with_context_menu);
                    }
                }
            }
        } else {
            right_column.add_child(
                Text::new("提交改动".to_string(), font_family, font_size)
                    .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                    .with_style(Properties::default().weight(Weight::Semibold))
                    .finish(),
            );

            right_column.add_child(
                Container::new(Empty::new().finish())
                    .with_padding_top(8.0)
                    .finish(),
            );

            right_column.add_child(
                Text::new(
                    "选择提交查看改动".to_string(),
                    font_family,
                    font_size * 0.95,
                )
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
}

impl View for BranchSelectorView {
    fn ui_name() -> &'static str {
        "BranchSelectorView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        // 整体最小宽度1400px，确保三栏都能舒适显示
        ConstrainedBox::new(self.render_content(appearance))
            .with_min_width(1400.0)
            .finish()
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
    ) {
    }

    fn close(&mut self, ctx: &mut ViewContext<Self>) {
        ctx.emit(BranchSelectorViewEvent::Pane(PaneEvent::Close));
    }

    fn focus_contents(&mut self, _ctx: &mut ViewContext<Self>) {}

    fn render_header_content(
        &self,
        _ctx: &view::HeaderRenderContext<'_>,
        _app: &AppContext,
    ) -> view::HeaderContent {
        view::HeaderContent::Standard(view::StandardHeader {
            title: "Git Branches".to_string(),
            title_secondary: None,
            title_style: None,
            title_clip_config: cuteui::text_layout::ClipConfig::start(),
            title_max_width: None,
            left_of_title: None,
            right_of_title: None,
            left_of_overflow: None,
            options: view::StandardHeaderOptions {
                always_show_icons: true,
                ..Default::default()
            },
        })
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
    CloseDiffViewer,
    CloseFileHistory,
    OpenBranchContextMenu {
        branch_index: usize,
        position: pathfinder_geometry::vector::Vector2F,
    },
    OpenCommitContextMenu {
        commit_index: usize,
        position: pathfinder_geometry::vector::Vector2F,
    },
    OpenFileContextMenu {
        file_index: usize,
        position: pathfinder_geometry::vector::Vector2F,
    },
    CloseContextMenu,
    SwitchToBranch(String),
    MergeBranch(String),
    DeleteBranch(String),
    OpenDiffViewer,
    CopyCommitHash(String),
    CopyFilePath(String),
    CreateBranchFromCommit(String),
    ViewCommitDetails(String),
    ResetToCommit(String),
    CherryPick(String),
    OpenInEditor(String),
    ViewFileHistory(String),
    ViewInBrowser(String),
    // 创建分支弹窗相关
    OpenCreateBranchModal {
        base_ref: String,
    },
    CloseCreateBranchModal,
    UpdateCreateBranchInput {
        input: String,
    },
    ConfirmCreateBranch,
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
                ctx.emit(BranchSelectorViewEvent::CommitSelected {
                    commit_index: *commit_index,
                });
            }
            BranchSelectorAction::SelectFile(file_index) => {
                self.select_file(*file_index, ctx);
                ctx.emit(BranchSelectorViewEvent::FileSelected {
                    file_index: *file_index,
                });
            }
            BranchSelectorAction::Close => {
                self.close(ctx);
            }
            BranchSelectorAction::CloseDiffViewer => {
                self.close_diff_viewer(ctx);
            }
            BranchSelectorAction::CloseFileHistory => {
                self.state.close_file_history();
                ctx.notify();
            }
            BranchSelectorAction::OpenBranchContextMenu {
                branch_index,
                position,
            } => {
                self.state
                    .open_branch_context_menu(position.x(), position.y(), *branch_index);
                // Update menu items
                let menu_items = self.build_menu_items();
                ctx.update_view(&self.context_menu, |menu, view_ctx| {
                    menu.set_items(menu_items, view_ctx);
                });
                ctx.focus(&self.context_menu);
                ctx.notify();
            }
            BranchSelectorAction::OpenCommitContextMenu {
                commit_index,
                position,
            } => {
                self.state
                    .open_commit_context_menu(position.x(), position.y(), *commit_index);
                // Update menu items
                let menu_items = self.build_menu_items();
                ctx.update_view(&self.context_menu, |menu, view_ctx| {
                    menu.set_items(menu_items, view_ctx);
                });
                ctx.focus(&self.context_menu);
                ctx.notify();
            }
            BranchSelectorAction::OpenFileContextMenu {
                file_index,
                position,
            } => {
                self.state
                    .open_file_context_menu(position.x(), position.y(), *file_index);
                // Update menu items
                let menu_items = self.build_menu_items();
                ctx.update_view(&self.context_menu, |menu, view_ctx| {
                    menu.set_items(menu_items, view_ctx);
                });
                ctx.focus(&self.context_menu);
                ctx.notify();
            }
            BranchSelectorAction::CloseContextMenu => {
                self.state.close_context_menu();
                ctx.notify();
            }
            BranchSelectorAction::SwitchToBranch(branch_name) => {
                self.state.close_context_menu();
                ctx.emit(BranchSelectorViewEvent::SwitchBranch {
                    branch_name: branch_name.clone(),
                });
                ctx.notify();
            }
            BranchSelectorAction::MergeBranch(branch_name) => {
                self.state.close_context_menu();
                ctx.emit(BranchSelectorViewEvent::MergeBranch {
                    branch_name: branch_name.clone(),
                });
                ctx.notify();
            }
            BranchSelectorAction::DeleteBranch(branch_name) => {
                self.state.close_context_menu();
                ctx.emit(BranchSelectorViewEvent::DeleteBranch {
                    branch_name: branch_name.clone(),
                });
                ctx.notify();
            }
            BranchSelectorAction::OpenDiffViewer => {
                self.state.close_context_menu();
                ctx.emit(BranchSelectorViewEvent::OpenDiffRequested);
                ctx.notify();
            }
            BranchSelectorAction::CopyCommitHash(hash) => {
                self.state.close_context_menu();
                // 复制到剪贴板
                ctx.clipboard()
                    .write(cuteui::clipboard::ClipboardContent::plain_text(
                        hash.clone(),
                    ));
                ctx.notify();
            }
            BranchSelectorAction::CopyFilePath(path) => {
                self.state.close_context_menu();
                // 复制到剪贴板
                ctx.clipboard()
                    .write(cuteui::clipboard::ClipboardContent::plain_text(
                        path.clone(),
                    ));
                ctx.notify();
            }
            BranchSelectorAction::CreateBranchFromCommit(base_ref) => {
                self.state.close_context_menu();
                ctx.emit(BranchSelectorViewEvent::CreateBranchFromCommit {
                    base_ref: base_ref.clone(),
                });
                ctx.notify();
            }
            BranchSelectorAction::ViewCommitDetails(commit_hash) => {
                self.state.close_context_menu();
                ctx.emit(BranchSelectorViewEvent::ViewCommitDetails {
                    commit_hash: commit_hash.clone(),
                });
                ctx.notify();
            }
            BranchSelectorAction::ResetToCommit(commit_hash) => {
                self.state.close_context_menu();
                ctx.emit(BranchSelectorViewEvent::ResetToCommit {
                    commit_hash: commit_hash.clone(),
                });
                ctx.notify();
            }
            BranchSelectorAction::CherryPick(commit_hash) => {
                self.state.close_context_menu();
                ctx.emit(BranchSelectorViewEvent::CherryPick {
                    commit_hash: commit_hash.clone(),
                });
                ctx.notify();
            }
            BranchSelectorAction::OpenInEditor(file_path) => {
                self.state.close_context_menu();
                ctx.emit(BranchSelectorViewEvent::OpenInEditor {
                    file_path: file_path.clone(),
                });
                ctx.notify();
            }
            BranchSelectorAction::ViewFileHistory(file_path) => {
                self.state.close_context_menu();
                ctx.emit(BranchSelectorViewEvent::ViewFileHistory {
                    file_path: file_path.clone(),
                });
                ctx.notify();
            }
            BranchSelectorAction::ViewInBrowser(branch_name) => {
                self.state.close_context_menu();
                ctx.emit(BranchSelectorViewEvent::ViewInBrowser {
                    branch_name: branch_name.clone(),
                });
                ctx.notify();
            }
            BranchSelectorAction::OpenCreateBranchModal { base_ref } => {
                self.state.close_context_menu();
                self.state.open_create_branch_modal(base_ref.clone());
                ctx.notify();
            }
            BranchSelectorAction::CloseCreateBranchModal => {
                self.state.close_create_branch_modal();
                ctx.notify();
            }
            BranchSelectorAction::UpdateCreateBranchInput { input } => {
                self.state.update_create_branch_input(input.clone());
                ctx.notify();
            }
            BranchSelectorAction::ConfirmCreateBranch => {
                if !self.state.create_branch_input.is_empty() {
                    if let Some(base_ref) = self.state.create_branch_base_ref.clone() {
                        let branch_name = self.state.create_branch_input.clone();
                        self.state.close_create_branch_modal();
                        // 发送创建分支事件，由workspace处理实际的git操作
                        ctx.emit(BranchSelectorViewEvent::CreateBranchFromCommit {
                            base_ref: format!("{}:{}", base_ref, branch_name),
                        });
                    }
                }
                ctx.notify();
            }
        }
    }
}
