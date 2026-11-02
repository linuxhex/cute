# 技术方案：Agent Group 协作能力升级（US-1/2/3）

- **作者**：architect
- **日期**：2026-11-02
- **状态**：已冻结（P0=US-1/2/3；US-2=严格拦+override+旧兼容；交互=阻塞流顶+任务侧栏）
- **需求**：`docs/requirements/20261102-collab-upgrade/PRD.md`
- **范围声明**：不引外部编排框架；不改两层 spawn；ownership 仍过 coordinator；不扩 `signals.rs` 前缀；**P0 不做 SharedFactLedger / prompt 事实段 / US-4/5**

## 1. 背景与目标

**背景**：群内任务状态机与信号协议已有骨架，但任务板半透明、交接无结构化验收、阻塞靠聊天糊——协作过程不可验。

**目标**：本迭代落地三件事——任务板同源投影（US-1）、交接物契约严格拦完成（US-2）、未关闭阻塞条 + 超时升用户（US-3）；为 view 预留只读 API，本轮 view 大改不抢工期。

## 2. 核心流程

### 2.1 任务完成校验（US-2）

```
                   ┌────────────────────┐
                   │ close_task(Completed) │
                   └──────────┬─────────┘
                              │
                              ▼
                 ┌────────────────────────┐
                 │ handoff_enforced == true？ │
                 └───────────┬────────────┘
                             │
              否│                          │是
                ▼                          ▼
     ┌──────────────────┐     ┌────────────────────────────────┐
     │ update_task_status │     │ artifacts 非空 / acceptance 命中≥1 / override？ │
     │    → Completed     │     └───────────────┬────────────────┘
     └──────────────────┘                      │
                                是│                      │否
                                  ▼                      ▼
                       ┌──────────────────┐   ┌─────────────────────────┐
                       │ Completed + 可选  │   │ 保持 InProgress         │
                       │ System(override)  │   │ + 成员 → Waiting        │
                       └──────────────────┘   │ + `[阻塞] 交接物缺失`    │
                                              └─────────────────────────┘
```

| 分支 | 条件 | 结果 |
| --- | --- | --- |
| 旧任务兼容 | `handoff_enforced=false`（serde 缺省） | 直接 Completed |
| 严格通过 | artifacts 非空，或 acceptance 至少命中 1 条（若有） | Completed |
| 严格拒绝 | enforced 且无 artifacts/命中且无 override | 任务保持 InProgress；成员态 → **Waiting**（可再派补产物）；系统消息 `[阻塞] 交接物缺失` |
| 强制收口 | `override_by_coordinator=true` | Completed + System「coordinator 强制收口」 |
| 失败/取消 | `Failed` / `Cancelled` | **允许**无产物直接终态（不算交接逃逸）；不得顺手清掉非「交接物缺失」的业务阻塞 |

**成员态硬规则（冻结）**：缺 artifacts 拒 Completed 时，成员必须 → `Waiting`，禁止挂死 `Working`。DESPAWN/`has_inflight_dispatch` 仍按 `Pending|InProgress` 挡；`Failed` 不挡。

**artifacts P0 写入面 = B（冻结）**：不扩信号前缀。分派时由 coordinator 预填 `acceptance`/`self_check`（可空数组但 `handoff_enforced` 仍真）；worker/`close_task_with_handoff` 只提交命中的 check + 可选 `artifact_refs`；**命中 ≥1 条 acceptance 或 artifacts 非空** 才可 Completed；两者皆空且无 override → 拒。**不做 A**（CLI 输出启发式抽 path）。完整回执解析补产物可跟 B2 后半，不堵 B1。

### 2.2 阻塞开闭（US-3，宁漏勿误）

```
        ┌──────────────┐
        │ push_message │
        └──────┬───────┘
               │
               ▼
     ┌─────────────────────┐
     │ 前缀命中 BLOCKED/PENDING？ │
     └──────────┬──────────┘
          是│            │否
            ▼            ▼
   ┌────────────────┐  ┌──────────────────────────┐
   │ upsert OpenBlocker │  │ UNBLOCK:<门> / [决策]？ │
   │ + source_message_id │  └──────────┬───────────┘
   └────────────────┘           是│            │否
                                  ▼            ▼
                         ┌────────────────┐  ┌──────┐
                         │ 引用式 close   │  │ 忽略 │
                         │ （关不上留着） │  └──────┘
                         └────────────────┘
```

**关闭规则（冻结）**：
- `UNBLOCK:<门名>` **只关同门**摘要匹配项；错门不关
- `[决策]` **只关**正文显式引用了 `blocker_id` / `source_message_id` 的条目；**禁止**按摘要模糊关全部
- 关不上就留着；超时只升级文案，不替消条

超时：`escalate_stale_blockers(now, 10min)` 只产出需 @用户 的系统摘要，**不自动改派、不 SPAWN、同一 blocker 不重复刷屏**。可观测：产出时打 `log::info!` 计数（字段名待 devops 定，占位 `agent_group.blockers.open` / `agent_group.blockers.stale`）。

### 2.3 模块交互（单仓内）

```
┌────────────────────┐         ┌────────────────────┐         ┌────────────────────┐
│ cute_agent_group   │         │ agent_group_model  │         │ agent_group_view   │
└────────┬───────────┘         └────────┬───────────┘         └────────┬───────────┘
         │                              │                              │
                    dispatch_task / try_complete_task
                  <─────────────────────
                    open_blocker_rows / task_board_rows
                  <─────────────────────
                                                       阻塞条：消息流顶 sticky
                                                       任务区：侧栏成员下折叠
                                                     <┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄
                    消息入列 → observe_message_for_blockers
                  ─────────────────────>
```

## 3. 数据模型（[修改]/[新增]）

### 3.1 `AgentTask`（[修改] `crates/cute_agent_group/src/lib.rs`）

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| （既有）id/assignee_id/worker_id/description/status/created_at/updated_at | — | — | 不动语义 |
| `dispatch_message_id` | `Option<String>` | `None` | US-1 锚点；dispatch 时写入刚 push 的 `GroupMessage.id` |
| `handoff` | `HandoffSpec` | 见下 | US-2 契约 |
| `handoff_enforced` | `bool` | 新任务 `true`；`#[serde(default)]`→`false` | 旧存档兼容 |

### 3.2 `HandoffSpec`（[新增]）

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `acceptance` | `Vec<String>` | `[]` | 自检项（对齐 PRD `self_check`） |
| `artifact_refs` | `Vec<TaskArtifact>` | `[]` | 交付物；空则严格模式下不可 Completed |
| `blocker_of` | `Option<String>` | `None` | 可选：阻塞的上游 task_id |

### 3.3 `TaskArtifact`（[新增]）

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `kind` | `ArtifactKind` | `Diff \| Path \| Test \| Grep \| Url \| Other` |
| `ref_path` | `String` | 路径 / commit / URL / 命令摘要 |
| `note` | `String` | 可选说明，可空串 |

### 3.4 `OpenBlocker`（[新增]，挂 `AgentGroup.open_blockers: Vec<OpenBlocker>`）

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `id` | `String` | uuid |
| `kind` | `BlockerKind` | `Blocked \| Pending` |
| `opener_id` | `String` | 发起成员 |
| `summary` | `String` | 卡点一句话 |
| `opened_at` | `u64` | ms |
| `owner_id` | `String` | 默认 coordinator_id |
| `source_message_id` | `String` | 消息锚点 |
| `closed_at` | `Option<u64>` | 关闭时间 |
| `close_reason` | `Option<String>` | `decision` / `unblock` / `manual` |

`#[serde(default)]` 保证旧群存档可反序列化。

### 3.5 投影 DTO（[新增]，crate 内，供 view）

`TaskBoardRow { task_id, worker_id, worker_name, status, description_truncated /*≤28字*/, updated_at, dispatch_message_id, artifact_count, missing_artifacts }`

`BlockerRow { blocker_id, kind, opener_name, summary /*≤36字*/, waited_minutes, owner_name, source_message_id, escalated }`

## 4. 接口签名草案（crate API）

### 4.1 [修改] `AgentGroup::dispatch_task`

```
pub fn dispatch_task(
    &mut self,
    worker_id: String,
    description: String,
    now_ms: u64,
) -> String
```

行为变更：创建 `AgentTask` 时 `handoff_enforced=true`、`handoff=Default`；`push` 的 `TaskDispatch` 消息 id 写回 `dispatch_message_id`。

### 4.2 [新增] `try_complete_task`

```
pub enum HandoffIncomplete { MissingArtifacts }

pub fn try_complete_task(
    &mut self,
    task_id: &str,
    artifacts: Vec<TaskArtifact>,
    acceptance_hits: &[String], // 可选：已勾自检
    override_by_coordinator: bool,
    now_ms: u64,
) -> Result<(), HandoffIncomplete>
```

成功：写入 `handoff.artifact_refs`（合并）、`update_task_status(Completed)`；override 时由调用方再 `push_message(System)`。
失败：不改 status 为 Completed；调用方推 `[阻塞] 交接物缺失`。

### 4.3 [修改] `update_task_status`（终态门禁）

- **Completed + enforced**：禁止静默完成。crate 内若 `handoff_enforced && artifact_refs 空 && 无 override` → no-op / 返回 false + `log::warn`；所有 Completed 路径必须走 `try_complete_task` / `close_task`。
- **Failed / Cancelled**：允许 enforced 任务无产物直接终态（失败/取消不是交付逃逸）。不得顺手清掉 `open_blockers` 里非「交接物缺失」的业务阻塞。
- P0 最小改法：新增调用点全部改走 `close_task`/`try_complete_task`；裸 `update_task_status(..., Completed)` 对 enforced 单测钉死不可用。

### 4.4 [新增] 看板 / 阻塞

```
pub fn task_board_rows(&self, now_ms: u64) -> Vec<TaskBoardRow>
// Pending|InProgress 全量 + 本会话最近终态 ≤5（按 updated_at）；只读 active_tasks

pub fn open_blocker_rows(&self, now_ms: u64) -> Vec<BlockerRow>
// closed_at.is_none()；调用方可再截断默认最多显 3

pub fn observe_message_for_blockers(&mut self, msg: &GroupMessage)
// push_message 末尾或 model 入列后调用：开/闭 OpenBlocker
// 关闭规则（防误关）：UNBLOCK:<门名> 只关同门摘要；[决策] 只关正文显式引用的 blocker id / source_message_id，默认不关全部；关不上就留着

pub fn escalate_stale_blockers(&self, now_ms: u64, timeout_ms: u64) -> Vec<String>
// 默认 timeout_ms = 600_000；返回待推送的「待你决策」摘要文案；不改 task status、不 SPAWN；同一 blocker 不重复刷屏（需调用方记已升级标记或 crate 内 escalated_at）
```

### 4.5 model 接线（`agent_group_model.rs`，B2）

| 现有方法 | 变更 |
| --- | --- |
| `open_task_for` | 仍调 `dispatch_task`（拿到锚点）；可选预填 `acceptance` |
| `close_task` | `Completed` 改调 `try_complete_task`；缺 artifacts → 任务 InProgress + 成员 **Waiting** + 系统 `[阻塞] 交接物缺失`；并列 `close_task_with_handoff(..., artifacts, override)` |
| 消息入列成功路径 | 调 `observe_message_for_blockers` |
| 只读 | 透传 `task_board_rows` / `open_blocker_rows` / `escalate_stale_blockers` |

**禁止**：改 `spawn_worker` 冷却边界；扩信号前缀；Chat 正则冒充 Completed；混入「@ 全忙必达」旁路 WIP。

### 4.6 view（P0-c，对表 ui-ux 冻结）

| 落点 | 行为 |
| --- | --- |
| `render`：`top_bar` 与 `messages_scroll` **之间** | `render_blocker_strip`：未关闭阻塞 sticky；空不渲染；默认最多 3 +「还有 N 条」；点行 → `ScrollToMessage{source_message_id}`；≥10min 警告态 +「待你决策」 |
| `render_members_sidebar` 成员循环**之后** | `render_task_section`：段头 `任务 · N`；description≤28 字；有进行/待办默认展开，N=0 收起空态「等待分派」；缺 artifacts 行右侧「缺」标；点行有锚可滚，无锚灰显不可点 |
| 顶栏 30px | **不加**任务板，维持成员态聚合 |
| 完成气泡 | P0 只读展开「交付物 N」；勾选核验甩 P1 |

## 5. 文件级实施单（给 backend / frontend；每张单带 GWT）

### 单 B1 — crate（P0-a）

- **文件**：`crates/cute_agent_group/src/lib.rs`（可拆 `handoff.rs` / `blocker.rs`；**不要** `ledger.rs`）
- **改动**：
  1. 新增 `ArtifactKind` / `TaskArtifact` / `HandoffSpec` / `BlockerKind` / `OpenBlocker` / `TaskBoardRow` / `BlockerRow` / `HandoffIncomplete`
  2. `AgentGroup` 增 `open_blockers: Vec<OpenBlocker>`（`#[serde(default)]`）——**不增 ledger**
  3. `AgentTask` 增 `dispatch_message_id` / `handoff` / `handoff_enforced`；`dispatch_task` 写锚点且新任务 `handoff_enforced=true`；可选预填 `acceptance`
  4. 实现 `try_complete_task` / `task_board_rows` / `observe_message_for_blockers` / `open_blocker_rows` / `escalate_stale_blockers`
  5. 新字段一律 `#[serde(default)]`；可观测占位日志：`agent_group.blockers.open` / `.stale`（字段名以 devops 终裁为准）
- **不做**：`SharedFactLedger` / `FactEntry` / `ledger_*` / 改 `build_skill_context_prompt`；改 `signals.rs`；model/view；spawn/debounce；旁路 `@` 全忙 WIP
- **编译闸**：`cargo check -p cute_agent_group`；测必须挂 `cargo test -p cute_agent_group`（禁止只挂整库烂 profile）
- **运维闸**：回滚点 `aa03747a4`；无用户原话「push」不推；check 不过不谈部署
- **GWT 验收（缺一 QA 拒签）**：

| 单测名 | Given | When | Then |
| --- | --- | --- | --- |
| `dispatch_sets_message_anchor` | 分派新任务 | `dispatch_task` | task.`dispatch_message_id` == 刚 push 的 `TaskDispatch` msg.id；旧无锚路径不得假造 id |
| `try_complete_rejects_without_artifacts` | `handoff_enforced=true` 且 artifacts/命中皆空 | `try_complete_task` / `close_task(Completed)` | `Err(HandoffIncomplete)`；任务仍 InProgress；系统 `[阻塞] 交接物缺失` |
| `handoff_reject_moves_member_to_Waiting` | 同上拒完成（B2 也可验；crate 若暴露成员态则本单验） | 拒完成后读成员态 | 成员 → **Waiting**（非 Working） |
| `try_complete_override_ok` | enforced + 空产物 + `override=true` | `try_complete_task` | Completed；可附 System「coordinator 强制收口」 |
| `legacy_task_unenforced_still_completes` | 旧 JSON 无新字段 | 反序列化后 Completed | `handoff_enforced=false`、`artifacts=[]`、`dispatch_message_id=None`，行为与今一致可 Completed |
| `enforced_completed_bypasses_update_task_status` | enforced 任务 | 裸 `update_task_status(..., Completed)` | no-op/失败，不得静默 Completed |
| `failed_cancelled_allow_without_artifacts` | enforced 且无产物 | `update_task_status(Failed\|Cancelled)` | 允许终态；不假装 Completed；不清非交接类业务阻塞 |
| `blocker_opens_on_blocked_prefix` | push `[阻塞]/`BLOCKED:` 类消息 | `observe_message_for_blockers` | 开 `OpenBlocker` 且带 `source_message_id` |
| `unblock_same_gate_only` | 已开两门阻塞 | `UNBLOCK:<门A>` | 只关门 A；门 B 仍开 |
| `decision_closes_only_referenced_blocker` | 已开多条阻塞 | `[决策]` 正文无 `blocker_id`/`source_message_id` | **不得**误关其它阻塞；关不上留着 |
| `decision_closes_when_referenced` | 正文引用某 `source_message_id` | `[决策]` | 只关被引用那条；写 `closed_at` |

### 单 B2 — model 接线（等 B1 绿后再开）

- **文件**：`app/src/pane_group/pane/agent_group_model.rs`
- **改动**：
  1. `close_task(Completed)` → `try_complete_task`；失败：任务 InProgress、成员 Waiting、系统 `[阻塞] 交接物缺失`
  2. `close_task_with_handoff(..., artifacts, override)`；分派路径预填 `acceptance`（写入面 B）
  3. 消息入列后 `observe_message_for_blockers`
  4. 透传只读 `task_board_rows` / `open_blocker_rows` / `escalate_stale_blockers`
- **不做**：ledger 接线；`select_any_for_base` / `pending_turns` 旁路；spawn；扩信号前缀
- **编译闸**：`cargo check -p cute --lib`
- **GWT 验收**：

| 场景 | Given | When | Then |
| --- | --- | --- | --- |
| CLI 成功无产物 | enforced 任务，CLI 退出 0，未交 self_check/artifacts | `close_task(Completed)` | 任务未 Completed；成员 Waiting；出 `[阻塞] 交接物缺失` |
| override 收口 | 同上 + coordinator override | `close_task_with_handoff(..., override=true)` | Completed + System「coordinator 强制收口」 |
| 分派锚点 | `open_task_for` | 分派完成 | task 带非空 `dispatch_message_id` |
| 阻塞入列 | 入列带 `BLOCKED:` / `[决策]` | 入列成功路径 | 开/引用关闭符合宁漏勿误 |

### 单 B3 — view（等 ui-ia.md + B2 API 稳）

- **文件**：`app/src/pane_group/pane/agent_group_view.rs`
- **落点（冻结，否决三者同侧栏）**：
  - `render_blocker_strip`：`top_bar` ↔ `messages_scroll` 之间 sticky；有才显；默认最多 3 +「还有 N」；点行 → `ScrollToMessage{source_message_id}`；无锚灰显「无锚点」不可点
  - `render_task_section`：侧栏成员循环之后折叠段；description≤28；N=0 空态「等待分派」；缺 artifacts 行右「缺」
  - **禁止**侧栏再堆阻塞列表
- **不做**：勾选核验 UI（P1）；假锚点跳转；第三侧栏；ledger UI
- **依赖**：`docs/requirements/20261102-collab-upgrade/ui-ia.md`
- **验收**：ui-ux 走查 1～8；同源只读投影；空态/无锚点灰显齐

## 6. 改动影响范围

| 区域 | 影响 |
| --- | --- |
| 群存档反序列化 | 新字段必须 `serde(default)`，旧 JSON 可加载 |
| 完成率 | 新任务缺 artifacts → InProgress + 成员 Waiting；靠 override / 补产物收敛 |
| 信号协议 | 无新前缀；阻塞关闭靠引用式 `[决策]` / 同门 `UNBLOCK:` |
| spawn / debounce | **零改动** |
| 侧栏宽度 | 阻塞出侧栏后，任务折叠段可落在 220px |

## 7. 风险与对策

| 风险 | 对策 |
| --- | --- |
| 严格拦完成导致群卡住 | System 提示 + Waiting 可再派 + coordinator override；旧任务 unenforced |
| 阻塞误关 | `[决策]` 不关全部；只关引用 id；关不上留着 |
| `close_task` 无 artifacts 生产者 | B2 显式 `close_task_with_handoff`；空则拒绝，不做回合启发式抽取 |
| lib.rs 膨胀 | 可拆 `handoff.rs`/`blocker.rs`（不要 ledger.rs） |
| 旁路 WIP 污染 B1 | model/view 的 @ 全忙必达必须 stash，禁止同 diff |

## 8. 非目标（验收反例）

- 不引入 MetaGPT/CrewAI/AutoGen/LangGraph 依赖
- 不做 agent 直 handoff、不做第二 Orchestrator 进程
- **P0 不上 SharedFactLedger / prompt 事实段 / `[事实]` 前缀 / US-4 事实卡 UI**（见附录 P1）
- 不自动重派失败任务；US-2 勾选核验甩 P1
- 不改 `SPAWN_DEBOUNCE_MS` / 原语无冷却边界

## 9. 建议实施顺序

1. **B1 crate**（本轮文档已对齐；等 coordinator「B1 开写」后 backend 动刀）
2. B2 model 接线 + 单测（B1 GWT 绿后）
3. B3 view（`ui-ia.md` + B1/B2 投影签名齐后）

QA 复验闸（PRD §6 + 本单 GWT）：同源 / 严格拦 / 无半截阻塞链；缺一不放行。

## 附录 · P1（本迭代不做）

原草案中的 `SharedFactLedger` / `FactEntry` / `ledger_upsert_from_signal` / `ledger_summary` / `build_skill_context_prompt` 追加 `## Current Facts` —— **整段挪本附录**，待 US-4 切片再开。写入仍建议只认结构化回执/`[决策]`/`UNBLOCK:`，不扩前缀、不做向量检索。
