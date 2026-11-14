# OMJF-00000 实现计划：页签 agent 状态 + 会话名 + 灵动岛

配套分析见 `analysis.md`。排期原则（用户 R5）：**一个地基 + 分步骤，岛后置，能一起设计的一起设计**。

```
P0 地基 ──┬── P1 页签状态（修回归，可独立上线）
          ├── P2 会话名（可与 P1 并行）
          └── P3 灵动岛（后置，复用 P0/P1 产出）
```

---

## P0 地基：单一状态真相源 `SessionStatusRegistry`

> 目标：把散在三处事件源的状态收敛成一个只读视图，供页签/垂直页签/岛/通知共用。这是 R1 修回归的地基，也是 R4 兼容性的落点，也是 R3 岛的数据源。

### T0.1 新增 registry model

- 新文件：`app/src/ai/agent_status_registry.rs`
- 范式参照：`app/src/terminal/cli_agent_sessions/mod.rs`（`SingletonEntity` + `ModelHandle` + 事件枚举）；注册方式参照 `app/src/lib.rs:1272/:1276`，在 `lib.rs` 增加 `ctx.add_singleton_model(...)`
- 数据结构：

```rust
pub struct AgentSessionStatus {
    pub terminal_view_id: EntityId,
    pub agent: AgentKind,              // CLIAgent(Claude|Qoder|Codex|Gemini|OpenCode|...) | Hosted | Task
    pub capability: AgentCapability,   // 见 T0.2
    pub status: Option<ConversationStatus>,
    pub started_at: Option<Instant>,
    pub session_id: Option<String>,    // 供 P2 标题反查
    pub blocked_action: Option<String>,
}
```

- 订阅（全部是既有事件，不新增生产端）：
  1. `CLIAgentSessionsModelEvent::StatusChanged` — 声明 `app/src/terminal/cli_agent_sessions/mod.rs:263`，发送点 `:435`
  2. `BlocklistAIHistoryEvent::UpdatedConversationStatus` — 发送点 `app/src/ai/blocklist/history_model.rs:860`（含 `Restored` 判别，恢复态**不得**触发通知/点亮）
  3. `AgentConversationsModelEvent::ConversationUpdated { kind }` — 声明 `app/src/ai/agent_conversations_model.rs:550`，发送点 `:1370`
- 对外 API（渲染路径专用，必须零阻塞）：
  - `fn status_of(&self, terminal_view_id: EntityId) -> Option<&AgentSessionStatus>`
  - `fn active_sessions(&self) -> Vec<AgentSessionStatus>`（P3 岛用，按 `started_at` 排序， Blocked 优先）
  - `fn can_show(&self, state: StateKind) -> bool` — **能力闸**，见 T0.2

### T0.2 `AgentCapability` 位标（R4 的强制产物）

```rust
pub struct AgentCapability { rich_status: bool, has_handler: bool, hosted: bool }
```

取值来源（**照抄既有判定，禁止自造**）：
- `rich_status` ← `app/src/terminal/cli_agent_sessions/listener/mod.rs:38 agent_supports_rich_status()`
- `has_handler` ← 同文件 `:57 create_handler()` 是否 `Some`
- `hosted` ← 是否来自 `BlocklistAIHistoryModel` / `AgentConversationsModel`

派生的显示规则（写进 registry，不在各 UI 里重复判断）：

| 状态 | 显示条件 |
|---|---|
| 运行中 | `rich_status` 或 `has_handler` 或（启发式输出增长） |
| **等待确认** | **仅 `rich_status == true`**（codex=false、amp 等无 handler=false → 不显示，避免假 slot） |
| 完成 | `rich_status` 或 `hosted` |
| 失败 | `hosted` 或 `task`（CLI 事件流目前无失败态上报） |

### T0.3 抽公共 resolver（消除双实现漂移）

- 现状：`app/src/workspace/view/vertical_tabs.rs:921 summary_conversation_status_for_terminal` 已经是**正确**的取数顺序（先 CLI session 再回落 hosted）。
- 动作：把它**提取**为 registry 的方法 `fn resolve_for_terminal_view(terminal_view, app) -> Option<ConversationStatus>`，`vertical_tabs.rs` 改为调用；同时 P1 页签也调用它。
- 禁止：在 `tab.rs` 里再写一份 waterfall。

### T0.4 验收（P0）
- [ ] mac 真编译通过（`cargo check -p app` 不够，需实际构建运行，见"通用验收"）
- [ ] 单测：给定三种事件源输入，registry 归一结果一致；`Restored` 不产生"新完成"事件
- [ ] 单测：`can_show` 对 codex 返回 等待确认=false

---

## P1 页签状态（修回归 + 表现层定稿）

### T1.1 删除错误取数，接回 registry

- `app/src/tab.rs:1439 get_agent_tab_status()`：
  - **删掉** `BlocklistAIHistoryModel::active_conversation(...)` 这条唯一取数路径
  - 改为 `AgentStatusRegistry::resolve_for_terminal_view(...)`
  - 保留 `Indicator::AgentActive` 前置 gate（`:1439` 首行），但 gate 的判定源也要能覆盖 CLI agent（`agent_indicator()` `tab.rs:1052` → `agent_icon.rs:36` 已是正确判定，无需改）
- **保留并继续复用** `compute_agent_activity()` `app/src/tab.rs:1407`：它是"是否真在产出"的启发式（插件事件路径 + 命令探测路径两条都覆盖），改不了也不该改；`Working` 的**旋转与否**继续由它驱动，与旧行为一致。

### T1.2 点环状态族（用户选定的 A 方案）

几何与色板全部复用，**不新增图标语义**：

| 状态 | 视觉 | 实现 |
|---|---|---|
| Working | 8 点环**旋转**，品牌色 + 全彩 logo | `RollingDotsElement`（`tab.rs:155-266`，8 点/0.5px/3.5px/总 8px）原样复用 |
| **Waiting** | **同 8 点环冻结**，3 亮 5 暗，`ansi_fg_yellow` | 给 `RollingDotsElement` 加 `RotationMode { Spinning, Frozen{lit_count} }`，Frozen 分支固定 `active_pos`、**不调用 `repaint_after`** |
| Done | 14px 圆底 + `Icon::Check` green | `conversation.rs:4184` 正典色 + `render_status_element`（`conversation_status_ui.rs:32`） |
| Failed | 14px 圆底 + `Icon::Triangle` red | 同上 |
| Idle | 仅去色 agent logo（不加环） | 现状态，沿用"空闲降噪"约定（`vertical_tabs.rs:266`） |

改动点：`app/src/tab.rs:1544-1660`（`Indicator::AgentActive` 分支）→ 按上表重写；`:1699 render_tab_container_internal` 的 slot 与 `:1670-1682` 尺寸包裹**不动**。

### T1.3 清理死代码

- 删除 `AgentTabStatus::emoji()` `app/src/tab.rs:87-96`（零调用）
- 删除 `tab.rs:1600-1633` 的 `Text::new_inline("⏳"/"✅"/"🚫"/"❌")` emoji 渲染分支
- `AgentTabStatus` 枚举本身保留（`Blocked` 与 `Waiting` 语义合并问题：CLI 侧 `Blocked` 就是"等待确认"，hosted 侧 `Blocked` 也是待确认 → **合并为 Waiting**，枚举删掉 `Blocked` 变体，避免两个近义态并存）

### T1.4 Done「看过即消」

- 用现成未读门闩 `app/src/ai/agent_management/notifications/item.rs:211 has_unread_for_terminal_view`
- 规则：`Success` 且未读 → 显示 ✅；用户切到该页签（`view.rs:4482 activate_tab` 路径）→ 标记已读 → 熄灭回 `Idle`
- 不加持久化表（`TabData` 不加字段，YAGNI）

### T1.5 重绘成本护栏（不可退化）

- 保持既有分级降频（`tab.rs:136-147`）：窗口失焦**全停** / 非活跃页签 `INACTIVE_TAB_REPAINT_INTERVAL_MS=500` / 活跃页签不画环
- Frozen 模式必须零 `repaint_after` 调用
- 验收含真机采样：10+ agent 页签同时在跑，主线程不卡（对照历史上 `build_scene` 打满 100% 的事故记录）

### T1.6 垂直页签同步
- `vertical_tabs.rs:2893 render_session_status_indicator`、`:921` 改调 registry resolver（T0.3），保证横竖两套页签说同一句话

### T1.7 特性开关
- 新增 `FeatureFlag::TabAgentStatusRing`（`crates/cute_features/src/lib.rs`，参照 `:660 VerticalTabs` 写法），默认关，灰度可控，便于关掉回归

---

## P2 会话名 = 页签名

### T2.1 接通「第一次对话即时触发」

- 现状：`app/src/ai/blocklist/external_agent_scanner.rs:269 request_title_summary()` **全仓零调用点**；总结实际由 30s 扫描节拍驱动（`:437-470` 一带），最坏延迟 ~30s。
- 动作：在 `app/src/terminal/view/tab_metadata.rs:10 preferred_tab_title()` 命中第 3 级（`session_title_by_id`）且返回的仍是"原文截断/fallback"标题时，调用 `global_cache().request_title_summary(sid)`（幂等 + `try_lock` + fail-open，本就是为此设计）
- 判定"是否 fallback"复用现成 `:1135 title_is_fallback` / `title_needs_summary`，不新造判断

### T2.2 总结器解耦（R4 兼容核心）

- 现状：`external_agent_scanner.rs:1342` 与 `history_model.rs:2546` 两处**硬编码 `claude` 二进制**
- 动作：抽 `app/src/ai/agent_title_summarizer.rs`：
  - `fn detect_backend() -> Option<SummarizeBackend>`，按序探测本机 `claude` → `qoder` → `gemini` → `codex` 的等价非交互 `-p` 形式 → 内置 AI 通道 → **全不可用则返回 None，跳过总结保留截断标题**
  - **保留原有三道闸**：非阻塞信号量、超时杀进程、每轮上限（`:87/:81/:95`）——新后端一律走同一闸
  - 两处调用点改为调用它；提示词与 200 字截断保持 `:1330` 语义
- 短输入保护：原文 ≤8 字**不送总结**（短 prompt 本身已是好标题，总结反而劣化）

### T2.3 codex 标题缺失（范围待定项）

- 实测：本机 `~/.codex/` 无 `projects/`（是 sqlite），`scan_source:840` 只认 `~/.<agent>/projects/<编码>/*.jsonl` → codex 会话名**恒空**
- 两个选项，**需用户拍板**：
  - (a) 本期不做，但 codex 页签必须**回落到已有优先级 4（启动命令解析）/5（目录名）**，不得显示空白 —— 现状 `read_dir` 失败即 `return`，本身不会显示空白，此项只需补一条回归测试
  - (b) 本期新增 codex 布局解析分支（sqlite 或日期分层目录），工作量额外 +1~2 天

### T2.4 优先级冲突确认
- 用户手动改名（优先级 1）天然压得住 ✅ 不动
- 待确认：会话名（3）是否要提到插件上报标题（2）之前。**推荐：不动**，插件 `display_title` 更新更即时，改序会引入回归面

---

## P3 灵动岛（后置；设计已定稿，实现在 P0/P1 稳定后）

设计目标（分析 §5 已定）：与页签共用同一套图形语言与同一份 registry 数据。

```
收起态  notch 右缘小点：N 个进行中（magenta）+ 有等待确认则 1 个 amber
播报态  ┌──────────────────────────────────┐
        │ ▉ 修复登录态串号 · ⚙︎在跑(点环) ▉ │  逐条 2.5s 轮播
        └──────────────────────────────────┘
展开态  列表：状态 + 会话名 + （二期：点击跳转）
```

### T3.1 数据层
- 新增 `IslandModel`（`SingletonEntity`），**只读** `AgentStatusRegistry::active_sessions()`，不自建状态判断
- 播报序：`Blocked` > `InProgress` > `Success(未读)`；上限 8 条，超出折叠为「+N」

### T3.2 跑马灯连续循环模式
- `crates/cuteui_core/src/elements/marquee_text.rs:245` 动画门现为 `hovered && overflows`，且 `scroll_offset` 是"跑完一轮即停"（`:152-156` 清 `animation_start_time` 返回 0）
- 动作：加 `MarqueeMode::Continuous`（循环 wrap + 自续 `repaint_after`，范式抄 `shimmering_text.rs:246/:274`），默认仍为 hover 模式，**页签标题行为零改变**

### T3.3 宿主形态分两步（关键成本决策）
- **T3.3a 应用内 A 形态（先做）**：挂在页签栏所在的外层列里。真实组装点 = `app/src/workspace/view.rs:21836 fn render` 里的 `outer_column.add_child(self.render_tab_bar(...))`（`:21856` 与 `:21868` 两个分支），在 `render_tab_bar` **之前** `add_child` 一条 `IslandStrip` 即可。零平台改动，跨 mac/linux 通用。
  - 更正：此前文档写的 `tab_bar_group_header :18248-18291` 锚点**不存在**（`grep tab_bar_group_header` 全仓 0 命中，`view.rs:18248` 实为侧菜单图标按钮，traffic-light 预留另在他处）——「宽度与 notch 实测吻合」的说法作废，勿沿用。
- **T3.3b 真物理岛 C 形态（后做）**，需新建基建（全仓现状：零 notch/island/NSStatusItem/borderless 基建）：
  1. borderless 窗口工厂：`crates/cuteui/src/platform/mac/objc/window.m:19` 全仓唯一 mask 含 `Titled`，需新增 mask 分支 + `window.rs:420-468` extern 声明同步
  2. 小窗豁免：`window.m:304-309` pin 窗硬下限 `minSize 480×192`，岛约 200×32pt 需豁免
  3. 更高 window level：现有 `NSFloatingWindowLevel` **按设计在菜单栏之下**（`:670-671` 注释），需 `NSStatusWindowLevel` + `NSWindowCollectionBehaviorStationary`；注意 `set_always_on_top` 对 CutePanel 是 early-return（`:1069-1073`）
  4. 屏幕坐标豁免：`constrainFrameRect:toScreen:` `:397` 会把窗夹回屏内，套用现成 `_suppressFrameConstraintsDuringDrag` 范式（`:333`）
  5. notch 尺寸：全仓仅 `screenFrame()`（`objc/app.m:93`），需新增 `safeAreaInsets` / `auxiliaryTopLeftArea` 查询 + `WindowManager` 层 trait 方法
  6. 鼠标穿透：`scene.rs:526 set_active_layer_click_through` 是**绘制层**，非 AppKit `ignoresMouseEvents`，全仓无后者
  7. accessory policy：`app.m:494` 硬编码 `NSApplicationActivationPolicyRegular`，岛不应进 Dock/窗口菜单（`isExcludedFromWindowsMenu` 现返回 `NO`）
- 降级链（必须实现）：有 notch → C；`safeAreaInsets.top == 0` / 外接屏 → 屏顶居中胶囊；非 mac → A 形态
- 复用：单实例生命周期簿记抄 `app/src/root_view.rs:1105-1160`（`QUAKE_STATE` + 已存在 `window_id` 即 toggle）；`add_window<T: View + TypedActionView>`（`cuteui_core/src/core/app.rs:2238`）允许轻量 `IslandView` 作根视图，无需完整 `Workspace`
- 特性开关：`FeatureFlag::SessionIsland`

### T3.4 明确不做（第二期）
- 岛点击跳转到指定页签：需要新增跨窗聚焦 action（`view.rs:4482 activate_tab` 私有、`set_active_tab` 仅同窗语义）

---

## 通用验收（每个 P 都要过）

1. **mac 真编译 + 真运行**：不能只 `cargo check`（本仓 mac 走自研 AppKit+wgpu、winit 仅非 mac，裸 check 会假通过 —— 项目记忆条目）
2. **真 feature**：开/关 `FeatureFlag` 各跑一遍
3. **真采样**：页签状态族在 10+ agent 并发场景下主线程耗时采样（对照 `tab.rs:136-147` 历史事故）
4. **兼容性回归用例**：claude / qoder / codex / hosted 会话 / 云任务 各一条，断言"能力缺失时不显示该状态"
5. **分支（用户当轮指令覆盖本项原写法）**：本需求**直接在 `master` 上改动**，不建 feature 分支（原文要求 `git checkout -b feature/20261113_tab_agent_status_island`，用户明确纠正后作废）。若将来换分支，必须走 `cwork-common/git-guard.md`：分支名 `{type}/{YYYYMMDD}_{desc}`、upstream 只能是 `origin/<同名分支>`、禁止裸 push/pull。
6. implement 过程中不提交，最终由 `cwork-commit` 统一提交（两行格式：`#OMJF-00000` + `【页签agent状态与会话名】<fix> ...`）

## 工作量估算

| 阶段 | 内容 | 估算 |
|---|---|---|
| P0 | registry + capability + resolver 抽取 | 1.5 天 |
| P1 | 页签状态族 + 死代码清理 + Done 门闩 + 开关 | 1.5 天 |
| P2 | 即时触发 + 总结器解耦（+ 可选 codex 布局） | 1 天（+1~2 天） |
| P3a | 应用内岛 + Continuous 跑马灯 | 1.5 天 |
| P3b | 真物理岛基建 7 项 + 降级链 | 1~2 周（需带 notch 真机） |

建议落地顺序：**P0 → P1 →（P2 ∥ P3a）→ P3b**。P0+P1 完成即可解决你当前最痛的"圆圈没了/看不出在跑"，且不需要任何平台改动。
