# Panel 架构设计方案

参考项目：
- **OpenMausBot**: Telegram 风格的 AI Bot 聊天应用
- **Orkas**: 多 Agent 桌面应用，项目管理 + 自动化
- **vibe-kanban**: 看板任务管理 + 工作区

---

## 1. 核心概念模型

```
┌─────────────────────────────────────────────────────────────┐
│                        Panel 架构                            │
├─────────────────────────────────────────────────────────────┤
│                                                             │
│  ┌─────────────┐      ┌─────────────┐      ┌─────────────┐ │
│  │   Agent     │─────▶│  Project    │─────▶│    Task     │ │
│  │  (智能体)    │      │   (项目)     │      │   (任务)    │ │
│  └─────────────┘      └─────────────┘      └─────────────┘ │
│        │                    │                    │          │
│        ▼                    ▼                    ▼          │
│  ┌─────────────┐      ┌─────────────┐      ┌─────────────┐ │
│  │Conversation │      │   Memory    │      │  Workspace  │ │
│  │   (会话)    │      │   (记忆)     │      │  (工作区)    │ │
│  └─────────────┘      └─────────────┘      └─────────────┘ │
│                                                             │
└─────────────────────────────────────────────────────────────┘
```

### 1.1 Agent (智能体)
- 独立的 AI 实体，有自己的配置、模型、工具
- 可以属于多个 Project
- 状态：`Online` / `Working` / `Idle` / `Error` / `Offline`
- 参考 OpenMausBot 的 Bot 概念

### 1.2 Project (项目)
- 工作单元，包含目标、规则、记忆
- 关联多个 Agent 协作
- 参考 Orkas 的 Project 概念

### 1.3 Task (任务)
- 具体的工作项，有状态和进度
- 属于某个 Project
- 可以分配给 Agent
- 参考 vibe-kanban 的 Issue 概念

### 1.4 Conversation (会话)
- Agent 与用户或其他 Agent 的对话
- 属于某个 Agent
- 参考 OpenMausBot 的 Thread 概念

### 1.5 Workspace (工作区)
- Task 的执行环境
- 包含文件、终端、预览
- 参考 vibe-kanban 的 Workspace 概念

---

## 2. 界面布局设计

### 2.1 三栏布局

```
┌──────────┬────────────────────┬──────────────────────────────┐
│          │                    │                              │
│  左侧栏   │     中间内容区      │         右侧详情面板          │
│  (240px) │    (自适应)         │          (320px)             │
│          │                    │                              │
│ ┌──────┐ │  ┌────────────────┐ │  ┌────────────────────────┐ │
│ │Agent │ │  │                │ │  │  Task/Agent 详情        │ │
│ │ 列表 │ │  │   聊天/看板/    │ │  │                        │ │
│ │      │ │  │   工作区视图    │ │  │  - 名称/描述           │ │
│ │ 🔍   │ │  │                │ │  │  - 状态/进度           │ │
│ │      │ │  │                │ │  │  - 成员/分配           │ │
│ │ ▶ 🤖 │ │  │                │ │  │  - 活动日志            │ │
│ │ Agent1│ │  │                │ │  │  - 设置选项            │ │
│ │  ○ 会话│ │  │                │ │  │                        │ │
│ │  ● 会话│ │  │                │ │  │                        │ │
│ │  +新建 │ │  │                │ │  │                        │ │
│ │      │ │  │                │ │  │                        │ │
│ │ ▶ 🤖 │ │  │                │ │  │                        │ │
│ │ Agent2│ │  │                │ │  │                        │ │
│ │      │ │  │                │ │  │                        │ │
│ │      │ │  │                │ │  │                        │ │
│ │[+新建]│ │  │                │ │  │                        │ │
│ └──────┘ │  └────────────────┘ │  └────────────────────────┘ │
│          │                    │                              │
│          │  ┌────────────────┐ │                              │
│          │  │   输入框        │ │                              │
│          │  │                │ │                              │
│          │  └────────────────┘ │                              │
└──────────┴────────────────────┴──────────────────────────────┘
```

### 2.2 左侧栏 - Agent 列表 (参考 OpenMausBot)

```rust
// Agent 条目结构
struct AgentItem {
    id: String,
    name: String,
    avatar_color: ColorU,
    status: AgentStatus,        // Online/Working/Idle/Error/Offline
    unread_count: u32,          // 未读消息数
    has_mention: bool,          // 是否有 @提及
    conversations: Vec<ConversationSummary>,  // 会话列表
    
    // 展开状态
    is_expanded: bool,
    is_selected: bool,
}

// 会话摘要
struct ConversationSummary {
    id: String,
    title: String,
    last_message_time: i64,
    last_message_preview: String,
    unread_count: u32,
    status: ConversationStatus,  // Active/Archived
}
```

**交互：**
- 点击 Agent → 展开/收起会话列表
- 点击会话 → 中间区域显示该会话
- 右键 Agent → 显示上下文菜单（重命名/删除/设置）
- 悬停 → 显示快捷操作按钮

### 2.3 中间内容区 - 多视图切换

```rust
enum CenterView {
    // 聊天视图（默认）
    Chat(ChatView),
    // 看板视图
    Kanban(KanbanView),
    // 工作区视图
    Workspace(WorkspaceView),
    // 空状态
    Empty(EmptyState),
}
```

#### 2.3.1 聊天视图 (参考 OpenMausBot ChatView)

```
┌─────────────────────────────────────────────────────────────┐
│  🤖 Agent-1                                    ⚙️  ⋮      │
├─────────────────────────────────────────────────────────────┤
│                                                             │
│  ┌─────────────────────────────────────────────────────┐   │
│  │ 用户                                     10:30 AM   │   │
│  │ 帮我实现一个登录功能                                  │   │
│  └─────────────────────────────────────────────────────┘   │
│                                                             │
│  ┌─────────────────────────────────────────────────────┐   │
│  │ 🤖 Agent-1                                 10:31 AM │   │
│  │ 好的，我来帮你实现登录功能。                           │   │
│  │                                                      │   │
│  │ 我将：                                               │   │
│  │ 1. 创建登录表单组件                                   │   │
│  │ 2. 实现认证逻辑                                      │   │
│  │ 3. 添加路由保护                                      │   │
│  │                                                      │   │
│  │ [📎 代码文件] [▶️ 执行中...]                          │   │
│  └─────────────────────────────────────────────────────┘   │
│                                                             │
│  ┌─────────────────────────────────────────────────────┐   │
│  │ 🤖 Agent-1                                 10:35 AM │   │
│  │ ✅ 已完成！请查看变更。                               │   │
│  │                                                      │   │
│  │ [查看 Diff] [运行测试]                                │   │
│  └─────────────────────────────────────────────────────┘   │
│                                                             │
├─────────────────────────────────────────────────────────────┤
│  [📎] 输入消息... @提及                    [发送] [🎤]     │
└─────────────────────────────────────────────────────────────┘
```

#### 2.3.2 看板视图 (参考 vibe-kanban)

```
┌─────────────────────────────────────────────────────────────┐
│  📋 项目看板                                    [+ 新建任务] │
├─────────────────────────────────────────────────────────────┤
│                                                             │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐      │
│  │   📝 待办     │  │   🔄 进行中   │  │   ✅ 已完成   │      │
│  │    (3)       │  │    (2)       │  │    (5)       │      │
│  ├──────────────┤  ├──────────────┤  ├──────────────┤      │
│  │ ┌──────────┐ │  │ ┌──────────┐ │  │ ┌──────────┐ │      │
│  │ │ 任务 A   │ │  │ │ 任务 D   │ │  │ │ 任务 F   │ │      │
│  │ │ 🤖 Agent1│ │  │ │ 🤖 Agent2│ │  │ │ 🤖 Agent1│ │      │
│  │ │ 🔴 高优先级│ │  │ │ 🟡 中优先级│ │  │ │ 🟢 低优先级│ │      │
│  │ └──────────┘ │  │ └──────────┘ │  │ └──────────┘ │      │
│  │ ┌──────────┐ │  │ ┌──────────┐ │  │ ┌──────────┐ │      │
│  │ │ 任务 B   │ │  │ │ 任务 E   │ │  │ │ 任务 G   │ │      │
│  │ │ 🤖 Agent2│ │  │ │ 🤖 Agent1│ │  │ │ 🤖 Agent2│ │      │
│  │ └──────────┘ │  │ └──────────┘ │  │ └──────────┘ │      │
│  │ ┌──────────┐ │  │              │  │              │      │
│  │ │ 任务 C   │ │  │              │  │              │      │
│  │ │ 未分配    │ │  │              │  │              │      │
│  │ └──────────┘ │  │              │  │              │      │
│  │              │  │              │  │              │      │
│  │ [+ 添加任务] │  │ [+ 添加任务] │  │ [+ 添加任务] │      │
│  └──────────────┘  └──────────────┘  └──────────────┘      │
│                                                             │
└─────────────────────────────────────────────────────────────┘
```

### 2.4 右侧详情面板

```rust
// 详情面板内容
enum DetailPanel {
    // Agent 详情
    AgentDetail(AgentDetail),
    // 任务详情
    TaskDetail(TaskDetail),
    // 项目详情
    ProjectDetail(ProjectDetail),
    // 设置
    Settings(SettingsPanel),
}

struct AgentDetail {
    name: String,
    description: String,
    status: AgentStatus,
    model: String,           // 使用的模型
    tools: Vec<String>,      // 可用工具
    memory: Vec<MemoryItem>, // 记忆条目
    stats: AgentStats,       // 统计数据
}

struct TaskDetail {
    title: String,
    description: String,
    status: TaskStatus,
    priority: Priority,
    assignee: Option<String>,  // 分配的 Agent
    due_date: Option<i64>,
    labels: Vec<String>,
    subtasks: Vec<Subtask>,
    activity_log: Vec<ActivityItem>,
}
```

---

## 3. 数据模型

### 3.1 核心数据结构

```rust
// Agent 配置
struct AgentConfig {
    id: String,
    name: String,
    description: Option<String>,
    avatar_color: ColorU,
    
    // 模型配置
    model: ModelConfig,
    tools: Vec<ToolConfig>,
    
    // 系统提示
    system_prompt: String,
    
    // 记忆配置
    memory_enabled: bool,
    memory_limit: usize,
    
    // 元数据
    created_at: i64,
    updated_at: i64,
}

// 项目
struct Project {
    id: String,
    name: String,
    description: Option<String>,
    
    // 关联的 Agent
    agent_ids: Vec<String>,
    
    // 项目规则
    rules: Vec<String>,
    
    // 任务列表
    task_ids: Vec<String>,
    
    // 元数据
    created_at: i64,
    updated_at: i64,
}

// 任务
struct Task {
    id: String,
    project_id: String,
    title: String,
    description: Option<String>,
    
    // 状态
    status: TaskStatus,
    priority: Priority,
    
    // 分配
    assignee_id: Option<String>,
    
    // 时间
    due_date: Option<i64>,
    completed_at: Option<i64>,
    
    // 标签
    labels: Vec<String>,
    
    // 子任务
    subtasks: Vec<Subtask>,
    
    // 元数据
    created_at: i64,
    updated_at: i64,
}

// 会话
struct Conversation {
    id: String,
    agent_id: String,
    title: Option<String>,
    
    // 消息历史
    messages: Vec<Message>,
    
    // 上下文
    context: ConversationContext,
    
    // 元数据
    created_at: i64,
    updated_at: i64,
}

// 消息
struct Message {
    id: String,
    conversation_id: String,
    
    // 发送者
    sender: MessageSender,
    
    // 内容
    content: String,
    attachments: Vec<Attachment>,
    
    // 状态
    status: MessageStatus,
    
    // 元数据
    created_at: i64,
}
```

### 3.2 状态枚举

```rust
enum AgentStatus {
    Online,      // 在线，可用
    Working,     // 正在执行任务
    Idle,        // 空闲
    Error,       // 出错
    Offline,     // 离线
}

enum TaskStatus {
    Todo,        // 待办
    InProgress,  // 进行中
    InReview,    // 审核中
    Done,        // 已完成
    Blocked,     // 被阻塞
    Cancelled,   // 已取消
}

enum Priority {
    Urgent,      // 紧急
    High,        // 高
    Medium,      // 中
    Low,         // 低
    None,        // 无
}

enum MessageSender {
    User,
    Agent(String),  // agent_id
    System,
}

enum MessageStatus {
    Sending,
    Sent,
    Delivered,
    Read,
    Failed,
}
```

---

## 4. 交互流程

### 4.1 创建 Agent

```
1. 点击左侧栏底部 [+ 创建 Agent]
2. 弹出创建对话框
   - 输入名称
   - 选择模型
   - 配置工具
   - 编写系统提示
3. 点击 [创建]
4. Agent 出现在左侧栏列表
```

### 4.2 创建任务

```
1. 在看板视图点击 [+ 添加任务]
2. 或在左侧栏右键 Agent → [新建任务]
3. 弹出任务创建面板
   - 输入标题
   - 描述详情
   - 选择优先级
   - 分配 Agent
   - 设置截止日期
4. 点击 [创建]
5. 任务卡片出现在看板
```

### 4.3 开始对话

```
1. 点击左侧栏 Agent 展开会话列表
2. 点击现有会话 或 [+ 新建会话]
3. 中间区域切换到聊天视图
4. 输入消息，发送
5. Agent 响应
```

### 4.4 任务执行

```
1. 在看板点击任务卡片
2. 右侧显示任务详情
3. 点击 [开始执行]
4. 系统创建/切换到该任务的工作区
5. 分配的 Agent 开始工作
6. 实时更新任务状态和进度
```

---

## 5. 实现优先级

### Phase 1 - MVP (本周)
- [x] 左侧栏 Agent 列表基础结构
- [x] Agent 展开/收起交互
- [x] 基础状态指示器
- [ ] 会话列表渲染
- [ ] 聊天视图基础

### Phase 2 - 核心功能 (下周)
- [ ] Agent 创建/编辑对话框
- [ ] 任务看板视图
- [ ] 任务创建/编辑
- [ ] 右侧详情面板

### Phase 3 - 增强功能 (后续)
- [ ] 拖拽排序
- [ ] 搜索过滤
- [ ] 批量操作
- [ ] 快捷键支持
- [ ] 数据持久化

### Phase 4 - 高级功能
- [ ] Agent 协作（多 Agent 群聊）
- [ ] 自动化工作流
- [ ] 记忆系统
- [ ] 插件系统

---

## 6. 参考实现细节

### 6.1 OpenMausBot 的 Bot 状态系统

```typescript
// 从 OpenMausBot 借鉴
type BotActivity = 
  | 'idle'           // 空闲
  | 'working'        // 工作中
  | 'waiting-on-you' // 等待用户输入
  | 'error';         // 出错

// 状态计算
function sidebarBotStatus(bot: Bot, queued: Record<string, unknown[]>) {
  const tasks = sidebarBotActivityTasks(bot, queued);
  const waiting = bot.activity === "waiting-on-you" || 
    tasks.some((task) => task.activity === "waiting-on-you");
  const working = !waiting && (Boolean(bot.busy) || 
    tasks.some((task) => task.busy || task.activity === "working"));
  const teammateWait = !waiting && !working && 
    (Boolean(bot.waitingForTeammates) || 
     tasks.some((task) => Boolean(task.waitingForTeammates)));
  return { waiting, working, teammateWait, queued: tasks.some((task) => task.queued) };
}
```

### 6.2 vibe-kanban 的看板拖拽

```typescript
// 从 vibe-kanban 借鉴
<DragDropContext onDragEnd={handleDragEnd}>
  <Droppable droppableId="column-todo">
    {(provided) => (
      <div ref={provided.innerRef} {...provided.droppableProps}>
        {tasks.map((task, index) => (
          <Draggable key={task.id} draggableId={task.id} index={index}>
            {(provided) => (
              <div ref={provided.innerRef} {...provided.draggableProps}>
                <TaskCard task={task} />
              </div>
            )}
          </Draggable>
        ))}
        {provided.placeholder}
      </div>
    )}
  </Droppable>
</DragDropContext>
```

### 6.3 Orkas 的项目记忆系统

```typescript
// 从 Orkas 借鉴
interface ProjectMemory {
  id: string;
  projectId: string;
  type: 'goal' | 'rule' | 'context' | 'decision';
  content: string;
  createdAt: number;
  updatedAt: number;
}

// 记忆检索
function recallMemories(projectId: string, query: string): ProjectMemory[] {
  const memories = loadMemories(projectId);
  return memories
    .filter(m => semanticSimilarity(m.content, query) > 0.7)
    .sort((a, b) => b.updatedAt - a.updatedAt)
    .slice(0, 10);
}
```

---

## 7. 文件结构

```
app/src/workspace/view/
├── agent_sidebar.rs          # 左侧栏 - Agent 列表
├── agent_group_sidebar.rs    # 右侧栏 - 群聊/任务列表
├── left_panel.rs             # 左侧面板容器
├── right_panel.rs            # 右侧面板容器
├── center_view/              # 中间内容区
│   ├── mod.rs
│   ├── chat_view.rs          # 聊天视图
│   ├── kanban_view.rs        # 看板视图
│   └── workspace_view.rs     # 工作区视图
├── detail_panel/             # 详情面板
│   ├── mod.rs
│   ├── agent_detail.rs       # Agent 详情
│   ├── task_detail.rs        # 任务详情
│   └── project_detail.rs     # 项目详情
└── dialogs/                  # 对话框
    ├── mod.rs
    ├── create_agent.rs       # 创建 Agent
    ├── create_task.rs        # 创建任务
    └── create_project.rs     # 创建项目

crates/panel_agent_group/src/
├── lib.rs                    # 核心库
├── agent.rs                  # Agent 模型
├── project.rs                # Project 模型
├── task.rs                   # Task 模型
├── conversation.rs           # Conversation 模型
├── message.rs                # Message 模型
├── memory.rs                 # 记忆系统
└── storage.rs                # 数据持久化
```

---

## 8. 下一步行动

1. **立即可做**：
   - 完善 Agent 列表的会话加载逻辑
   - 实现聊天视图基础框架
   - 添加 Agent 创建对话框

2. **短期目标**：
   - 实现看板视图
   - 完善任务管理
   - 添加右侧详情面板

3. **中期目标**：
   - 实现 Agent 协作
   - 添加记忆系统
   - 完善数据持久化

4. **长期目标**：
   - 自动化工作流
   - 插件系统
   - 云端同步
