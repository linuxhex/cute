# 补充设计：消息路由有序性 + 状态快照时效性（P0-2 / P0-3）

> 依据：本次真实群聊会话暴露的两个缺陷（快照无时效戳、消息注入截断/乱序），
> 对照 `crates/panel_agent_group/src/lib.rs` 现有数据模型做的增量补丁。
> 本文档只做设计，不动代码。

## 1. 状态快照带版本号（解决「协调者基于过期状态裁决」）

### 现状
`GroupMember` 只有 `updated_at`，群级别没有 revision。外层注入给 agent 的
「成员状态快照」既无版本号也无生成时间，协调者无法判断快照新旧，
SPAWN/DESPAWN 可能基于过期投影做裁决（本次会话实际发生过：快照里
coordinator 标「已完成」而它还在发消息）。

### 设计
1. `AgentGroup` 增加 `revision: u64`（serde default 0 兼容旧存档）。
   任何经 `AgentGroupManager` 的**变更型操作**（set_status / set_task /
   push_message / add_worker / remove_worker / dispatch_task / 任务状态流转）
   一律 `revision += 1`。revision 是群内单调递增的逻辑时钟，不依赖墙钟。
2. 快照不再直接序列化 `members`，改走快照信封：

```rust
pub struct GroupSnapshot {
    pub group_id: String,
    /// 生成时锁内读到的 revision。
    pub revision: u64,
    /// 生成时刻（墙钟，仅展示用，裁决不依赖它）。
    pub taken_at_ms: u64,
    pub members: Vec<GroupMember>,
}
```

3. 注入给协调者的成员状态块头部固定带一行：
   `snapshot rev={revision} taken={taken_at_ms}`。
4. **裁决规则**（写进 coordinator 系统提示 + `decide_despawn` 调用侧约定）：
   - 凡 SPAWN/DESPAWN/改派类决策，必须在决策那一刻重新取一次快照，
     不允许基于上一轮注入的旧快照直接拍板；
   - 若决策输入的 `snapshot.revision < 当前群 revision`，视为过期，必须重取；
   - `Retiring` 状态成员收到新 @mention 时路由层直接拒绝投递并回系统消息，
     不依赖协调者记忆。

### 取舍
不引入分布式式的 ack/心跳机制——单进程内存编排里，锁内 revision 已经足够，
心跳属于过度设计。成本：所有 mutation 必须收口到 manager，绕过 manager
直接改 `AgentGroup` 的调用点会漏增 revision（审查时盯这一点）。

## 2. 消息有序性保证（解决「消息被截断/碎片化注入」）

### 现状
`GroupMessage` 只有 `timestamp_ms` + UUID id，注入上下文用
`recent_messages(count)` 按向量尾部取。两个问题：
- 墙钟在同一毫秒内不保序，恢复存档后按时间排序可能错序；
- 超长消息（本次我的回复被截断在「可断言」处）注入时静默截断，
  接收方无法感知不完整，也没有续读通道。

### 设计
1. `GroupMessage` 增加 `seq: u64`（serde default 0），由
   `AgentGroup::push_message` 统一分配 `group.next_seq += 1`。
   **群内全序以 seq 为准，timestamp_ms 只做展示排序。**
   `recent_messages` 改为按 seq 取尾（向量本身按 push 序追加，天然有序）。
2. 截断显式化：注入上下文截断时，消息尾部追加标记
   `…[truncated, full id={msg.id} seq={seq}]`。接收方（或协调者）
   可通过后续的「读取完整消息」动作按 id 取回全文。
3. 超长消息分片（P1，先不做）：若单条 > `max_message_chars * 4`，
   发送侧拆为 `(seq, part i/n)` 连续消息；第一版不做，避免为边角场景
   提前加复杂度——截断标记 + 全文回读已覆盖本次会话暴露的问题。
4. 注入预算仍走 `ContextBudget`（recent 20 条 / 400 字符），
   但过滤与取尾全部按 seq，保证任一 agent 看到的是全序流的连续尾部，
   不会出现「跳号」造成的叙事断裂。

### 取舍
不引入 per-recipient 独立队列/ack。单机单进程、锁内 push，
Vec + seq 已给全序；多队列是给未来多 harness 进程异步化预留的，
届时再演进，现在做是过度设计。

## 3. 路由补强（顺带，属于 P0-3 范围）

- `resolve_dispatch_targets` 解析到 0 个目标且内容含 `@` 时，
  必须回一条系统错误消息（`UnknownMention`），禁止静默丢弃——
  静默丢消息正是本次「上下文断裂」体验的来源之一。
- 投递目标处于 `Spawning` / `Retiring` / `Failed` 时：
  Spawning → 入队缓投（harness 回执后补投）；Retiring/Failed → 回系统消息拒绝。
- `@mention 副本编号`（如 `@qa-2`）解析规则落进
  `parse_mentions` 契约测试：`{role}-{n}` 匹配 `role_base_of` 同名副本，
  无副本时降级匹配 base 名。

## 4. 落地顺序建议

1. `revision` + `seq` 两个 u64 字段与统一递增入口（半天，含 serde default 迁移）；
2. `GroupSnapshot` 信封 + 注入头部行；
3. 截断标记与全文回读动作；
4. 路由拒绝/缓投规则 + `UnknownMention`；
5. 契约测试钉死：seq 严格递增、旧存档兼容、Retiring 拒投、截断标记格式。

验收标准与 @qa 的用例清单对齐（快照时效性 / 消息截断 / @mention 解析）。
