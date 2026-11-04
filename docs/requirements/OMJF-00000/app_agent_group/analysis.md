# Agent Group 群聊重构需求分析 — app/agent_group 模块

> 需求 ID：OMJF-00000
> 技术方案：docs/agent-team/REFACTOR_DESIGN.md
> 服务定位：UI 渲染 + 消息路由 + Prompt 构造

## 一、需求理解

### 1.1 核心目标

把"广播 + @ 触发"模式重构为"a2a 定向对话 + 群聊可见"模式，让 agent 像真实团队一样协作。

### 1.2 app/agent_group 模块需要提供的能力

1. **消息路由重构**
   - `dispatch_agent_turn()`：从 330 行简化到 ~120 行
   - `route_channel()`：根据回复里的 @ 目标判定消息通道（Direct / Broadcast）
   - 删除补丁机制：`reply_pushed`、`coordinator_reentries`、`pm_already_spoke`、`coordinator_fallback`、`MAX_RESPONSES_PER_MEMBER`、`MAX_COORDINATOR_REENTRIES`、`mentions_requiring_action`、`is_echo_of_trigger`、`dup_trigger`、`pm_queue_overrun`、`norm()`

2. **Prompt 大幅简化**
   - 删除 `HARD_ROUTING_CONSTRAINTS_COORDINATOR`（491 字符）
   - 删除 `HARD_ROUTING_CONSTRAINTS_WORKER`（125 字符）
   - 删除 `collab.md` overlay 读取（7301 字节）
   - 删除 Worker 通用纪律 fallback（~200 字符）
   - 删除 pm duty 大段 fallback（~300 字符）
   - 新极简 prompt 模板（< 1000 字符，当前 ~2000+）

3. **UI 渲染变更**
   - 群聊时间线：只渲染 Broadcast 消息（现有逻辑不变）
   - Direct 对话折叠摘要：在群聊里显示"architect↔backend(5条)"，点击展开（P1）

4. **上下文注入**
   - `context_for_agent()`：该 agent 的对话上下文（Broadcast 最近 3 条 + Direct 最近 3 条）
   - 不注入 agent 没参与的 Direct 对话

## 二、消息路由重构

### 2.1 dispatch_agent_turn 简化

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

    // 3. 构造 prompt（极简，见第三节）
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
                let channel = route_channel(&mentions, &model);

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

### 2.2 route_channel 路由判定函数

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

### 2.3 删除的代码块

| 行范围 | 内容 | 原因 |
|---|---|---|
| 605~636 | `reply_pushed` CAS + `ack_sent_for_timer` 部分 | a2a 不需要防重复触发 |
| 868~930 | peer 接力段（`coordinator_reentries`、`peers`、`coordinator_fallback`、`next_spoken`） | 替换为 route_channel |
| 790~860 | drain 段（`pm_reentries`、`pm_queue_overrun`、`norm`、`dup_trigger`） | 简化为直接弹一个 |
| 860~920 | `unknown_mentions` push | 不再产生 UnknownMention |

## 三、Prompt 大幅简化

### 3.1 删除项

| 删除项 | 位置 | 字符量 |
|---|---|---|
| `HARD_ROUTING_CONSTRAINTS_COORDINATOR` | :303 | 491 |
| `HARD_ROUTING_CONSTRAINTS_WORKER` | :316 | 125 |
| `collab.md` overlay 读取 | :885 `load_collab_overlay` | 7301 字节 |
| Worker 通用纪律 fallback | :922~931 | ~200 |
| pm duty 大段 fallback | :891~901 | ~300 |
| `md_section` 函数 | :322 | 仅服务于 overlay |
| `load_collab_overlay` / `load_role_overlay` | :356/:368 | 仅服务于 overlay |

### 3.2 新 prompt 模板（极简）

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

### 3.3 context_for_agent（新增）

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

## 四、UI 渲染变更

### 4.1 群聊时间线

只渲染 `messages`（Broadcast）。现有渲染逻辑基本不变——只是 Direct 消息不进 `messages`，所以天然不显示。

### 4.2 Direct 对话折叠摘要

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

## 五、删除清单

| 文件/模块 | 行数 | 处理 |
|---|---|---|
| `docs/agent-team/collab.md` | 79 行 | 删除（prompt 不再读盘） |
| `AGENT_GROUP_ROUTING_STATE_SYNC_DESIGN.md` | - | 删除（旧设计） |
| `escalate_stale_blockers` | model.rs:637 | 删除 |
| `push_unknown_mention` | model.rs:833 | 删除 |
| `unknown_mention_message` | lib.rs:276 | 删除（在 cute_agent_group 层） |

## 六、验证标准

| 验证项 | 方法 |
|---|---|
| 不再重复消息 | 运行后 archive 里无同内容连续 seq |
| 不再 @coordinator | agent 回复里无 @coordinator（prompt 不教了） |
| a2a 对话可见 | 群聊里显示折叠摘要行 |
| 群聊时间线干净 | 只有 Broadcast 消息（用户/结论/系统） |
| 不再中断 | a2a 两人对话自然收敛，无 reentry 上限砍断 |
| prompt 简短 | build_agent_prompt 输出 < 1000 字符（当前 ~2000+） |
| 编译通过 | `cargo check -p cute` |
| 存档兼容 | 旧 archive 加载不 panic，旧消息当 Broadcast |

## 七、依赖服务契约

### 7.1 app/agent_group 依赖 cute_agent_group 的接口

| 接口 | 用途 |
|---|---|
| `GroupMessage::agent_message(sender, content, recipient, timestamp, channel)` | 构造 agent 消息（新增 channel 参数） |
| `AgentGroup::push_message(msg)` | 按 channel 分流投递 |
| `AgentGroup::push_direct_message(msg)` | 投递 Direct 消息 |
| `AgentGroup::direct_context_for(member_id, limit)` | 获取 agent 的 Direct 对话上下文 |
| `AgentGroup::from_archive_json(content)` | 统一加载入口（反序列化 + 归一化） |

### 7.2 app/agent_group 自己实现的接口

| 接口 | 用途 |
|---|---|
| `route_channel()` | 根据回复里的 @ 目标判定消息通道 |
| `build_agent_prompt()` | 构造极简 prompt（不再注入大量约束） |
| `context_for_agent()` | 获取 agent 的上下文（Broadcast + Direct） |
| `render_direct_summaries()` | 渲染 Direct 对话折叠摘要行 |

### 7.3 数据流向

```
用户输入
  ↓
app/agent_group (view 层)
  ↓ dispatch_agent_turn()
  ↓ route_channel() 判定通道
  ↓ GroupMessage::agent_message(..., channel)
  ↓ AgentGroup::push_message(msg)
  
cute_agent_group (数据模型层)
  ↓ push_message 按 channel 分流
  ├─ Broadcast → push_broadcast → messages
  └─ Direct → push_direct_message → direct_conversations
  
app/agent_group (model 层)
  ↓ build_agent_prompt()
  ↓ context_for_agent()
  ↓ AgentGroup::direct_context_for(member_id, limit)
  
app/agent_group (view 层)
  ↓ render_direct_summaries()
  ↓ UI 渲染
```
