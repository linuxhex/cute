# panel 能力融合进 cute — 实施方案（v1，待批）

分支 `feature/20261120_panel_capabilities_merge`｜worktree `.claude/worktrees/panel-capabilities`｜基点 master `20e6219fe`
来源工程 `/Users/caomunian/Study/panel`（TS/Electron，fork cc-haha 0.7.8）

## 0. 验收铁律（全程沿用，不许松动）

- R-1 **生产者存在性证明**：UI 上任何字段，先证明它有真生产者。历史上最贵的一次错误就是派生字段零生产者 → 恒显错值、单测全绿。
- R-2 字段写不出生产者就不许出现在 UI 上。R-3 静默失败零容忍（降级必须可见）。
- R-4 不可逆操作有闸（解析失败禁覆盖 + 备份）。R-5 编译≠可用：mac 走自研 AppKit+wgpu 路径，裸 `cargo check -p cuteui` 会假通过。
- 三条产品纪律（panel 门禁里有、Rust 侧没有，改为人工清单）：**不冒充别人品牌**、**未读必须真数据**、**无能力就不画控件**。
- 构建/门禁判定一律 `echo "EXIT=$?"` 直读原码，**禁止 `cmd | tail`**（曾因管道尾命令误报构建成功）。
- 单元测试一律不管（全局硬约束）：不写/不跑/不改/不适配 `cargo test`；等价性只认行为对拍与端到端实测。
- 新增 crate 依赖先问；只能 crates.io 或 `vendor/`（零 git 源）。

## 1. 范围

**做**：图标/身份色（品牌 logo + 八色变体；**自定义图片头像已按 panel 上游 2026-11-21 结论砍掉，用户 2026-11-22 拍板**）、角色 persona（一等实体）、座位 `(agentId, roleId)`、工作群（成员 + @ 定向 + 接力转发）、任务板（assignee / status / blocks / blockedBy）。
**不做**：notch 灵动岛新形态（岛所有权已归 cute 现有实现）、Telegram 群（`app/src/bot/` + `openbot` feature 门，保持原样）、computer-use / 移动端 / H5 / 语音、旧 coordinator+SPAWN/DESPAWN+角色副本模型、panel 的 UI 复刻（参考项目只移植功能逻辑，不抄 UI）。

## 2. 规格准绳（三代口径，读错代就返工）

| 代 | 文档 | 处置 |
|---|---|---|
| 协调者权威（11-02） | `docs/adr/20261102-agent-group-collab-protocol.md`、`docs/agent-team/REFACTOR_DESIGN*.md`、`docs/agent-team/roles/*` 七张固定角色卡 | **已推翻**，只当历史，禁止当规格 |
| 扁平落地（11-08~13） | `docs/agent_group_collaboration_design.md`、`OMJF-00000-openbot-mainpage/plan.md`(v4) + `state-audit.md` + `changes.md` | **准绳**，其中路由口径本分支改判（见 D1） |
| panel（11-14~20） | `panel/electron/ipc/contract.ts`、`main/collab/store.ts`、`main/runtime.ts`、`20261118_openbot-ui-reskin/changes.md` | **契约来源** |

被删代码（`git show 9be6cf455^`，−20411 行）只取三样思路，不搬源码：**品牌 logo 映射**（`agent_icons.rs`）、**多 CLI 参数构造**（`cli_backend.rs`）、**落盘三态防御**（`storage/mod.rs`：`NotFound/Loaded/Corrupt` + `.corrupt-<ts>` 备份 + 按路径仲裁写所有权）。理由除质量外还有许可：panel 源自 cc-haha 的 Community Source License（非 OSI），整段搬有分发义务；语义重写不触发。

## 3. 数据契约（Rust 侧单一来源，禁止两侧写字面量）

- `Role`：`id`(永不换) / `name`≤80 / `description`≤200（**给人看**）/ `persona`≤8000（**给模型看**）/ `model: Option` / `color`（八色身份色，与 panel `ROLE_COLORS` 同顺序） / `builtin`（只说明来源，不代表只读）。**无 `avatar` 字段、不带权限字段**——panel 上游已删自定义图片头像；权限在会话 intent 层，别造"带权限档的角色"。
- `Seat`：主键 `(agent_id, role_id)`，去重键 `agent_id::role_id`，自带实例后缀 id；删角色只让座位降级为裸座，不丢整排座位。上限 12。
- `Group`：`id` 不可变（改名只动 `display_name`）/ `cwd` / `members[{agent_id, added_at}]` 上限 10。**无头像字段**（跟 panel 纯色变体结论一致）。**不建独立 Thread 实体**（panel 实测 `threadId == group.id`，建了就是第二份真相）。
- `Task`：`group_id` 可空 / `title` / `assignee` / `status{pending,in_progress,completed,blocked}` / `blocks` / `blockedBy`（双向边，**变更后整表重读**，增量替换必漏另一条）。
- 色板名单只有一份；身份色给 logo，**状态仍走形状 + 单色，logo 不随状态染色**（用户已拍）。
- 主键即文件名要防 sanitize 碰撞（`a b` / `a_b` / `a.b` 会共用一个档）；群/角色/任务一律**按 id 落盘、按路径仲裁**。
- 落点不得在 agent 配置目录内；写前脱敏；目录 0700 / 文件 0600。
- 内存时间线**从第一行就设截断上限**（当年卡死根因：只 push 不清 + 无局部重绘 + 每视图 notify 粒度）。
- 归属判定只在主进程/模型层：`realpath(cwd)` + 成员含该 agent，界面传来的 groupId 不作判据。
- 群/角色的 notice 必须在会话登记（`pool.open` 等价点）**之前** push，之后再追加进不了视图。

## 4. 单元与闸（一次一个，gate 过才进下一个）

| 单元 | 内容 | gate 判据 |
|---|---|---|
| U0 | 契约层：类型 + 上限 + 落盘三态 + 单测外的构造校验 | `cargo build -p cute` + 构造校验直读退出码 + R-1 逐字段过 |
| U1 | 品牌 logo 表 + 八色身份色 + 首字母回落，落在页签/岛/侧栏；**自定义图片头像不做**（panel 上游已删） | 真机视觉点验；无能力不画控件 |
| U2 | 角色 persona 注入（仅 `hosted` 会话）+ 不可注入时可见提示 | 端到端实测一条真实会话 |
| U3 | 座位层 `(agent, role)` + 与页签/岛的身份真源归一 | 端到端 + 身份不漂移 |
| U4 | 群：成员管理 + @ 定向 + 共享上下文头（落文件，**不做 prompt 拼接假共享**） | 端到端 + 越界拦截 |
| U5 | 接力转发 `[[HANDOFF member=…]]`：标记剥离不入转录、同群成员校验、1 跳封顶、回开延后（禁重入事件派发） | 真实活测（非确定性，需连发多条） |
| U6 | 任务板：派工 / 阻塞可视化 | 端到端 |

工作台 N 入口（`OMJF-00000/n-entry-design.md`）不在本方案内：它的 phase 停在 analysis、4 个开放问题未决，属另开需求。

## 5. 接入点

`app/src/terminal/cli_agent_sessions/{mod.rs,plugin_manager/*}`、`app/src/ai/agent_status.rs`（`AgentCapability{hosted,rich_status,has_handler,command_detected}`）、`app/src/ai/session_island.rs`、`app/src/tab.rs`、`app/src/ui_components/{avatar.rs,icon_with_status.rs,agent_icon.rs}`、`crates/cute_core/src/ui/icons.rs`、`crates/persistence`（残留表 `agent_group_panes` 可复用但要换 id 主键）、新 crate `cute_agent_group`（**扁平版，非旧协调者版**）。

## 6. 风险

1. 转发是否发生取决于 agent 是否吐 `[[HANDOFF]]`，**天生非确定性**，验收只能活测多次。
2. 非托管附着会话（用户手敲 CLI）不可注入 → 群能力对这部分用户是**降级可见**，不是全员可用。
3. 图片头像单元已砍（上游废弃），不存在「头像进终端 cell」的需求；身份色/品牌 logo 仍只落页签/岛/侧栏。
4. 旧信号词族与 `[[HANDOFF]]` 两套标记，新实现只认后者；半角/全角归一化**绝不引入**（旧一代为此专门写过冻结条）。
5. 下线残留债：`.github/workflows/ci.yml:437-439` 仍 `cargo test -p cute_agent_group`（静态推断必失败，未实跑 CI 验证）、`demo_agent_group.sh:12,13,37` 同问题。U0 之后单独一个 commit 清掉，避免 CI 一直红、分不清是谁引入的。
6. panel 是别的会话正在写的活仓库（HEAD 在动），引用其行号前需回查。

## 7. 待拍板

- **D1（必须你认）**：无 @ 路由 —— 本方案默认改成 panel 新结论「最近活跃成员 → 第一个成员兜底」+ 接力 **1 跳封顶**。这会**推翻你 11-08/09 亲自拍的「无 @ = 广播全体 + 深度 3 公示停止」**。不认就走混合（广播 + 1 跳封顶）。
- **D2（已定）**：座位只是 UI 偏好层（钉住/多实例），**身份真源仍在会话的 `roleId`**，页签与岛继续从会话取身份，避免两处真相。

## 8. U2 注入能力矩阵（测绘后定稿，2026-11-21）

cute 有**两条起会话路径**，argv 各写各的，这是漂移的根因：
- AgentDriver 路径：`app/src/ai/agent_sdk/driver.rs:1216` 本地跑时 `system_prompt` 恒为 `None`，只有服务端 `resolve_prompt` 会返回它（`server/server_api/harness_support.rs:62-70`）。
- 面板 local child 路径：`app/src/pane_group/pane/local_harness_launch.rs:118-140` **根本不走** `prepare_harness`，命令串独立拼装。

persona 注入按 harness 分档，**语义单点在新增的 `persona_injection()`**，两条路径各自消费，不在两处各写一份规则：

| harness | 能力 | 做法 |
|---|---|---|
| claude | 真 system prompt | `--append-system-prompt-file`（`harness/claude_code.rs:202-204`，tmpfile 机制现成 `:296-298`） |
| codex | 只能写机器级文件 | **拒绝**写 `~/.codex/AGENTS.override.md`（`codex.rs:547-566`，其注释自陈只因云端 agent 才这么做，本地会盖掉用户已有文件）→ 降级为正文前置 |
| qoder / cursor | 参数被丢弃 | `opencode.rs:53` / `cursor.rs:52` 收下划线丢参 → 降级为正文前置 |
| gemini / opencode / trae / amp / droid | **无 Harness 变体** | 只有 `CLIAgent` 监听，没有可注入的启动路径 → 不注入，UI 显示「不可注入」 |

降级为正文前置是 cute 已有先例（`local_harness_launch.rs:112-117` 与 `driver.rs:405-418` 都是拼 user prompt），但**必须在 UI 上标「以正文前置方式注入」**，不能冒充 system prompt——「无能力就不画控件 / 静默失败零容忍」。

## 9. U2 实现路线（测绘后定稿，改为 CLI 通路优先）

**为什么不是先做 GUI**：面板侧绑角色要同时动会话记录字段、启动请求、角色选择控件、面板动作、持久化迁移，每步都撞未验收 UI；而 CLI 侧已有一个唯一 chokepoint，参数链现成。先让角色有真生产者与真消费者，避免「没有消费者的管道」。

### 注入 chokepoint

`app/src/ai/agent_sdk/driver.rs:1216` —— `AgentRunPrompt::Local(text) => (Cow::Borrowed(text), None, None, None)` 的第二个 `None` 换成 persona。改这一处，`:1282-1295` 会自动喂给 `ThirdPartyHarness::build_runner`（trait `driver/harness/mod.rs:186-207`，`system_prompt: Option<&str>` 在 `:193`）。

### 分 harness 落地

| harness | 结论 | 证据 |
|---|---|---|
| claude | 全通，无需新参数链 | `driver/harness/claude_code.rs:202-204` 拼 `--append-system-prompt-file`，tmpfile 机制 `:296-298` |
| codex | **不写机器级文件**，降级正文前置并标注 | `driver/harness/codex.rs:547-566` 写 `~/.codex/AGENTS.override.md`，其注释 `:552-554` 自陈只因云端 agent 才这么做；`:218` 命令行丢参 |
| qoder / cursor | 丢参 → 降级正文前置并标注 | `opencode.rs:53`、`cursor.rs:52` |
| gemini/opencode/trae/amp/droid | **没有 Harness 变体，不可注入**，UI 显示「不可注入」 | `crates/cute_cli/src/agent.rs:131-157` 只有 6 个变体；它们只在 `terminal/cli_agent.rs:144-162` 的 `CLIAgent` 里作为监听对象存在 |

正文前置是既有做法（`driver.rs:405-418`、`pane_group/pane/local_harness_launch.rs:112-117`），但必须**在 UI 与日志里写明注入方式**，不冒充 system prompt。

### 第二条路径（面板 local child）

`local_harness_launch.rs:118-140` **不走** `prepare_harness`，命令串自己拼了一遍——这是漂移根因。U2c 要把两条路径的命令构造收敛到一处（或让 local child 复用 `ThirdPartyHarness`），并同样消费 `persona_injection()` 单点结果。

### 角色定义的载体

`NamedAgents` flag 只声明未实现（`crates/cute_features/src/lib.rs:731`、`app/src/features.rs:308`），仓内**没有**现成的 agent 定义实体可复用。按 skills 的既有管线做文件式定义：`data_dir()/agent_group/roles/<name>.md` frontmatter（`name`/`description`/`persona`/`model`/`color`），解析后过 `cute_agent_group::contract::Role::create` 校验（不绕过契约自己拼结构）。
macOS 的 `paths::data_dir()`（`crates/cute_core/src/paths.rs:100-110`）**可能返回相对路径**（`:103-104` 有 TODO 自陈），喂给 `AssetSource::LocalFile` 前必须 canonicalize。

### U2 的验收证据怎么拿（诚实边界）

`cute agent run` 会**真的起 agent CLI、真的烧你的额度、真的干活**，所以我不自行执行。等价性证据改为构造校验：真走 `driver.rs` 的参数构造链，断言 ① 命令串里出现 `--append-system-prompt-file` ② 该 tmpfile 的内容逐字等于 persona 正文 ③ 不支持的 harness 走到「不注入 + 可见提示」分支。
即「真构造、真落盘、不真起进程」。真跑一次（需要你点头，因为会烧额度并产生真实写操作）才算条目 ④ 的端到端 ✓。


## 10. U5 接力安全闸（测绘后新增，必须先拍）

现成证据（我本人复核）：`local_harness_launch.rs:125` 与 `harness/claude_code.rs:201` **都硬编码 `--dangerously-skip-permissions`**，前者的注释写明「child pane 在屏外起，故意跳过权限提示，否则会卡在用户看不见的审批上」。

→ 如果接力自动 spawn，等价于**每次交接都无人值守地开一个免审批 agent 进程**，写操作不经确认就落地。这不能默认打开。定稿：

1. 接力默认**只提议不自动**：解析出 `[[HANDOFF member=…]]` 后不直接起会话，而是产出一条「待确认交接」，走页签/岛的既有「待确认」语义，由用户点确认后才起下一条会话。
2. 真要做无人值守自动接力，必须另加显式开关且**默认关闭**，UI 上写清它会跳过权限确认；关闭状态即上面第 1 条。
3. 技术上接力必须延后：cuteui 用「从 map 里 checkout 实体」代替借用检查，回调里就地起会话会命中 `panic!("Circular view update")`（`cuteui_core/src/core/app.rs:4328`）或 `Circular model update`（`:4310`）；`ctx.emit` 只入队 effects、`flush_effects`（`:3115-3154`）仍在同一同步循环内，**不构成异步边界**，只有 `ctx.spawn`（回调经 `:4048-4073 relay_task_output` 在全新主线程 turn 里跑）才是。现成范式：`terminal/view.rs:7734-7756`、`use_agent_footer/mod.rs:683-692`、`ai/agent_sdk/driver.rs:1509-1522`。

