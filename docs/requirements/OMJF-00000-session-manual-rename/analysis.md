# 手动页签改名同步会话

## 诉求原文
- 「人为右键改标签名称，同步的把当前的会话名称改成修改后的标签名称」
- 「直接在master改」
- 「自动修改会话名称就改一次，但是手动可以多次改」

## 诉求↔理解对照
| 原话 | 理解 | 状态 |
|---|---|---|
| 人为右键改标签名称，同步的把当前的会话名称改成修改后的标签名称 | Rename tab 保存时同步该终端绑定的会话，页签与岛显示相同名称 | ✓ |
| 直接在master改 | 本轮授权 master 修改，不等于 push 授权 | ✓ |
| 自动修改会话名称就改一次，但是手动可以多次改 | 自动锁与手动覆盖接口分开；手动最后一次输入优先 | ✓ |

## AI 补充假设
- 手动名称持久化，重启后保留，不修改第三方 CLI 的原始对话文件。
- 无明确绑定会话 ID 时仅改页签，禁止按目录猜测会话。

## 技术栈与既有约定
Rust 2021 / CuteUI / 现有 serde 和 persistence，零新增依赖。单项目应用，不增加跨服务调用。codegraph 未初始化，源码只读定位。

## 参照物
- app/src/workspace/view.rs::finish_tab_rename：现有用户显式改名入口。
- app/src/ai/blocklist/history_model.rs::persist_conversation_state / UpdatedConversationMetadata：会话持久化与通知。
- app/src/ai/agent/conversation.rs::set_locked_title：自动锁。

## 可复用清单
会话 ID 绑定、locked_title 持久化字段、历史元数据刷新、CLI 扫描缓存、标题变更代数、错误 toast。
