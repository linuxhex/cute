# Agent Team 群聊全面重构技术方案

> 需求：把"广播 + @ 触发"模式重构为"a2a 定向对话 + 群聊可见"模式。
> 让 agent 像真实团队：两人私聊讨论、有结论群发汇报、用户看到折叠摘要。

## 一、现状分析

### 1.1 当前架构

**消息模型**：所有 agent 共享一个 `AgentGroup.messages: Vec<GroupMessage>` 消息流。每条消息 `recipient_id = "all"`（群发）。agent 回复进群聊时间线，靠回复里的 @ 触发其他 agent。

**触发链**：用户消息 → pm dispatch → pm 回复 push 进群 → 解析回复里的 @ → 被提及者 dispatch → 各自回复 push 进群 → 再解析 @ → 树形扇出。

**prompt**：每个 agent 注入"最近 3 条群消息" + 全员状态快照 + 大量硬约束（`HARD_ROUTING_CONSTRAINTS`、`collab.md` overlay、Worker 通用纪律）。

### 1.2 问题根因

| 问题 | 根因 |
|---|---|
| 重复消息（pm 同内容发 2~4 遍） | 广播扇出：pm 回复进群 → 多个 worker 各自回复 → 各自 @ pm → pm 被重复 dispatch |
| @coordinator 残留 | prompt 里教 agent @coordinator（成员名是 pm，解析不到） |
| 聊天中断 | @ 触发链树形扇出，深了被 `MAX_COORDINATOR_REENTRIES` 砍断 |
| UnknownMention 刷屏 | agent 回复里非 @ 的文本被误解析为 mention |
| prompt 太重 | 为防广播风暴堆了大量约束（491+125 字符硬约束 + 79 行 collab.md + Worker 纪律） |
| 协作变差 | 所有事都在大群里说，上下文互相污染，agent 被约束绑死 |

### 1.3 当前代码规模

| 文件 | 行数 | 重构涉及 |
|---|---|---|
| `app/src/pane_group/pane/agent_group_view.rs` | 2526 | dispatch 重构 + UI 渲染 + 删补丁 |
| `app/src/pane_group/pane/agent_group_model.rs` | 2538 | prompt 简化 + 消息路由辅助 |
| `crates/panel_agent_group/src/lib.rs` | 2276 | 数据模型 + 消息路由 |
| `crates/panel_agent_group/src/scaleout.rs` | 251 | **删除** |
| `crates/panel_agent_group/src/blocker.rs` | 241 | **删除**（view 层 0 引用） |

### 1.4 要删除的补丁机制（27 处引用）

```
reply_pushed              — per-dispatch CAS，a2a 一对一不需要
coordinator_reentries     — 不存在多 worker 并行 fallback
pm_already_spoke          — 死变量
coordinator_fallback      — a2a 不需要兜底
MAX_RESPONSES_PER_MEMBER  — a2a 天然不扇出
MAX_COORDINATOR_REENTRIES — a2a 两人对话自然收敛
mentions_requiring_action — 死代码（零调用方）
is_echo_of_trigger        — a2a 不需要复读检测
dup_trigger / pm_queue_overrun / norm() — drain 复杂去重
```

保留的机制：
```
pending_turns       — 成员忙时排队（a2a 也需要）
inflight_semaphore  — 并发上限
cancelled           — Stop 本轮
ack 3s 定时器        — 简化：只在用户回合发
push_message 5s 去重 — 最后防线，防 bug 回归
```

## 二、目标架构

### 2.1 消息双通道

```
通道 1：Direct（a2a 定向，默认）
  - agent A 回复里 @B → 消息只投递给 B
  - 不进群聊时间线（AgentGroup.messages）
  - 进 direct_conversations 对话表
  - B 的回合 trigger = 这条 Direct 消息

通道 2：Broadcast（群发，显式）
  - 用户消息、agent 回复用户、@all、系统消息
  - 进群聊时间线（AgentGroup.messages）
  - 所有人可见，UI 渲染为气泡
```

### 2.2 路由判定

agent 回复拿到后，解析 @ 目标：

```
解析 reply 里的 @ 目标（parse_mentions）
  ├─ 0 个 @  → Broadcast（结论/汇报/回复用户）
  ├─ 1 个 @  → Direct 给那个人（a2a 定向）
  ├─ 2+ 个 @ → Broadcast（多目标=群发，避免扇出）
  └─ @all    → Broadcast
```

**@ 即定向**：agent 在回复里 @ 某人 = 系统判定 Direct 给那个人。

### 2.3 上下文注入

每个 agent 的 prompt 只注入**自己参与的对话**：

```
agent X 的上下文 =
  Broadcast 消息（全部，按时间序，最近 N 条）
  + Direct 消息（X 参与的，按时间序，最近 N 条）
  + 不注入 X 没参与的 Direct 对话
```

## 三、数据结构变更

### 3.1 GroupMessage 增加 channel（crates/panel_agent_group/src/lib.rs:162）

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

构造函数变更：
- `user_message` / `user_message_with_images` → `channel: Broadcast`（用户消息总是群发）
- `agent_message` → 新增参数 `channel: MessageChannel`
- `system_message` → `channel: Broadcast`
- `unknown_mention_message` → **删除**（不再产生 UnknownMention）
- `task_dispatch_message` → `channel: Direct`（任务分派是 a2a）

### 3.2 AgentGroup 增加 direct_conversations（crates/panel_agent_group/src/lib.rs:338）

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

新增方法：

```rust
impl AgentGroup {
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
}
```

### 3.3 push_message 分通道（crates/panel_agent_group/src/lib.rs:590）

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

## 四、消息路由重构（agent_group_view.rs）

### 4.1 dispatch_agent_turn 简化

**当前**（586~920，330 行）：dispatch → CLI → 回复进群 → 解析 @ → 扇出多个 peer → drain 排队 → reentry 计数 → fallback

**重构后**（预估 ~120 行）：

```rust
fn dispatch_agent_turn(
    &mut self,
    recipient: String,
    trigger: String,
    depth: usize,
    ctx: &mut ViewContext<Self>,
) {
    // 1. 成员忙则排队
    if already_busy {
        self.pending_turns.entry(recipient).or_default()
            .push(trigger);
        return;
    }

    // 2. 标记 Working，建任务（worker 回合）
    ctx.update_model(&self.model, |m, _| {
        m.set_member_status(&recipient, AgentStatus::Working);
    });

    // 3. 构造 prompt（极简，见第五节）
    let prompt = model.build_agent_prompt(&recipient, &trigger);

    // 4. ack 3s（仅 depth==0）
    if depth == 0 { /* ack 定时器，同现有 */ }

    // 5. spawn CLI
    ctx.spawn(
        async move { run_agent_cli(...).await },
        move |me, outcome, ctx| {
            // 6. 回写状态
            ctx.update_model(&model_handle, |m, _| {
                m.close_task_with_handoff(...);
            });

            // 7. 路由判定
            if let Some(reply) = &outcome.text {
                let mentions = parse_mentions(reply);
                let channel = route_channel(&mentions);

                match channel {
                    MessageChannel::Direct(target_id) => {
                        // a2a：只投递给 target，不进群聊
                        ctx.update_model(&me.model, |m, _| {
                            m.group.push_direct_message(
                                GroupMessage::agent_message(
                                    recipient.clone(), reply.clone(),
                                    target_id.clone(), now_ms(),
                                    MessageChannel::Direct,
                                )
                            );
                        });
                        // 触发 target 的回合（trigger = 这条 Direct 消息）
                        me.dispatch_agent_turn(target_id, reply.clone(), depth + 1, ctx);
                    }
                    MessageChannel::Broadcast => {
                        // 群发：进群聊时间线
                        ctx.update_model(&me.model, |m, _| {
                            m.push_agent_reply(&recipient, reply.clone());
                        });
                        // 不再扇出——群发是结论，不触发别人
                    }
                }
            }

            // 8. drain 排队（简化：直接弹一个）
            if let Some(queue) = me.pending_turns.remove(&recipient) {
                if let Some(queued_trigger) = queue.first() {
                    me.dispatch_agent_turn(
                        recipient.clone(), queued_trigger.clone(),
                        depth, ctx,
                    );
                }
            }
        },
    );
}
```

### 4.2 route_channel 路由判定函数

```rust
/// 根据回复里的 @ 目标判定消息通道。
fn route_channel(mentions: &[String], model: &AgentGroupModel) -> MessageChannel {
    // 解析 @ 目标为 member_id
    let targets: Vec<String> = mentions.iter()
        .filter_map(|name| model.resolve_recipient(name))
        .filter(|id| id != &model.coordinator_id()) // pm 收到的是群发结论
        .collect();

    match targets.len() {
        0 => MessageChannel::Broadcast,   // 没 @ = 结论/汇报
        1 => MessageChannel::Direct(targets[0].clone()), // 1 个 @ = a2a
        _ => MessageChannel::Broadcast,   // 2+ @ = 群发
    }
}
```

### 4.3 删除的代码块

| 行范围 | 内容 | 原因 |
|---|---|---|
| 605~636 | `reply_pushed` CAS + `ack_sent_for_timer` 部分 | a2a 不需要防重复触发 |
| 868~930 | peer 接力段（`coordinator_reentries`、`peers`、`coordinator_fallback`、`next_spoken`） | 替换为 route_channel |
| 790~860 | drain 段（`pm_reentries`、`pm_queue_overrun`、`norm`、`dup_trigger`） | 简化为直接弹一个 |
| 860~920 | `unknown_mentions` push | 不再产生 UnknownMention |

## 五、Prompt 大幅简化（agent_group_model.rs）

### 5.1 删除

| 删除项 | 位置 | 字符量 |
|---|---|---|
| `HARD_ROUTING_CONSTRAINTS_COORDINATOR` | :303 | 491 |
| `HARD_ROUTING_CONSTRAINTS_WORKER` | :316 | 125 |
| `collab.md` overlay 读取 | :885 `load_collab_overlay` | 7301 字节 |
| Worker 通用纪律 fallback | :922~931 | ~200 |
| pm duty 大段 fallback | :891~901 | ~300 |
| `md_section` 函数 | :322 | 仅服务于 overlay |
| `load_collab_overlay` / `load_role_overlay` | :356/:368 | 仅服务于 overlay |

### 5.2 新 prompt 模板（极简）

```rust
fn build_agent_prompt(&self, recipient_id: &str, trigger: &str) -> String {
    let member = self.group.find_member_by_id(recipient_id);
    let name = member.map(|m| m.name.clone()).unwrap_or_default();
    let role_label = member.map(|m| match m.role {
        AgentRole::Coordinator => "pm（项目经理）".to_string(),
        AgentRole::Worker => {
            let base = role_base_of(&m.name);
            TEAM_WORKERS.iter()
                .find(|(n, _, _, _)| *n == base)
                .map(|(_, title, duty, _)| format!("{title}：{duty}"))
                .unwrap_or_default()
        }
    }).unwrap_or_default();

    // 群成员列表（名字 + 一句话职责）
    let members: String = self.group.members.values()
        .map(|m| format!("- {}：{}", m.name, duty_brief(m)))
        .collect::<Vec<_>>().join("\n");

    // 该 agent 的上下文：Broadcast 最近 3 条 + 自己参与的 Direct 最近 3 条
    let context = self.context_for_agent(recipient_id, 3);

    format!(
        "你是 {name}（{role_label}）。\n\n\
         群成员：\n{members}\n\n\
         对话记录：\n{context}\n\n\
         最新消息：{trigger}\n\n\
         请以 {name} 的身份回复。",
    )
}
```

**不教**：@ 格式、SPAWN 契约、防广播、FYI 语义、收口规则、Worker 纪律——让 agent 自然对话。

### 5.3 context_for_agent（新增）

```rust
/// 该 agent 的对话上下文：Broadcast 最近 N 条 + 自己参与的 Direct 最近 N 条。
fn context_for_agent(&self, member_id: &str, n: usize) -> String {
    let mut lines = Vec::new();

    // Broadcast：群聊时间线最近 N 条
    let broadcast: Vec<&GroupMessage> = self.group.messages.iter()
        .rev().take(n).collect::<Vec<_>>().into_iter().rev().collect();
    for m in broadcast {
        lines.push(format!("{}：{}", sender_label(&m.sender), m.content.chars().take(200).collect::<String>()));
    }

    // Direct：自己参与的最近 N 条
    let direct = self.group.direct_context_for(member_id, n);
    for m in direct {
        lines.push(format!("[私聊] {}→{}：{}", sender_label(&m.sender),
            m.recipient_id, m.content.chars().take(200).collect::<String>()));
    }

    lines.join("\n")
}
```

## 六、UI 渲染变更（agent_group_view.rs render）

### 6.1 群聊时间线

只渲染 `messages`（Broadcast）。现有渲染逻辑基本不变——只是 Direct 消息不进 `messages`，所以天然不显示。

### 6.2 Direct 对话折叠摘要

在群聊时间线里，Broadcast 消息之间插入 Direct 对话摘要行：

```rust
/// 渲染 Direct 对话摘要行。
fn render_direct_summaries(&self, model: &AgentGroupModel) -> Vec<Box<dyn Element>> {
    model.group.direct_conversations.iter()
        .filter(|(_, msgs)| !msgs.is_empty())
        .map(|(key, msgs)| {
            let (a, b) = parse_conversation_key(key);
            let last = msgs.last().unwrap();
            format!("💬 {} ↔ {}（{} 条，最新：{}...）",
                model.member_name(&a), model.member_name(&b),
                msgs.len(), last.content.chars().take(30).collect::<String>())
        })
        .collect()
}
```

点击摘要行展开 Direct 对话细节（P1，先做折叠行，展开后续）。

## 七、删除清单

| 文件/模块 | 行数 | 处理 |
|---|---|---|
| `crates/panel_agent_group/src/blocker.rs` | 241 | 删除文件 |
| `crates/panel_agent_group/src/scaleout.rs` | 251 | 删除文件（`role_base_of` 迁到 lib.rs） |
| `docs/agent-team/collab.md` | 79 行 | 删除（prompt 不再读盘） |
| `AGENT_GROUP_ROUTING_STATE_SYNC_DESIGN.md` | - | 删除（旧设计） |
| `AgentGroup.open_blockers` 字段 | lib.rs:364 | 删除 |
| `AgentGroup.active_tasks` 相关 | lib.rs:361+ | 保留（task 机制简化但保留） |
| `observe_message_for_blockers` | lib.rs:930 | 删除 |
| `escalate_stale_blockers` | model.rs:637 | 删除 |
| `push_unknown_mention` | model.rs:833 | 删除 |
| `unknown_mention_message` | lib.rs:276 | 删除 |

## 八、存档兼容（normalize_legacy）

旧存档加载时：
- `channel` 字段缺失 → serde default = `Broadcast`（所有旧消息当群发）
- `direct_conversations` 缺失 → serde default = 空 HashMap
- `open_blockers` 缺失 → serde default = 空（字段删除后旧 JSON 里有的会被忽略）
- 不需要数据迁移逻辑——serde default 自动兜底

## 九、实现步骤

| 步骤 | 内容 | 文件 | 预估改动 |
|---|---|---|---|
| 1 | GroupMessage 加 channel + 构造函数 | lib.rs | +30 行 |
| 2 | AgentGroup 加 direct_conversations + push_direct_message + direct_context_for | lib.rs | +60 行 |
| 3 | push_message 分通道 | lib.rs | 改 ~20 行 |
| 4 | 删除 blocker.rs + scaleout.rs（role_base_of 迁移） | crate | -492 行 |
| 5 | 删除 open_blockers / observe_message_for_blockers / unknown_mention | lib.rs + model.rs | -100 行 |
| 6 | prompt 极简重写 | model.rs | -800 行（删约束）+50 行（新模板） |
| 7 | dispatch_agent_turn 重写（route_channel） | view.rs | -200 行 +120 行 |
| 8 | 删除补丁机制（reply_pushed/reentries/fallback/drain 复杂逻辑） | view.rs | -150 行 |
| 9 | UI：Direct 对话折叠摘要 | view.rs | +40 行 |
| 10 | 编译 + 修复 call site + 推演验证 | 全局 | - |

**预估净减约 1500 行代码。**

## 十、验证标准

| 验证项 | 方法 |
|---|---|
| 不再重复消息 | 运行后 archive 里无同内容连续 seq |
| 不再 @coordinator | agent 回复里无 @coordinator（prompt 不教了） |
| a2a 对话可见 | 群聊里显示折叠摘要行 |
| 群聊时间线干净 | 只有 Broadcast 消息（用户/结论/系统） |
| 不再中断 | a2a 两人对话自然收敛，无 reentry 上限砍断 |
| prompt 简短 | build_agent_prompt 输出 < 1000 字符（当前 ~2000+） |
| 编译通过 | cargo check -p panel + cargo check -p panel_agent_group |
| 存档兼容 | 旧 archive 加载不 panic，旧消息当 Broadcast |
