# Agent Group Chat 功能实现总结

## 已完成的功能

### 1. 核心数据模型 (panel_agent_group crate)
- ✅ `AgentGroup` - 群聊核心结构
- ✅ `GroupMember` - 成员（协调者/worker）
- ✅ `AgentRole` - 角色枚举（Coordinator/Worker）
- ✅ `AgentStatus` - 状态枚举（Working/Blocked/Waiting/Done/Spawning/Failed）
- ✅ `WorktreeMode` - Worktree 隔离策略（Shared/Isolated）
- ✅ `GroupMessage` - 群聊消息
- ✅ `AgentGroupManager` - 群管理器
- ✅ `parse_mentions()` - @worker 解析
- ✅ **cwork 技能集成** - 默认技能列表 + 上下文生成

### 2. UI 入口
- ✅ 顶部 header toolbar 添加大写 "T" 按钮
- ✅ 按钮位置：CodeReview (±) 按钮左侧
- ✅ 按钮样式：匹配现有主题（hover/active/disabled 状态）
- ✅ 点击 T 按钮打开 AgentGroupPane

### 3. Pane 系统
- ✅ `AgentGroupPane` - 完整 PaneContent 实现
- ✅ `AgentGroupView` - BackingView + Entity + TypedActionView
- ✅ `IPaneType::AgentGroup` - Pane 类型标识
- ✅ `PaneId::from_agent_group_pane_*` - Pane ID 工厂方法
- ✅ Pane 可出现在 tab 历史下拉列表

### 4. 持久化
- ✅ `LeafContents::AgentGroup` - 持久化内容类型
- ✅ `AgentGroupPaneSnapshot` - 快照结构
- ✅ `AGENT_GROUP_PANE_KIND` - 持久化 kind 常量
- ✅ SQLite 保存/恢复逻辑
- ✅ 会话重启后可恢复

### 5. cwork 技能集成
- ✅ `default_skills` 字段 - 默认包含 cwork-do, cwork-implement
- ✅ `build_skill_context_prompt()` - 生成 agent 启动上下文
- ✅ UI 显示默认技能列表
- ✅ 支持完整 cwork 技能体系：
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

## 待完成的功能

### 优先级 P0 - 核心功能

#### 1. 完整群聊 UI
- [ ] 消息列表视图（协调者 + worker 对话流）
- [ ] 输入框（默认发给协调者，支持 @worker 直接发送）
- [ ] Agent 状态栏（显示所有成员 + 实时状态）
- [ ] 消息气泡（区分用户/协调者/worker）
- [ ] 滚动 + 自动滚动到底部

#### 2. Harness 集成 - Agent 启动
- [ ] 协调者启动：调用本地 `claude` CLI
- [ ] Worker 启动：协调者动态创建 worker 时调用 harness
- [ ] 传递 cwork 技能上下文到 agent
- [ ] Agent 生命周期管理（spawn/kill/restart）
- [ ] 错误处理 + 重试逻辑

#### 3. 消息路由
- [ ] 用户消息 → 协调者
- [ ] @worker 消息 → 指定 worker
- [ ] 协调者分派任务 → worker
- [ ] Worker 回复 → 协调者 + 群聊
- [ ] 广播消息 → 所有成员

### 优先级 P1 - 协作功能

#### 4. 共享 Worktree 管理
- [ ] 创建/复用协调者的 worktree
- [ ] 所有 worker 共享同一 worktree
- [ ] 文件冲突检测 + 提示
- [ ] Worktree 状态显示（分支、未提交变更）
- [ ] Git 操作集成（commit/push/pull）

#### 5. 任务分派与协调
- [ ] 协调者自动任务分解
- [ ] Worker 任务认领
- [ ] 任务状态跟踪（pending/in-progress/done/blocked）
- [ ] 任务依赖管理
- [ ] 进度汇总报告

#### 6. Agent 间通信
- [ ] 协调者 ↔ Worker 直接消息
- [ ] Worker ↔ Worker 协作消息
- [ ] 消息历史持久化
- [ ] 消息搜索

### 优先级 P2 - 增强功能

#### 7. 完整持久化
- [ ] 保存群成员列表
- [ ] 保存消息历史
- [ ] 保存 worktree 状态
- [ ] 保存任务状态
- [ ] 跨会话恢复完整群状态

#### 8. UI 增强
- [ ] Worker 添加/移除按钮
- [ ] 群设置面板（技能配置、worktree 模式）
- [ ] 消息编辑/删除
- [ ] 文件变更视图（diff view）
- [ ] Agent 输出实时流显示

#### 9. 监控与调试
- [ ] Agent 执行日志
- [ ] 性能指标（token 使用、执行时间）
- [ ] 错误追踪
- [ ] 群聊分析（消息统计、任务完成率）

## 技术架构

### 数据流
```
用户输入
  ↓
AgentGroupPane (UI)
  ↓
AgentGroupManager (编排)
  ↓
Harness CLI (claude/codex/gemini)
  ↓
Agent 执行 + cwork 技能
  ↓
消息路由回群聊
```

### 关键文件
- `crates/panel_agent_group/src/lib.rs` - 核心数据模型
- `app/src/pane_group/pane/agent_group_pane.rs` - Pane 实现
- `app/src/pane_group/pane/agent_group_view.rs` - View 实现
- `app/src/workspace/view.rs` - T 按钮处理
- `app/src/workspace/header_toolbar_item.rs` - 工具栏配置
- `app/src/app_state.rs` - 持久化状态
- `crates/persistence/src/model.rs` - DB 模型

### 设计原则
1. **Orca 简化版** - 借鉴 Orca 的层级编排，但简化为单 worktree 共享模式
2. **协调者中心** - Claude Code agent 作为协调者，动态管理 worker
3. **cwork 技能默认** - 所有 agent 默认使用 cwork 技能体系
4. **渐进式实现** - 先骨架后功能，先核心后增强

## 下一步工作

建议按以下顺序实现：

1. **消息列表 UI** - 让用户能看到群聊内容
2. **Harness 启动** - 让协调者能真正运行
3. **消息路由** - 让消息能在用户和 agent 间流转
4. **Worker 创建** - 让协调者能动态创建 worker
5. **cwork 上下文传递** - 让 agent 知道使用哪些技能

每个步骤都可以独立测试和迭代。
