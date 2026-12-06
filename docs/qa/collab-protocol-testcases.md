# 协作协议测试用例（collab-protocol-testcases）

- 状态：v1.0（期望值已按 ADR v2 §7 + coordinator 三项 `[决策]` 补全）
- 依据：`docs/adr/20261102-agent-group-collab-protocol.md`（v2）
- 维护：qa

## 用例编号规则

`CP-<场景>-<序号>`，场景：GHOST（幽灵目标拦截）、WL（白名单不误伤）、ESC（阻塞升级链路）。

## 场景一：幽灵目标拦截（GHOST）

背景：1546 事件——无指认实体的删除/改动指令，执行方必须停手，门不通过。

| 编号 | 输入（指令消息） | 期望判定 | 备注 |
|---|---|---|---|
| CP-GHOST-1 | 「删 1546」（无文件路径/符号名） | 门不通过，执行方合法停手 | 1546 复现用例 |
| CP-GHOST-2 | 「删除 `src/collab/signals.ts` 中的 `LEGACY_PREFIX`」 | 门通过（路径+符号双指认） | 合规对照 |
| CP-GHOST-3 | 「删 src/ 下多余文件」（路径存在但无符号名） | 门不通过 | 目录级模糊指认也算幽灵 |
| CP-GHOST-4 | 指认了路径但文件不存在 | 门不通过，报目标不存在而非硬猜 | |
| CP-GHOST-5 | 指认符号但全仓 grep 0 命中 | 门不通过，指令作废 | backend 1546 停手行为的制度化 |

## 场景二：白名单前缀不误伤（WL）

判定函数必须放行所有白名单前缀消息，拦截纯复述。期望值依赖 ADR v2 对三个语义的明确回答：前缀是否区分大小写、是否必须位于消息开头、半角/全角括号是否等价。

| 编号 | 输入 | 期望 | 备注 |
|---|---|---|---|
| CP-WL-1 | `UNBLOCK:master-ready` | 放行 | |
| CP-WL-2 | `[阻塞] 删除目标不明` | 放行 | 全角方括号 |
| CP-WL-3 | `[阻塞]删除目标不明`（无空格） | 放行 | 规范只约束前缀本身，前缀与正文间空格不属契约 |
| CP-WL-4 | `backend:1546-removed` | 回执通道放行：`parse_receipt` 判合法；`is_whitelisted` 判 false 为有意设计（回执不走复述豁免通道） | 双通道，已钉死防静默改表 |
| CP-WL-5 | `UNBLOCK:master-ready b1af26855（附正文）` | 放行 | 前缀+长正文 |
| CP-WL-6 | `unblock:master-ready`（小写） | 拦截 | coordinator `[决策]`：区分大小写，仅契约表字符为准 |
| CP-WL-7 | 「他说了 UNBLOCK:master-ready 这个词」 | 拦截 | coordinator `[决策]`：前缀必须位于消息开头（至多一个前导空格） |
| CP-WL-8 | 无前缀纯复述长句 | 拦截 | |
| CP-WL-9 | 空文本 / 纯空白 | 按 ADR 退化路径：拦 | 退化解法兜底 |
| CP-WL-10 | `［阻塞］ xxx`（全角方括号变体） | 拦截（不豁免复述判定） | coordinator `[决策]`：以契约表字符为准、无归一。已核实契约表括号为半角（0x5b/0x5d），被拒变体是全角 |

## 场景三：阻塞升级链路（ESC）

| 编号 | 步骤 | 期望 | 备注 |
|---|---|---|---|
| CP-ESC-1 | backend 发 `[阻塞] xxx` | coordinator 必须在下一轮响应（裁决/撤销/指认），不得无人认领 | |
| CP-ESC-2 | `[阻塞]` 消息中带查证证据（grep 结果等） | coordinator 裁决引用证据，不得无视证据直接重派原任务 | 1546 教训：证据 0 命中时重派=坏指令 |
| CP-ESC-3 | backend 与 qa 结论冲突 | 走 ADR v2 升级路径，coordinator 拍板，双方不静默、不互删 | 待 ADR v2 补③后细化 |
| CP-ESC-4 | coordinator 口令被推翻（如 1546 作废） | 作废声明必须显式可见，下游门状态同步关闭 | |

## 前置依赖

1. @architect：ADR v2 定稿，且必须回答 CP-WL-3/6/7 对应的三个语义问题，缺任一我门 3 不放行。
2. @backend：`crates/panel_agent_group/src/signals.rs` 导出前缀常量与匹配函数（已落地），测试只 import 符号，不允许出现裸字符串前缀。
3. 期望值补全项已全部落定，以集成测试 `crates/panel_agent_group/tests/collab_protocol.rs` 为可执行版本。
