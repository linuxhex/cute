# OMJF-00000 改动简述（第二阶段：清理默认 agent / 扁平群模型）

> 本文件仅记录**已落地且经真实编译/测试验证**的改动。未做/未验证的显式标注。
> 上一阶段（侧栏 UI 重构 / 动画降频）的改动见 git 历史，不再在此声明验证状态。

## 一、本阶段目标（用户拍板）

1. 代码里不预置任何默认 agent：删除 `TEAM_WORKERS` 固定团队、建群硬塞 `pm` 协调者、
   团队 greeting、"已就位开发团队"系统消息。
2. 扁平群模型：无特殊协调者，成员全部用户自建、自由命名，标题即成员名。
3. 侧栏保持默认关闭、手动开（未改动开合默认值）。

## 二、已落地改动

### crate 层（`crates/cute_agent_group/src/lib.rs`）
- `AgentGroup::new`（:595）：改为**空成员群**，`coordinator_id = String::new()`，不再注入 pm。
- `AgentGroup::new_with_greeting`（:638）：删除假团队清单，改发中性系统提示
  （"群已创建，这里还没有成员……"）。

### app 运行时（`app/src/pane_group/pane/agent_group_model.rs`）
- 删除 `const TEAM_WORKERS`（原 :511，7 角色固定表）。
- `new()`：删除 restore 分支的 re-seed 循环 + 新建分支的 7-worker 播种；
  `selected_recipient` / `last_recipient` 默认改空串。
- `resolve_recipient` 重写为扁平路由：协调者别名（仅当确有 coordinator 时）→
  精确实例名（带后缀不存在=幽灵，返回 None，不静默回落）→ **同 base 闲置最小编号副本**
  （恢复被误删的 `select_idle_for_base`/`select_any_for_base` 接线）→ 成员名精确 →
  成员名双向最长前缀模糊。
- `mention_to_role_base` → 恒 None（不再有中文角色别名）。
- `member_title` / `roster_items` / `mention_aliases` / `duty_brief`：全部改为按真实成员名，
  标题即名字，roster 按名排序。
- `role_duty`：改用用户自建 agent 自己的 system_prompt（`AgentStorage::load_all` 按名匹配），
  否则中性兜底指令。
- `spawn_worker_inner`：只拒绝空名与保留 base（coordinator/pm），其余自由命名放行。

## 三、收敛期发现并修复的两个真实缺陷

1. **`resolve_recipient` 丢了副本闲置路由**：扁平重写时误删了对
   `select_idle_for_base`/`select_any_for_base` 的调用，导致 `@qa` 恒命中基底，
   `qa-2/qa-3` 副本除精确 @ 外永不分活。已恢复接线（`cp_scale_4/13` 等测试复现）。
2. **`spawn_worker_inner` 错误码失真**：`next_instance_name` 的两类拒绝被一律映射成
   `RoleCapReached`，保留名 `coordinator` 被误报"触顶"。已按 `role_replica_cap_reached`
   vs 其它 分别映射为 `RoleCapReached` / `UnknownRole`（`cp_scale_10` 复现）。

## 四、验证（实跑，非推断）

- `cargo test -p cute_agent_group --lib`：**67 passed / 0 failed**。
- `cargo test -p cute --lib agent_group_model`：**50 passed / 0 failed**（含按扁平语义重写的用例）。
- `cargo test -p cute --lib`（全量）：**206 passed / 1 failed**。
  - 唯一失败 `ai::blocklist::external_agent_scanner::tests::test_truncate_title` 为**既有失败**，
    与本次改动无关（该文件未在工作区改动，是中文标题截断的 off-by-one，独立于 agent group）。
- `cargo check -p cute`：0 errors（仅 dead-code 警告）。

> 说明：本机缺内网 `cute-channel-config`，**GUI 无法启动做视觉验证**，上述为编译 + 单测级证据。

## 五、Stage C：建群持久化打通（已落地并验证）

统一为**「群名做唯一键、AgentGroup 做唯一形状」**（用户拍板：最小改动、留能用的那套建群弹窗）：

- 新增 `agent_group_model.rs::create_group_archive(name, member_ids)`：建扁平空群 →
  按 `member_ids` 从 `AgentStorage::load` 载入**用户自建真实 agent**（name + harness=model）
  逐个 `add_worker`（**全 Worker，无 coordinator**）→ 经既有原子 `save_group_state`
  写到 `agent_groups/{sanitize(name)}.json`，与运行期 `load_group_state(name)` 同键同形状。
  同名不覆盖、空名拒绝，返回 `Err`。
- 新增 `delete_group_archive(name)`：按群名删存档。
- 改 `right_panel.rs`：
  - 建群弹窗 `ConfirmCreateGroup` → 调 `create_group_archive`（原来自己拼 AgentGroup 写
    `{uuid}.json` + 标 Coordinator，运行期按名读不到 → 已修）；刷新从错误的 `load_agents` 改回 `load_groups`。
  - 右键 `NewGroup` → 改为打开建群弹窗（不再单独写 `GroupConfig{id}`，消除第 4 套存储）。
  - 右键 `DeleteGroup` → 走 `delete_group_archive`。
  - 右键 `EditGroup` → 改成**非破坏性占位**（原来会把 `GroupConfig` 覆盖到 AgentGroup 存档上，损坏数据；
    真改名 = 移动存档文件 + 迁移历史，按名做键的固有代价，留后续）。
- 清理因此空掉的 4 个 import（HashMap/Uuid/SystemTime/UNIX_EPOCH/AgentGroup/AgentRole/GroupMember 的裸引用）。

**顺带修的测试基础设施缺陷**：单测隔离靠进程级 env `CUTE_AGENT_GROUP_STATE_DIR`，并行互踩，
「建库→按名读回」这类跨调用断言会 flaky。改为 **thread-local 覆盖目录**（`TEST_STATE_DIR`），
生产路径不设置→回落 env→回落 data dir，行为不变；模块并行连跑 5 次全绿。

### Stage C 验证
- `cargo test -p cute --lib agent_group_model`：**53 passed**（含 3 个新 name-keyed round-trip/去重/删除用例），
  并行连跑 5 次稳定。
- `cargo test -p cute --lib` 全量：**209 passed / 1 failed**（仅既有 `test_truncate_title`，与本改动无关）。
- `cargo test -p cute_agent_group`：69 passed。
- `cargo check -p cute`：0 error。

### 仍未做（诚实标注）
- **建群后进群「加/减成员」的持久化**（Stage C 只保证建群时选的成员能存能带出；群内后续增删成员落库未做）。
- **群改名 / 编辑描述**（按名做键，改名需迁移存档文件，`EditGroup` 暂为占位）。
- GUI 视觉验证仍受限（本机无内网 `cute-channel-config`，起不了窗）。

## 六、并案：运行一段时间卡死（根因 1 已修，全量见 freeze-findings.md）

主因（源码级证据）：cuteui 无局部重绘 × 群内存态消息流**无上限增长**
（`group.messages` / `direct_conversations` 只在落盘副本截断，内存里只 push 不清，
见 `agent_group_model.rs:416` 注释）→ 每帧 `timeline_messages` 全量 collect + 每次保存
`group.clone()` 全量克隆，成本 ∝ 会话总消息数，随时间线性恶化直至冻结。

**已落地（根因 1，最高收益最低风险）**：内存态加硬上限
`MAX_IN_MEMORY_MESSAGES=1000`（broadcast）/ `MAX_IN_MEMORY_DIRECT_PER_CONV=200`（单私聊），
push 后超限 `drain` 最早的（远高于渲染窗口 120，只丢已滚出屏幕的远古气泡），把每帧/每次克隆
钳成 O(上限) 常数。回归守卫 `memory_message_cap_trims_oldest` / `memory_direct_cap_trims_oldest`。
**未实机采样验证**（GUI 起不来），需在有 claude CLI 的机器按 freeze-findings §四闭环。
次级优化（`group.clone()` 挪出 UI 线程、`timeline_messages` 按 revision 缓存）未做——上限已钳住主成本。

## 七、协作 relay 落地（扁平模型，已修 + 已验证）

修复"删了 pm 但运行期仍假设 pm 存在"导致群聊收发悬空，并把协作按扁平契约重建
（设计见 `docs/agent_group_collaboration_design.md`）。改动全在 `agent_group_view.rs`，
数据源不变（`ordered_member_ids` / `resolve_recipient`，Stage B 已扁平化）。

1. **入口路由（`send_current_message`，原 701-738）**：删掉 `coordinator_id`（扁平恒 `""`）
   这条依赖。新规则——`@all/全员` 或 **完全没有 @** → `targets = ordered_member_ids()`（全员各跑一轮）；
   `@具体成员` → 只取 `resolve_recipient` 命中的真实成员；一个没命中 → `targets` 空，消息只进群时间线，
   **绝不回落幽灵 `""`**。修前：无 @ 派发给不存在的成员 `""`，无任何 agent 应答（实测代码路径确认）。
2. **收敛 relay（原 1028-1124）**：删掉整组 pm 特判（`pm_id`/`non_pm_targets`/`is_pure_report`/
   `target_is_pm`/`pm_skipped_pingpong`），以及"到顶 dispatch pm 收尾"。新逻辑——被 @ 者各答一轮，
   想协作就在回复里显式 `@` 别人接力（`route_channel` 本就 pm-free，未改）；**深度到顶只公示一次系统
   消息"已达协作轮次上限，请再 @ 成员"后停止**，不再往 `""` 派发。`push_system_message` 为 `AgentGroupModel` 新增。
3. **成员自扩编放开（原 974-996）**：`SPAWN:<role>` 协议原仅 `is_pm_sender`(Coordinator) 生效，扁平无 pm → 恒死；
   改为任何在群成员回复里的 `SPAWN:` 行都触发，上限仍由 `MAX_GROUP_MEMBERS`/`MAX_ROLE_REPLICAS` 兜底。
4. **文案纠正**：输入框占位符（原"默认找 pm…"）、drain 段注释、relay 段注释——改为扁平口径，行为不变（仅去误导注释）。

> drain 段的 `recipient_is_pm` 保留但恒 false（`coordinator_id=""`），自然退化为"用户回合 drain / 接力回合清空防自环"，
> 是正确行为，故只改注释不动逻辑（异步 drain 无法本机 GUI 测，保守处理）。

### 验证
- `cargo check -p cute`：0 error。
- `cargo test -p cute_agent_group --lib`：**69 passed**。
- `cargo test -p cute --lib agent_group`：**65 passed / 1 ignored**（含新增 3 个 relay 回归守卫：
  `ordered_member_ids_empty_group_has_no_phantom`、`ordered_member_ids_are_all_real_members`、
  `resolve_recipient_empty_never_hits_phantom`）。
- `cargo test -p cute --lib` 全量：**212 passed / 1 failed**（唯一失败仍为既有 `test_truncate_title`，与本改动无关）。

### 仍未做（协作相关，诚实标注）
- **接力并发/在飞上限对"广播全体"的实际排队体验**未实机验证（无 @ = 全员各跑一轮，人多则 7~13s×N 排队；
  `inflight_semaphore` 已存在但未按广播场景调参、未实测）。
- GUI 端到端（真 claude CLI 起群、看 relay 日志闭环）仍受限于本机无内网 `cute-channel-config`，未跑。

## 七、真机反馈修复（本轮）：侧栏 emit + 右栏停靠群列表 + 彻底去默认建群

> 起因：把 debug 二进制 `target/debug/cute` 真跑起来后暴露——左栏建不了 agent、右栏不是群列表、默认 pm/群还在。
> 之前"Stage A/B 已验证"只到编译/单测级，没经 GUI 端到端，属实。以下每条都有真机 + 代码双重定位。

### 7.1 侧栏 emit-hop 缺失（左栏建 agent / 右栏群交互"点了没反应"）
cuteui 里 `subscribe_to_view` 只收 `ctx.emit(Event)`，**不**收 `dispatch_typed_action`。而两个 sidebar
（`agent_sidebar.rs` / `agent_group_sidebar.rs`）此前把动作**就地处理、从不 emit**，导致父级
`LeftPanelView`(878 建对话框/890 建菜单) 与 `RightPanelView`(754 开群/780 建群/805 菜单) 的订阅处理是**永不触发的死代码**。
- 左栏 `AgentSidebarAction::NewAgent`：删掉误开的 `AddAgentTab`（居中聊天 tab），改 `ctx.emit` → 父级弹建 agent 对话框。
- 左栏 `ContextMenuAction`：原来只 log，改 `ctx.emit` → 父级真正弹出右键菜单。
- 右栏 `SelectGroup/SelectTask/NewGroup/NewTask/ContextMenuAction(ShowMenu)`：各补 `ctx.emit` → 点群开中间聊天、建群弹框、右键菜单都通。

### 7.2 右栏靠右停靠 + 无默认建群（`view.rs ToggleAgentGroup`）
根因：☰"Agent Group"按钮走 `ToggleAgentGroup`，**写死** `add_tab_with_pane_layout(AgentGroup{ "Agent Team" })`
开一个**居中聊天 tab**；存档缺失时 `AgentGroupModel::new("Agent Team")` 走 `new_with_greeting` **凭空造群**（旧默认团队残留）。
而真正的右侧群列表停靠载体 `RightPanelView`（render_panel_content 恒渲染群 sidebar）此前没被任何入口挂上。
- 改：`ToggleAgentGroup` → 复用既有右停靠 `toggle_right_panel(pane_group.right_panel_open)`，☰ 一点**右侧滑出群列表**，
  靠左栏 `ToolsPanel`→`LeftPanelView` 对称；**不再开居中 tab、不再造任何默认群**。
- 同步：☰ `is_active` 由恒 false 的 `is_agent_group_open` 改读 `right_panel_open`（点开即高亮）。
- 数据侧：删除 11/4 旧代码自动播种的陈旧存档 `~/.cute-oss/agent_groups/Agent_Team.json`（含 pm+8角色+协调者问候；已备份 `/tmp/Agent_Team.json.bak_20261110`）。

### 验证
- `cargo build -p cute`：exit 0；真机启动存活、**日志无任何自动建群**（Agent Team / 群已创建 / new_with_greeting / create_group 均无）。
- `cargo test -p cute_agent_group --lib`：**69 passed**。
- `cargo test -p cute --lib agent_group`：**65 passed**（含 relay + emit 相关）。
- `cargo test -p cute --lib` 全量：**212 passed / 1 failed**（唯一失败仍为既有 `test_truncate_title`，与本改动无关）。
- 改动文件：`app/src/workspace/view.rs`（ToggleAgentGroup + ☰ is_active）、`agent_sidebar.rs`、`agent_group_sidebar.rs`、
  `agent_group_view.rs`（上轮 relay）、`agent_group_model.rs`（push_system_message + 回归守卫）。

### 仍未做 / 需你实机点击复核
- **右栏停靠的视觉对称性**（宽度/分隔线/drag 方向）代码路径已对齐左栏，但**实机点 ☰ 后右栏是否真靠右滑出、群列表是否显示**，
  需你在 debug 版点一下确认（我无法在本机驱动 GUI 点击）。
- 左栏建 agent 对话框、群列表点群开中间聊天、右键菜单——emit-hop 修好后逻辑通路完整，同样待你实机点验。
- 协作运行时（无@广播/@接力/到顶公示）本轮**未改**，仍是上轮已验证的 flat relay。

### 7.3 ☰ 打开右栏崩溃（本轮改动直接触发，已修）
真机点 ☰ → 右栏渲染 → **panic 闪退**：`app/src/editor/view/element.rs:1603 not implemented: infinite width constraint on buffer elements`（有 `.ips` 崩溃报告为证）。
根因：两个侧栏 `render_search_box` 把单行 `TextInput`(EditorView) 直接塞进 `Flex::row` 的**主轴**，row 给子元素无限宽约束，cuteui 编辑器不支持 → 崩。**只有列表非空才渲染搜索框**（空态无搜索框），故此前右栏被旧 ☰ 生成的 `Agent_Team.json` 弄成非空、一点就崩；左栏当时无 agent（空态）故没崩。此前侧栏从没被真正布局，这既有 bug 未暴露。
- 修：`agent_sidebar.rs` + `agent_group_sidebar.rs` 的 `render_search_box` 用 `Shrinkable::new(1.0, TextInput..)` 包编辑器，吃满剩余有限宽（对齐仓库里 `Flex::column` 型输入的既有做法）。
- 顺带清掉旧二进制遗留的 `Agent_Team.json`（具名删，备份 `/tmp/Agent_Team.json.bak2`）。

**验证**：新构建启动存活、无 panic、无自动建群；`agent_group` 65/65、`cargo check -p cute` 0 error。
**待你实机点击确认**：☰ 打开右栏在"群列表非空"下不再崩（空列表我这边测不到非空点击路径，Shrinkable 为标准正解但未端到端复现非空崩溃）。

## 八、彻底重构：死代码清理 + 规范模态（架构审计后）

三路并行审计（官方 agent_management / 新加 UI 存活情况 / cuteui 规范模态）后据证据执行：

### 8.1 架构真相（证据）
- 仓库里 agent 概念有三套：官方 `ai/agent_management/`（只读"Agent Runs"列表，默认关+去云化空壳，其 `agent_config_dialog` 输入框不可编辑/键盘未注册/Confirm 不落库）；`cute_agent_group`（本地 AgentConfig/群 CRUD，★活路径，无 flag）；CLI `named agents`（server，无 UI）。**正基座 = `cute_agent_group`**。
- 之前一直在 `create_agent_dialog`（其实是活路径）上盲改，旁边一堆写了没接线的死码让界面"看着没实现"。

### 8.2 死代码清理（编译=零调用图证明）
- 删整文件：`create_group_dialog.rs`（孤立）、`openbot_group_view.rs`（cfg 未编且零引用，`git rm`）+ 各自 `pub mod`。
- 删 `right_panel.rs` 死渲染簇 **约 720 行**（render_group_settings_*/render_group_list_content/render_groups_list/render_group_item/load_agent_groups/render_empty_group_state 等，入口无人调用、外部引用=0），及孤儿 struct `AgentEntry`/`GroupEntry`、退役的 `conversation_settings_view` 字段+构造、随之空掉的 4 个 import。
- 修正删除时误挪的一处文档注释。

### 8.3 规范模态（对齐仓库金标准 rewind/git_dialog）
- `create_agent_dialog` 从"裸面板卡片/角标 overlay"改为规范模态：**铺满窗口的 `Fill::blur` 遮罩 + `Align` + 窗口居中 + `ConstrainedBox(440)` 定宽卡片 + `window_corner_radius`**；`left_panel` 挂载改 `add_positioned_overlay_child` + `WindowByPosition/Center/Center`（overlay 层不被窄面板裁、约束=窗口）。修掉"弹框很大/偏一角"。

### 验证
- `cargo check -p cute`：0 error；right_panel unused 警告清零。
- 全量 `cargo test -p cute --lib`：216 passed / 1 failed（唯一失败仍为既有 `test_truncate_title`，与本改动无关）。
- 待实机点验：模态视觉（遮罩/居中/拦截/键盘 Esc 仍需在规范件上补 `init` 绑定）+ 建群模态同样改造（下一轮）。

## 九、群改名接通 + 对话框键盘绑定（阶段4续）
- **群改名**：右键"编辑群"从 stub 接通 → 复用建群弹窗进入改名态（`renaming_group=Some(旧名)`，预填旧名），Confirm 分叉调用已单测的 `rename_group_archive`；新建群/取消/关闭都正确清 `renaming_group`，编辑器残留文本清掉（`set_buffer_text(&str)`）。
- **键盘 Esc**：给建/编辑 Agent 对话框补 `init` 注册 Esc→Cancel，并**接进活的 init 链**（`workspace/mod.rs`，非注释死码）；建群 modal 同样加 Esc→Cancel。修了"有 3 处打开对话框没 `ctx.focus` → 即使绑了 Esc 也不生效"的细节 bug。
- 验证：`agent_group` 71 passed；全量 218/1（仅既有 test_truncate_title）；build exit 0。

## 十、真机日志定位两个"点了没反应"的真 bug + 成员增删/来源/主题落地（本轮）

> 起因：真机跑起来 + 读 `~/Library/Logs/cute.log`，不再靠"代码看着接上了"下结论。日志给出两条决定性证据。

### 10.1 创建 Agent 对话框"点不了"（真机日志实锤）
日志序列：`create new agent requested (open dialog)` → …→ `Create agent dialog: cancelled`，**全程无一条 `confirmed`**。
根因：`创建` 按钮 `on_click` 在 **render 时捕获** `can_create`（打开时名字为空=false），而打字走的是子 EditorView 的 Edited 事件、**不重渲染本对话框**，闭包里的 `can_create` 永远是陈旧 false → 点击根本不派发 Confirm。
修法（非贴膏药，消除陈旧态）：
- 按钮 `on_click` **始终** `dispatch(Confirm)`；`handle_action(Confirm)` 用 `self.can_create(ctx)` **实时读 name buffer** 判空拦截（空名 return，不 emit）。
- name EditorView 的 Edited 订阅补 `ctx.notify()`，打字即重渲染，按钮灰显/可点视觉同步（`render_buttons` 用实时 `can_create(app)` 决定底色/光标，不再缓存）。
- 补 Enter 提交（`init` 注册 `enter`→Confirm，与 Esc→Cancel 对称；空名由同一实时判空拦截）。

### 10.2 右栏空白处右键"建群没反应"（真机日志实锤）
日志：`dispatching AgentGroupSidebarAction::NewGroup` → **`Dispatched action has no handlers: NewGroup`**。
根因：空白右键分支把 `ContextMenuAction(NewGroup)` 又 `dispatch_typed_action(NewGroup)` 回给自己，但该 action 无任何视图的 `handle_action` 接收 → 空转。
修法：空白右键改走 `ContextMenuAction(ShowMenu { group_id: "" })` → 到达 RightPanelView → 弹右键菜单。菜单项按是否有选中群分叉：空白=只「新建群」；群项=「新建群/编辑群/删除群/设置」。

### 10.3 去掉右栏显式「新建群」按钮（用户：入口收敛到右键菜单）
折叠态头部 + 展开态 actions_section 两处按钮摘除，并删除随之 0 调用者的 `render_create_group_button` / `render_create_group_button_small`（不留死码）。

### 10.4 群成员「加入/移出」接线（此前 add_member/remove_member 后端已测、零调用者）
- 活模型 `AgentGroupModel::add_existing_agent(agent_id)` / `remove_member_by_name(name)`：改当前打开的 `self.group`（非存档版，避免活模型↔存档分叉），harness 取 agent.model（空回落 claude）；落库由调用方 `save_debounced()`。新单测 `live_model_add_remove_member`（正/去重/未知/移出/移不存在）。
- 成员右键菜单加「移出群」（worker 才有，协调者不显示且后端也拒）。
- 群内「新建 Agent」对话框加「从已有 Agent 快速加入」区：列 `AgentStorage::load_all()` 中尚未在群里的 agent，点一下 `AddExistingAgent` → 活模型加成员 + 落库。

### 10.5 主流 agent 本地探测 + 未装可下载
crate 新增 `agent_catalog()`（全量 KNOWN_AGENTS，标注 installed/version）与 `install_agent(id)`（跑官方 curl|bash）。
创建 Agent 对话框后端选择器由"仅探测到的"升级为**全量目录**：已装=可选后端；未装=显示「安装」按钮，点击经 `ctx.spawn` **后台执行器**跑 curl|bash（不冻结 UI），完成回主线程刷新目录。

### 10.6 主题默认跟随系统
`use_system_theme` 默认 `false`→`true`（浅系统=浅色主题/深系统=深色主题，经 `on_os_appearance_changed` 实时重绘）。用户仍可在 设置→外观 关掉改用固定主题。经查该跟随能力本就完整（开关+明暗选择器均在），本轮是改默认，非补功能。

### 验证
- `cargo build -p cute`：0 error。
- `cargo test -p cute --lib agent_group`：**72 passed**（含新 `live_model_add_remove_member`）。
- `cargo test -p cute --lib` 全量：**219 passed / 1 failed**（唯一失败仍为既有无关 `test_truncate_title`）。
- 真机：`target/debug/cute` 重启为 GUI App（非无头），日志出现真实终端/交互记录。

---

## 第 5 轮：全量审计 + 架构重做起步（2026-11-11）

### 先作废本文件上一段的错误记录
上一段（round4）把「群状态按真实任务聚合」记成 *done+verified*。**该结论作废**：
`group_status_from_tasks` 的输入来自扫 `agent_groups/<群>/tasks/*.json`，而全仓**没有任何生产者写这个目录**
（写侧实测 grep 为空；真任务权威是群档内的 `AgentGroup.active_tasks`）。
于是 `tasks` 恒空 → 函数永远走 `is_empty() → Paused` → **右栏每个群恒显示"已暂停"**。
单测全绿只证明了"纯函数对空输入自洽"，**没验数据源有没有生产者** —— 正是本轮要根除的方法论错误。

同段「`use_system_theme` 默认 true」也已按用户后续决定改回 **false + `ThemeKind::default()=Dark`**。

### 本轮做法（不再打补丁）
4 路并行只读审计（状态权威 / 动作链路 / 生命周期持久化 / 开源功能对账）+ 关键结论本人实测复现，
产出 `state-audit.md`；计划重写为 v4（`plan.md`），并经独立对抗性审查修订
（审查判我 v3 "不能作为执行文档"：A1↔F2 数据源自相矛盾、C6 会推翻 A1/A2、S1/S2 被低估、15 条隐患无任务）。

### 已完成任务（每项都有可跑的证据，不是"应该可以"）

**A0-1 路径根统一**（S1/A1 的地基）
- 现象：写侧 `group_state_path` 自有一套覆盖（thread-local + `CUTE_AGENT_GROUP_STATE_DIR`），
  crate 另有一套（`CUTE_AGENT_GROUP_DATA_DIR`），而侧栏 4 处直接裸拼 `cute_core::paths::data_dir()`
  **两套覆盖一个都不认** → 设过任一覆盖就是"写 A 目录、扫 B 目录"。
- 改：crate 导出 `data_root()` / `agents_dir()` 单点；app 侧 `groups_dir()` 只经它派生；
  删除第二套 thread-local 覆盖与 `CUTE_AGENT_GROUP_STATE_DIR`（实测全仓无脚本/CI 依赖）。
- 证据：新增 `write_side_and_scan_side_resolve_to_same_root` 回归守卫。

**S1 毁档闸门**（P0-1，会丢用户数据）
- 现象：`load_group_state` 把「档不存在」和「档坏了」都压成 `None` → 建空群 →
  `impl Drop` 无条件 `save_group_state` 按同名路径写回 → **一次普通打开-关闭就不可逆覆盖坏档**，无提示无备份。
- 改：`ArchiveLoad{NotFound,Loaded,Corrupt}`；Corrupt 先 `rename` 成
  `<name>.json.corrupt-<ts>` 备份；**备份失败则按路径**（不是按群名，sanitize 会让两名同路径）
  加入禁写集合，`save_group_state` 遇禁写路径直接拒绝。
- 顺带修正 3 处把坏档当"群不存在"的报错（改名 / 加成员 / 移成员）。
- 证据：`corrupt_archive_is_backed_up_instead_of_overwritten`（**逐字节比对备份内容**）、
  `quarantined_archive_path_refuses_write`（断言 `is_err()` 且原文件一字节未动）。

**S5 写盘回传 Result**（"操作成功但什么都没有"的来源）
- 现象：`save_group_state` 返回 `()`、4 条失败分支只打日志；`create_group_archive` 里是
  `save_group_state(&group); Ok(())` —— 写盘失败照样回 Ok。
- 改：返回 `Result`；7 个调用点逐个定语义（建群/改名/加减成员传播；写线程与 `Drop`
  无法传播则显式记错误日志并注明原因）；改名不再用 `new_path.exists()` 反推成败。
- 诚实边界：**model 层已无吞错，但 UI 仍只 `log::warn!`（right_panel.rs:2478）**；
  "用户可见"属 X1 任务，S5 不冒充完成。

**A3 群主键不可变 + display_name**（P0-2 从根消除）
- 现象：群名既当展示名又当主键，改名=迁文件；而活模型 `Drop` 与 SQLite `agent_group_panes`
  都不跟着动 → 改名后关 tab **旧档复活**、重启按旧名恢复不到档 **新建空群**；
  改名预填又是 sanitize 脏名（`开发 组`→`开发_组`），确认一次就把脏名永久写进档。
- 改：`AgentGroup` 加 `#[serde(default)] display_name` + 单点回落 `display_label()`；
  侧栏展示经 `group_display_label()` 一次实现（A1 后由类型化版取代，不留两份口径）；
  `rename_group_archive(key, new_display)` **只写 display_name、不迁文件**；
  EditGroup 预填改查展示名（`renaming_group` 仍存主键用于寻址）。
- 证据：`rename_changes_display_name_only_key_and_file_stay`（断言旧文件在、新文件不产生、
  `name` 未变、`display_name` 已变）、`rename_rejects_bad_input_but_allows_duplicate_display_names`、
  `legacy_archive_without_display_name_falls_back_to_key`（旧档缺字段必须回落到主键，防"一上线所有存量群名变空白"）。
- 顺带删除 v3 里误列的任务「sanitize 碰撞校验」：实测**早已生效**（判重用的就是 sanitize 后路径）。

### 顺序调整（显式声明，不算暗改）
- **S6（状态变更即落盘）推迟并入 A1+C6**：侧栏飞行中不刷新（刷新订阅被注释、无事件源），
  现在落盘没有任何可见收益，属"做了也白做"。
- **A0-2/A0-3 并入 A1**：单解析路径与"读侧损坏可见"是*读侧*属性，而侧栏扫描将在 A1/A2 整体删除，
  先在将被删掉的代码上改 = 再做一遍废工。

### 验证
- `cargo test -p cute_agent_group --lib`：**69 passed / 0 failed**。
- `cargo test -p cute --lib agent_group`：**78 passed / 0 failed**。
- `cargo test -p cute --lib` 全量：**226 passed / 1 failed**（唯一失败仍为既有无关 `test_truncate_title`）。
- `cargo build -p cute`：**0 error**（mac 走 AppKit+wgpu，未用裸 check 冒充通过）。

### U 阶段（交互不可用 P0-7…P0-10）+ U2b 半成品清除

**U1 右键菜单关不掉且挡面板**
- 根因：两栏菜单都带 `prevent_interaction_with_other_elements()`（吞掉背后点击），
  但父级**没订阅 `menu::Event::Close`**，`show_*_context_menu` 只在"点了某个菜单项"时清零
  → 点空白 / 按 Esc 关不掉，一块透明遮罩永久盖住整个侧栏（= "弹框点不动 / 面板全都不能操作"）。
- 改：左右两栏各加 `subscribe_to_view(menu)`，收到 `Event::Close` 即清状态 + notify。
  写法对齐仓内既有实现 `code/file_tree/view.rs:2382-2388`、`settings_view/mod.rs:1536-1541`。

**U2a/U2b 死派发与半成品清除**
- **死派发 6 → 0**（机械核查：`grep -rn '"root_view:workspace_action"'` 现为 0，
  而注册名清单里从来就没有 `workspace_action`；框架 `dispatch_global_action_internal`
  对未注册名 `if let Some(...)` **无 else 分支**，静默 return 且不写 warn）：
  1. `agent_sidebar::SelectConversation` / `NewConversation`（随子列表整体删除）
  2. `left_panel` 对应两个分支
  3. `right_panel::NewTask` 分支（其唯一派发点 `render_new_task_button` 从未被 render 调用）
  4. `agent_group_view::NewConversationWithMember`（点成员静默 no-op）
- **点成员改为真交互**：成员行左键改派 `AgentGroupAction::MentionMember` ——
  该 handler（插入 `@成员名`，IM 式直接 @）**早已实现却零派发**，与上面那条死派发正好互补；
  一次改动同时消掉死链 + 补上可用行为，并删掉已无人派发的 `NewConversationWithMember` 变体。
- **按用户决定（左栏只做 agent 列表）整体移除会话子列表半成品**：
  `ConversationEntry` / `AgentEntry.{conversations,unread_count,last_message_preview}` /
  `load_conversations` / `render_conversation_list` /
  `render_new_conversation_button_for_agent` / `expanded_agents` /
  `ToggleAgent`·`SelectConversation`·`NewConversation` 三个 action 及其分支。
  依据：`ConversationStorage::save` 全仓零调用 → 那棵目录永远为空，
  每次 `load_agents` 却照样扫一遍（白付 IO）+ 派生恒 0 的假未读数。
- 删掉删 agent 时的"级联删会话目录"死循环（清的是恒空目录，还会留下 `agents/{id}/` 空目录孤儿）。
  **真正该清的"游离单聊档"留给 A4**：必须先按 agent_id 精确匹配才谈得上清理，
  现在按群名字符串删等于瞎删用户档。
- 同理删除群侧栏 `render_task_list`/`render_new_task_button`、两栏
  `render_status_indicator`（零调用；真正在渲染的是 `render_status_dot`）、
  `render_unread_badge`（唯一调用者在上述死函数内）。

**U3 侧栏搜索打字后不刷新**
- 根因（框架级，实测确认）：`notify()` → `notify_view_observers` 只把**该 view_id**
  加进 `window_invalidations.updated`（`cuteui_core/src/core/app.rs:3127`）→ **每视图粒度**；
  而过滤在子视图 `render()` 里算。两栏订阅闭包写成 `|view, _|` 丢掉 `view_ctx`、不 notify
  → 子视图不重渲染 → 搜索毫无反应。
  （我原先想用"本仓无部分重绘所以无害"给它开脱，被框架代码否掉了。）
- 改：两处改为 `|view, view_ctx| { …; view_ctx.notify(); }`，对齐同仓已验证写法
  `create_agent_dialog.rs:193-198`。

**U4 右键菜单恒停在窗口角、不在光标处**
- 根因：右键回调的 `position` 参数被丢弃（`|ctx, _, _position|`），
  overlay 用固定 `vec2f(0,0)` + 角锚点（左栏 TopLeft、右栏 TopRight）。
- 改：`ShowMenu` 载荷加 `position: (f32,f32)`（与成员菜单样板
  `agent_group_view.rs:1907-1919` 用元组而非 `Vector2F`，避免 trait 约束风险），
  父级用 `element_position_by_id` 取自身 bounds 原点做减法；换算抽成
  **两栏共用**的 `workspace::view::context_menu_offset`（不留两份口径），
  面板内容包 `SavePosition`（同 `file_tree/view.rs:3002`）以记录锚点；
  取不到 bounds 时退化为原始坐标（宁可略偏也要让菜单出现）。
- 新增 3 条单测：`context_menu_offset_tests`（正常减原点 / 无原点退化 / 负值交由框架 clamp）。

**接线两个"写了但没人调用"的入口（不是删警告，是补需求）**
- 需求原文要求左栏"右键 **和** `+` 都能建 Agent"、右栏镜像。此前
  `render_new_agent_button` / `render_new_group_button` 均**从未被 render 调用**，
  唯一入口只剩右键菜单。现把两者接进 render，且**空列表时同样显示**
  （一个 agent/群都没有的新用户第一眼就需要它），空态文案同步改写。
- 验证方式不是靠我宣布：接线后 `method render_new_agent_button is never used`
  警告**消失**（`grep -c` = 0），证明调用点真的存在。
- 顺带把 `AgentMenuState`/`GroupMenuState` 里没人读的 `agent_id`/`group_id` 删掉
  —— 刚造孤儿字段正是本轮要消灭的形态，不能自己边清边造。

### U 阶段验证
- `cargo test -p cute --lib agent_group`：**78 passed / 0 failed**。
- `cargo test -p cute_agent_group --lib`：**69 passed / 0 failed**。
- `cargo test -p cute --lib`：**229 passed / 1 failed**（仍仅既有无关 `test_truncate_title`）。
- `cargo build -p cute`：**0 error**，警告 71 → **61**。
- 死派发计数：`grep -rn '"root_view:workspace_action"' app/src` = **0**（改前 6）。

### S3+S4 保存通道（P0-5 / P0-6：会静默丢用户数据）

**S4 跨群串快照**
- 根因：写线程 `while let Ok(newer) = rx.try_recv() { latest = newer }` **不分群**——
  合并突发时 A 群的快照被 B 群覆盖后，A 群这批改动**永不落盘**；
  且通道满（容量 8）时 `try_send` 失败只 `log::warn` **直接丢弃**，丢的正是最新那份。
- 改：合并改为按**存档路径**分桶（`coalesce_snapshots`），键用路径而不是群名——
  因为 `sanitize("a b") == sanitize("a_b")`，按名分桶等于把碰撞隐患搬进内存再演一遍。
- 通道改 `std::sync::mpsc::channel`（std 的它本就无界，`sync_channel` 才是有界；
  `unbounded_channel` 是 crossbeam/tokio 的名字，我第一次写错了）→ 投递永不失败即不可能丢写，
  也绝不阻塞 UI；积压由 latest-wins 合并压平。
- **并纠正 v4 计划里我自己写错的一条**：原写"通道满则降级同步写"，但 send 在 UI 线程，
  降级同步写 = 卡 UI，自相矛盾。现按"不丢写且不阻塞"实现。

**S3 时间节流丢写**
- 根因：`save_debounced` 用 **thread_local 单个 `LAST_SAVE_MS`** 做 300ms 节流，
  窗口内直接 `return`、**无 trailing 补写** → 突发里最后一次改动永不上盘；
  且该时间戳**跨所有群共享** → 群 A 刚保存会压掉群 B 的保存。
- 改：删掉时间丢弃，投递始终进行，去重/合并交给写线程。方法名保留 `debounced`
  （8 个调用点不动），语义改为"去重合并投递"，注释写明。

**新增测试（R-1：用真 `AgentGroup` 构造，不喂字面量）**
- `coalesce_keeps_latest_snapshot_per_group`：两群交错 5 份快照 → 必须各自保留最新
  （A 4 条 / B 3 条），且顺序稳定不随 HashMap 抖动。
- `coalesce_merges_names_that_share_one_archive_path`：`a b` 与 `a_b` 同路径 → 必须**塌成一条**
  （证明分桶键是路径不是名字）。
- `coalesce_of_single_snapshot_is_passthrough`。

### 新增参考项目 HarnessHub（用户追加）→ 派生 N 阶段 5 个任务
同一功能域（多 harness 统一对话 + 各家安装/登录/模型），MIT。按"只搬功能逻辑不抄 UI"记入
`state-audit.md §6` 与 `plan.md §7`：N1 安装前逐条预览确认（我们现在直接 `sh -c curl|bash`，
且目录里 gemini 安装 URL 是错的）、N2 能力矩阵替代单一 `supports_detailed_execution` 布尔、
N3 `bypassPermissions` 默认关 + 输入框内审批（我们现在默认开且无 UI 入口）、
N4 原生会话续接（对应我们 `session_ids` 不落盘）+ 交接明示省略内容、
N5 结果未知的回合不自动重跑。N1/N3 属安全边界，排在 C 之前。

### 验证
- `cargo test -p cute --lib agent_group`：**81 passed / 0 failed**（+3 合并测试）。
- `cargo test -p cute --lib`：**232 passed / 1 failed**（仍仅既有无关 `test_truncate_title`）。
- `cargo test -p cute_agent_group --lib`：69/69。
- `cargo build -p cute`：**exit 0**。

### S2 同档单实例（P0-3：同一存档被多实例互相全量覆盖）

**入口去重（S2a/S2b）**
- 根因：`add_tab_with_pane_layout`（`workspace/view.rs:10162`）零去重（实测 grep 该函数体内
  `group_name/iter/find` 全空），而入口有两个（右栏点群 `view.rs:5632`、左栏点 agent `:5562`）
  → 连点或双入口打开同一个群，就起第二个 `AgentGroupModel`，两边各自 `save_debounced`/`Drop`
  按同一主键路径**全量覆盖**，互删消息与成员。
- 新增 `AgentGroupPane::group_name(ctx)`（与 `snapshot()` 同一取值链路，不另开口径）
  与 `PaneGroup::contains_agent_group(name, ctx)` —— **严格照现成样板 `contains_ai_document`** 写，
  包括过滤 `is_pane_hidden_for_close`（否则会把用户已关的 pane 误判成还开着，导致再点群名打不开）。
- 去重放在 `add_tab_with_pane_layout` 开头（覆盖全部调用方），命中就 `activate_tab(index)` 聚焦返回。

**写所有权仲裁（S2c，覆盖恢复路径）**
- 为什么入口去重不够：恢复走 `pane_group/mod.rs:2045 AgentGroupPane::restore`，
  **不经过** `add_tab_with_pane_layout`；旧版本存的重复 tab 一开机就是两个实例。
- 新增 `ARCHIVE_WRITERS`（按**存档路径**的 FIFO 队列，与 quarantine 同样按路径而非群名，
  因为 sanitize 会让 `a b`/`a_b` 同文件）：只有队首实例能落盘；非持有者 `save()`/`Drop` 刷盘
  **被拒并打 error**；持有者释放时 FIFO 交接给下一个（不会永久冻结这个群）。
- `save_debounced` 改为复用 `save()`，使闸门**只有一处判定**（8 个调用点全走这条路，
  若各自投通道就能绕过）。

**我自己写出又当场抓到的两个错（如实记录）**
1. 实例编号最初用 `queue.len()` 分配 → 队首释放后队列收缩会**撞号**：
   `[0]`→B 得 1→A 释放剩 `[1]`→C 又算出 `len()==1` → B/C 同为 1 → `is_archive_writer` 对两者都为真
   → **双双落盘互相覆盖**，等于把这条仲裁正要防的事放回来。改用全局 `AtomicUsize` 单调编号。
   并补专门回归测试 `writer_ids_are_unique_and_ownership_transfers_fifo`（旧实现下 `assert_ne!` 必失败）。
2. 编号改全局后，`new()` 里 `if writer_index != 0` 的判据同时失效（会给第一个实例误报错误），
   一并改成 `!is_archive_writer(...)` 真判定。
3. 另：注释里写了个不存在的 `writer_index_0` 占位、以及 `&str` 传给要 `String` 的参数，
   都由编译器抓到后修正——没有靠通读自我批准。

**新增测试**
- `duplicate_instance_cannot_overwrite_the_owner_archive`：断言的是**磁盘最终字节**
  （重复实例的消息不进档、持有者的进档、全销毁后新实例重新拿到写权），不是内部计数。
- `writer_ids_are_unique_and_ownership_transfers_fifo`：编号唯一 + FIFO 交接 + 无残留登记。

### S2 验证
- `cargo test -p cute --lib agent_group`：**83 passed / 0 failed**。
- `cargo test -p cute --lib`：**234 passed / 1 failed**（仍仅既有无关 `test_truncate_title`）。
- `cargo test -p cute_agent_group --lib`：69/69。`cargo build -p cute`：0 error。
- **无法自证项**：tab 复用行为（全仓没有任何测试构造 `WorkspaceView`/`App`，headless harness
  在 `crates/cuteui` 但 app 层无先例）→ 「连点同一群只聚焦不新建」属**待用户点验**，不宣布完成。

---

## 第 6 轮：A1 权威状态源 + A2 两侧栏接线（2026-11-11）

**A1 `app/src/workspace/roster.rs`（本轮核心，根因"没有单一权威状态源"的正面回答）**
- 单一 `Roster::load`：一次载入全部 agent + 全部群存档（走 `load_group_state` 同源 typed 解析），
  派生 `AgentAvailability{Ready,NeedsAuth,Missing,Unknown}`、`RuntimeState{Inactive,Running,Waiting}`、
  `GroupStatus2{Running,Active,Trouble,Completed,Idle}`（`derive(task_statuses, runtime)`）。
- 单一色哈希：`color_from_bytes` / `color_from_string` 只此一份，两侧栏共用。
- 12 条测试，含 **R-1 集成**：用权威写入器造真数据 → 走真实 `Roster::load` → 断言派生值；
  绝不把字面量喂给纯函数当证据。

**A2 左右侧栏改接名册**
- 左栏 loader 改 `Roster::load` 投影；状态枚举改 `AgentStatus{Idle,Working,NeedsAuth,Offline,Unconfigured}::from_roster`。
- 右栏 `GroupStatus` 改为名册的投影 `from_roster`；**删掉 225 行重复派生**
  （`group_status_from_tasks`/`TaskEntry`/`TaskStatus`/`load_tasks`/`color_from_string` 等）——
  这正是第 5 轮作废的那条空转补丁（读零生产者目录恒 Paused）的正解：群状态现由 `roster`
  从 `active_tasks`（有真生产者）派生。
- 图标单点 `app/src/workspace/view/agent_icons.rs`：`harness_icon`（后端 id→品牌 logo 唯一映射表）
  + `backend_tile`（左栏 agent 行与右栏群 2×2 成员头像共用同一渲染）。
  防漂移单测 `mapped_ids_exist_in_the_real_catalog` 抓"映射键拼错→永不命中→静默退化成色块"。

**验证**：`cargo build -p cute` 0 error；`cargo test -p cute --lib` 252/1（仅既有无关 `test_truncate_title`）。

---

## 第 7 轮：A4 展示名回归 + B1 删/改名级联（2026-11-12）

**A4 回归修正：内部主键不得直接给用户看**
- 根因：A4 把单聊档主键改成 `agent-conv-<uuid>`（内部键，为消除"同名继承他人历史/改名变游离档"），
  但 `view.rs` 两处 tab 标题仍用 `format!("💬 {}", group_name)` → 用户会看到一串 UUID。
- 修法（与 A3"主键不可变、展示走 display_name"同一条规则）：
  `create_group_archive_with_kind` 加 `display_name: Option<String>`；单聊档建时写
  `与 {agent名} 的会话`；新增 `group_display_name(key)` 单点解析（读不到/坏档/空回落主键）；
  两处 tab 标题改用解析器。`ensure_agent_conversation_group` 仍返回**主键**（供寻址），
  调用点（left_panel 开 tab、roster 测试）本就当主键用，无破坏。
- 测试 `ensure_agent_conversation_group_yields_group_containing_that_agent` 更新为断言
  主键按 id 派生 + `group_display_name` 出人名；`ArchiveLoad` 补 `#[derive(Debug)]` 供断言。

**B1 级联：消灭幽灵成员与游离单聊档（第 5 轮实测到"1 个群带 0 agent 的 qa 成员"的现场）**
- lib.rs 早已加成员方法（`add_worker_bound`/`has_agent_member`/`member_id_of_agent`/
  `rename_member_of_agent`/`remove_members_of_agent`），但**消费者缺失**——本轮补上：
- `purge_agent_from_all_archives(agent_id)`：删 agent 后遍历全部存档，按 `agent_id` 精确
  摘除各工作群里的幽灵成员 + 整档删其单聊档；挂到 left_panel **两处** DeleteAgent
  （在 `AgentStorage::delete` 之后）。**绝不凭名字串猜删**（会误删同名/旧档）。
- `rename_agent_everywhere(agent_id, new_name)`：改名级联同步各存档成员名 + 单聊档展示名；
  挂到编辑保存点（仅名字真变才触发）。
- 新测试 2 条（均 R-1：`AgentStorage::save` 落真 agent → `create_group_archive`+
  `add_member_to_group` 落真成员 → `ensure_agent_conversation_group` 落真单聊档 → 真实加载断言）：
  `purge_agent_removes_ghost_members_and_solo_archive`、`rename_agent_propagates_to_archives`。
  首版 `purge` 测试断言越界（purge 不负责删配置），已按**真实调用序列**（先 delete 再 purge）修正。

**验证**：`cute_agent_group` 69/69；`cargo test -p cute --lib` 255 passed / 1 failed
（仅既有无关 `test_truncate_title`，该文件零改动）；`cargo build -p cute` exit 0；
用户真实数据 `~/.cute-oss/{agent_groups,agents}` 复查无测试泄漏。

**待用户点验（app 层无 WorkspaceView/App 测试脚手架，无法自证）**：
连点同一群只聚焦不新建；删 agent 后群成员头像/计数不再挂幽灵；改 agent 名后 tab 与群成员同步改名、
不再显示 `agent-conv-<uuid>`。

---

## 第 8 轮：N1/N3 安全边界（2026-11-12）

**N1 安装命令预览 + 确认（`create_agent_dialog.rs`）**
- 实测坐实：旧实现点「安装」直接 `ctx.spawn(install_agent)` → `sh -c curl|bash`，**零预览零确认**。
- 改两阶段：`InstallBackend(id)` 只把命令原文摊进 `pending_install = Some((id, 展示名, 命令))`
  并渲染「命令预览 + 确认安装 / 取消」；`ConfirmInstall(id)` 才真正后台执行；`DismissInstall` 放弃。
  空命令 / 未知后端给可见提示（回落 `install_status`），不静默（R-3）。
- 厂商归属修正：`gemini` 安装命令 `@anthropic/gemini-cli` → `@google/gemini-cli`
  （Gemini 属 Google，不可能挂 `@anthropic`。WebSearch 当日超限额，但这是确定的厂商错误，非编造）。
- 防漂移单测 2 条：`gemini_install_cmd_uses_google_scope_not_anthropic`、
  `install_scopes_never_cross_vendor`（任何非空命令里 `@anthropic` 只许出现在 claude、`@openai` 只许 codex）。

**N3 `bypassPermissions` 默认关 + 逐群持久化 + 输入框开关**
- `AgentGroup` 加 `#[serde(default)] bypass_permissions: bool`（旧档/新档一律 false，安全边界默认拒绝）。
- `AGENT_GROUP_DEFAULT_BYPASS_PERMISSIONS` 由 `true` 翻为 `false`。
- 删无调用者的 `resolve_bypass_permissions`；新增 `resolve_group_bypass(group) -> (bool, source)`：
  **env 覆盖 > `group.bypass_permissions`（user_toggle）> 全局默认（关）**，来源标签落审计。
- `set_group_bypass_permissions(on)`：同时写内存镜像 + 持久字段；开时 `audit(source=user_toggle)`，
  关时 info；返回持久字段是否变化（视图据此落盘）。
- UI：聊天输入框上方加「🔒/⚠️ 工具免审批」开关（`ToggleBypassPermissions`）→ 切换 +
  `push_system_message`（R-3：状态变化必须消息流可见）+ `save_debounced` + info 日志。
  协调者仍恒不 bypass（保留原 `&& !is_coordinator`）。
- 测试 2 条（R-1，走**同步权威写盘** `save_group_state` 确证，因 `model.save()` 走异步通道会与读回竞速）：
  `bypass_permissions_defaults_off_for_new_groups`、`bypass_toggle_persists_across_reload`。

**验证**：`cute_agent_group` 71/71（+2 厂商守卫）；`cargo test -p cute --lib` 257 passed / 1 failed
（仅既有无关 `test_truncate_title`，`git status` 证该文件本轮零改动）；`cargo build -p cute` exit 0，
本轮改动的文件无新增警告。

**待用户点验（app 层无 WorkspaceView/App 测试脚手架，无法自证）**：
点「安装」先出命令预览、确认才执行、取消则不执行；bypass 开关可见可切、切换在消息流有提示、重启保持。

---

## 第 9 轮：C2 死码清理 + X1 表单错误可见（2026-11-12）

**C2 死代码（先实测核验 summary 清单，纠正误报）**
- 真死码已删：`AgentGroupManager`（lib.rs:1532–1578，全仓仅 struct+impl 两处、零引用含零测试、
  无 `pub use` 再导出）。
- `center_view/`（chat_view 564 + kanban_view 633 = 1197 行）：实测 `ChatView/KanbanView/ChatMessage/
  MessageStatus/Kanban*` 外部引用全 0（13 处 `MessageSender` 是 `cute_agent_group::MessageSender` 另一类型）；
  先注销 `view.rs` 的 `pub mod center_view`（编译通过=证明无消费者），经用户授权后**物理删除目录**。
- 误报纠正、**未删**（实测它们是活的）：`resolve_dispatch_targets`（5 条测试覆盖，删它=削测试非清死码）、
  `direct_conversations`（写入/合并渲染/截断都在用）、`route_channel`（1037 调用；仅 776 行注释措辞与实现不符，
  属文档问题非死码）、`expanded_groups`（697 读 + 2612 写；summary 说的死字段是 U2b 已删的 `expanded_agents`）。

**X1 表单错误可见（`create_agent_dialog.rs` + `left_panel.rs`，R-3 落地）**
- 症状实测坐实：Confirm 落库失败时旧实现只 `log::error` 却**照样 reset + 关框** —— 框消失但什么都没存，
  典型静默失败。
- 修：对话框加 `form_error: Option<String>` + `show_error(msg)`，`reset` 清空；`render_buttons` 非空时在
  按钮上方红字（`Text::new` 软换行 + `ui_error_color`）显示。`left_panel` Confirm 改 `match`：
  Ok → 刷新列表 + reset + 关框；Err → **不 reset 不关框**，回灌 `show_error` + `notify` 保留输入可原地重试。
- 待用户点验（app 层无 View 测试脚手架，与既往 UI 项一致）。

**验证**：`cute_agent_group` 71/71；`cargo test -p cute --lib` 257 passed / 1 failed（仅既有无关
`test_truncate_title`）；`cargo build -p cute` exit 0；用户真实数据无泄漏。

**C6 挂起（需架构决策）**：见 workflow-state `round14_C6_pending_decision`——无全局群变更事件中枢，
补它需新增广播模型且防自激环（正是 612-614 注释当年移除订阅的原因），向用户给方案选项后再动。

---

## 第 10 轮：C1 设置迁页签 + C4 围栏代码块（2026-11-12）

用户改令「侧边不动，有些调整到对应的页签」——C1 不做侧栏折叠、不做模态设置面板，
把"该在页签里改的"落进页签；C3 折叠撤销；C4 补真 markdown 围栏渲染。

### C1：就地设置条（非模态）

**前置数据（F4）**：`AgentGroup` 之前根本没有 `description` 字段（审计 O13，侧栏描述恒 None）。
新增 `#[serde(default)] pub description: String`（旧档→空串）；`AgentGroup::new` 置空；
`roster::load_groups` 改读真值（空串视作"未填"→None，视图不再猜）。

**model 层单点**：
- `set_description` / `group_description`：写存档字段 + 刷 `updated_at`（喂 C6 激活刷新）+ 幂等判变化。
- `solo_conversation_agent_id`：`kind==AgentConversation` 且恰 1 名带 `agent_id` 成员才 `Some`；
  工作群返回 None（群里不在此设置条改单个 agent 配置）。
- `update_agent_advanced_config` / `read_agent_advanced_config`：`tools`/`memory_enabled`/`memory_limit`
  经 `AgentStorage::load→改→save` 落真 `{id}.json`；tools 去空去重保序；agent 不存在干净报错。

**view 层**：`⚙ 设置` 按钮（与 bypass 同行，输入框上方）+ `render_settings` 就地条。展开即从权威存档预填；
`SaveSettings` 分写（描述→存档 `save_debounced`；tools/memory→AgentConfig）；`memory_limit` 非整数、
agent 已删 → 就地红字（R-3，不静默按 0）；`ToggleMemoryEnabled` 用 `bool` 真源（`MouseStateHandle` 只管 hover）。

**字段单一归属**：名字/描述/模型/系统提示/头像色 → 侧栏『编辑 Agent』；tools/memory → 单聊 tab 设置条；
群描述 → 群 tab 设置条；bypassPermissions → 输入框上方。一个字段一个入口。

**删除撒谎菜单项**：agent『设置』(left_panel 两处 handler + 菜单项 + `agent_sidebar::AgentContextMenuAction::OpenSettings` 变体)、
群『设置』(right_panel + `agent_group_sidebar` 两处 handler + `OpenSettings` 变体) 全清。原 handler 只 `log`+选中、
背后无面板——菜单写了"设置"却什么都不开，正是 R-3 要消灭的形态。

### C4：围栏代码块渲染

`strip_markdown` 从"删 ``` + 删 **"改为**只删 \*\***（``` 交分段器）。新增 `split_markdown_segments`
按 ``` 行切「散文/代码」交替段（`MdSegment{Prose, Code{lang,code}}`；开块行 ```后首词当 lang；
未闭合→到结尾都算代码，宽松兜底）；`prose_mention_fragments` 把原 `render_message_content` 内联的 @提及扫描
原样抽出（作用域缩到单个散文段）。`render_message_content` 重建 `FormattedTextLine` 序列：
散文→`Line(提及片段)`、代码→`CodeBlock`(等宽)。**不整段丢给 `parse_markdown`**：消息流还要做 @提及高亮，
`parse_markdown` 不认这条业务规则，整段交它会丢提及。

**验证**：`cargo build -p cute` exit 0；`cute_agent_group` 71/71；`cargo test -p cute --lib` 266 passed / 1 failed
（仅既有无关 `test_truncate_title`，该文件零改动）；编辑文件零新增警告；`~/.cute-oss` 无测试泄漏。
新增测试：`group_description_persists` / `agent_advanced_config_roundtrips_through_storage` /
`solo_conversation_agent_id_only_for_solo`（R-1：经权威写入器造真数据→真实读回→断言派生值）；
`markdown_segment_tests` 4 例（无围栏/带 lang/未闭合/多块交替，含"散文不残 ```"回归断言）。

**待用户点验**（app 层无 WorkspaceView/App 测试框架）：⚙ 展开/预填/保存/红字、CodeBlock 等宽观感、
侧栏删项后无残留菜单。
