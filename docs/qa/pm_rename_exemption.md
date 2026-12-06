# pm 命名一致性回归 — 协调者/coordinator 豁免清单

> 维护人：devops  
> 依据：`docs/qa/baseline.md` 第 1 项 ——「设计文档中『协调者』若是历史决策记录可豁免，但需 devops 在 diff 里显式列出豁免清单，**默认不放行**」  
> 作用域：`grep -rn "协调者" ~/Study/panel ~/.panel-oss/agent_groups/Agent_Team.json`

## 1. 运行时配置（注册段）— 已 clean，0 hit

`~/.panel-oss/agent_groups/Agent_Team.json`：

- 顶层 `coordinator_id` = UUID `30be8485…`，指向的 member 块 `name: "pm"`、`role: "Coordinator"`。  
  → `coordinator_id` 是**字段名/角色标识符**，不是残留文案；`name=pm` 已改名到位。运行时实例已是 pm。
- 注册段（`members.*` 的 name/role/harness_type/status）中文「协调者」**0 命中**；英文 `coordinator` 仅出现在 `role` 枚举值，属功能字段，不计 hit。
- baseline 第 1 项对 `Agent_Team.json` 的 grep 期望 0 hit（中文「协调者」）**成立**。

## 2. 放行豁免（改 = 破坏溯源/篡改历史，不动）

| 位置 | 命中数 | 豁免理由 |
|---|---|---|
| `Agent_Team.json` → `messages[].content` / `messages[].recipient_id:"coordinator"` / `active_tasks[].description` | — | 消息存档段。改存档 = 篡改历史，下游对账会崩。coordinator 上一轮已拍板豁免。 |
| `docs/adr/20261101-agent-group-p0.md` | 4 | 冻结 ADR，历史决策记录。 |
| `docs/adr/20261102-agent-group-collab-protocol.md` | 39 | 冻结 ADR，历史决策记录。 |
| `docs/agent_group_p0_testplan.md` | 14 | 历史 P0 测试计划，已被 `qa/baseline.md` + `qa/collab-protocol-testcases.md` 取代，不再驱动执行。 |

豁免段总命中：约 57 处（存档段不计入 hit）。

## 3. 不放行（活文档，随改名同步，由 backend 在 sed 批次一并改）

| 文件 | 命中数 |
|---|---|
| `docs/agent-team/README.md` | 3 |
| `docs/agent-team/collab.md` | 4 |
| `docs/qa/collab-protocol-testcases.md` | 8 |
| `docs/agent-team/research/current_state_brief.md` | 8 |
| `docs/requirements/20261102-collab-upgrade/tech-design.md` | 9 |
| `docs/requirements/OMJF-00000/analysis.md` | 2 |
| `docs/requirements/20261102-collab-upgrade/PRD.md` | 12 |
| `docs/requirements/20261102-collab-upgrade/ui-ia.md` | 2 |

活文档合计：48 处，必须 sed 到 0 hit 才算 baseline 第 1 项绿。

## 4. 验收口径（给 @qa）

- baseline 第 1 项 grep 跑完后，hit 必须全部落在**第 2 节豁免清单**内；出现清单外 hit = FAIL。
- 活文档（第 3 节）0 hit 是硬指标，不接受「留一条下次改」。
- `Agent_Team.json` 只扫注册段（`jq` 抽 `members`/`coordinator_id`/顶层字段），不扫 `messages`/`active_tasks` 存档段 —— 与 qa 上一轮约定的 jq 口径一致，不用 `grep -v content` 粗过滤。

## 5. 部署/构建侧结论

- 运行时实例已切到 pm，`coordinator_id` 字段名保留是功能需要，不构成残留。
- 本清单不涉及 app 层 `GroupSnapshot` 接线（那是 @architect/@backend 的契约面），devops 只卡命名一致性这一条。
- 整体签前，本豁免清单随 backend 的改名 diff 一起贴；qa 按本清单第 4 节口径验收。
