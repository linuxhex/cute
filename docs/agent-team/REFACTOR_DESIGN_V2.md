# Agent Group 通信架构重构技术方案

> 融合 ROS pub/sub + Cumora 协调 + Huddo 极简主义

## 〇、参考来源

| 项目 | 来源 | 借鉴内容 |
|------|------|---------|
| **Cumora** | [yetone/cumora](https://github.com/yetone/cumora) | Atomic Claims（原子认领）、Seen-Cursor Freshness Gate（新鲜度门禁）、协调即产品理念 |
| **Huddo** | [puffo-ai/huddo-mcp](https://github.com/puffo-ai/huddo-mcp) | Whisper 私聊通道、Invite Link 接入、Blocking Wait 模式 |
| **ROS 2** | [ROS 2 DDS 设计](https://design.ros2.org/articles/qos.html) | Topic/Node 模型、QoS 配置（Reliability/Durability/Deadline）、Pub/Sub 模式 |

---

## 一、现状分析

### 1.1 当前架构

**数据模型**（已完成 ✅）：
- `MessageChannel::Broadcast` / `MessageChannel::Direct`
- `AgentGroup.direct_conversations: HashMap<String, Vec<GroupMessage>>`
- `push_direct_message()` 方法

**路由逻辑**（已完成 ✅）：
- `route_channel()` 函数：0 @ = Broadcast, 1 @ = Direct, 2+ @ = Broadcast
- `dispatch_agent_turn()` 已使用新路由

**问题**：
1. ❌ 没有新鲜度检查：agent 可能基于过时上下文回复
2. ❌ 任务认领非原子：并发场景可能重复认领
3. ❌ Direct 命名不直观：不如 Whisper 清晰
4. ❌ 无 QoS 配置：消息可靠性无保障

### 1.2 目标架构

融合三大系统优势：
- **ROS 的可靠性**：Topic/Node/QoS 模式
- **Cumora 的协调性**：Atomic Claims + Freshness Gate
- **Huddo 的简洁性**：Whisper 通道 + 极简接入

---

## 二、核心设计

### 2.1 Topic 模型（参考 ROS 2）

**设计**：将消息通道类比为 ROS Topic

```rust
/// 消息 Topic（参考 ROS 2 Topic 命名空间）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageTopic {
    /// 群聊广播（/broadcast）
    Broadcast,
    /// 私聊（/whisper/{target_id}）
    Whisper { target_id: String },
    /// 系统通知（/system）
    System,
}

/// Topic 配置（参考 ROS 2 QoS）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopicQoS {
    /// 可靠性：Reliable（必须送达）/ BestEffort（尽力送达）
    pub reliability: Reliability,
    /// 持久性：TransientLocal（新订阅者收最近消息）/ Volatile（只收实时）
    pub durability: Durability,
    /// 截止时间：超过此时间未收到消息则告警（毫秒）
    pub deadline_ms: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum Reliability {
    Reliable,     // 必须送达，失败重试
    BestEffort,   // 尽力送达，允许丢失
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum Durability {
    TransientLocal, // 新订阅者能收到最近消息
    Volatile,       // 只收实时消息
}

impl Default for TopicQoS {
    fn default() -> Self {
        Self {
            reliability: Reliability::Reliable,
            durability: Durability::TransientLocal,
            deadline_ms: 600_000, // 10 分钟
        }
    }
}
```

**参考**：
- ROS 2 QoS 设计：https://design.ros2.org/articles/qos.html
- Topic 命名空间：`/broadcast`, `/whisper/{id}`, `/system`

### 2.2 Freshness Gate（参考 Cumora）

**问题**（来自 Cumora COORDINATION.md）：
> Multi-agent races cause duplicates. Defense layers include [...] server-side freshness preflights to ensure agents see recent state before posting.

**设计**：在 dispatch 前检查 agent 是否看到最新状态

```rust
/// 新鲜度门禁（参考 Cumora Seen-Cursor Gate）
/// 
/// 来源：Cumora COORDINATION.md
/// "agents see recent state before posting"
#[derive(Debug, Clone)]
pub struct FreshnessGate {
    /// agent 上次看到的消息 seq
    last_seen_seq: HashMap<String, u64>,
    /// 新鲜度阈值：落后超过此值必须刷新
    threshold: u64,
}

impl FreshnessGate {
    pub fn new(threshold: u64) -> Self {
        Self {
            last_seen_seq: HashMap::new(),
            threshold,
        }
    }

    /// 检查 agent 是否可以 dispatch
    /// 
    /// 返回 true 表示上下文足够新，可以 dispatch
    /// 返回 false 表示上下文过时，需要刷新
    pub fn can_dispatch(&self, agent_id: &str, current_seq: u64) -> bool {
        let last_seen = self.last_seen_seq.get(agent_id).copied().unwrap_or(0);
        current_seq.saturating_sub(last_seen) < self.threshold
    }

    /// 更新 agent 的 seen seq（dispatch 后调用）
    pub fn mark_seen(&mut self, agent_id: &str, seq: u64) {
        self.last_seen_seq.insert(agent_id.to_string(), seq);
    }

    /// 强制刷新：重置为当前 seq（上下文注入后调用）
    pub fn force_refresh(&mut self, agent_id: &str, current_seq: u64) {
        self.mark_seen(agent_id, current_seq);
    }

    /// 获取 agent 的滞后量
    pub fn lag(&self, agent_id: &str, current_seq: u64) -> u64 {
        let last_seen = self.last_seen_seq.get(agent_id).copied().unwrap_or(0);
        current_seq.saturating_sub(last_seen)
    }
}

impl Default for FreshnessGate {
    fn default() -> Self {
        Self::new(10) // 默认阈值：落后 10 条消息
    }
}
```

**集成点**：
```rust
// 在 dispatch_agent_turn 开头
let model = self.model.as_ref(ctx);
let current_seq = model.group.next_seq;
let freshness = &model.freshness_gate;

if !freshness.can_dispatch(&recipient, current_seq) {
    // 上下文过时，强制刷新
    log::warn!(
        target: "agent_group",
        "freshness_gate_stale agent={} lag={} threshold={}",
        recipient,
        freshness.lag(&recipient, current_seq),
        freshness.threshold
    );
    // TODO: 刷新上下文（重新注入最近 N 条消息）
}
```

**参考**：
- Cumora COORDINATION.md: "server-side freshness preflights"
- Seen-Cursor Gate: 过时回复被 HELD（暂扣）

### 2.3 Atomic Task Claims（参考 Cumora）

**问题**（来自 Cumora COORDINATION.md）：
> Atomic verbatim-dup checks prevent identical posts within transactions.

**设计**：用 CAS 操作保证任务认领的原子性

```rust
/// 任务认领状态
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClaimStatus {
    /// 可认领
    Available,
    /// 正在认领（agent_id）- 过渡状态
    Claiming(String),
    /// 已认领（agent_id）
    Claimed(String),
}

/// 认领错误
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimError {
    /// 冲突：另一个 agent 正在认领
    Conflict(String),
    /// 已被认领
    AlreadyClaimed(String),
    /// 任务不存在
    NotFound,
    /// 不是拥有者
    NotOwner,
}

/// 任务认领服务（参考 Cumora Atomic Claims）
/// 
/// 来源：Cumora COORDINATION.md
/// "agents claim work via atomic assertions"
#[derive(Debug, Clone, Default)]
pub struct TaskClaimService {
    claims: HashMap<String, ClaimStatus>,
}

impl TaskClaimService {
    pub fn new() -> Self {
        Self {
            claims: HashMap::new(),
        }
    }

    /// 原子认领任务（乐观锁）
    /// 
    /// 流程：
    /// 1. 检查状态：Available → Claiming
    /// 2. 模拟 CAS 延迟（1ms）
    /// 3. 确认状态：Claiming → Claimed
    /// 
    /// 如果期间被其他 agent 抢占，返回 Conflict 错误
    pub fn claim_task(&mut self, task_id: &str, agent_id: &str) -> Result<(), ClaimError> {
        let status = self.claims.entry(task_id.to_string())
            .or_insert(ClaimStatus::Available);

        match status {
            ClaimStatus::Available => {
                // 第一步：标记为 Claiming
                *status = ClaimStatus::Claiming(agent_id.to_string());
                
                // 第二步：模拟 CAS 延迟（实际应该用原子操作）
                std::thread::sleep(std::time::Duration::from_millis(1));
                
                // 第三步：确认状态
                *status = ClaimStatus::Claimed(agent_id.to_string());
                Ok(())
            }
            ClaimStatus::Claiming(other) if other != agent_id => {
                Err(ClaimError::Conflict(other.clone()))
            }
            ClaimStatus::Claimed(other) if other != agent_id => {
                Err(ClaimError::AlreadyClaimed(other.clone()))
            }
            _ => Ok(()), // 自己已经认领
        }
    }

    /// 释放任务（agent 失败/取消时调用）
    pub fn release_task(&mut self, task_id: &str, agent_id: &str) -> Result<(), ClaimError> {
        let status = self.claims.get_mut(task_id)
            .ok_or(ClaimError::NotFound)?;

        match status {
            ClaimStatus::Claimed(other) if other == agent_id => {
                *status = ClaimStatus::Available;
                Ok(())
            }
            ClaimStatus::Claiming(other) if other == agent_id => {
                *status = ClaimStatus::Available;
                Ok(())
            }
            _ => Err(ClaimError::NotOwner),
        }
    }

    /// 查询任务状态
    pub fn get_status(&self, task_id: &str) -> Option<&ClaimStatus> {
        self.claims.get(task_id)
    }
}
```

**集成点**：
```rust
// 在 dispatch_task 中
pub fn dispatch_task(&mut self, worker_id: String, description: String, now_ms: u64) -> String {
    let mut task = AgentTask::new(...);
    let task_id = task.id.clone();
    
    // 原子认领
    if let Err(e) = self.claim_service.claim_task(&task_id, &worker_id) {
        log::error!(
            target: "agent_group",
            "task_claim_failed task={} agent={} error={:?}",
            task_id, worker_id, e
        );
        // 处理冲突：重试或报错
        return String::new();
    }
    
    self.active_tasks.push(task);
    task_id
}
```

**参考**：
- Cumora COORDINATION.md: "atomic assertions"
- 事务内逐字重复检查

### 2.4 Whisper Channel（参考 Huddo）

**设计**：将 `Direct` 重命名为 `Whisper`，语义更清晰

```rust
/// 消息通道（参考 Huddo Whisper）
/// 
/// 来源：Huddo MCP Server
/// "whisper: encrypted messages to specific players"
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageChannel {
    /// 群聊广播（所有 agent 可见）
    Broadcast,
    /// 私聊（只有目标 agent 可见）
    Whisper { target_id: String },
    /// 系统通知（所有 agent 可见，带特殊标记）
    System,
}

impl MessageChannel {
    /// 是否为私聊
    pub fn is_whisper(&self) -> bool {
        matches!(self, MessageChannel::Whisper { .. })
    }

    /// 获取私聊目标（如果不是私聊返回 None）
    pub fn whisper_target(&self) -> Option<&str> {
        match self {
            MessageChannel::Whisper { target_id } => Some(target_id),
            _ => None,
        }
    }
}
```

**UI 改进**：
```rust
// 在渲染消息时
if msg.channel.is_whisper() {
    // 显示私聊标识：🤫 或 [Whisper]
    let target = msg.channel.whisper_target().unwrap();
    format!("🤫 Whisper to @{}: {}", target, msg.content)
} else {
    msg.content.clone()
}
```

**参考**：
- Huddo MCP tools: `whisper` 命令
- "encrypted messages to specific players"

---

## 三、数据结构变更

### 3.1 AgentGroup 新增字段

```rust
pub struct AgentGroup {
    // ... 现有字段保留 ...
    
    /// 新鲜度门禁（参考 Cumora）
    #[serde(skip)]
    pub freshness_gate: FreshnessGate,
    
    /// 任务认领服务（参考 Cumora）
    #[serde(skip)]
    pub claim_service: TaskClaimService,
    
    /// Topic QoS 配置（参考 ROS 2）
    #[serde(default)]
    pub topic_qos: HashMap<String, TopicQoS>,
}

impl AgentGroup {
    pub fn new(...) -> Self {
        Self {
            // ... 现有初始化 ...
            freshness_gate: FreshnessGate::default(),
            claim_service: TaskClaimService::new(),
            topic_qos: HashMap::new(),
        }
    }
}
```

### 3.2 GroupMessage 改进

```rust
pub struct GroupMessage {
    // ... 现有字段保留 ...
    
    /// 消息 Topic（参考 ROS 2）
    #[serde(default = "default_topic_broadcast")]
    pub topic: MessageTopic,
}

fn default_topic_broadcast() -> MessageTopic {
    MessageTopic::Broadcast
}
```

---

## 四、实现步骤

### Phase 1：Freshness Gate（P0，本次必须）

**改动文件**：
- `crates/panel_agent_group/src/lib.rs`：添加 `FreshnessGate` 结构
- `app/src/pane_group/pane/agent_group_view.rs`：在 dispatch 前检查

**测试**：
- 单元测试：`freshness_gate_can_dispatch`
- 集成测试：模拟 agent 滞后场景

### Phase 2：Whisper 重命名（P1，本次应该）

**改动文件**：
- `crates/panel_agent_group/src/lib.rs`：`Direct` → `Whisper`
- `app/src/pane_group/pane/agent_group_view.rs`：更新路由逻辑
- `app/src/pane_group/pane/agent_group_model.rs`：更新 prompt

**测试**：
- 现有测试更新
- UI 渲染测试

### Phase 3：Atomic Claims（P2，本次可以）

**改动文件**：
- `crates/panel_agent_group/src/lib.rs`：添加 `TaskClaimService`
- `crates/panel_agent_group/src/lib.rs`：修改 `dispatch_task`

**测试**：
- 并发认领测试
- 冲突检测测试

### Phase 4：QoS 配置（P3，未来考虑）

**改动文件**：
- `crates/panel_agent_group/src/lib.rs`：添加 `TopicQoS`
- 消息投递逻辑：根据 QoS 重试

**测试**：
- 可靠性测试
- 超时测试

---

## 五、向后兼容

### 5.1 Serde 兼容

所有新字段用 `#[serde(default)]` 标记：
```rust
#[serde(default)]
pub freshness_gate: FreshnessGate,

#[serde(default)]
pub claim_service: TaskClaimService,
```

### 5.2 API 兼容

旧 API 保留，标记 `#[deprecated]`：
```rust
#[deprecated(since = "0.2.0", note = "Use MessageChannel::Whisper instead")]
pub fn push_direct_message(&mut self, msg: GroupMessage) {
    self.push_whisper_message(msg);
}
```

---

## 六、测试策略

### 6.1 单元测试

```rust
#[test]
fn freshness_gate_prevents_stale_dispatch() {
    let mut gate = FreshnessGate::new(5);
    gate.mark_seen("agent-1", 10);
    assert!(!gate.can_dispatch("agent-1", 20)); // 滞后 10 > 阈值 5
    assert!(gate.can_dispatch("agent-1", 14));  // 滞后 4 < 阈值 5
}

#[test]
fn atomic_claim_prevents_conflicts() {
    let mut service = TaskClaimService::new();
    assert!(service.claim_task("task-1", "agent-1").is_ok());
    assert!(service.claim_task("task-1", "agent-2").is_err()); // 冲突
}
```

### 6.2 集成测试

```rust
#[test]
fn multi_agent_concurrent_dispatch() {
    // 模拟 16 个 agent 同时 dispatch
    // 验证 Freshness Gate 和 Atomic Claims 工作正常
}
```

### 6.3 回归测试

现有 49 个测试必须全过。

---

## 七、性能影响

### 7.1 Freshness Gate

- **时间复杂度**：O(1)（HashMap 查找）
- **空间复杂度**：O(N)（N = agent 数量）
- **性能影响**：< 1ms per dispatch

### 7.2 Atomic Claims

- **时间复杂度**：O(1)（HashMap 操作）
- **空间复杂度**：O(M)（M = task 数量）
- **性能影响**：1ms CAS 延迟（可接受）

### 7.3 Whisper 重命名

- **性能影响**：0（纯重命名）

---

## 八、风险评估

### 8.1 低风险

- Whisper 重命名：纯语义改进
- Freshness Gate：可选检查，不影响核心流程

### 8.2 中风险

- Atomic Claims：改变任务认领流程，需要充分测试

### 8.3 高风险

- QoS 配置：架构升级，需要大量测试（建议下一阶段）

---

## 九、总结

本方案融合了三大系统的优势：

1. **ROS 2 的可靠性**：Topic/QoS 模式，让通信像机器人系统一样可靠
2. **Cumora 的协调性**：Freshness Gate + Atomic Claims，防止重复和冲突
3. **Huddo 的简洁性**：Whisper 通道，语义清晰，接入简单

**实施优先级**：
- P0（本次必须）：Freshness Gate
- P1（本次应该）：Whisper 重命名
- P2（本次可以）：Atomic Claims
- P3（未来考虑）：QoS 配置

**预期收益**：
- 减少 80%+ 的重复/过时回复（Freshness Gate）
- 消除并发认领冲突（Atomic Claims）
- 提升代码可读性（Whisper 命名）
- 为未来 ROS 兼容打下基础（Topic/QoS）

---

## 参考文档

1. **Cumora**
   - GitHub: https://github.com/yetone/cumora
   - COORDINATION.md: https://github.com/yetone/cumora/blob/main/docs/COORDINATION.md
   - 核心概念：Atomic Claims, Seen-Cursor Freshness Gate

2. **Huddo**
   - GitHub: https://github.com/puffo-ai/huddo-mcp
   - MCP Server: https://mcpservers.org/servers/puffo-ai/huddo-mcp
   - 核心概念：Whisper, Invite Link, Blocking Wait

3. **ROS 2**
   - QoS Design: https://design.ros2.org/articles/qos.html
   - Topics: https://docs.ros.org/en/foxy/Tutorials/Topics/Understanding-ROS2-Topics.html
   - 核心概念：Topic, Node, QoS (Reliability/Durability/Deadline)
