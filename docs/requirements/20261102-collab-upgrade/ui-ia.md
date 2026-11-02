# UI/IA：Agent Group 协作升级（US-1 / US-3 视图面）

- **作者**：ui-ux
- **日期**：2026-11-02
- **状态**：已冻结（coordinator 采纳；覆盖「三者同侧栏」过时口径）
- **对表**：`PRD.md` 交互对齐段 · `tech-design.md` §2.3 / §3.5 / §4.6 / B3
- **消费方**：`app/src/pane_group/pane/agent_group_view.rs`（B3）
- **数据源**：crate 只读投影 `open_blocker_rows` / `task_board_rows`（禁止扫 Chat 正则冒充）

## 0. 设计立场（少即是多）

侧栏 220 已经塞满成员态。再把阻塞塞进去 = 成员黄点 + 阻塞黄条双重噪音，我看不下去。

**冻结分层：**

| 层 | 落点 | 职责 |
| --- | --- | --- |
| 告警层 | 消息流顶 sticky | 未关闭阻塞（有才显） |
| 次级层 | 侧栏成员下折叠 | 任务板（同源投影） |
| 顶栏 30px | 维持现状 | 成员态聚合，**不加**任务板 |

**禁止**：侧栏「成员 → 阻塞 → 任务」三栈；拓宽 220；假锚点跳转；ledger / 事实卡 UI（P1）；勾选核验 UI（P1）。

---

## 1. 页面骨架（相对现有 render）

```
main_layout (column)
├─ top_bar                         // 现有 30px：工作中 N · 等待 M · 失败 K
├─ render_blocker_strip            // 【新增】top_bar ↔ 中间区之间；空不占位
└─ middle_area (row)
   ├─ messages_scroll              // 现有消息流
   └─ sidebar 220
      └─ render_members_sidebar
         ├─ 「成员」段头 + roster 循环   // 现有
         ├─ 分隔（1px surface 线 / 8px 间距）
         └─ render_task_section        // 【新增】成员循环之后
```

`render_blocker_strip` **不进** `render_members_sidebar`。插入点：`main_layout.add_child(top_bar)` 之后、`middle_area` 之前。

---

## 2. `render_blocker_strip`（US-3）

### 2.1 数据

消费 `open_blocker_rows(now_ms) → Vec<BlockerRow>`：

| 字段 | UI 用法 |
| --- | --- |
| `blocker_id` | 行 key；不直接展示 |
| `kind` | 短标 `[阻塞]` / `[待决]` |
| `opener_name` | 发起人 |
| `summary` | **≤36 字**（crate 已截；view 再兜底 ellipsis） |
| `waited_minutes` | `Xm` 右对齐弱文 |
| `owner_name` | 默认 coordinator 名 |
| `source_message_id` | 点击 → `ScrollToMessage`；空则灰显 |
| `escalated` | true → 警告态 +「待你决策」弱标 |

### 2.2 布局与视觉

- **位置**：sticky 于消息列顶部（视觉上贴在 top_bar 下、滚消息时条仍可见；实现可用固定高度条，不随 `messages_scroll` 滚走）
- **高度**：单行 28–32px；展开「还有 N」后按行增高，**默认最多 3 行**
- **背景**：`theme.surface_1()`；左边 3px 竖条用 `theme.ui_warning_color()`（不只靠色，短标文字并存——色盲可辨）
- **空态**：**整段不渲染**（零高度、无「暂无阻塞」空壳）
- **截断**：`rows.len() > 3` → 显前 3（最旧在上）+ 末行弱链「还有 N 条」；点击展开本会话全部未关闭项（仍不进侧栏）
- **超时态**（`escalated` 或 `waited_minutes ≥ 10`）：竖条/短标加强 warning；行尾追加「待你决策」；**不闪烁**、不弹模态

### 2.3 行内容（单行密排）

`[阻塞|待决] · {opener_name} · {summary≤36} · {Xm} · {owner_name}`

- 字号：与成员副标题同级（≈10–11）
- 可点行：`cursor` 可点反馈；hover 微亮 `surface`（150–200ms，不用 scale）
- **有 `source_message_id`**：整行可点 → 派发 `AgentGroupAction::ScrollToMessage { message_id }`（B3 新增；滚 `messages_scroll` 到对应气泡并短时高亮）
- **无锚点**：文字色降为 `disabled_text` / `sub_text`；右侧灰标「无锚点」；**不可点**、不派发假跳

### 2.4 关闭反馈

条移除时机 = crate `closed_at.is_some()` 后投影消失。不另开历史抽屉；留痕靠原聊天气泡。

---

## 3. `render_task_section`（US-1）

### 3.1 数据

消费 `task_board_rows(now_ms) → Vec<TaskBoardRow>`：

| 字段 | UI 用法 |
| --- | --- |
| `task_id` | 行 key |
| `worker_name` | 负责人 |
| `status` | 状态点 + 短标（待办/进行/完成/失败/取消） |
| `description_truncated` | **≤28 字**（220 不双行；crate 截 + view ellipsis） |
| `updated_at` | 相对时间右对齐（`刚刚` / `Xm` / `Xh`） |
| `dispatch_message_id` | 有则整行可点滚消息；无则灰显 |
| `artifact_count` / `missing_artifacts` | 缺产物 → 行右「缺」标 |

范围：`Pending|InProgress` 全量 + 本会话最近终态 ≤5（crate 已裁）。

### 3.2 布局与视觉

- **位置**：`render_members_sidebar` 成员循环**之后**；先画 1px 分隔 + 8px 间距
- **段头**：`任务 · N`（N = 当前投影行数）；字色 `sub_text`
- **折叠**：
  - N=0 → **默认收起**；段头可点展开，展开后只见空态文案
  - 有 `Pending|InProgress` → **默认展开**
  - 仅终态行 → 默认收起（避免侧栏被历史刷满）
- **行高**：单行 ≈22–24px；禁止双行 description
- **状态点**：8px；语义对齐成员点——进行=accent、完成=绿、失败=`failed_block_color`、待办=弱化；**不只靠颜色**，短标文字并存

### 3.3 行内容（单行密排）

`● {worker_name} · {短标} · {description≤28} …… {相对时间}`

- 缺产物（`missing_artifacts` / enforced 且 count=0 且非终态）：行尾「缺」用 warning 色文字（非emoji）
- **有 `dispatch_message_id`**：整行可点 → `ScrollToMessage { message_id: dispatch_message_id }`
- **无锚点**：整行 `sub_text`/`disabled`；右侧灰标「无锚点」；**不可点**

### 3.4 空态（硬）

- N=0：**不画表头列名**；弱文案一行「等待分派」（`sub_text`）
- 不画空表格线、不画「暂无任务」大插画

### 3.5 完成气泡（顺带约束，P0）

任务 Completed 后聊天气泡可只读展开「交付物 N」；**不做**逐条勾选核验（P1）。

---

## 4. `ScrollToMessage`（B3 必做）

```
AgentGroupAction::ScrollToMessage { message_id: String }
```

行为：
1. 在 `group.messages` 找 id；找不到 → no-op（不 toast 刷屏）
2. 找到 → `messages_scroll` 滚至该气泡可见
3. 目标气泡短时高亮（≈800ms 后消退；尊重后续若接 `prefers-reduced-motion` 则改为静态边框）
4. **禁止**为无锚点行合成假 id

---

## 5. 视觉 token（跟现有 theme，禁硬编码色）

| 用途 | Token |
| --- | --- |
| 条/侧栏底 | `theme.surface_1()` |
| 主文 | `theme.foreground()` / `main_text_color` |
| 弱文 / 空态 / 无锚点 | `theme.sub_text_color(bg)` / `disabled_text_color` |
| 阻塞强调 | `theme.ui_warning_color()` |
| 进行中 | `theme.accent()` |
| 完成 | `theme.ui_green_color()` |
| 失败 | `theme.failed_block_color()` |

侧栏宽度锁 **220**；阻塞出侧栏后任务段才塞得下——这是本方案成立的前提，禁止回潮加宽。

---

## 6. 交互时序（给 frontend 的状态机直觉）

1. 分派成功 → 任务段出现行（有锚可点）→ 点行滚到 `TaskDispatch` 气泡
2. worker 报 `[阻塞]` → 流顶条出现（有 `source_message_id`）→ 点条滚到源消息
3. 缺产物拒完成 → 任务行打「缺」；成员点变 Waiting（弱化、不写字）；流顶可出现「交接物缺失」类阻塞（若 model 推了系统消息并 observe）
4. `UNBLOCK` / 引用式 `[决策]` → 对应条消失；未引用的条留下（宁漏勿误）
5. ≥10min 未关 → 条进警告态 +「待你决策」；不自动改派

---

## 7. 走查清单（B3 合入 · QA/我按此卡 1～8）

1. **分层**：阻塞只在流顶；侧栏只有成员 + 任务；无「三者同侧栏」
2. **空阻塞**：无未关闭项时流顶零占位（不留空壳条）
3. **空任务**：N=0 收起；展开仅见「等待分派」；无表头空表
4. **字数**：任务 description 视觉 ≤28 字不换行；阻塞 summary ≤36
5. **阻塞上限**：默认最多 3；第 4+ 走「还有 N 条」
6. **无锚点**：任务行 / 阻塞行均灰显「无锚点」且不可点；不派发假 `ScrollToMessage`
7. **有锚点**：点击滚到对应消息；气泡有可见高亮反馈
8. **缺产物**：进行中缺 artifacts 的任务行有「缺」标；完成气泡只读「交付物 N」（无勾选）

附赠（不挡合入但打回潮）：顶栏仍无任务板；侧栏宽度仍 220；无 ledger/事实卡入口。

---

## 8. 非目标（验收反例）

- 侧栏再堆阻塞列表 / 第三列 / 加宽 220
- 顶栏塞任务板或阻塞计数徽章（计数可观测走日志，P0 UI 不抢）
- 拖拽改派、甘特、跨群聚合
- 假锚点、Chat 正则冒充任务行
- 勾选核验、SharedFactLedger UI、自动重派动效

---

## 9. 给各角色的接口契约

| 角色 | 要什么 |
| --- | --- |
| @backend | 投影字段稳定：`TaskBoardRow.dispatch_message_id: Option<String>`、`BlockerRow.source_message_id: String`（开条必带；历史无锚在 view 当空处理）、`description_truncated`/`summary` 已截 |
| @frontend | 按本文 §1–4 接线；新增 `ScrollToMessage`；**禁止**按旧「成员→阻塞→任务」实现 |
| @qa | 合入走查 §7 的 1～8；空态/无锚点/最多 3 任一条失败 → 拒签 B3 |
| @architect | tech-design B3 已与本文同向；勿再写三者同侧栏 |

**本文即 B3 对表真源。** 与本文冲突的草图/口播一律作废。
