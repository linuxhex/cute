# Agent Group P0 验收测试计划

分支：`feature/20261101_agent_group_p0`
负责人：qa
日期：2026-11-01

本计划覆盖 TC-01～TC-08 八个验收用例，对应本轮 P0 锚点：
1. 无 @ → 只 coordinator；显式 @all 才扇出；max_inflight≤2
2. 每成员 -p + session_id/resume + 可取消 Child（不接完整 AgentDriver）
3. Shared；path lease 本轮至少有冲突提示（可先弱实现）
4. Harness deprecated；WORKSPACE 可配置；原子落盘
5. bypass 开关 + 工作区白名单

每个用例标注：可执行方式（单测/手工）、当前状态（绿/等 backend/一票否决）、证据要求。

---

## 状态总览

| 用例 | 标题 | 方式 | 当前状态 | 备注 |
|------|------|------|----------|------|
| TC-01 | 无 @ 只协调者 | 单测 + 手工 | crate 单测绿；model 单测等 app 编译；view 路由待 backend | parse_mentions 契约已钉 |
| TC-02 | 单 @ 中英标点 | 单测 | 绿 | parse_mentions 契约已钉 |
| TC-03 | hop 上限 + @all 扇出 | 单测 + 手工 | crate 单测绿；is_broadcast_mention 有 1 个失败用例（中文紧贴标点） | backend 已加广播关键字判定 |
| TC-04 | @all 成本 | 手工 | 等 backend | 需 max_inflight + 成本日志 |
| TC-05 | 同文件冲突 | 手工 | 等 backend | path lease 冲突提示待实现 |
| TC-06 | kill 后 JSON 恢复 | 单测 + 手工 | 原子落盘已实现；cancel_in_progress_tasks 已加；等 app 编译验证 | 恢复逻辑待验 |
| TC-07 | Cancel | 手工 | 等 backend | 需 Child 句柄改造 |
| TC-08 | WORKSPACE 可配置 | 单测 + 手工 | set_workspace_dir 已加；等 app 编译验证 | 白名单待实现 |

一票否决项见文末。

---

## TC-01：无 @ 只协调者，禁止扇出

目标态：用户消息里没有 @ 提及时，只发给协调者（coordinator），不扇出给全员。

### 单测（已绿）

位置：`crates/panel_agent_group/src/lib.rs` — `parse_mentions_empty_when_no_at`
位置：`app/src/pane_group/pane/agent_group_model.rs` — `no_mention_routes_to_coordinator_only`

```
cargo test --package panel_agent_group --lib parse_mentions_empty_when_no_at
cargo test --package panel --lib agent_group_model::tests::no_mention_routes_to_coordinator_only
```

契约：
- `parse_mentions("大家帮我看看这个登录需求")` 返回空 Vec
- model 层 `send_user_message` 无 @ 时 `last_recipient == coordinator_id`

### 手工步骤（view 层，等 backend）

1. 启动 panel，打开 Agent Group pane
2. 输入「大家帮我看看这个登录需求」（不含 @），回车
3. 预期：只有协调者一条回复，其他 worker 不发言

证据要求：截图消息流，确认只有 coordinator 一条气泡；日志 `agent_group_cli_spawn` 只有一行 `member=coordinator`。

当前问题：`agent_group_view.rs::send_current_message` 在 `mentioned.is_empty()` 时走 `model.ordered_member_ids()`（全员），违反目标态。路由逻辑改造归 @backend。

---

## TC-02：单 @ 中英标点

目标态：`@frontend!`、`@前端，`、`@产品经理。` 等紧贴标点的写法都能正确解析。

### 单测（已绿）

位置：`crates/panel_agent_group/src/lib.rs`
- `parse_mentions_strips_ascii_punctuation_suffix`
- `parse_mentions_strips_chinese_punctuation_suffix`
- `parse_mentions_ignores_bare_at_sign`（裸 @ 不产出空名字）
- `parse_mentions_finds_workers`（原有）
- `parse_mentions_supports_chinese`（原有）

```
cargo test --package panel_agent_group --lib parse_mentions
```

契约：
- `@frontend! check this @backend, and @qa?` → `["frontend","backend","qa"]`
- `@前端， 帮我看下 @产品经理。` → `["前端","产品经理"]`
- `@, @! @？` → `[]`

---

## TC-03：hop 上限 + @all 显式扇出

目标态：agent 之间互相 @ 的链路深度 ≤ MAX_PEER_HOPS（2）；`@all` 是显式扇出关键字，不被误解析成单个成员。

### 单测

位置：`crates/panel_agent_group/src/lib.rs`
- `parse_mentions_excludes_broadcast_aliases`（backend 新增，绿）：`@all`/`@所有人` 不出现在 parse_mentions 结果里
- `parse_mentions_preserves_order_and_duplicates`（绿）：多 @ 按序、不去重
- `is_broadcast_mention_detects_aliases`（backend 新增，**失败**）：见下方已知问题

位置：`app/src/pane_group/pane/agent_group_model.rs`（等 app crate 编译）
- `resolve_recipient_all_returns_none`：`resolve_recipient("all")` 返回 None
- `at_all_falls_back_to_coordinator_in_model`：model 层 @all 回退协调者

```
cargo test --package panel_agent_group --lib parse_mentions
cargo test --package panel --lib agent_group_model::tests::resolve_recipient_all_returns_none
```

### 已知问题（backend 待修）

`is_broadcast_mention("@所有人，看一下")` 断言失败。原因：`parse_mentions`/`is_broadcast_mention` 用 `split_whitespace` 分词，`@所有人，看一下` 中间无空格被视为一个 token，`strip_prefix('@')` 得到 `所有人，看一下`，`is_broadcast_alias("所有人，看一下")` != `"所有人"`，判定失败。

影响：中文用户写「@所有人，看一下」（无空格紧贴后续文字）时，广播扇出不触发。英文 `@all ...` 因通常带空格不受影响。

建议修法（归 backend）：`is_broadcast_mention` 里对每个 token 先 `strip_prefix('@')`，再用 `is_broadcast_alias` 做前缀匹配（`name.starts_with("所有人")` 等），或改用不依赖 whitespace 的扫描（参考 view 层 `render_message_content` 的最长别名匹配）。

### 手工步骤（hop 上限）

1. 打开 Agent Group，输入「@frontend 做个按钮，需要 @backend 配接口」
2. 观察 frontend 回复里若 @backend，backend 回复里若 @frontend，链路应在 2 跳内停止
3. 预期：不会出现 A→B→A→B 无限触发

证据要求：日志里 `dispatch_agent_turn` 的 depth 不超过 `MAX_PEER_HOPS`（2）；消息流里每个成员一轮只发言一次。

实现位置：`agent_group_view.rs::dispatch_agent_turn`，`depth < MAX_PEER_HOPS` 守卫已存在。归 @backend 验证并发场景下仍成立。

---

## TC-04：@all 成本

目标态：`@all` 扇出时受 max_inflight≤2 约束，且留下成本日志（token/时长/成员数）。

### 手工步骤（等 backend）

1. 打开 Agent Group，输入「@all 每个人汇报进度」
2. 预期：并行启动的 claude CLI 不超过 `AGENT_GROUP_MAX_INFLIGHT`（2），其余排队
3. 预期：日志记录每个成员的 duration_ms / stdout_bytes，可汇总本轮 @all 总成本

证据要求：`agent_group_cli_spawn` 并发数 ≤ 2（ps 或日志时间戳交叉验证）；有汇总成本日志或可从结构化日志聚合。

当前问题：`run_agent_cli` 用 `cmd.output()` 同步阻塞，无 Semaphore，@all 会一次性扇出全部成员。改造归 @backend（需引入 max_inflight 信号量 + 排队）。

---

## TC-05：同文件冲突（path lease）

目标态：两个 worker 同时写同一文件时，至少有冲突提示（弱实现即可）。

### 手工步骤（等 backend）

1. 输入「@frontend 和 @backend 都改一下 app/src/main.rs」
2. 预期：第二个写同一路径的 agent 收到冲突提示（系统消息或 Blocked 状态）
3. 弱实现可接受：只提示「path 被 X 占用」，不做真正锁

证据要求：消息流出现系统提示或成员状态变 Blocked；日志 `path_lease_conflict`。

当前状态：无 path lease 实现。归 @backend。

---

## TC-06：kill 后 JSON 恢复

目标态：强杀 panel 进程后，重启能从本地 JSON 恢复群聊记录；InProgress 任务标 Cancelled。

### 单测（等 backend 修编译）

位置：`app/src/pane_group/pane/agent_group_model.rs`（待补，依赖 `cancel_in_progress_tasks`）

```
cargo test --package panel --lib agent_group_model::tests::<待补>
```

契约：
- `save_group_state` 原子写（tmp + rename），半截 JSON 不会留下
- 重启后 `load_group_state` 能恢复；残留 InProgress 任务标 Cancelled

### 手工步骤

1. 打开 Agent Group，发几条消息，dispatch 一个任务
2. `kill -9` panel 进程（模拟强杀）
3. 重启 panel，打开同名 Agent Group pane
4. 预期：聊天记录恢复；上次未完成任务状态为 Cancelled，不是 Working

证据要求：
- 重启前后消息条数一致（截图）
- 存档文件 `<data_dir>/agent_groups/<name>.json` 存在且非空、非半截
- 成员状态无 Working 残留

当前实现：`save_group_state` 已用 tmp + rename 原子写（已绿逻辑）。`cancel_in_progress_tasks` 已由 backend 加到 crate，待验证。

---

## TC-07：Cancel

目标态：能取消正在运行的 agent Child（不接完整 AgentDriver）。

### 手工步骤（等 backend）

1. dispatch 一个长任务给某 worker
2. 在任务运行中点击取消按钮（或关闭 pane）
3. 预期：子进程被 kill，不再消耗 CPU；日志 `agent_group_cli_cancelled`

证据要求：`ps aux | grep claude` 确认子进程消失；日志有 cancel 记录。

当前问题：`run_agent_cli` 用 `Command::output()` 无 Child 句柄，无法中途 kill。`agent_group_harness.rs::AgentGroupHarness` 有 `kill_agent` 但未接入 view 层。改造归 @backend。

---

## TC-08：WORKSPACE 可配置 + 白名单

目标态：WORKSPACE_DIR 不再写死个人绝对路径，可从设置/当前 workspace 读取；bypass 开关默认开（可用 env 关掉）；工作区白名单禁止越出工程根。

### 单测（等 backend 修编译）

位置：`app/src/pane_group/pane/agent_group_model.rs`
- `set_workspace_dir` / `set_bypass_permissions` / `set_max_inflight` 已由 backend 加

```
cargo test --package panel --lib agent_group_model::tests::<待补>
```

契约：
- `set_workspace_dir(PathBuf::from("/tmp/proj"))` 后 `workspace_dir()` 返回该值
- `set_bypass_permissions(true)` 后 `bypass_permissions()` 为 true
- `set_max_inflight(0)` 夹到 1
- 提示词 `build_agent_prompt` 里的工作目录 = 配置值，非写死路径

### 手工步骤

1. 在设置里配置 agent_group.workspace_dir 为某测试目录
2. 打开 Agent Group，dispatch 任务
3. 预期：claude CLI 的 cwd = 配置目录（日志 `agent_group_cli_spawn cwd=...`）
4. 尝试配置越界路径（如 `~/.ssh`、`/etc`），预期被白名单拒绝并提示

证据要求：日志 cwd 与配置一致；越界路径有拒绝日志 `workspace_whitelist_rejected`。

当前状态：`WORKSPACE_DIR` 常量已改为可配置字段（backend 进行中），但白名单未实现。归 @backend。

---

## 一票否决项

以下任一不达标即 P0 不可合并：

1. **bypass 默认开**：`bypass_permissions` 默认值必须为 true（群聊要能落盘/跑技能）。可用 `AGENT_GROUP_BYPASS_PERMISSIONS=0` 关掉。view 层 `run_agent_cli` 必须读 model 配置，而不是旧常量。
2. **无 @ 扇出全员**：view 层 `send_current_message` 无 @ 时当前走 `ordered_member_ids()` 扇出全员，违反 TC-01。必须改为只发协调者。（backend 进行中，尚未确认改完）
3. **无 max_inflight**：@all 时无并发上限会打满本机。必须加 Semaphore/排队。当前 `run_agent_cli` 仍用 `cmd.output()` 同步阻塞，无并发控制。
4. **kill -9 后存档损坏**：原子写（tmp+rename）必须成立。已实现，但需 backend 修好 app 编译后跑通 TC-06 验证。
5. **WORKSPACE 写死个人路径**：合并主路径前必须去掉硬编码 `/Users/caomunian/Work/code-projects`。model 层已改为可配置 `workspace_dir` 字段，但 view 层 `run_agent_cli` 仍引用 `WORKSPACE_DIR` 常量，需切换到读 model 配置。
6. **is_broadcast_mention 中文紧贴标点失效**：`@所有人，看一下`（无空格）无法识别为广播。中文用户高频写法，影响 @all 扇出正确性。归 backend 修。

---

## 已绿单测清单

`crates/panel_agent_group/src/lib.rs`（15 绿 / 1 失败）：
- create_group_has_coordinator
- add_workers_unlimited
- parse_mentions_finds_workers
- parse_mentions_supports_chinese
- parse_mentions_empty_when_no_at（TC-01）
- parse_mentions_strips_ascii_punctuation_suffix（TC-02）
- parse_mentions_strips_chinese_punctuation_suffix（TC-02）
- parse_mentions_ignores_bare_at_sign（TC-02）
- parse_mentions_excludes_broadcast_aliases（TC-03，backend 新增）
- parse_mentions_preserves_order_and_duplicates（TC-03）
- dispatch_task_updates_worker_status
- complete_task_updates_status
- status_summary_counts_correctly
- build_skill_context_includes_skills
- cancel_in_progress_tasks_on_load（TC-06，backend 新增）
- **is_broadcast_mention_detects_aliases（TC-03，失败）**：`@所有人，看一下` 无法识别

`app/src/pane_group/pane/agent_group_model.rs`（已加，等 app crate 编译通过后验证）：
- no_mention_routes_to_coordinator_only（TC-01）
- resolve_recipient_all_returns_none（TC-03）
- at_all_falls_back_to_coordinator_in_model（TC-03）

注：app crate lib test 当前因 backend 进行中的改动无法编译（model 结构体新增 `inflight`/`session_ids` 等字段未在所有构造点补齐、`bypass_permissions`/`max_inflight` 字段私有化与 view 层访问冲突）。上述 model 单测需待 backend 修好后跑通。crate 层除 `is_broadcast_mention_detects_aliases` 外已验证全绿。
