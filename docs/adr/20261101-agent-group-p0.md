# ADR 20261101 — Agent Group P0 边界拍板

- **状态**：Accepted
- **日期**：2026-11-01
- **工程 / 分支**：`panel` / `feature/20261101_agent_group_p0`
- **范围**：只定边界；本 ADR **不写业务实现**
- **现状偏差（须改）**：`agent_group_view` 无 `@` 现扇出全员；`AGENT_GROUP_BYPASS_PERMISSIONS=true`；`WORKSPACE_DIR` 写死；`run_agent_cli` 用 `.output()` 无 Child 可取消；无 per-member `session_id`/`--resume`

---

## 1. 推荐方案

### 执行层
- **真跑路径**：`GroupCliRunner` one-shot `claude -p`。
- **每成员**独立 `session_id`；同成员后续 turn 用 `--resume <session_id>`。
- 进程必须是可取消 **`Child`**（超时 / Cancel / 关页签 → kill 子树）；禁止再 `.output()` 裸挂。
- **`AgentGroupHarness`**：已 `#[deprecated]`，**P2 再议**，P0 **禁止**接 UI。
- **不接**完整 `AgentDriver` / 长驻 stdin harness。

### 工作树
- **P0/本轮**：仅 `WorktreeMode::Shared`（全体同 cwd）。
- **P1**：Shared 上补 **path lease**（同路径互斥写；读不锁）。
- **Isolated worktree**：明确不做。

### 消息路由
| 输入 | 行为 |
| --- | --- |
| 无 `@` | **只**打 coordinator |
| `@name` | 只打解析到的成员 |
| 显式 `@all` | 全员各一 turn |
| agent 回复里的 `@` | peer 连锁，`hop ≤ 2`；同轮 `spoken` 去重 |

- `AgentTask` / `TaskStatus` **与** `GroupMessage` 聊天流分离：任务走状态机 API；聊天不冒充任务完成。

### 权限
- `bypassPermissions`：**默认开**（群聊要真实落盘/跑技能；可用 `AGENT_GROUP_BYPASS_PERMISSIONS=0` 关掉）。
- `cwd` = **当前 workspace 根**（禁止写死本机路径）。
- **白名单** = 工程根及其子目录；越界拒写 / 拒执行。
- 配套：`AGENT_GROUP_MAX_INFLIGHT`、超时 kill、关页签杀子树、结构化日志（`member/cwd/bypass/exit/timed_out/...`）。

---

## 2. 不做清单（P0）

- 不接 `AgentGroupHarness` 到 View / Model。
- 不接完整 `AgentDriver`、不引入长驻多路 stdin 会话。
- 不做 `WorktreeMode::Isolated` / per-worker worktree。
- 不做「无 `@` → 全员回答」。
- 不做隐式广播（只有显式 `@all`）。
- 不做 peer `hop > 2`。
- 不做默认开启 bypass。
- 不做跨工程根 / `~` / `.ssh` / 密钥目录访问。
- 不把任务状态机事件塞进普通 Chat 气泡当唯一真相源。

---

## 3. P0 验收对照

| # | 验收项 | 可观测证据 |
| --- | --- | --- |
| E1 | 启动形为 `claude -p`；可选 `--resume` | 进程 argv / 日志 |
| E2 | 每成员持久 `session_id`；次轮带 resume | 成员态字段 + 日志 |
| E3 | 超时 / Cancel / 关页签杀 Child 子树 | 无残留 `claude` 进程 |
| E4 | 无 `@` 只触发 coordinator | 仅 1 个 Working→Waiting |
| E5 | `@all` 全员各一 turn | N 个成员各一条回复 |
| E6 | peer 连锁 `depth` 到 2 停止 | 第 3 跳不再 spawn |
| E7 | bypass 默认 true；关时日志 `bypass=false` | 配置 + 日志 |
| E8 | cwd = 当前 workspace | `current_dir` / 日志 cwd |
| E9 | 越出工程根的写/执行被拒 | 错误回执 / 拒绝日志 |
| E10 | `AgentGroupHarness` 无 UI 引用 | 编译期无新调用点 |
| E11 | 任务状态变更不依赖 Chat 解析 | `active_tasks` API 单测 |
| E12 | Shared only；无 Isolated 启动路径 | 枚举默认 Shared；无创建 isolated API |

---

## 4. 给 backend 的接口边界 — `GroupCliRunner`

取代散落的 `run_agent_cli`；View **只**依赖本边界，不直接 `Command`。

```text
GroupCliRunner
  spawn(req: SpawnRequest) -> Result<RunHandle, SpawnError>
  cancel(run_id)            -> Result<(), CancelError>   // kill 子树
  cancel_all_for_group(gid) -> Result<(), CancelError> // 关页签

SpawnRequest {
  group_id, member_id,
  prompt,
  cwd: PathBuf,                 // 当前 workspace
  session_id: Option<SessionId>, // None=新开并回写；Some=--resume
  bypass_permissions: bool,      // 默认 true；可用 env 关掉
  timeout: Duration,             // 默认 AGENT_GROUP_CLI_TIMEOUT_SECS
  path_whitelist: PathBuf,       // 工程根；子路径才合法
}

RunHandle { run_id, child_pid, session_id_rx }

RunnerEvent (回调/channel，结构化日志同源)
  Started { run_id, member_id, cwd, bypass, argv_summary }
  StdoutChunk / Finished { exit_code, stdout, stderr, duration_ms }
  TimedOut { .. }            // 必先 kill 再上报
  Cancelled { .. }
  SessionAssigned { member_id, session_id }
  RejectedPath { path, reason }  // 白名单拒绝
```

**约束**
1. 内部 `Semaphore(AGENT_GROUP_MAX_INFLIGHT)`；超额排队，不静默丢。
2. 持有 `Child`；超时与 cancel 同一 kill 路径。
3. **不**依赖 `AgentGroupHarness` / `AgentDriver`。
4. path lease（P1）预留 `try_acquire(path) / release`；P0 可空实现但接口位留下。
5. View 路由（无 `@` / `@all` / hop≤2）留在编排层；Runner 只负责「对某 member 跑一发」。

---

## 5. 决策一句话

P0 = **可取消的 per-member `-p`/`resume` Runner + Shared cwd + 严格 @ 路由 + 默认开 bypass（可关）**；Harness / Driver / Isolated 全部推后。

---

## 6. 落地复核（2026-11-01，architect 对工作区实测）

以下结论来自 `git diff` + `cargo test -p panel_agent_group` + `cargo check -p panel --lib`，
**不是**看文档转述。分支实际为 `master`（工作区未提交），本文档头部写的 feature 分支尚未创建。

### 6.1 已落地（可验收）

| 项 | 证据 |
| --- | --- |
| 无 `@` 只打 coordinator；`@all`/`@所有人`/`@全员` 才扇出 | `agent_group_view.rs` `send_current_message` 的 targets 分支 |
| `WORKSPACE_DIR` 硬编码已删 | `agent_group_model.rs` `resolve_workspace_dir()`（显式 override → 环境变量 → cwd） |
| `bypassPermissions` 默认开 | `AGENT_GROUP_DEFAULT_BYPASS_PERMISSIONS = true`；`AGENT_GROUP_BYPASS_PERMISSIONS=0` 可关 |
| 原子落盘 + 落盘副本截断 200 条 | `save_group_state`：tmp + rename + 失败打日志 |
| 启动清残留 Working | `cancel_in_progress_tasks` + `AgentGroupModel::new` 恢复路径 |
| Harness 标 deprecated 且无 UI 调用点 | `agent_group_harness.rs` 模块级 `#![deprecated]` + `#![allow(dead_code)]` |
| 状态色语义拆开、状态文字、Stop 壳 | `render_members_sidebar` / `render_message` |
| 结构化日志字段 | `docs/agent_group_runtime_log.md`（devops 维护），埋点已按字段输出 |
| crate 单测门禁 | 17 passed（`cargo test --locked -p panel_agent_group`） |

### 6.2 @ 解析契约（本轮修的一处真 bug）

旧实现按 whitespace 分词再 `trim_end_matches`，导致 **中文 @ 后不跟空格时路由失效**：
`@前端，看一下` 会被解析成名字 `前端，看一下`，`resolve_recipient` 返回 `None`，
最终**回退到协调者**——PM 验收口径里「中无空格、带标点」这一条实际是挂的。

现改为字符扫描（`scan_mention_tokens`）：名字在标点/空白/非名字字符处立即结束；
只在「紧跟 ASCII 字母数字」的 `@` 处忽略（挡 `a@b.com`），中文正文 `请@产品经理。确认` 正常解析。
回归用例：`parse_mentions_stops_at_non_char_without_space`、`is_broadcast_mention_detects_aliases`。

已知残留：`@前端看一下` 这类**无标点无空格**的中文连写依然会截成 `前端看一下`（无法在不掌握成员名的前提下判定名字边界）。
若产品要求覆盖，唯一正确解法是路由层做「已知成员名最长前缀匹配」，接口约定见 6.4。

### 6.3 尚未落地（P0 未收口，qa 一票否决项仍有效）

1. **`run_agent_cli` 仍是 `.output()`**：无 `Child` 句柄 → Cancel 无法 kill、超时后子进程可能残留。ADR §4 的 `GroupCliRunner` 只写进了文档，代码没动。
2. **`max_inflight` 只打日志**：没有 Semaphore，`@all` 仍会同时拉起 N 个 `claude`。PM 要求「本轮并发 ≤3」不满足。
3. **无 `session_id` / `--resume`**：每轮都是全新上下文。
4. **无 path whitelist**：cwd 可配了，但越界没有拒绝逻辑。
5. **`AgentTask` 未接 `dispatch_agent_turn`**：任务状态机在 crate 里完整，view 没调，侧栏任务板读不到。
6. **`cargo check -p panel --lib` 当前不过**（`agent_group_view.rs` 的 `Fill` 类型混用，`stop_bg` 一支是 `panel_core::ui::theme::Fill`、一支是 `panelui::elements::Fill`）。编译不过 → CI 门禁等于没有。

### 6.4 给 backend 的两条接口约束（不再改文档，直接照做）

- **路由解析**：遇到一个扫描出的提及名，若 `resolve_recipient` 返回 `None`，再做一次
  「已知成员名/中文标题中，是这个名字前缀的最长者」匹配（`title.starts_with(token)` 的反向），
  命中则采用。这样 `@前端看一下` 能落到前端，且不改变 `@all` 语义。
- **停止语义**：`StopRound` 必须是「kill 子树 → 等 exit → 标 Cancelled → 成员回 Waiting」，
  不能只清内存态。否则用户点了停止、进程还在跑，下一轮又叠加，`max_inflight` 形同虚设。
