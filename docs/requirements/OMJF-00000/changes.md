# OMJF-00000 改动简述

- `app/src/pane_group/pane/agent_group_model.rs`：新增 `role_base_of` / `next_instance_name`；三处查找按 base 回落；补单测
- 文档：本目录 analysis/plan/changes
- 未改：spawn 入口、signals、提示词 SPAWN、git push

## 2026-11-04 彻底清除 Warp 残留（第二轮）

- proto：`package warp.multi_agent.v1` → `cute.multi_agent.v1`；枚举 `WARP_DRIVE_*`/`WARP_DOCUMENTATION` → `CUTE_*`；字段 `warp_token_usage*`、`warp_drive_context_enabled`、`warp_documentation_search`、`allow_use_of_warp_credits` → `cute_*`；vendored `vendor/cute-proto-apis` 同步
- GraphQL：schema 与 Rust 绑定统一改为 Cute 名（`CuteAiPolicy`、`CuteDriveUpdate`、`isCutePack`、`ListCuteDevImages*`、`cuteTokenUsage` 等）
- 持久化：SQLite 列 `is_warp_pack` → `is_cute_pack`，迁移目录与 SQL 同步；`EditorChoice`/`SkillProvider` 枚举变体、`DismissedCuteAIWarmWelcome`、`InstalledByCute*` 等
- 环境变量/协议：`WARP_*` → `CUTE_*`、`X-Warp-*` → `X-Cute-*`、OSC/DCS hook 名、`WARP.md` 规则文件名 → `CUTE.md`
- 打包/脚本/资源：bundle 标识 `dev.cute.Cute-*`、`CuteDockTilePlugin`、`Warp-*` PowerShell 函数、`~/.warp/tmux` → `~/.cute/tmux`、CI/VS Code/flake 配置
- Objective-C：`WarpPanel`/`WarpHotKey`/`WarpCustomMenuItemHandler`/`WarpServicesProvider` → `Cute*`，通知回调符号与 Rust 对齐
- 保留：外部 URL（docs.warp.dev、github.com/warpdotdev、warp.dev 下载页等）与第三方 vendored 上游标识，避免死链/破坏第三方 API；`app.warp.dev` 主机未改（后端未迁移，需用户明确新域名）
- 验证：`cargo check --workspace` 通过；`cargo build --release --bin cute` 通过；启动冒烟测试进程存活
