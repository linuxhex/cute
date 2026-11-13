# OMJF-00000 实现计划 v4（经对抗性审查修订）

> v3 被独立审查判为"不能作为执行文档"：A1↔F2 数据源自相矛盾、C6 会推翻 A1/A2、S1/S2 机制缺失被低估、15 条审计隐患无对应任务。
> v4 已逐条修订，关键断言均由本人复验（见每行"复核"）。事实底稿：`state-audit.md`。

## 0. 验收铁律（沿用 v3 §0，R-1 补强）

- **R-1 生产者存在性证明**：UI 派生字段的测试必须`用权威写入 API 造真数据 → 走真实加载 → 断言派生值`。
  **v4 补强**：禁止"手改 JSON 塞字段"当造数据（那是喂字面量的变体，v3-F1 验收就犯了这个错）；必须走生产写入路径（如 `open_task_for`→`dispatch_chat_task`）。
- **R-2 数据源单点声明**：字段写不出生产者 = 不许出现在 UI。
- **R-3 静默失败零容忍** → **v4 落成任务 X1**（v3 只有原则没有落点，S5/U1 的"冒到 UI"无处可冒）。
- **R-4 不可逆操作闸门**：存在但解析失败 → 禁止覆盖，先备份；**v4 补读侧**（v3 只治写侧）。
- **R-5 编译≠可用**：`cargo build -p cute` + `cargo test -p cute -p cute_agent_group -p cuteui_core --lib`（v3 门禁漏了后两个包，而多数改动落在 crate 内）。

## 1. 状态源与实例权威图（v4 新增，先于一切任务）

**唯一权威 = 存档 ∪ 活模型注册表**（v3 的 A1 只写"存档"，与 F2 冲突，现收口）：

| 数据 | 源 | 谁写 | 谁能读 |
|---|---|---|---|
| agent 身份/颜色/模型/系统提示 | `AgentConfig` → `agents/{id}.json` | `AgentStorage::save` | **只**经 A1 模型 |
| 群结构（成员/主键/display_name/kind） | `AgentGroup` → `agent_groups/{sanitize(name)}.json` | `save_group_state`（A0 后按路径屏蔽毒档） | **只**经 A1 模型 |
| 任务 | `AgentGroup.active_tasks` | **复核：真生产者 `open_task_for`(model:894/903)→`dispatch_chat_task`(lib:1025)→`active_tasks.push`(lib:1008)** | A1 派生 |
| 运行态（谁在干活） | **活模型注册表**（内存），非档 | `set_member_status`(model:1594) — **复核：只改内存、不落盘** | A1 合并视图 |
| 实例唯一性 | **同一个注册表**（v3 把 S2 与 A1 当两件事 = 结构性返工点） | A1 | S2 去重据此 |

推论（写死，防止执行期跑偏）：
1. `Working` **不可能**从档读到（复核：加载即重置 Waiting、`InProgress→Cancelled`，model:1070-1076）。故"运行中"必须来自活模型；重启后显示"未运行"是**正确语义**，不是 bug。
2. 侧栏彻底停止 `fs::read_dir` 之外的第二套解析；**枚举仍需 read_dir**（无索引表，SQLite 只存 pane→群名），v3"不再扫盘"措辞已纠正为"唯一枚举 + 唯一解析 + 唯一派生"。
3. agent 侧无版本号 → 失效推送靠三个写入站点主动发（create/edit/delete）。

## 2. 阶段 P：前置统一（v3 完全缺失，S1/A1 的地基）

| 任务 | 改动 | 复核依据 | 验收 |
|---|---|---|---|
| **A0-1 路径根统一** | 群档目录路径由**单一函数**给出；消除 5 处独立 `join("agent_groups")` 与 2 个互不相通的覆盖变量（`CUTE_AGENT_GROUP_STATE_DIR` vs `CUTE_AGENT_GROUP_DATA_DIR`） | model:390-398 / storage:24-36 / 侧栏 :240/:360/:1112 | 测试：设覆盖变量 → 断言写侧与读侧同目录（否则 S1 的 `.corrupt` 备份右栏根本看不见） |
| **A0-2 解析路径收口** | 侧栏裸 `serde_json::from_str::<Value>` 改走 `from_archive_json`（旧档归一化 `normalize_legacy` 只覆盖生产路径，侧栏绕过） | lib:1293-1295 注释明令"禁止各自裸 from_str"；侧栏 :262 | 测试：构造需归一化的旧档 → 侧栏读到归一化后结果 |
| **A0-3 读侧损坏可见** | 解析失败不得静默 `continue`（现在连 log 都没有）→ 计数 + 上报 UI | 侧栏 :262 `if let Ok(...)` | 同 X1 合并验收 |

## 3. 阶段 S：数据安全 P0

| 任务 | 改动（v4 写死机制，v3 只有目标） | 验收 |
|---|---|---|
| **S1 毁档闸门** | ①`load_group_state → enum {Loaded, Corrupt, NotFound}`；②因 `add_model` 签名要求 `FnOnce()->T` **不接受 Result**（复核 cuteui_core app.rs:266-276），构造链不能返回错误 → 模型内加 `persist_blocked: bool`，Corrupt 时**渲染只读错误视图**且**拒写**；③屏蔽按 **路径** 而非名字（sanitize 会让两名同路径） | 测试：畸形档 → 建模型 → drop → 断言原字节保留为 `*.corrupt-<ts>` 且无空群覆盖 |
| **S5 写盘回传 Result** | `save_group_state` 返回 `Result`；6 个调用点（复核 :537/:573/:619/:634/:657/:729）逐个处理；`create_group_archive_with_kind:537-538` 不得再吞；`rename_group_archive:574-576` 用 `exists()` 反推成败的写法删除 | 测试：只读目录/超长名 → 返回 Err 且经 X1 冒到 UI |
| **S2 同档单实例**（拆三，v3 严重低估） | **S2a** `PaneGroup::agent_group_names()`（`TabData` 无标题字段、`title()` 是 pub(crate) 且按聚焦终端实时算 → 不能当键；照同类现成 API `ai_document_panes`(mod.rs:2304) 抄）；**S2b** 去重注册表 = §1 活模型注册表（**同一个东西，不另建**）；**S2c** 恢复旁路 `mod.rs:2043-2045 AgentGroupPane::restore` 也纳入 | 纯函数级 + 可注入 registry 两级；**UI 级无法自证**（复核：全仓无任何测试构造 WorkspaceView/App；headless harness 在 crates/cuteui 但 app 层无先例）→ 该部分标"埋点+用户点验" |
| **S3+S4 保存通道**（合并，同一处代码） | 节流键 `LAST_SAVE_MS` 由无键 thread_local 改按群；**trailing 用既有保存线程内 deadline 队列**，不新开定时器设施；通道 payload 改 `(path, Arc<AgentGroup>)` 按路径分桶（v3"加分支"低估：现 payload 是全量 clone）；通道满**降级同步写但必须在写线程**，不得回 UI 线程 | 测试：两群同窗变更 → 断言各自落盘；并行测试隔离：`#[cfg(test)]` 保持 thread_local，生产用 `Mutex<HashMap>` |
| **S6 成员状态落盘**（v4 新增） | `set_member_status` 与派工点显式 `save`（或明确"运行态只活在内存、UI 经 A1 读注册表"二选一并写进 §1） | 复核：`agent_group_view.rs:877-882` 派工不 save、`save_debounced` 只在别处触发 |

## 4. 阶段 B：结构性主键修复（一次干掉 4 条同源隐患）

| 任务 | 改动 | 一并消灭 |
|---|---|---|
| **B1 `GroupMember.agent_id`** | 新增 `#[serde(default)] agent_id: Option<String>`（复核：现字段清单**确无 agent_id**）；建群/加成员写入；按 id 而非名字查色、去重、移除 | 幽灵成员（删 agent 后仍能 @ 起 CLI）、agent 改名断链、**C5 按名查色**、重名成员歧义 |
| **A4 单聊档按 agent id 派生** | 档名由 **agent_id** 派生（不再 `与 {name} 的会话`）；复用前**校验 `kind==AgentConversation && members[0].agent_id==该 id`**（复核：现在只判 `path.exists()`） | "删 agent 后建同名 → **继承他人全部聊天历史**" |
| **A4b 旧档处置 + 改名场景** | v3 完全缺失：①已存在的 `与 X 的会话` 档须能打开/迁移（否则 A4 上线后这些 1v1 历史**既打不开也删不掉**）；②`agent 改名` 列为显式回归场景（复核：改名可写 model:347-353，v3 一条没覆盖） | 用户 1v1 历史失联 |
| **A3 display_name** | 群主键（存档名/`name`）**不可变**；新增 `#[serde(default)] display_name`，改名只写它 → 路径/SQLite 映射/恢复全不动（**旧档零迁移，对群成立**） | 改名复活档、SQLite 不同步、改名废掉 `kind` 兜底判定 |
| **A3b display_name 回落单点**（v4 新增，v3 是虚的） | `display_name` 空串必须**单点回落** `group_display_name()`，且三处调用点全改：右栏展示(:267-270)、tab 标题(view.rs:5566/:5636)、`OpenAgentGroup` 载荷(right_panel:763-784)；否则改名功能一上线**所有旧群名变空白** | 空白群名回归 |
| **A3c 改名预填去污** | 预填现在传 `group_id`=file_stem=**已 sanitize 脏名**（right_panel:2533-2538）→ 改传真实 `display_name`/`name`（v3 只提"两处 buffer 存名"，没提这条污染源） | `开发_组` 类脏名继续污染 |
| ~~sanitize 碰撞校验~~ | **v3 列了但复核确认已生效**（`group_state_path(name).exists()` 路径本身已 sanitize）→ 降级为**补一条回归测试**，不列任务 | 白做 |

## 5. 阶段 U：交互 P0

| 任务 | 改动 | 复核/验收 |
|---|---|---|
| **U1 菜单关闭** | 两栏补 `Event::Close` 订阅→清 flag+notify+清 items（样板 file_tree/view.rs:2384、settings_view/mod.rs:1537） | v4 加强：flag 状态机**纯函数断言**，埋点只作辅助（v3 只写埋点太弱） |
| **U2a 死派发清理** | 删 6 处 `dispatch_global_action("root_view:workspace_action", …)`（复核：全仓无该注册名；未注册名**静默 return 无 warn**）；改为类型化 action（框架注释 app.rs:1519 明示 global action 正在淘汰，v3"改走已注册通道"易被误解成再加一个全局 action）。可选：给框架补 warn | grep 断言 + 运行日志 |
| **U2b 会话子列表处置**（v4 定案，消除 v3 自相矛盾） | 用户已拍板**左栏只做 agent 列表** → `render_conversation_list`/`render_new_conversation_button_for_agent`（复核：确零调用者）+ `SelectConversation`/`NewConversation`/`ToggleAgent` + `ConversationEntry`/`load_conversations` **一并删除**；`ConversationStorage` 随之定性（生产只剩删 agent 时清档 → 一并删或留作它用） | 编译 + 死码清零 |
| **U3 搜索刷新** | 两处订阅补子视图 notify（复核：闭包 `|view, _|` 丢 ctx；`notify()` 是每视图粒度） | R-1：先塞真数据再断言过滤；**A3 后必须同时匹配 `display_name`**（否则改名后搜不到） |
| **U4 菜单位置** | 用回调 `position` 换算 overlay 偏移（样板 agent_group_view.rs:1907-1919）；**v4 补**：群侧栏右键入口同样要改（v3 只点了 agent 侧栏一处） | 埋点：光标 vs offset 一致（不可自证视觉） |

## 6. 阶段 F：假状态回炉

| 任务 | 改动 | 验收（R-1 硬约束） |
|---|---|---|
| **F1 群状态改真源** | 删死目录扫描；改由 A1 聚合 `active_tasks`（复核：有真生产者）+ 活模型成员状态 | **必须走 `open_task_for` 造数据**（v3 写"改 JSON 塞 active_tasks"正是 R-1 禁止的形态）；并定义 ①0 任务映射 ②重启 Cancelled 回落语义 ③`Failed/Cancelled` 计数归属 |
| **F3 计数/时间** | `task_count` 读 `active_tasks`；`last_active_time` 读 `updated_at`（弃 mtime）；删 `agent_groups/{stem}/tasks/` 与 `TaskStorage`(+lib:33 re-export) | **v4 补**：`active_tasks` 无上限无剪枝（复核：全仓无 retain/remove/drain，消息有 200 条截断而任务没有）→ 加剪枝口径，否则计数单调虚高 |
| **F2a 两轴分离** | v3"枚举合一"**不成立**（复核：crate `AgentStatus` 7 值**无 Offline/Error**，而 `members[].status` 是已落盘字段 → 合一要改序列化格式 + 重写全部 match 站点，`AgentStatus` 全仓引用 145 处）→ 改为**另立 `AgentAvailability`（离线/错误/未探测）**，视图两轴分开渲染，不动已落盘枚举 | 断言可用性轴三态可达 |
| **F2b 运行态投影** | 由 A1 合并活模型注册表 → 左栏 Working/右栏 Active 可达（依赖 §1 收口 + S6） | 断言 Working 可达 |
| **F4 群描述** | v3 顺序错（依赖 C1 编辑入口）→ **F 阶段只落 `#[serde(default)] description` 字段 + 读取 + 搜索**；编辑入口并入 C1 | 测试经 C1 完成后补 |

## 7. 阶段 C：死码/空壳（用户选"四项全要"，v4 按复核调整范围与顺序）

| 任务 | 改动 |
|---|---|
| **C1 设置面板** | 最小可用范围写死：agent 设置需含 `avatar_color`/`tools`/`memory_*`（复核：现在连颜色都没写回，model:347-353 只写 4 个字段）；群设置接 `add/remove_member_to_group` 到"未开群"路径。**v4 新增**：`left_panel.rs` 里同一菜单 action 有**两份完整 handler 拷贝**（:955-995 与 :1175-1210）→ 必须一并合并，只删一份会留雷 |
| **C2 死码清单（v4 补全 4 条）** | ①`center_view/{chat_view,kanban_view}` 1197 行零引用→删；②裸 `fs::remove_file` 删群分支 + 重复 Edit/Delete/OpenSettings 死分支→删；③**v4 新增 `AgentGroupManager`**（lib:1425-1469，id-keyed 第二权威，零调用）→删；④**v4 新增 `resolve_dispatch_targets`**（lib:1502，零生产调用却有 **5 个单测**守着与现契约相反的规则）→ **删除或接进派发路径，二选一，不能留着让单测守空契约**；⑤**v4 新增 `route_channel` 注释与实现矛盾**（view:1034-1036 承诺 Direct 不进群聊，:1051-1067 实际任意 targets 都 `push_agent_reply` 进群聊，channel 只进日志）+ `direct_conversations` 定性；⑥`expanded_*` 只写不读→删；⑦4 个从未被 render 调用的列表函数→随 U2b 一并删 |
| **X1（R-3 落地，v4 新增）** | 三个表单视图**均无错误文案字段**（复核：`form_error/error_message/validation_error` 零命中）→ 加 `error_text` + 渲染位；把 6 处"只 log 的失败分支"（建群/改名 :2476、加减成员 :2498/:2510、开单聊 :887、存 agent :365）改为 UI 可见；侧栏解析失败计数上报 |
| **C5 头像色** | 弹框补色板（复用 `get_avatar_colors()`）写 `AgentConfig.avatar_color`；左栏停 `color_from_string` 哈希；**v4 补**：成员色查找键改 **agent_id**（依赖 B1），否则做完仍会被 agent 改名打断 |
| **C6 右栏刷新（v4 重写）** | **删掉"恢复被注释的订阅"字样**（那等于把 A1/A2 刚拆的扫盘装回去，且原注释自陈曾致死循环/卡死 right_panel:578-580）→ 改为"右栏订阅 A1 群变更事件"；**验收补一条防自激环**：A1 事件不得由渲染触发 |
| **C3 折叠入口（v4 降级）** | 本期只做"接一个 action/按钮"。复核成本被 v3 压扁：`Left/RightPanelSnapshot`、`WindowSnapshot`、`windows` 表**均无 collapsed 字段**（app_state.rs:329-340/:44-57、schema.rs:441-455）→ collapsed 持久化 + 拖拽阈值自动折叠**移出本期** |
| **C4 markdown（v4 降级）** | 只做"用仓内 `markdown_parser` 替掉手工 fragment 拼装（view:1618-1666）+ 删 `strip_markdown`"；本期不做代码块复制 |

## 8. 顺序（v4 纠正 v3 的三处依赖倒置）

```
A0-1/A0-2/A0-3 → S1/S5/S6 → A3/A3b/A3c → B1 → A4/A4b → S2(a/b/c) → S3+S4
→ U1/U3/U4 → U2a/U2b → A1 → A2 → F1/F3 → F2a → F2b → C1(含F4入口)/C2/X1/C5/C6 → C3(最小)/C4(最小)
```
倒置纠正：①F4 依赖 C1（v3 把 F 排在 C 前）②A3 必须先于 F3/U3（否则 display_name 未定就改两遍）③A4 先于 S2（S2 的键=群主键）。
A1 不必提到 S 前：S 全改 model 层，A1 是新增只读聚合层，不改同一函数（复核审查结论一致）。

## 9. 开工前必须先做的实测（审查代理标为"推测"，不许带着假设写码）

1. 真跑一次群协作，**抓忙碌中的群档 JSON**，核对 `members[].status` 是否恒 Waiting（决定 S6 选哪条路）。
2. 造一份 `与 X 的会话` 旧档 → 走 A4 后能否打开（验证 A4b 迁移必要性）。
3. 纯视觉项（居中/动画/颜色观感/菜单位置）**一律标"待用户点验"**，不得自证完成（§7 审查指出 v3 把 UI 级验收写成"测试断言"会制造虚假绿灯）。

## 7. 阶段 N：借鉴 HarnessHub 新增任务（2026-11-11 追加，只搬功能逻辑）

| 任务 | 内容 | 现状依据 |
|---|---|---|
| **N1 安装前预览与确认** | 后端安装不再直接 `sh -c`：先展示将要执行的命令与渠道来源，用户确认后才执行；顺带核实目录里的安装 URL（审计指出 gemini 写的是 `@anthropic/gemini-cli`，属事实错误） | `crates/cute_agent_group/src/local_agent_detector.rs:72-95,99-125`；`create_agent_dialog.rs:767-786` |
| **N2 能力矩阵替代单一布尔** | 把 `supports_detailed_execution()` 扩成分能力声明（模型/思考强度/审批/计划/工具差异/子agent/用量/compact/export），UI 按能力**降级渲染**而不是整体没有；并把"目录中"与"可驱动"分层 | `crates/cute_agent_group/src/cli_backend.rs:44-52,113-115,201-203`；审计 10e / 1b |
| **N3 审批默认不越权** | `bypassPermissions` 默认关；改为输入框内审批（允许一次 / 拒绝），保留 `audit_bypass_enabled` 记录 | `agent_group_model.rs` `resolve_bypass_permissions`、`bypass_permissions` setter `#[allow(dead_code)]` |
| **N4 原生会话续接与增量交接** | `session_ids` 纳入持久化（或明确其生命周期契约）；交接给成员时按预算折叠并**写明省略了什么**；回到该成员已有原生会话只补增量 | 审计 P2-12：`agent_group_model.rs:690/1095/1125`、`agent_group_view.rs:3369` |
| **N5 未知结果不自动重跑** | 进程异常退出后，该回合标记为"结果未知"，恢复时不自动重放（避免重复副作用），UI 明示由用户决定 | `run_agent_cli` `kill_on_drop` + `process_group(0)`，当前无未知态记录 |

排期：N1/N3 属**安全边界**，插到 S 阶段之后、C 之前；N2/N4/N5 随 A1/B1 之后。
