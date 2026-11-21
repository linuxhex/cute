# panel 能力融合 — 执行与验证记录

分支 `feature/20261120_panel_capabilities_merge`｜worktree `.claude/worktrees/panel-capabilities`｜基点 master `20e6219fe`
执行方式：cwork-do 闭环（用户 2026-11-21「用 cwork-do 完成，给你最大授权」）＋ cwork-rust 口径。

## 改判记录（授权下由 agent 定稿）

- **D1 无 @ 路由与接力深度**：采用 panel 语义——无 @ 时「最近活跃成员 → 第一个成员」兜底、接力 **1 跳封顶**。
  这**覆盖**用户 2026-11-08/09 拍过的「无 @ = 广播全体各跑一轮 + `A2A_DEPTH_LIMIT=3` 到顶公示停止」
  （见 `docs/agent_group_collaboration_design.md:44-74`）。
  依据：panel 侧该语义有实测记录且成员上限 10（人多时广播排队代价 7~13s/人）。
  落点：改判只集中在**单个路由函数**，回退是一处改动。
- **头像存储形态**：改为 sidecar PNG + 档内路径指针，不学 panel 把 base64 data URL 塞进 JSON。
  依据：档是明文文件，data URL 会同时带来膨胀与 diff 不可读（panel 自己给 data URL 设 400_000 字符上限就是还这笔债）。
- **长度计数**：按 Unicode char 计，不照 JS 的 UTF-16 code unit；边界以本仓常量为准，两处不等价已在 `contract.rs` 头注释写明。
- **不建 Thread 实体**：panel 实测 `threadId == group.id`（`collab/store.ts:361`）。

## U0 契约层 + 落盘层（已完成，已过闸）

**新增**：`crates/cute_agent_group/`（扁平模型新写，非从历史恢复）

| 文件 | 行数 | 内容 |
|---|---|---|
| `src/lib.rs` | 47 | 三代口径与死规矩（协调者一代已推翻 / 扁平一代为准绳 / panel 为契约来源） |
| `src/contract.rs` | 710 | 上限与色板单一来源、`identity_key`、`Role`/`Group`/`Seat`/`SeatBoard`/`Task`/`TaskBoard`、构造校验、头像字节校验 |
| `src/storage.rs` | 381 | `ArchiveRoot`（越界落点代码级拒）、`Load{NotFound,Loaded,Corrupt}`、坏档备份+隔离拒写、原子写、按路径写所有权仲裁 |
| `src/error.rs` | 58 | 面向用户的中文 `Display` 错误 |
| `src/bin/caps_check.rs` | 597 | 构造校验工具（**不是 `cargo test`**，不参与单测口径） |

**改动**：根 `Cargo.lock` +10（新增 workspace 成员）。**零新增第三方依赖**，全部用 workspace 既有 serde / serde_json / thiserror / uuid。

**闸口证据（2026-11-21，退出码均直读，未接管道）**

```
cargo build  -p cute_agent_group --all-targets            EXIT=0
cargo clippy -p cute_agent_group --all-targets -D warnings EXIT=0
cargo fmt    -p cute_agent_group -- --check                EXIT=0
caps_check                                                   46 PASS / 0 FAIL  EXIT=0
```

caps_check 实际跑到的不变量（择要）：色板名单+顺序锁定、越界下标回落、同一身份稳定落色且 32 个身份间确有 ≥8 处色差；角色 80/81 字与人设 8000/8001 字边界拒且拒因为可展示中文；改名不换主键（角色与群各自）；成员第 11 拒 / 重复加返回 `Already` 不新增 / 移除非成员报错；**「a b」与「a_b」为两个独立档条目**（sanitize 碰撞类在结构上不存在）；座位第 13 拒 / 同 `(agent,role)` 不重复占位 / 换角色 id 不变 / 删角色只降级不丢椅子；依赖边一条写两面 + 删任务清悬空边 + 自环与未知拒；`open_blockers` 只数未完成的、`status` 不从依赖边反推；落盘三态与坏档 `.corrupt-<ts>` 备份 + 隔离拒写 + 显式确认后解禁；空档与非法空 id 均判坏档；落点含 `.claude` 被拒；档名含 `..` 被拒；同进程第二个实例开同档被拒、释放后可再开；头像非 PNG / 超体积被拒、合法写成 sidecar。

**未覆盖（须后续单元实测，caps_check 自己会打印这一句）**：视觉验收、真实会话端到端、跨进程锁、并发写、PNG 解码与 128px 方图校验。

## 基线（U0 之后、U1 之前）

```
cargo build -p cute   EXIT=0   Finished dev profile in 4m 57s   产物 target/debug/cute
既有 warning 计数：64（作为基线，后续单元不得新增）
```

## 顺序修正（重要）

原 U1「头像渲染」**已拆到 U2 之后（记 U2b）**。原因：头像内容是 `Role.avatar`，而**当下没有任何生产者能造出 Role 记录**（角色管理界面属 U2）。按 R-1/R-2「字段写不出生产者就不许出现在 UI 上」，先做头像渲染等于自造第二条「恒不命中的分支」——panel 侧厂商 `iconUrl` 恒 null 就是同一形状的债。**锚点未降低**，只是交付顺序变了，条目 ③ 仍在 U2b 完成后才算过。

## U1a 身份取数去重（已完成，app 层）

测绘结论（两份，均带行号）：「该用哪个身份」早有单点（`ui_components/agent_icon.rs:36` 三处都调、`terminal/cli_agent.rs:239` `CLIAgent::icon()`）；**「身份怎么渲染成图元」是三处各写一份**，且存在两处重复素材表与两份相同的 variant→glyph match。

改动（只动 `app/src/ui_components/icon_with_status.rs`）：

1. 新增 `brand_glyph()` 单点，`identity_glyph`（岛用）与 `render_identity_icon_neutral`（横排 Working 用）改为共用——原来两份 match 逐字重复，漂移后果是「同一个 agent 在不同面板上是不同的脸」。行为**不变**（回落策略仍由各自入口决定）。
2. `render_full_color_cli_agent_icon` 不再自己写 `"bundled/svg/claude.svg"` 等三份文件名，改走 `agent.icon()` → `From<Icon> for &'static str`（`cute_core/src/ui/icons.rs:338`）。素材表从此只有一份。
3. 删掉该函数里的 `unreachable!()`，并在调用处补 `agent.icon().is_some()` 条件：两表一旦漂移，旧代码是 **panic 面**，现在退回单色圆底分支。

闸口：`cargo check -p cute` EXIT=0、`rustfmt --check` 该文件 EXIT=0、`cargo build -p cute` 见下条（后台）。

测绘同时纠正了三处我原先的认知错误：`CLIAgent` 枚举在 `app/src/terminal/cli_agent.rs:144-162`（不在 `cli_agent_sessions/mod.rs`）；`resolve_tab_status` **只有横排调**（竖排走 `conversation_status_for_terminal_view`、岛走 `resolve_island_status`）；`AvatarContent::Image` 走 reqwest，**吃不了本地路径**，头像必须用 `AssetSource::LocalFile`。

## 待用户裁定（不自签、不擅改）

- **竖排页签的染色不一致**：横排与岛已合规（logo 不随状态染色），竖排传 `dim_when_idle=true` 是「空闲去色、活动态回到品牌色圆底」（`icon_with_status.rs:236-238`），即用染色表达状态。这是你此前验收过的既有视觉，**我不动**，要不要统一成单色请你定。
- **接力默认只提议不自动**：证据是 `local_harness_launch.rs:125` 与 `harness/claude_code.rs:201` 都硬编码 `--dangerously-skip-permissions`（前者注释写明「child pane 在屏外起，故意跳过审批」）。若接力自动 spawn，等于**每次交接都无人值守开一个免审批 agent 进程**。定稿为默认「待确认交接」，要自动需显式开关且默认关。
- **codex 的 persona 注入不走文件**：`codex.rs:547-566` 写的是机器级 `~/.codex/AGENTS.override.md`，其自身注释承认只因云端 agent 才这么做，本地跑会盖掉用户已有文件 → 降级为正文前置并在 UI 标明注入方式。

## 单元进度

- [x] U0 契约层 + 落盘层 —— 过闸
- [x] U1a 身份取数去重（行为不变）—— `cargo build -p cute` EXIT=0、46.58s、warning 64 与基线一致
- [x] U2a 角色定义文件载体（`crates/cute_agent_group/src/roles_file.rs`）—— clippy/fmt/caps_check 全过，**62 项 0 失败**（46 → 62）
- [x] U2b 注入消费端（CLI 通路 `--role` + `driver.rs` chokepoint）—— caps_check **72 项 0 失败**，`cargo build -p cute` EXIT=0、warning 64 与基线一致
- [ ] U2c 面板 local child 复用同一注入单点（收敛两条路径的命令构造）+ UI notice

## U2b 注入通路（已完成）

**语义与映射分两处，各自只有一份**：

- 拼装语义（纯函数、可被构造校验真跑到）→ `crates/cute_agent_group/src/persona.rs`：`PersonaChannel{SystemPrompt,Preamble,Unsupported}`、`persona_body()`、`apply()`、`Persona::notice()`。
- harness 映射表（`Harness` 是 app/cli 概念，crate 不依赖它）→ `app/src/ai/agent_group/persona.rs` 的 `channel_for()`：
  claude / openbot → 真 system prompt（openbot 复用 `ClaudeHarness` 分发，`driver/harness/mod.rs:246-247`）；
  codex / qoder / cursor → 正文前置；`Unknown` → 报错退出。

**接线**：`cute_cli::RunAgentArgs` 加 `--role <ROLE>` → `agent_sdk/mod.rs` 在构造 `AgentDriverOptions` 前 `resolve()`（失败即终止并报可见原因）→ `driver.rs` 的 `AgentDriverOptions.persona` / `AgentDriver.persona` → `prepare_harness` 里那个原本恒为 `None` 的 `system_prompt` 槽（原 `:1216`），走 `apply()` 出 `(prompt, system_prompt)`，claude 侧既有 `--append-system-prompt-file` 通道直接吃到。

**没有新增 FeatureFlag**（记录理由）：`--role` 不自带生效面——不传就零行为差异，且必须有角色文件才有意义，本身就是 opt-in；再加一层默认关闭的 flag 会让这条通路在本轮无法实测，且留下一次 promote/cleanup 的债。要出门禁时在 U4 一并加。

**顺手删掉一个死字段**：`RoleLookup::NotFound.requested`（编译告警 `field is never read` 抓出来的——调用方本来就握着请求名，多一份就是没人读的死码）。

**已知缺口（不算过）**：
1. 注入说明现在只进 `log::info!`，UI notice 通道随 U2c（面板路径）补。
2. 面板 local child（`local_harness_launch.rs:118-140`）还没消费这张表——它自己拼命令串，是漂移根因，U2c 收敛。
3. **端到端真跑还没做**：`cute agent run --role X` 会起真 agent CLI、烧真实额度、产生真实写操作，这一步停下问用户；没有它，条目 ④ 只能算「双证据里实测那一半缺真跑」。
- [ ] U2b 自定义头像渲染（页签 / 竖排 / 岛三处，需 `AssetSource::LocalFile`；岛要同步 `leading_width` 三级宽度预算，否则裁标题）
- [ ] U3 座位 `(agent, role)` 与身份真源归一
- [ ] U4 群（成员 + @ 定向 + 共享上下文头落文件）
- [ ] U5 `[[HANDOFF]]` 接力（标记剥离不入正文、同群校验、1 跳封顶、回开延后）
- [ ] U6 任务板（派工 / 双向依赖 / 整表重读 / 未读真数据）

## 待用户点验清单（不自签 ✓）

（随单元累积，最终在收敛报告里一次性列出：岛与页签的配色观感、头像是否变好看、群列表重排是否闪烁等。）
