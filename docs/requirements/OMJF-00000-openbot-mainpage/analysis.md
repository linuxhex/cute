# OMJF-00000 分析：Cute 主页面参照 Rakazo/OpenBot 风格全面重构

## 背景

用户要求参照 Rakazo（https://github.com/elie222/rakazo，Apache 2.0 开源）的设计模式，
全面重构 Cute 桌面端的 UI 布局。Rakazo 源码已在 `/tmp/rakazo/` 可供参考。

## 需求范围

### 1. 侧边栏折叠/展开动画
- 左右侧边栏都支持折叠成图标模式（mini）和展开模式（expanded）
- 折叠/展开有平滑过渡动画（transition duration-200 ease-out）
- 参考：`/tmp/rakazo/packages/ui-web/src/components/ui/sidebar.tsx`
- 参考：`/tmp/rakazo/apps/web/src/pages/shell/use-sidebar-expansion.ts`

### 2. 侧边栏宽度可拖拽调整
- 拖拽侧边栏边缘可调整宽度
- 有最小宽度（MIN_SIDEBAR_WIDTH）和最大宽度（窗口宽度的 MAX_SIDEBAR_RATIO）
- 拖拽到小于 SNAP_WIDTH 时自动折叠
- 宽度偏好持久化存储
- 参考：`/tmp/rakazo/apps/web/src/pages/shell/use-sidebar-resize.ts`

### 3. 列表项布局样式（头像 + 名称 + 状态）
- 每个 agent/群列表项显示：圆形头像（首字母+颜色）+ 名称 + 状态指示
- 状态指示：运行中（转圈动画）、等待确认（沙漏）、已完成（对勾）、失败（叉号）
- 选中态：左侧强调条 + 背景高亮
- Hover 态：背景变色
- 参考：`/tmp/rakazo/apps/web/src/pages/shell/sidebar-roster.tsx`

### 4. 搜索框位置和样式
- 侧边栏顶部放置搜索输入框
- 支持实时过滤列表
- 参考：`/tmp/rakazo/apps/web/src/pages/shell/shell-sidebar.tsx`

### 5. 右键菜单交互
- 左侧边栏：空白处右键 → 新建 Agent；Agent 项右键 → 编辑/删除/设置
- 右侧边栏：空白处右键 → 新建群；群项右键 → 编辑/删除/设置
- 参考：`/tmp/rakazo/apps/web/src/pages/shell/chat-context-menu.tsx`

### 6. 创建本地 CLI Agent（弹框）
- 弹框包含：名称输入、颜色选择、头像选择
- 创建后 agent 出现在左侧列表
- Agent 使用 CLI 后端（已有的 cute_agent_group crate）
- 参考：`/tmp/rakazo/apps/web/src/pages/shell/create-bot-dialog.tsx`

### 7. 二级页面
- **Agent 详情/设置面板**：点击 agent 后在侧边栏或主区域显示 agent 配置
  - 名称、描述、模型选择、harness 类型
  - 参考：`/tmp/rakazo/apps/web/src/pages/shell/bot-panel.tsx`
- **聊天界面**：消息列表 + 输入框
  - 消息气泡（用户/Bot 不同样式）
  - Markdown 渲染
  - 工具调用展示
  - 参考：`/tmp/rakazo/apps/web/src/pages/shell/transcript.tsx`
  - 参考：`/tmp/rakazo/apps/web/src/pages/shell/composer.tsx`

## 明确不做
- 不改后端数据模型（AgentGroup/GroupMember 结构保持不变）
- 不改 CLI 后端核心逻辑（cute_agent_group crate）
- 不做移动端适配（桌面端专属）
- 不做多语言国际化

## 关键参考文件
| 功能 | Rakazo 文件 | 行数 |
|------|-------------|------|
| 侧边栏 UI 组件 | `packages/ui-web/src/components/ui/sidebar.tsx` | 673 |
| 侧边栏宽度拖拽 | `apps/web/src/pages/shell/use-sidebar-resize.ts` | 175 |
| 侧边栏折叠展开 | `apps/web/src/pages/shell/use-sidebar-expansion.ts` | 62 |
| 列表项（Roster） | `apps/web/src/pages/shell/sidebar-roster.tsx` | 625 |
| 创建 Bot 弹框 | `apps/web/src/pages/shell/create-bot-dialog.tsx` | 133 |
| Bot 详情面板 | `apps/web/src/pages/shell/bot-panel.tsx` | - |
| 聊天消息列表 | `apps/web/src/pages/shell/transcript.tsx` | 707 |
| 消息输入框 | `apps/web/src/pages/shell/composer.tsx` | 892 |
| 主布局 Shell | `apps/web/src/pages/Shell.tsx` | - |

## 验收标准
1. 编译 0 errors
2. 左右侧边栏可折叠/展开，有动画
3. 左右侧边栏可拖拽调整宽度
4. 列表项显示头像+名称+状态，有 hover/选中态
5. 搜索框可过滤列表
6. 右键菜单功能完整
7. 创建 Agent 弹框可正常创建
8. Agent 详情面板可显示配置
9. 聊天界面可收发消息
