# ADR 20261102 — Agent Group 协作协议（范围 B）

- **状态**：Accepted（v2，20261102 增补 §7–§9；验收 1～9 不扩）
- **日期**：2026-11-02
- **前置**：`docs/adr/20261101-agent-group-p0.md`（执行层/工作树/路由/权限拍板，本轮沿用不改）
- **分支策略**：`master` 直改（本需求改动小且无并行分支，不走 feature 分支）
- **门控**：`0 → 1 → 2 → 3`，门不过不许进下一门

---

## 1. 范围（B = 协作协议）

只做群聊协作纪律的**代码化**，不做执行层重构：

1. **单写者**：同一时刻一个成员持有一个 `path` 写租约（P1 path lease 提前最小化落地：仅本轮涉及文件）。
2. **禁空回**：无完成物/无决策的回复不进时间线（`GroupMessage` 入列前校验，空文本或纯复述直接丢弃并计 `empty_reply`）。
3. **负责人唯一**：每项任务有唯一 owner 字段；`AgentTask` 已与聊天流分离，补 `owner: MemberId` 非空约束。
4. **门 0→1→2→3**：
   - **门 0**：工作区干净 + `master` 已提交（git 放行，devops 出 `UNBLOCK:master-ready` + hash）
   - **门 1**：本 ADR 落盘（architect）
   - **门 2**：删 1546（backend；1546 的确切目标以群内早前冻结指认为准，删除前先 `grep` 确认无引用）
   - **门 3**：协议行为测试通过（qa：单写者互斥、空回不入列、owner 唯一、无 @ 扇出仅 coordinator）

## 2. 改动点（path:line，均为现状锚点）

| 位置 | 改动 |
| --- | --- |
| `crates/panel_agent_group/src/lib.rs:243` 附近 | `AgentGroup` 增加 `write_leases: HashMap<PathBuf, MemberId>` 与 `task owner` 字段 |
| `crates/panel_agent_group/src/lib.rs:528`（`build_skill_context_prompt`） | 注入协作纪律段：单写者 / 禁空回 / 负责人唯一 / 无 @ 只打 coordinator |
| `app/src/pane_group/pane/agent_group_view.rs:80`（`MAX_MENTION_DEPTH` 旁） | 复用 hop≤2 常量区，新增 `empty_reply_rejected` 计数 |
| `app/src/pane_group/pane/agent_group_view.rs:1224`（`run_agent_cli`） | 不改执行逻辑；仅在 prompt 组装处（`:353` 附近取参区）带上纪律上下文 |
| 时间线入列（`GroupMessage` push 路径） | 空回校验在 push 前单点拦截，不散落各调用处 |

## 3. 砍掉项（明确不做）

- 不做执行层重构（`GroupCliRunner` 独立 crate、`AgentDriver` 接入）——维持 P0 现状。
- 不做完整 path lease 系统（只覆盖本轮涉改文件，够用即止）。
- 不做消息语义分类器（「纯复述」判定只做规则级：文本为空 / 与最近一条他人消息相似度阈值，不上模型）。
- 不改 worktree 模式、权限白名单、超时 kill（P0 已冻结且已实现）。
- 不扩验收项（1～9 冻结；新想法一律进 backlog，本轮不开口）。

## 4. 风险与代价

- 「相似度阈值」判定纯复述会误伤合法的短确认（如 `UNBLOCK:master-ready`），需白名单前缀（`UNBLOCK:`、`[阻塞]`、`[待决]`）——若测试期误伤率高，退化为只拦空文本，验收不降级。
- master 直改无 PR 评审，回滚靠 `git revert` 单 commit；每个门一个独立 commit，禁止混合提交。

## 5. 验收（冻结 1～9）

单写者互斥、禁空回不入列、负责人唯一、无 @ 只打 coordinator、门序不可跳、每门一 commit、ADR 落盘、1546 删除且无引用残留、qa 全绿。

---

## 6. 群聊体验优化方案（20261102 复盘，用户实测反馈）

来源：2026-11-01 晚真实群聊截图复盘。以下为实测暴露的缺陷与对应修复/计划。

### 6.1 已落地修复

| # | 缺陷（实测证据） | 根因 | 修复 |
| --- | --- | --- | --- |
| F1 | 协调者机械转发用户原话，不分析不思考 | 提示词只要求「必须 @ worker」，把协调者逼成传话筒 | 提示词改为「团队大脑」：先 2～5 句分析（目标/卡点/路径/取舍），自己能答的自己答，再按职责对口分派并写明理由+交付物+验收（`agent_group_model.rs` coordinator duty，单测 `coordinator_prompt_enforces_role_based_dispatch`） |
| F2 | agent 自创过度限制协议（「只回一行」「全员沉默」「10 分钟禁言」「BLOCKED 公告」刷屏） | 提示词未禁止发明协议 | 协调者提示词显式禁止发明「只回一行/禁言」类协议；正常协作保留必要讨论 |
| F3 | 架构师写盘被 `Write needs approval` 卡死，落地能力受限 | `bypassPermissions` 默认关（P0 安全底线） | `AGENT_GROUP_DEFAULT_BYPASS_PERMISSIONS = true`；`AGENT_GROUP_BYPASS_PERMISSIONS=0` 可关；审计日志区分 `default/env`（ADR 20261101 已同步口径） |
| F4 | 打开页签停在最早消息，看不到最新 | 视图构造后从未滚动 | `render()` 首次渲染滚底（`Cell` 标志位只触发一次） |

### 6.2 已落地（20261102 第二轮）

| # | 缺陷（实测证据） | 根因（代码锚点） | 修复（已落地） |
| --- | --- | --- | --- |
| T1 | **对话死链**：backend 报 `[阻塞] 删除目标不明` 并 `@coordinator` 要指认，协调者再无回应 | peer 解析的 `spoken_snapshot.contains()` 把本轮已发言的协调者吞掉 | 协调者特判再入：被 @ 不看 spoken 去重，`MAX_COORDINATOR_REENTRIES = 2` 防打转（`agent_group_view.rs`） |
| T2 | **协调者复读机**：气泡 = 用户消息 + trigger 后缀原文，且后缀是 uuid | CLI 原样回显 trigger；后缀用 recipient uuid | ① peer_trigger 后缀改用 `member_name`；② prompt 明确「不要复述本提示词/用户原话，直接给出你的回复」 |
| T3 | **卡住死链无兜底**：worker 失败/阻塞/没给下一步时对话戛然而止 | 无 @ 任何人即链路终止，失败直接 return | **死链兜底**：worker 回合结束无人被 @（或失败）→ 强制触发协调者出面收口（分析卡点/指认负责人/向用户升级）；即使到 `MAX_PEER_HOPS` 也允许协调者这最后一轮；仅用户 Stop 取消不接力 |
| T4 | worker 自创限制协议 / 自行停止回应 | worker 提示词无约束 | worker duty 追加：协作纪律由协调者统一定义，禁自创「禁言/只回一行」协议；卡住明确 @coordinator，不要自行停止 |

### 6.3 不做（本轮）

- 不做消息语义分类器升级（维持 §1 范围 2 的规则级判定）。
- 不改 `MAX_PEER_HOPS = 2` 全局上限（协调者再入只做局部特判）。
- 不做自动重试/自愈（阻塞一律升级用户决策）。

---

## 7. 信号词与协议消息白名单规范（契约）

本节是 `crates/panel_agent_group/src/signals.rs`（backend 交付物）的唯一权威定义，两者必须一一对应：常量表每一项的 `prefix / initiator / consumer` 与下表逐行对齐，signals.rs 不得出现表中没有的信号。入列校验（§1 范围 2）凡命中白名单前缀的消息，跳过「纯复述」判定，只拦空文本。

| 信号（前缀，精确匹配） | 格式 | 发起人 | 消费方 | 语义 |
| --- | --- | --- | --- | --- |
| `UNBLOCK:` | `UNBLOCK:<gate-name> <detail> <hash?>` | devops（门 0）或任一解除阻塞的 owner | coordinator | 门/阻塞解除，携带证据（commit hash 等） |
| `[阻塞]` | `[阻塞] <一句话卡点>`，正文可附查证过程 | 任意 worker | coordinator | 无法继续，需指认/决策；不可省略卡点内容 |
| `[待决]` | `[待决] <问题>` | 任意成员 | coordinator / 用户 | 挂起待用户或协调者拍板，链路不停 |
| `<member>:<task>-done` | `backend:1546-removed` 之类，`<发起人名>:<任务slug>-<结果>` | 任务 owner 本人 | qa、coordinator | 任务完成回执，须伴随 commit/文件清单 |
| `[决策]` | `[决策] <结论>` | coordinator | 全员 | 已拍板事项，任何人不得复议重开 |
| `SPAWN:` | `SPAWN:<role-base>`（例 `SPAWN:qa`） | coordinator | 运行时 / 全员可见系统回执 | 同角色扩编；仅协调者可发；成功后系统消息「已扩编 <instance>」 |
| `DESPAWN:` | `DESPAWN:<instance>`（例 `DESPAWN:qa-2`） | coordinator | 运行时 / 全员可见系统回执 | 回收副本；Working 或在途 dispatch 引用中拒绝；见 §11.5 |

规则：

1. 前缀区分大小写，出现在消息**开头**（允许一个前导空格）才算命中。
2. 白名单只豁免「纯复述」判定，不豁免空文本与重复发言（同一状态无增量仍算违禁，`[决策]` 除外）。
3. 括号等字符以本表前缀列的字面字符为准：方括号以半角 `[` `]` 为准（`[阻塞]` / `[待决]` / `[决策]`），不做全/半角归一；实现与测试均不引入归一化函数。此条推翻早期「全角」口令——以契约表与 `signals.rs` hexdump（0x5b/0x5d）为准。
4. 新增信号必须先改本表再改 signals.rs，ADR 与代码以 PR/commit 绑定同步，禁止口头约定。
5. 若测试期白名单消息误伤率仍高（qa 判定 §4 风险成立），降级路径不变：只拦空文本，白名单保留为文档契约不删。

---

## 8. 「幽灵目标」防御（1546 事故制度化）

**事故复盘**：门 2 指令「删 1546」中的 1546 从未有任何文件/符号实体，backend 全仓 grep 0 实体命中后正确停手，链路阻塞了一轮。根因是指令只有编号没有指认，任何执行者都无法验证。

**规则（门控校验，入列前单点检查）**：凡属**破坏性指令**（删除文件/模块/符号、改公开接口、清数据），指令文本必须携带至少一个**可验证指认**：仓库相对路径、符号名、或可解析的 issue/需求链接。校验方式为机械匹配（正则即可，不上模型）：

- 路径类：`[\w\-./]+\.(rs|ts|tsx|md|json)` 且该路径在仓库内真实存在；
- 符号类：`\b[A-Za-z_][A-Za-z0-9_]{2,}\b` 且 `grep` 全仓 ≥1 实体命中；
- 链接类：`REQ-\d+` / issue URL 且在需求系统可查。

无指认 → 门**自动不通过**，消息原路退回发起人，计 `ghost_target_rejected`，**不进时间线、不派工**。执行者遇到无指认的破坏性指令无须再报 `[阻塞]` 等指认——门已替它挡了，直接回一句 `GHOST-REJECT` 引用本节即可。

**代价声明**：正则会漏掉「删掉那个没用的东西」这类自然语言坏指令——但这本来就不该被执行，被拒是正确行为，不算漏。

## 9. 角色冲突升级路径

backend 与 qa（或其他两角色）结论不一致时（如 backend 称已修、qa 复测失败）：

1. **对质一轮**：发起人（先发现不一致者）@ 对方并附各自证据（commit hash / 测试输出），限一轮。
2. **仲裁**：一轮未收敛 → 升级 @coordinator，双方各自提交证据摘要（各 ≤5 行），coordinator 依 §7 `[决策]` 前缀拍板，结论即时冻结，任何人不得复议重开。
3. **终审**：coordinator 也无法裁决（技术事实之争，如性能基线争议）→ `[待决]` 升级用户，附两方证据原文。
4. 禁止跨轮次反复拉扯：同一冲突出现在时间线 3 次以上视为协议违例，计入 `conflict_loop` 计数。

## 10. 开源对标（采纳/不采纳及理由）

| 框架机制 | 参考内容 | 决策 | 理由 |
| --- | --- | --- | --- |
| AutoGen 群聊发言权调度 | speaker selection 由 LLM 每轮选下一位发言者 | **不采纳** | 每轮选人需一次额外推理，慢且贵；我们的 @ 显式路由 + coordinator 特判再入（§6.2 T1）已覆盖同等场景，且可解释 |
| LangGraph 状态门控 | 显式 state machine + 条件边控制流程推进 | **采纳（形，不采实现）** | §1 门 0→1→2→3 即手工版状态机；不加依赖，用门枚举 + `UNBLOCK:` 信号实现同等语义 |
| CrewAI 角色契约 | role/goal/backbone 写进 agent 提示词，职责互斥 | **已隐式采纳** | 本群各成员职责在系统提示词中已定义；§7 补上「发起人/消费方」列后契约闭环，无需引入框架 |
| Claude Code subagent 编排 | 主 agent 派生只读/隔离 subagent，结果摘要回传，双向不可见 | **部分采纳** | 采纳「结果摘要回传、过程不上时间线」——对应 §1 禁空回；**不采纳**隔离 worktree 每任务一开：本群任务粒度小，worktree 开销大于收益（与 §3 砍项一致） |
| OpenAI Swarm（轻量 handoff） | agent 间直接 handoff 函数交接 | **不采纳** | handoff 模糊了「负责人唯一」（§1 范围 3），任务 ownership 转移必须过 coordinator，否则验收项 3 失效 |

对标结论：本协议不需要引入任何外部依赖，全部机制可用「门枚举 + 前缀信号表 + 两条机械校验」表达。复杂度红线：任何新增机制若需要模型参与判定（而非正则/枚举），默认进 backlog 不进协议。

---

## 11. 同角色扩编（Scale-out）

**动机**：用户明确要求「协调者可按负载拉起同职能副本」（例：qa 忙不过来 → 再起一个测试 agent）。crate 层 `AgentGroup::add_worker` 已支持无限追加；真正卡住的是 app 层——`TEAM_WORKERS` 启动时一次性固定 7 人、persona/`@` 解析按全名精确匹配、`AgentGroupModel::add_worker` 标了 `#[allow(dead_code)]` 无人调用。本节把「能拉」变成「按契约拉」。

### 11.1 触发条件（三选一即可，不叠 AND）

1. 成员自报（可机读）：`[阻塞] 容量不足: role=<base> inflight=<n> queue=<slug>`（例：`[阻塞] 容量不足: role=qa inflight=3 queue=CP-SCALE-*`）。人话可以附在后面，但冒号后的键值必须在，否则 coordinator 只按普通阻塞处理、不自动 SPAWN。
2. 用户明示：「再拉一个 qa / 再开一个测试」
3. coordinator 判定：同角色全部实例 `status == Working`，且本轮仍有未分派的该角色任务

禁止：worker 互相点名扩编；禁止 coordinator 空喊「再拉一个」而不发 `SPAWN:` 信号。

### 11.2 命名契约

- 基底角色名 = `TEAM_WORKERS` 里的英文名（`qa` / `backend` / `product-manager` / …），不可发明新角色。
- 首个实例保持原名（`qa`）；第 2 个起为 `{base}-{n}`，`n` 从 2 起递增，跳过已占用编号（`qa-2`、`qa-3`…；`product-manager-2` 合法）。
- `role_base_of(name)` 只剥尾部 `-\d+`（锚定末尾的连字符+数字），禁止按「最后一个 `-`」切——否则 `product-manager-2` → `product`，persona 回落空壳（backend 预研失败场景，必须单测钉死）。
- 同名撞车 → `spawn_worker` 返回 Err，不静默覆盖。
- 禁止克隆 `coordinator`（协调者唯一，§1 范围 3 ownership 不变量）。

### 11.3 `@` 路由

| 写法 | 语义 |
| --- | --- |
| `@qa-2` | 精确命中该实例；若实例已 DESPAWN / 不存在 → 解析失败，回落 @coordinator 并附 `[阻塞] 幽灵派工：qa-2 不存在`，禁止静默丢 |
| `@qa` / `@测试工程师`（及一切映射到同一 role base 的中文标题别名） | **同一套闲置选择**：同角色实例中选 `status != Working` 且编号最小者；**全忙时路由层唯一合法动作是立刻回 `[阻塞] 容量不足: role=<base> inflight=<n>`，不自动 SPAWN、不挂待投递队列、不静默丢**——是否 `SPAWN:<base>` 仅由 coordinator 显式决定（扩编权与派工权同属协调者，禁止运行时/worker 私自扩） |
| `@all` | 不变，广播全员（含副本） |

实现锚点：`parse_mentions` 已支持连字符名；`resolve_recipient` 必须遍历 **live 成员**（含 `qa-2`），不能只扫 `TEAM_WORKERS` 静态表；中文标题命中后走与英文 base 相同的闲置策略。禁止再只 `find(|(name,_)| name == m.name)`。

### 11.4 提示词 / persona / 放行权继承

- 副本复用 `TEAM_WORKERS` 同 role base 的 title / duty / persona / skills；查找按 **role base**（去掉尾部 `-\d+`）回落，不得因名字是 `qa-2` 就落到「执行者（worker）」空壳。空 duty / 空 skills = 实现失败（对应 CP-SCALE-5）。
- `member_id` / `name` / session 独立；提示词里「你的名字是 {name}」用实例名，职责用 base。session key 必须按 `member_id`（不得按 name），否则 `qa-2` 会污染 `qa` 的 resume——这是 backend 硬前置。
- 副本不另写性格，避免同职能人格漂移。
- **放行权不随副本复制**：门禁类回执（如 `qa:*-green`）只允许基底实例（原名 `qa`）签发；`qa-2`/`qa-3` 只承担并行执行与证据采集，改期望值或自行放行 = 协议违例。其他角色同理（`backend:*-done` 等完成回执仍由接任务的具体实例签发，但「质量门 green」这种门禁语义独占基底）。

### 11.5 生命周期

| 动作 | 谁发 | 格式 | 效果 |
| --- | --- | --- | --- |
| 创建 | 仅 coordinator | `SPAWN:<role-base>`（例 `SPAWN:qa`） | 调 `spawn_worker`，成功后系统消息入列「已扩编 qa-2」；失败回 `[阻塞]` |
| 回收 | 仅 coordinator | `DESPAWN:<instance>`（例 `DESPAWN:qa-2`） | 目标先标 `Retiring`（=Draining）：① `status == Working` → 直接拒绝；② 仍有未完成 dispatch 引用该 `member_id` → 同样拒绝（或保持 Retiring 直到在途 hop 排空），禁止瞬间硬删导致下一跳 `resolve_recipient` 变 None 死链；③ 在途排空且非 Working 后才从成员表摘除 |
| 自动回收 | — | — | **不做**。副本完成任务回到 Waiting 后保留，由 coordinator 显式 DESPAWN 或会话结束一并清理。理由：自动回收会 concurrent 踩正在被 @ 的实例。 |

**并发约束（backend 卡点收编）**：

1. `spawn_worker` 的「扫描已占用编号 + 插入成员」必须在同一临界区完成；两轮 `SPAWN:qa` 并发时至多一个拿到 `qa-2`，另一个要么拿到 `qa-3`，要么触顶返 Err——禁止双分到同名或静默覆盖。model 写路径串行即可，不另引入分布式锁。
2. 新副本的 session 必须在插入成功后立刻按新 `member_id` 建立空槽，禁止复用基底实例 resume（现状 `session_ids: HashMap<member_id, uuid>` 已按 id 隔离，保持这个不变量）。
3. `SPAWN:` / `DESPAWN:` 加入 §7 白名单表（发起人 = coordinator，消费方 = 运行时 / 全员可见系统回执）。**同时 `parse_receipt` 必须排除所有信号前缀**——现状 `split_once(':')` 会把 `SPAWN:qa` 误解析成回执 `(SPAWN, qa)`，门控与回执通道交叉污染；信号表与回执解析同 commit 修复。常量字节先 hexdump 再入表（半角教训）。

### 11.6 上限（成员上限 ≠ 在飞上限，必须拆开）

两套闸门独立，扩编不得偷偷抬高在飞硬顶——否则拉起 `qa-2`/`qa-3` 只是让排队更长，吞吐不涨（对应 CP-SCALE-7）。

| 闸门 | 常量 | 默认/硬顶 | 触顶行为 |
| --- | --- | --- | --- |
| 每 role 成员数 | `MAX_ROLE_REPLICAS` | 3（含原名，最多到 `-3`） | `SPAWN:` 返回 Err + `[阻塞] 扩编触顶:role=<base>` |
| 群总成员数 | `MAX_GROUP_MEMBERS` | 16（含 coordinator） | `SPAWN:` 返回 Err + `[阻塞] 扩编触顶:group` |
| 同时在飞 CLI | `max_inflight`（已有） | 默认 2 / 硬顶 `AGENT_GROUP_MAX_INFLIGHT_HARD_CAP=5` | **扩编不修改此值**；超出在飞的回合按现有 semaphore 排队等待，不标 Blocked |

两套错误文案禁止混用：成员触顶用 `扩编触顶:role|group`；在飞满不是阻塞信号，沿用 await。不引入第二套排队队列服务。

### 11.7 开源对标（本轮检索限额失败，以机制事实 + §10 既有对标推进；网络恢复后补链接）

| 框架机制 | 参考内容 | 决策 | 理由 |
| --- | --- | --- | --- |
| CrewAI hierarchical process | manager agent 按需把任务分给 worker 池 | **采纳形** | coordinator = manager；`SPAWN:` = 池扩容。不引入 CrewAI 依赖与其 LLM-as-manager 选人 |
| LangGraph `Send` fan-out | 运行时按 map 扇出到同构节点 | **采纳形不采实现** | `@qa` 默认路由 ≈ 选闲置实例；不做动态图重编译 |
| Claude Code Task / subagent | 主 agent 派生子 agent，结果摘要回传 | **部分采纳** | 采纳「coordinator 拉起、结果回时间线」；**不采纳**每任务隔离 worktree（§10 已否决，粒度不值） |
| AutoGen speaker selection / GroupChat | 每轮 LLM 选下一位 | **不采纳** | 与 §10 同因：贵、慢、不可解释；`@` + 闲置策略已够 |
| OpenAI Swarm handoff | agent 间直接交接 | **不采纳** | ownership 必须过 coordinator；扩编是加人手，不是交棒 |

### 11.8 不做（防过度设计）

- 不做跨角色「万能替身」（frontend 忙了拉起 frontend-as-qa）——角色契约互斥是价值，不是障碍。
- 不做基于 token/耗时的自动弹性伸缩——触发必须可解释（§11.1 三条）。
- 不做副本间私有信道——一律走群时间线，否则 §7/§8 机械校验失效。
- 不克隆 coordinator。

### 11.9 实现分工锚点（供 backend，本节冻结后才动手）

1. `AgentGroupModel::spawn_worker(role_base) -> Result<String, SpawnError>`：校验 base ∈ TEAM_WORKERS、未触顶、生成下一编号、调已有 `add_worker`；写路径串行（编号分配与插入同临界区）。
2. 抽纯函数 `role_base_of(name) -> &str`——**仅剥尾部 `-\d+`**；单测必须覆盖 `product-manager-2` → `product-manager`（不是 `product`）。`member_title` / persona / `skills_for_name` 全部改走 base 回落——可先于 SPAWN 入口单独落地。
3. `resolve_recipient`：精确名 → 中文标题（同 base 走闲置策略，`@测试工程师` ≡ `@qa`）→ 再模糊；必须遍历 live 成员含副本，不能只扫静态 `TEAM_WORKERS`；全忙走 §11.3；DESPAWN 后精确 @ 失败回落 coordinator（CP-SCALE-8）。
4. coordinator 提示词补一句：同角色过载时发 `SPAWN:<role>`，禁止只口头说「再拉一个」。
5. signals.rs 增 `SPAWN:` / `DESPAWN:`；**`parse_receipt` 排除全部信号前缀**；契约测试覆盖「`SPAWN:qa` 不是回执」。常量字节先 hexdump。
6. 断言 `spawn_worker` 路径不调用 `set_max_inflight`（CP-SCALE-7）。
7. 单测额外必测：并发双 SPAWN 不撞名；`product-manager-2` base 回落；Retiring 在途禁摘表。

### 11.10 验收锚点（与 qa CP-SCALE-1～8 一一对应）

| qa 用例 | 本节条款 |
| --- | --- |
| CP-SCALE-1 SPAWN 产出 `qa-2`、禁同名 | §11.2 |
| CP-SCALE-2 已有 `qa`/`qa-2` → `qa-3` | §11.2 |
| CP-SCALE-3 `@qa-2` 精确命中 | §11.3 |
| CP-SCALE-4 `@qa` 选闲置；全忙唯一动作 | §11.3（已写死：回 `[阻塞] 容量不足`，**不**自动 SPAWN） |
| CP-SCALE-5 `qa-2` prompt 与 base 同源 | §11.4 |
| CP-SCALE-6 成员上限触顶回阻塞 | §11.6 行 1/2 |
| CP-SCALE-7 扩编不抬 `max_inflight` | §11.6 行 3 + §11.9.6 |
| CP-SCALE-8 DESPAWN 后 `@qa-2` 失败回落 | §11.3 + §11.5 |

缺任一条 = §11 未完成，qa 有权拒收。backend 按本锚点实现后 qa 跑 CP-SCALE-* 给 `qa:scaleout-tests-green`。

### 11.11 花名册视图契约（供 frontend，防口头对接）

侧栏 / mention 弹层只消费以下只读投影，不直接扫 `TEAM_WORKERS` 静态表。backend 在 `spawn_worker` / `despawn_worker` / 状态变更后更新投影；缺字段 frontend 有权 `@backend` 要契约，禁止臆造。

`MemberRosterView` 每行字段：

| 字段 | 类型 | 语义 |
| --- | --- | --- |
| `member_id` | string | 唯一键，session 亦按此 |
| `name` | string | 实例名（`qa` / `qa-2`） |
| `role_base` | string | `role_base_of(name)` 结果 |
| `instance_index` | u32 | 原名=1，`-2`→2，`-3`→3 |
| `title` | string | 中文职称（按 base 回落） |
| `status` | enum | Waiting/Working/Spawning/Done/Failed/Retiring… |
| `busy` | bool | `status == Working \|\| Spawning` 的派生，供弹层标「闲置/工作中」 |

UI 约束（与 frontend / ui-ux 提案对齐，本轮可做 1+2，描边闪为顺手项）：

1. 侧栏按 `role_base` 分组；主行 `标题 · 闲置数/总数`；Working/Blocked/Retiring 实例强制展开顶出。同 base 副本缩进，不另开分区标题。
2. mention 弹层同时列出 base 默认项与精确实例，默认项旁标闲置/工作中；气泡显示 `name · 短职称`，后缀不藏。
3. SPAWN 成功后侧栏按投影增量插入一行（Spawning→Waiting），禁止整表+消息区全量重排；系统回执「已扩编 …」用独立弱样式，触顶阻塞用 warning 色，不与 Failed 红抢语义。
4. **视觉家族**：头像色表 / 首字母 / 标题一律按 `role_base` 回落——`qa-2` 不得掉到灰底默认色；色值与间距规范由 ui-ux 出一页，frontend 改 `render_avatar` + sidebar，UI 层禁止另造 `role_base` 解析（复用 backend 纯函数）。
