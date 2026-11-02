# PRD：Agent Group 协作 / 交互 / 配合能力升级（开源对标）

- **作者**：product-manager
- **日期**：2026-11-02
- **状态**：**P0 已冻结**（US-1/2/3；US-2=严格拦 Completed + override + 旧任务兼容；coordinator 已拍板）
- **范围**：只做「用户可感知且可验收」的协作能力；不引入 MetaGPT/CrewAI/AutoGen 依赖；不推翻现有两层 spawn / ownership 过 coordinator 的设计。
- **架构对齐**：采纳 `dispatch_message_id` + `try_complete_task` + `open_blockers`；P0 不扩信号前缀、不上 SharedFactLedger、不做自动重规划进程。
- **交互对齐（ui-ux）**：阻塞条落**消息流顶 sticky**；任务区落**侧栏成员下折叠段**；二者不同栈。description≤28 字；阻塞默认最多 3 条。

## 0. 产品立场（先砍）

这个需求我不认可「把开源多智能体框架整套搬进来」——原因三条：

1. ADR `20261102` §10/§11.7 已否决 AutoGen 发言权调度、Swarm 直接 handoff；再提等于无视冻结决策。
2. 用户痛点不是「缺一个框架」，是群里**协作过程不可见、交接物不可验、阻塞升级靠聊天糊**。
3. crate 里 `AgentTask` / 信号表 / SPAWN 已有骨架；缺口在**产品化接线与交互**，不是再造编排引擎。

**替代方案**：对照开源「形」，只挖 5 条能落到现有 `AgentGroup` 的用户故事；P0 只做前 3 条。

## 1. 开源对标 → 可产品化的机制（采纳形）

| 开源 | 机制精华 | 对本产品的翻译 | 决策 |
| --- | --- | --- | --- |
| MetaGPT | SOP 文档交接（PRD→设计→代码有结构化产物） | 「交接物契约」：任务完成必须附可机读交付清单 | **采纳形** |
| CrewAI | Role / Task / Process 分离；hierarchical manager | 已有角色 + `AgentTask`；补「任务看板可读」与池扩容（SPAWN 已有） | **补齐产品面** |
| Magentic-One | Orchestrator + 共享事实 / 重规划 | 「事实卡」：关键结论/证据钉在侧栏，防复述漂 |
| ChatDev | 对话式评审闭环 | 「复验闭环」：QA 签字位可视化，禁止口头全绿 |
| AutoGen speaker selection | 每轮 LLM 选人 | — | **不采纳**（贵、慢、不可解释；@ 路由已够） |
| OpenAI Swarm handoff | agent 间直接交棒 | — | **不采纳**（ownership 必须过 coordinator） |

## 2. 现状能力缺口（对照代码/ADR，非口号）

| # | 缺口 | 证据 |
| --- | --- | --- |
| G1 | 任务状态机在 crate 有，侧栏任务板对用户仍半透明 | ADR `20261101` §6.2.5；`active_tasks` API 在，view 有建任务注释但用户难一眼看清「谁在干什么、卡在哪」 |
| G2 | 交接靠聊天长文，无结构化交付物字段 | `AgentTask` 只有 `description`/`status`，无 `artifacts`/`acceptance` |
| G3 | `[阻塞]`/`[待决]`/`[决策]` 协议有，升级路径缺可视化与超时兜底 | ADR §7/§9；信号在 `signals.rs`，UI 无阻塞队列视图 |
| G4 | 事实/证据散落时间线，复验时靠翻聊 | 无 shared-fact 投影；QA「近邻冒充」事故即此缺口 |
| G5 | @提及 / 扩编回执有系统消息，反馈不够「点过就有」 | 复制/SPAWN 本轮在补交互；提及命中/全忙阻塞仍偏文本 |

## 3. 用户故事（按优先级）

### US-1 P0｜任务看板可读（对应 CrewAI Task 可见性 / G1）

**作为**用户，**我希望**侧栏一眼看到每个活跃任务的负责人、状态、一句话摘要，**以便**不靠翻聊天判断群是否在空转。

**验收标准**：
1. 侧栏成员树下「任务」折叠段列出 `task_board_rows`（`Pending|InProgress` 全量 + 本会话最近终态 ≤5）；数据同源 `active_tasks`，禁止扫 Chat。
2. 每行单行密排：状态点 + `worker_name` · 状态短标 · `description`（**≤28 字**，220px 不双行）· 相对时间右对齐。
3. 有 `dispatch_message_id`：整行可点 → 滚到对应 `TaskDispatch`；无锚点：灰显「无锚点」、不可点。
4. 建任务/终态与看板同一数据源；禁止 Chat 正则冒充完成（对齐 E11）。
5. 空态：不画表头；弱文案「等待分派」；N=0 默认收起，有活跃任务默认展开。

**不做**：拖拽改派、甘特图、跨群聚合、顶栏塞任务板。

### US-2 P0｜交接物契约（对应 MetaGPT SOP 产物 / G2）

**作为**coordinator/qa，**我希望**任务完成时强制带「交付物清单 + 自检项」，**以便**下一棒不用猜「改了啥、怎么验」。

**验收标准**：
1. `AgentTask` 增：`artifacts: [{kind, ref_path, note}]`、`self_check: [str]`、`handoff_enforced: bool`（kind ∈ `diff|path|test|grep|url|other`；新派默认 `true`，反序列化缺省 `false`=旧任务兼容）。
2. 完成必须走 `try_complete_task`：`handoff_enforced && artifacts 空` → **不得**标 `Completed`，保持 `InProgress` + 系统消息 `[阻塞] 交接物缺失`；coordinator 显式 override → Completed + System「coordinator 强制收口」。
3. P0：任务行/完成气泡**只读展开** artifacts；逐条勾「已核/未核」放二期（不挡本迭代）。
4. 与现协议兼容：聊天仍可用自然语言，但 enforced 任务完成态以结构化字段为准；禁止裸 `update_task_status(..., Completed)`。

**不做**：自动从 git diff 推断 artifacts（可后续）；不引入外部文档仓库；不做「仅 warning 仍可 Completed」（产品否决）。

### US-3 P0｜阻塞升级可视化（对应 Magentic-One 重规划入口 / G3）

**作为**用户，**我希望**所有未关闭的 `[阻塞]`/`[待决]` 聚在一处并显示负责人与等待时长，**以便**知道该催谁、何时该我拍板。

**验收标准**：
1. **消息流顶 sticky「阻塞条」**（有才显，禁止空壳；**不上侧栏**——避免与成员黄点双重噪音）：列出 `open_blockers()` 未关闭项。
2. 每条：`[阻塞|待决]` · opener · summary≤36 字 · 等待 Xm · owner（默认 coordinator）；默认最多显 3，其余「还有 N 条」展开；最旧在上。
3. 超时：>10 分钟且无 coordinator 回应 → 条警告态 + 系统 @用户「待你决策」（不自动改派、不弹模态）；已升级留弱标，不闪烁。
4. `[决策]`/`UNBLOCK:` 后条移除；关闭留痕靠原消息，不另开历史抽屉。
5. 与 ADR §9 一致：UI 只可视化，不改协议语义；点条滚到 `source_message_id`。

**不做**：自动重试/改派；侧栏再列阻塞；「全员禁言」类伪协议。

### US-4 P1｜共享事实卡（对应 Magentic-One shared facts / G4）

**作为**qa/architect，**我希望**关键已核事实（如 `SpawnError::InProgress` grep=0）钉在侧栏事实卡，**以便**后人不得用近邻符号冒充完成证据。

**验收标准（修订，与架构对齐）**：
1. **不新增** `[事实]` 信号前缀（P0/P1 首版都不扩协议表）。
2. 写入只认结构化回执 / `[决策]` / `UNBLOCK:` 成功路径 upsert（若落地 SharedFactLedger）；禁止 Chat 启发式抽事实。
3. 侧栏事实卡展示有效事实 ≤20 条（按 `updated_at` 淘汰）；废止/覆盖留痕。
4. 完成线/放行话术若引用已废止事实 → QA 预审清单至少文档级标红。

**不做**：向量检索知识库；不做跨会话永久知识图谱；不做「先加 `[事实]` 前缀再补写入」。本迭代 **不进 P0**。

### US-5 P1｜@与扩编的即时交互反馈（对应交互能力 / G5）

**作为**用户，**我希望**@ 某人、新建副本、复制选中都有即时可视反馈，**以便**确认系统吃到了操作而不是「点了没反应」。

**验收标准**：
1. @ 命中：输入 `@qa` 选定后，发送瞬间目标成员侧栏闪一下（已有家族色），消息气泡显示投递角标。
2. `@qa` 全忙：气泡下直接出 warning 条「容量不足 · 已通知 coordinator」，不静默。
3. 右键「新建副本」成功/冷却窗内连点：分别出 toast「已扩编 qa-2」/ 无 toast 且不增员（对齐 debounce 口径）。
4. 选中复制：无额外弹窗；失败时状态栏一句原因。

**说明**：轨 A（复制 + spawn UI）收口后，本故事只补「反馈层」，不重做 spawn 原语。

## 4. 优先级与建议实施切片

| 优先级 | 故事 | 建议 Owner | 依赖 |
| --- | --- | --- | --- |
| **P0-1** | US-1 任务看板 | frontend/ui-ux + backend 投影 | `active_tasks` 已有 |
| **P0-2** | US-2 交接物契约 | backend（模型字段）+ qa（验收勾选） | 扩展 `AgentTask`；architect 出接口 |
| **P0-3** | US-3 阻塞条 | backend 解析关闭关系 + ui-ux | 复用 `signals.rs` 前缀 |
| P1 | US-4 事实卡 | backend + qa 预审清单 | 新前缀需进 ADR 信号表 |
| P1 | US-5 反馈层 | ui-ux + view | 轨 A 提交后 |

**给 coordinator 的拍板建议**：本迭代只进 **US-1 + US-2 + US-3**。US-4/5 进下一切片。再加「自动重规划 / LLM 选人 / 直接 handoff」我反对——与已冻结 ADR 冲突且不解决当前可验痛点。

## 5. 非目标（写进验收，防止膨胀）

- 不引入 MetaGPT / CrewAI / AutoGen / LangGraph 运行时依赖。
- 不改「ownership 必须过 coordinator」、不开放 worker 互 handoff。
- 不自动弹性伸缩（触发必须可解释，ADR §11.1）。
- 不做跨会话永久记忆库。
- 不把聊天正则当任务完成依据。
- **本迭代不上 SharedFactLedger / 自动重规划进程 / US-4 事实卡 UI**（一律 P1/另单）。
- 不把阻塞条与任务板塞进同一侧栏垂直栈；不拓宽 220 侧栏。

## 6. 验收总闸（设计冻结必过）

1. 每条 P0 故事有「用户可操作步骤 + 可观察证据」（截图/日志/字段），禁止「代码存在即完成」。
2. 与轨 A 解耦：轨 A 有限放行可先提交；本 PRD 单独立项，不堵复制/spawn 收口。
3. QA 预审：handoff 完整（US-2）、无半截阻塞链（US-3）、任务板与状态机同源（US-1）。
4. architect 提案必须声明：改哪些模块、不改两层 spawn、风险评估；否则不开 backend 实施单。

## 7. 冻结结论（coordinator 已拍 · 产品落文档）

1. ✅ P0 锁定 US-1/2/3；US-4/5 → P1
2. ✅ US-2：**严格拦 Completed** + coordinator override + `handoff_enforced` 旧兼容；否决「仅 warning」
3. ✅ 授权 architect 按 P0-a→b→c 拆 backend 实施单；不扩信号前缀、不改两层 spawn
4. ✅ **交互改口（采 ui-ux）**：阻塞条=消息流顶；任务区=侧栏成员下；description≤28；阻塞默认≤3；勾选核验=P1

**产品已签字、禁止回潮**：SharedFactLedger/自动重规划不上本迭代；`[事实]` 前缀不做；侧栏不硬塞「成员+阻塞+任务」三栈。
