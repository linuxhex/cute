# OMJF-00000 计划：role base 纯函数预研

1. 在 `agent_group_model.rs` 增加 `role_base_of(name) -> &str`（只剥尾部 `-\d+`）
2. 增加 `next_instance_name(base, existing_names) -> Result<String, &'static str>`（跳过已占用，触顶 Err）
3. `skills_for_name` 入参先走 `role_base_of`
4. `member_title` / prompt 内 `TEAM_WORKERS.find` 改按 base 比较
5. 单测：剥后缀边界 + next 编号 + title/skills 对副本回落
6. 编译/测试：`cargo test -p cute --lib agent_group_model::tests`（或等价 app 包名）确认绿
