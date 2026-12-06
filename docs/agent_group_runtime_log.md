# Agent Group 运行日志字段约定（P0）

- **状态**：Accepted（devops 维护）
- **日期**：2026-11-01
- **分支**：`feature/20261101_agent_group_p0`
- **范围**：定义 spawn 运行日志的结构化字段口径；不改 `run_agent_cli` 主体（@backend 在改）
- **关联 ADR**：`docs/adr/20261101-agent-group-p0.md`（RunnerEvent 同源）

---

## 1. 日志目标与来源

群聊每次 spawn 一发 `claude -p`（或后续 `GroupCliRunner.spawn`）必须留下可回放记录，
禁止静默失败。当前埋点在 `app/src/pane_group/pane/agent_group_view.rs::run_agent_cli`，
`log::info!(target: "agent_group", ...)`；后续 Runner 化后由 `RunnerEvent` 回调同源输出，
字段保持兼容。

> 本文档只定字段；不要求 backend 立即改 `run_agent_cli` 签名。backend 落地 Runner 时
> 按本表对齐字段名即可。

---

## 2. 字段 schema

所有事件共用 `target = "agent_group"`，key=value 空格分隔（与现有埋点一致），
便于 `grep`/`jq` 解析。时间戳由日志框架提供，不进 message 体。

| 字段 | 类型 | 必填 | 含义 |
| --- | --- | --- | --- |
| `event` | string | 是 | 事件名（见 §3）；隐含在 message 前缀里，如 `agent_group_cli_spawn` |
| `member` | string | 是 | 群内成员名/member_id；当前 `run_agent_cli` 暂为 `unknown`，Runner 化后补齐 |
| `session_id` | string | 否 | claude `--resume` 的 session id；首轮为空 / `None`，次轮填回 |
| `pid` | u32 | 否 | 子进程 pid；`Child::id()`。`.output()` 模式当前无，Runner 化后必填 |
| `cwd` | path | 是 | 进程 `current_dir`；须为当前 workspace 根，禁止写死本机路径 |
| `duration_ms` | u128 | 否 | 本次 spawn 从 `Instant::now()` 到结束的墙钟毫秒；`spawn` 事件无 |
| `exit` | i32 | 否 | 退出码；`Ok` 结束填 `status.code()`，否则 `-1`；`timeout`/`spawn_failed` 无 |
| `timeout` | bool | 是 | 是否命中硬超时；正常 `false`，`timeout` 事件 `true` |
| `timeout_secs` | u64 | 否 | 仅 `timeout` 事件带，记录当时阈值（`AGENT_GROUP_CLI_TIMEOUT_SECS`） |
| `bypass` | bool | 是 | 本次是否带 `--permission-mode bypassPermissions` |
| `prompt_chars` | usize | 否 | 仅 `spawn` 事件带，输入 prompt 字符数（脱敏用，不记全文） |
| `stdout_bytes` | usize | 否 | 仅 `finished` 带，stdout 字节数 |
| `stderr_bytes` | usize | 否 | 仅 `finished` 带，stderr 字节数 |
| `err` | string | 否 | 仅 `spawn_failed` 带，spawn 失败原因 |
| `group_id` | string | 否 | Runner 化后补；当前 view 单群可省 |

**约定**：`必填=是` 的字段任何事件都必须有；`否` 的字段在事件无对应阶段时可省。

---

## 3. 事件清单

| event 前缀 | 触发 | 必填字段（除 member/cwd/bypass/timeout） |
| --- | --- | --- |
| `agent_group_cli_spawn` | `Command` 构建后、`output()` 前 | `prompt_chars`、`timeout_secs` |
| `agent_group_cli_finished` | 进程正常退出（含非零退出码） | `duration_ms`、`exit`、`stdout_bytes`、`stderr_bytes` |
| `agent_group_cli_spawn_failed` | `cmd.spawn()`/`output()` 返回 `Err` | `duration_ms`、`err` |
| `agent_group_cli_timeout` | `tokio::time::timeout` 命中 | `duration_ms`、`timeout_secs` |

Runner 化后新增（与 ADR §4 `RunnerEvent` 对齐，字段同表）：

| event | 触发 | 额外 |
| --- | --- | --- |
| `agent_group_cli_started` | Child 已 spawn，pid 已拿到 | `pid`、`session_id`（首轮空） |
| `agent_group_cli_cancelled` | cancel/关页签 kill 子树 | `pid`、`reason` |
| `agent_group_session_assigned` | 拿到 `--resume` session id | `session_id` |
| `agent_group_rejected_path` | 白名单拒绝 | `path`、`reason` |

> 当前 `run_agent_cli` 用 `.output()`，**无 pid、超时后子进程可能残留**。
> 这是已知运维债，backend Runner 化（持 `Child`）后补 `pid` 与 `cancelled`。

---

## 4. 现有埋点对照（已落地）

`app/src/pane_group/pane/agent_group_view.rs:967-1019` 已实现四类事件，字段与 §3 对齐：

- `agent_group_cli_spawn` — `member/cwd/bypass/timeout_secs/prompt_chars`
- `agent_group_cli_finished` — `member/cwd/bypass/duration_ms/exit_code/timed_out=false/stdout_bytes/stderr_bytes`
- `agent_group_cli_spawn_failed` — `member/cwd/bypass/duration_ms/err`
- `agent_group_cli_timeout` — `member/cwd/bypass/duration_ms/timeout_secs/timed_out=true`

**字段名差异（待 backend 对齐，不改 view 主路径）**：
- 现用 `exit_code` / `timed_out`；本 schema 统一为 `exit` / `timeout`。backend 改 Runner
  时一并改名，避免历史 grep 失效可保留旧名一个周期。
- `member` 现为 `unknown`；Runner 化后由调用方传入 member_id。

---

## 5. 日志薄封装说明

`crates/panel_logging` 已有完整 logging 配置（native/rotation/wasm）。**本轮不改 view 主路径**，
只在 `panel_agent_group`（纯内存编排 crate，无 spawn）侧留一个字段常量集合作为「字段名唯一来源」，
供 Runner 引用，避免字段名散落。若 backend 需要可加 `panel_agent_group::log_fields` 模块；
本轮 devops 仅在文档定名，不强行加代码（避免与 backend 改 `run_agent_cli` 冲突）。

---

## 附录 A — 运维验收口径（P0 gate）

对外演示 / 合并主路径前的硬性验收项。任一不满足禁止开 bypass。

### A.1 `max_inflight ≤ 2`

- **常量**：`AGENT_GROUP_MAX_INFLIGHT = 2`（`agent_group_model.rs:19`）。
- **口径**：同时在飞的 `claude -p` 进程数 ≤ 2；超出必须排队（Semaphore），禁止静默丢。
- **验收**：连发 4 条 prompt，观察 `agent_group_cli_spawn` 日志：前 2 条立即 spawn，
  后 2 条等到前序 `finished` 后才出现 spawn；期间不丢消息。
- **当前状态**：常量已定义；Semaphore 由 @backend 在 Runner 落地。未落地前禁止一次扇出 >2。

### A.2 关页签 kill 子树

- **口径**：关闭 Agent Group 页签 / 退出 panel 时，所有在飞 `claude` 子进程必须被 kill，
  不得残留。
- **验收**：开群跑长 prompt → 中途关页签 → `pgrep -f claude` 无残留；
  日志应有 `agent_group_cli_cancelled`（Runner 化后）。
- **当前状态**：`run_agent_cli` 用 `.output()` 无 `Child` 句柄，**关页签不会 kill**。
  这是已知债，backend Runner 化（持 `Child` + `cancel_all_for_group`）后满足。
  未落地前：演示时手动 `pkill -f claude` 兜底。

### A.3 bypass 默认开

- **常量**：`AGENT_GROUP_DEFAULT_BYPASS_PERMISSIONS`（`agent_group_model.rs`）。
- **口径**：默认 `true`；可用 `AGENT_GROUP_BYPASS_PERMISSIONS=0|false|no` 关掉。
  开 bypass 时**强制同时**满足 max_inflight + 关页签 kill + 结构化日志，并打 `agent_group_bypass_enabled` 审计。
- **验收**：默认配置下 `agent_spawn` / `agent_launch_intent` 日志 `bypass=true`；
  显式关闭后日志 `bypass=false`。
- **当前状态**：默认已改为 `true`，避免群聊被「Write needs approval」卡死。

### A.4 工作区白名单

- **口径**：`cwd` = 当前 workspace 根；agent 仅可读写工程根及其子目录；
  越界（`~`、`.ssh`、prod 密钥目录、工程根之外）拒写 / 拒执行。
- **验收**：构造 prompt 让 agent 尝试写 `~/.ssh/..`，应被拒并产出
  `agent_group_rejected_path` 日志（Runner 化后）；当前无白名单实现，属 P1 path lease 范围。
- **当前状态**：`resolve_workspace_dir()` 已改为「显式 override → 环境变量 → cwd」，
  不再写死个人路径。白名单 = 工程根子路径；跨工程根访问禁止。

### A.5 验收矩阵

| 项 | 默认配置须满足 | 关 bypass 时 |
| --- | --- | --- |
| max_inflight ≤ 2 | 是（常量在） | 是 |
| 关页签 kill | 必须 | 建议 |
| bypass 默认开 | 必须 | — |
| 工作区白名单 | 建议 | 建议 |
| 结构化日志 | 必须（已在） | 必须 |

---

## 附录 B — skills 是否纳入 git

**结论：另开议题，本轮不做。**

`panel_agent_group` 当前在 `AgentGroup::new` 里硬编码 `default_skills = ["cwork-do",
"cwork-implement"]`（`lib.rs:318-321`），仅作为 prompt 上下文提示，不涉及技能文件落盘。
skills-lock.json 是 panel 自身的技能锁文件，与群聊运行时无关。

是否把群聊用的 skills 目录纳入 git 跟踪 / 版本对齐，涉及：
- skills 目录归属（仓库内 vs 用户 `~/.claude/skills`）
- 跨机器一致性 vs 个人定制
- 与 panel 现有 skills-lock.json 的关系

本轮 devops 不动，留待后续单独议题。

---

## 附录 C — CI 挂接

`cargo test -p panel_agent_group` 已挂入 `.github/workflows/ci.yml` 的 `tests` job，
作为显式 gate step（`if: success() || failure()`，与其他 per-crate 步骤同模式）。
详见 ci.yml `Run panel_agent_group unit tests` step。

> 主 `tests` job 用 `--workspace --locked` 已隐式覆盖；显式 step 用于：
> 1. 在 CI 日志里单独标红 agent_group 回归，便于定位；
> 2. 即便 workspace 其他 crate 失败也跑（`success() || failure()`），保证不漏看。
