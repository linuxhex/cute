# OMJF-00000 改动简述

## 本轮（P1 页签 agent 状态 + 地基 resolver）

### 新增
- `app/src/ai/agent_status.rs`：会话状态**单一取数源**
  - `AgentCapability { rich_status, has_handler, hosted, command_detected }` + `can_show_waiting/done/failed` 能力闸
  - `TabAgentStatus { Working{spinning}, Waiting, Done, Failed, Idle }`
  - `resolve_tab_status(pane_group, agent_activity, app)`：横排/竖排/岛共用；**聚合页签内全部 terminal pane**（修 reviewer 缺陷 4 多 pane 错配）
  - `AgentTabLatchModel`（singleton）：✅「看过即消」自建门闩，订阅 `CLIAgentSessionsModel` + `BlocklistAIHistoryModel` 两条既有事件流；**不复用通知未读位**（修 reviewer 缺陷 3+4：聚焦时 `Success` 通知被 `should_trigger_notification` 抑制 → 旧方案下 ✅ 几乎永不出现）
  - waterfall 从 `vertical_tabs.rs:921 summary_conversation_status_for_terminal` 搬移（消灭双实现漂移）

### 修改
- `app/src/tab.rs`
  - **`RollingDotsElement` 真正会转了**：新增 `RollingDotsStateHandle`（跨帧时间基准，仿 `MarqueeTextStateHandle`）。旧实现每帧 `new` 时 `Instant::now()` → 从不旋转（reviewer 缺陷 3/26 核实，回归前后都不转，"恢复转圈"此前是伪目标）
  - `RollingDotsMode::{Spinning, Frozen{tint}}`：运行中旋转、等待确认**冻结 3 亮 5 暗琥珀色**（用户选定 A 方案，零重绘）
  - `TabData` 加 `rolling_dots_state` 字段
  - `Indicator::AgentActive` arm 改走 `resolve_tab_status`；新增 `agent_identity_icon`（扫全部 pane）、`compose_indicator_prefix`
  - **删除** `get_agent_tab_status`（错误的 `BlocklistAIHistoryModel` 取数根因）、`AgentTabStatus` 枚举 + `emoji()` 死代码、`⏳/✅/🚫/❌` emoji arm；Done/Failed 复用正典 `render_status_element`
  - Waiting 只画 8px 环不叠图标（修 reviewer 缺陷 17 激活页签宽度裁切）
- `app/src/workspace/view.rs`：页签聚焦时 `AgentTabLatchModel::clear`（与通知 mark-read 同处，view.rs:4642）
- `app/src/lib.rs`：注册 `AgentTabLatchModel` 单例
- `app/src/ai/mod.rs`：声明 `agent_status` 模块

### 采纳的审查结论（独立对抗审查 29 条中，影响 P1 的）
- 缺陷 3/26：spinner 保留时间基准（已修）
- 缺陷 4：多 pane 聚合（已修）
- 缺陷 5/18：`has_handler` 用公开的 `is_agent_supported`、`rich_status` 用 `agent_supports_rich_status`，codex `has_handler=true/rich=false` → 可显示完成、**不**显示等待（已修，单测覆盖）
- 缺陷 3/4/11：Done latch 自建（已修）
- 缺陷 17：Waiting 只画环（已修）
- 缺陷 20：emoji arm 对托管会话非死代码 → 用 `render_status_element` 替换而非删除（已修）
- 缺陷 2 关于「registry 过度工程」：**采纳**——P0 不做常驻状态存储，只保留纯函数 resolver + 极小 latch；完整 registry 推迟到 P3

### 验证
- `cargo check -p cute --lib`：**0 error**，改动文件 **0 warning**（其余 warning 为既有、不在改动文件）
- `cargo test -p cute --lib agent_status::`：**3 passed**（优先级 Blocked 最高；命令探测不可显示 done/waiting；codex 可 done 不可 waiting）
- ⚠️ **运行时视觉验证仍待做**：需实际启动 mac 版，跑 `claude`/`qoder`/`codex` 各一个，确认旋转/冻结/✅ 表现与降噪符合预期（本轮只做了静态编译与逻辑单测，未跑起来——遵守"假设必须实测"，此项显式标注未完成）

## P2 会话名 = 页签名（第一版，后被本轮续修推翻链路）

> ⚠️ 本节记的两条改动本身成立，但**当时被判成「P2 完成」是伪完成**：端到端核对
> 发现总结链路有三个断点，实际效果仍是页签显示 60 字原文。修复见下面
> 「本轮续（阶段 6 端到端检查发现的断点）」。

- `app/src/lib.rs`：`on_first_frame_drawn` 里 `global_cache().ensure_scan_started()` —— **修 reviewer 缺陷 12**：扫描器（含 FS watcher、即时总结、重捞线程）此前只在「新建会话侧栏」悬停时才启动，冷启动后第 3 优先级会话名恒空、且首条对话的即时总结根本没线程在跑。首帧后拉一次即可，之后 watcher 增量跟进。
- `app/src/terminal/view/tab_metadata.rs`：`preferred_tab_title` **调换优先级** —— `session_title_by_id`(AI 总结短名) 提到 `display_title()`(原始 prompt) **之前**。原顺序下总结出的会话名永远压不过用户那句原始长 prompt，页签显示的还是截断原文，达不到「页签名 = 会话名」。现：总结名 > 原始 prompt > 启动命令解析 > 目录名 > shell 标题。
- **刻意不把触发放进渲染路径**（修 reviewer 缺陷 14）：`request_title_summary` 全表扫 ~4400 会话 + `thread::spawn`，每帧每页签 2 个 layout 变体调用会拖死 app。首条对话总结由 FS watcher（随 bootstrap 起来）触发，非渲染路径。
- 总结回写后的页签刷新：运行中页签 2fps 重绘（点环 `repaint_after(500ms)`），总结在提交后数秒内完成时页签仍在活动态，故自然刷出（reviewer 缺陷 15 的"静默会话不即时刷"为边缘场景，未额外加总线）。

### P2 验证
- `cargo check -p cute --lib`：**0 error**
- ⚠️ 运行时验证待做：冷启动跑 `claude` 发一条 → 确认页签在数秒内从原始 prompt 变 ≤12 字总结名

## P3a 应用内岛条（第一版＝轮播，已被本轮续推翻）

> ⚠️ 本节描述的「2.5s 轮播 + `IslandClockModel` 自续重绘」**跑不起来**：本框架
> `repaint_after` 只重绘、不重新 render，轮播下标只能在 render 期读状态算出，
> 于是必然卡在第 1 条。第一版的"完成"同样是伪完成。现状见「本轮续」的 P3a 段。

- 新增 `app/src/ai/agent_island.rs`：顶部会话状态**轮播条**
  - `collect_island_items(tabs, app)`：读本窗口全部页签，经**同一** `resolve_tab_status` 单一取数源收集非 Idle 会话，按「待确认 > 失败 > 运行中 > 完成」排序（P3b 物理岛直接复用此函数，只换渲染宿主）
  - `render_island_strip`：无活动会话返回 `None`（整条不占高，正常用无感）；多条按 2.5s 轮播，显示「n/total · 会话名 · 状态」
  - `IslandClockModel`（singleton）跨帧保留轮播时钟；`IslandClockElement` 零尺寸自续重绘，**仅 app 聚焦时**按 4fps 排程（守重绘纪律）
- `app/src/lib.rs`：注册 `IslandClockModel`
- `app/src/workspace/view.rs:21866` 非 wasm 分支 `outer_column` 页签栏**上方**挂载岛条（审查纠正的真实锚点，非此前虚构的 `tab_bar_group_header`）
- **刻意不改** 共用 `marquee_text.rs`（页签标题在用，改它有回归风险）；故 P3a 是「轮播」而非横向滚字，与"滚动播报各会话状态"的语义一致（逐条播报）。横向连续滚字属 P3b。
- 验证：`cargo check` 0 error；`cargo build`（真链接）结果见下；⚠️ 运行时观感待验

## P1.6 竖排页签去重（本轮）

- `app/src/ai/agent_status.rs`：新增 `pub fn conversation_status_for_terminal_view`，waterfall 与竖排原实现**逐字等价**
- `app/src/workspace/view/vertical_tabs.rs:921`：`summary_conversation_status_for_terminal` 改为委托该函数，删除重复实现 → 消除横竖双份漂移（本次回归的病根）
- **零行为变更**：等价实现，命令探测/无 handler 者在竖排仍返回 None（规避 reviewer 缺陷 18 的"凭空多指示器"）；`render_session_status_indicator`(:2893) 未动

## 本轮续（阶段 6：编译 + 端到端检查发现的断点与修复）

### 端到端核对结论：P2/P3a 此前都是伪完成
逐跳核对「用户发一条消息 → 页签显示 ≤12 字会话名」，抓到 4 个断点（全部实测取证，不靠推断）：

| # | 断点 | 证据 |
|---|------|------|
| 1 | 正常会话**永不进总结队列**：`title_needs_summary` 只在「head 里没有 user 消息」的兜底分支置位 | 实测最新 `~/.claude/projects/*.jsonl` 第 4 行就是 user 消息 → head 分支命中 → needs_summary 恒 false |
| 2 | 总结只写 `by_dir`，**从不写页签读的索引**：`session_title_by_id` 仅在全量扫描结束时整表重建，而冷启动后只跑一次 | `tab_metadata.rs` 只查索引；三处总结回写无一处 touch 索引 |
| 3 | watcher 下次写盘用**原文冲掉**已总结短标题（扫描线程那套合并保留逻辑 watcher 没有） | 读 `start_file_watcher` 的缓存写回分支，无条件 `session.title = 新解析标题` |
| 4 | P3a 轮播**结构上不可能工作**：`repaint_after` 不触发 render，轮播下标无处推进 | `crates/cuteui_core/src/presenter.rs`：`layout()` 在无 dirty view 时直接 return；`render_view` 只在 `invalidate()` 调用；`impl PaintContext` 只有 `repaint_after/repaint_at/repaint_after_load/dispatch_event_on_view`，无 notify |

### 修复（P2：只给活跃会话总结，用户选定方案）
- `external_agent_scanner.rs`：`ExternalAgentSession` 新增 `title_is_summary` / `title_summary_attempted` 两个标记，把「已总结」与「原文截断且从未总结」区分开（此前两者都是 `needs_summary==false`，断点 1 的根因）。
- 总结触发点**只放文件 watcher**（会话真在被写入＝活跃会话）：`should_summarize_now()` 判据＝未总结过 && 未尝试过 && 标题不是 session_id 兜底 && 原文 >8 字 && 不是总结自生产内容。全量扫描不触发，避免把本机 1506 个 7 天内历史会话灌进队列（当年「进程堆积拖垮系统」的形状）。
- 索引同步收敛到**唯一单点** `ExternalAgentCache::set_title_index_entry`（写）+ `apply_summarized_title`（总结结果同时落 `by_dir` 与索引，修断点 2）；删除两个全仓零调用、只会误导后续维护者的死方法 `update_title_index_entry` / `rebuild_title_index`。
- watcher 主块改为「读旧状态 → 已总结则保留总结名」（修断点 3）；尾部重捞块同样只处理未总结会话，并把 110 行手写 `try_lock` 循环收敛为复用 `summarize_pending_titles`。
- 全量扫描合并保留已总结标题（`preserved` 同时记 `is_summary`/`attempted`），且保留原有 `title_retry_count = 0` 复位（编辑过程中一度误删，已补回）。

### 修复（P3a：降级为单条播报 + 计数，用户选定方案）
- `agent_island.rs` 229 → 130 行：删除 `IslandClockModel`/`IslandClockElement`/`ITEM_DWELL_MS`/`ISLAND_REPAINT_INTERVAL_MS` 与一切自续重绘；渲染改为「最高优先级 1 条 + `+N` 计数」，内容随 agent 状态事件自然刷新（`Workspace` 早已订阅 `CLIAgentSessionsModel`），**零额外重绘**，符合项目重绘纪律（多页签动画 × 高帧率曾把主线程打满）。
- `lib.rs`：取消注册 `IslandClockModel`。
- `collect_island_items` 与排序键不变 → P3b 物理岛仍只换渲染宿主、不重写取数。
- 头注释写明「为什么不轮播」的框架事实（presenter.rs 三处证据），避免后人再走一遍。

### T2.2 总结器多后端解耦
- 新增 `app/src/ai/agent_title_summarizer.rs`：提示词、后端探测、并发闸、超时、输出解析**一处收口**；`summarize_blocking`（std 线程，扫描器用）与 `summarize`（tokio，归档标题用）两个出口共用同一道 permit（合计 ≤2 进程，此前两条路径各跑各的，最坏 4 个）。
- 后端按 claude → qoder 探测，argv 形态**均本机实测**：`claude -p "<prompt>" --output-format text`、`qoder -p "<prompt>" --output-format text`（后者实测 stdout 就是 `修复Safari登录误报密码错误`）。gemini/codex 本机未安装、形态未验证 → **不脑补接入**。全不可用返回 `None`/`Err`，调用方 fail-open 保留截断标题。
- 复用现成 `crate::util::path::resolve_executable` 做 PATH 查表（含 Windows 扩展名处理），结果 `OnceLock` 缓存；只把「可用性怎么判」按 target 分开（wasm 侧 `backend_available` 恒 false = 无后端、整体降级，同时避免 wasm 下 variant 永不构造的 dead_code 触发 CI `-D warnings`）。
- 调用点替换：`external_agent_scanner.rs::summarize_title_via_claude`（含 `ClaudeSummaryPermit`/`CLAUDE_SUMMARY_SEMAPHORE`/两个超时常量）与 `history_model.rs::summarize_conversation_title_via_claude`（含随之无用的 `AsyncCommand` import）**全部删除**，改调新模块；提示词逐字未变（历史总结会话的哨兵识别才不会失效）。
- **哨兵自我识别**（本轮新发现的高危风险）：`-p` 调用自己也落会话文件 —— 实测 `~/.claude/projects` 里 **2950 个**文件含该提示词原文，刚才那次 `qoder -p` 也确实在 `~/.qoder/projects/-private-tmp/<uuid>.jsonl` 落了盘，其首条用户消息以提示词开头。若不识别，「活跃会话即总结」= 总结 → 落盘 → 再总结 的链式繁殖（每代新 session_id，`attempted` 标记挡不住）。做法：提示词开头 18 字即哨兵 `SUMMARY_SENTINEL`，`is_summary_generated_text()` 在 `should_summarize_now`（省掉无谓线程）与**唯一入口** `summarize_pending_titles`（覆盖 watcher 主块 / watcher 尾部重捞 / 延迟重捞线程三条路径）两处排除。
- 顺带删除 `ExternalAgentCache::request_title_summary`：全仓零调用方（只有 `lib.rs` 一处注释提到它），且它是「渲染路径触发总结」那套被 reviewer 缺陷 14 否决的设计残留——留着既报 dead_code 警告，又给后人一条绕过 `should_summarize_now` 判据的暗路。
- plan 里设想的第三级兜底「内置 AI 通道」本次**不做**（需 `harness_availability` + 鉴权 + 网络往返，且两个调用点一个阻塞线程一个 tokio 任务，成本远超本次范围），已如实记在模块头注释。

### T2.3 codex 标题：只做兜底 + 回归测试
- 现状核实：本机 `~/.codex` 下**没有** `projects/` 目录（只有 `logs_2.sqlite`/`memories_1.sqlite`/`goals_1.sqlite` 等），扫描器的数据源约定是 `~/.<agent>/projects`，因此 codex 恒无会话数据 → 页签自然回落到「启动命令解析 → 目录名 → shell 标题」。不改扫描器、不猜 sqlite 语义。
- 回归测试 `agent_without_scan_source_yields_no_tab_title`（`external_agent_scanner.rs` tests）钉住两件事：① 无数据源时不得凭空造出标题（`session_title_by_id` → `None`、`sessions_for_directory` → 空）；② 空标题绝不被索引放出去（写端 `remove`、读端 `filter`），避免渲染出空白页签。

## 阶段 6：编译/构建检查 + 端到端检查

### 构建（mac 真链接，非裸 check）
- `cargo build -p cute` → **exit 0**，`error` **0** 条，`Finished dev profile in 33.75s`（增量）。
- 改动文件告警：仅 `external_agent_scanner.rs:130/171/243` 三条 `unused_mut`，已核实**在 HEAD 上就存在**（`git show HEAD:…` 同一行同样写法），非本次引入；新模块 `agent_title_summarizer.rs`、`agent_island.rs`、`agent_status.rs`、`history_model.rs` **0 告警**。
- 本轮清掉的告警：`request_title_summary` 的 `dead_code`（lib 告警数 12 → 11）。

### 单元测试（仅本次用户点名的 T2.3 回归 + 新模块自证）
`cargo test -p cute --lib -- external_agent_scanner::tests agent_title_summarizer::tests agent_status::tests`
→ **9 个用例：8 passed / 1 failed**
- 新通过：`agent_without_scan_source_yields_no_tab_title`（T2.3 兜底回归）、`summary_prompt_is_recognisable_as_self_generated`（哨兵能认出自生产会话，含 60 字截断后仍可识别）、`title_parsed_from_first_non_empty_line_and_clipped`、`prompt_clips_source_to_the_same_limit_as_before`（素材长度与旧实现一致）、既有 3 条能力闸/优先级 + 2 条 scanner 用例。
- 唯一失败 `test_truncate_title` 的**中文断言与实现差 1 字符**：实现 `take(max_len-1)+"..."`（10 → 9 字 + 省略号），测试期望 10 字 + 省略号。`git show HEAD` 核实**实现与测试在 HEAD 上逐字相同** → 本特性之前就红的既有失败，且同组英文用例（`max_len=15` → `hello world th...`）证明实现才是既定约定。按技能铁律 P011 不改测试、不回退实现，仅记录并上报。

### 端到端链路核对（逐跳，全部有本机证据）
```
用户在终端跑 claude/qoder 并发第一条
 → 插件上报 CLIAgentSession（session_id 与 JSONL 文件名同 uuid）
 → ~/.<agent>/projects/<dir>/<uuid>.jsonl 落盘
 → FS watcher（200ms 防抖）parse_file → 原标题=首条 user 消息截断（≤60 字）
 → should_summarize_now：未总结 && 未尝试 && 非兜底名 && >8 字 && 非自生产内容
 → 先置 attempted 入缓存 + set_title_index_entry 同步索引（页签此刻先拿到原文截断名，不空窗）
 → 子线程 summarize_pending_titles：唯一入口再过一道哨兵 → permit(≤2) → 30s 超时
 → apply_summarized_title：by_dir + 索引同时写，is_summary=true
 → 后续写盘 watcher 见到 is_summary 就保留总结名，不再被原文冲掉
 → preferred_tab_title 第 1 优先级 session_title_by_id 命中 ≤12 字总结名
 → 全量扫描合并时 preserved 带 is_summary/attempted 一起恢复，总结成果不被扫掉
```
反证（若按第一版实现）：第 5 跳的判据恒 false、第 7 跳不写索引、第 9 跳被第 8 跳冲掉 —— 三处任意一处都足以让页签停在 60 字原文，正是上一轮"看起来完成"的实际效果。

### 尚未验证 / 无法在本会话验证
- 运行时观感（点环旋转、✅ 看过即消、岛条单条 + `+N`、浅色主题下白色点环对比度）：需用户自己启动 Cute 实例点验——本会话就跑在既有的 dev 实例里，自启第二个会互相干扰。
- 总结链路实测（发一条消息 → 数秒内页签变短名）：同上，属运行时验证项。
- wasm clippy（CI `-D warnings`）：本机未装 `wasm32-unknown-unknown` target，未跑。
- 全量 `cargo test -p cute --lib`：按 P011 不作为完成判据，只跑了上述三个模块的 9 个用例。

### 收尾决定
- 遗留未跟踪文件按用户指示**不动也不入库**：`app/src/workspace/view/right_panel.rs.bak`、`crates/cuteui_core/` 下 3 份 BATCHING/NOTIFICATION 分析 md、`docs/requirements/OMJF-00000-openbot-mainpage/workflow-state.json`。
- **分支**：我一度按 plan 验收项 5 建了 `feature/20261113_tab_agent_status_island`，**用户明确纠正「就在 master 直接改」**→ 已 `git switch master` 切回（同一 commit `9be6cf455`，8 改 + 3 新完整随工作区回落、无丢失），该分支上没有任何提交，故用安全变体 `git branch -d` 删除。教训：plan 写的约束与用户当轮指令冲突时以用户为准；动手改仓库状态（建分支等）前先确认。plan 验收项 5 已同步改写。

## 未做（后续阶段）
- **P3b 物理灵动岛**（用户已选择做，体量大、需单独排期）：~13 项平台基建，全仓现状为零 —— borderless 窗、`NSStatusWindowLevel`、`constrainFrameRect:` 豁免、notch 几何查询、鼠标穿透、accessory policy、minSize 豁免、降级链…；reviewer 缺陷 22：`MIN_WINDOW_SIZE` 是全窗生效而非仅 pin，岛豁免会波及所有窗口尺寸。取数已由 `collect_island_items` 备好，只差渲染宿主。横向连续滚字亦属此阶段。
- codex 会话名真正的数据源：需在有真实 codex 会话的机器上验证 `~/.codex/*.sqlite`（`threads` 表含 `title`/`first_user_message`）语义后再决定；reviewer 缺陷 23 提示另有现成解析器 `agent_sdk/driver/harness/codex_transcript.rs` 可复用，勿另起。
- 历史遗留的「总结自生产会话」污染（`~/.claude/projects` 里那 2950 个文件）本次只**止住新增**，不清理旧文件，也不在侧栏列表里过滤这类会话（它们本身是真实会话记录，过滤属于产品决策，需用户拍板）。
- wasm 目标 clippy 校验：CI 用 `cargo clippy --target wasm32-unknown-unknown -- -D warnings`，本机未装该 target，**未验证**；新模块已把 `backend_available` 与 `resolve_executable` import 按 `target_family = "wasm"` 分开。

lazy senior: 不写=否（回归必须修）；少写=P0 由"常驻 registry"降为"纯函数 + 极小 latch"；复用=`render_status_element`/`RollingDotsElement` 几何/`is_agent_supported`/`agent_supports_rich_status`/通知 mark-read 触发点/`MarqueeTextStateHandle` 范式。
