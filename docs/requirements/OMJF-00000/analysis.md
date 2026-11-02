# OMJF-00000 分析：§11 预研纯函数（role base 回落）

## 背景
同角色扩编（`qa-2`）落地前，`TEAM_WORKERS` / `skills_for_name` / `member_title` / prompt 查找全是精确名字匹配。不先抽 `role_base_of`，一 SPAWN 就会产出空 duty / 零技能僵尸成员。

## 本切片范围（coordinator 授权预研，禁止接入口）
- 新增纯函数 `role_base_of`：仅剥尾部 `-\d+`
- 新增纯函数 `next_instance_name`：在已占用名集合上生成下一编号
- `skills_for_name` / `member_title` / `build_agent_prompt` 的 TEAM_WORKERS 查找改走 role base
- 单测覆盖：`product-manager` / `product-manager-2` / `qa-2` / 无后缀 / 触顶编号跳过

## 明确不做
- 不接 `spawn_worker` / `despawn_worker`
- 不改 `add_worker` 调用路径
- 不改 coordinator 提示词 SPAWN 纪律
- 不改 `signals.rs`
- 不 push

## 验收
- `cargo test` 相关单测全绿
- `qa-2` 若手动 `add_worker` 进群，title/skills/prompt duty 与 `qa` 同源（非空壳）
