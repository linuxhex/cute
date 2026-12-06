# Agent 编排层接口契约

> 状态：v1 初稿（2026-11-05，architect）
> 范围：`panel_agent_group` crate 与其调用方之间的跨 crate 契约。
> 性质：**描述现状**，不是目标设计。任何重构以本文档为准绳，改动须同步更新本文档。

## 1. 跨 crate 调用清单（C4 - Component 视角）

| 调用方 | 被调方 | 入口 | 语义 |
|---|---|---|---|
| `app/src/pane_group/pane/agent_group_model.rs` | `panel_agent_group` | `AgentGroup` 全部公开方法（25 处引用） | 群状态唯一属主：持有 `AgentGroup` 实例，驱动状态机、消息流、持久化 |
| `app/src/pane_group/pane/agent_group_view.rs` | `panel_agent_group` | 只读访问（16 处引用） | UI 投影：渲染看板/时间线，**禁止写状态** |
| `app/src/ai/agent_sdk/agent_group_harness.rs` | `panel_agent_group` | `GroupMessage` 构造、`MessageType`、`MessageChannel`（2 处引用） | 进程边界适配：把 agent stdout 行转成 `GroupMessage` 经回调投回 model |
| `app/src/pane_group/pane/agent_group_model.rs` | 文件系统 | `save_group_state` / `load_group_state` | 群状态持久化（JSON 文件，非 sqlite） |
| `crates/persistence` | — | `agent_group_panes` 表 | 仅存 pane 注册（id + group_name），**不存群内容** |

**关键边界**：harness 不直接写 `AgentGroup`，只通过 `set_message_callback` 回调把消息交给 model；view 不写任何状态。写路径唯一入口是 model。

## 2. 核心数据结构

### 2.1 `AgentStatus`（成员状态机，7 态）

`crates/panel_agent_group/src/lib.rs:102`

Working / Blocked / Waiting / Done / Spawning / Retiring / Failed

- **写方**：仅 model（`set_status`，lib.rs:206）。harness 回调**不得**改写状态（心跳设计决策：harness 只上报事实，状态判定归 model/UI）。
- **持久化**：随群 JSON 序列化，`updated_at` 记录最后变更时间。

### 2.2 `GroupMessage`（消息流统一载体）

`lib.rs:220`

| 字段 | 类型 | 语义 |
|---|---|---|
| `id` | String (uuid) | 消息唯一标识，harness 侧生成 |
| `seq` | u64 | 全群单调递增，**push 时由 `AgentGroup.next_seq` 分配**；构造时为 0（哨兵），旧档 serde default → 0 不补序 |
| `sender` | `MessageSender` | User / Agent(member_id) / System |
| `recipient_id` | String | `"all"` = 群发 |
| `channel` | `MessageChannel` | Broadcast（进时间线）/ Direct（a2a 定向，不进时间线）；旧档 default → Broadcast |
| `message_type` | `MessageType` | Chat / TaskDispatch / TaskComplete / System / Error |

**契约要点**：
- `seq` 的分配权在 `push_message` 内部（lib.rs:670），调用方构造时传 0 即可，**不得自行编号**——这是乱序/去重判定的唯一依据。
- Broadcast 与 Direct 走不同入列路径（`push_broadcast` / `push_direct_message`），Direct 按 `direct_conversation_key`（lib.rs:792）归并会话。

### 2.3 `TaskStatus`（任务状态，5 态）

`lib.rs:477`：Pending / InProgress / Completed / Failed / Cancelled

**注意**：没有 Blocked 态。看板 Blocked 列从成员 `AgentStatus::Blocked` 派生（交互稿 §0 已定），映射关系归 model 层，不进本 crate。

## 3. 错误契约

### 3.1 `AgentHarnessError`（harness 层，`agent_group_harness.rs:299`）

| 错误 | 语义 | 调用方动作 |
|---|---|---|
| `UnsupportedHarness(String)` | harness 类型未注册 | 上抛用户可见，不重试（配置错误，重试无意义） |
| `SpawnFailed { harness, error }` | 进程启动失败 | 上抛 + 将成员置 Failed；可由用户手动重试 |
| `SendFailed(String)` | stdin 写入失败 | 大概率进程已死：先查 `is_agent_active`，死了走 kill 流程，别盲目重试 |
| `AgentNotFound(String)` | member_id 无进程 | 多为竞态（DESPAWN 后在途消息）：记日志丢弃，不上抛 |

### 3.2 状态归一化（加载旧档）

`load_group_state` 必须走 `AgentGroup::from_archive_json`，**禁止裸 `serde_json::from_str`**——旧档缺 `seq`/`channel` 字段靠归一化补默认。新增消息字段时必须带 `#[serde(default)]`，否则旧档直接反序列化失败。

## 4. 幂等与并发语义

| 操作 | 幂等性 | 说明 |
|---|---|---|
| `push_message` | 否（每条新消息新 seq） | 去重靠 `id`/`seq`，调用方不负责 |
| `set_status` | 是（终值覆盖） | 并发写同一成员状态为 last-writer-wins，当前单线程 model 下安全；**若未来引入多写方需加版本号** |
| `save_group_state` | 是 | 临时文件 + rename 原子写（`save_group_state_async`），崩溃不产生半档 |
| harness 回调投递 | 至少一次 | stdout 读取循环崩溃可能丢尾部行；消息层靠 seq 检测乱序，不承诺恰好一次 |

**已知单点**：`AgentGroup` 实例只在 model 一个 `Entity` 里，无并发写风险；代价是所有消息经单点串行，热路径优化（P1-3）的埋点就加在这条链上。

## 5. 变更纪律

- 改 `GroupMessage` 字段：必须 `#[serde(default)]` + 更新本文档 §2.2 + 跑一次旧档加载测试。
- 新增 `AgentStatus` 态：同步更新看板映射（model 层）与 PRD 映射表。
- harness 新事件类型：先在本文档登记错误码/幂等语义，再写实现。
