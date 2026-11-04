# Agent Group 群聊重构需求分析 — cute_agent_group crate

> 需求 ID：OMJF-00000
> 技术方案：docs/agent-team/REFACTOR_DESIGN.md
> 服务定位：核心数据模型 + 消息路由逻辑

## 一、需求理解

### 1.1 核心目标

把"广播 + @ 触发"模式重构为"a2a 定向对话 + 群聊可见"模式，让 agent 像真实团队一样协作：
- 两人私聊讨论（Direct 通道）
- 有结论群发汇报（Broadcast 通道）
- 用户看到折叠摘要

### 1.2 当前问题（从 cute_agent_group 视角）

| 问题 | 根因（数据模型层面） |
|---|---|
| 重复消息 | 广播扇出：agent 回复进群 → 多个 worker 各自回复 → 各自 @ pm → pm 被重复 dispatch |
| @coordinator 残留 | prompt 里教 agent @coordinator（成员名是 pm，解析不到） |
| 聊天中断 | @ 触发链树形扇出，深了被 `MAX_COORDINATOR_REENTRIES` 砍断 |
| UnknownMention 刷屏 | agent 回复里非 @ 的文本被误解析为 mention |
| prompt 太重 | 为防广播风暴堆了大量约束（硬约束 + collab.md overlay） |

### 1.3 cute_agent_group crate 需要提供的能力

1. **消息双通道模型**
   - `GroupMessage` 增加 `channel: MessageChannel` 字段（Broadcast / Direct）
   - `AgentGroup` 增加 `direct_conversations: HashMap<String, Vec<GroupMessage>>`
   - `push_message()` 按 channel 分流（Broadcast 入群聊时间线，Direct 入对话表）

2. **Direct 对话管理**
   - `push_direct_message()`：投递 Direct 消息
   - `direct_conversation_key()`：生成对话键（排序后的 "memberA:memberB"）
   - `direct_context_for()`：获取某 agent 参与的 Direct 对话上下文

3. **路由辅助函数**
   - `mentions_requiring_action()`：排除 FYI 行的 @ 解析（**删除**，a2a 不需要）
   - `route_by_topic()`：无 @ 时按关键词路由（**删除**，a2a 不需要）
   - `dispatchable()`：过滤系统消息（**保留**）

4. **存档兼容**
   - `normalize_legacy()`：旧存档归一化（补 `is_system`、`coordinator`→`pm` 迁移）
   - `from_archive_json()`：统一加载入口（反序列化 + 归一化）
   - serde default：`channel` 缺失 → Broadcast，`direct_conversations` 缺失 → 空 HashMap

5. **删除的模块**
   - `blocker.rs`：阻塞记录机制（view 层 0 引用）
   - `scaleout.rs`：扩缩容逻辑（`role_base_of` 迁移到 lib.rs 后删除）
   - `AgentGroup.open_blockers` 字段
   - `observe_message_for_blockers()` 方法
   - `escalate_stale_blockers()` 方法
   - `push_unknown_mention()` 方法
   - `unknown_mention_message()` 构造函数

## 二、数据模型变更

### 2.1 GroupMessage 增加 channel 字段

```rust
/// 消息投递通道。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageChannel {
    /// 群聊时间线：所有人可见，UI 渲染为气泡。
    Broadcast,
    /// a2a 定向：只投递给 recipient，不进群聊时间线。
    Direct,
}

pub struct GroupMessage {
    pub id: String,
    #[serde(default)]
    pub seq: u64,
    pub sender: MessageSender,
    pub recipient_id: String,
    pub content: String,
    pub timestamp_ms: u64,
    pub message_type: MessageType,
    #[serde(default)]
    pub image_paths: Vec<String>,
    #[serde(default)]
    pub is_system: bool,
    /// 消息投递通道。旧存档无此字段 → serde default = Broadcast（兼容）。
    #[serde(default = "default_channel_broadcast")]
    pub channel: MessageChannel,
}

fn default_channel_broadcast() -> MessageChannel {
    MessageChannel::Broadcast
}
```

### 2.2 AgentGroup 增加 direct_conversations

```rust
pub struct AgentGroup {
    // ... 已有字段保留 ...
    /// 群聊时间线：只有 Broadcast 消息。
    pub messages: Vec<GroupMessage>,
    /// a2a 定向对话：Direct 消息按对话分组。
    /// key = 对话键（排序后的 "memberA:memberB"）。
    /// 旧存档无此字段 → serde default = 空 HashMap。
    #[serde(default)]
    pub direct_conversations: HashMap<String, Vec<GroupMessage>>,
    // ... open_blockers: 删除 ...
}
```

### 2.3 push_message 分通道

```rust
pub fn push_message(&mut self, mut msg: GroupMessage) {
    match msg.channel {
        MessageChannel::Broadcast => self.push_broadcast(msg),
        MessageChannel::Direct => self.push_direct_message(msg),
    }
}

/// Broadcast 消息入群聊时间线（保留现有 5s 去重闸口）。
fn push_broadcast(&mut self, mut msg: GroupMessage) {
    // 现有去重逻辑不变...
    msg.seq = self.next_seq;
    self.next_seq = self.next_seq.saturating_add(1);
    self.messages.push(msg);
    self.revision = self.revision.saturating_add(1);
}
```

## 三、新增方法

### 3.1 push_direct_message

```rust
/// 投递一条 Direct 消息：进对应对话表，不进群聊时间线。
pub fn push_direct_message(&mut self, mut msg: GroupMessage) {
    // 同样走 5s 去重闸口逻辑
    msg.seq = self.next_seq;
    self.next_seq = self.next_seq.saturating_add(1);
    let key = self.direct_conversation_key(&msg);
    self.direct_conversations
        .entry(key)
        .or_default()
        .push(msg);
    self.revision = self.revision.saturating_add(1);
}
```

### 3.2 direct_conversation_key

```rust
/// 对话键：两个 member_id 排序后拼接，保证 A:B 和 B:A 是同一个 key。
fn direct_conversation_key(&self, msg: &GroupMessage) -> String {
    let sender_id = match &msg.sender {
        MessageSender::Agent(id) => id.clone(),
        _ => return "unknown".to_string(),
    };
    let mut pair = [sender_id.as_str(), msg.recipient_id.as_str()];
    pair.sort();
    format!("{}:{}", pair[0], pair[1])
}
```

### 3.3 direct_context_for

```rust
/// 获取某 agent 参与的所有 Direct 对话（按时间序合并，最近 N 条）。
pub fn direct_context_for(&self, member_id: &str, limit: usize) -> Vec<&GroupMessage> {
    let mut all: Vec<&GroupMessage> = self
        .direct_conversations
        .values()
        .flat_map(|msgs| msgs.iter())
        .filter(|m| match &m.sender {
            MessageSender::Agent(id) => id == member_id,
            _ => false,
        })
        .collect();
    // 也包含发给该 agent 的
    let mut received: Vec<&GroupMessage> = self
        .direct_conversations
        .values()
        .flat_map(|msgs| msgs.iter())
        .filter(|m| m.recipient_id == member_id)
        .collect();
    all.append(&mut received);
    all.sort_by_key(|m| m.timestamp_ms);
    if all.len() > limit {
        all = all.split_off(all.len() - limit);
    }
    all
}
```

## 四、删除清单

| 文件/模块 | 行数 | 处理 |
|---|---|---|
| `blocker.rs` | 241 | 删除文件 |
| `scaleout.rs` | 251 | 删除文件（`role_base_of` 迁到 lib.rs） |
| `AgentGroup.open_blockers` 字段 | lib.rs:364 | 删除 |
| `observe_message_for_blockers` | lib.rs:930 | 删除 |
| `escalate_stale_blockers` | model.rs:637 | 删除（在 app 层） |
| `push_unknown_mention` | model.rs:833 | 删除（在 app 层） |
| `unknown_mention_message` | lib.rs:276 | 删除 |

## 五、存档兼容

旧存档加载时：
- `channel` 字段缺失 → serde default = `Broadcast`（所有旧消息当群发）
- `direct_conversations` 字段缺失 → serde default = 空 HashMap
- `open_blockers` 字段缺失 → serde default = 空（字段删除后旧 JSON 里有的会被忽略）
- 不需要数据迁移逻辑——serde default 自动兜底

## 六、验证标准

| 验证项 | 方法 |
|---|---|
| 消息双通道 | 单元测试：Broadcast 入 messages，Direct 入 direct_conversations |
| 对话键生成 | 单元测试：A:B 和 B:A 生成相同 key |
| 上下文获取 | 单元测试：direct_context_for 返回该 agent 参与的最近 N 条 |
| 存档兼容 | 集成测试：旧 archive 加载不 panic，旧消息当 Broadcast |
| 编译通过 | `cargo check -p cute_agent_group` |
| 删除彻底 | `grep -r "blocker\|unknown_mention" crates/cute_agent_group/src` 无结果 |

## 七、依赖服务契约

### 7.1 cute_agent_group 提供给 app/agent_group 的接口

| 接口 | 用途 |
|---|---|
| `GroupMessage::agent_message(sender, content, recipient, timestamp, channel)` | 构造 agent 消息（新增 channel 参数） |
| `AgentGroup::push_message(msg)` | 按 channel 分流投递 |
| `AgentGroup::push_direct_message(msg)` | 投递 Direct 消息 |
| `AgentGroup::direct_context_for(member_id, limit)` | 获取 agent 的 Direct 对话上下文 |
| `AgentGroup::from_archive_json(content)` | 统一加载入口（反序列化 + 归一化） |

### 7.2 app/agent_group 需要调用的接口

- `route_channel()`：在 view 层实现，根据回复里的 @ 目标判定消息通道
- `build_agent_prompt()`：在 model 层实现，构造极简 prompt（不再注入大量约束）
- `context_for_agent()`：在 model 层实现，获取 agent 的上下文（Broadcast + Direct）

### 7.3 数据流向

```
app/agent_group (view 层)
  ↓ 调用 route_channel() 判定通道
  ↓ 调用 GroupMessage::agent_message(..., channel)
  ↓ 调用 AgentGroup::push_message(msg)
  
cute_agent_group (数据模型层)
  ↓ push_message 按 channel 分流
  ├─ Broadcast → push_broadcast → messages
  └─ Direct → push_direct_message → direct_conversations
  
app/agent_group (model 层)
  ↓ 调用 AgentGroup::direct_context_for(member_id, limit)
  ↓ 调用 context_for_agent() 构造 prompt
```
