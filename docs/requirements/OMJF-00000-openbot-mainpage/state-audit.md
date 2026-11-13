# OMJF-00000 全量状态审计 + 全场景推演台账（v1）

> 方法：4 路只读并行审计（状态权威 / 动作链路 / 生命周期持久化 / 开源功能对账）+ 关键结论本人实测复现。
> 铁律：本文件只记事实与 file:line 证据，不含补丁式修复。所有"已修"声明必须同时给出**数据生产者存在性**证据，否则视为空转。

## 0. 根因（一条）

**没有单一权威状态源。** 视图用 `fs::read_dir` + 文件 mtime 现扫出各自的影子快照，而真权威在 `AgentGroup` / `AgentStorage` 里；两边口径不同、无失效检测、主键不一致。下面所有类别的缺陷都是它的派生物。

实测证据：
- `crates/cuteui_core/src/core/app.rs:3127` `notify()` 只把单个 `view_id` 加入 `window_invalidations.updated` → **每视图粒度**，不 notify 就不重渲染。
- `app.rs:1526-1541` `dispatch_global_action_internal` 未注册名**静默 return（无 warn）**。
- sanitize 实测（本会话执行）：`a b`、`a_b`、`a/b`、`a.b` → 全部 `a_b.json`。

## 1. P0：会丢用户数据（我自己逐条验实）

| # | 隐患 | 证据 | 触发 |
|---|---|---|---|
| P0-1 | 存档损坏/解析失败 → 当"不存在" → 建空群 → `Drop` 写回同路径 = **不可逆毁档**，无备份无提示 | `agent_group_model.rs:403-407`(None) → `:1106 new_with_greeting` → `:725-731 impl Drop { save_group_state(&self.group) }`；`lib.rs:1296-1300 from_archive_json{ .ok()? }` | 半截 JSON / 手工编辑 / 字段漂移 |
| P0-2 | 改名/删群**不更新 SQLite `agent_group_panes` 映射**，且活模型 `Drop` 按 `group.name` 反推路径全量回写 → **删掉的群/旧名档复活**、重启按旧名建空档 | `rename_group_archive:553-580`、`delete_group_archive:542-548` 内**零** SQLite 操作（实测 grep）；`sqlite.rs:1477-1489/2684-2697` 是唯一读写处 | 改名后关 tab；删群后重启 |
| P0-3 | 同一存档可被多个 `AgentGroupModel` 实例持有并互相全量覆盖：**无去重、无锁** | `view.rs:10162-10270 add_tab_with_pane_layout` 内 grep `group_name/iter/find` **为空**；`agent_group_model.rs` grep `Mutex\|RwLock\|lock()` **为空**；入口 `view.rs:5562`(点agent) 与 `:5632`(点群) 两处 | 连点、双入口开同群 |
| P0-4 | `ensure_agent_conversation_group` **只判路径存在**，不校验 `kind`/成员 → 主键实为"agent 名" | `agent_group_model.rs:586-599`（`:590 if group_state_path(&name).exists() { return Ok(name) }`） | 重名 agent；删后重建同名 → **继承别人的全部聊天历史**；sanitize 碰撞两 agent 共档 |
| P0-5 | 后台保存线程"合并突发"**不分群** → 某群整批消息永不上盘 | `agent_group_model.rs:645-669`（`while let Ok(newer)=rx.try_recv(){ latest=newer }`，通道满只 `log::warn`） | ≥2 群并发变更 |
| P0-6 | `save_debounced` 300ms 窗内**直接 return，无 trailing save**，且 `LAST_SAVE_MS` 是跨群共享 thread_local | `agent_group_model.rs:1143-1164` | 连续加减成员/扩编 → 静默丢库 |

## 2. P0：交互直接不可用

| # | 隐患 | 证据 |
|---|---|---|
| P0-7 | 两个右键菜单弹出后**关不掉且持续挡住面板**（没订阅 `Event::Close`，菜单带 `prevent_interaction_with_other_elements`） | `left_panel.rs:326-331`、`right_panel.rs:541-546` 无订阅；对照标准写法 `code/file_tree/view.rs:2384`、`settings_view/mod.rs:1537` |
| P0-8 | `"root_view:workspace_action"` **全仓无注册**，6 个派发点静默 no-op（点会话/新建会话/新建任务/点成员建新会话） | 注册名清单实测（`app:*`、`root_view:open_*`、`workspace:*`，无 `workspace_action`）；派发点 `agent_sidebar.rs:886,893`、`left_panel.rs:894,901`、`right_panel.rs:794`、`agent_group_view.rs:2429` |
| P0-9 | **侧栏搜索不刷新**：订阅闭包 `(\|view, _\|)` 写 `search_query` 却不 notify 子视图（框架是每视图失效粒度） | `left_panel.rs:304-311`、`right_panel.rs:529-536`；对照 `create_agent_dialog.rs:193-198` 有 `ctx.notify()` |
| P0-10 | 右键菜单位置恒在窗口角上，不在光标处（回调 `position` 被丢弃） | `agent_sidebar.rs:519 _position`、`agent_group_sidebar.rs:1031`；overlay 固定 offset `left_panel.rs:1426-1433`、`right_panel.rs:2624-2631`；正确样板 `agent_group_view.rs:1907-1919` |

## 3. P1：假状态与重复权威（"UI 壳"）

**3.1 我本轮打的补丁里，哪些是空转（自我纠正，必须回炉）**

| 我的改动 | 真实结论 | 证据 |
|---|---|---|
| `group_status_from_tasks` | ❌ **空转**：输入来自扫 `agent_groups/{stem}/tasks/*.json`，**全仓零生产者** → `tasks` 恒空 → 恒返回 `Paused` → 右栏每个群永远灰"已暂停"。单测只证明"纯函数对空输入返回 Paused"，**没验数据有没有生产者** | 读侧 `agent_group_sidebar.rs:356-410`；实测 `grep join("tasks") app/src crates` 仅 2 命中（此处读 + `storage/mod.rs:461 TaskStorage→projects/...`，而 `TaskStorage::` 零调用者）；写侧实测为空。真权威 = `AgentGroup.active_tasks`（`lib.rs:521`），只在 model 内部读（`:1890/3186/3230`），侧栏不碰 |
| `status_from_backend_availability` | ⚠️ **半真**：Offline/Error/Idle 真了；`Online/Working` 永不产生（函数不可达），且用的是视图侧与 crate **同名零交集**的 `AgentStatus`（视图 5 值 / crate 7 值），无转换 | `agent_sidebar.rs:56-64`；`lib.rs:129-150` |
| `GroupKind` + 过滤 | ✅ 消费者**确实先读 `kind`**（审计说"靠名字猜"不准确），但仅在旧档缺 `kind` 时兜底名字判定；而 P1-3 的改名路径会把旧档补写成 `Workgroup` → 兜底永久失效，**单聊档改名一次即永久变工作群** | `agent_group_sidebar.rs:220-234`；`agent_group_model.rs:570-573` + `lib.rs:473-477/525-528`（`serde(default)=Workgroup` 且序列化总写回） |

**3.2 重复权威 / 假字段（top）**

- R1 任务：真权威 `active_tasks`（群档内）vs 死目录 `agent_groups/{stem}/tasks/` vs 死 `TaskStorage`；且字符串口径不相交（视图 `"done"/"in_progress"` vs crate 序列化 `"Completed"/"InProgress"`）→ 即便补上生产者也全落 `Todo`。
- R2 群身份：`name`→文件名（事实主键）vs `AgentGroup.id` Uuid（只进审计）vs 侧栏 `group_id`=file_stem vs 死码 `AgentGroupManager`(id-keyed)。
- R5/P1-5 头像色：权威 `AgentConfig.avatar_color`（已落盘 `storage/mod.rs:51/69`）被左栏忽略、改按文件名哈希（`agent_sidebar.rs:234`）；右栏按名读权威色（`agent_group_sidebar.rs:250-256`）→ **同一 agent 左右两栏两种颜色**。而创建弹框**没有颜色/头像选择器**（`create_agent_dialog.rs:58-63,675-682`）→ 该字段永远默认靛蓝。
- R7 时间：侧栏用文件 mtime 排序/判活跃，权威 `updated_at`/`timestamp_ms` 就在同一 JSON 里没读。
- R9 建群群名：`create_group_form.group_name` 与 `group_name_editor` buffer 两处存，Confirm 只读前者，预填要写两处（`right_panel.rs:2536-2539`，注释自认残留脏名）。
- **`revision` 有 7 处写、0 处读**（`lib.rs:512`）——本仓已具备"侧栏快照失效检测"的钥匙，无人使用。
- `session_ids` 不落盘（`agent_group_model.rs:690/1095/1125`）→ 文档承诺的 `--resume` **跨重启必断**。

**3.3 死链 / 空壳 / 误导源**

- 「设置」菜单两处空转（只写 `selected_*`/`expanded_*`）：`left_panel.rs:1203-1209`、`right_panel.rs:2558-2564`；`expanded_*` 全仓只写不读。
- 从未被 `render` 调用的列表函数 4 个：`render_conversation_list`/`render_new_conversation_button_for_agent`（`agent_sidebar.rs:531/625`）、`render_task_list`/`render_new_group_button`+`render_new_task_button`（`agent_group_sidebar.rs:709/893/806`）→ 其内派发点全部不可达。
- 死码第二实现：`agent_group_sidebar.rs:1109-1119` 裸 `fs::remove_file` 删群（绕 sanitize、不刷新右栏）；`add_member_to_group`/`remove_member_from_group`（`:604-636`）仅测试引用，注释自称"供群设置 UI 调用"而该 UI 已不存在。
- 孤儿模块 1197 行零引用：`app/src/workspace/view/center_view/{chat_view.rs,kanban_view.rs}`（除 `view.rs:26 pub mod`）。
- 侧栏折叠功能"代码全在、无入口"：`toggle_collapsed`/`is_collapsed` **零调用**；"拖到阈值自动折叠"未实现（参考 rakazo `use-sidebar-resize.ts`）。
- 群改名复用建群弹窗但文案/校验不切换：标题恒"创建工作群"、按钮恒"创建"、`can_create` 要求 ≥1 成员而 rename 分支丢弃成员勾选。
- 假 markdown：`strip_markdown` 只 `replace("```","")`（`agent_group_view.rs:106-108`）。
- 右栏自动刷新订阅被注释掉（`right_panel.rs:578-588`）→ 加减成员后靠手动 ↻。
- 删除 agent 只删 `agents/{id}.json`：**群成员是加群瞬间的名称快照、不存 agent_id**（`GroupMember` 无该字段）→ 幽灵成员（成员数虚高、花名册列出已删 agent 且仍能 @ 起 CLI）；其单聊档既不在左也不在右 → **UI 再也删不掉**。
- 静默失败遍地只 `log`：`left_panel.rs:365/887`、`right_panel.rs:2476`、`agent_group_view.rs:2498/2510`；`save_group_state` 返回 `()`（4 条失败分支只 log）而 `create_group_archive` 忽略其结果直接 `Ok(())`。

## 4. 生命周期结论（10 场景）

闭环：建 agent（除颜色/排序/原子性隐患）、建群落库、点 agent 开单聊、群内加减成员（活模型路径）、@/广播路由、消息主时间线落盘。
坏：删 agent（幽灵成员+游离单聊档）、群改名（引用方全不动 + sanitize 名污染 + 兜底判定永久失效）、重启恢复（session/执行史/折叠态不恢复；损坏档被覆盖；SQLite↔JSON 主键不同步造空档）。

## 5. 设计前置决策（需用户拍板，见对话）

D1 群主键：`id` 化（迁移 name-keyed 档 + 同步 SQLite 映射）/ 还是"群名不可变 + 另设 display_name"。
D2 状态权威层：新建 `Model` 单一持有 agents/groups 快照 + 变更事件（用现成 `revision`），视图停止扫盘。
D3 任务/状态字段：一律改读群档内 `active_tasks`/`members[].status`；删死目录与死 `TaskStorage`。
D4 头像/颜色：创建弹框补颜色+头像选择并落库；两栏统一读 `AgentConfig.avatar_color`。
D5 数据安全闸门：解析失败禁止写回 + 备份；同群单实例（tab 按群 id 复用）；写盘返回 Result 并向 UI 冒错。

## 6. 新增参考项目对账：HarnessHub（github.com/wyzz973/HarnessHub，MIT）

用户 2026-11-11 追加。定位：**一个对话用上本机多个编码 harness（Claude Code / Codex / OpenCode /
Hermes / DeepSeek / OpenClaw），每家沿用自己的安装、登录与模型** —— 与我们的
`local_agent_detector.rs`（目录/探测/安装）+ `cli_backend.rs`（harness 适配）+ 群协作是同一功能域。
按项目铁律：**只移植功能逻辑与不变量，不抄它的 Web UI**。

| # | 它的功能逻辑 | 我们审计里对应的既有缺口 | 转成任务 |
|---|---|---|---|
| H1 | **只认官网渠道安装，且运行任何命令前先逐条预览**（安装/升级/卸载都是） | `local_agent_detector.rs:72-95` 直接 `sh -c install_cmd`，**无预览无确认**；且目录里安装命令有事实错误（`:104` gemini 写成 `@anthropic/gemini-cli`，claude/codex URL 未核实，审计 1b 已点名） | **N1** |
| H2 | **能力矩阵**：逐家记录 27 项原生功能，每项带来源与证据；"列在目录里"≠"可驱动" | 我们只有单一布尔 `CliBackend::supports_detailed_execution()`（`cli_backend.rs:44-52,113-115,201-203`）→ codex/trae 直接无执行详情（审计 10e）；且目录与可驱动未分层（审计 remote/`endpoint_url` 无校验） | **N2** |
| H3 | **审批停在输入框位置：`⏎` 允许一次、`esc` 拒绝**；默认不越权 | 我们 `AGENT_GROUP_BYPASS_PERMISSIONS` **默认开**（`resolve_bypass_permissions`，`bypass_permissions` setter 还 `#[allow(dead_code)]` 无 UI 入口）→ 用户从未被问过就绕过权限 | **N3** |
| H4 | **对话归宿主，每家保留自己的原生会话；回到已有原生会话只补它没见过的增量**（交接单 + 上下文预算 + 明示省略了什么） | 我们 `session_ids` 只在内存、**不落盘**（审计 P2-12，`model.rs:690/1095/1125`）→ 重启全员 CLI 冷启动、`--resume` 断链；`build_worker_context_prompt` 每次全量拼历史、无"省略了什么"的说明 | **N4**（与 A1/B1 同期） |
| H5 | **事实先提交再发布**（先写 DB 再显示）、刷新如实重放、**结果未知的执行不自动重跑** | 与我们本轮 S1/S5 方向一致（写失败必须回传、坏档不得覆盖）；"结果未知不自动重跑"我们**完全没有**对应机制（进程被 kill_on_drop 后无"未知态"记录） | **N5** |
| H6 | **诚实的状态分层**：已设计 / 已实现 / 合成测试通过 / **真实 harness 通过** 分开表述，未完成项同样写明 | 正是本轮方法论的解药：我此前把"纯函数编译过 + 单测绿"当成"功能可用"（群状态空转事件） | 已并入 plan v4 §0 铁律 R-1/R-5，并作为汇报口径 |

**结论**：HarnessHub 不提供新的 UI 参考（它自己就是 Web），但在 **harness 治理**上比我们做得深，
其中 H1（安装前预览确认）与 H3（默认不 bypass）是**安全边界**类，优先级应排在 C 阶段之前。
