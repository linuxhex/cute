//! macOS 物理灵动岛（P3b）：贴系统刘海的 borderless 通知/状态岛。
//!
//! 交互模型（用户 2026-11-14 敲定，本次修订）：
//! - **不点开 = 常驻状态**：岛平时也显示——只要存在活动会话（运行中 / 等待确认 / 完成未查看 /
//!   失败），就在刘海处常驻展示**优先级最高**的那条（待确认 > 失败 > 运行中 > 完成）。状态变化
//!   时自动刷新（贴合真·灵动岛常驻 live activity 的观感，而不是只在变化时闪一下）。
//! - **点击 = 展开**：点一下岛展开全部活动会话（每条一行：agent 品牌图标 + 状态图形 + 标题）。
//!   再点一下收起。
//! - **无活动会话**：岛整个隐藏（包括无硬件刘海时）。
//! - **无硬件刘海**：`WindowManager::notch_metrics()` 为 `None` → 岛整个不出现。
//! - **单色图像，零颜色**：状态只用「形状 + 明暗/运动」——运行中=白点环旋转、等待=白点环冻结、
//!   完成=白对勾、失败=白三角；agent 品牌图标也走单色白（遵守「状态/图标不染色」硬约束，
//!   靠不同 logo 形状打破单调）。
//!
//! 取数走 [`collect_island_items`] 的岛专用 waterfall：插件/托管/has_handler（codex）
//! 的**可信**事件状态直接进岛；命令探测会话用岛自持的输出高度观察（零副作用，
//! 不碰页签的有状态基准）判定「正在产出」——没有真实证据不进岛，绝不虚报
//! 「运行中 +N」。会话事件驱动刷新之外再加低频轮询，兜住命令探测无事件流的
//! 跑/闲切换。
//!
//! 动画：`repaint_after` 用同一批 element 实例重跑 paint，`RingElement` 靠普通可变字段逐帧推进；
//! 展开/折叠的窗口尺寸变化走 native `setFrame:animate:`（见 window.m `isIslandMode`），平滑形变。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use cute_core::ui::appearance::Appearance;
use cute_core::ui::icons::Icon;
use cute_core::ui::theme::Fill as ThemeFill;
use cuteui::elements::auto_scroll_text::{AutoScrollTextElement, AutoScrollTextStateHandle};
use cuteui::r#async::Timer;
use cuteui::elements::{
    Align, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, DispatchEventResult,
    Empty, Element, EventHandler, Fill, Flex, MainAxisAlignment, ParentElement, Point, Radius,
    SizeConstraint, Text,
};
use cuteui::platform::TerminationMode;
use cuteui::{
    AddWindowOptions, AppContext, Entity, EntityId, LayoutContext, ModelContext,
    PaintContext, SingletonEntity, TypedActionView, View, ViewContext, WindowId,
};
use pathfinder_color::ColorU;
use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::{vec2f, Vector2F};

use crate::ai::agent_status::{
    collect_island_items, island_priority, IslandItem, IslandOutputObservation, TabAgentStatus,
};

/// 折叠态（通知）高度。
const COLLAPSED_HEIGHT: f32 = 24.;
/// 通知横幅宽度上下限（pt）：按内容收窄，超长标题在横幅内横向滚动。
const COLLAPSED_MIN_WIDTH: f32 = 132.;
const COLLAPSED_MAX_WIDTH: f32 = 360.;
/// 展开态宽度上下限 + 行高 + 最多展示条数。
const EXPANDED_MIN_WIDTH: f32 = 200.;
const EXPANDED_MAX_WIDTH: f32 = 420.;
const ROW_HEIGHT: f32 = 24.;
const MAX_EXPANDED_ROWS: usize = 8;
/// 状态图形 / agent 品牌图标尺寸。
const GLYPH_SIZE: f32 = 16.;
const LOGO_SIZE: f32 = 14.;
const LOGO_GAP: f32 = 4.;
const PAD_X: f32 = 12.;
const GAP: f32 = 8.;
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
const RING_DOT_COUNT: usize = 8;
const RING_CYCLE_MS: f32 = 1000.;
/// 岛的轮询取数间隔。命令探测会话没有事件流（输出增长/停止不产生任何模型事件），
/// 岛对「跑/闲」切换的感知只能靠低频重取数；插件/托管会话的事件仍实时触发。
const ISLAND_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// 岛当前该怎么画。
enum IslandMode {
    /// 不显示（无通知且未展开）。
    Hidden,
    /// 折叠：一条通知横幅。
    Notification(Box<IslandItem>),
    /// 展开：全部会话列表。
    Expanded(Vec<IslandItem>),
}

/// 是否开启自检 demo：`CUTE_ISLAND_DEMO=1` 时注入合成条目，release 也生效
/// （用于安装包上手验证岛真的在渲染，无真实 agent 也能看到一条横幅）。
fn island_demo_enabled() -> bool {
    std::env::var_os("CUTE_ISLAND_DEMO").is_some()
}

/// 粗略估算一行文本像素宽（CJK 整宽、拉丁半宽），用于把岛宽收到贴合内容。
fn est_text_width(text: &str, px: f32) -> f32 {
    text.chars()
        .map(|c| {
            let u = c as u32;
            if u >= 0x2E80 {
                px
            } else {
                px * 0.56
            }
        })
        .sum()
}

/// 行首组合（`[品牌图标][状态图形]`）宽度，须与 `leading()` 渲染一致。
fn leading_width(item: &IslandItem) -> f32 {
    if item.agent_icon.is_some() {
        LOGO_SIZE + LOGO_GAP + GLYPH_SIZE
    } else {
        GLYPH_SIZE
    }
}

/// 折叠通知宽度：`[品牌图标][环] 标题`，夹在 [min,max]。
fn notification_width(item: &IslandItem) -> f32 {
    let w = PAD_X * 2.0 + leading_width(item) + GAP + est_text_width(&item.title, TICKER_FONT_SIZE);
    w.clamp(COLLAPSED_MIN_WIDTH, COLLAPSED_MAX_WIDTH)
}

/// 通知里标题可占用的最大宽度（超出即横向滚动播报）。
fn notification_ticker_max(item: &IslandItem) -> f32 {
    (notification_width(item) - PAD_X * 2.0 - leading_width(item) - GAP).max(40.0)
}

/// 展开态宽度：取最宽一行，夹在 [min,max]。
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

/// 岛 pill 尺寸（依模式），控制器与视图共用同一套几何，避免漂移。
fn pill_size(mode: &IslandMode) -> (f32, f32) {
    match mode {
        IslandMode::Hidden => (COLLAPSED_MIN_WIDTH, COLLAPSED_HEIGHT),
        IslandMode::Notification(item) => (notification_width(item), COLLAPSED_HEIGHT),
        IslandMode::Expanded(items) => {
            let rows = items.len().min(MAX_EXPANDED_ROWS)
                + if items.len() > MAX_EXPANDED_ROWS { 1 } else { 0 };
            (expanded_width(items), 8. + rows.max(1) as f32 * ROW_HEIGHT)
        }
    }
}

/// 单色白点环 element：`spinning=true` 逐帧推进相位（运行中），否则静态 3 亮（等待/冻结）。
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

/// 点击展开/收起动作（由 `EventHandler` 派发到本视图）。
#[derive(Clone, Debug)]
pub enum IslandAction {
    ToggleExpand,
}

/// 岛窗口的根视图。渲染完全自包含，模式取自身 + [`SessionIslandController`]。
pub struct SessionIslandView {
    scroll_state: AutoScrollTextStateHandle,
}

impl SessionIslandView {
    fn new(ctx: &mut ViewContext<Self>) -> Self {
        // 观察控制器：模式/数据变化 → 本 island 窗口重渲染。
        let controller = SessionIslandController::handle(ctx);
        ctx.observe(&controller, |_, _, ctx| ctx.notify());

        Self {
            scroll_state: AutoScrollTextStateHandle::new(),
        }
    }

    /// 单色状态图形：运行中=旋转环，等待=冻结环，完成/空闲=对勾，失败=三角。无颜色。
    fn glyph(status: &TabAgentStatus) -> Box<dyn Element> {
        match status {
            TabAgentStatus::Working { spinning } => RingElement::new(*spinning).finish(),
            TabAgentStatus::Waiting => RingElement::new(false).finish(),
            TabAgentStatus::Done => mono_icon(Icon::Check),
            TabAgentStatus::Failed => mono_icon(Icon::Triangle),
            // 跑完/空闲：不显示「冻结的转圈环」（看着像卡住的运行中），改用对勾表示已结束。
            TabAgentStatus::Idle => mono_icon(Icon::Check),
        }
    }

    /// 行首组合：`[agent 品牌图标] [状态图形]`。品牌图标单色白（不随状态染色）。
    fn leading(item: &IslandItem) -> Box<dyn Element> {
        let mut row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(LOGO_GAP);
        if let Some(icon) = item.agent_icon {
            let logo = icon.to_cuteui_icon(ThemeFill::Solid(mono_white())).finish();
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

    /// 折叠通知：`[品牌图标][环] 标题`（标题超长则横向滚动）。
    fn render_notification(&self, item: &IslandItem, app: &AppContext) -> Box<dyn Element> {
        let font = Appearance::as_ref(app).ui_font_family();
        let mut row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(GAP);
        row.add_child(Self::leading(item));
        let ticker = AutoScrollTextElement::new(
            item.title.clone(),
            font,
            TICKER_FONT_SIZE,
            mono_white(),
            self.scroll_state.clone(),
        )
        .finish();
        row.add_child(
            ConstrainedBox::new(ticker)
                .with_max_width(notification_ticker_max(item))
                .finish(),
        );
        Container::new(row.finish())
            .with_padding_left(PAD_X)
            .with_padding_right(PAD_X)
            .finish()
    }

    /// 展开列表：每条一行 `[品牌图标][状态图形] 标题`，最多 `MAX_EXPANDED_ROWS` 条。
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
        let mode = controller.mode();

        // 内容（依模式）；Hidden 时窗口本应已关，兜底画空。
        let content: Option<Box<dyn Element>> = match &mode {
            IslandMode::Hidden => None,
            IslandMode::Notification(item) => Some(self.render_notification(item, app)),
            IslandMode::Expanded(items) => Some(self.render_expanded(items, app)),
        };
        let Some(content) = content else {
            return Empty::new().finish();
        };

        // 把内容撑成 pill 精确尺寸（窗口尺寸由控制器 pill_rect 设为同一值），居中填充。
        let (w, h) = pill_size(&mode);
        let expanded = matches!(mode, IslandMode::Expanded(_));
        let sized = ConstrainedBox::new(Align::new(content).finish())
            .with_width(w)
            .with_height(h)
            .finish();
        let radius = if expanded { 14. } else { h / 2. };
        let pill = Container::new(sized)
            .with_background(Fill::Solid(pill_bg()))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(radius)));

        // 点击 → 展开/收起（通知态点一下看全部，展开态点一下收起）。
        EventHandler::new(pill.finish())
            .on_left_mouse_down(|ctx, _, _| {
                ctx.dispatch_typed_action(IslandAction::ToggleExpand);
                DispatchEventResult::StopPropagation
            })
            .finish()
    }
}

impl TypedActionView for SessionIslandView {
    type Action = IslandAction;

    fn handle_action(&mut self, action: &IslandAction, ctx: &mut ViewContext<Self>) {
        match action {
            IslandAction::ToggleExpand => {
                SessionIslandController::handle(ctx).update(ctx, |c, ctx| c.toggle_expand(ctx));
                ctx.notify();
            }
        }
    }
}

/// 岛控制器单例：订阅 agent 事件，做**状态变化 diff** → 弹通知；负责开/关/重排 island 窗口。
pub struct SessionIslandController {
    /// 当前所有活动会话（展开列表用）。
    items: Vec<IslandItem>,
    /// 上一帧每个会话的状态，用于 diff 出「动作变化」。
    prev: HashMap<EntityId, TabAgentStatus>,
    /// 折叠态正在播报的通知条目。
    notification: Option<IslandItem>,
    /// 是否展开（点击切换）。
    expanded: bool,
    window_id: Option<WindowId>,
    /// 上次应用到岛窗的几何。agent 事件很密，绝大多数 refresh 算出的 rect 与上次相同；
    /// 不去重就会对 native 层反复 setFrame:animate:（AppKit 动画会泵嵌套事件循环，
    /// 在事件处理借用未释放时重入 mac 回调导致 RefCell 双借 panic，release 实测）。
    last_applied_rect: Option<RectF>,
    /// 调试自检：合成条目缓存（key 稳定）。
    demo_cache: Option<Vec<IslandItem>>,
    /// 命令探测会话的岛侧输出观察（自持基准，对会话状态零改动）。
    observation: IslandOutputObservation,
    /// 已排定的轮询取数 handle。任意时刻至多一个 pending（事件风暴不堆叠）。
    poll_abort: Option<futures::stream::AbortHandle>,
}

impl SessionIslandController {
    pub fn new(ctx: &mut ModelContext<Self>) -> Self {
        let sessions = crate::terminal::cli_agent_sessions::CLIAgentSessionsModel::handle(ctx);
        ctx.subscribe_to_model(&sessions, |me, event, ctx| {
            // 会话结束（命令退出/页签关闭）后清观察基准：EntityId 会被 recycle，
            // 残留基准会误配给复用同 id 的新会话。
            if let crate::terminal::cli_agent_sessions::CLIAgentSessionsModelEvent::Ended {
                terminal_view_id,
                ..
            } = event
            {
                me.observation.forget(*terminal_view_id);
            }
            me.refresh(ctx);
        });
        let history = crate::ai::blocklist::BlocklistAIHistoryModel::handle(ctx);
        ctx.subscribe_to_model(&history, |me, _e, ctx| me.refresh(ctx));
        let latch = crate::ai::agent_status::AgentTabLatchModel::handle(ctx);
        ctx.subscribe_to_model(&latch, |me, _e, ctx| me.refresh(ctx));

        Self {
            items: Vec::new(),
            prev: HashMap::new(),
            notification: None,
            expanded: false,
            window_id: None,
            last_applied_rect: None,
            demo_cache: None,
            observation: IslandOutputObservation::new(),
            poll_abort: None,
        }
    }

    /// 启动后首帧同步（主窗口已建，可安全开窗）。由 `launch()` 调用。
    pub fn sync_initial(ctx: &mut AppContext) {
        let handle = SessionIslandController::handle(ctx);
        handle.update(ctx, |me, ctx| me.refresh(ctx));
    }

    /// 重算 + 数据更新：展开态实时列表；折叠态常驻显示优先级最高的一条。
    fn refresh(&mut self, ctx: &mut ModelContext<Self>) {
        // 新一轮取数前取消上一轮排定的轮询（事件触发的 refresh 与轮询触发共用
        // 本入口，保证任意时刻至多一个 pending）。
        if let Some(handle) = self.poll_abort.take() {
            handle.abort();
        }
        let mut new_items = collect_island_items(ctx, &mut self.observation);

        // 自检注入：`CUTE_ISLAND_DEMO=1` 时塞合成条目（缓存一次 → key 稳定）。
        // 既可用于 debug 视觉自测，也可在 **release 安装包** 上手验证岛真的在渲染
        // （无真实 agent 也能看到一条 demo 横幅）。不设该环境变量时不注入。
        if island_demo_enabled() {
            if self.demo_cache.is_none() {
                self.demo_cache = Some(demo_items());
            }
            new_items = self.demo_cache.clone().unwrap_or_default();
        }

        // 统一按展示优先级排序（待确认 > 失败 > 运行中 > 完成），保证折叠态 `first()` 恒定是
        // 最高优先级的那条；真实取数与 demo 注入两条来源都过这一排序。
        new_items.sort_by_key(|i| island_priority(&i.status));

        self.items = new_items;
        self.prev = self
            .items
            .iter()
            .map(|i| (i.key, i.status))
            .collect();

        // 无硬件刘海 → 彻底隐藏。
        let notch = match ctx.windows().notch_metrics() {
            Some(n) => n,
            None => {
                self.hide(ctx);
                return;
            }
        };

        // 有刘海才续轮询（无刘海岛根本不出现，轮询纯浪费）。空 items 也要续：
        // 闲置的命令探测会话突然开始输出没有任何事件，只有轮询能发现它。
        self.schedule_next_poll(ctx);

        if self.expanded {
            // 展开态：列表随数据实时更新（不自动收起）。
            if self.items.is_empty() {
                self.expanded = false;
                self.hide(ctx);
            } else {
                self.ensure_window(ctx, notch);
                self.apply_bounds(ctx, notch);
                ctx.notify();
            }
            return;
        }

        // 折叠常驻态：有活动会话就显示优先级最高的一条（待确认 > 失败 > 运行中 > 完成），
        // 空了就隐藏。状态变化时会随 items 重算 + 窗口形变（贴合真·灵动岛 live activity 观感）。
        if let Some(top) = self.items.first() {
            self.notification = Some(top.clone());
            self.ensure_window(ctx, notch);
            self.apply_bounds(ctx, notch);
            ctx.notify();
        } else {
            self.hide(ctx);
        }
    }

    /// 排定下一次轮询取数。命令探测会话的输出增长没有事件流，岛对「跑/闲」切换
    /// 的感知只能靠低频重取数；事件触发的 refresh 也走这里续期，用 abort handle
    /// 保证任意时刻至多一个排定（事件风暴不堆叠）。参照
    /// `agent_conversations_model` 的 schedule_next_poll 模式。
    fn schedule_next_poll(&mut self, ctx: &mut ModelContext<Self>) {
        let handle = ctx.spawn(
            async move { Timer::after(ISLAND_POLL_INTERVAL).await; },
            |me, _, ctx| me.refresh(ctx),
        );
        self.poll_abort = Some(handle.abort_handle());
    }

    /// 点击切换展开/收起。
    fn toggle_expand(&mut self, ctx: &mut ModelContext<Self>) {
        let Some(notch) = ctx.windows().notch_metrics() else {
            return;
        };
        self.expanded = !self.expanded;
        if self.expanded {
            // 展开：确保窗口在，显示全部。
            self.ensure_window(ctx, notch);
            self.apply_bounds(ctx, notch);
        } else {
            // 收起：回到折叠（有活动会话则显示常驻条，否则隐藏）。
            self.notification = None;
            self.hide(ctx);
        }
        ctx.notify();
    }

    fn ensure_window(&mut self, ctx: &mut ModelContext<Self>, notch: (f32, f32, f32)) {
        if self.window_id.is_some() {
            return;
        }
        let rect = self.pill_rect(notch, ctx);
        let (id, _) = ctx.add_window(
            AddWindowOptions {
                window_style: cuteui::platform::WindowStyle::Island,
                window_bounds: cuteui::platform::WindowBounds::ExactPosition(rect),
                title: Some("Cute 灵动岛".to_owned()),
                anchor_new_windows_from_closed_position:
                    cuteui::NextNewWindowsHasThisWindowsBoundsUponClose::No,
                ..Default::default()
            },
            |ctx| SessionIslandView::new(ctx),
        );
        self.window_id = Some(id);
        // 建窗时已按 rect 开窗，登记为已应用几何，紧跟其后的 apply_bounds 才能被去重掉。
        self.last_applied_rect = Some(rect);
    }

    fn apply_bounds(&mut self, ctx: &mut ModelContext<Self>, notch: (f32, f32, f32)) {
        if let Some(id) = self.window_id {
            let rect = self.pill_rect(notch, ctx);
            // 几何与上次相同（事件密集时是常态）就不动 native 窗：跳过 setFrame:animate:
            // 的嵌套事件循环泵，也避免无意义的窗口形变动画。
            if self.last_applied_rect == Some(rect) {
                return;
            }
            self.last_applied_rect = Some(rect);
            ctx.windows().set_window_bounds(id, rect);
        }
    }

    fn hide(&mut self, ctx: &mut ModelContext<Self>) {
        self.notification = None;
        self.last_applied_rect = None;
        if let Some(id) = self.window_id.take() {
            ctx.windows().close_window(id, TerminationMode::ForceTerminate);
        }
    }

    /// 把 pill 居中于刘海，顶边贴「刘海下沿」（避开硬件挖孔）。坐标约定同 quake Top：
    /// `active_display_bounds().origin().y()` 是屏幕顶，加正量向下。
    fn pill_rect(&self, notch: (f32, f32, f32), ctx: &AppContext) -> RectF {
        let (notch_top, _left_width, _screen_width) = notch;
        let (w, h) = pill_size(&self.mode());
        let display = ctx.windows().active_display_bounds();
        let x = display.origin().x() + (display.size().x() - w) / 2.;
        let y = display.origin().y() + notch_top;
        RectF::new(vec2f(x, y), vec2f(w, h))
    }

    fn mode(&self) -> IslandMode {
        if self.expanded {
            IslandMode::Expanded(self.items.clone())
        } else if let Some(n) = self.notification.clone() {
            IslandMode::Notification(Box::new(n))
        } else {
            IslandMode::Hidden
        }
    }
}

impl Entity for SessionIslandController {
    type Event = ();
}

impl SingletonEntity for SessionIslandController {}

/// 白色单色图标（对勾 / 三角），尺寸与点环一致。
fn mono_icon(icon: Icon) -> Box<dyn Element> {
    let glyph = icon.to_cuteui_icon(ThemeFill::Solid(mono_white())).finish();
    ConstrainedBox::new(glyph)
        .with_width(GLYPH_SIZE)
        .with_height(GLYPH_SIZE)
        .finish()
}

/// 自检 demo：合成覆盖四种状态 + 一条超长标题的条目（各带不同 agent logo）。
/// 由 `island_demo_enabled()`（读取 `CUTE_ISLAND_DEMO` 环境变量）决定是否注入，
/// debug 与 **release 构建都编入**——这样装好 release 安装包后也能设环境变量验证岛在渲染。
fn demo_items() -> Vec<IslandItem> {
    [
        (
            "等待确认：是否允许写入 config",
            TabAgentStatus::Waiting,
            Icon::ClaudeLogo,
        ),
        (
            "重构渲染层与页签状态收敛",
            TabAgentStatus::Working { spinning: true },
            Icon::QoderLogo,
        ),
        (
            "已生成改动摘要",
            TabAgentStatus::Done,
            Icon::OpenAILogo,
        ),
        (
            "命令失败：cargo test exit 101",
            TabAgentStatus::Failed,
            Icon::GeminiLogo,
        ),
        (
            "超长标题用于验证折叠态横向滚动播报：这个会话的名字故意取得非常长用来触发滚动",
            TabAgentStatus::Working { spinning: true },
            Icon::Terminal,
        ),
    ]
    .into_iter()
    .map(|(title, status, logo)| IslandItem {
        key: EntityId::new(),
        title: title.to_string(),
        status,
        agent_icon: Some(logo),
    })
    .collect()
}
