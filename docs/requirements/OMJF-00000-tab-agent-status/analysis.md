# OMJF-00000 分析：页签 agent 状态可视化 + 会话名 + 灵动岛

- requirement_id: `OMJF-00000`（从近期 commit `#OMJF-00000` 自查推断，未走云效校验——本机无 AK/SK 配置则跳过 cwork-requirement 核对）
- requirement_key: `OMJF-00000-tab-agent-status`
- 主工程: `/Users/caomunian/Study/cute`（单仓多 crate：`app` 业务层 + `crates/cuteui_core`/`crates/cuteui` 平台与元素层）
- multi_service_mode: false（跨服务契约不涉及；`cuteui`/`cuteui_core` 是本仓内部分层，改动计入同一份文档）
- 日期: 2026-11-13

## 1. 需求（用户原话拆解）

| # | 需求 | 性质 |
|---|---|---|
| R1 | 页签上能看出"里面执行了 agent"，并把 **等待确认 / 正在执行 / 执行完成** 展示出来；**以前在跑的圆圈没了，要恢复**；完成加 ✅；等待确认也加一个，**风格必须和以前打转的那个一致** | **回归修复** + 表现层设计 |
| R2 | 页签名称 = **会话名称**；会话名怎么取、怎么总结；**agent 第一次对话触发标题总结并更新页签名** | 增量接线 + 兼容性 |
| R3 | 正在会话的能不能上 **mac 顶部灵动岛**，**滚动播报**各会话状态 | 新子系统 |
| R4 | 兼容约束：**"触发事件要注意不同的模型和不同的 agent 都能兼容吗"** | 硬约束，贯穿 R1-R3 |
| R5 | 排期约束：**"岛的后做，分步骤，不过能一起设计一起做就一起"** | 架构约束：一个地基 + 分阶段 |

## 2. 根因（R1 是回归，不是功能缺失）

`248bc0768` 重写了 `Indicator::AgentActive` 渲染分支，把状态来源从**正确的** `CLIAgentSessionsModel` 换成了**错误的** `BlocklistAIHistoryModel`：

| | 改前 | 改后（现状 HEAD） |
|---|---|---|
| 取数 | `compute_agent_activity()` `app/src/tab.rs:1407` → `CLIAgentSessionsModel::session(terminal_view_id)`，两条路径都覆盖（插件事件 + 命令探测的输出高度启发式） | `get_agent_tab_status()` `app/src/tab.rs:1439` → `BlocklistAIHistoryModel::active_conversation(terminal_view_id)` |
| 点环 | 非活跃页签**无条件**画 `RollingDotsElement`，`is_active` 决定是否转 | 仅 `status == Working` 才画 |
| 结果 | 终端里手敲 `claude`/`qoder` 有圆圈 | 这类外部 CLI agent 在 `BlocklistAIHistoryModel` 中**无托管会话** → 恒 `AgentTabStatus::Idle` → **点环整块消失** |

连带结论（同一提交引入、至今未接上）：

1. `AgentTabStatus::emoji()` `app/src/tab.rs:87-96` **全仓零调用点**（`grep -rn "\.emoji()" app/src crates/` 无命中）→ `⚙️` 从未被渲染过。用户记忆中的"转圈"不是齿轮，是 8 点圆环。
2. 新增的 `Waiting/Done/Blocked/Failed` 四个 emoji 分支 `app/src/tab.rs:1600-1633` 对 CLI agent 是**死分支**（`get_agent_tab_status()` 到不了这些值）。
3. 齿轮 `CuteIcon::Gear` 在本工程已被**"设置"语义占用**：`app/src/workspace/view/vertical_tabs.rs:3143`（`TypedPane::Settings`）、`:4604`；同 commit 的 "⚙ 就地设置条" 亦为齿轮。→ 页签"运行中"禁止用 ⚙，语义撞车。

## 3. 兼容矩阵（R4，实测取证，非推测）

### 3.1 事件侧能力（`app/src/terminal/cli_agent_sessions/listener/mod.rs:58` `create_handler` / `:153` `supports_rich_status`）

| agent | handler | 运行中 | 等待确认 | 完成 |
|---|---|---|---|---|
| Claude / OpenCode / Gemini / Qoder / Trae / Auggie / Pi | `DefaultSessionListener`，rich=true | ✅ | ✅ `PermissionRequest`/`QuestionAsked`→Blocked | ✅ `Stop` |
| **Codex** | `CodexSessionHandler`，rich=**false** | ⚠️ 仅启发式 | ❌ **永不可得**：OSC-9 文本无法区分类型，全部映射成 `Stop`（`:103-107` 注释原文） | ✅ |
| **Amp/Droid/Copilot/CursorCli/Goose/Vibe/Hermes/Unknown** | **None** | ⚠️ 仅输出高度启发式 | ❌ | ❌ |

FSM 真相源：`app/src/terminal/cli_agent_sessions/mod.rs:170-243` `CLIAgentSession::apply_event`
`PromptSubmit→InProgress`、`PermissionRequest|QuestionAsked→Blocked`、`PermissionReplied|ToolComplete→InProgress`、`Stop→Success`、`IdlePrompt→no-op`。

### 3.2 标题侧能力（`app/src/ai/blocklist/external_agent_scanner.rs:840 scan_source` 只认一套布局 `~/.<agent>/projects/<编码目录>/*.jsonl`，无按 agent 分支）

本机实测：

| agent | 实测结果 | 会话名可用性 |
|---|---|---|
| claude | `~/.claude/projects/` 43 个目录 | ✅ |
| qoder | `~/.qoder/projects/` 13 个目录 | ✅ |
| **codex** | `~/.codex/` 存在，内容是 `logs_2.sqlite / goals_1.sqlite / memories_1.sqlite`，**没有 `projects/`** | ❌ **恒空**（`read_dir` 直接失败并 `return`） |
| gemini / amp / opencode / openbot | 本机对应目录不存在 | `[待验证]` |

### 3.3 总结器侧（`external_agent_scanner.rs:1329-1345`）

- 提示词：`用不超过12个汉字总结下面这段会话主题，只输出标题本身，不要引号、不要标点、不要解释`，素材截断 200 字（`:1300`）。同款第二处：`app/src/ai/blocklist/history_model.rs:2546`（关页签归档时 `set_locked_title`）。
- **硬编码 `std::process::Command::new("claude")`**（`:1342`）→ 未装 claude / 未登录 / `FeatureFlag::FreeUserNoAi` / BYO 场景 **永久 fail-open 成"原文截断标题"**；且对 codex/gemini 会话也拉起 claude 进程（跨模型成本 + 内容外发）。
- 已有的保护闸值得沿用：`ClaudeSummaryPermit` 非阻塞信号量（`MAX_CONCURRENT_CLAUDE_SUMMARIES=2`）、`CLAUDE_SUMMARY_TIMEOUT=30s` 超时杀进程、`MAX_SUMMARY_PER_ROUND=20`、`STALE_SESSION_AGE=7d`。注释 `:76-79` 记录过"队列无限膨胀 → 后台持续 spawn claude → 运行一段时间后被拖死"的历史事故。

### 3.4 设计结论（由 R4 强制导出）

必须在**地基**里显式建模 agent 能力位标 `AgentCapability { rich_status, has_handler, hosted }`，页签 / 岛 / 通知一律**按能力降级显示，绝不猜测**。否则：codex 页签会出现一个永远不会变成"等待确认"的假 slot；岛会把 amp/copilot 报成"在跑"。

## 4. 存量工程三查（强制）

### 查 1 技术栈与既有约定
- Rust workspace（`Cargo.toml`，`edition=2021`），业务在 `app`，UI 元素在 `crates/cuteui_core/src/elements/`，mac 平台层在 `crates/cuteui/src/platform/mac/`。
- 自研 GPUI-like 框架：`Element` trait（`layout/paint`）+ `View`/`Model` + `ViewHandle`/`ModelHandle`；**无局部重绘**，每次 `repaint_after` 触发整窗 layout+paint（`app/src/tab.rs:136-147` 记录了实测主线程 100% 耗在 `build_scene` 的血案，并据此定下分级降频）。
- mac 渲染路径：自研 AppKit + wgpu，**winit 仅非 mac**（项目记忆）。裸 `cargo check` 会假通过 → 验收必须实际编译运行 mac 路径。
- 单例状态范式：`SingletonEntity` + `ctx.add_singleton_model(...)`（`app/src/lib.rs:1272` `CLIAgentSessionsModel`、`:1276` `BlocklistAIHistoryModel`）。跨窗口读法先例：`app/src/workspace/cross_window_tab_drag.rs:742` `ctx.windows().find_model::<Workspace>()`。
- 特性开关范式：`crates/cute_features/src/lib.rs` enum `FeatureFlag`（`:660` `VerticalTabs`、`:719` `VerticalTabsSummaryMode`），`FeatureFlag::X.is_enabled()`。

### 查 2 参照物（同类既有实现 ≥2）
| 要做的东西 | 参照物 | 沿用约定 |
|---|---|---|
| 页签状态渲染 slot | `app/src/tab.rs:1477 render_indicator`、`:988-1009` 指示器优先级链、`:1699 render_tab_container_internal` | 14px `TAB_INDICATOR_HEIGHT`；agent 分支**刻意排在 `show_indicators` 开关之前**（`:987` 注释） |
| 旋转点环 | `app/src/tab.rs:155-266 RollingDotsElement`（8 点/0.5px 点半径/3.5px 环半径/总 8px，彗尾衰减 `:223-234`） | 直接复用，不新增几何 |
| 状态→图标色板 | `app/src/ai/agent/conversation.rs:4184 status_icon_and_color`；`app/src/ai/conversation_status_ui.rs:32 render_status_element` | `InProgress→ClockLoader/magenta`、`Success→Check/green`、`Error→Triangle/red`、`Blocked→StopFilled/yellow` |
| CLI agent 状态解析 | `app/src/workspace/view/vertical_tabs.rs:921 summary_conversation_status_for_terminal`（先 `CLIAgentSessionsModel` 再回落 `selected_conversation_status_for_display`）、`agent_icon.rs:36 terminal_view_agent_icon_variant` 的 waterfall | **这是已存在的正确 resolver，抽公共而非再造** |
| 全 app 单例广播 | `app/src/workspace/toast_stack.rs:10 ToastStack`（`lib.rs:1309` 注册） | 跨窗口总线范式 |
| 跑马灯 | `crates/cuteui_core/src/elements/marquee_text.rs:88 MarqueeTextElement`（已被页签标题使用：`tab.rs:343/1298`、`vertical_tabs.rs:4042`） | 动画门 `:245` 现为 `hovered && overflows` |
| 自续帧动画 | `crates/cuteui_core/src/elements/shimmering_text.rs:246/:274` | 帧内 `repaint_after` 持续循环范式 |
| 未读/看过即消 | `app/src/ai/agent_management/notifications/item.rs:211 has_unread_for_terminal_view`（`read_at: Option<DateTime<Utc>>`） | 复用作 Done 熄灭门闩 |
| 额外浮层窗口 | `app/src/root_view.rs:1105-1160 toggle_quake_mode_window` + `WindowStyle::Pin` + 单实例 `QUAKE_STATE` OnceLock/Mutex 簿记 | 岛第二期沿用此范式 |
| 页签改名（程序化） | `app/src/workspace/view.rs:1520 finish_tab_rename`、`:4775 set_active_tab_name` | `terminal_view.model.lock().set_custom_title(...)` + `update_pane_configuration(ctx)` |

### 查 3 可复用清单（命中即复用，禁止再造）
- 状态真相：`CLIAgentSessionsModel`（`cli_agent_sessions/mod.rs:263` `StatusChanged`）、`BlocklistAIHistoryModel`（`history_model.rs:860` 发 `UpdatedConversationStatus`）、`AgentConversationsModel`（`:550/:1370` `ConversationUpdated`）
- 状态归一：`ConversationStatus`（canonical）、`CLIAgentSessionStatus::to_conversation_status()`（`mod.rs:25`）、`AgentRunDisplayStatus::from_task/to_conversation_status`
- 图标/元素：`RollingDotsElement`、`render_icon_with_status_dimmed`（`icon_with_status.rs:199`）、`render_status_element`、`MarqueeTextElement`、`Icon::Check/Triangle/StopFilled/ClockLoader`
- 页签标题链：`app/src/terminal/view/tab_metadata.rs:10 preferred_tab_title`（6 级优先级，会话名在第 3 级）
- 标题总结：`external_agent_scanner.rs:1329 summarize_title_via_claude`、`:269 request_title_summary`、`:214 session_title_by_id`
- 全彩品牌 logo：`icon_with_status.rs:398 render_full_color_cli_agent_icon`（`bundled/svg/claude.svg\|qoder.svg\|trae.svg`）
- 页签空档容器：`app/src/workspace/view.rs:18248-18291 tab_bar_group_header`（空 tab 分支：左侧 3 个固定 30px traffic-light 槽 + 右侧 `Spacer`，是现成可复用空隙，宽度与 notch 实测吻合）

## 5. 决策（用户已拍板）

| 决策 | 结论 | 依据 |
|---|---|---|
| 运行中是否用 ⚙ | **否**。用户记忆里的转圈是 8 点圆环；⚙ 已被"设置"占用 | 本文件 §2.1/§2.3 |
| `Waiting`（等待确认）视觉 | **A：同一点环冻结 + 3 亮 5 暗 + amber**（用户选 A） | 唯一同时满足"风格与旧圆圈一致"且**不吃重绘预算**的选项 |
| emoji `⏳/✅/❌/🚫` | **废弃**（含 `emoji()` 死函数） | emoji 不吃 `with_color`、跨字库漂移、且会顶掉品牌 logo 身份 |
| 排期 | **一个地基 + P1/P2/P3 分步骤，岛后置**（用户 R5） | 地基 resolver 同时服务三块 |
| 状态真相源 | 收敛为单一 `SessionStatusRegistry`，页签/垂直页签/岛/通知只读它 | 防止"页签说在跑、岛说已完成" |

## 6. 风险与约束

| 风险 | 说明 | 处置 |
|---|---|---|
| **重绘成本** | cuteui 无局部重绘；多页签动画 × 高帧率曾把主线程打满（`tab.rs:136-147` 实测记录） | 保持既有分级降频：窗口失焦全停 / 非活跃页签 500ms / 活跃页签不画环；`Waiting` 设计为**静态** |
| **假状态** | codex 无 rich status、amp 等无 handler | `AgentCapability` 位标驱动，能力缺失就不显示该态 |
| **claude 进程堆积** | 历史事故：队列膨胀拖死后台 | 沿用信号量 + 超时 + 每轮上限；新增后端探测不得绕过这三道闸 |
| **codex 会话名恒空** | §3.2 实测 | 列为 P2 可选子项，需用户确认是否本期做新布局解析 |
| **mac 双渲染路径** | mac 走自研 AppKit+wgpu，winit 仅非 mac；裸 `check` 会假通过（项目记忆） | 验收必须 mac 真编译 + 真运行 + 真采样，禁止只 `cargo check` |
| **岛基建缺口** | 全仓无 notch/island/NSStatusItem/borderless/ignoresMouseEvents；pin 窗有 480×192 硬下限（`objc/window.m:304-309`）；`NSFloatingWindowLevel` 按设计在菜单栏之下（`:670-671`）；`minSize` 之外还需 `constrainFrameRect:toScreen:` 豁免（`:397`，可套 `:333` 现成范式） | P3 后置；先做应用内 A 形态验证视觉与数据 |
| **分支保护** | 当前在 `master` | 实现前开 `feature/20261113_tab_agent_status_island`，禁止直接改/推 master |

## 7. 范围裁剪（YAGNI）

- 不做：岛点击跳转到指定页签（需新增跨窗激活 `WorkspaceAction`，`view.rs:4482 activate_tab` 为私有）→ P3 第二期。
- 不做：为 amp/copilot/goose 等新增 OSC 事件插件 → 只保证**不显示假状态**。
- 不做：新建 tab 状态持久化表；`TabData` 不加 status 字段（状态一律来自 registry，按 `terminal_view_id` 索引）。
- 不做：`⏳` 等 emoji 的兼容保留；直接替换。
- 待定：codex 会话目录新布局解析（P2 可选）。
