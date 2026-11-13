# Agent 状态页签显示 - 实现计划

> 需求 ID: OMJF-00000
> 日期：2026-11-09

## 一、需求概述

在页签上显示 Agent 的运行状态，让用户能一眼看出：
- 哪些 agent 在跑（Working - ⚙️）
- 哪些 agent 跑完了（Done - ✅）
- 哪些 agent 在等着用户确认授权（Waiting - ⏳）

## 二、当前状态分析

### 2.1 已有基础设施
- `Indicator` 枚举已有 `AgentActive` 变体（tab.rs:1464）
- `agent_indicator()` 方法能检测 tab 中是否有 agent 运行（tab.rs:1011）
- `AgentStatus` 枚举已定义状态和 emoji（cute_agent_group/src/lib.rs:115-147）
- `AgentGroupModel` 有成员状态管理（agent_group_model.rs:1627）

### 2.2 需要修改的文件
1. `app/src/tab.rs` - 扩展 Indicator 和渲染逻辑
2. `app/src/pane_group/pane_group.rs` - 添加获取 agent 状态的方法
3. `app/src/pane_group/pane/agent_group_model.rs` - 添加获取整体状态的方法

## 三、实现步骤

### 步骤 1：扩展 Indicator 枚举（tab.rs）

**目标**：让 Indicator::AgentActive 携带状态信息

```rust
// 当前
Indicator::AgentActive

// 改为
Indicator::AgentActive {
    status: AgentTabStatus
}

pub enum AgentTabStatus {
    Working,    // ⚙️ 运行中
    Waiting,    // ⏳ 等待用户确认
    Done,       // ✅ 已完成
    Blocked,    // 🚫 被阻塞
    Failed,     // ❌ 失败
    Idle,       // 空闲（默认）
}
```

### 步骤 2：添加获取 Agent 状态的方法（agent_group_model.rs）

```rust
impl AgentGroupModel {
    /// 获取群的整体状态（按优先级：Working > Blocked > Waiting > Failed > Done > Idle）
    pub fn overall_status(&self) -> AgentTabStatus {
        let members: Vec<&GroupMember> = self.group.members.values().collect();
        
        if members.is_empty() {
            return AgentTabStatus::Idle;
        }
        
        // 按优先级返回最高状态
        if members.iter().any(|m| m.status == AgentStatus::Working || m.status == AgentStatus::Spawning) {
            return AgentTabStatus::Working;
        }
        if members.iter().any(|m| m.status == AgentStatus::Blocked) {
            return AgentTabStatus::Blocked;
        }
        if members.iter().any(|m| m.status == AgentStatus::Waiting) {
            return AgentTabStatus::Waiting;
        }
        if members.iter().any(|m| m.status == AgentStatus::Failed) {
            return AgentTabStatus::Failed;
        }
        if members.iter().all(|m| m.status == AgentStatus::Done) {
            return AgentTabStatus::Done;
        }
        
        AgentTabStatus::Idle
    }
}
```

### 步骤 3：修改 agent_indicator 方法（tab.rs）

```rust
fn agent_indicator(tab: &TabData, app: &AppContext) -> Option<Indicator> {
    let pane_group = tab.pane_group.as_ref(app);
    
    // 检查是否有 agent group
    if let Some(agent_group_model) = pane_group.agent_group_model() {
        let status = agent_group_model.overall_status();
        return Some(Indicator::AgentActive { status });
    }
    
    // 回退到现有逻辑
    if let Some(terminal_view) = pane_group.focused_session_view(app) {
        if terminal_view_agent_icon_variant(terminal_view.as_ref(app), app).is_some() {
            return Some(Indicator::AgentActive { status: AgentTabStatus::Working });
        }
    }
    
    None
}
```

### 步骤 4：修改 render_indicator 方法（tab.rs）

```rust
Indicator::AgentActive { status } => {
    let (icon, color) = match status {
        AgentTabStatus::Working => ("⚙️", theme.accent()),
        AgentTabStatus::Waiting => ("⏳", theme.ansi_fg_yellow()),
        AgentTabStatus::Done => ("✅", theme.ansi_fg_green()),
        AgentTabStatus::Blocked => ("🚫", theme.ansi_fg_yellow()),
        AgentTabStatus::Failed => ("❌", theme.ansi_fg_red()),
        AgentTabStatus::Idle => (None, theme.sub_text_color(theme.background())),
    };
    
    if let Some(emoji) = icon {
        Some(Text::new_inline(emoji, font_family, 14.0)
            .with_color(color.into())
            .finish())
    } else {
        Some(Icon::Oz.to_cuteui_icon(color).finish())
    }
}
```

### 步骤 5：添加 pane_group 访问 agent_group_model 的方法

```rust
impl PaneGroup {
    pub fn agent_group_model(&self) -> Option<&AgentGroupModel> {
        // 返回当前 pane group 关联的 agent group model
        self.agent_group.as_ref()
    }
}
```

## 四、验证标准

1. 编译通过：`cargo check -p cute`
2. 运行中 agent 的页签显示 ⚙️
3. 等待用户确认的 agent 页签显示 ⏳
4. 已完成的 agent 页签显示 ✅
5. 状态切换时页签图标实时更新

## 五、风险点

1. **性能**：每次渲染 tab 都要查询 agent 状态，需要确保不会造成卡顿
2. **状态同步**：agent 状态变化时需要触发 tab 重新渲染
3. **兼容性**：需要确保非 agent tab 不受影响

## 六、回退方案

如果实现复杂度过高，可以先用简单的方案：
- 只在 AgentActive 时显示 ⚙️
- 其他状态暂时不区分
