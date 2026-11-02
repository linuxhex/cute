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
