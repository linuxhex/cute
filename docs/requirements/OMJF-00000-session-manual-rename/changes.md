# 改动与验证

- Rename tab 显式输入支持重复更改非空名称，保存前同步明确绑定的会话；失败展示现有错误 toast。
- Hosted：set_manual_title 独立于自动锁；完整名称存入已有 locked_title，并刷新持久化与历史元数据。
- CLI：secure_state_dir/state_dir 中 external_cli_session_title_overrides.json 原子保存手动覆盖；读取、扫描、会话列表优先使用手动名称，迟到 AI 不可覆盖；不写上游 transcript。
- 所有窗口重绘并触发 save_app；岛使用页签同源标题。
- 折叠岛依次轮播会话，展开后再次点击立即收起；长标题相位保留在共享滚动状态中，不被模型刷新重置。

## 验证
- cargo build -p cute：通过（真实编译/链接）。
- git diff --check：通过。
- macOS 驱动 AVAILABLE，后台只读 AX 快照成功；未执行连续两次改名、重启持久化及岛点击验收，不宣称交互通过。
- 未写/跑/改单元测试；未提交或 push。
- CLI 手动改名保存当前为同步原子磁盘写，可能短暂等待磁盘；后续可改成串行异步事务，但本轮未引入额外状态机。
