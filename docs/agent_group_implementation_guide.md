# Agent 工作群完整实现指南

## 当前状态

✅ 已完成:
- 右侧面板 UI 框架
- 群列表显示
- 创建群模态框骨架 (create_group_modal.rs)
- 模块声明和导入

⏳ 待完成:
- 模态框集成和显示逻辑
- 群数据持久化
- 打开特定群对话
- 群设置和管理功能

---

## 快速完成方案（推荐顺序）

### 1. 修复编译错误（5分钟）

在 `right_panel.rs` 末尾添加辅助方法之前，先添加必要的类型定义：

```rust
// 在 right_panel.rs 文件顶部附近添加
#[derive(Clone, Debug)]
struct AgentEntry {
    id: String,
    name: String,
    avatar_color: ColorU,
}
```

然后在 `render_create_group_button` 之后添加三个辅助方法（见下文）。

### 2. 添加模态框渲染逻辑（10分钟）

修改 `render_panel_content` 方法，在显示内容时检查是否显示模态框：

```rust
fn render_panel_content(&self, app: &AppContext) -> Box<dyn Element> {
    let appearance = Appearance::as_ref(app);
    
    // 如果显示模态框，渲染模态框覆盖层
    if self.show_create_group_modal {
        return self.render_modal_overlay(appearance, app);
    }
    
    // 否则正常渲染
    let header = self.render_conversation_header(appearance, app);
    let content = if self.is_agent_management_view_open {
        ChildView::new(&self.conversation_settings_view).finish()
    } else {
        self.render_group_list_content(appearance, app)
    };

    Flex::column()
        .with_child(header)
        .with_child(Shrinkable::new(1.0, content).finish())
        .finish()
}

fn render_modal_overlay(&self, appearance: &Appearance, app: &AppContext) -> Box<dyn Element> {
    let theme = appearance.theme();
    
    // 背景遮罩
    let backdrop = Container::new(Empty::new().finish())
        .with_background(ColorU::new(0, 0, 0, 128))
        .finish();
    
    // 模态框内容
    let modal_content = if let Some(modal_view) = &self.create_group_modal_view {
        ChildView::new(modal_view).finish()
    } else {
        Empty::new().finish()
    };
    
    // 居中显示
    Stack::new()
        .with_child(backdrop)
        .with_child(
            Container::new(modal_content)
                .finish()
        )
        .finish()
}
```

### 3. 实现群数据持久化（15分钟）

创建 `app/src/workspace/agent_group_storage.rs`:

```rust
use std::fs;
use std::path::PathBuf;
use serde::{Serialize, Deserialize};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AgentGroupData {
    pub id: String,
    pub name: String,
    pub description: String,
    pub members: Vec<MemberData>,
    pub created_at: u64,
    pub last_active: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct MemberData {
    pub member_id: String,
    pub name: String,
    pub role: String,
}

impl AgentGroupData {
    pub fn save_to_disk(&self) -> Result<(), String> {
        let dir = panel_core::paths::data_dir().join("agent_groups");
        fs::create_dir_all(&dir).map_err(|e| format!("创建目录失败: {}", e))?;
        
        let path = dir.join(format!("{}.json", self.id));
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("序列化失败: {}", e))?;
        
        fs::write(&path, json).map_err(|e| format!("写入文件失败: {}", e))?;
        Ok(())
    }
    
    pub fn load_all() -> Vec<Self> {
        let dir = panel_core::paths::data_dir().join("agent_groups");
        if !dir.exists() {
            return Vec::new();
        }
        
        let mut groups = Vec::new();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("json") {
                    if let Ok(content) = fs::read_to_string(&path) {
                        if let Ok(group) = serde_json::from_str(&content) {
                            groups.push(group);
                        }
                    }
                }
            }
        }
        
        groups.sort_by(|a, b| b.last_active.cmp(&a.last_active));
        groups
    }
}
```

然后在 `right_panel.rs` 中使用：

```rust
use crate::workspace::agent_group_storage::AgentGroupData;

// 在 create_and_save_group 方法中
fn create_and_save_group(&self, name: &str, description: &str, member_ids: &[String]) {
    use std::time::{SystemTime, UNIX_EPOCH};
    
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    
    let group_id = format!("group_{}", timestamp);
    
    let members = member_ids.iter().map(|id| MemberData {
        member_id: id.clone(),
        name: id.clone(), // 应该从 agent 数据中获取真实名称
        role: "worker".to_string(),
    }).collect();
    
    let group = AgentGroupData {
        id: group_id,
        name: name.to_string(),
        description: description.to_string(),
        members,
        created_at: timestamp,
        last_active: timestamp,
    };
    
    if let Err(e) = group.save_to_disk() {
        log::error!("保存群失败: {}", e);
    } else {
        log::info!("群已保存: {}", name);
    }
}
```

### 4. 实现打开群对话（20分钟）

修改 `workspace/view.rs` 中的事件处理：

```rust
RightPanelEvent::OpenAgentGroup { group_id, group_name } => {
    log::info!("打开工作群: {} ({})", group_id, group_name);
    
    // 加载群数据
    let groups = AgentGroupData::load_all();
    if let Some(group) = groups.iter().find(|g| g.id == *group_id) {
        // 创建或切换到该群的对话
        // 这需要与 AgentConversationsModel 集成
        self.open_agent_group_tab(&group.id, &group.name, ctx);
    }
}

// 添加新方法
fn open_agent_group_tab(&mut self, group_id: &str, group_name: &str, ctx: &mut ViewContext<Self>) {
    // 参考 AddAgentTab 的实现
    // 需要创建一个专门的 GroupConversationView
    // 这里简化为打开一个新的 agent tab，但传递 group_id
    
    let workspace_action = WorkspaceAction::NewTabInAgentMode {
        entrypoint: AgentModeEntrypoint::GROUP_CONVERSATION,
        zero_state_prompt_suggestion_type: None,
    };
    
    ctx.dispatch_typed_action(&workspace_action);
}
```

### 5. 添加搜索功能（10分钟）

在 `right_panel.rs` 中添加搜索状态：

```rust
pub struct RightPanelView {
    // ... 现有字段
    group_search_query: String,
}

// 在 new() 中初始化
group_search_query: String::new(),

// 添加渲染方法
fn render_search_box(&self, appearance: &Appearance) -> Box<dyn Element> {
    let theme = appearance.theme();
    let font_family = appearance.ui_font_family();
    let font_size = appearance.ui_font_size();
    
    InputField::new(self.group_search_query.clone())
        .with_placeholder("搜索工作群...")
        .with_font_family(font_family)
        .with_font_size(font_size)
        .with_background(theme.surface_1())
        .with_border(Border::new().with_border_fill(theme.surface_overlay_1()))
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
        .with_horizontal_padding(12.0)
        .with_vertical_padding(8.0)
        .build()
        .on_change(|ctx, query| {
            ctx.dispatch_typed_action(RightPanelAction::UpdateGroupSearch(query));
        })
        .finish()
}

// 在 Action 枚举中添加
UpdateGroupSearch(String),

// 在 handle_action 中处理
RightPanelAction::UpdateGroupSearch(query) => {
    self.group_search_query = query.clone();
    ctx.notify();
}

// 修改 load_agent_groups 以支持过滤
fn load_agent_groups(&self, _app: &AppContext) -> Vec<GroupEntry> {
    // ... 加载逻辑
    
    // 应用搜索过滤
    if !self.group_search_query.trim().is_empty() {
        let query = self.group_search_query.to_lowercase();
        groups.retain(|g| {
            g.name.to_lowercase().contains(&query)
        });
    }
    
    groups
}
```

---

## 测试清单

完成上述步骤后，测试以下场景：

- [ ] 点击"新建"按钮 → 显示模态框
- [ ] 输入群名称 → 实时更新
- [ ] 选择成员 → 复选框切换
- [ ] 点击"创建" → 保存到本地 JSON
- [ ] 重启应用 → 群列表仍然显示
- [ ] 点击群条目 → 打开新 tab
- [ ] 输入搜索关键词 → 列表过滤

---

## 下一步增强

核心功能完成后，可以继续实现：

1. **群设置面板** - 管理成员、修改群信息
2. **右键菜单** - 删除、重命名等操作  
3. **消息预览** - 在群列表中显示最后一条消息
4. **未读计数** - 显示未读消息数
5. **拖拽排序** - 自定义群顺序

---

## 常见问题

**Q: 编译错误太多怎么办？**
A: 逐个修复，先解决 import 和类型定义，再解决逻辑错误。使用 `cargo check` 频繁检查。

**Q: 模态框不显示？**
A: 检查 `show_create_group_modal` 是否正确设置为 `true`，以及 `render_panel_content` 中是否有正确的条件判断。

**Q: 群数据没有保存？**
A: 检查文件路径是否正确，权限是否足够。查看日志输出确认是否调用了保存方法。

**Q: 点击群没反应？**
A: 确认 `handle_right_panel_event` 中是否正确处理了 `OpenAgentGroup` 事件。

---

## 需要帮助？

如果遇到具体问题，可以提供：
1. 错误信息
2. 相关代码片段
3. 期望行为 vs 实际行为

我会针对性地协助解决。
