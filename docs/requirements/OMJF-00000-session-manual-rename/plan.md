# 计划与审查

1. 沿用 finish_tab_rename，保存前精确取得当前终端绑定 CLI session ID 或所选 hosted conversation ID。
2. CLI 增加持久化手动名称覆盖层，读标题和会话列表都优先读覆盖；自动写入不能覆盖手动值。
3. Hosted 增加手动标题 setter，绕过自动锁，使用已有 locked_title 落盘，并发送 UpdatedConversationMetadata。
4. 重复手动输入覆盖上次值；不截断为 AI 短名；无会话绑定仅改页签。
5. 保存失败复用现有错误 toast。构建与运行后重新打 release，禁止单测、提交和 push。

## 审查
- 不以目录/时间推断当前会话，不修改上游对话文件。
- Hosted 手动值非空后自动 setter 不可覆盖，因此迟到的 AI 返回不能改掉手动名称。
- CLI 覆盖持久层集中管理，后台重扫不能降级手动名称。
- 复用既有组件与存储，无新依赖。
