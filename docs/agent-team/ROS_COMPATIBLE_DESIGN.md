# Agent Group 通信架构重构设计

> 融合 ROS pub/sub + Cumora 协调 + Huddo 极简主义

## 一、设计目标

1. **ROS 兼容**：借鉴 ROS Topic/Node/QoS 模式，让 agent 通信像机器人系统一样可靠
2. **Cumora 协调**：引入 Atomic Claims + Freshness Gate，防止重复和过时回复
3. **Huddo 极简**：保留 Whisper/Direct 通道，简化 agent 接入
4. **向后兼容**：保持现有 API 稳定，渐进式重构

## 二、核心概念映射

### 2.1 ROS → Agent Group

| ROS 概念 | Agent Group 对应 | 说明 |
|---------|----------------|------|
| **Node** | Agent（成员） | 独立的计算单元，有自己的状态和上下文 |
| **Topic** | MessageChannel | 命名通道：`broadcast` / `direct:{agent_id}` |
| **Publisher** | 消息发送方 | agent 向 topic 发布消息 |
| **Subscriber** | 消息接收方 | agent 订阅感兴趣的 topic |
| **QoS** | DeliveryGuarantees | 可靠性、持久性、截止时间 |
| **Service** | TaskClaim API | 请求/响应模式，用于原子任务认领 |
| **Action** | LongRunningTask | 长期任务 + 进度反馈 |

### 2.2 通信模式

```
ROS Topic 模式：
  /broadcast      → 群聊时间线（所有 agent 订阅）
  /direct/{id}    → a2a 私聊（只有目标 agent 订阅）
  /system         → 系统通知（所有 agent 订阅）

QoS 配置：
  - Reliability: Reliable（必须送达）
  - Durability: TransientLocal（新订阅者能收到最近消息）
  - Deadline: 600s（超时告警）
```

## 三、新增核心机制

### 3.1 Freshness Gate（新鲜度门禁）

**问题**：agent 基于过时上下文做出重复或冲突的回复
**方案**：dispatch 前检查 agent 是否看到最新状态

```rust
pub struct FreshnessGate {
    /// agent 上次看到的消息 seq
    last_seen_seq: HashMap<String, u64>,
    /// 新鲜度阈值：落后超过此值必须刷新
    threshold: u64,
}

impl FreshnessGate {
    /// 检查 agent 是否可以 dispatch
    pub fn can_dispatch(&self, agent_id: &str, current_seq: u64) -> bool {
        let last_seen = self.last_seen_seq.get(agent_id).copied().unwrap_or(0);
        current_seq.saturating_sub(last_seen) < self.threshold
    }

    /// 更新 agent 的 seen seq
    pub fn mark_seen(&mut self, agent_id: &str, seq: u64) {
        self.last_seen_seq.insert(agent_id.to_string(), seq);
    }

    /// 强制刷新：重置为当前 seq
    pub fn force_refresh(&mut self, agent_id: &str, current_seq: u64) {
        self.mark_seen(agent_id, current_seq);
    }
}
```

### 3.2 Atomic Task Claims（原子任务认领）

**问题**：并发场景下多个 agent 同时认领同一任务
**方案**：用 CAS（Compare-And-Swap）操作保证原子性

```rust
pub enum ClaimStatus {
    Available,      // 可认领
    Claiming(String), // 正在认领（agent_id）
    Claimed(String),  // 已认领（agent_id）
}

pub struct TaskClaimService {
    claims: HashMap<String, ClaimStatus>,
}

impl TaskClaimService {
    /// 原子认领任务（乐观锁）
    pub fn claim_task(&mut self, task_id: &str, agent_id: &str) -> Result<(), ClaimError> {
        let status = self.claims.entry(task_id.to_string())
            .or_insert(ClaimStatus::Available);

        match status {
            ClaimStatus::Available => {
                *status = ClaimStatus::Claiming(agent_id.to_string());
                // 模拟 CAS 延迟（实际应该用原子操作）
                std::thread::sleep(std::time::Duration::from_millis(1));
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

    /// 释放任务
    pub fn release_task(&mut self, task_id: &str, agent_id: &str) -> Result<(), ClaimError> {
        let status = self.claims.get_mut(task_id)
            .ok_or(ClaimError::NotFound)?;

        match status {
            ClaimStatus::Claimed(other) if other == agent_id => {
                *status = ClaimStatus::Available;
                Ok(())
            }
            _ => Err(ClaimError::NotOwner),
        }
    }
}
```

### 3.3 Whisper Channel（私聊通道）

**借鉴 Huddo**：Direct 通道重命名为 Whisper，更直观

```rust
pub enum MessageChannel {
    /// 群聊广播（所有 agent 可见）
    Broadcast,
    /// 私聊（只有目标 agent 可见）
    Whisper { target_id: String },
    /// 系统通知（所有 agent 可见，带特殊标记）
    System,
}
```

## 四、架构重构步骤

### Phase 1：数据模型升级（已完成 ✅）
- [x] 添加 `MessageChannel` 枚举
- [x] 添加 `direct_conversations` 字段
- [x] 实现 `push_direct_message` 方法

### Phase 2：Freshness Gate（进行中 🚧）
- [ ] 实现 `FreshnessGate` 结构
- [ ] 在 `dispatch_agent_turn` 前检查新鲜度
- [ ] 过时则强制刷新上下文

### Phase 3：Atomic Claims（待做 ⏳）
- [ ] 实现 `TaskClaimService`
- [ ] 替换现有 `dispatch_task` 为原子认领
- [ ] 添加冲突检测和重试逻辑

### Phase 4：Whisper 通道（待做 ⏳）
- [ ] 重命名 `Direct` 为 `Whisper`
- [ ] UI 显示私聊标识
- [ ] 添加 whisper 历史记录

### Phase 5：QoS 配置（待做 ⏳）
- [ ] 定义 `DeliveryGuarantees` 枚举
- [ ] 为不同 channel 配置不同 QoS
- [ ] 添加超时和重试机制

### Phase 6：ROS 兼容层（可选 🔮）
- [ ] 实现 ROS 2 DDS 桥接
- [ ] 让外部 ROS node 能订阅 agent 消息
- [ ] 支持 ROS topic 命名空间

## 五、实现优先级

1. **P0（本次必须）**：Freshness Gate
   - 防止过时回复，立即见效
   - 改动小，风险低

2. **P1（本次应该）**：Whisper 重命名
   - 语义更清晰
   - UI 改进明显

3. **P2（本次可以）**：Atomic Claims
   - 并发安全提升
   - 但当前场景并发不高

4. **P3（未来考虑）**：QoS + ROS 兼容
   - 架构升级
   - 需要大量测试

## 六、测试策略

1. **单元测试**：每个新机制独立测试
2. **集成测试**：多 agent 并发场景
3. **压力测试**：16 agent 同时 dispatch
4. **回归测试**：现有 49 个测试必须全过

## 七、向后兼容

- 所有新字段用 `#[serde(default)]` 标记
- 旧 API 保留，标记 `#[deprecated]`
- 提供迁移脚本（如果需要）
