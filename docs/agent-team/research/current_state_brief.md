# Agent Team 现状速览（给开源对标做基准）

> 用途：architect / product-manager 调研开源多 agent 协作框架时，拿这份当「我们当前是什么样」的基准，逐项对照「别人怎么做 × 我们怎么做 × 差距与可借鉴点」。

## 1. 架构形态

- 协调者（coordinator）+ 动态 worker 的两层结构，角色固定 8 个：architect / backend / devops / frontend / product-manager / qa / ui-ux / coordinator。
- worker 可同角色扩编（`SPAWN:<role-base>`）与回收（`DESPAWN:<instance>`），扩编是协调者特权。
- 实现层：`crates/panel_agent_group`（数据模型 + 任务状态）+ `app/src/ai/agent_sdk/agent_group_harness.rs`（进程管理 / 消息路由）。
- 协议文档：`docs/agent-team/collab.md`（可由团队自完善，下一回合读盘生效）；路由硬约束（@格式、SPAWN/DESPAWN、复读压制）锁在代码 prompt 里。

## 2. 消息路由现状

最近 5 个 commit 都在打磨路由，说明这是当前痛点集中区：

| commit | 改动 |
|---|---|
| aad7edef8 | 用户 @ 具体人时绝不派协调者转发 |
| 41e0d5e66 | 无 @ 时全员扇出（大家都看下） |
| baa1527bb | 无 @ 只派协调者，@all 才全员扇出 |
| 99dd9b80b | 改用 one-shot + 每个 agent 自己在群里的最新 3 条对话 |
| f19fd2403 | history 改成各 agent 自己的最近 3 条 + 清理残余 session 参数 |

即当前规则：无 @ → 协调者；@all → 全员；@具体人 → 直达。上下文裁剪：每个 agent 只看自己最近 3 条群消息。

## 3. 已显式识别的痛点（来自 collab.md 与 runtime_log）

- 协调者空回（「收到，稍后」）→ 已写「首响必须含判断」硬约束。
- 广播风暴（@all 扇出导致卡顿）→ 已限「单条 @ 人数 ≤2」「禁止集体都看下」。
- 协调者复述用户原话 → 已禁。
- 收敛判定模糊 → 已写「双证据收敛」「状态快照里还有成员工作中禁止最终结论」。
- 二次确认环（中心化转发导致延迟）→ collab.md 标 P0，结论是「直达优先」而非加编排框架。

## 4. 对照维度建议（给 architect）

逐个开源框架填这几列：
1. 路由模型：supervisor 转发 / @提及直达 / round-robin / 抢占式发言
2. 上下文裁剪：全量共享 / 各自最近 N 条 / 结构化黑板 / 消息总线
3. 并发控制：串行 / 并行 / 条件并行
4. 收敛机制：投票 / 协调者裁决 / 自动终止条件 / 人工确认
5. 角色边界：固定角色 / 动态生成 / 无角色
6. 状态机：有无显式任务状态机（Pending/InProgress/Completed…）
7. 共享工作区：worktree / 共享文件 / 黑板 / 无

我们已有：@直达、各自最近 3 条、SPAWN/DESPAWN、双证据收敛、共享 worktree、显式 TaskStatus 状态机。重点找「我们没做、但开源证明可行」的增量。
