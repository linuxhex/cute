//! macOS 物理灵动岛（P3b）：在刘海处悬浮的 borderless 状态播报岛。
//!
//! 形态（与用户确认）：
//! - **真·刘海物理岛**：`WindowStyle::Island` 独立无边框面板，浮在菜单栏之上、刘海正中
//!   （native 见 `crates/cuteui/.../window.m` 的 `create_cute_island_panel`）。
//! - **无刘海就隐藏**：`WindowManager::notch_metrics()` 为 `None` 时绝不出现岛。
//! - **单色图像，零颜色**：状态只用「形状 + 明暗/运动」表达——运行中=白点环旋转、等待=白点环冻结、
//!   完成=白对勾、失败=白三角。符合用户硬性要求「这些不要有颜色，只是图像」。
//! - **第 1 片就滚动播报**：折叠态用 [`AutoScrollTextElement`] 播报优先级最高的会话标题，超长自动滚动；
//!   多条时右侧给「+N」计数。
//! - **可悬停 / 点击展开**：悬停展开成列表（每条一行：单色状态图形 + 标题），离开折叠；点击钉住。
//!
//! 取数走 [`collect_island_items`]——与横排/竖排页签共用单一取数源 `resolve_tab_status`，
//! `agent_activity` 恒传 `false`：只有**可信**的插件/托管状态进岛，绝不虚报「运行中 +N」
//! （正是用户看到的「+2 虚报」根因）。
//!
//! 动画为什么现在能成立（对比 P3a 应用内假岛）：`repaint_after` 会在**不重新 render** 的前提下
//! 用**同一批 element 实例**重跑 layout/paint，所以 `RingElement` 用普通可变字段保存时间基准
//! 即可逐帧推进；只有数据变化才 `notify`→重新 render。独立小窗有自己的 presenter，重绘代价与
//! 主窗口无关，符合重绘纪律（项目记忆：多页签动画 × 高帧率曾把主线程打满）。

use std::time::{Duration, Instant};

use cute_core::ui::appearance::Appearance;
use cute_core::ui::icons::Icon;
use cute_core::ui::theme::Fill as ThemeFill;
use cuteui::elements::auto_scroll_text::{AutoScrollTextElement, AutoScrollTextStateHandle};
use cuteui::elements::{
    Align, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, DispatchEventResult,
    Empty, Element, EventHandler, Fill, Flex, MainAxisAlignment, ParentElement, Point, Radius,
    SizeConstraint, Text,
};
use cuteui::platform::TerminationMode;
use cuteui::{
    AddWindowOptions, AppContext, Entity, LayoutContext, ModelContext, PaintContext, SingletonEntity,
    TypedActionView, View, ViewContext, WindowId,
};
use pathfinder_color::ColorU;
use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::{vec2f, Vector2F};

use crate::ai::agent_status::{collect_island_items, IslandItem, TabAgentStatus};

/// 折叠态高度（pt）。宽度按内容自适应（见 `collapsed_width`），避免定宽留白显丑。
const COLLAPSED_HEIGHT: f32 = 24.;
/// 折叠态宽度上下限（pt）：内容短则贴字收窄，超过上限则标题横向滚动播报。
const COLLAPSED_MIN_WIDTH: f32 = 132.;
const COLLAPSED_MAX_WIDTH: f32 = 360.;
/// 展开态宽度上下限 + 行高 + 最多展示条数。
const EXPANDED_MIN_WIDTH: f32 = 200.;
const EXPANDED_MAX_WIDTH: f32 = 420.;
const ROW_HEIGHT: f32 = 24.;
const MAX_EXPANDED_ROWS: usize = 6;
/// 状态图形尺寸（点环 / 对勾 / 三角）。
const GLYPH_SIZE: f32 = 16.;
/// agent 品牌图标尺寸（行首 logo）。
const LOGO_SIZE: f32 = 14.;
/// 品牌图标与状态图形之间的间距。
const LOGO_GAP: f32 = 4.;
const PAD_X: f32 = 12.;
/// 图形与文字、条目之间的间距。
const GAP: f32 = 8.;
/// 播报文字字号。
const TICKER_FONT_SIZE: f32 = 13.;

/// 岛内统一亮色（白）。所有图形只用这一种颜色，靠明暗与运动区分状态。
fn mono_white() -> ColorU {
    ColorU::new(255, 255, 255, 255)
}
/// 岛底色：纯黑高不透明（贴合刘海黑区、白图形/文字对比清晰）。单色，无品牌色。
fn pill_bg() -> ColorU {
    ColorU::new(10, 10, 12, 245)
}
/// 点环旋转重绘间隔（ms），约 25fps。
const RING_REPAINT_MS: u64 = 40;
/// 点环参数（与 `tab.rs` 页签点环同形，保证视觉一致）。
const RING_DOT_COUNT: usize = 8;
const RING_CYCLE_MS: f32 = 1000.;

/// 粗略估算一行文本的像素宽（CJK 按整宽、拉丁按半宽），用于把岛宽收到贴合内容。
/// 只用于「选窗口宽度」，实际排版仍以 element 测量为准；估算偏保守（宁可略宽）。
fn est_text_width(text: &str, px: f32) -> f32 {
    text.chars()
        .map(|c| {
            let u = c as u32;
            if u >= 0x2E80 {
                px // CJK / 假名 / 韩文等整宽
            } else {
                px * 0.56
            }
        })
        .sum()
}

/// 行首组合（`[品牌图标][状态图形]`）占用的宽度：有 logo 时 = LOGO_SIZE+LOGO_GAP+GLYPH_SIZE，
/// 无 logo 时 = GLYPH_SIZE。宽度估算与 `leading()` 渲染必须一致，否则留白/裁切。
fn leading_width(item: &IslandItem) -> f32 {
    if item.agent_icon.is_some() {
        LOGO_SIZE + LOGO_GAP + GLYPH_SIZE
    } else {
        GLYPH_SIZE
    }
}

/// 折叠态自适应宽度：`[品牌图标][环] 标题 [+N]`，夹在 [min,max]。
fn collapsed_width(items: &[IslandItem]) -> f32 {
    let first = &items[0];
    let tw = est_text_width(&first.title, TICKER_FONT_SIZE);
    let rest = items.len().saturating_sub(1);
    let plus = if rest > 0 {
        est_text_width(&format!("+{}", rest), TICKER_FONT_SIZE) + GAP
    } else {
        0.0
    };
    let w = PAD_X * 2.0 + leading_width(first) + GAP + tw + plus;
    w.clamp(COLLAPSED_MIN_WIDTH, COLLAPSED_MAX_WIDTH)
}

/// 展开态自适应宽度：取最宽一行，夹在 [min,max]。
fn expanded_width(items: &[IslandItem]) -> f32 {
    let shown = items.len().min(MAX_EXPANDED_ROWS);
    let mut max_w: f32 = 0.0;
    for it in &items[..shown] {
        max_w = max_w.max(
            PAD_X * 2.0 + leading_width(it) + GAP + est_text_width(&it.title, TICKER_FONT_SIZE),
        );
    }
    if items.len() > shown {
        max_w = max_w.max(PAD_X * 2.0 + est_text_width(&format!("… 共 {} 条", items.len()), 11.0));
    }
    max_w.clamp(EXPANDED_MIN_WIDTH, EXPANDED_MAX_WIDTH)
}

/// 折叠态里标题可占用的最大宽度（超出即横向滚动播报）。
fn collapsed_ticker_max(items: &[IslandItem]) -> f32 {
    let first = &items[0];
    let rest = items.len().saturating_sub(1);
    let plus = if rest > 0 {
        est_text_width(&format!("+{}", rest), TICKER_FONT_SIZE) + GAP
    } else {
        0.0
    };
    (collapsed_width(items) - PAD_X * 2.0 - leading_width(first) - GAP - plus).max(40.0)
}

/// 岛 pill 尺寸（折叠/展开），控制器与视图共用同一套几何，避免漂移。
fn pill_size(expanded: bool, items: &[IslandItem]) -> (f32, f32) {
    if expanded {
        let rows = items.len().min(MAX_EXPANDED_ROWS)
            + if items.len() > MAX_EXPANDED_ROWS { 1 } else { 0 };
        (expanded_width(items), 8. + rows as f32 * ROW_HEIGHT)
    } else {
        (collapsed_width(items), COLLAPSED_HEIGHT)
    }
}

/// 单色白点环 element：`spinning=true` 逐帧推进相位（运行中），否则静态 3 亮（等待/冻结）。
/// 用普通可变字段保存时间基准：`repaint_after` 复用同一实例重跑 paint，故能逐帧动画。
struct RingElement {
    spinning: bool,
    start: Option<Instant>,
    origin: Option<Point>,
    resolved: Option<Vector2F>,
}

impl RingElement {
    fn new(spinning: bool) -> Self {
        Self {
            spinning,
            start: None,
            origin: None,
            resolved: None,
        }
    }
}

impl Element for RingElement {
    fn layout(
        &mut self,
        constraint: SizeConstraint,
        _ctx: &mut LayoutContext,
        _app: &AppContext,
    ) -> Vector2F {
        let s = GLYPH_SIZE.min(constraint.max.x()).max(constraint.min.x());
        self.resolved = Some(vec2f(s, s));
        vec2f(s, s)
    }

    fn after_layout(&mut self, _c: &mut cuteui::AfterLayoutContext, _a: &AppContext) {}

    fn paint(&mut self, origin: Vector2F, ctx: &mut PaintContext, _app: &AppContext) {
        self.origin = Some(Point::from_vec2f(origin, ctx.scene.z_index()));
        let s = self.resolved.map(|v| v.x()).unwrap_or(GLYPH_SIZE);

        // 相位：旋转态按自 start 起的时间推进并自续重绘；冻结态恒定。
        let phase = if self.spinning {
            let start = *self.start.get_or_insert_with(Instant::now);
            let elapsed = start.elapsed().as_millis() as f32;
            ctx.repaint_after(Duration::from_millis(RING_REPAINT_MS));
            (elapsed % RING_CYCLE_MS) / RING_CYCLE_MS
        } else {
            0.0
        };

        let cx = origin.x() + s / 2.;
        let cy = origin.y() + s / 2.;
        let radius = s / 2. - 2.0;
        let dot_d = 2.2;

        for i in 0..RING_DOT_COUNT {
            let angle = (i as f32 / RING_DOT_COUNT as f32) * std::f32::consts::TAU
                - std::f32::consts::FRAC_PI_2;
            let x = cx + radius * angle.cos() - dot_d / 2.;
            let y = cy + radius * angle.sin() - dot_d / 2.;

            let opacity = if self.spinning {
                // 彗尾：头部最亮、尾部渐暗。
                let raw = i as f32 - phase * RING_DOT_COUNT as f32;
                let dist = raw.abs().min(RING_DOT_COUNT as f32 - raw.abs());
                match dist as usize {
                    0 => 1.0,
                    1 => 0.85,
                    2 => 0.6,
                    3 => 0.4,
                    _ => 0.25,
                }
            } else {
                // 冻结：3 亮（全白）5 暗（中灰），静态不吃重绘。
                if i < 3 {
                    1.0
                } else {
                    0.35
                }
            };

            ctx.scene
                .draw_rect_with_hit_recording(RectF::new(vec2f(x, y), vec2f(dot_d, dot_d)))
                .with_background(Fill::Solid(ColorU::new(
                    255,
                    255,
                    255,
                    (opacity * 255.) as u8,
                )))
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(dot_d / 2.)));
        }
    }

    fn size(&self) -> Option<Vector2F> {
        self.resolved
    }

    fn origin(&self) -> Option<Point> {
        self.origin
    }

    fn dispatch_event(
        &mut self,
        _event: &cuteui::event::DispatchedEvent,
        _ctx: &mut cuteui::EventContext,
        _app: &AppContext,
    ) -> bool {
        false
    }
}

/// 折叠 / 展开切换动作（由 `EventHandler` 派发到本视图）。
#[derive(Clone, Debug)]
pub enum IslandAction {
    HoverIn,
    HoverOut,
    TogglePin,
}

/// 岛窗口的根视图。渲染完全自包含，状态取自身 + [`SessionIslandController`]。
pub struct SessionIslandView {
    /// 折叠态滚动播报的跨帧状态（缓存 laid-out line）。
    scroll_state: AutoScrollTextStateHandle,
}

impl SessionIslandView {
    fn new(ctx: &mut ViewContext<Self>) -> Self {
        // 观察控制器：数据变化（控制器 notify）→ 本 island 窗口重渲染（展示最新条目）。
        // 展开/折叠靠尺寸变化本身触发重绘，不依赖这里。
        let controller = SessionIslandController::handle(ctx);
        ctx.observe(&controller, |_, _, ctx| ctx.notify());

        Self {
            scroll_state: AutoScrollTextStateHandle::new(),
        }
    }

    /// 单色状态图形：运行中=旋转环，等待=冻结环，完成=对勾，失败=三角。无颜色。
    fn glyph(status: &TabAgentStatus) -> Box<dyn Element> {
        match status {
            TabAgentStatus::Working { spinning } => RingElement::new(*spinning).finish(),
            TabAgentStatus::Waiting => RingElement::new(false).finish(),
            TabAgentStatus::Done => mono_icon(Icon::Check),
            TabAgentStatus::Failed => mono_icon(Icon::Triangle),
            // Idle 不进岛；兜底用冻结环。
            TabAgentStatus::Idle => RingElement::new(false).finish(),
        }
    }

    /// 行首组合：`[agent 品牌图标] [状态图形]`。品牌图标取该会话 agent 的 logo（单色白，
    /// 与状态一样不上品牌色，遵守「状态不染色」硬约束，但不同 agent 的 logo 形状本身就打破了单调）；
    /// 无授权素材的 agent 则省略品牌图标，只留状态图形。
    fn leading(item: &IslandItem) -> Box<dyn Element> {
        let mut row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(4.);
        if let Some(icon) = item.agent_icon {
            let logo = icon
                .to_cuteui_icon(ThemeFill::Solid(mono_white()))
                .finish();
            row.add_child(
                ConstrainedBox::new(logo)
                    .with_width(LOGO_SIZE)
                    .with_height(LOGO_SIZE)
                    .finish(),
            );
        }
        row.add_child(Self::glyph(&item.status));
        row.finish()
    }

    fn render_collapsed(&self, items: &[IslandItem], app: &AppContext) -> Box<dyn Element> {
        let font = Appearance::as_ref(app).ui_font_family();
        let first = &items[0];

        let mut row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(GAP);
        row.add_child(Self::leading(first));
        let ticker = AutoScrollTextElement::new(
            first.title.clone(),
            font,
            TICKER_FONT_SIZE,
            mono_white(),
            self.scroll_state.clone(),
        )
        .finish();
        row.add_child(
            ConstrainedBox::new(ticker)
                .with_max_width(collapsed_ticker_max(items))
                .finish(),
        );
        let rest = items.len().saturating_sub(1);
        if rest > 0 {
            row.add_child(
                Text::new_inline(format!("+{rest}"), font, TICKER_FONT_SIZE)
                    .with_color(mono_white())
                    .finish(),
            );
        }
        Container::new(row.finish())
            .with_padding_left(PAD_X)
            .with_padding_right(PAD_X)
            .finish()
    }

    fn render_expanded(&self, items: &[IslandItem], app: &AppContext) -> Box<dyn Element> {
        let font = Appearance::as_ref(app).ui_font_family();
        let mut col = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_main_axis_alignment(MainAxisAlignment::Start);
        let shown = items.len().min(MAX_EXPANDED_ROWS);
        for item in &items[..shown] {
            let mut row = Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(GAP);
            row.add_child(Self::leading(item));
            row.add_child(
                Text::new_inline(item.title.clone(), font, TICKER_FONT_SIZE)
                    .with_color(mono_white())
                    .finish(),
            );
            col.add_child(
                Container::new(
                    ConstrainedBox::new(row.finish())
                        .with_height(ROW_HEIGHT)
                        .finish(),
                )
                .with_padding_left(PAD_X)
                .with_padding_right(PAD_X)
                .finish(),
            );
        }
        if items.len() > shown {
            col.add_child(
                Container::new(
                    ConstrainedBox::new(
                        Text::new_inline(format!("… 共 {} 条", items.len()), font, 11.0)
                            .with_color(mono_white())
                            .finish(),
                    )
                    .with_height(ROW_HEIGHT)
                    .finish(),
                )
                .with_padding_left(PAD_X)
                .finish(),
            );
        }
        col.finish()
    }
}

impl Entity for SessionIslandView {
    type Event = ();
}

impl View for SessionIslandView {
    fn ui_name() -> &'static str {
        "SessionIslandView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let controller = SessionIslandController::as_ref(app);
        let items = controller.snapshot();
        if items.is_empty() {
            // 理论上有活动会话才会开窗；兜底画空。
            return Empty::new().finish();
        }
        let expanded = controller.is_expanded();
        let content = if expanded {
            self.render_expanded(&items, app)
        } else {
            self.render_collapsed(&items, app)
        };

        // 把内容撑成 pill 精确尺寸（窗口尺寸由控制器 pill_rect 设为同一值），居中填充。
        let (w, h) = pill_size(expanded, &items);
        let sized = ConstrainedBox::new(Align::new(content).finish())
            .with_width(w)
            .with_height(h)
            .finish();

        // 真·胶囊：圆角 = 高度/2（折叠态两端全圆），展开态用稍小的固定圆角更像卡片。
        let radius = if expanded { 14. } else { h / 2. };
        let pill = Container::new(sized)
            .with_background(Fill::Solid(pill_bg()))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(radius)));

        // 悬停/点击 → 派发到本视图 handle_action，由它切换控制器展开态并重排。
        EventHandler::new(pill.finish())
            .on_mouse_in(
                |ctx, _, _| {
                    ctx.dispatch_typed_action(IslandAction::HoverIn);
                    DispatchEventResult::StopPropagation
                },
                None,
            )
            .on_mouse_out(|ctx, _, _| {
                ctx.dispatch_typed_action(IslandAction::HoverOut);
                DispatchEventResult::StopPropagation
            })
            .on_left_mouse_down(|ctx, _, _| {
                ctx.dispatch_typed_action(IslandAction::TogglePin);
                DispatchEventResult::StopPropagation
            })
            .finish()
    }
}

impl TypedActionView for SessionIslandView {
    type Action = IslandAction;

    fn handle_action(&mut self, action: &IslandAction, ctx: &mut ViewContext<Self>) {
        // 把展开意图交给控制器（它负责状态 + 窗口几何）。
        SessionIslandController::handle(ctx).update(ctx, |controller, ctx| match action {
            IslandAction::HoverIn => controller.set_hover(true, ctx),
            IslandAction::HoverOut => controller.set_hover(false, ctx),
            IslandAction::TogglePin => controller.toggle_pin(ctx),
        });
        // 显式重绘本 island 视图：展开↔折叠会换内容布局，尺寸变化通常已触发，但 notify
        // 兜底保证内容立刻切到折叠/展开态（不依赖 native resize 是否带来一次重绘）。
        ctx.notify();
    }
}

/// 岛控制器单例：订阅 agent 事件，负责取数 + 开/关/重排 island 窗口。
///
/// 生命周期：items 非空且存在硬件 notch → 确保窗口开着（折叠态几何）；items 为空或无 notch →
/// 关窗。悬停/点击只改展开态并 `set_window_bounds` 重排；尺寸变化即触发 island 视图重渲染。
/// 数据变化通过 `ModelContext::notify` 唤醒观察它的 island 视图重绘（见 [`SessionIslandView::new`]）。
pub struct SessionIslandController {
    items: Vec<IslandItem>,
    window_id: Option<WindowId>,
    expanded: bool,
    pinned: bool,
    hovering: bool,
}

impl SessionIslandController {
    pub fn new(ctx: &mut ModelContext<Self>) -> Self {
        // 订阅三条 agent 状态事件流：任一变化 → 重算 + 通知观察者（island 视图）。
        let sessions = crate::terminal::cli_agent_sessions::CLIAgentSessionsModel::handle(ctx);
        ctx.subscribe_to_model(&sessions, |me, _e, ctx| {
            me.refresh(ctx);
            ctx.notify();
        });
        let history = crate::ai::blocklist::BlocklistAIHistoryModel::handle(ctx);
        ctx.subscribe_to_model(&history, |me, _e, ctx| {
            me.refresh(ctx);
            ctx.notify();
        });
        let latch = crate::ai::agent_status::AgentTabLatchModel::handle(ctx);
        ctx.subscribe_to_model(&latch, |me, _e, ctx| {
            me.refresh(ctx);
            ctx.notify();
        });

        Self {
            items: Vec::new(),
            window_id: None,
            expanded: false,
            pinned: false,
            hovering: false,
        }
    }

    /// 启动后首帧同步（此时主窗口已建，可安全开窗）。由 `launch()` 调用。
    pub fn sync_initial(ctx: &mut AppContext) {
        let handle = SessionIslandController::handle(ctx);
        handle.update(ctx, |me, ctx| {
            me.refresh(ctx);
            ctx.notify();
        });
    }

    /// 重算 items，并据 notch / items 是否为空决定开、关、重排岛窗口。
    fn refresh(&mut self, ctx: &mut AppContext) {
        self.items = collect_island_items(ctx);

        // 仅调试可见的自检注入：`CUTE_ISLAND_DEMO=1` 时塞几条合成条目，好让岛在没有真实
        // agent 会话的开发机上也能出现，便于逐像素核对位置/单色/滚动/展开。
        // 双重门禁：`debug_assertions`（release 包不含）+ 显式环境变量。绝不影响线上行为。
        if cfg!(debug_assertions) && std::env::var("CUTE_ISLAND_DEMO").is_ok() {
            self.seed_demo_items();
        }

        let notch = ctx.windows().notch_metrics();
        match notch {
            None => self.close_window(ctx),
            Some(n) => {
                if self.items.is_empty() {
                    self.close_window(ctx);
                } else if self.window_id.is_none() {
                    self.open_window(ctx, n);
                } else {
                    self.apply_current_bounds(ctx, n);
                }
            }
        }
    }

    /// 调试自检：注入覆盖四种状态的合成条目（运行中/等待/完成/失败 + 一条长标题测滚动）。
    #[cfg(debug_assertions)]
    fn seed_demo_items(&mut self) {
        if !self.items.is_empty() {
            return;
        }
        use cute_core::ui::icons::Icon;
        self.items = vec![
            IslandItem {
                title: "等待确认：是否允许写入 config".to_string(),
                status: TabAgentStatus::Waiting,
                agent_icon: Some(Icon::ClaudeLogo),
            },
            IslandItem {
                title: "重构渲染层与页签状态收敛".to_string(),
                status: TabAgentStatus::Working { spinning: true },
                agent_icon: Some(Icon::QoderLogo),
            },
            IslandItem {
                title: "已生成改动摘要".to_string(),
                status: TabAgentStatus::Done,
                agent_icon: Some(Icon::OpenAILogo),
            },
            IslandItem {
                title: "命令失败：cargo test exit 101".to_string(),
                status: TabAgentStatus::Failed,
                agent_icon: Some(Icon::GeminiLogo),
            },
            IslandItem {
                title: "超长标题用于验证折叠态横向滚动播报：这个会话的名字故意取得非常长".to_string(),
                status: TabAgentStatus::Working { spinning: true },
                agent_icon: Some(Icon::Terminal),
            },
        ];
    }

    /// Release 构建：岛自检注入恒为空操作（配合调用点的 `cfg!(debug_assertions)` 双保险）。
    #[cfg(not(debug_assertions))]
    fn seed_demo_items(&mut self) {}

    fn open_window(&mut self, ctx: &mut AppContext, notch: (f32, f32, f32)) {
        self.expanded = false;
        self.hovering = false;
        self.pinned = false;
        let rect = self.pill_rect(notch, ctx);
        let (id, _) = ctx.add_window(
            AddWindowOptions {
                window_style: cuteui::platform::WindowStyle::Island,
                window_bounds: cuteui::platform::WindowBounds::ExactPosition(rect),
                title: Some("Cute 灵动岛".to_owned()),
                // 岛不参与「新建窗口用上次位置」的逻辑。
                anchor_new_windows_from_closed_position:
                    cuteui::NextNewWindowsHasThisWindowsBoundsUponClose::No,
                ..Default::default()
            },
            |ctx| SessionIslandView::new(ctx),
        );
        self.window_id = Some(id);
    }

    fn close_window(&mut self, ctx: &mut AppContext) {
        if let Some(id) = self.window_id.take() {
            ctx.windows().close_window(id, TerminationMode::ForceTerminate);
        }
        self.expanded = false;
        self.hovering = false;
        self.pinned = false;
    }

    fn apply_current_bounds(&self, ctx: &mut AppContext, notch: (f32, f32, f32)) {
        if let Some(id) = self.window_id {
            let rect = self.pill_rect(notch, ctx);
            ctx.windows().set_window_bounds(id, rect);
        }
    }

    /// 把 pill 居中于刘海。坐标系约定与 quake 顶边贴靠完全一致：
    /// `active_display_bounds()` 返回的 RectF 里 `origin.y()` 就是「屏幕顶」，
    /// 窗口从顶边向下铺 `size.y`；x 取显示区水平居中。用 `screen_width` 手算负 y 会把
    /// 岛放到屏幕底部（实测踩过这个坑），必须用 display bounds 的顶边。
    fn pill_rect(&self, notch: (f32, f32, f32), ctx: &AppContext) -> RectF {
        let (notch_top, _left_width, _screen_width) = notch;
        let (w, h) = pill_size(self.expanded, &self.items);
        let display = ctx.windows().active_display_bounds();
        let x = display.origin().x() + (display.size().x() - w) / 2.;
        // 顶边贴「刘海下沿」而非屏幕顶：刘海是硬件挖孔（永远全黑、无像素），岛若压在挖孔上
        // 会被裁掉、看着像「在岛后面」。往下让开 notch_top，岛完整落在菜单栏/桌面区。
        // 坐标约定同 quake：`display.origin().y()` 是屏幕顶，加正量向下（值变不负）。
        let y = display.origin().y() + notch_top;
        RectF::new(vec2f(x, y), vec2f(w, h))
    }

    fn set_hover(&mut self, hovering: bool, ctx: &mut AppContext) {
        if self.hovering == hovering {
            return;
        }
        self.hovering = hovering;
        self.expanded = self.pinned || hovering;
        if let Some(n) = ctx.windows().notch_metrics() {
            self.apply_current_bounds(ctx, n);
        }
    }

    fn toggle_pin(&mut self, ctx: &mut AppContext) {
        self.pinned = !self.pinned;
        self.expanded = self.pinned || self.hovering;
        if let Some(n) = ctx.windows().notch_metrics() {
            self.apply_current_bounds(ctx, n);
        }
    }

    pub fn snapshot(&self) -> Vec<IslandItem> {
        self.items.clone()
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }
}

impl Entity for SessionIslandController {
    type Event = ();
}

impl SingletonEntity for SessionIslandController {}

/// 白色单色图标（对勾 / 三角），尺寸与点环一致。
fn mono_icon(icon: Icon) -> Box<dyn Element> {
    let glyph = icon
        .to_cuteui_icon(ThemeFill::Solid(mono_white()))
        .finish();
    ConstrainedBox::new(glyph)
        .with_width(GLYPH_SIZE)
        .with_height(GLYPH_SIZE)
        .finish()
}
