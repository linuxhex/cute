# 工作台设计文档 — 个人知识工作台

- **状态**：Draft（v2，2026-11-04 更新：形态改为右侧常驻面板，标签改为「工作台」）
- **日期**：2026-11-04
- **需求 ID**：OMJF-00000
- **前置依赖**：Cute 已有 MCP 客户端支持（`crates/mcp/`）、Agent 对话能力

---

## 1. 目标

在 Cute 中新增 **工作台面板**（N 按钮，位于 T 右侧），作为用户的**个人工作中心**，集成：

1. **待办管理**：显示 Obsidian `inbox.md` 中的待办项，可勾选完成
2. **消息聚合**：复用 Cute 通知系统（`NotificationsMailbox`），展示 Agent 消息
3. **AI 对话**：专属持久化对话，AI 可读写知识库，主动推送待办/认知
4. **外置知识库**：Obsidian vault 作为底层存储，通过 MCP 协议桥接

---

## 2. 技术选型

### 2.1 知识库：Obsidian vault（纯 Markdown）

**为什么选 Obsidian**：
- **纯 Markdown 文件**：AI 可以直接读写，零格式转换成本
- **本地优先**：数据全在用户电脑上，不依赖云服务
- **Git 友好**：可以用 git 做版本控制和同步
- **插件生态最强**：1000+ 插件，待办管理（Tasks）、数据库视图（Dataview）、模板（Templater）都有
- **双向链接 + 图谱**：`[[笔记名]]` 链接知识，图谱视图看全局关联
- **中文支持好**：国内用户多，社区活跃

**备选方案（不选的原因）**：
- Basic Memory：AI 原生但生态小，长期维护风险
- Logseq：大纲式 rigid，不如 Markdown 灵活
- 思源笔记：JSON 块格式，AI 读写不如纯文本方便
- Notion：云端依赖，本地性差

### 2.2 AI 桥接：Obsidian MCP server

**为什么用 MCP**：
- Cute 已有 MCP 客户端（`crates/mcp/`），零额外开发
- MCP 是标准协议，未来可换其他知识库而不改 Cute
- AI 通过 MCP 可以结构化地读写、检索、建链接

**具体实现**：
- 使用社区维护的 `obsidian-mcp` 或 `@anthropic/obsidian-mcp`
- 在 `.mcp.json` 中注册，指向用户的 Obsidian vault 目录

### 2.3 对话能力：复用现有 Agent 对话

**为什么不新建对话系统**：
- Cute 已有完整的 Agent 对话能力（`app/src/ai/`）
- N 入口只需要在 UI 上加一个入口，背后复用现有对话
- 减少开发量，保持一致性

---

## 3. 架构设计

```
┌─────────────────────────────────────────────────────────┐
│  Cute UI                                                 │
│                                                          │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐              │
│  │  T (终端) │  │ N (工作台) │  │  其他...  │              │
│  └──────────┘  └────┬─────┘  └──────────┘              │
│                     │                                    │
│                     ▼                                    │
│         ┌──────────────────────┐                        │
│         │  工作台面板（右侧常驻） │                        │
│         │  ├─ 待办区            │                        │
│         │  ├─ 消息区            │                        │
│         │  └─ 对话区            │                        │
│         └──────────┬───────────┘                        │
│                    │                                     │
│                    │ AI 通过 MCP 读写知识库                │
│                    ▼                                     │
│         ┌──────────────────────┐                        │
│         │  MCP Client           │                        │
│         │  (crates/mcp/)        │                        │
│         └──────────┬───────────┘                        │
└────────────────────┼────────────────────────────────────┘
                     │
                     │ MCP 协议
                     ▼
         ┌──────────────────────┐
         │  Obsidian MCP Server │
         │  (外部进程)           │
         └──────────┬───────────┘
                    │
                    │ 读写本地文件
                    ▼
         ┌──────────────────────┐
         │  ~/Documents/Notes/  │
         │  (Obsidian vault)    │
         │   ├─ inbox.md        │  ← AI 主动推送待办/认知
         │   ├─ 认知/…md         │
         │   └─ 待办/…md         │
         └──────────────────────┘
                    │
                    │ 人用 Obsidian 看/编辑
                    ▼
         ┌──────────────────────┐
         │  Obsidian App         │
         └──────────────────────┘
```

---

## 4. 功能设计

### 4.1 N 入口 UI

**位置**：在 T（终端）入口的**右边**，底部状态栏或左侧活动栏（紧邻 T）

**标签**：「工作台」（不是 Notes，直接叫工作台）

**交互**：
- 点击 N → 打开右侧常驻工作台面板（类似 AI 助手面板，互斥或堆叠）
- 面板内分三个分区：待办、消息、对话
- 面板顶部显示「工作台」标题

**视觉**：
- 图标：用 `CuteIcon::Note` 或类似（需要新增）
- 颜色：和 T 入口保持一致的风格

### 4.2 工作台三分区

**待办区**：
- 数据来源：Obsidian `inbox.md` 中的 `- [ ]` 项（通过 obsidian-mcp 读取）
- 交互：勾选即回写 `inbox.md`（调用 `edit-note` 工具）
- AI 可主动追加待办（调用 `create-note` 或 `edit-note`）

**消息区**：
- 数据来源：复用 Cute 通知系统（`NotificationsMailbox`）
- 交互：只读展示，点击跳转到对应 Agent 对话或任务
- 显示 Agent 完成通知、系统消息等

**对话区**：
- 数据来源：专属持久化 AI 对话（`AIConversation`）
- 交互：用户发消息 → AI 回复（现有逻辑）
- AI 可通过 MCP 工具读写知识库
- 对话 ID 持久化到 `~/.cute-oss/workbench_conversation_id`，每次点 N 回到同一个对话

**新增 MCP 工具**（在 Agent 对话中可用）：
- `read_note(path)`：读取知识库中的笔记
- `write_note(path, content)`：写入/更新笔记
- `search_notes(query)`：搜索知识库
- `add_todo(content)`：添加待办到 `inbox.md`
- `list_todos()`：列出所有待办

### 4.3 主动推送机制

**AI 主动推送**：
- AI 在对话中识别到待办/认知 → 调用 `add_todo` 或 `write_note`
- 推送的内容写入 `inbox.md`（或用户指定的文件）
- 推送后在对话中显示确认消息（"已添加到 inbox.md"）

**用户触发推送**：
- 用户在对话中说"把这个加到待办" → AI 调用 `add_todo`
- 用户说"记录一下这个认知" → AI 调用 `write_note`

### 4.4 知识库结构

**默认目录**：`~/Documents/Notes/`（用户可配置）

**文件结构**：
```
Notes/
├─ inbox.md              # AI 主动推送的待办/认知（快速捕获）
├─ 认知/                  # 用户的知识认知
│  ├─ Rust.md
│  └─ 系统设计.md
├─ 待办/                  # 按项目/主题分类的待办
│  ├─ 工作.md
│  └─ 学习.md
└─ .obsidian/            # Obsidian 配置（自动生成）
```

**inbox.md 格式**：
```markdown
# Inbox

## 待办
- [ ] 2026-11-04 10:00 完成 N 入口设计 @Cute
- [ ] 2026-11-04 11:00 调研 Obsidian MCP server

## 认知
- 2026-11-04 10:30 Obsidian 比 Logseq 更适合开发者，因为纯 Markdown + 插件生态
```

---

## 5. 配置设计

### 5.1 知识库路径配置

**配置文件**：`~/.cute/settings.json`（或 Cute 现有的设置系统）

**配置项**：
```json
{
  "knowledge_base": {
    "vault_path": "~/Documents/Notes",
    "inbox_file": "inbox.md",
    "mcp_server": "obsidian-mcp"
  }
}
```

### 5.2 MCP Server 配置

**配置文件**：`~/.cute/.mcp.json`（或项目级 `.mcp.json`）

**配置示例**：
```json
{
  "mcpServers": {
    "obsidian-mcp": {
      "command": "npx",
      "args": ["-y", "@anthropic/obsidian-mcp"],
      "env": {
        "OBSIDIAN_VAULT_PATH": "~/Documents/Notes"
      }
    }
  }
}
```

---

## 6. 实现计划

### 6.1 Phase 1：MCP 桥接（已完成 ✓）

**目标**：让 AI 能读写知识库

**已完成**：
- ✅ 创建默认知识库目录（`~/Documents/Notes/`）
- ✅ 在 `.mcp.json` 中注册 Obsidian MCP server
- ✅ 验证 AI 可以通过 MCP 读写 `inbox.md`

### 6.2 Phase 2：工作台面板骨架

**目标**：实现右侧常驻工作台面板，包含三个分区

**任务**：
1. 新增 `WorkspaceWorkbenchPanel` View（参考 `AIAssistantPanelView`）
2. 实现三个分区：待办区、消息区、对话区
3. 工作台面板挂载到右侧 dock（与 AI 助手面板同侧）
4. N 按钮点击 → 切换工作台面板显示/隐藏

**验收**：
- 点 N 可以打开右侧工作台面板
- 面板显示三个分区（待办/消息/对话）
- 面板可折叠/展开

### 6.3 Phase 3：待办区实现

**目标**：待办区可显示/编辑 Obsidian `inbox.md` 中的待办

**任务**：
1. 通过 obsidian-mcp 读取 `inbox.md`
2. 解析 `- [ ]` 待办项
3. 渲染为可勾选列表
4. 勾选后调用 `edit-note` 回写 `inbox.md`
5. 提供"添加待办"按钮，调用 AI 追加

**验收**：
- 待办区显示 `inbox.md` 中的待办项
- 勾选待办 → `inbox.md` 更新
- 添加新待办 → `inbox.md` 追加

### 6.4 Phase 4：消息区实现

**目标**：消息区复用 Cute 通知系统

**任务**：
1. 订阅 `NotificationsMailbox` 事件
2. 在工作台消息区展示通知列表
3. 点击通知 → 跳转到对应 Agent 对话或任务

**验收**：
- 消息区显示 Agent 通知
- 点击通知可跳转

### 6.5 Phase 5：对话区实现

**目标**：对话区为专属持久化 AI 对话

**任务**：
1. 创建专属对话（首次使用时）
2. 对话 ID 持久化到 `~/.cute-oss/workbench_conversation_id`
3. 每次点 N → 恢复该对话
4. 对话中 AI 可通过 MCP 读写知识库
5. AI 可主动推送待办/认知到 `inbox.md`

**验收**：
- 对话区显示专属 AI 对话
- 每次点 N 回到同一个对话
- AI 可读写知识库
- AI 可主动推送待办

### 6.6 Phase 6：增强（可选）

**任务**：
- 搜索知识库（`search_notes`）
- 知识图谱可视化（调用 Obsidian 的 graph view）
- 模板系统（快速创建特定格式的笔记）
- 同步方案（git / Syncthing）

---

## 7. 风险与缓解

### 7.1 风险：Obsidian MCP server 不成熟

**缓解**：
- 优先选社区活跃的项目（如 `@anthropic/obsidian-mcp`）
- 备选：用 filesystem MCP server（`@modelcontextprotocol/server-filesystem`）直接读写 vault 目录
- 最差情况：Cute 自己实现一个简单的 MCP server（读写 Markdown 文件）

### 7.2 风险：用户不熟悉 Obsidian

**缓解**：
- 提供快速入门文档
- 默认 vault 结构预置好（inbox.md、认知/、待办/）
- 可以不用 Obsidian，直接用任何 Markdown 编辑器看文件

### 7.3 风险：MCP 协议开销大

**缓解**：
- Phase 1 先验证 MCP 性能
- 如果 MCP 太慢，可以改成直接文件读写（牺牲结构化查询）

---

## 8. 验收标准

### 8.1 功能验收

**N 按钮**：
- [ ] N 按钮在 T 右侧可见、可点击
- [ ] 点击 N 打开右侧工作台面板
- [ ] 工作台面板可折叠/展开

**待办区**：
- [ ] 显示 Obsidian `inbox.md` 中的待办项
- [ ] 勾选待办 → `inbox.md` 更新
- [ ] 可添加新待办 → `inbox.md` 追加

**消息区**：
- [ ] 显示 Cute 通知（Agent 消息）
- [ ] 点击通知可跳转到对应对话/任务

**对话区**：
- [ ] 显示专属 AI 对话
- [ ] 每次点 N 回到同一个对话（持久化）
- [ ] AI 可读写知识库（通过 MCP）
- [ ] AI 可主动推送待办到 `inbox.md`

**知识库**：
- [ ] 用 Obsidian 打开 vault 可以看到推送的内容

### 8.2 性能验收

- [ ] 工作台面板打开时间 < 500ms
- [ ] MCP 读写延迟 < 1s
- [ ] 不阻塞 Cute 主线程

### 8.3 兼容性验收

- [ ] macOS / Linux / Windows 都能用
- [ ] 不依赖 Obsidian 安装（可以只用文件）
- [ ] 知识库目录可配置

---

## 9. 参考资料

- Obsidian 官网：https://obsidian.md
- MCP 协议：https://modelcontextprotocol.io
- Obsidian MCP server：https://github.com/anthropics/obsidian-mcp（假设存在）
- Cute MCP 客户端：`crates/mcp/`
- Cute Agent 对话：`app/src/ai/`

---

## 10. 开放问题

1. **N 入口位置**：底部状态栏 vs 左侧活动栏？（参考 T 的位置）
2. **N 专属对话**：是否每个 N 入口有独立对话？还是复用当前窗口的 Agent 对话？
3. **知识库初始化**：首次使用时是否自动创建默认 vault 结构？
4. **MCP server 选择**：用 `obsidian-mcp` 还是 `filesystem` MCP？

---

**下一步**：用 cwork-do 执行实现，从 Phase 1 开始。
