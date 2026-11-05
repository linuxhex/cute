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

## 2026-11-05 会话标题 AI 总结+锁定 & 终端/群组性能收尾

- 会话标题锁定（关页签时总结、重开不改）：
  - `crates/persistence/src/model.rs`：`AgentConversationData` 新增 `locked_title: Option<String>`（serde default/skip，旧存档 None）
  - `app/src/ai/agent/conversation.rs`：`AIConversation` 加 `locked_title` 字段；`new()`/`new_restored()` 初始化并从 `conversation_data` 恢复；`title()` 优先返回 `locked_title`，锁定后不再派生；新增 `set_locked_title`（≤12 字、已有不覆盖、空不写）与 `has_locked_title`；`write_updated_conversation_state` 持久化 `locked_title`
  - `app/src/ai/blocklist/history_model.rs`：`mark_conversations_historical_for_terminal_view` 改签名带 `ctx`，归档时对未锁定会话后台 `claude -p` 总结 ≤12 字标题 → `set_locked_title` + 落盘 + 同步 `AIConversationMetadata.title`；失败 fail-open 不阻塞关闭；新增 `summarize_conversation_title_via_claude`
  - 所有 `AgentConversationData` 构造点（fork/load/convert/测试）补 `locked_title`（fork/load 为 None，不继承源标题）
  - 调用方更新：`pane_group/mod.rs`、`undo_close/stack.rs` 传入 `ctx`
- 终端自身性能：
  - `app/src/terminal/view.rs`：`fetch_command_corrections` 原是无 `self` 异步函数却引用 `self.current_repo_path`（编译错误 E0424）；改为显式参数 `repo_path: Option<PathBuf>`，调用点从 terminal view 取 `current_repo_path.to_local_path().canonicalize()` 传入。非 git 目录（`current_repo_path` 为 None）直接跳过分支探测，省一次 pty git 调用 + 去噪
- 群组响应速度（prompt 体积）：
  - `app/src/pane_group/pane/agent_group_model.rs`：`build_agent_prompt_with_history` 的 `role_duty` 大幅精简——pm 从 ~1184 字压到 ~200 字，worker 协作规范从 4 条编号列表压成一句；角色核心约束保留（pm 不跑命令/不调工具、worker 不甩锅），删冗余例句与重复原则。单回合 prompt 体积降约 60%
- 验证：`cargo check -p cute --lib` 通过（0 error）；`cargo test -p persistence` 16 全过；`cargo test -p cute_agent_group` 14 全过；app test target 23 个编译错误均为既有（mockall/ctor 未链接、ShareSessionModal、PathBuf、HostId 等），stash 对比 HEAD 同数，本次未引入新错误
- 不在本次范围：群组路由正确性（无新缺陷证据，本轮不改）

## 2026-11-05 补完：bootstrap 误报 + 群组 ack 核对

- bootstrap 3s 误报（窗口 occluded 时的假 toast）：
  - `app/src/terminal/view.rs`：`on_bootstrap_failed_timer_complete` 触发 toast 前，若窗口非 focused/active（`is_focused_and_active == false`，即被遮挡/后台），不弹 toast，仅记 debug 日志；`Event::SlowBootstrap` 仍发。后台窗口回到前台时若仍未 bootstrap 由后续逻辑提示，不再在后台误报
- 群组 ack（响应速度一环）：核对确认已有机制满足——`open_task_for` → `dispatch_chat_task` 同步把 worker 置 `Working` + push 派工消息入群 → view emit 刷新；CLI 真正开始输出前用户已看到成员变 Working 与派工消息。无需新增代码
- GitDiffStats/K8s 每帧探测：核对后确认非每帧——`GitDiffStats`/`ShellGitBranch` 为 30s 周期（`GIT_REFRESH_CONFIG`），K8s 为 `OnDemandOnly`；失败有 `suppress_on_failure` + `last_failure_fingerprint` 兜底（同 cwd 不重跑）；K8s 已声明 `kubectl` required executable，capability 拦截。本轮不动

## 2026-11-05 云效预计工时脚本重写 + cwork-note 迁出 cute

- **技能源码迁出 cute**：删除 `resources/bundled/skills/cwork-note/`（原本就未纳入 git，`??` 未跟踪）。cwork-note 的源码统一放在 `~/Study/cwork/skills/note/`，由 `node bin/cwork.js --sync-global` 分发到 `~/.claude/skills/cwork-note`。Cute 只负责「启动时自动跑」——`open_cwork_note_tab_inner` 仍执行 `$HOME/.claude/skills/cwork-note/scripts/brief.sh`，不再内置技能文件
- **口径改为「预计工时」**（用户明确：云效页面 莲子 11-05 预计 8h、登记 0h）：
  - 旧脚本用的是 `export_insight_work_time`（登记工时）并反查 `recorder_id`，与用户要的口径不符
  - 新链路：`export_insight_expected_work_time`（服务端按排期日过滤，`max_results=200` 单页拉全；该接口 `next_token` 不真正翻页，重复返回首页，故不翻页）→ 用 `list_workitems` + `conditions`（`identifier CONTAINS` 的 OR 分组）批量反查每个 workitem 的 `assigned_to` 与 `subject` → 过滤 `assigned_to == accountId` → 汇总 `value/60`
  - 为何不用 `recorder_id`：预计记录的 recorder 是 24 位 hex，与成员 `accountId`（16 位）不互通，无法直接映射；改走 workitem 归属
  - 为何分块并发：单次 conditions 分组过多会 400 / 触发 `Throttling.User`；改为每 15 个 id 一组、并发 3、失败指数退避重试 4 次
  - 性能：约 2.4s（含 SDK 导入与成员解析），实测 3 天全部通过
  - 验证：莲子 2026-11-05 = 3 条 / 8.00h / 满8h（运维监控 agent 2h + 卡一车 4h + ES 索引下线 2h，与云效页面一致）；2026-11-04 = 8.00h；2026-11-03 = 10.00h
- `app/src/workspace/view.rs`：简报 prompt 措辞「执行内置技能」→「执行技能」，「今日工时」→「今日预计工时」
- `~/Study/cwork/skills/note/SKILL.md`：description 与下班检查小节同步为「预计工时」


