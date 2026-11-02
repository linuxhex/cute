# ADR 20261102 — Agent Group 协作协议（范围 B）

- **状态**：Accepted（冻结，验收 1～9 不扩）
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
| `crates/cute_agent_group/src/lib.rs:243` 附近 | `AgentGroup` 增加 `write_leases: HashMap<PathBuf, MemberId>` 与 `task owner` 字段 |
| `crates/cute_agent_group/src/lib.rs:528`（`build_skill_context_prompt`） | 注入协作纪律段：单写者 / 禁空回 / 负责人唯一 / 无 @ 只打 coordinator |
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
