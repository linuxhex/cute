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

## 2026-11-04 修复旧数据库兼容与残留文件名

- 旧库兼容：Diesel 以迁移目录时间戳为版本，历史迁移改名后不会重跑，旧库中 `folders`/`windows` 仍保留旧品牌列名，导致查询缺列报错。启动时在跑增量迁移前按列名模式做幂等改名（`align_renamed_columns`），新库自动跳过，历史数据原样保留
- 文件名/目录名：删除与 `cute-ui-guidelines`、`test-cute-ui` 内容完全相同的旧品牌副本目录；`crates/cuteui_core/src/elements/flex` 下的旧品牌布局调试文档重命名为 `CUTE.md`
