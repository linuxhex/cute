# Agent 工作群「交互与协作」设计（扁平模型 · 第二阶段核心）

> 取代过时的 `docs/agent_group_redesign.md`（那份仍按内置 Coordinator(PM)/固定角色设计，
> 已被「扁平：无特殊协调者 + 彻底删除固定团队 + 成员全用户自建、自由命名」推翻）。
> 本篇只解决一个问题：**没有内置 pm 了，用户自定义的 agent 在群里到底怎么交互、怎么协作、怎么收敛。**

## 0. 为什么现在是坏的（源码实证，非推测）

删掉 pm 后，运行期 relay 的两条承重逻辑悬空：

1. **入口断**：`agent_group_view.rs:707/727` 无 @ 的用户消息 → `vec![coordinator_id()]`，
   而扁平群 `coordinator_id == ""` → 给一个不存在的成员 `""` 派发回合，**没人应答**。
2. **收敛断**：`A2A_DEPTH_LIMIT` 到顶时 `dispatch_agent_turn(pm_id=…)` 收尾汇总
   （`agent_group_view.rs:1082-1106`），pm_id 现为 "" → **接力没有终点/汇聚口**，
   长链要么空转要么无人收口。

结论：扁平化不是"改个默认收件人"那么简单，必须重定协作契约。

## 1. 参考项目的取舍（只搬功能逻辑，不搬交互）

| 项目 | 协作模型 | 借鉴 | 不借 |
|---|---|---|---|
| OpenBot / OpenMausBot | Telegram 群：一条消息 + @ 路由到具体 bot；成员是用户加进去的 | **群=共享时间线 + 定向唤醒**、成员用户自建 | 内置 admin/coordinator 特权 |
| t3code (pingdotgg) | 显式 orchestrator→worker，git worktree 隔离，per-agent 会话 | 任务**显式派**、可观察、有边界 | 把 orchestrator 写死成一个内置角色 |
| Rakazo / Codync | 多 agent 并排/看板 | 进度可见 | — |

共同点：**协作的质量来自「每个 agent 自带的职责/提示词」，而不是一个中央大脑**。
OpenBot 没有协调者也能协作，靠的是：共享上下文 + 谁被 @ 谁说话 + 说的人决定要不要再 @ 别人。

→ 与用户拍板的扁平模型天然契合：**用户自己创建并调教每个 agent（名字 + system_prompt + skills），
群提供共享上下文与定向唤醒，协作由 agent 之间显式 @ 接力驱动，无需内置协调者。**

## 2. 设计原则

1. **无特权成员**：不再有 coordinator 角色。任何"谁先接话"都是**用户显式选择**或**被 @**，不是内置身份。
2. **一条消息只唤醒该唤醒的人**：没被 @ 到的成员不跑 CLI（省 7~13s/人的排队，实测瓶颈）。
3. **共享上下文，定向发言**：所有成员能看到群时间线（已有 `context_for_agent`：broadcast + 自己参与的 whisper），
   但只有被点名的成员产生回复。
4. **协作 = 显式接力 + 有界**：agent 回复里 @ 恰好 1 人 → 私聊接力；@ 0 人或多人 → 群公告，不接力（自然收敛）。
   接力有深度/去重/自环三重闸，到顶**停下并把最后结论公示**，不再"转 pm 汇总"。
5. **质量靠用户调教的 agent**：不再有固定角色提示词；每个成员用它自己的 `system_prompt`（`role_duty` 已改为读
   `AgentStorage`）+ 群成员花名册（`duty_brief` 列成员名），自己判断该 @ 谁。

## 3. 协作状态机（新契约）

```
用户发消息
  ├─ @all/@所有人/@全员           → 群公告广播，全体各跑一轮（显式要大家都说时才扇出）
  ├─ @(一个/多个具体成员)          → 只唤醒被 @ 者（resolve_recipient 按真实成员名）
  └─ 无 @                         → 广播全体：所有成员各跑一轮（用户拍板：简单直给，等同隐式 @all）

被唤醒的成员 m 跑完回合，其回复：
  ├─ @ 恰好 1 个其他成员 n        → 该回复作为 Direct 投递给 n，接力 dispatch(n, depth+1)
  ├─ @ 0 个 或 ≥2 个成员          → Broadcast 进群时间线，**不接力**（回合自然结束）
  └─ 触发任一闸口                 → 停止接力并公示（见 §4）
```

关键改动（相对现状）：
- 入口 `vec![coordinator_id]`（view.rs:727）→ 「无 @ 也广播全体」：targets = `model.ordered_member_ids()`，
  与 @all 同路，**彻底删掉 coordinator 依赖**。注意实测 7~13s/人，人多会排队——群成员宜少。
- `route_channel` 的 `1=>Direct / _=>Broadcast` 规则保留（它本就正确、不依赖 pm）。
- depth 到顶分支（view.rs:1082-1106）：删掉"dispatch pm 汇总"，改为**公示停止**：
  把当前结论以 Broadcast 落群 + 推一条系统消息"已达协作轮次上限，如需继续请再 @ 成员"。

## 4. 有界与防失控（替代"pm 收敛点"）

保留并明确三闸，全部**与 pm 无关**：
1. **深度闸** `A2A_DEPTH_LIMIT`（worker→worker 跳数上限，现有值 3 可沿用）：到顶即公示停止，不再转 pm。
2. **自环排除**：`route_channel` 已 `filter(id != sender_id)`。
3. **并发/在飞闸** `inflight_semaphore(max_inflight)`（现有）：防一次 @all 扇出打爆。
4. **忙则排队**（现有）：同一成员 Working 时不并行踩上下文。

去掉：`is_pure_report` / `pm_skipped_pingpong` / `target_is_pm` 这一整组 pm 特判（view.rs:1056-1079）——
扁平模型没有 pm，全部成员对等。

## 5. 数据模型 / 持久化（接 Stage C）

`GroupConfig` 维持 `{id, name, description, member_ids}`，**不再新增协调者/默认接话人字段**：
```rust
// 成员 = member_ids: Vec<String>，指向用户自建 AgentConfig{id,name,harness,system_prompt,skills}
// 无 @ 一律广播全体（§3），协作无中枢，故无需 default_respondent。
```
运行时开群：成员 = 从 `member_ids` → `AgentStorage::load` 出来的**真实用户 agent**，逐个 `add_worker(name, harness)`；
`coordinator_id`/`selected_recipient` 恒为空（扁平无协调者）。

> 存储现状有 4 套键/形状互不兼容（建群按 id 写、运行时按名读，详见 changes.md §五）。
> 协作契约落地前，必须先统一成"单一 `GroupConfig{id, member_ids}` 为源"。

## 6. 交互面（保持 panel 现有三栏，不搬外部交互）

- 群设置里增删成员（Stage C CRUD）。成员宜少（无 @ 会全员各跑一轮，人多排队久）。
- 想只问某人就显式 @ 他；想大家都说就不 @（广播全体）。
- 不需要"选一个当协调者/默认接话人"的 UI——那是把 pm 换个名字塞回来，违背扁平决定。

## 7. 落地顺序（确认设计后再做）

1. Stage C 先统一存储（单一 GroupConfig 源 + 运行时按 member_ids 载入真实 agent）。
2. 改入口：`vec![coordinator_id]`（view.rs:727）→ 无 @ 时 `targets = ordered_member_ids()`（广播全体），删 coordinator 依赖。
3. 改收敛：删 `is_pure_report/target_is_pm/pingpong` 整组 pm 特判；depth 到顶改"公示停止"，不再 dispatch pm。
4. 单测：无 @ → 全体各一轮；@ 一人 → 只那一个；@ 多人 → 扇出；接力到顶 → 停止不空转。
   全部用 `model_with_members` 造真实成员名，不用任何内置角色。

## 8. 一句话

**扁平群不靠中央大脑协作，靠"共享上下文 + 谁被 @ 谁说话 + 说的人显式接力 + 三重有界闸自动收敛"；
协作质量由用户自建、自带提示词的 agent 决定——这正是 OpenBot 无协调者也能协作的机制。**
