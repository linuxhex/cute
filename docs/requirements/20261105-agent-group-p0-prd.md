# PRD：群组功能 P0 三件套

- 日期：2026-11-05
- 作者：product-manager
- 状态：已定稿（v2：修正需求 1 数据源依赖、看板列映射写死、需求 3 接口确认结论合入）
- 范围：Agent Group Chat 的任务看板、消息流、成员状态三处 P0 体验升级
- 非目标：多 harness 接入、跨群依赖可视化、群模板（P2，不在本期）

## 背景

Agent Group Chat 已具备协调者 + worker 编排、消息路由、任务分派与状态持久化（`crates/cute_agent_group`、`app/src/pane_group/pane/agent_group_*.rs`）。当前三个体验断点导致用户不信任群组状态、无法快速定位关键信息：

1. 任务看板是平铺列表（`task_board_rows()`），多任务并行时看不出谁卡在哪
2. 消息流多类型混排（Chat/TaskDispatch/System/Error），agent 输出刷屏，关键信息被淹没
3. `AgentStatus` 依赖消息解析更新，agent 静默干活时 UI 长时间无变化，无法区分「卡死」和「在跑」

三条是一个闭环：看得见状态 → 看得懂消息 → 信得过看板。

---

## 需求 1：任务看板分列可视化

### 用户故事

- As a 多 agent 并行干活的用户, I want 任务按状态分列展示、Blocked 任务一眼可见, so that 我不用逐条扫列表就能判断哪个任务需要我介入。

### 功能要求

1. 看板按 `TaskStatus` 分列：Pending / In Progress / Blocked / Done（Failed/Cancelled 归入 Done 列并标红/灰）
2. Blocked 任务卡片高亮，展示卡点摘要（任务描述 + 最近一条该成员的 Blocked/Error 消息截断到 80 字符）
3. 任务卡片显示：成员名、任务描述、当前状态图标（沿用 `AgentStatus::icon()`）、已进行时长
4. 列内按 `updated_at` 倒序；Done 列默认只显示最近 10 条，可展开
5. **数据源依赖（修正，原「纯 UI 零依赖」不成立）**：需 backend 改 `task_board_rows()` 三处（详见交互稿 §0）：
   - **G1**：`TaskStatus` 无 Blocked 态。**已拍板：用派生映射，不改状态机**——成员 `AgentStatus::Blocked` 映射到其 InProgress 任务，该任务在看板归入 Blocked 列。理由：与需求 3「心跳不污染状态机」同一哲学，加 `TaskStatus::Blocked` 影响面大且无独立数据来源。
   - **G2**：终态任务截断从 `truncate(5)` 改为 `truncate(10)`，`TaskBoardRow` 增加 `terminal_total: usize` 字段供「展开全部 (N)」显示总数。
   - **G3**：`TaskBoardRow` 增加 `blocker_summary: Option<String>`（最近一条该成员 Blocked/Error 消息截 80 字），由 model 层拼好，UI 不做消息回查。
   - 均为内存字段扩展，不新增持久化字段。

### 看板列映射（写死，实现与测试以此为准）

| 看板列 | 数据来源 |
|---|---|
| Pending | `TaskStatus::Pending` |
| In Progress | `TaskStatus::InProgress` 且所属成员非 `AgentStatus::Blocked` |
| ⚠ Blocked | `TaskStatus::InProgress` 且所属成员 `AgentStatus::Blocked`（G1 派生） |
| Done | `TaskStatus::Completed` / `Failed` / `Cancelled`；Failed 保留 ❌ 图标 + danger 色成员名，Cancelled 灰化 |

边界：成员无 InProgress 任务但状态为 Blocked → 不产生 Blocked 卡片（Blocked 只挂任务，不挂成员）；成员 Blocked 且有多个 InProgress 任务 → 全部归入 Blocked 列。

### 验收标准（Given-When-Then）

- **GIVEN** 一个含 2 个 Pending、2 个 InProgress、1 个 Blocked（成员 `AgentStatus::Blocked` 派生）、3 个 Completed 任务的群 **WHEN** 打开看板 **THEN** 四列各显示 2/2/1/3 张卡片，Blocked 卡片有高亮样式和卡点摘要（`blocker_summary`）
- **GIVEN** 某成员状态为 Blocked 但无 InProgress 任务 **WHEN** 打开看板 **THEN** Blocked 列不出现该成员的卡片（Blocked 只挂任务不挂成员）
- **GIVEN** 某成员 Blocked 且有 2 个 InProgress 任务 **WHEN** 打开看板 **THEN** 2 张卡片均归入 Blocked 列，In Progress 列不含它们
- **GIVEN** 某任务从 InProgress 转为 Blocked **WHEN** 状态更新消息到达 **THEN** 卡片在 1 次刷新周期内移动到 Blocked 列，无需手动刷新
- **GIVEN** Done 列已有 15 条 **WHEN** 打开看板 **THEN** 默认显示最近 10 条且有「展开全部 (15)」入口
- **GIVEN** 群内无任务 **WHEN** 打开看板 **THEN** 显示空态引导文案（「派一个任务试试」），不显示空列头

---

## 需求 2：消息流降噪与折叠

### 用户故事

- As a 需要从长消息流里找结论的用户, I want 系统/路由消息默认折叠、Error 和 @我 的消息醒目、能按成员过滤, so that 我能在 3 秒内定位关键信息而不是翻十分钟刷屏。

### 功能要求

1. System 与 TaskDispatch 类型消息默认折叠为单行摘要（发送者 + 首行内容），点击展开全文
2. Error 消息始终不折叠，带醒目样式（红底/红边）；消息中含 `@<我的名字>` 的置顶标记（不改变时间序，加视觉标记）
3. 消息流顶部提供按成员过滤的快捷入口（点击成员名即过滤，再次点击取消）
4. 折叠状态不持久化——每次进入群聊默认折叠，保持实现简单
5. 过滤只影响渲染，不影响消息存储与 `recent_messages()` 语义

### 验收标准（Given-When-Then）

- **GIVEN** 消息流含 50 条 System + 10 条 Chat + 2 条 Error **WHEN** 打开群聊 **THEN** System 折叠为 50 行单行摘要，2 条 Error 完整展示且样式醒目
- **GIVEN** 折叠的 System 消息 **WHEN** 点击摘要行 **THEN** 展开显示全文，再次点击收起
- **GIVEN** 消息流含成员 A/B/C 的消息 **WHEN** 点击成员 B 的名字过滤 **THEN** 只显示 B 的消息，且过滤状态有明确 UI 指示；点击指示可取消过滤恢复全部
- **GIVEN** 一条 Error 消息 **WHEN** 它到达时用户在群聊底部 **THEN** 无需滚动即可看到它（若用户已向上滚动历史，不打断滚动位置，仅在过滤指示区提示新 Error 数）

---

## 需求 3：成员状态心跳与运行时长提示

### 用户故事

- As a 把长任务挂后台跑的用户, I want 每个成员显示「已运行 X 分钟」和最近活动时间，长时间无输出时有明确提示, so that 我能区分 agent 是在干活还是已经卡死。

### 功能要求

1. harness 侧为每个活跃 agent 进程维护 `last_output_at` 时间戳（每次读到 stdout/stderr 即更新）
2. UI 成员列表每项显示：状态图标、状态名、距最近一次输出的时长（「活跃 12s 前」）
3. Working 状态且超过阈值（默认 120s，可在 settings 配置）无输出时，状态行追加提示「⚠️ 已 X 分钟无输出」，样式弱于 Blocked 但可辨识
4. 该提示只是 UI 判定，**不**自动改写 `AgentStatus`（避免心跳误报污染状态机，这是与 harness 的接口边界：harness 只上报时间戳，判定归 UI）
5. `last_output_at` 不持久化，进程重启后从启动时间起算

### 验收标准（Given-When-Then）

- **GIVEN** 某 worker 持续输出 **WHEN** 查看成员列表 **THEN** 该成员显示「活跃 Ns 前」且 N 随输出实时刷新
- **GIVEN** 某 Working 状态成员 150 秒无任何输出 **WHEN** 查看成员列表 **THEN** 显示「⚠️ 已 2 分钟无输出」；**WHEN** 该成员恢复输出 **THEN** 提示在 1 次刷新周期内消失，状态仍为 Working
- **GIVEN** 某 Waiting 状态成员长时间无输出 **WHEN** 查看成员列表 **THEN** 不显示无输出警告（警告只对 Working/Spawning 生效）
- **GIVEN** 重启 cute 恢复群聊 **WHEN** 成员列表渲染 **THEN** 时长从恢复时刻起算，不显示穿越的巨大数值

---

## 优先级与依赖

| 需求 | 优先级 | 预估 | 依赖 |
|---|---|---|---|
| 1 看板分列 | Must | 3-5 天 | **依赖 backend 改 `task_board_rows()`（G1/G2/G3，交互稿 §0）**，UI 部分可先按契约占位并行 |
| 2 消息降噪 | Must | 2-3 天 | 无，纯 UI，可与 1 并行 |
| 3 状态心跳 | Must | 2-4 天 | harness 接口已由 architect 确认：现有 `set_message_callback` 回调即心跳信号，`last_output_at` 由回调触发更新，无需新增通道。backend 改 harness、frontend 改 UI，可开工 |

## 整体完成定义（DoD）

新建 3 worker 群、派 3 个任务、最小化窗口 10 分钟后回来：能在看板一眼看出各任务状态且无一条与实际进程不符；消息流中最近一条 Error 和最近一条派给某成员的任务可在 3 秒内定位；Working 成员显示实时活跃时长。此 DoD 直接交 @qa 作为回归验收场景。

## 开放问题（需拍板）

1. 心跳阈值默认 120s 是否合适？建议先按 120s 实现、settings 可调，上线后按实际观察调整
2. 需求 2 的「@我 置顶标记」是否需要支持多成员名匹配（如 @pm @qa 同时出现）——建议支持，实现成本相同
