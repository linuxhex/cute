## pm 命名一致性回归项（2026-11-03 新增）

前置： coordinator→pm 改名合入后必跑。

1. 显示层无残留：
   `grep -rn "协调者" ~/Study/panel ~/.panel-oss/agent_groups/Agent_Team.json` → 期望 0 hit
   （注意：设计文档中「协调者」若是历史决策记录可豁免，但需 devops 在 diff 里显式列出豁免清单，默认不放行）
2. 路由双键可达：群内分别 @pm、@coordinator 各发一条消息，两者均必须路由到同一实例，任何一条失败即 FAIL。
3. 默认值一致：`lib.rs` / `agent_group_model.rs` / `agent_group_view.rs` 中默认职责文案应为 `pm（项目经理）`，不允许一半 pm 一半协调者。
