# Agent 工作群功能路线图（参考 OpenBot）

## 概述
本文档描述右侧面板工作群功能的完整实现计划，参考 OpenBot 的设计模式。

---

## 已实现功能 ✅

### 1. 基础显示
- ✅ 右侧面板头部（标题 + 新建按钮）
- ✅ 工作群列表展示（群名、成员数、最后活跃时间）
- ✅ 空状态提示
- ✅ 从本地 JSON 加载群数据

### 2. 基础交互
- ✅ 点击群条目创建新 agent tab（占位行为）
- ✅ 点击新建按钮打开 Agent 管理视图

---

## 待实现功能 🚧

### 优先级 P0（核心功能）

#### 1. 创建群模态框
**文件**: `app/src/workspace/view/create_group_modal.rs`（已创建骨架）

**功能**:
- [ ] 输入群名称（必填）
- [ ] 输入群描述（可选）
- [ ] 从已有 agent 中选择成员（多选）
- [ ] 确认/取消按钮
- [ ] 表单验证（名称非空 + 至少一个成员）

**集成点**:
```rust
// right_panel.rs 中修改 CreateGroup action 处理
RightPanelAction::CreateGroup => {
    self.show_create_group_modal = true;
    // 初始化模态框视图
}
```

#### 2. 保存群数据到本地
**文件**: `crates/panel_agent_group/src/lib.rs` 或新的持久化模块

**功能**:
- [ ] 生成唯一的群 ID（使用时间戳或 UUID）
- [ ] 序列化群数据为 JSON
- [ ] 保存到 `agent_groups/<group_id>.json`
- [ ] 包含字段：id, name, description, members, created_at, last_active

**数据结构**:
```json
{
  "id": "group_1234567890",
  "name": "项目开发组",
  "description": "负责 XX 项目开发",
  "members": {
    "agent_pm_001": {
      "member_id": "agent_pm_001",
      "name": "PM",
      "role": "coordinator"
    },
    "agent_dev_002": {
      "member_id": "agent_dev_002",
      "name": "Developer",
      "role": "worker"
    }
  },
  "created_at": 1234567890,
  "last_active": 1234567890
}
```

#### 3. 打开特定群的对话
**当前问题**: 点击群只创建空白 tab，不打开特定群

**解决方案**:
- [ ] 在 `AgentConversationsModel` 中添加 `open_group_conversation(group_id)` 方法
- [ ] 修改 `handle_right_panel_event` 中的 `OpenAgentGroup` 处理
- [ ] 传递 group_id 到新创建的 tab

**代码位置**:
```rust
// workspace/view.rs
RightPanelEvent::OpenAgentGroup { group_id, .. } => {
    // 不是 AddAgentTab，而是专门的 open group
    self.open_agent_group_conversation(&group_id, ctx);
}
```

---

### 优先级 P1（重要增强）

#### 4. 群详情/设置面板
**文件**: 新建 `app/src/workspace/view/group_settings.rs`

**功能**:
- [ ] 查看群信息（名称、描述、创建时间）
- [ ] 成员列表（头像、名称、角色）
- [ ] 添加成员（从可用 agent 列表选择）
- [ ] 移除成员
- [ ] 修改群名称/描述
- [ ] 删除群（带确认对话框）

**UI 布局**:
```
┌─────────────────────────────┐
│ 群设置              ✕       │
├─────────────────────────────┤
│ 名称: [项目开发组____]  [保存]│
│ 描述: [负责XX项目___]  [保存]│
│                             │
│ 成员 (3):                   │
│ ┌─────────────────────────┐ │
│ │ 👤 PM        [管理员] ⋮ │ │
│ │ 👤 Developer   [成员] ⋮ │ │
│ │ 👤 Tester      [成员] ⋮ │ │
│ └─────────────────────────┘ │
│         [+ 添加成员]         │
│                             │
│     [删除此群] [关闭]        │
└─────────────────────────────┘
```

#### 5. 搜索功能
**文件**: 修改 `right_panel.rs` 的 `render_group_list_content`

**功能**:
- [ ] 在顶部添加搜索框
- [ ] 实时过滤群列表
- [ ] 高亮匹配文本

**代码示例**:
```rust
fn render_search_box(&self, appearance: &Appearance) -> Box<dyn Element> {
    InputField::new(self.group_search_query.clone())
        .with_placeholder("搜索工作群...")
        .on_change(|ctx, query| {
            ctx.dispatch_typed_action(RightPanelAction::UpdateGroupSearch(query));
        })
        .finish()
}
```

#### 6. 右键菜单/更多操作
**功能**:
- [ ] 右键点击群条目显示菜单
- [ ] 菜单项：打开、重命名、删除、设置

---

### 优先级 P2（体验优化）

#### 7. 群内消息显示
**功能**:
- [ ] 在群列表中显示最后一条消息预览
- [ ] 未读消息计数徽章
- [ ] 消息时间格式化

**数据源**: 需要从 `AgentGroup.messages` 获取

#### 8. 拖拽排序
**功能**:
- [ ] 拖拽群条目调整顺序
- [ ] 持久化排序偏好

#### 9. 群分类/标签
**功能**:
- [ ] 为群添加标签（如"开发"、"测试"、"产品"）
- [ ] 按标签过滤

#### 10. 批量操作
**功能**:
- [ ] 多选群
- [ ] 批量删除
- [ ] 批量归档

---

## 技术实现细节

### 数据流架构

```
用户操作
  ↓
RightPanelView (dispatch Action)
  ↓
handle_action (更新状态 / emit Event)
  ↓
Workspace.handle_right_panel_event
  ↓
调用业务逻辑 (AgentConversationsModel / AgentGroupModel)
  ↓
持久化 (本地 JSON / 数据库)
  ↓
通知视图更新 (ctx.notify)
```

### 关键文件清单

1. **视图层**:
   - `app/src/workspace/view/right_panel.rs` - 主面板
   - `app/src/workspace/view/create_group_modal.rs` - 创建模态框
   - `app/src/workspace/view/group_settings.rs` - 群设置（待创建）

2. **模型层**:
   - `crates/panel_agent_group/src/lib.rs` - 群数据模型
   - `app/src/pane_group/pane/agent_group_model.rs` - 运行时模型
   - `app/src/ai/agent_conversations_model.rs` - 会话管理

3. **动作/事件**:
   - `app/src/workspace/action.rs` - WorkspaceAction 枚举
   - `app/src/workspace/view/right_panel.rs` - RightPanelAction/Event

4. **持久化**:
   - `~/.local/share/panel/agent_groups/*.json` - 本地存储路径

### API 设计建议

```rust
// AgentGroupModel 扩展
impl AgentGroupModel {
    /// 创建新群
    pub fn create_group(name: String, description: String, members: Vec<String>) -> Self;
    
    /// 添加成员
    pub fn add_member(&mut self, agent_id: String, role: AgentRole);
    
    /// 移除成员
    pub fn remove_member(&mut self, agent_id: String);
    
    /// 更新群信息
    pub fn update_info(&mut self, name: Option<String>, description: Option<String>);
    
    /// 删除群（返回是否需要物理删除文件）
    pub fn mark_deleted(&mut self);
    
    /// 推送消息
    pub fn push_message(&mut self, message: GroupMessage);
}

// AgentConversationsModel 扩展
impl AgentConversationsModel {
    /// 打开群对话
    pub fn open_group_conversation(&mut self, group_id: &str, ctx: &mut ModelContext);
    
    /// 获取所有群列表
    pub fn list_groups(&self) -> Vec<GroupSummary>;
}
```

---

## 实施建议

### 阶段 1: 核心闭环（1-2天）
1. 完成创建群模态框
2. 实现群数据持久化
3. 实现打开特定群对话

### 阶段 2: 管理功能（1-2天）
4. 实现群设置面板
5. 添加成员管理
6. 实现删除群

### 阶段 3: 体验优化（1-2天）
7. 添加搜索功能
8. 优化 UI/UX
9. 添加动画和过渡效果

### 阶段 4: 高级功能（按需）
10. 消息预览
11. 拖拽排序
12. 标签系统

---

## 参考资源

### OpenBot 设计模式
- 左侧：单个 Agent（工具型）
- 右侧：工作群/频道（协作型）
- 创建流程：简洁表单 + 成员选择
- 交互模式：点击即打开，右键更多操作

### 类似产品参考
- Slack: Channel 创建和管理
- Discord: Server/Channel 层级
- Microsoft Teams: Team/Channel 结构

---

## 下一步行动

立即开始实施 **优先级 P0** 的三个功能：
1. 完善 `create_group_modal.rs` 的实现
2. 在 `right_panel.rs` 中集成模态框显示逻辑
3. 实现群数据的保存和加载

需要我继续实现哪个部分？
