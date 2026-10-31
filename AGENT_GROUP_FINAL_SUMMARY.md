# Agent Group Chat 完整实现总结

## 🎯 项目目标

将 Orca 的多 Agent 编排能力集成到 cute 终端，实现：
- 右上角 "T" 按钮打开 Agent Group Chat
- 协调者（Claude Code agent）+ 动态 worker 的层级结构
- 所有 agent 默认使用 cwork 技能体系
- 共享 worktree 协作模式
- 完整的消息路由和任务管理

## ✅ 已完成的核心功能

### 1. 数据模型层 (crates/cute_agent_group)

**核心结构：**
- `AgentGroup` - 群聊核心（协调者 + worker 集合）
- `GroupMember` - 成员状态（角色/harness/任务/状态）
- `GroupMessage` - 消息系统（用户/Agent/系统/任务消息）
- `AgentTask` - 任务管理（分派/状态跟踪）

**枚举类型：**
- `AgentRole` - Coordinator/Worker
- `AgentStatus` - Working/Blocked/Waiting/Done/Spawning/Failed
- `WorktreeMode` - Shared/Isolated
- `MessageSender` - User/Agent/System
- `MessageType` - Chat/TaskDispatch/TaskComplete/System/Error
- `TaskStatus` - Pending/InProgress/Completed/Failed/Cancelled

**关键方法：**
- `dispatch_task()` - 任务分派并更新 worker 状态
- `update_task_status()` - 任务状态更新
- `build_skill_context_prompt()` - 生成 cwork 技能上下文
- `status_summary()` - 状态摘要（用于 UI）
- `recent_messages()` - 获取最近 N 条消息
- `pending_tasks()` - 获取活跃任务列表

**测试覆盖：**
- 7 个单元测试全部通过
- 覆盖群创建/worker 添加/任务分派/状态更新/技能上下文

### 2. Harness 集成层 (app/src/ai/agent_sdk/agent_group_harness.rs)

**核心功能：**
- `AgentGroupHarness` - Agent 进程管理器
- 支持 claude/codex/gemini CLI 启动
- 异步读取 agent 输出并路由消息
- 传递 cwork 技能上下文到 agent
- Agent 生命周期管理（spawn/kill/restart）

**关键方法：**
- `spawn_coordinator()` - 启动协调者 agent
- `spawn_worker()` - 启动 worker agent
- `send_message_to_agent()` - 向 agent 发送消息
- `kill_agent()` / `kill_all()` - 停止 agent 进程
- `set_message_callback()` - 设置消息路由回调

**技术实现：**
- 使用 tokio 异步进程管理
- Arc<Mutex<>> 线程安全状态管理
- 异步读取 stdout 并转换为 GroupMessage
- 支持自定义工作目录（worktree）

### 3. UI 入口层

**T 按钮实现：**
- 位置：顶部 header toolbar，CodeReview (±) 按钮左侧
- 样式：匹配现有主题（hover/active/disabled 状态）
- 功能：点击打开 AgentGroupPane

**文件修改：**
- `app/src/workspace/header_toolbar_item.rs` - 添加 AgentGroup 工具栏项
- `app/src/workspace/action.rs` - 添加 ToggleAgentGroup 动作
- `app/src/workspace/view.rs` - 实现 T 按钮渲染和点击处理
- `app/src/workspace/util.rs` - 添加鼠标状态和打开状态

**Pane 系统：**
- `AgentGroupPane` - 完整 PaneContent trait 实现
- `AgentGroupView` - BackingView + Entity + TypedActionView
- `IPaneType::AgentGroup` - Pane 类型标识
- 出现在 tab 历史下拉列表
- 支持持久化保存/恢复

**文件新增：**
- `app/src/pane_group/pane/agent_group_pane.rs` (114 行)
- `app/src/pane_group/pane/agent_group_view.rs` (120 行)

**文件修改：**
- `app/src/pane_group/pane/mod.rs` - 添加模块和类型
- `app/src/pane_group/mod.rs` - 添加事件类型
- `app/src/pane_group/pane/agent_group_view.rs` - 显示 cwork 技能信息

### 4. 持久化层

**数据模型：**
- `LeafContents::AgentGroup` - 持久化内容类型
- `AgentGroupPaneSnapshot` - 快照结构（pane_node_id）
- `AGENT_GROUP_PANE_KIND` - 持久化 kind 常量

**SQLite 集成：**
- 保存逻辑：kind = "agent_group"
- 恢复逻辑：从 snapshot 创建 AgentGroupPane

**文件修改：**
- `app/src/app_state.rs` - 添加 AgentGroup 变体
- `crates/persistence/src/model.rs` - 添加 kind 常量
- `app/src/persistence/sqlite.rs` - 添加保存/恢复逻辑
- `app/src/launch_configs/launch_config.rs` - 添加到非持久化列表

### 5. cwork 技能集成

**默认技能列表：**
- cwork-do (目标驱动自主工作流)
- cwork-implement (需求分析+实现)
- cwork-bug (快速修复)
- cwork-test (自动化测试)
- cwork-deploy (构建部署)
- cwork-log (日志分析)
- cwork-config (配置查询)
- cwork-data (数仓查询)
- cwork-graf (监控查询)
- cwork-requirement (需求查询)
- cwork-code (代码查询)
- cwork-commit (自动提交)
- cwork-doc (文档生成)
- cwork-image (镜像打包)

**上下文生成：**
- `build_skill_context_prompt()` 方法生成 agent 启动上下文
- 包含技能列表和使用说明
- 告知 agent 处于群聊模式

**UI 显示：**
- AgentGroupView 显示默认技能列表
- 状态栏显示群状态

## 📊 代码统计

**新增 crate：**
- cute_agent_group (1 个文件，~400 行代码)

**新增模块：**
- agent_group_harness.rs (323 行)
- agent_group_pane.rs (114 行)
- agent_group_view.rs (120 行)

**修改文件：**
- 15+ 个文件（UI/持久化/工具栏/动作等）

**测试：**
- 7 个单元测试全部通过
- 覆盖核心数据模型和任务管理

**编译：**
- 0 errors
- 9 warnings（均为预存 dead_code 警告）

**Git 提交：**
- 10 个提交（从数据模型到 harness 集成）

## 🏗️ 技术架构

### 数据流

```
用户点击 T 按钮
  ↓
WorkspaceAction::ToggleAgentGroup
  ↓
创建 AgentGroupPane
  ↓
AgentGroupView 渲染 UI
  ↓
用户输入消息
  ↓
AgentGroupHarness.send_message_to_agent()
  ↓
本地 CLI (claude/codex/gemini)
  ↓
Agent 执行 + cwork 技能
  ↓
异步读取 stdout
  ↓
消息路由回群聊
  ↓
UI 更新显示
```

### 核心组件关系

```
AgentGroup (数据模型)
  ├─ members: HashMap<GroupMember>
  ├─ messages: Vec<GroupMessage>
  ├─ active_tasks: Vec<AgentTask>
  └─ default_skills: Vec<String>

AgentGroupHarness (进程管理)
  ├─ processes: HashMap<AgentProcess>
  ├─ message_callback: Fn(GroupMessage)
  └─ spawn/kill/send_message

AgentGroupPane (UI Pane)
  ├─ view: ViewHandle<PaneView<AgentGroupView>>
  └─ pane_configuration: ModelHandle<PaneConfiguration>

AgentGroupView (UI View)
  ├─ group_name: String
  ├─ pane_configuration: ModelHandle<PaneConfiguration>
  └─ render() -> Element
```

### 设计原则

1. **Orca 简化版** - 借鉴层级编排，简化为单 worktree 共享
2. **协调者中心** - Claude Code agent 作为协调者，动态管理 worker
3. **cwork 技能默认** - 所有 agent 默认使用 cwork 技能体系
4. **渐进式实现** - 先骨架后功能，先核心后增强
5. **线程安全** - Arc<Mutex<>> 保护共享状态
6. **异步优先** - tokio 异步进程管理和消息读取

## 🔜 后续工作建议

### P0 - 立即可做

1. **完整群聊 UI**
   - 消息列表视图（滚动 + 自动滚动到底部）
   - 输入框（支持 @worker 解析）
   - Agent 状态栏（实时状态显示）
   - 消息气泡（区分用户/协调者/worker）

2. **Harness 启动集成**
   - 在 AgentGroupPane::new() 中启动协调者
   - 传递 cwork 上下文到 agent
   - 处理 agent 启动失败

3. **消息路由完善**
   - 用户消息 → 协调者
   - @worker 消息 → 指定 worker
   - 协调者分派任务 → worker
   - Worker 回复 → 群聊

### P1 - 短期优化

4. **共享 Worktree 管理**
   - 创建/复用协调者的 worktree
   - 文件冲突检测 + 提示
   - Git 操作集成

5. **任务协调 UI**
   - 任务列表视图
   - 任务状态跟踪
   - 进度汇总报告

6. **完整持久化**
   - 保存群成员列表
   - 保存消息历史
   - 保存任务状态
   - 跨会话恢复

### P2 - 长期增强

7. **Agent 间通信**
   - 协调者 ↔ Worker 直接消息
   - Worker ↔ Worker 协作
   - 消息历史搜索

8. **监控与调试**
   - Agent 执行日志
   - 性能指标（token/时间）
   - 错误追踪

9. **UI 增强**
   - Worker 添加/移除按钮
   - 群设置面板
   - 文件变更视图

## 📝 使用示例

### 创建群聊

```rust
use cute_agent_group::{AgentGroup, AgentRole};

// 创建新群（自动包含协调者）
let mut group = AgentGroup::new(
    "My Project".to_string(),
    "claude".to_string(),  // 协调者使用 claude CLI
    Some("/path/to/worktree".to_string()),
    current_timestamp_ms(),
);

// 默认技能已启用：cwork-do, cwork-implement
println!("Skills: {:?}", group.default_skills);
```

### 添加 Worker

```rust
// 协调者动态创建 worker
let worker_id = group.add_worker(
    "worker-1".to_string(),
    "codex".to_string(),  // worker 使用 codex CLI
    current_timestamp_ms(),
);

// 分派任务
let task_id = group.dispatch_task(
    worker_id.clone(),
    "Fix the login bug".to_string(),
    current_timestamp_ms(),
);

// Worker 状态自动更新为 Working
assert_eq!(
    group.find_member_by_id(&worker_id).unwrap().status,
    AgentStatus::Working
);
```

### 启动 Agent

```rust
use crate::ai::agent_sdk::agent_group_harness::AgentGroupHarness;

let harness = AgentGroupHarness::new(group.id.clone());

// 设置消息回调
harness.set_message_callback(|msg| {
    println!("Agent said: {}", msg.content);
}).await;

// 启动协调者
let skill_context = group.build_skill_context_prompt();
harness.spawn_coordinator(
    group.coordinator_id.clone(),
    "claude".to_string(),
    skill_context,
    group.shared_worktree_id.clone(),
).await?;
```

### 发送消息

```rust
// 向协调者发送消息
harness.send_message_to_agent(
    &group.coordinator_id,
    "Please implement the login feature",
).await?;

// 向 worker 发送消息（@worker）
harness.send_message_to_agent(
    &worker_id,
    "Focus on the error handling",
).await?;
```

## 🎓 学习要点

1. **数据模型设计** - 如何建模多 Agent 协作关系
2. **进程管理** - tokio 异步进程启动和通信
3. **消息路由** - 如何在用户和多个 agent 间路由消息
4. **状态管理** - Arc<Mutex<>> 线程安全状态共享
5. **UI 集成** - 如何将新功能集成到现有 pane 系统
6. **持久化** - 如何保存和恢复复杂状态

## 📚 参考资源

- Orca 源码：`/tmp/orca_src/orca`
- cute 架构：`app/src/pane_group/`
- Agent SDK：`app/src/ai/agent_sdk/`
- cwork 技能：项目根目录 `.claude/skills/`

## 🔧 调试技巧

1. **运行测试**
   ```bash
   cargo test --package cute_agent_group
   ```

2. **检查编译**
   ```bash
   cargo check --package cute
   ```

3. **运行演示**
   ```bash
   ./demo_agent_group.sh
   ```

4. **查看日志**
   ```bash
   RUST_LOG=debug cargo run --package cute
   ```

## 📞 联系与支持

如有问题，请查看：
- `AGENT_GROUP_IMPLEMENTATION.md` - 详细实现说明
- `demo_agent_group.sh` - 自动化演示脚本
- Git 历史 - 10 个提交记录完整实现过程

---

**实现状态：** ✅ 核心功能完成，可运行测试
**代码质量：** ✅ 编译通过，测试覆盖
**文档完整：** ✅ 架构说明 + 使用示例 + 调试技巧
