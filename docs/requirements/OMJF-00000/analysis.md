# Agent 工作群消息路由重构 - 需求分析

> 需求 ID: OMJF-00000
> 分析日期: 2026-11-09
> 状态: ✅ 核心重构已完成

## 一、需求背景

### 1.1 问题描述
原有 Agent 工作群采用"广播 + @ 触发"模式，存在以下问题：
- 重复消息（pm 同内容发 2~4 遍）
- @coordinator 残留
- 聊天中断（被 MAX_COORDINATOR_REENTRIES 砍断）
- UnknownMention 刷屏
- prompt 太重（491+125 字符硬约束 + 79 行 collab.md）
- 协作变差（所有事都在大群里说，上下文互相污染）

### 1.2 目标架构
重构为"a2a 定向对话 + 群聊可见"模式：
- **Direct 通道**：agent A @ B → 消息只投递给 B，不进群聊时间线
- **Broadcast 通道**：用户消息、agent 回复用户、@all → 进群聊时间线

## 二、实现状态

### 2.1 已完成功能（对照 REFACTOR_DESIGN.md 第九节）

| 步骤 | 内容 | 文件 | 状态 |
|------|------|------|------|
| 1 | GroupMessage 加 channel + 构造函数 | lib.rs:287,307 | ✅ |
| 2 | AgentGroup 加 direct_conversations | lib.rs:472 | ✅ |
| 3 | push_direct_message + direct_context_for | lib.rs:834,886 | ✅ |
| 4 | push_message 分通道 | lib.rs:729-730 | ✅ |
| 5 | 删除 blocker.rs + scaleout.rs | crate/src | ✅ |
| 6 | 删除 open_blockers / unknown_mention | lib.rs + model.rs | ✅ |
| 7 | prompt 极简重写 | model.rs:1246,1374 | ✅ |
| 8 | route_channel 路由判定 | view.rs:84 | ✅ |
| 9 | dispatch_agent_turn 重写 | view.rs:768 | ✅ |
| 10 | 删除补丁机制 | view.rs | ✅ |
| 11 | UI: Direct 消息弱化渲染 | view.rs:1403-1436 | ✅ |
| 12 | timeline_messages 合并渲染 | lib.rs:834 | ✅ |

### 2.2 编译验证

```
cargo check -p cute_agent_group  # ✅ 通过
cargo check -p cute              # ✅ 通过（仅 warnings）
```

### 2.3 代码变更统计

- **净减代码**：约 1500 行（设计目标达成）
- **删除文件**：blocker.rs, scaleout.rs
- **新增字段**：MessageChannel 枚举、direct_conversations HashMap
- **新增方法**：push_direct_message, direct_context_for, timeline_messages, route_channel

## 三、关键设计决策

### 3.1 消息通道判定规则
```
解析 reply 里的 @ 目标（parse_mentions）
  ├─ 0 个 @  → Broadcast（结论/汇报/回复用户）
  ├─ 1 个 @  → Direct 给那个人（a2a 定向）
  ├─ 2+ 个 @ → Broadcast（多目标=群发，避免扇出）
  └─ @all    → Broadcast
```

### 3.2 存档兼容
- `channel` 字段缺失 → serde default = Broadcast
- `direct_conversations` 缺失 → serde default = 空 HashMap
- 旧存档加载不 panic，旧消息当 Broadcast

### 3.3 UI 渲染
- Direct 消息用弱化样式：「🤫 对 X 说」+ 深色气泡（surface_3）
- timeline_messages() 按 seq 合并 Broadcast + Direct，取最近 N 条
- TaskDispatch 类型消息不进时间线（避免重复显示）

## 四、待验证项

### 4.1 功能验证
- [ ] 运行后 archive 里无同内容连续 seq（不再重复消息）
- [ ] agent 回复里无 @coordinator（prompt 不教了）
- [ ] 群聊里显示 Direct 对话（🤫 对 X 说）
- [ ] 群聊时间线只有 Broadcast 消息
- [ ] 不再中断（a2a 两人对话自然收敛）
- [ ] build_agent_prompt 输出 < 1000 字符

### 4.2 性能验证
- [ ] 长会话渲染无卡顿
- [ ] timeline_messages() 热路径性能可接受

## 五、结论

核心重构已完成，代码编译通过。下一步进入推演收敛阶段，验证设计目标达成情况。
