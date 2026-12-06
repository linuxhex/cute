# Agent 工作群重新设计方案（参考 OpenBot 架构）

## 核心概念

基于 OpenBot 的设计模式，Agent 工作群应该是：

1. **协作单元** - 类似 Telegram 群组，但用于内部 Agent 协作
2. **消息路由** - 消息可以在群内多个 Agent 之间路由
3. **角色分工** - 每个 Agent 在群中有特定角色（coordinator, worker, reviewer等）
4. **会话隔离** - 每个群有独立的消息历史和上下文

## 架构设计

```
┌─────────────────────────────────────┐
│     Right Panel (工作群列表)         │
├─────────────────────────────────────┤
│ 📋 项目开发组 (5成员)    [最后活跃]  │
│ 📋 产品设计组 (3成员)    [2小时前]   │
│ 📋 测试验证组 (4成员)    [昨天]      │
│                                     │
│ [+ 创建新群]                         │
└─────────────────────────────────────┘
          │ 点击群
          ▼
┌─────────────────────────────────────┐
│     Group Conversation View         │
├─────────────────────────────────────┤
│ 👥 项目开发组                        │
│    PM, Architect, Developer...      │
├─────────────────────────────────────┤
│ [消息历史区域]                       │
│                                      │
│ 💬 User: 帮我实现登录功能            │
│ 🤖 PM: 已分配给 Developer           │
│ 🤖 Dev: 正在实现中...               │
│                                      │
├─────────────────────────────────────┤
│ [输入框]                             │
└─────────────────────────────────────┘
```

## 数据模型

### AgentGroup (群)
```rust
pub struct AgentGroup {
    pub id: String,              // 唯一标识
    pub name: String,            // 群名称
    pub description: String,     // 描述
    pub members: HashMap<String, GroupMember>,  // 成员映射
    pub messages: Vec<GroupMessage>,            // 消息历史
    pub coordinator_id: String,  // 协调者 ID
    pub created_at: u64,
    pub last_active: u64,
}
```

### GroupMember (成员)
```rust
pub struct GroupMember {
    pub member_id: String,       // Agent ID
    pub name: String,            // 显示名称
    pub role: AgentRole,         // 角色
    pub status: MemberStatus,    // 状态
}

pub enum AgentRole {
    Coordinator,  // 协调者（PM）
    Worker,       // 执行者（Developer）
    Reviewer,     // 审查者
    Observer,     // 观察者
}
```

### GroupMessage (消息)
```rust
pub struct GroupMessage {
    pub id: String,
    pub sender_id: String,       // 发送者 ID
    pub content: String,         // 内容
    pub timestamp: u64,
    pub message_type: MessageType,
}
```

## 实现步骤

### Phase 1: 核心数据结构（已完成部分）
✅ `crates/panel_agent_group/src/lib.rs` - 已有基础模型
✅ `app/src/pane_group/pane/agent_group_model.rs` - 运行时模型

### Phase 2: UI 实现（当前重点）
需要完成：
1. ✅ 右侧面板群列表显示
2. ⏳ 创建群模态框
3. ⏳ 群对话视图
4. ⏳ 群设置面板

### Phase 3: 消息路由（参考 OpenBot dispatcher）
需要实现：
1. 消息分发器
2. Agent 路由器
3. 命令处理器

## 与 OpenBot 的对应关系

| OpenBot 概念 | Panel 工作群对应 |
|-------------|----------------|
| Telegram Group | AgentGroup |
| Bot Commands | 群内命令 (/assign, /status) |
| Agent Router | 内部消息路由 |
| Chat History | GroupMessage 列表 |
| Admin Users | Coordinator 角色 |

## 关键差异

1. **平台不同**：OpenBot 是外部 Telegram Bot，Panel 工作群是内部协作
2. **交互方式**：OpenBot 通过 Telegram API，Panel 通过本地 UI
3. **持久化**：OpenBot 可能用数据库，Panel 用本地 JSON

## 实施建议

基于 OpenBot 的成功经验：
1. **简化起步** - 先实现基本的群创建和消息显示
2. **渐进增强** - 再添加路由、命令等高级功能
3. **配置驱动** - 允许用户自定义群行为
4. **权限控制** - 区分 coordinator 和普通成员

---

下一步：我会按照这个设计重新完善实现。
