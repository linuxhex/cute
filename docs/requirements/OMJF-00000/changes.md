# OMJF-00000 改动简述

- `app/src/pane_group/pane/agent_group_model.rs`：新增 `role_base_of` / `next_instance_name`；三处查找按 base 回落；补单测
- 文档：本目录 analysis/plan/changes
- 未改：spawn 入口、signals、提示词 SPAWN、git push

## 2026-11-04 彻底清除上游品牌残留（第二轮）

- proto：包名、枚举值、字段名全部改为 Cute 命名；`vendor/cute-proto-apis` 同步
- GraphQL：schema 与 cynic 绑定统一改为 Cute 名（`CuteAiPolicy`、`CuteDriveUpdate`、`isCutePack`、`ListCuteDevImages*`、`cuteTokenUsage` 等）
- 持久化：SQLite 列 `is_cute_pack`，迁移目录与 SQL 同步；`EditorChoice`/`SkillProvider` 枚举变体、`DismissedCuteAIWarmWelcome`、`InstalledByCute*` 等
- 环境变量/协议：`CUTE_*`、`X-Cute-*`、OSC/DCS hook 名、`CUTE.md` 规则文件
- 打包/脚本/资源：bundle 标识 `dev.cute.Cute-*`、`CuteDockTilePlugin`、`Cute-*` PowerShell 函数、`~/.cute/tmux`、CI/VS Code/flake 配置
- Objective-C：`CutePanel`/`CuteHotKey`/`CuteCustomMenuItemHandler`/`CuteServicesProvider`，通知回调符号与 Rust 对齐
- 外部主机：按「本地应用、无后端」统一指向 `localhost`；GitHub/组织标识改为 `cute-dev` 命名
- 最后 5 处适配：macOS 光标移动改用 `CGDisplayMoveCursorToPoint`；X11 该未使用功能改为返回 `NotSupported`；删除 core-graphics 中相关绑定；移除 tokenizer 词表两条英文词；删除可再生的 yarn.lock
- 验证：`cargo check --workspace` 通过；`cargo build --release --bin cute` 通过；启动冒烟测试进程存活

## 2026-11-04 P0 代码健康治理（4）写事务补全

- `upsert_workspace_language_server`：多步操作（先查 workspace_metadata，再查/改 workspace_language_server）补事务保证一致性
- `upsert_cloud_object`：跨两张表（object_metadata + object_permissions）的多步操作补事务保证一致性
- 验证：编译通过，应用启动正常，无新增错误日志

## 2026-11-04 P0 代码健康治理（3）终端块滚动保留 + 查询索引

- 索引：新增迁移 `2026-11-04-100000_add_session_restore_indexes`，为 `blocks(pane_leaf_uuid)`、`tabs(window_id)`、`pane_nodes(tab_id)` 建索引。实测 `EXPLAIN QUERY PLAN` 从 `SCAN` 变为 `SEARCH ... USING INDEX`；50 万行合成数据上单次查询 19ms → 1ms
- 滚动保留：启动时（迁移之后、writer 线程启动之前）删除 `completed_ts` 早于 30 天的终端块，`freelist_count` 超过 2048 页时执行一次 `VACUUM` 回收磁盘。`completed_ts` 为空的块不参与清理，避免误删当前会话
- 实测：真实库 84MB（743 块，99% 为 30 天前数据）→ 删除 669 块后 VACUUM，库文件 1.6MB，剩余 74 块；启动日志 `Pruned stale terminal blocks` / `Reclaimed SQLite disk space` 正常输出，会话恢复不受影响

## 2026-11-04 P0 代码健康治理（1）会话读取加事务

- `app/src/persistence/sqlite.rs`：`read_sqlite_data` 用单个 `conn.transaction` 包住整段快照读取（原逻辑抽为 `read_sqlite_data_inner`）。此前跨 windows/tabs/pane_nodes/pane_leaves/panels 的多表查询之间无一致性保证，中途失败会留下"半截"恢复数据并当作有效状态使用；现在要么读到完整快照，要么整体回退
- 安全性确认：读取发生在 writer 线程启动前、全程复用同一连接（无嵌套连接）、SQLite deferred 事务纯读只取共享锁，不会死锁也不阻塞写
- 验证：`cargo check -p cute --lib` 通过

## 2026-11-04 修复旧数据库兼容与残留文件名

- 旧库兼容：Diesel 以迁移目录时间戳为版本，历史迁移改名后不会重跑，旧库中 `folders`/`windows` 仍保留旧品牌列名，导致查询缺列报错。启动时在跑增量迁移前按列名模式做幂等改名（`align_renamed_columns`），新库自动跳过，历史数据原样保留
- 文件名/目录名：删除与 `cute-ui-guidelines`、`test-cute-ui` 内容完全相同的旧品牌副本目录；`crates/cuteui_core/src/elements/flex` 下的旧品牌布局调试文档重命名为 `CUTE.md`

## 2026-11-04 N 入口（知识库对话）

- `app/src/workspace/header_toolbar_item.rs`：新增枚举变体 `AgentNote`（标签 "Notes"，图标 `Icon::Notebook`）；`DEFAULT_RIGHT` 改为 `[AgentGroup, AgentNote, CodeReview]`，N 位于 T 右侧；`is_supported` 要求 AI 启用；`is_panel` 为 false；`all_items` 补入
- `app/src/workspace/util.rs`：`WorkspaceMouseStates` 增加 `agent_note_button`
- `app/src/workspace/action.rs`：新增 `WorkspaceAction::ToggleAgentNote`；`should_save_app_state_on_action` 补入
- `app/src/workspace/view.rs`：新增 `render_agent_note_button`（镜像 T 按钮，字母 "N"，tooltip "Notes / knowledge base"）；`render_header_toolbar_button` / `render_config_panel` 补分支；`handle_action` 中 `ToggleAgentNote` 复用 `add_terminal_tab_with_new_agent_view` 打开知识库对话
- 知识库地基（不在仓库内）：`~/Documents/Notes/`（含 `.obsidian/`、`认知/`、`待办/`、`inbox.md`）；`~/.cute-oss/.mcp.json` 注册 `obsidian-mcp@2`（`npx -y obsidian-mcp@2 serve --vault notes=/Users/caomunian/Documents/Notes`）
- 页签 hover 显示窗口 agent 会话名：`app/src/tab.rs` 新增 `get_window_agent_conversation_title`，`get_tooltip_message` 优先返回窗口级专注会话标题
- 待办：N 每次点击新建一个 agent 会话 Tab（尚未做「同一会话持久化」，后续迭代补）
