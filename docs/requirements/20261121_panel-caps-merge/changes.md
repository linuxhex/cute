# panel 能力融合 — 执行与验证记录

分支 `feature/20261120_panel_capabilities_merge`｜worktree `.claude/worktrees/panel-capabilities`｜基点 master `20e6219fe`
执行方式：cwork-do 闭环（用户 2026-11-21「用 cwork-do 完成，给你最大授权」）＋ cwork-rust 口径。

## 改判记录（授权下由 agent 定稿）

- **D1 无 @ 路由与接力深度**：采用 panel 语义——无 @ 时「最近活跃成员 → 第一个成员」兜底、接力 **1 跳封顶**。
  这**覆盖**用户 2026-11-08/09 拍过的「无 @ = 广播全体各跑一轮 + `A2A_DEPTH_LIMIT=3` 到顶公示停止」
  （见 `docs/agent_group_collaboration_design.md:44-74`）。
  依据：panel 侧该语义有实测记录且成员上限 10（人多时广播排队代价 7~13s/人）。
  落点：改判只集中在**单个路由函数**，回退是一处改动。
- ~~**头像存储形态**：sidecar PNG + 档内路径指针~~ **已作废（2026-11-22 用户拍板）**：panel 上游 `8306c78`/`6b7b814` 已把自定义图片头像整条删掉，改为纯颜色变体；本仓跟着砍掉 `Role.avatar`/`Group.avatar`/`avatar_filename`/`validate_avatar_bytes`/`write_avatar`/`BadAvatar`，身份一律走 `color` 八色单点。理由：不给上游已废弃、且本仓零生产者的字段造实现（R-1/R-2）。**应用图标保持 Cute 品牌资产，不照搬 panel 图标。**
  （原依据存档，供审计：档是明文文件，data URL 会同时带来膨胀与 diff 不可读，panel 自己给 data URL 设 400_000 字符上限就是在还这笔债；sidecar 是当时的替代方案，现已随上游一起废弃。）
- **长度计数**：按 Unicode char 计，不照 JS 的 UTF-16 code unit；边界以本仓常量为准，两处不等价已在 `contract.rs` 头注释写明。
- **不建 Thread 实体**：panel 实测 `threadId == group.id`（`collab/store.ts:361`）。

## U0 契约层 + 落盘层（已完成，已过闸）

**新增**：`crates/cute_agent_group/`（扁平模型新写，非从历史恢复）

| 文件 | 行数 | 内容 |
|---|---|---|
| `src/lib.rs` | 47 | 三代口径与死规矩（协调者一代已推翻 / 扁平一代为准绳 / panel 为契约来源） |
| `src/contract.rs` | 710→669 | 上限与色板单一来源、`identity_key`、`Role`/`Group`/`Seat`/`SeatBoard`/`Task`/`TaskBoard`、构造校验（头像字段/校验 2026-11-22 删除） |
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

caps_check 实际跑到的不变量（择要）：色板名单+顺序锁定、越界下标回落、同一身份稳定落色且 32 个身份间确有 ≥8 处色差；角色 80/81 字与人设 8000/8001 字边界拒且拒因为可展示中文；改名不换主键（角色与群各自）；成员第 11 拒 / 重复加返回 `Already` 不新增 / 移除非成员报错；**「a b」与「a_b」为两个独立档条目**（sanitize 碰撞类在结构上不存在）；座位第 13 拒 / 同 `(agent,role)` 不重复占位 / 换角色 id 不变 / 删角色只降级不丢椅子；依赖边一条写两面 + 删任务清悬空边 + 自环与未知拒；`open_blockers` 只数未完成的、`status` 不从依赖边反推；落盘三态与坏档 `.corrupt-<ts>` 备份 + 隔离拒写 + 显式确认后解禁；空档与非法空 id 均判坏档；落点含 `.claude` 被拒；档名含 `..` 被拒；同进程第二个实例开同档被拒、释放后可再开。（原头像相关项已随字段一起删除。）

**未覆盖（须后续单元实测，caps_check 自己会打印这一句）**：视觉验收、真实会话端到端、跨进程锁、并发写、PNG 解码与 128px 方图校验。

## 基线（U0 之后、U1 之前）

```
cargo build -p cute   EXIT=0   Finished dev profile in 4m 57s   产物 target/debug/cute
既有 warning 计数：64（作为基线，后续单元不得新增）
```

## 顺序修正（重要）

~~原 U1「头像渲染」拆到 U2 之后（记 U2b）~~ **已整格砍掉（2026-11-22）**：panel 上游把自定义图片头像删净后，这个「没有生产者」的问题不再靠延后解决，而是连字段一起移除（见「改判记录」）。条目 ③ 里与头像相关的部分随之作废；品牌 logo + 八色身份色仍由 U1a 的去重改动保住。

## U1a 身份取数去重（已完成，app 层）

测绘结论（两份，均带行号）：「该用哪个身份」早有单点（`ui_components/agent_icon.rs:36` 三处都调、`terminal/cli_agent.rs:239` `CLIAgent::icon()`）；**「身份怎么渲染成图元」是三处各写一份**，且存在两处重复素材表与两份相同的 variant→glyph match。

改动（只动 `app/src/ui_components/icon_with_status.rs`）：

1. 新增 `brand_glyph()` 单点，`identity_glyph`（岛用）与 `render_identity_icon_neutral`（横排 Working 用）改为共用——原来两份 match 逐字重复，漂移后果是「同一个 agent 在不同面板上是不同的脸」。行为**不变**（回落策略仍由各自入口决定）。
2. `render_full_color_cli_agent_icon` 不再自己写 `"bundled/svg/claude.svg"` 等三份文件名，改走 `agent.icon()` → `From<Icon> for &'static str`（`cute_core/src/ui/icons.rs:338`）。素材表从此只有一份。
3. 删掉该函数里的 `unreachable!()`，并在调用处补 `agent.icon().is_some()` 条件：两表一旦漂移，旧代码是 **panic 面**，现在退回单色圆底分支。

闸口：`cargo check -p cute` EXIT=0、`rustfmt --check` 该文件 EXIT=0、`cargo build -p cute` 见下条（后台）。

测绘同时纠正了三处认知错误：`CLIAgent` 枚举在 `app/src/terminal/cli_agent.rs:144-162`（不在 `cli_agent_sessions/mod.rs`）；`resolve_tab_status` **只有横排调**（竖排走 `conversation_status_for_terminal_view`、岛走 `resolve_island_status`）；~~`AvatarContent::Image` 只能用 `AssetSource::LocalFile`~~（图片头像单元已砍，这条不再适用）。

## 待用户裁定（不自签、不擅改）

- **竖排页签的染色不一致**：横排与岛已合规（logo 不随状态染色），竖排传 `dim_when_idle=true` 是「空闲去色、活动态回到品牌色圆底」（`icon_with_status.rs:236-238`），即用染色表达状态。这是你此前验收过的既有视觉，**我不动**，要不要统一成单色请你定。
- **接力默认只提议不自动**：证据是 `local_harness_launch.rs:125` 与 `harness/claude_code.rs:201` 都硬编码 `--dangerously-skip-permissions`（前者注释写明「child pane 在屏外起，故意跳过审批」）。若接力自动 spawn，等于**每次交接都无人值守开一个免审批 agent 进程**。定稿为默认「待确认交接」，要自动需显式开关且默认关。
- **codex 的 persona 注入不走文件**：`codex.rs:547-566` 写的是机器级 `~/.codex/AGENTS.override.md`，其自身注释承认只因云端 agent 才这么做，本地跑会盖掉用户已有文件 → 降级为正文前置并在 UI 标明注入方式。

## 单元进度

- [x] U0 契约层 + 落盘层 —— 过闸
- [x] U1a 身份取数去重（行为不变）—— `cargo build -p cute` EXIT=0、46.58s、warning 64 与基线一致
- [x] U2a 角色定义文件载体（`crates/cute_agent_group/src/roles_file.rs`）—— clippy/fmt/caps_check 全过，**62 项 0 失败**（46 → 62）
- [x] U2b 注入消费端（CLI 通路 `--role` + `driver.rs` chokepoint）—— caps_check 当时 72 项 0 失败；2026-11-22 砍掉图片头像后去重为 **69 项 0 失败**（实测 `EXIT=0`，空临时目录）。`cargo build -p cute` EXIT=0、warning 以同口径 master 11 vs 分支 11 比对无新增（原文「基线 64」是另一套计数，不可比）
- [x] U2c 注入语义单点复用 + UI notice（2026-11-22）——`local_harness_launch.rs` 改调**同一个** `persona::resolve`（内含全仓唯一 harness→通道表 + 角色查找/坏档报错），不再自己写一套；driver 侧和 local child 两侧的可注入说明都进终端 inline banner（`PersonaNoticeBanner`，rich-content 形态，插在命令下发前）。`caps_check` 70/0、`cargo build -p cute` EXIT=0、11 warning 无新增。**范围诚实说明**：本轮只收敛「结论/语义」，**argv 构造两条路径仍各自持有**——共用 `claude_command` 会牵出 tmpfile 生命周期、qoder/cursor 零转义、`--yolo` 进屏外 pane、Codex 机器级写四项中高风险，按批准方案留给独立单元。本地 Claude/OpenBot 没有 system prompt 槽，明确显示「暂不注入，请用主会话 --role」，不冒充已注入。

## U2c 注入说明（2026-11-22，收敛点 1）

- **语义单点**：`app/src/ai/agent_group/persona.rs::resolve` 是角色查找 + harness 通道判定 + 错误文案的唯一入口；两条启动路径都消费它。桌面起会话路径为 `StartAgentRequest.role_name`（当前没有 UI 生产者，默认 `None`，故不带角色时两条路径零行为差异）。
- **notice 落点**：`app/src/ai/blocklist/persona_notice_banner.rs` 的 `PersonaNoticeBanner` 走 `TerminalView::insert_persona_notice`（rich content），文案取 `Persona::notice()`；Claude/OpenBot 本地路径取 `Persona::local_child_limitation()`，明确「暂不注入」。
- **降级可见**：走 Preamble 的 harness 用 `apply()` 把人设前置到任务正文（本地路径 `shell_quote` 保住转义）；`Unsupported` 由 `resolve` 直接报错，不静默。
- **闸口证据**：`cargo build -p cute` EXIT=0；`cargo clippy -p cute_agent_group --all-targets` EXIT=0、0 warning；`cargo fmt --check` EXIT=0；`caps_check` 空临时目录 70 PASS/0 FAIL（含新加的「本地子路径说明不谎报已注入」）。
- **待用户点验（不自签 ✓）**：cwork-test 桌面链路本机 BLOCKED（Peekaboo 无桥 socket），带角色起会话后的 banner 实际观感需人工点验；端到端真跑 `cute agent run --role X` 仍不做（烧额度）。
- **留给独立单元（本轮明确不做）**：argv 构造共用、Codex 机器级配置复用、`build_runner` 全面收敛、cursor 二进制改名、双重 harness 校验合并；这些各自带风险，不夹在本单元搭车。

## U2b 注入通路（已完成）

**语义与映射分两处，各自只有一份**：

- 拼装语义（纯函数、可被构造校验真跑到）→ `crates/cute_agent_group/src/persona.rs`：`PersonaChannel{SystemPrompt,Preamble,Unsupported}`、`persona_body()`、`apply()`、`Persona::notice()`。
- harness 映射表（`Harness` 是 app/cli 概念，crate 不依赖它）→ `app/src/ai/agent_group/persona.rs` 的 `channel_for()`：
  claude / openbot → 真 system prompt（openbot 复用 `ClaudeHarness` 分发，`driver/harness/mod.rs:246-247`）；
  codex / qoder / cursor → 正文前置；`Unknown` → 报错退出。

**接线**：`cute_cli::RunAgentArgs` 加 `--role <ROLE>` → `agent_sdk/mod.rs` 在构造 `AgentDriverOptions` 前 `resolve()`（失败即终止并报可见原因）→ `driver.rs` 的 `AgentDriverOptions.persona` / `AgentDriver.persona` → `prepare_harness` 里那个原本恒为 `None` 的 `system_prompt` 槽（原 `:1216`），走 `apply()` 出 `(prompt, system_prompt)`，claude 侧既有 `--append-system-prompt-file` 通道直接吃到。

**没有新增 FeatureFlag**（记录理由）：`--role` 不自带生效面——不传就零行为差异，且必须有角色文件才有意义，本身就是 opt-in；再加一层默认关闭的 flag 会让这条通路在本轮无法实测，且留下一次 promote/cleanup 的债。要出门禁时在 U4 一并加。

**顺手删掉一个死字段**：`RoleLookup::NotFound.requested`（编译告警 `field is never read` 抓出来的——调用方本来就握着请求名，多一份就是没人读的死码）。

**已知缺口（2026-11-22 更新）**：
1. ~~注入说明只进 `log::info!`~~ —— U2c 已补 UI notice（inline banner），日志仍保留。
2. ~~面板 local child 没消费这张表~~ —— U2c 已改为走同一个 `resolve`；**仅 argv 构造仍各自持有**（见 U2c 范围说明）。
3. **端到端真跑还没做**：`cute agent run --role X` 会起真 agent CLI、烧真实额度、产生真实写操作，这一步停下问用户；没有它，条目 ④ 只能算「双证据里实测那一半缺真跑」。
- [x] ~~U2b 自定义头像渲染~~ **不做**（2026-11-22 用户拍板，跟 panel 上游一致：纯色身份色，不实现图片头像）
- [x] U3a 塌掉 U2c 造出的第二处角色真相（commit `2eccff149`）——`StartAgentRequest.role_name` 实测全仓零读取（只写不读），删除；角色只留 `StartAgentExecutionMode::Local.role_name` 一处。Oz 内嵌子代理分支原先 `role_name: _` 静默丢角色，改为明确报错（与 `persona::resolve` 对 `Unsupported` 的口径一致）。
- [x] U3c 身份解析去重（本轮）——竖排详情徽标 `vertical_tabs.rs:1311` 原先自己读 `CLIAgentSessionsModel::session(..).agent` 算第二遍，**漏掉闸门里的 task-backed（托管 run）分支**：同一个托管 run 在横排页签显示自己的 harness 品牌、在竖排徽标退化成通用 Oz/终端图标。现改为走闸门 `terminal_view_agent_icon_variant` + 新增单点 `brand_identity()`（与 U1a 的 `brand_glyph` 成对，只管「有厂商品牌的变体」；Oz/纯终端仍落原回落链，配色语义不变）。**这是行为修复，不是纯无操作去重**，效果需真机点验。
- [x] U3b 角色绑定的真生产者（路线甲，本轮）——新增按 `terminal_view_id` 的单例注册表 `app/src/ai/agent_group/bindings.rs::SessionRoleModel`（`record`/`role_for`/`unbind`，注册于 `lib.rs`，零订阅零事件）。写入两处：Path A 在 `AgentDriver::new` 建完 terminal 之后（**不能写在 `agent_sdk/mod.rs` 解析 `--role` 的地方**，那时还没有任何可作键的身份）；Path B 在 `launch_local_harness_child` 子面板建好之后，记的是**这次启动实际用的那个字符串**（喂注入与记绑定共用同一值，不许分叉）。继承读点在 `dispatch_start_agent_conversation`，必须在 `ctx.spawn` 之前快照（同 `host_source` 的理由）。
  - **规则从 UI 挪进契约层**：`cute_agent_group::persona::decide_child_role(kind, requested, inherited)` → `inject / rejected / skipped` 三槽互斥。本仓不写单测，规则留在 UI 的 `match` 与注释里就**没有任何可执行证据**；挪进 crate 后 `caps_check` 新增 7 条断言把它跑全（**77 PASS / 0 FAIL**）。
  - **`rejected` 与 `skipped` 必须分开**（这条规则存在的全部理由）：显式指定的角色而路径给不了 → 响亮报错（静默降级等于让用户以为人设生效了）；继承来的角色而路径给不了 → **跳过且不登记，绝不报错**——否则一个带角色的主会话会**丧失 spawn Oz 子代理的能力**（每个 Oz 孙辈都硬失败），那是把路径能力差异升级成启动故障，相对今天是严格倒退。
  - **本单元能走多远（写清楚，免得日后被「发现」是空的）**：Path A 的绑定今天**没有下游消费者**——driver 起的第三方 harness 面板没有本地 `AIConversation`（`app/src/ai/agent_sdk/` 下不存在 `start_new_conversation`/`enter_agent_view` 调用），而 `StartAgent` 派发需要本地会话 + agent view，所以 Path A 的绑定是为 U4 显示准备的记录，**不改变今天的启动行为**。Path B 的子面板两者都有（`create_hidden_child_agent_conversation`），故「绑定 → 孙辈继承」在 Path B 内部已经通。端到端「交互主面板带角色 → 子代理继承」要等 U4 的角色入口。
  - **有意接受的新失败模式**：主面板绑定的角色文件被改名/删除后，它 spawn 的第三方子代理会硬失败（`persona::resolve` 的可见报错）。保留报错：消息与 `--role` 同一条、修复动作明确；降级会回到「用户以为人设生效了」。
  - **不做**：不动恢复闸门；不加 sqlite 列（fork 恢复硬关，写了没人读）；不把角色放进 `propagate_parent_agent_settings`（它被 Oz 内嵌分支与错误面板 `create_error_child_agent_conversation` 共用，会把角色盖到根本带不了角色的面板上，且它跑在 `persona::resolve` 认可之前）；不加 `injected: bool`（绑定表达的是「这次启动**选了**哪个角色」，不是「人设进了模型」——本地 claude/openbot 子面板上这两件事确实不同，诚实性在 notice 里，不在键里）。

**U3b 过程中我自己写错的三处（如实登记）**

1. **「整条注入链今天不可达」说过头了**。`--role` 没有 feature gate（`crates/cute_cli/src/agent.rs` 是裸 `#[arg]`，`agent_sdk/mod.rs` 无条件调用），默认 harness `Claude` → `PersonaChannel::SystemPrompt`，所以 **Path A 的 notice 今天就是可达的**；死的只有 Path B 那条（面板分支的 `role_name` 没有生产者）。正确说法是「让**面板子代理**的注入说明可达」。
2. **「`EntityId` 会被 recycle 到别的面板」是假的**——`cuteui_core/src/core/entity.rs:19-23` 只有 `NEXT_ID.fetch_add(1)`，没有 free list、没有 generation，进程内永不重复。行为（每次启动都写，`None` 也写）仍然对，但理由要换成**同一个活着的面板承载了后一次启动**。留着假前提，下个读者会去加用不上的 TTL/复验机器，并在真需要防护的地方误信它。注：`agent_status.rs:84/115/237` 带着同样的错误说法（latch 真正依赖的是 `ProbeBlockRef` 复验 + 120s TTL + `Started` 作废，不是 id 复用），本单元未改它（超范围），但**别再拿它当依据**。
3. **我自己写的解绑条件是真 bug**：抄了 CLI 会话那句 `!matches!(detach_type, DetachType::Moved)`，而 `DetachType` 的仓库约定写在 `terminal/terminal_manager.rs:35-36`——「`HiddenForClose`/`Moved` 保状态，只有 `Closed` 清理」，`HiddenForClose` 正是 **undo-close** 走的路径（`restore_closed_pane` 复用同一 pane content ⇒ 同一 `TerminalView`、同一 `EntityId`）。照我原来的写法：关标签再撤销回来，主会话人格仍在、绑定已被抹掉，孙辈从此静默丢角色，无 banner 无报错。已改为 `matches!(detach_type, DetachType::Closed)`。**待实测**：绑定主面板 → 关标签 → 撤销 → spawn 孙辈，确认角色仍在（修复前后各跑一次，让修复被观察到而不是被论证）。
- [ ] U3d 座位层 `(agent, role)` 真正接线（`SeatBoard` 目前零消费者，`demote_seats_of_role` 因无角色删除路径而不可调用），依赖 U3b 定了真源之后再动。

**U3c 核查副产（避免后人重复误判）**：测绘曾把三处都报成「绕过闸门」，逐一验后只有上面那处是真漂移；另两处**不是**，故未改动：
- `vertical_tabs.rs:4559` summary 图标：其 `SummaryPaneKind::CLIAgent` 只在 `:3051` 由闸门构造，是闸门**下游**，不是第二套解析。
- `agent_input_footer/mod.rs:1273`：读的正是闸门 waterfall 第 1 优先级的同一个源，`status: None` 是刻意语义（页脚只挂品牌不挂状态环，注释写明 not configurable）；硬套闸门会改掉观感。

**过程纪律记录**：本轮 `rustfmt`（写回模式）在 `vertical_tabs.rs` 顺手重排了 5 处我没碰的代码（2888/3889/6639/6801/6815 区段）。该文件在 HEAD 本来就不是 rustfmt-clean，这类「顺手改样式」必须退掉——已 `git checkout` 整文件回滚后只重新应用我的 2 个 hunk，最终 diff 为 +11/−5、仅 2 个 hunk。后续对本文件一律用 `rustfmt --check`，禁止写回模式。
- [x] U4a 名字寻址接到现成消费者（2026-11-23）——**先不建群存储**：实测发现 app 侧 `AgentId` 零生产者（全仓只有 `caps_check` 自己造测试数据），直接建 `Group.members` 存储会造出第三个死层（前两个：`SeatBoard` 零消费者、Path A 角色绑定暂无消费者）。改为先接已有的活路径：`SendMessageToAgent` 的 executor 在 `orchestration_events.rs` 一路通到投递，只是 `addresses` 只认服务端 token。
  - **名册已经存在且是持久的**：`RunAgentsExecutor.launched_agents` 内存表 + 从会话 `RunAgentsResult::Launched` 交换记录重建。遍历收进 `BlocklistAIHistoryModel::launched_agents_of_conversation` 单点，去重执行器与名字寻址共用；名字归一化 `normalize_agent_name` 同收此单点。
  - **寻址规则进 crate 纯函数**：`cute_agent_group::persona::resolve_agent_addresses`（token 直连优先 → 归一化名字回退 → 未命中返回原地址由调用方报可见错误；同名先到先得）。本仓不写单测，规则留在 IO 循环里就没有可执行证据；`caps_check` 新增 5 条断言（**82 PASS / 0 FAIL**）。
  - 修一个顺带发现：`send_message` 原先遇一个坏地址就 `return`、整批 fan-out 全停——这次未改（超范围），记为后续债。
  - **诚实边界**：这条消费链只有**模型发出 `SendMessageToAgent` 工具**时才触发（hosted Oz 路径；SDK driver 的 `output.rs` 把它当 no-op）。群成员管理 UI / 共享上下文头仍未做，U4 尚未整体完成。
  - **panel 最新提交的处理**（2026-11-22 `69cd247` 8 色选择器+品牌图标+未装 agent 列表、`751f3e3` 群 chip 色点）：8 色板与品牌图标在 cute 侧已落地且顺序一致；「未装 agent 安装入口 / CSS 色点」是 UI 复刻，按 plan.md §1「只移植功能逻辑、不抄 UI」不搬。panel 工作区当时有别的会话在改的 3 个未提交文件，不碰。

- [x] U4b 群文件式载体（2026-11-23）——用户拍板「群 = 独立实体、成员手填」。新增 `crates/cute_agent_group/src/groups_file.rs`，形状照已验证的 `roles_file.rs`：`groups/<slug>--<id8>.md`，全部信息在 frontmatter（`id`/`name`/`cwd`/`members` 逗号分隔）。抄过来的死规矩：文件名带 id8 段避开 sanitize 碰撞（slug 相同是预期，靠 id 段防碰撞）、未知 frontmatter 键报错、`GroupsLoadOutcome{groups,errors}` + `summary()` 报拒绝计数（R-3）。成员身份是手填 agentId 字符串（panel 契约也是 1–64 字符串，非 uuid）；cute 运行时唯一的 agent 身份货币是服务端会话 token，所以只校验「非空、长度合法、同群不重复」，**不假装**存在一个我们没有的 agent 身份体系。
  - **真生产者→真消费者的闭环证据**：`caps_check` 真写 `.md`、真扫目录、真解析后断言「解析出的成员 token 直接被 U4a 的 send_message token 直查命中」——群文件不是死档。`caps_check` 82 → **87 PASS / 0 FAIL**。
  - **app 侧暂不接线（写清楚，别误判）**：本轮只落 crate 载体 + caps_check 证据，app 侧 `groups_file` 零引用。我曾临时加过 `groups_dir()/lookup_group()` 两个函数，但它们没有调用方——那就是我自己刚批评过的 `SeatBoard` 死层形状，已撤掉。等 U4c 做群管理界面（`workspace:save_app` 落盘 + 角色选择入口）时再把 app 侧读写接上；CLI 子命令也不加（`cute_cli` 依赖方向到不了 app 的 `groups_dir()`，且不是日常表面）。
  - **我写错的断言（如实记）**：第一次跑 caps_check 两条 FAIL——「a b vs a_b 的 slug 必须不同」是错的（它们归一成同一个 `a-b` 是预期，防碰撞靠 id8）；「重复成员必须 parse 失败」也是错的（U0 定稿的 `add_member` 对重复返回 `Ok(Already)` 且不新增，不是 Err）。两条断言已按契约真实语义修正，不改实现。
- [x] U5 `[[HANDOFF]]` 接力（标记剥离不入正文、同群校验暂缺、1 跳封顶、回开延后）——在 `app/src/ai/blocklist/orchestration_events.rs:662-700` 接入 `strip_handoff_and_validate()`，用正则 `\[\[HANDOFF\s+member=(\S+)\]\]` 匹配并移除标记，清洗后的正文再入队；解析出的 member token 复用 `resolve_agent_addresses` 查会话 ID；1 跳封顶由"只在 send_message 入口处理一次"保证（接力消息本身不会再被识别为新 HANDOFF 源）。**同群校验暂缺**：`AIConversation` 结构目前无 `group_name` 字段，暂时跳过校验并留了 log（见 `orchestration_events.rs:1399-1401`），等后续补充群名元数据后再补全。编译通过（0 error，16 warnings 均为存量）。
- [x] U6 任务板（派工 / 双向依赖 / 整表重读 / 未读真数据）——文件式载体 `tasks/<slug>--<id8>.md`（单值依赖边、整表双向补齐、成环可见）、UI 接线（左栏展开态任务板）、U7 派工写路径（dispatch_create/set_status/delete 回读自证）、U8 真生产者（会话事件回写任务档）、U9 交互闭环（加成员可行动、建任务入口、状态钮落盘）、U10 详情侧栏角色绑定徽标（三态键降级可见）。caps_check 最高 171 PASS / 0 FAIL，gui_drive 默认回归 171 lines / 0 failed、FACE 201 lines / 0 failed。

## 待用户点验清单（不自签 ✓）

（随单元累积，最终在收敛报告里一次性列出：岛与页签的配色观感、八色身份色是否自然、群列表重排是否闪烁等。图片头像已砍，不再列。）

## U4c 名单 UI（2026-11-24，左栏 roster）

- **数据真源换成文件载体**：`load_roster` 直读 `data_dir()/agent_group/{roles,groups}` 的 `.md`（U2a/U4b 契约），删掉会话遗留的 `load_sample_roles/groups` 假数据——R-1/R-2：没有生产者的字段不进 UI。被拒文件逐条 warn + summary（R-3 降级可见）。
- **几何逐项对齐 panel `SidebarLists`/openbot.css/views.css**：行高 64、左右 pad 10、脸 46×46 radius-lg、状态点 11px+2px 描边贴右下 (-2,-1)、群拼脸 n1/n2(竖分)/n3(品字跨行)/n4(2×2)+1px 缝、>4 人右下角「+N」、主名 13px Medium + tag chip + 预览 11px、分区头 11px Semibold、空态给动作指向文案。
- **八色取 panel midnight 原始层真值**（`--p-role-*`：#e2605a…#4fc0c8），替换此前错抄 Tailwind 的 #ef4444…；身份落色走契约单点 `color_for_identity`（fnv1a），不在 UI 侧另写哈希。
- **角色脸 = panel `avatarSrcFor` 无官方图标层的等价**（角色色底+白首字母）；品牌 logo 脸等座位层（U3d）把 `(agent,role)` 喂进名单再接 `icon_with_status`，不画没有生产者的图标。mood 现阶段恒 Idle（bindings 按 terminal view 记录、名单无 per-role 聚合输入），其余三态枚举占位并注释说明。
- **右栏回滚到 HEAD**：上一会话自造的 File Tree toggle 模式整体撤除——panel 根本没有文件树表面（DetailPanel 只有改动审阅），该形态是照搬 cute 左栏的重复入口。`right_panel.rs.bak` 保留在磁盘未提交，确认不要后可删。
- **闸口证据（2026-11-24）**：`cargo build -p cute` EXIT=0（35s）；`rustfmt --check` left_panel EXIT=0；`cargo clippy -p cute_agent_group --all-targets` EXIT=0；`caps_check` 空目录 **92 PASS / 0 FAIL** EXIT=0。app 侧 warning 16 条均为存量（left_panel 零新增；仅剩 HEAD 既有的 `if force_open {} else {}` 空分支）。
- **待用户点验（不自签 ✓）**：岛/左栏配色观感需跑 `target/debug/cute` 人工验收（caps_check 声明不覆盖视觉验收）。

## 群拼脸视觉收敛（2026-11-29，对照 panel headless 截图逐布局线对账）

以参考工程 `/Users/caomunian/Study/panel`（Electron/React，midnight 主题）的 headless 截图为真值，修掉左栏群格三类视觉缺陷。提交 `eebcf2aca`（分支 `feature/20261120_panel_capabilities_merge`，5 files +539/-147）。

- **BySize tall 纹理失真（白圈外的「拉伸/错位」根因）**：`RenderedImageCacheKey{bounds×scale}` 把 128² 资产按 tall 元素框（46×58）缩成方纹理后又当满幅绘制 → 纵向拉伸、底对齐失效（`Image::layout` 返回 `constraint.max`，`Align` 见 child 尺寸=框尺寸偏移为 0）。修法：`ghost_seal_image`（left_panel.rs:3150）先查 `AssetCache::load_asset::<ImageType>` 原生尺寸 → contain 比例算 (tw,th) → tight `ConstrainedBox` 钉 Image 元素大小（纹理与显示 1:1）→ 外层 `Align::bottom_center` 底对齐，等价 panel `.group-face`（openbot 皮肤 width/height 100%、无 object-fit）。实测帧 `/tmp/frame_seat.png`：n2 两半格、n3 跨行格头部完整不裁。
- **取色链对齐 panel GroupAvatar**：座位键 `agent::role` split_once("::") → 命中角色用角色色（`member_seal` 角色色优先，品牌不再绕过），未命中走品牌固定档（claude→coral、qoder→azure）或 FNV 散列档；`render_role_face`(3073) 恒用 `role_ghost_face(role.color)`（panel faceFor 口径）。
- **白圈图标根因**：icon shader 红通道当 alpha + 软件光栅无混合；S17 光栅器按 GPU 语义黑底预铺 + source-over 复刻，对应投诉帧不再复现。
- **环境事实（本轮查明，务必记住）**：gui_drive 走 `Channel::Oss` → `data_dir()=~/.cute-oss`（不是 ~/.cute-dev）；roster 载体真源 = `~/.cute-oss/agent_group/{roles,groups}/*.md`；直接改缓存会被渲染期 `roster_cached()` 按 mtime 重载覆盖，造数必须改文件 members 行。
- **闸口证据（2026-11-29）**：清 TEMP 仪表后 `cargo build -p cute --bin gui_drive --features gui_drive` EXIT=0；rustfmt 改动文件后复跑 `GUI_DRIVE_RASTER=1 ./target/debug/gui_drive` → **RESULT 153 lines / 0 failed**；敏感信息闸 `check_push_secrets.sh` 通过；显式 push（upstream 同名校验）`0d0aabc81..eebcf2aca`。
- **已知偏差（AI 推断项，如实记）**：`trae`/`gemini_cli` 无品牌固定档时落 FNV 散列色，可能与 panel 具体档位不同色——非硬对齐项，如需精确后续补品牌映射表。
- **TEMP 清理**：seat/n4 造数块（gui_drive.rs）、`probe_set_group_members`+`groups_dir_for_probe`（lib.rs）、`probe_set_group_members_for_probe`（left_panel.rs）全部删除并 grep 归零；死代码 `role_has_live_session` 移除；数据档 members 已恢复原值，~/.cute-dev 误建档已删。

## 拼脸验收通道：逐布局隔离 + 整窗强制重渲（2026-11-30，提交 `94a2dbdb7`）

把一次性造数升级成**常驻可复跑的视觉验收通道**：`GUI_DRIVE_FACE_CASE=1 ./target/debug/gui_drive` 逐布局（n1/n2/n3/n4/n5badge）产出一张只含目标行的隔离帧。此前所有帧字节相同——五组种子群共存于同一渲染名单，且探针直写 `roster_query` 的 RefCell 不触发失效，`build_scene` 只重画 `WindowInvalidation.updated` 里的视图、iter==1 兜底帧仍从 presenter 缓存的 `rendered_views` 取旧画面（本轮查明的框架环境事实）。

- **隔离机制（三件套）**：① `set_roster_query_for_probe`（left_panel.rs:955+，内部 `ctx.notify()` 标脏）注入唯一搜索词「gui拼脸验收{tag}」→ `render_roster` 按 display_name 子串过滤，名单只剩目标行；② `force_full_reframe`（lib.rs gui_drive_probe）把 `rendered_view_ids()`（presenter.rs 新增 test-util 访问器）全部标脏后 `invalidate` + `drive_render_frame`，保证 paint 拿到新 render；③ 断言链 = `probe_group_members` 种子回读 → `face isolate`（可见行键 == [gid]）→ `dump_scene_png_rects` → `face imgcount`（`face_cell_coverage` 按 4 个格 rect 采样像素、非黑判定，覆盖格 == min(成员,4)）→ n5badge 帧另见「+1」徽标 rect [44,131 24×16]。
- **闸口证据（2026-11-30）**：FACE_CASE 全量 **RESULT 183 lines / 0 failed**，isolate+imgcount 各 5 ✓（5 帧 MD5 互异，几何与 panel n1..n4 网格逐线对账一致）；默认回归 **153 lines / 0 failed**（新二进制 d22 + HEAD 基线 wt_d1 双绿）；无造数残留（~/.cute-oss/agent_group/groups 复核干净）。
- **rustfmt 口径（如实记）**：repo `.rustfmt.toml` 是 edition=2018，但 lib.rs 含 c-string 字面量，独立检查只能 `--edition 2021`；HEAD 的 lib.rs 本就不是 rustfmt-clean（probe_click/up_consumed/view_actions/right_panel tab_with_id 四处为存量形态），本轮以「diff 纯插入、零新增违规」为准，未借格式化改无关代码。
- **环境抖动（已知坑）**：macOS malloc xzone fork-lock（`set_locale_environment→setlocale→__collate_load_tables→_xzm_fork_lock_wait`）当日午后起持续发作，默认套件多次卡启动 >10min（HEAD 二进制同样中招，LC_ALL/MallocNanoZone 无效，属机器状态：up 7 天、并发 Cute.app 的 fsevents fork 与进程创建竞争）；FACE_CASE 轮在发作前已完成。复跑建议择机或先重启机器。

## U6 任务板文件式载体（2026-11-30，提交 `3987f289b`）

- **载体**：新模块 `crates/cute_agent_group/src/tasks_file.rs`——`tasks/<slug>--<id8>.md` frontmatter，形状照 roles/groups 已验证先例（文件名非主键、未知键报错、坏档逐条带原因 + 拒绝计数 R-3）。字段 id/group/title/detail/assignee/status/blocks/blocked_by；空字段整行省略，detail 用块标量 `|-`。
- **单值依赖边（刻意的契约收窄）**：frontmatter 每面只写一个任务 id（panel `linkTask(taskId, dependsOn)` 一次一条边的同款口径），多前置写多档。理由：groups_file 已踩「值含逗号撞分隔符」，列表型字段进一行一键格式需要转义层，而单值够用。**不自动解挡**：上游 completed 不把下游 blocked 弹回 pending——status 只认显式写入（恒显 Paused 教训）。
- **整表重读补齐 + 环检测**：`load_tasks_dir` → `reconcile_edges` 把 blocks/blocked_by 两面都补上（手填漏一面是常态，增量替换必漏另一边）；补完沿 blocked_by DFS 三色找环，成环报可见原因（两档各自合法、只有整表能判）。悬空依赖不在加载期拒——`open_blockers` 兜底只数存在且未完成者，硬拒会让一笔误拖红整表计数。
- **实测中修掉的真 bug（如实记）**：块标量剥缩进按字节切（`cont.len()-trim_start().len()` 混 byte/char），中文详情缩进原样保留、往返不等——caps_check 首跑 2 FAIL 抓到，改按 char 边界 `trim_start` 后往返无损。教训：**中文内容面前字节切片必炸**，和 slugify 的 is_ascii/is_alphanumeric 分档是同一族坑。
- **顺带的存量修复**：上一轮拼脸探针里 `set_roster_query_for_probe`/`force_full_reframe` 没挂 `#[cfg(feature = "gui_drive")]`，导致无特性 `cargo build -p cute` 编不过（cuteui 的 `drive_render_frame`/`rendered_view_ids` 在 test-util 门后）。本轮补 cfg 后 lib 无特性构建 EXIT=0（3m11s）、gui_drive 特性构建 EXIT=0（6m28s）。
- **闸口证据（2026-11-30）**：caps_check **105 PASS / 0 FAIL**（新增 9 项任务载体场景：命名/往返/悬空可见/双向补齐/成环/坏档×3/写侧拒绝×2）；`cargo clippy -p cute_agent_group --all-targets` 0 warning；rustfmt（crate edition=2024）新代码 check EXIT=0；app/lib.rs 的 4 处 rustfmt 残差与 HEAD worktree 基线逐一同形（+2 行位移），零新增违规；敏感信息闸 diff 级零命中；默认回归 **153 lines / 0 failed**（提交后二进制实测）。
- **未做（诚实边界）**：任务板 UI（panel GroupView 的任务页签形态）与派工活路径（agent 写档 → 展示）不在本 commit——载体先行是为了避免「UI 有字段没人写」的空转；接线的第一个真消费者出现时再走 app 侧读写（同 U4b→U4c 的节奏）。

## U6 任务板 UI 接线 + U7 派工写路径（2026-11-30，工作树收敛待提交）

承接 U6「未做」边界：本轮补上第一个真消费者——左栏展开态任务板与运行时派工写路径。

- **UI 接线**：`render_roster` 新增 `tasks_block` 注入位（选中群行下方、`Option::take()` 防 Box 二次移动）；render() Roster 分支按 `selected_group_id()` 产 `render_group_tasks(&board, &task_errors, &group_id, appearance)`；折叠纯 UI 偏好不落盘（真相只有文件载体）。`invalidate_roster_cache` 同步失效 `tasks_cache`。
- **缓存对账坑（实测抓出的真 bug）**：`(mtime_secs, md_count)` 指纹在**同秒建+删**时复原（删文件不 bump 目录 mtime），stale 缓存让 S15b 首跑两次挂（expanded=[[],1]）。修法：`TasksCache` 增 `names: RefCell<BTreeSet<String>>` 文件名快照，指纹相同再走差集对账（任一方非对方子集才重读）。
- **U7 派工写路径**（`app/src/ai/agent_group/mod.rs`）：`dispatch_create` / `dispatch_set_status`（读档→set_status→原子重写→**写后整表回读自证**，不符报 Carrier）/ `dispatch_delete`（只认 frontmatter id、多档全删、返回删除数）。状态恒由调用方显式写入，不从依赖边反推；`session_id`/时间戳不进载体（未知键会拒），载体单值边口径不变。
- **gui_drive 双腿**：S15b（种真群 id 任务档 → 展开可见 2 任务/坏档计入/折叠 None → 删档零 residue）；S15c（派工 create → invalidate+render → 探针可见 → set_status 落盘回读 → delete 收口）。S15c 首跑失败根因 = 假 group 键 `grp-t7x` 与 roster 真 id 不相交（与 S15b 同源坑），改为先 seed 验收群、lib 侧 `lookup_group` 按名取真 id。
- **闸口证据（2026-11-30）**：默认回归 `GUI_DRIVE_RASTER=1` **RESULT 161 lines / 0 failed**（158→161：S15c 三行）；FACE 视觉通道 `GUI_DRIVE_RASTER=1 GUI_DRIVE_FACE_CASE=1` **RESULT 191 lines / 0 failed**（183→191：S15c 腿的渲染/成帧行计入，n1..n5badge isolate+imgcount 全 ✓）；`cargo clippy -p cute_agent_group --all-targets` Finished 0 warning；rustfmt（edition 2021）四个改动文件零新增违规（lib.rs 残差仅 HEAD 存量 right_panel tab_with_id 同形处）；敏感信息：工作树 diff 零命中（check_push_secrets 的 origin..HEAD 命中均为历史 commit 占位符假值，非本轮引入）；无造数残留（~/.cute-oss/agent_group/tasks 复核空）。
- **环境事实（复现确认）**：fork-lock 挂起仍在（up 7 天机器，默认套件一次、FACE 一次卡启动 >5min，kill+重签重试即过）；磁盘写满曾损坏 target/ 导致二进制丢失，重建需 `--features gui_drive`。

## U8 派工真生产者：会话事件回写任务档（2026-11-30，第二轮）

- **目标**：让 dispatch API 有运行时真生产者——CLI 会话状态变化自动回写任务档，闭环「派工→执行→回写」。
- **改动点**：
  - `app/src/ai/agent_group/mod.rs`：新增 `handle_session_event(agent_key, status, from)`——按 assignee 的 agent 段与会话裸键（`CLIAgent::to_serialized_name()`）一致才动；无匹配即零写入（R-1：没有上游声明的事实不进载体）。
  - `app/src/workspace/view/left_panel.rs`：订阅 `CLIAgentSessionsModelEvent::StatusChanged`，InProgress→收 pending 任务转进行中、Success→收**当前进行中**的那件转已完成（多工并行不误收最早派出的；S15d 首版踩坑即此）；Blocked **不写**——blocked_by 契约边是真相，不从运行时反推（恒显 Paused 教训的反面）。有动作才失效缓存 + log。
  - `app/src/lib.rs`：`handle_session_event_probe` headless 入口（in_progress/completed 两个映射，其余空）。
  - `app/src/bin/gui_drive.rs`：S15d 验收腿——种一条 assignee=`claude` 的任务档，验 w1(事件 in_progress)非空+载体 InProgress、w2(completed)非空+载体 Completed、quiet(再发 in_progress)空、other(qoder)空、删档干净。
- **验收证据**：默认回归 `RESULT summary: 162 lines, 0 failed`（含 `✓ S15d producer leg: 事件回写 1→进行中、1→已完成，非 pending/他人零写入`，来源 /tmp/gd_u8default*.log）；FACE 视觉套件 `192 lines, 0 failed`（基线 191+S15d 新行，来源 /tmp/gd_u8face2.log）；rustfmt 四文件零新增违规（right_panel.rs:1174 为 HEAD 存量）；clippy 无新增告警。
- **环境事实**：fork-lock 挂起复现一次（FACE 首次后台跑卡启动 7 行日志，kill -9 + codesign 重签后前台重跑即过）；磁盘充足。

## U9 交互闭环：加成员可行动 + 任务卡状态钮/建任务入口（2026-11-30，第三轮）

- **背景**：缺口盘点（Explore 实测证据）指出两处「后端有能力、UI 没接上」——行菜单加成员疑似恒置灰、dispatch_* 三写路径零 UI 消费者。
- **重要更正（R-1 自查副产品）**：「裸序列化名不符合 AgentId 契约、需实例后缀」是**误判**——`contract.rs` string_id! 的 try_from 只查非空与 ≤128，`AgentId::build("Claude")` 本来就过，`actionable` 恒真、置灰分支从未命中。已修正 `view.rs`/`lib.rs` seed 两处错误注释；负例防线保留（防 Unknown 会话空串键混入造成静默失败）。
- **改动点**：
  - `left_panel.rs`：新增动作 `TaskStatusStep{task_id,next}`（接 dispatch_set_status，成功失效缓存、失败 warn 可见）、`TaskQuickAdd`（首次懒建标题输入框、再点提交）、`SubmitTaskQuickAdd`（接 dispatch_create，落进真选中群）。任务卡行尾画「推进/完成/重开」文字钮；blocked **不给手动入口**——被挡只由契约边推导（open_blockers），不从 UI 反推第二处状态真相。
  - `render_group_tasks` 收编为带 `me`+`Option<ctx>` 参数的函数：输入框必须包 `ForceWidthBox(180)`（裸 ChildView 无限宽 → buffer panic "infinite width constraint"，S16 首跑实测抓到）。
  - `lib.rs`：新增探针 `task_quick_add_probe` / `group_add_member_probe`（写后回读自证）/ `probe_task_form_open` / `groups_dir_for_probe`。
  - `gui_drive.rs`：S16 腿——seed 群→加成员（build 口径）→invalidate+选中→＋建任务懒建渲染→建档可见→状态钮 set_status 落盘自证→delete 零 residue。**时序坑复现**：外部直写群档后 mtime 指纹复原，必须显式 invalidate_roster + render 才见新档（S15c 同款教训第三次踩中，已在腿内注释固化）。
- **验收证据**：默认回归 `RESULT summary: 171 lines, 0 failed` 含 `✓ S16 U9 interaction leg: 加成员可行动、建任务可见、状态钮落盘、零 residue`（/tmp/gd_u9default9.log）；FACE `201 lines, 0 failed`（/tmp/gd_u9face2.log）；rustfmt 四文件零 diff；clippy 无新增告警（logic-bug 全在存量未改文件）。
- **遗留（下一轮候选）**：任务 detail/出边/环不可见；右栏不显示会话绑定角色；HANDOFF 同群校验停用（orchestration_events.rs group_name 恒空）与无用户侧触发入口；`Role.model` 无表单入口；身份色未接页签/岛。

## U10 详情侧栏角色绑定徽标（2026-12-01，第四轮）

- **目标**：`SessionRoleModel` 此前零展示面消费者——坐下/群绑定写进了模型却没有任何地方可见。本轮在竖排详情的 sidecar（状态 pill 之后）消费绑定键，画角色徽标。
- **三态语义（两套键 + 降级）**：`{agent}::{角色名}` 且 roles 档案命中 → 「角色 · 名字」；群绑定键（`群名@cwd末段`，含 @）→ 「群绑定 · 原样」；`::` 键但档案缺失/坏档 → 「绑定 · 原样」（降级可见，不冒充档案，R-3）；CLI `--role` 裸名 → 「角色 · 原样」。未绑定不画控件（无能力不画控件纪律）。
- **判读单点**：分类逻辑收进 `vertical_tabs.rs::session_role_badge_text(binding, lookup)`，展示（`session_role_badge`）与驱动探针（`probe_session_role_badge_text`）共用同一函数体，不各写一份；探针经 `lib.rs::gui_drive_probe` 四个入口（`seed_session_binding`/`set_session_binding`/`probe_session_role_badge`/`clear_seeded_role_file`）走 `record` 真入口，不绕过模型。
- **S17 验收腿**（`gui_drive.rs`）：种「claude::验收角色U10x」+ 真角色档 → 徽标「角色 · 验收角色U10x」；改键为群键 → 「群绑定 · 验收群@proj」；改为已删角色键 → 「绑定 · claude::已删角色Zz」；清绑定 → 探针 None（不画）；真实 sidecar 渲染路径同步成帧；腿尾删 seed 角色档、零 residue。
- **验收证据（2026-12-01）**：默认回归 `GUI_DRIVE_RASTER=1` **RESULT summary: 174 lines, 0 failed** 含 `✓ S17 role badge leg: 三态可区分、未绑定不画`（/tmp/gd_u10default3.log）；FACE 视觉套件 **204 lines, 0 failed** 含同腿 + `S17 badge render` 成帧行（/tmp/gd_u10face2.log）；rustfmt（edition 2021）四个改动文件零 diff（right_panel.rs:1174 为 HEAD 存量，未触碰）；clippy 无新增告警（lib.rs:2162 let-else 与 seed_role_on_disk mut 均为 HEAD 存量格式同形）；`roles/` 目录复核无验收角色U10x 残留。
- **环境事实**：fork-lock 挂起复现两次（FACE 后台首跑卡 7 行、默认套件后台首跑卡 7 行），kill -9 + codesign 重签后前台重跑即过；本轮功能证据实际先于收敛门清理取得（重构前后两跑均 174/0 与 204/0）。

## U11 HANDOFF 同群校验接真载体（2026-12-01，第五轮）

- **目标**：U5 遗留的「group_name 恒空」——`strip_handoff_and_validate` 当时因 AIConversation 无群字段而停用校验、恒返回空串。本轮改为从**群载体反查**归属（R-1 生产者 = `write_group_file` 落盘的成员表），三态落地。
- **改动点**（`app/src/ai/blocklist/orchestration_events.rs`）：
  - 源 agent 键两级取值：本会话 server token（与 :604 `sender_agent_id` 同款机器货币，经 `set_server_conversation_token_for_conversation` 真 setter 链写入）→ 回退启动名册裸序列化名；再以「agent 作为成员出现的群」为归属群。**不新建独立 Thread 实体、不给会话加群字段**（避免第二处真相，plan §3）。
  - 同群放行 → 剥离标记 + 返回 `(目标token, 群display_name)`；跨群 → **不剥离、返回 None**，调用方按未知地址走可见错误路径（R-3，不是静默放行）；源键未命中任何群（非群会话）→ 跳过校验保留交接 + info 日志（降级可见）；群档解析失败逐条 warn（errors 计数上报）。
  - 多群命中取文件序第一个——确定性由 `load_groups_dir` 排序保证，验收腿不依赖目录枚举时序。
- **驱动入口**：`strip_handoff_and_validate_public`（pub wrapper，判读零复制）+ lib.rs 探针 `seed_source_conversation`（真 `start_new_conversation` + 真 token setter）/ `strip_handoff_probe`。S18 腿：种 In 群（Claude+Codex）→ 同群 body 断言 `("请接手", Some(("Codex","验收交接群In")))`；跨群 Gemini 断言原文不剥离 + None；删群后降级断言空群名；腿尾删档零 residue。
- **验收证据（2026-12-01）**：默认回归 `RESULT summary: 175 lines, 0 failed` 含 `✓ S18 handoff group leg: 同群放行带群名、跨群不剥离走可见错误、无群降级空群名`（/tmp/gd_u11default.log、重构后复跑 /tmp/gd_u11default3.log 同判）；FACE `205 lines, 0 failed`（/tmp/gd_u11face2.log）；rustfmt 三文件零 diff（right_panel HEAD 存量误格式化已还原）；clippy 工作树 vs HEAD stash 对拍：error 数 28=28、告警类别差集全为「减少」方向（lib 258→255）、orchestration 唯一命中 `use regex` 冗余 import 为 HEAD 存量；groups/ 复核无验收交接群残留。
- **环境事实**：fork-lock 挂起复现一次（FACE 首跑卡 7 行），kill+codesign 前台重跑即过。
- **遗留**：用户侧触发入口（确认浮层起下一跳会话，plan §10 铁律「只提议不自动」）仍未接——属 U5 编排层而非校验层，需要 spawn 延后 + 页签待确认语义联动，单独一轮做。

## U12 任务详情展开 + 依赖边可视化（2026-12-01，第六轮）

- **目标**：U9 遗留「任务 detail/出边/环不可见」——任务档 frontmatter 一直携带 `detail` 与 `blocked_by`/`blocks` 双向边，但左栏任务卡只画标题+状态钮，被挡仅显示 blocker id 名字。本轮参考本地 panel 工程（会话详情可展开）与 orca（stablyai/orca，fleet 面板对任务间关系的显式呈现）补上这块。
- **写路径**（`app/src/ai/agent_group/mod.rs`）：新增 `dispatch_add_dependency` / `dispatch_remove_dependency`——整表加载 → `TaskBoard::add_dependency`（自环/未知 id 契约拒、幂等）→ **两端任务档都重写**（单边改一面正是增量替换必漏另一条的老坑）→ 整表回读自证双向边真的从载体里长出来，不符即报 `Carrier`，绝不静默半写。
- **UI**（`left_panel.rs`）：
  - 动作 `TaskToggleDetail(id)`（内存展开态 `task_expanded: RefCell<HashSet>`，不污染载体）、`TaskLinkBlock{blocker,blocked}`、`TaskUnlinkBlock`（接 dispatch_*，成功失效缓存、失败 warn 可见）。
  - 「详情/收起」按钮有 **has_more 闸**：detail 非空或确有出边/open_blockers 才画（无能力不画控件）；展开后画 detail 正文、「挡住 · {标题}」出边清单（无出边明示「未挡住任何任务」）、每条 open_blocker 配「解除 · {id}」行、同群其余任务配「设为挡住 · {标题}」候选行（`link_action_row` 共享 hover 样式）。
- **驱动入口**（`lib.rs`）：`task_seed_with_detail` / `task_link_probe` / `task_unlink_probe` / `task_edges_probe`（整表重读双向自证）/ `probe_task_expanded`。S19 腿：种群+两条带 detail 任务 → link 后断言 (true,true)、自环被契约拒（错误串非空）、TaskToggleDetail 往返 false→true→false、真实渲染成帧、unlink 后断言 (false,false)、删档零 residue。
- **验收证据（2026-12-01）**：默认回归 `RESULT summary: 178 lines, 0 failed` 含 `✓ S19 task detail leg: 边双向落盘可解、自环被拒、展开态往返、零 residue` + `S19 detail render` 两行（/tmp/gui_u12_default.log，rustfmt 重建后复跑 /tmp/gui_u12_fmt.log 同判）；FACE `208 lines, 0 failed`（/tmp/gui_u12_face.log）；rustfmt 四文件零 diff（right_panel HEAD 存量误格式化已还原）；clippy stash 对拍 error 28=28、warning 323=323 持平。
- **环境事实**：fork-lock 挂起复现两次（默认与 FACE 后台首跑各卡 7 行），kill -9 + codesign 重签后前台重跑即过。
- **遗留**：环检测仅靠契约层自环拒绝，多节点环的 UI 提示未做；orca 对照的 notifications/unread 已有 roster_unread 近似实现，quick-open、用量统计、worktree 并行 fleet 属新需求范畴，需单独确认。

### U12 复查修正（2026-12-01，第七轮）

- **同秒缓存洞**（真 bug）：建边/解边只动既有档的**内容**——mtime 秒粒度 + 文件数复原时 `tasks_cached` 指纹不变、名字差集也无动静，同秒连点会读到 stale 快照。修法：新增 `invalidate_tasks_cache`（只清任务板缓存并 notify），link/unlink 成功分支从「误调 roster 失效」改为显式任务板失效；探针侧 `tasks_cached_fresh(true)` 强制重读兜底。
- **S19 验收补强**：链路断言从「直调 dispatch 壳」升级为**真 UI 动作链**——经 `left_panel_action` 派发 `TaskLinkBlock{blocker,blocked}` / `TaskUnlinkBlock`（按钮→handler→dispatch 全链过一遍；首版曾把 blocker/blocked 传反，edges=(false,false) 当场暴露，方向已修）。元素级断言新增 `probe_task_card_lines`：走 cuteui_core 测试通道 `Element::debug_text_content`（构造期可用、不依赖 layout，零框架改动），对真实渲染函数体 `render_group_tasks` 的树核对「挡住 · / 被挡于 / 解除 · / 设为挡住 / detail 正文」各标记行数；展开锚定 A、收拢后改锚 B（入边行只在展开态画）。
- **驱动卫生**：删掉已无消费者的 `task_unlink_probe` 壳入口；种子 id 一律 Some-chaining + 非空过滤，杜绝 `"".contains("")` 型假通过。
- **验收证据（2026-12-01）**：默认回归 `RESULT summary: 178 lines, 0 failed` 两次（含 `✓ S19 task detail leg: …；动作链元素断言通过`）；FACE `208 lines, 0 failed`、PNG 13–15KB（/tmp/face_run3.log）；rustfmt 三文件零 diff（right_panel HEAD 存量误格式化已还原）；clippy stash 对拍 error 28=28、logic-bug 27=27、分类计数 diff 为空（warning 324 vs 323 为同行重复计数噪声）。
- **环境事实**：FACE 曾出现一轮 5 失败（脸区覆盖格 0、PNG 70B）——根因是残留挂起进程占数据目录致新实例 fork-lock、窗口未成帧，非代码回归；kill -9 + codesign 重签 + 前台重跑即恢复 208/0。

## U5 提议闸 + U20a 顶栏删搜索（2026-12-01，第八轮）

- **U5 目标**：plan §10 安全闸——群 HANDOFF 不再静默自动转发，改为左栏名单可见的「待确认交接」提案，用户点「确认交接」才投递。
- **U5 改动点**：
  - `orchestration_events.rs`：新增 `HandoffProposal` 实体与 record/take/snapshot/reset/pending_count 方法、`Proposed` 事件变体；HANDOFF 命中群路由时不再直投，落 pending 提案。
  - `send_message.rs`：`Proposed` 分支接上——消费提案并走既有 send 链完成投递（确认即发，不新建第二处发送真相）。
  - `left_panel.rs`：render() 采样 handoff_proposals 传入 render_roster，行内画「确认交接」钮（ConfirmHandoff 动作臂，needs_force_open=false 群）。
  - `history_model.rs`/`lib.rs`：fake route 探针 + init_probe_singletons 注册 OrchestrationEventService（顺序在 history model 之后）。
  - `gui_drive.rs`：S18b 腿——时序坑（rewired 判定必须先于 target_cid 捕获，否则路由拆除后探到 None）已修并注释固化。
- **U20a 目标**（用户原话：「左侧侧边角色agent列表上面的以前的搜索框还有别的图案 x号等，不要了」）：删 roster 顶栏搜索框；收起 X 保留（面板唯一收起入口，删净属 U20b 整体迁移范畴）。
- **U20a 改动点**（`left_panel.rs`）：`render_roster_header_controls` 移除搜索输入 ChildView 与 `LEFT_PANEL_BODY_ANCHOR_POSITION_ID` 锚点常量；＋ 按钮与收起钮保留。`roster_filter_editor` 字段/构造暂留（无渲染消费者，彻底删除归 U20b 迁移一并做，避免本 commit 夹带右栏未就绪的中间态）。过滤链真源不动：query 恒空 → needle 空 → 全量显示（推演依据 left_panel.rs:5387 `needle.is_empty()` 短路）。`set_roster_query_for_probe` 改走 `invalidate_roster_cache`（原 ctx.notify 依赖编辑器视图订阅链，视图摘除后失效标记仍必达）。
- **驱动断言同步**：S16 搜索锚点腿改为反向断言（`✓ S16 search-row removed`：锚点必须消失，证明删除真实生效）；FACE 隔离腿仍用 query 探针（过滤链是共享真源，验收标准未动）。
- **环境根治（fork-lock）**：本轮 macOS 26.7.1 (xzone malloc) 上 FACE/默认后台首跑必挂死实锤——主线程 `Workspace::new`→`set_locale_environment`→`setlocale`→malloc 等 fork-lock，background-executor 的 `LocalShellState` shell env 探测 `fork()`→`libSystem_atfork_prepare` 持锁互等（sample 栈双侧齐证）。修法两条：① `local_shell/mod.rs::new` 检测 `GUI_DRIVE_SHELL` 注入即跳过交互探测（仅 driver 路径，真实 app 零影响）；② `gui_drive.rs` main 收尾改 `std::process::exit(failed>0?1:0)`，不等运行时 join 卡死线程（结果已打印，退出码语义不变）。此后双套件背靠背连跑不再需要 pkill+重签仪式。
- **验收证据（2026-12-01）**：默认回归 `RESULT summary: 179 lines, 0 failed` 两次（/tmp/gd_default6.log、最终构建后复跑 /tmp/gd_default7.log），含 `✓ S16 search-row removed`、S18b 全腿；FACE `209 lines, 0 failed` 两次（/tmp/gd_face4.log、/tmp/gd_face5.log），n1..n5badge 脸区覆盖格 1/2/3/4/4 全中；rustfmt 七文件零 diff（right_panel.rs HEAD 存量 :1174 未触碰、已还原误格式化）；clippy stash 对拍 error 27=27 持平、warning 257 vs 256（+1 为 orchestration `use regex` 冗余 import，HEAD 存量行位移触发计数）。

## U20b 名单面板整体右置 + 展开收起图标换向（2026-12-01，第九轮）

- **目标**（用户原话：「master的左侧侧边栏要全部放到右边作为右侧的侧边栏」「侧边展开收起的图标要换一个方向」）：LeftPanelView（agent 群名单）不再出现在窗口左列，整体挂到 terminal 右侧；名单开关类图标方向随右置换向。
- **改动点**：
  - `view.rs`：`sync_panel_positions_from_config` tools_position 恒 `PanelPosition::Right`；vertical-tabs（render_panels）与 horizontal-tabs（render_banner_and_active_tab）两条渲染路径的左列循环跳过 ToolsPanel、右列显式挂 `ChildView(left_panel_view)`（开合闸 `left_panel_open` + mobile 排除不变）；`render_config_panel` 的 ToolsPanel 分支收口为 None（挂载单点化）。右栏目录钮 chevron 翻转：Directory 开着→ChevronLeft（朝内=可收起）、关着→ChevronRight（朝外=可展开）。
  - `left_panel.rs`：构造默认 `panel_position: Right`（drag bar 自动落 Left 侧，margin 自动 with_margin_left，无需另改）。
  - `right_panel.rs`：头行名单双箭头翻转——开=ChevronRightDouble（朝右扩）、关=ChevronLeftDouble（朝左缩）；新增 `roster_toolbelt_icon_for_probe`（与渲染同一映射源，零判读复制）。
- **验收坐标自适应（禁止篡改锚点的替代路径）**：拼脸脸区断言从写死像素格升级为**行锚点矩形 + 场景图片条带计数**——`render_roster_row` 加 SavePosition 行锚点（`left_panel:roster_row:{id}`），lib.rs 新增 `probe_scene_images_in_band`（真实 paint 产物几何核对，判据 min(成员数,4) 不变）；旧 `face_cell_coverage` 删除。新增两条真链腿：FACE `face panel side`（行 rect.x > 720，5 case 全过）+ 默认 `U20b toolbelt icon direction`（ToggleLeftPanel 真动作链往返，图标 关→开→关 三段断言）。
- **验收证据（2026-12-01）**：默认回归 `RESULT summary: 180 lines, 0 failed` 四次（迁移后首跑 d2、加图标腿 d3、rustfmt 重建 d4、clippy stash 往返复验 d5，日志 /tmp/gd_u20b_d*.log）；FACE `215 lines, 0 failed` 两次（f4/f5），`✓ face imgcount: n1..n5badge 脸区图片格 1/2/3/4/4`（行锚点 rect=(1218.6,82,210.4,78)，来源 /tmp/gd_u20b_f5.log）；PNG 像素对账：/tmp/face_n4.png 右带脸非黑 2228 vs 左带 80（PIL 回读，脸纹理确在右侧）；S16 add-button rect=(1218.6,39,28,28)（原 x≈11）点击腿仍全绿。rustfmt 五文件零 diff；clippy stash 对拍 error 27=27、warning 集合 diff 为空。
- **按授权自行决定的事项（M016）**：① roster 顶栏收起 X 保留未删——它是面板唯一收起入口，删净会让面板无法关闭，判定归后续「tab bar 统一收起钮」需求；依据=用户原话列举的是「搜索框还有别的图案 x号等」中顶栏装饰部分，收起功能本身仍需可达。② tab bar Menu 钮（竖排页签模式=Tabs panel 开关）未换向——该钮控制的是页签列（仍在左），与名单无关；若用户指的是它，回滚成本一行。③ GlobalSearch 视图随面板整体右置（「全部放到右边」字面执行）。④ wasm 移动端 overlay 方位未动（本体验收在 macOS 桌面）。

## U20c/U20d 清理 + U21 角色 model 表单入口（2026-12-02，第十轮）

- **U20c 目标**：删净 U20a 遗留的 `roster_filter_editor` 死字段（构造 + Edited 订阅 + 结构体字段，`left_panel.rs`）。渲染期过滤链（`roster_query` → needle 短路）不动；`set_roster_query_for_probe` 加 `#[cfg(feature = "gui_drive")]`（非 driver 构建无消费者，消除 dead_code 警告）。
- **U20d 结论（改判）**：「probe_group_members 走 AppContext 数据目录」不成立——全工程只有一个全局 `cute_core::paths::data_dir()`（无按 ctx 通道，seed 侧本就同源调用），headless 与真实 app 取数同径、无行为差异。收口为注释如实化（lib.rs:2565 起），不改取数逻辑。
- **U21 目标**（changes.md:225 遗留清单点名「`Role.model` 无表单入口」）：契约层 `model: Option<String>`（MODEL_NAME_MAX=120）+ 载体序列化（roles_file `model:` 键）+ 注入消费链均已有真值，补 UI 填入口。
- **U21 改动点**：
  - `contract.rs`：新增 `Role::set_model(Option<String>)`（None=清除；沿用现值语义由调用方控制；载体写侧换行/冒号校验不复制，落盘失败自会可见拒绝）。
  - `left_panel.rs`：新建/改名角色表单补「模型（可留空）」行（存量 `line_field` 法，插在描述与人设之间）；提交链新建=`NonEmpty→Some`、改名=留空沿用/set_model 契约失败可见拒；改名弹层预填现值；`clear_role_fields` 纳入新编辑器；探针 `probe_role_model_text`/`set_role_model_text`。
  - `lib.rs`：驱动包装 `set_role_model_form`/`probe_role_model_form`/`probe_role_model_on_disk`（磁盘档真值回读）。
  - `caps_check.rs`：3b 段 model 边界 6 用例（正常收/120 收/121 create 拒/121 set 拒且不换现值/None 清除）。
  - `gui_drive.rs`：两条真链腿——`U21 role model entry`（种无 model 角色 → OpenRename 预填空 → 写入 gpt-4o-mini → SubmitCreate → 磁盘回读 Some(Some(..))）+ `U21 role model keep-empty`（再开弹层预填保真 → 直接提交 → 现值不被清空）。注：新建流 SubmitCreate 被「必须先选 agent」闸拦（S6k 已证），验收走改名链形态覆盖同一 set/校验/落盘代码路径。
- **验收证据（2026-12-02）**：默认回归 `RESULT summary: 188 lines, 0 failed` 两次（/tmp/gd_u21_d1.log、清掉冗余 import 重建后复跑 /tmp/gd_u21_d2.log），FACE `223 lines, 0 failed` 两次（gd_u21_f1/f2）；`✓ U21 role model entry: 预填空 + 提交落盘：model=Some(Some("gpt-4o-mini"))`、`✓ U21 role model keep-empty: 预填保真 + 提交沿用现值`（gd_u21_d2.log）。caps_check 111 PASS / 0 FAIL EXIT=0（原 105 + 新 6）；clippy `-p cute_agent_group -- -D warnings` EXIT=0；rustfmt 五文件零 diff；clippy `-p cute --features gui_drive` stash 对拍 error 集合恒等（27=27）、warning 文本集合与基线 diff 为空。
- **按授权自行决定的事项（M016）**：① U20d 判定为「注释如实化」而非改逻辑——依据=全工程 data_dir 唯一全局函数、ctx 通道不存在，改签名属凭空造第二处真相；可怎么纠=若未来引入 per-app data_dir，探针随 seed 一起切。② model 行 placeholder 文案「模型名（可留空，如 gpt-4o）」自拟；可怎么纠=一行改字。③ 改名分支里模型「留空=沿用现值」对齐人设既有语义（用户没说清时的保守解读）；若要「留空=清除」改 set_model(None) 一行。

## U21b 角色 model 的 harness 消费可见提示（2026-12-02，第十轮补）

- **发现**：巡检确认 `Role.model` 在 app 侧零消费者——SDK 启动链的模型来自 CLI `--model`/配置文件（agent_sdk/mod.rs:354-403），harness 侧经 `ANTHROPIC_MODEL` env（driver/harness/mod.rs:409，仅 claude/openbot）。U21 只补了「填入口」，若不处理，「填了却没生效」成为新的静默风险（违反 R-3 降级必须可见）。
- **改动**（`app/src/ai/agent_group/persona.rs`，+29 行单文件）：`resolve` 命中带 model 的角色时按 harness 分支给可见说明——claude/openbot `log::info!`（随 ANTHROPIC_MODEL 生效）、其余 `log::warn!(model_notice)`（不消费、沿用现有模型设置）。通道判定 `channel_for_model` 与 `channel_for` 同表纪律（全仓唯一一份）；两条起会话路径共用 `resolve`，本地子 pane 零额外接线。
- **不做**：把 role.model 强行灌进 `merged_config.model_id`——那会越过「CLI --model > 文件」的既有优先级、且 qoder/codex/cursor 根本不读该 env，属于造第二处模型真相。若要「角色强制换模型」是独立需求（需拍优先级语义）。
- **验收证据（2026-12-02）**：实测默认套件 `188 lines, 0 failed` + FACE `223 lines, 0 failed`（/tmp/gd_u21e_d1.log、gd_u21e_f1.log，回归无破坏）；rustfmt --check EXIT=0；clippy stash 对拍 error 集合恒等、warning 文本集合 diff 为空。推演：种 model=gpt-4o-mini 的角色 → resolve(Claude) 走 info 分支、resolve(Qoder) 走 warn 分支（channel_for_model 表判据），无角色或 model 空均短路零 IO（既有结构未动）。

## U20e 布局改判回退 + U20f 右栏对称侧开钮（2026-12-02，第十一轮）

- **改判依据（用户原话）**：「完全搞错了，不是把现在的左侧放到右边」「是说的把以前的目标搞到右边」「另外就是侧开的按钮也要在右边有和左边一样」。U20b 把名单面板整体右置是误读；正确意图=**以前的目录内容**（ProjectExplorer 文件树）放右栏（该部分 U20a/U2b 已达成：Directory tab 挂共享 FileTreeView），**名单留左栏**，且右栏要有和左栏一样的侧开钮。
- **U20e 改动**（view.rs / left_panel.rs / right_panel.rs）：
  - `sync_panel_positions_from_config`：tools_position 恢复 chip 驱动（ToolsPanel∈left ⇒ Left）。
  - 两条渲染路径（render_panels / render_banner_and_active_tab）：删左列循环的 ToolsPanel skip 与右列显式挂载块。
  - `render_config_panel` ToolsPanel 臂恢复 master 形态（left_panel_open+非 mobile 才挂 LeftPanelView）。
  - `LeftPanelView` 构造默认 panel_position=Left（drag bar 自动回右侧）。
  - 右栏头行名单钮方向随回左翻正：开=ChevronLeftDouble（朝左收）、关=ChevronRightDouble；探针 `roster_toolbelt_icon_for_probe` 同步。
- **U20f 改动**（right_panel.rs / lib.rs）：`render_tab_header` 关闭钮左侧新增对称侧开钮（`render_side_toggle_button`，X 同款 icon_button_with_color 链）——开=ChevronRightDouble（朝右收）、关=ChevronLeftDouble（朝左扩），dispatch `WorkspaceAction::ToggleRightPanel`，tooltip 吃 `workspace:toggle_right_panel` 键位显示；收起后由 header 右栏按钮（ChevronLeft/Right）唤回，左右两侧均有入口。探针 `side_toggle_icon_for_probe` 与渲染共用映射源。
- **驱动腿**：`face panel side` 断言翻正（行锚点 x<720，实测 x=11）；`U20e toolbelt icon direction`（回左换向往返）；`U20f right side toggle`（先归一到关态再开→收→开三步，判定后恢复现场）；`U20e roster on left` + `U20e roster collapse`（收起判定读 pane group left_panel_open 真值——SavePosition 锚点在视图不挂载时返回陈旧矩形，不可作收起判据，此为本轮踩坑记录）。
- **验收证据（2026-12-02）**：默认套件 `197 lines, 0 failed`、FACE `232 lines, 0 failed`（rustfmt 后复跑各一次仍全绿）；clippy stash 对拍 warning/error 集合与基线 diff 为空（清掉一个自造 dead_code 后恒等）；构建 EXIT=0。推演：chip 配置默认 DEFAULT_LEFT 含 ToolsPanel ⇒ 两渲染路径都经 render_config_panel 挂左列、方位=Left、margin/dragbar 随 PanelPosition 自适应；mobile 与收起态维持不挂载闸。
- **按授权自行决定的事项（M016）**：① 「以前的目标搞到右边」中目录树部分判定已由 Directory tab 满足、不再动右栏目录——依据=右栏现挂共享 FileTreeView，若用户指的是别的落点可再调；② U20f 按钮 tooltip 文案「切换右侧面板」自拟，一行可改；③ 收起态判据从锚点矩形改为 pane-group 真值（锚点陈旧性是平台行为，非本次引入）。

## U22 身份色接页签徽标（2026-12-02，第十二轮）

- **目标**（U9 遗留清单点名「身份色未接页签/岛」）：竖排详情角色徽标此前恒为中性 sub 色——`Role.color`（八色单点）在页签层零消费。本轮接通：绑定能解析到角色档案时徽标文字吃档案 color；解析不到（群键/裸名/坏档）维持中性（R-3 不冒充档案）。
- **改动**：`vertical_tabs.rs::session_role_badge` 取色分支 + 新判读 `probe_session_role_color_index`（与徽标渲染同函数体判读，展示/驱动共用纪律）；`left_panel.rs::role_color_fill` 提为 `pub(crate)`（复用单一色表，不另写映射）；`lib.rs` 探针包装；S17 腿扩断言（命中=Blue 下标、群键/缺失=None），判据三态+色双维。
- **范围决策**：只接详情徽标一处最小可见面。「岛」（agent island）当前无逐会话角色绑定的落点，硬接需先造绑定→岛的传递链，属新需求范畴不做臆测实现。
- **验收证据（2026-12-02）**：默认套件 `197 lines, 0 failed` 含 `✓ S17 role badge leg: …身份色接页签（命中吃档案色、降级中性）`；FACE `232 lines, 0 failed`；rustfmt 四文件零 diff；clippy stash 对拍 warning/error 集合与基线恒等。推演：`::` 键且 lookup Found → 档案 color.index()；群键（含@）短路 None；裸名走 lookup（档案缺失 RoleLookup 非 Found → None），与文案判读分支结构一一对应。

## U22b chip 驱动负例腿 + 存量可见性修复（2026-12-02，第十二轮补测）

- **目标**（用户「继续测试」+「很多问题，好好自测」）：给 U20e「方位由 chip 配置驱动」补反向证据——此前只有 Default=左的正向断言，若有人把 tools_position 写死回 Left，套件不会报警。
- **改动**：`gui_drive.rs` 新腿 `U22b chip-driven side`——真 setter 链（`TabSettings::handle→set_value`，与 header_toolbar_editor 同款）把 ToolsPanel 翻到 right → 回读 `panel_position_for_probe`=Right → 恢复 Default → 回左；三步全过才算 ✓。配套驱动面：`lib.rs::set_chip_selection_for_probe`（setter+显式同步，headless 无平台事件回调）、`view.rs::sync_panel_positions_for_probe`/`left_panel_view_for_probe`、`left_panel.rs::panel_position_for_probe`。
- **顺带修的存量缺陷**：本轮 clippy 文本集合对拍暴露 `LeftPanelView::update_coding_panel_enablement` 为 `pub` 但参数类型 `CodingPanelEnablementState` 是 `pub(crate)`（private_interfaces 告警，Warp 初始提交遗留、local_fs 关闭时才会报出）——方法唯一调用方在 crate 内（view.rs:15876/15899），收为 `pub(crate)` 即修。计数集对拍曾误判该告警为基线已有（同类别行挤掉计数行），改用文本集合 diff 后暴露真相：**计数对比不可靠，必须比文本集合**。
- **验收证据（2026-12-02）**：默认套件 `202 lines, 0 failed` 含 `✓ U22b chip-driven side: 名单方位随 chip 翻转：Default=左 → Custom(right)=右 → 恢复=左`；FACE `237 lines, 0 failed`；caps_check 111 PASS/0 FAIL EXIT=0；rustfmt 四文件零 diff；clippy warning/error **文本集合**与基线恒等（修前多一条 private_interfaces，修后归零）。

## U23 双渲染路径一致性 + U23b 侧开钮真实点击链（2026-12-02，第十三轮）

- **目标**（用户「继续自测」）：U20e/U20f 的既有腿都跑在默认（竖排）路径上；横排 tab 模式走 `render_banner_and_active_tab` 另一条渲染循环，名单左置是否同样成立没有证据。另 U20f 右栏侧开钮只验过图标映射与动作 dispatch，没验过「点击命中→状态翻转」的真实事件链。
- **改动**：
  - `lib.rs::set_use_vertical_tabs_for_probe`——真 setter（TabSettings::handle→use_vertical_tabs.set_value）切横/竖排，headless 无平台回调也可驱动。
  - `gui_drive.rs` 新腿 `U23 dual-path roster left`：横排→渲染→`left_panel:add_button` 锚点 x<720；竖排→渲染→同断言；结束恢复原 vt 配置。实测两侧 x=11。
  - `right_panel.rs`：`RIGHT_PANEL_SIDE_TOGGLE_POSITION_ID` 锚点常量 + `render_side_toggle_button` 用 SavePosition 包钮（驱动定位合成点击用）；`is_right_panel_open_for_probe`（视图真值回读）。
  - `gui_drive.rs` 新腿 `U23b side toggle click`：确保右栏开 → 取钮矩形中心 `probe_click`（MouseMoved→Down→Up 合成事件）→ 再渲染 → 断言收起生效 → dispatch ToggleRightPanel 回开 → 断言恢复。
- **踩坑记录（第二次坐实锚点陈旧性）**：U23b 首版以「收起后锚点消失」为判据，实测失败（`anchor_gone=false`）——右栏收起后视图不再挂载，`probe_element_rect` 仍返回陈旧矩形。这与 U20e roster collapse 是同一平台行为。修正：**状态判定一律走真值**（`probe_right_panel_open` 读 RightPanelView 内部 `right_panel_open`），锚点仅作点击定位用，不作存在性判据。
- **验收证据（2026-12-02）**：默认套件 `214 lines, 0 failed`，含 `✓ U23 dual-path roster left: 横排 x=11 / 竖排 x=11 均左置` 与 `✓ U23b side toggle click: 点击收起生效（视图真值）；header 链回开后状态恢复`；FACE `249 lines, 0 failed`；caps_check 111 PASS/0 FAIL；rustfmt 三文件零 diff 后复跑两套件仍全绿；clippy warning/error 文本集合与基线恒等（comm diff 双向为空）。推演：两条渲染循环同源读 `config.left_items()/right_items()` 并同调 `render_config_panel`，ToolsPanel 臂不依赖 tab 布局模式，故横/竖一致是结构性的；合成点击经 on_click 处理器派发同一 ToggleRightPanel，与直派腿共用动作落点。
- **按授权自行决定的事项（M016）**：① U23b 放弃「锚点消失」断言、改视图真值——依据=平台既有陈旧行为（两次独立踩坑佐证），非弱化验收（点击致收起的效果仍由真值+回开往返双重坐实）；② `probe_right_panel_open` 走 lib.rs 包装而非公开 right_panel 模块——依据=该模块私有是存量封装，不为测试破窗。

## U24 任务卡按钮 hit-test 结构腿（2026-12-02，第十四轮）

- **目标**（用户「继续检查，自测」）：S19 展开链路此前只有 `probe_task_card_lines` 的行数级文本断言（详情/推进/候选各命中几行），没有元素级几何覆盖——「按钮在元素树里确实存在、且位于 dispatch 事件能到达的层级」缺证据。本轮补一条 hit-test 结构腿。
- **改动**：
  - `cuteui_core/elements/mod.rs`：Element trait 新增 `probe_visit_children`（cfg test-util），容器把访问者转发给全部子元素，与 `dispatch_event` 的子级遍历同集合；叶子默认空。
  - `flex/mod.rs`（Flex/Shrinkable/Expanded）、`container.rs`（Container）、`hoverable.rs`（Hoverable）各自实现该遍历。
  - `left_panel.rs`：`visit_task_buttons`——按 needle「{标题}\n{按钮}」找 debug 文本命中的**最浅**元素（父行命中、再深不命中的即钮所在层）；`probe_task_button_rect` 对 `render_group_tasks` **新建**树跑下探，命中后取该层 origin/size。
  - `lib.rs`：`gui_drive_probe::probe_task_button_rect` 包装（视图读锁 + Appearance::as_ref）。
  - `gui_drive.rs` S19 块：探针插在**展开态采样点**（card_on 之后、toggle_back 之前，gid+exp1==true 门控），矩形退化（w/h≤0）判 fail，构造期 None 如实写入通过文案。
- **踩坑记录**：
  - **缓存 paint 树文本通道为空**（本轮新发现）：首版经 `presenter.rendered_views` 借 paint 后的树跑下探，实测 root_len=0——重渲染时 builder 闭包（Hoverable builders）不会对缓存树重跑，`debug_text_content` 拿不到内容。pivot 为对 `render_group_tasks` 现场新建的树跑断言；EventContext 的两个 `probe_rendered_view[_mut]` 借出器随之删除（死代码不留）。
  - **探针时序错位**：第二版探针误放在 del_a/del_b 清理之后，fresh 树渲染的是「这个群还没有任务」空态 → needle miss。修正：搬到展开态采样点（任务尚存且 A 已展开）。
  - **构造期无 layout**：probe 时点元素树未经 layout pass，`origin()/size()` 返回 None 属环境事实（hit-test 几何需 paint 后场景）。本轮判定为结构性覆盖腿：needle 命中链路与层级是断言主体，矩形作附加信息如实上报，不造假坐标。
- **验收证据（2026-12-02）**：默认套件 `214 lines, 0 failed`，含 `✓ S19 task detail leg: …动作链元素断言通过；构造期无 layout，矩形未取到`；FACE `249 lines, 0 failed`；caps_check 111 PASS/0 FAIL；app 侧三文件 rustfmt --edition 2021 零 diff（cuteui_core 存量本就不符 rustfmt，diff 全在未触碰行，不夹带格式 churn）；clippy warning/error 文本集合与 stash 重建基线恒等（comm 双向为空）。推演：`probe_visit_children` 逐容器实现与其 `dispatch_event` 同源取子集合（Flex children / Container·Hoverable single child / Shrinkable·Expanded single child），真实点击能到达的钮层级，下探必命中；needle「标题\n按钮」由 title_row Flex 的文本拼接顺序保证唯一性（同群内标题唯一由种子约束）。
- **按授权自行决定的事项（M016）**：① 几何断言降级为「构造期 None 如实上报、退化矩形判 fail」——依据=layout pass 只在 paint 周期发生，headless probe 时点无法取得真值矩形，非弱化验收（命中链路与层级覆盖仍是硬断言）；可怎么纠=后续若加 post-paint probe 通道可升级为 Some 断言。② 删除 `probe_rendered_view[_mut]`——依据=pivot 后无人调用，死代码不留。

## U25 任务卡按钮 post-paint 锚点几何腿（2026-12-02，第十五轮）

- **目标**（用户「继续检查自测」）：U24 遗留的「post-paint probe 通道升级」在本轮落地——任务卡按钮的存在性此前只能靠结构粗筛（文本通道盲区），本轮给步进钮/展开钮挂 SavePosition 锚点，用 paint 后矩形坐实「按钮真的渲染进了场景」，并补一个已完成态 seed（负例配对）。
- **改动**：
  - `left_panel.rs`：`TASK_BUTTON_ANCHOR_PREFIX` + `anchor_task_button`（gui_drive 下把每个任务卡按钮包一层 `SavePosition(id = prefix + "{task_id}:{word}")`）；`render_group_tasks` 的 step_btn/detail_btn 各接一次；`ButtonProbeRect` 类型别名收编复杂元组返回；`probe_task_button_rect` 改判「标题行独立成对」（`detail_pair_hit`）+ 步进占位下探；新增 `detail_pair_hit` 说明注释。
  - `lib.rs`：`gui_drive_probe::probe_task_button_rect` 返回值改为 `(结构命中, Option<矩形>)`；新增 `task_button_anchor_id(task_id, word)` 驱动侧锚点 id 拼接（与渲染层共用前缀常量，判读零复制）；新增 `task_seed_completed(group_id, title)`——走 `dispatch_create` + `dispatch_set_status(Completed)` 真实写路径造已完成态 seed。
  - `gui_drive.rs` S19 块：seed C（完成态）入种；折叠态采样 `pos_detail`(A·详情)/`pos_reopen`(C·重开)/`neg_detail_c`(C·详情负例) + post-paint 锚点 `anchor_detail`/`anchor_reopen`；`TaskStatusStep` C→pending 真实 dispatch → 新帧后旧「重开」锚点 rect==旧值（陈旧性口径同 U23b：存在性不靠锚点消失）；再展开 A 采 `anchor_push`（推进钮 h>0 坐实步进往返后钮字面已换）。toggle 状态机 reconcile：U25 采样后显式 re_expand→既有 toggle_back 收起，保证主链 exp2/card_off 仍落收起态。
- **关键发现（本轮坐实）**：
  - **`Flex::debug_text_content` 连接符按轴分裂**（flex/mod.rs:539-555）：Vertical 用 `\n`、其余用空格——Horizontal 行内标题与钮在同一行以空格相连，跨行 needle「{标题}\n{按钮}」在 Flex::row 里永不成立。U24 的结构腿能过是因为命中的是 Vertical 层的行分隔，不是同行配对。
  - **Hoverable builder 闭包构造期不执行**（U24 已疑、本轮定论）：钮字面（详情/收起/推进/完成/重开、解除 · /设为挡住 · ）一律不进文本通道 → 结构探针无法区分「按钮在场」与「按钮缺席」。`detail_pair_hit` 对步进钮恒 false（步词本身是被排除项），故 `pos_push` 从断言里摘除、`let _ = pos_push;` 留观测；正负例区分全部交给 post-paint 锚点矩形（h>0=builder 已执行并绘制；w≈0=纯 Text 钮无背景占位属正常）。
  - card_off 的 unlink 计数同理恒 0（link_action_row label 走 builder）→ off_ok 改用 `blocked_names==1` 坐实入边行在场。
- **验收证据（2026-12-02）**：默认套件 `222 lines, 0 failed`，含 `✓ S19 task detail leg: …U25 配对(详情/重开命中·C无详情钮负例·推进步进往返·锚点几何 203,1076,0x13)`；FACE `257 lines, 0 failed`；caps_check 111 PASS/0 FAIL（连续两次干净目录幂等通过）；app 侧三文件 rustfmt --edition 2021 零 diff；clippy 逐条计数集合与 stash 重建的同 feature 基线恒等（diff 空，顺带清零本轮引入的 noop-clone×2、useless as_ref、unused pair、borrowed-box 未遂）。推演：锚点 id 由渲染层与驱动层共用同一前缀常量 + `{task_id}:{word}`，同任务不同状态的钮天然异 key；步进往返走真实 `LeftPanelAction::TaskStatusStep` handler（dispatch_set_status 落盘+回读自证），新帧重渲染必然重挂新字面锚点——陈旧 rect 与新 rect 各自独立取证，不存在内存态冒充。residue：`[验收]` 种子在 groups/roles/tasks 三载体 grep 为空。
- **按授权自行决定的事项（M016）**：① `pos_push` 结构位摘出断言——依据=builder 闭包盲区为本轮实测坐实的框架事实（非本次改动引入），保留会恒假误伤；存在性判据换成更强的 post-paint 锚点几何，非弱化验收；可怎么纠=若未来让 debug 通道穿透 builder 可恢复双判据。② seed C 的清理走 delete 腿 + 档路径兜底双保险。③ clippy 基线重建为同 feature 口径（`--features gui_drive`，lib-only）——原基线漏了 feature，对比不公平；方法学更严。

## T1 右上主题切换钮（2026-12-02，第十六轮）

- **目标**（用户原话「右上角或者右下角搞一个按钮图标可以切换主题色」+「参考panel的非黑色主题」+「我只是说了一个加一个可以切换主题色的，其他的没说」）：在 header toolbar 右上角新增**唯一一个**一键切主题色按钮，在「panel 的非黑色主题（Light）」与暗面基线之间往返；严格不夹带其他 UI（不加弹框、不加多主题轮播、不改既有面板）。
- **落点选型**：走既有可配置 header toolbar 基建（`HeaderToolbarItemKind`），而非新造浮层——横排 tab（view.rs:~18135）与竖排 tab（:~17978）两条渲染路径都经 `add_configurable_right_side_tab_bar_controls` 消费 `DEFAULT_RIGHT`，编辑器经 `all_items()`+`is_supported()` 自动收录新变体，chip 身份是 kind 的 serde JSON，无需改任何 exhaustive match。
- **改动**：
  - `action.rs`：新增 `WorkspaceAction::ToggleThemeLightDark`，并登记进 `should_save_app_state_on_action`（写设置需落盘）。
  - `header_toolbar_item.rs`：新增 `HeaderToolbarItemKind::ThemeToggle`（label "Theme Toggle"、`Icon::Lightbulb`、`is_supported→true`、入 `all_items()`）；`DEFAULT_RIGHT` 由 `&[]` 改为 `&[Self::ThemeToggle]`（用户直接诉求：右上角默认露出）。
  - `util.rs`：`WorkspaceMouseStates` 增 `theme_toggle: MouseStateHandle`。
  - `view.rs`：`THEME_TOGGLE_BUTTON_POSITION_ID` 锚点常量；`is_light_theme`（按生效主题 background 实际亮度判定，渐变取中点、阈值 128，不用不可靠的 Details 标签）；`theme_toggle_target`（跟随系统关→在 Light↔Dark 两极按当前明暗取另一极；开→翻 `selected_system_themes` 对应侧、不动 `theme_kind` 以免被 OS 联动覆盖）；`render_theme_toggle_button`（款式复用 `render_tab_bar_icon_button`，图标随明暗在 Lightbulb/LightbulbFilled 间翻转，SavePosition 包壳供驱动定位）；`ToggleThemeLightDark` handler 臂（写 ThemeSettings → AppearanceManager 订阅 → set_theme 全量重绘，无需重建窗口）；`render_header_toolbar_button`/`render_config_panel` 两处 match 补 `ThemeToggle` 分支。
  - `gui_drive.rs`：新增 **T1 验收腿**（三段判据）+ 把 U25 里此前算而未用的 `toggle_out` 接进 `u25_ok` 作折叠前置（收紧非放宽）。
- **关键发现**：
  - **写设置即全量重绘**：`Setting::set_value` → GroupChangedEvent → `AppearanceManager.refresh_theme_state` → `Appearance::set_theme`（内部 `invalidate_all_views` + 发 `ThemeChanged`），切主题不需要重建窗口——这是本钮能「点一下就换肤」的机制底座。
  - **明暗判定不能信 Details 标签**：自定义主题的 `Details::{Lighter,Darker}` 对配色正确性无保证，改以 background 的实际 RGB 亮度为准（`Fill::into_solid` 取渐变中点）。
  - **跟随系统语义下不能直写 theme_kind**：`use_system_theme=true` 时 `active_theme_kind` 由 OS 联动推导，写 `theme_kind` 不反映到生效值——故该分支改翻 `selected_system_themes.{light,dark}` 对应侧。
- **验收证据（2026-12-02）**：默认套件 `225 lines, 0 failed`，含 `✓ T1 theme toggle button: 锚点在场(rect=Some((1407.0, 1.0, 24.0, 34.0)))；往返 Dark->Light->Dark；点击命中翻转`（x≈1407 坐实右上角位、h=34 坐实真渲染进场景、dispatch 往返 active_theme_kind 确实翻转且复原、合成点击命中同样触发）；FACE `260 lines, 0 failed`，同腿 ✓；caps_check 111 PASS/0 FAIL；app 侧五文件 rustfmt --edition 2021 零 diff；clippy 逐条计数集合与 stash 重建的同 feature 基线恒等（diff 空，清零本轮引入的 ref-to-ref warning）。推演：T1 腿先强制 `use_system_theme=false` 隔离 theme_kind 直写路径再恢复现场，判据不受 OS 联动噪声干扰；三段各独立取证（锚点几何 / dispatch 逻辑链 / hit-test 点击链），任一断链即 fail。
- **自测补强（第十七轮 · T1b 双路径覆盖）**：审计发现主腿只跑在默认（横排 tab）态，竖排 `render_panels` 是另一条独立挂载链未实测——虽代码上二者共用 `add_configurable_right_side_tab_bar_controls`→`DEFAULT_RIGHT`→`render_header_toolbar_button(ThemeToggle)`，但「共用」是推演不是实测（U20e/U23 教训：两条路径曾各漏一处回退）。补 **T1b 腿**：切 `use_vertical_tabs=true` 重建一帧，探针取 `workspace:theme_toggle_button` 锚点矩形断言 h>0，出腿恢复原值。实测默认套件升至 `228 lines, 0 failed`、FACE `263 lines, 0 failed`，均含 `✓ T1b theme toggle vertical path: 竖排下钮锚点在场 rect=(1407,1,24,34)`；rustfmt/clippy/caps 复跑全绿（clippy diff 空、caps 111/0）。至此主题钮在横排+竖排两条渲染链的存在性均有 post-paint 几何实测背书。
- **按授权自行决定的事项（M016）**：① 「panel 的非黑色主题」解读为内置 `Light` 主题（bg=纯白、onboarding 四主题里的唯一非黑者）作为亮面对端——依据=用户原话指「非黑色」而 Light 正是非黑基准；可怎么纠=若指的是 Phenomenon/Adeberry 某具体非黑款，改 `theme_toggle_target` 亮面落点即可。② `DEFAULT_RIGHT` 从空改为露出主题钮——依据=用户明确要「右上角有按钮」，非默认露出则需手动进编辑器添加、达不到诉求；可怎么纠=用户可在 Edit toolbar 里移除。③ 图标选 `Lightbulb`/`LightbulbFilled`——依据=icon 目录无 Sun/Moon/Palette，灯泡最贴「明暗切换」语义；可怎么纠=换 `PaintBrush`/`SwitchHorizontal01`。④ 严格守住「其他没说」：未加弹框、未加多主题轮播、未动竖排底部控制条，仅一个 header 图标钮。

## T1c 换肤像素证据腿（2026-12-02，第十八轮）

- **目标**（用户原话「都没用cwork-test进行自测吗」）：T1/T1b 只证了「锚点在场 + 状态翻转」，没有像素级证据坐实「场景背景皮肤真的换了」。补应用侧 scene rasterizer PNG 像素腿。
- **cwork-test 桌面链路 BLOCKED（如实记录）**：本机 Peekaboo 桥 socket 缺失 + 屏幕录制/辅助功能/事件合成三项 TCC 权限未授予；技能规则禁止 agent 代办权限或自动起应用。**本轮像素证据是应用侧真实产物（scene rasterizer 合成的 PNG），不是平台截图**，不能冒充 cwork-test 完整通过。人工前置：给 peekaboo host 授予屏幕录制+辅助功能权限并拉起桥后，可跑 `cwork-opt`/`cwork-test` 桌面腿替换本替代证据。
- **改动**：
  - `gui_drive.rs` T1c 块：画布钉成 1440×900（`set_test_window_size_for_probe` + `set_and_cache_window_bounds` 双 API——后者供 dump_scene_png 取画布尺寸，测试平台开窗不填该缓存）；三帧（dark/light/dark2）各 render→dump PNG→按 `probe_root_bg_fill` 同帧真值（主题背景×窗口透明度，blend_over 同式）数像素。判据：flip=亮帧亮底px>CANVAS/4 且暗底px<CANVAS/100 且暗帧亮底px>CANVAS/4；revert=复原帧现期望色计数回落至暗帧水平±1%（双向可逆，非卡亮态）。
  - `lib.rs`：`probe_ensure_appearance_manager`——headless probe init 不跑 settings::init 的订阅接线（init_probe_singletons 注释自证），按真实链 appearance.rs:43 同式补挂 ThemeSettings→refresh_theme_state→invalidate_all_views 订阅，在 T1 块首早于任何 set_value 挂载，验的是应用同款联动而非绕过它。另加取证探针 `probe_theme_sub_count`/`AM_SUB_ENTER_COUNT`（fail 行输出，区分「没挂上」「没触发」）。
  - `cuteui_core/app.rs`：`subscription_count_for_model`（只读诊断方法，headless 测试面）。
  - dispatch 后显式 `probe_flush_effects`：headless 无平台帧循环兜底 flush，dispatch/update 收尾投递受 pending_flushes 嵌套门控，取数前必须排空（S6o 已知问题的驱动侧标准收口）。
- **关键发现**：
  - **回调内 force_drain 是有害的**：曾在订阅回调里排空 effects，结果整轮 effects 滞留、回调延迟约 1 秒集中触发（时间线取证：6 次 refresh entry 全聚在 raw 读取之后、kind 全错）——emit_event 处理中重入排空把队列搅乱。删掉后由驱动侧 dispatch 后显式 flush，两态同步到位。
  - **零尺寸画布恢复会洗掉后续段锚点**：T1c 出腿曾把窗口恢复零尺寸并重建帧，position cache 的 SavePosition 只在 render 期写，零尺寸下 roster 行锚点被清 → FACE 段 10 项假失败。改为画布保持 1440×900（基线运行本就全程该尺寸，口径一致），face 段恢复全绿。
- **验收证据（2026-12-02）**：默认套件 `230 lines, 0 failed`、RASTER `235 lines, 0 failed`、FACE `265 lines, 0 failed`，三套均含 `✓ T1c theme repaint pixel evidence: 根底色 [0,0,0](a255)↔[255,255,255](a255)→复原[0,0,0](a255)：亮底px 暗=1266292/亮=1253956/复原=1266584，暗底px 亮帧=36`（≈87% 画布面积命中期望合成色；残留 36px 为面板描边抗锯齿）；PNG 实物 /tmp/theme_{dark,light,dark2}.png。caps_check 111 PASS/0 FAIL；rustfmt --edition 2021 零 diff；clippy 逐条文本集合与基线 worktree（f4143338a，同 feature）恒等（diff 空）。推演：像素取自 build_scene 后 presenter 缓存的真实 Scene 合成产物，期望色取自同帧 `get_terminal_background_fill` 同式真值（非主题裸色），判据对透明度合成正确建模；往返三帧证明 flip 与 revert 双向都过像素闸。
- **按授权自行决定的事项（M016）**：① 像素腿降级为应用侧 scene rasterizer 产物——依据=cwork-test macOS 链路 BLOCKED（权限+桥，agent 无权代办），验收锚点「换肤有像素证据」仍由真实渲染产物满足，报告明示非平台截图；可怎么纠=授权补齐后跑 Peekaboo 桌面腿对照。② 订阅补挂放 T1 块首（早于任何 set_value）——依据=T1 现场恢复写回 kind0 时若链未接，Appearance 会被旧值覆盖；曾试 T1c 块内补挂，两次挂载使同一事件双回调嵌套刷新、复原腿失效，单点挂载是唯一干净形态。③ 出腿不再恢复零尺寸画布——依据=基线（无 T1c 块）运行全程保持 1440×900，恢复反而洗掉后续段依赖的布局锚点（实测回归坐实）；可怎么纠=若未来 face 段自带画布管理可再议。

## T1d 跟随系统分支缺陷修复 + headless 投递时序收口（2026-12-02，第十九轮）

- **目标**：T1 审计发现 `ToggleThemeLightDark` 的「跟随系统开启」分支从未被任何驱动腿实测——验收锚点「主题钮可切换主题色」在该态下是否成立无证据。补 T1d 腿覆盖 `use_system_theme=true` 路径。
- **抓出的两个真缺陷**：
  - **业务缺陷（view.rs ToggleThemeLightDark 臂）**：跟随系统开时按 `is_light_theme(active)` 判亮暗侧、却把换极目标写进另一侧槽位，且 respect 判定异常时表现为走 Off 分支直写 `theme_kind`（会被 OS 联动覆盖）。修法：以 `ctx.system_theme()` 取当前生效槽（测试平台恒 Light → light 槽），目标取该槽现值的对端（亮面→Dark、暗面→Light），只写生效槽、不动 `theme_kind`；自定义主题不猜配对（判定以槽位现值而非 background 亮度启发式之外不再叠推断）。
  - **驱动时序缺陷（gui_drive.rs T1b）**：T1b 写竖排设置后事件滞留跨帧——竖排帧实际画的是旧布局，还原 vt0 的 TabSettings 事件拖到 T1c 首次 flush 才刷 Appearance，导致 dark 帧陈旧（root 白/黑错位）。修法：**夹心时序**——写设置与 render 之间必须 `probe_flush_effects` + `invalidate_all_views`；出腿恢复 vt0 后同样夹心。T1d 各 dispatch 后同式排空。
- **T1d 判据（两段式断言）**：① dispatch 后 `selected_system_themes.light` 换极（Light→Dark）且 `dark` 侧与 `theme_kind` 未被污染；② 二次 dispatch 复原回原两极（`after2 == sel0`）。现场兜底：进腿记录 `sel0`/`sys0`，出腿恢复三字段原值。
- **验收证据（2026-12-02）**：默认套件 `231 lines, 0 failed`、RASTER `236 lines, 0 failed`、FACE `266 lines, 0 failed`，三套均含 `✓ T1d theme toggle system path: 跟随系统下 light 侧换极 Light->Dark->Light，dark 侧与 theme_kind 未动；二次点击复原`；T1c 像素腿在三套中保持全绿（修 T1d 后曾现 dark 帧陈旧，由 T1b 夹心时序修复消解）。caps_check 111 PASS/0 FAIL；rustfmt 零 diff；clippy 逐条集合与基线 worktree 恒等（diff 空）。推演：`set_value` 先 write_to_preferences 再 emit（macros.rs:345），flush 投递 → AppearanceManager.refresh_theme_state → derived_theme_kind 在 On 态按 system_theme 取 selected 对应槽（theme.rs:77），故写对槽即换肤、写错槽即失灵——T1d 断言精确压在「写哪个槽」这一点上。
- **按授权自行决定的事项（M016）**：① T1d 用行为断言而非像素断言——依据=跟随系统态的像素腿需再钉一帧且判据与 T1c 同构（连带的效果已由 T1c 证明），本腿职责是坐实「换极写对槽」这一缺陷点；可怎么纠=需要时可再加跟随系统态像素帧。② 修复取「只写生效槽」而非「同时写两极」——依据=OS 联动下非生效槽不该被用户点击改动，双写会让 OS 切暗时出现未经用户意图的翻转；可怎么纠=若产品要「一次点击两极同换」改一行构造即可。③ 夹心时序固化为驱动标准口径（写设置→flush→invalidate→render）——依据=headless 无平台帧循环兜底 flush，事件滞留已被两次实测坐实（T1c fired 回归、T1b 陈旧帧）；后续所有驱动腿沿用。

## 合并 master（2026-12-07，轮次：合并 + 两项回归收口）

**动作**：`8107411ff` 把 master 的 6 个提交（`99f47b94b`…`84cf7dd77`）并进本分支。冲突
**逐个手工判定，不再用 `-X ours/theirs`**——上次 `e301f649f` 用 `-X theirs` 的代价见 `ab65b3dc8`。

### 冲突判定明细（6 文件）

| 文件 | 判定 | 依据 |
|---|---|---|
| `app/Cargo.toml` | 取 master 的 `[[bin]] gui_drive` 注释；`[features] gui_drive` 两侧等价 → **删重复键** | 重复键让 cargo 直接 `error: duplicate key`，manifest 加载失败 |
| `crates/panelui_core/src/elements/mod.rs`、`hoverable.rs` | 纯新增 → **取并集**（`probe_element_kind` / `probe_hover_state_ptr`） | HEAD 侧该 hunk 为空，master 侧只加 trait 默认实现与两处实现 |
| `app/src/terminal/view/tab_metadata.rs` | **取 master**：改名改走 `bound_agent_session_id` 单点真源；托管会话分支补 `return Durable` | HEAD 侧那份是旧签名 `Result<(), String>` 时代的形态，留着会静默退回 `DisplayOnly` |
| `app/src/lib.rs` | **取并集**：本分支 121 个 probe 全留，master 的「三处修复验收面」整块接在后面 | 逐名查重实测无重定义（`pub fn` 去重计数 = 0） |
| `app/src/bin/gui_drive.rs`（add/add） | 以**本分支那份为基底**，接 master 的 `run_master_fix_legs`(L1–L4)；S2/S12 两条腿取 master 版 | 两侧都验真动作链；master 把 S17 抽成 `leg_scene_raster`，与本分支 run_steps 末尾内联段同源等价 → **不重复接**，避免同一断言两份计数 |
| `crates/panelui_core/src/elements/flex/mod.rs` | 删自动合并造成的 `probe_visit_children` **重复定义**（E0201） | 同 impl 块内两份同体函数 |

### 回归一（P0，`e301f649f` 遗留，本轮抓出并修复）

**`SessionRoleModel` 的生产侧单例注册被那次 `-X theirs` 吃掉，probe 侧那份还活着。**

- 取证：`git show e301f649f^1:app/src/lib.rs` 的 **1382** 行有 `ctx.add_singleton_model(ai::agent_group::bindings::SessionRoleModel::new);`，
  合并后全仓只剩 `gui_drive_probe::init_probe_singletons` 里那一处（1 个命中，位置在 probe 模块内）。
- 后果：`SingletonEntity::handle/as_ref` 对未注册类型是直接 panic
  （`panelui_core/src/core/entity.rs:47` → `core/app.rs:4658` `Cannot get singleton model of type … that was never registered`），
  而生产调用点**无闸门**：`ai/agent_sdk/driver.rs:548`（每次 `AgentDriver::new`）、
  `pane_group/pane/terminal_pane.rs:462`（每次 `DetachType::Closed`）、`:1777`、`:1427`、`:1715`、
  `workspace/view/left_panel.rs:2776`/`:2841`、`vertical_tabs.rs:6338`/`:6357`。
  → **gui_drive 231 行全绿，真实 app 一跑 agent 或关页签就崩**。
- 修法：新增 `lib.rs::register_agent_group_singletons(ctx)`，**生产 `initialize_app` 与 probe `init_probe_singletons` 同调一处**，
  两侧不可能再各写一份而漂移。（踩点记录两条：① probe 模块里必须写 `crate::register_agent_group_singletons`，
  漏 `crate::` 会 E0425；② **别把后台任务的 exit code 当 cargo 的**——本轮我一开始按
  「任务通知 exit 0」判定 check 通过，实际 `cargo check` 与 `cargo build` 都报了 E0425，
  是日志里 `EXIT=` 那行才是命令自己的退出码。判据必须读日志里的 EXIT，不接受壳层的 0。）
- 顺带把同类漂移扫了一遍：把 `e301f649f^1` 里所有含
  `agent_group|roster|persona|handoff|Seat|TaskBoard|role_for|SessionRoleModel` 的 1005 行代码逐行归一化
  （cute→panel）后在现树里回查，**只有这 1 行真丢**。其余"缺失"项经核为刻意删除
  （`213215ce4` 删 SeatBoard 死层、`b283da1c4` 删 seal 换色通路与 FNV 现造身份色）。

### 回归二（资产，2026-06-23 起就坏，本轮抓出）

**`app/assets/bundled/svg/trae.svg` 里有两个 `<svg>` 根元素**：`f43cb1feb` 建的是 24×24 单色 T，
`3ef7af476`「更新图标设计」把 180×180 渐变圆**追加**在后面而没删旧的 → usvg 一直报
`SVG data parsing failed cause unknown token at 15:1`，`elements/icon.rs:113` 只落一条 WARN。
后果：**Trae 的左栏品牌脸从来没画出来过**（其余 3 个资产单根、可解析，全目录扫过只有这 1 个坏）。

- 修法：只留 24×24 单色那份。理由是它合本仓管线口径——`brand_face` 是
  「形状取 `CLIAgent::icon()`、**颜色由角色身份色染**」（`left_panel.rs` `brand_face`/`render_role_face`），
  自带 indigo 渐变的版本与染色管线冲突。可怎么纠=若要回到 180×180 渐变观感，删另一段即可（一行资产改动，真机点验后定）。
- **闸门补强**（这条能永久挡住同类）：`panelui_core::image_cache::probe_svg_parses`（test-util 门）
  用与生产同一份 `usvg::Options` 只问「能不能解析」，接进 U26b 腿的第二道判据。
  为什么不能只靠存在性或像素：文件非空证明不了可解析；而 headless 单帧资产恒 `Loading`，像素证明不了已画。


### FACE 拼脸腿：本轮从「恒红」查到两层真因，还剩一层

`face imgcount` 5 条恒红（n1..n5badge）。分层取证：

1. **第一层（本轮已修）：探针数错了容器。** 脸自 2026-12-06 起走 `elements::Icon`，
   `Scene::draw_icon` 把图元放进 **`layer.icons`**（`scene.rs:637`），而
   `probe_scene_images_in_band` 只数 **`layer.images`** → 恒 0。旧 seal PNG 时代数的是 images，
   所以 Nov 30 前这条是绿的；Dec 6 换口径后 **FACE 没再跑过**，红到本轮才暴露。
   修法：探针改名 `probe_scene_faces_in_band`，计数改为 `images ∪ icons`；并把「首帧恒 Loading」
   的异步问题改成「最多 12 轮 重渲→成帧→采样，帧间让出 40ms」，轮数写进断言行。
2. **第二层（顺带抓出，已修）：`trae.svg` 资产写坏**（见「回归二」）。修后面板里不再有
   `Unable to render svg` 告警，U26b 腿升级为「实存 + 非空 + **可被生产同款 usvg 解析**」并转绿 ✓。
3. **第三层（未结，下一轮）**：12 轮成帧后**整幅画面有 9 个图元，而验收条带内仍是 0**。
   即「画是画了，但不在采的那块」。条带取自行锚点 `rect=(258,82,214.4×78)` → 采样 x∈[257,328]，
   而左栏本体在 `x=1..249`（同帧 dump 的 `L2 [1.0,36.0 248.0x863.0]`）——**行锚点的 x 落在面板外**，
   这个锚点记的是谁、脸格子真在哪，需要一轮带坐标 dump 的排查，不是把断言放宽就能收工。
   判据保持原样（宁红不改），已列「待用户点验」第 1 条。

### 闸口证据（2026-12-07，退出码均直读，未接管道）

```
cargo check -p panel --features gui_drive --all-targets   EXIT=0（0 error）
cargo build  -p panel --bin gui_drive --features gui_drive EXIT=0
caps_check <空临时目录>                                    通过 105 项 / 失败 0 项  EXIT=0
                                                            （111→105 是 213215ce4 删 SeatBoard 断言，非本轮）
gui_drive 默认套件   RESULT summary: 257 lines, 0 failed   RUN_EXIT=0   （合并前基线 231，+26 = master L1–L4 腿与 S2/S12 归一）
gui_drive RASTER     RESULT summary: 262 lines, 0 failed   RUN_EXIT=0   （基线 236）
gui_drive FACE       RESULT summary: 302 lines, **5 failed**  RUN_EXIT=1 （基线 266/0）——见下「FACE 拼脸腿」
隔离核对：PANEL_DATA_PROFILE + HOME=/tmp/panel_test_home_20261207 双隔离，
  合成会话档与 override json 全落在隔离 HOME 下，真实 `~/.panel*` 与
  `~/Library/Application Support/dev.panel.Panel*` 本轮零写入（mtime 复核）。
  ⚠️ 顺带发现：`PANEL_DATA_PROFILE` 只搬 `state_dir`，**`data_dir()/agent_group`
  仍落在 `$HOME/.panel-oss/`**（本轮靠 HOME 覆盖才没污染真实数据）——与
  `gui_drive.rs` 头部「data_dir 一起挪走」的说法不符，记为待查。
rustfmt：本分支基底文件 gui_drive.rs 22 个 hunk、master 那份 17 个、合并后 22 个 →
  未新增违规（两侧存量债务的并集）；elements/{mod,hoverable,flex} 与 lib.rs 新增行零 diff。
```

### 待用户点验 / 待查清单（不自签 ✓）

1. **真机像素**：左栏 4 个品牌脸是否真画出来（TCC 屏幕录制仍未授权，peekaboo 无桥 socket；
   headless 单帧资产恒 `Loading`，本轮把 face 条带改成最多 12 轮重渲取证，仍不能替代肉眼）。
2. **Trae 图标观感**：本轮取 24×24 单色 T（与染色管线一致）；180×180 渐变圆被弃用，需肉眼裁定。
3. `cute agent run --role X` 的真实端到端（烧额度 + 真实写操作），仍未执行。
4. U3b 的「主面板绑定→关标签→撤销→spawn 孙辈，角色仍在」活测。
5. `PANEL_DATA_PROFILE` 是否应把 `data_dir()/agent_group` 一并挪走（见上）。

### 审计发现的融合缺口（事实核对后留存，供下一单元取用）

以下每条都在现树里逐个 grep 核对过调用点，不是抄文档：

| 能力 | 真实状态 | 证据 |
|---|---|---|
| 角色 CRUD / 群 CRUD / 成员增删 | 已接真 UI | `left_panel.rs:2435`→`Role::create:1762`→`write_role_file`；群 `:1796`/`:2471`/`:2970` |
| 任务板渲染 + 依赖边 | 已接（被挡于/挡住/设为挡住） | `left_panel.rs:3734`、`:3964`、`:4006`、`:4020` |
| **无 @ 路由（D1）** | **代码里不存在** | 全仓唯一的地址解析是 `panel_agent_group/src/persona.rs:167` `resolve_agent_addresses`：token 直命中→名单里的归一化名先到先得→报错；**无 `@` 解析、无「最近活跃→第一个成员」、无广播**。`changes.md:8` 说 D1 已采用且落在「单个路由函数」——该函数不存在，`plan.md:73` 仍列待拍板 |
| **接力 1 跳封顶** | **未实现** | `HandoffProposal`（`orchestration_events.rs:121`）无 hop/depth 字段；`app/src`+`crates` 里 `hop|depth_limit|A2A_DEPTH` 零命中。实际边界=每跳都要人点一次确认 |
| **HANDOFF 确认后起下一跳** | 只投递、不起会话 | `left_panel.rs:2627` `confirm_handoff` 只写进**已活着**的会话（`:2659`），`:2625` 注释自陈「这里**不**起新进程」；plan §10 第 1 条未满足 |
| **任务写回闭环（U8）** | 生产者不可达 | `mod.rs:328` 以 `task.assignee` 为硬闸门，而 `assignee` **生产侧零写入**（只有 `lib.rs:3300`/`gui_drive.rs:2826` 造数）→ 真实会话状态变化永远落不进任务档 |
| **角色行→带角色的会话** | 断链 | `left_panel.rs:2899` `create_new_session_for_role` 只发 `CreateSessionForAgent(agent_key)`（角色名被 `split("::")` 丢掉）→ `view.rs:4199` `add_terminal_tab_for_agent` 往 PTY 写**裸 `command_prefix`**，既不带 `--role` 也不记绑定 |
| **绑定键命名空间** | 两种格式混存 | 同一张 `SessionRoleModel` 里既有 `{agent}::{role}`（`left_panel.rs:2826`）又有 `{group}@{cwd末段}`（`:2756`）；显示层各自判别（`vertical_tabs.rs:6297`/`:6341`），**继承层不判别**——把原样键喂给 `lookup_role`（按 `role.name` 逐字匹配，`mod.rs:105`）必然「找不到角色」 |
| `Role.magpie_route` / `Role.builtin` | 有表单无消费者 | 写入 `left_panel.rs:2455`/`:1769`、落盘 `roles_file.rs:25`/`:131`，`app/src`+`crates` 里**零读取** |
| `Role.model` | 只发提示不生效 | `app/agent_group/persona.rs:70` 仅 log/warn；`harness_model_env_vars` 的两个喂值点（`driver.rs:507`、`local_harness_launch.rs:333`）都不接它 |
| `sync_agent_groups` | 纯空转 | `persistence/sqlite.rs:3497` 每次 `save_app` 把群档 load 后原样重写，自身注释「目前只做加载即落盘」 |
| Seat/SeatBoard | 类型层已清干净 | `struct Seat|SeatBoard|demote_seats_of_role` 零命中，只剩注释与 `seat_base()` 这类**词汇债**（`left_panel.rs:4292`） |
| `agent_group_panes` 表 | 仍在，未复用未删 | `persistence/src/schema.rs:72`、`model.rs:12`/`:682`、`sqlite.rs:1140` 整表删 |

## 头像口径改回 + 合并残留清理（2026-12-08，轮次：round 6）

### 一、用户口径纠正：角色头像与群头像 = **应用图标换色**

用户原话（第三次说同一件事）：**「角色头像和群头像用应用图标，只是改不同颜色」**。
同一口径的历史两次：2026-11-15「角色头像为什么不用给你的应用的图，改颜色呢，你自己做的不好看」、
2026-11-20「不是给你应用图标了吗，照着应用图标一样换换颜色」（后者落在 panel-bk
`src/app/agentAvatar.ts` 的头注释里）。

**「后来不知为什么不对」的两个真因，都实测定位到了：**

1. **`b283da1c4`（2026-12-06）把「应用图标」读成了「品牌图标」**，将左栏头像整条换成
   Claude/Codex/Qoder/Trae 的厂商 SVG，并删掉换色剪影通路。本轮改回；品牌 logo 只保留在
   **选 agent** 的位置（agent 挑选行、坐下流程、页签 agent 图标）——那里回答「这是哪个 CLI」。
2. **资产本身从一开始就不是 bk 产物**：我们自制的 8 张 `seal-*.png` 与 bk
   `src/assets/avatars/ghost-*.png` **8/8 字节不同**，右下角带白色弧边（肉眼可见），
   违反本仓 2026-12-05 起的图标口径「直取 bk 产物、不重采样、不加处理」。
   → 八张全部逐字节替换，并删掉 `seal-claude.png`/`seal-qoder.png`（coral/azure 的重复拷贝，
   agent→色本该是代码表而不是第二份资产）。新增 `script/verify_role_faces.py`（纯标准库，
   查实存 / 128×128 / sha256 清单 / 反向拦住重复资产复活）。

**落点**（`app/src/workspace/view/left_panel.rs`，全部单点化）：
`role_face_seal(RoleColor)` 八臂表 · `seal_face`（角色行）· `seal_cell`（群格，按资产原始
尺寸等比 + 底对齐，沿用 `eebcf2aca` 的失真修法）· `identity_display_color(agent_key, role)`
（角色档案色优先，无角色按 bk 同规则：claude→Red、qoder→Blue，其余稳定散列）。
`render_member_chip` 的圆点原来内联写了一份且拿 `display_name()` 当散列输入，与群格不同源
（同一成员两处两色），已并入同一函数、同一键原文。

**验收**：新增 **U26c role face seal assets** 腿——八条路径取自**生产表**
（`probe_role_face_seals`），腿里不抄文件名；判据 = 实存 + IHDR 128×128 + 两两不同。
U26 腿的断言文案原写「seal 换色通路已删」，与实现相反，已改为写明本腿只管选 agent 的行。

### 二、上一轮 FACE 五条红的第三层，随本轮自动消解

`face imgcount` n1..n4 现在 **1 轮成帧即达标**（1/2/3/4）。也就是说上一轮留下的
「整幅 9 个图元、条带 0 个」不是坐标错，而是两件事叠加：头像走 `elements::Icon` 时图元进
`layer.icons`（探针只数 `layer.images`）**且** 该路径在 headless 首帧恒 `AssetState::Loading`。
头像回到 `Image` 元素后两个问题一起消失。**判据未放宽过**，全程靠改实现而不是改断言。

### 三、cwork-rust 完成度闸抓出的合并残留（7 处重复 `use`）

按技能要求跑 `bash ~/.claude/skills/cwork-rust/scripts/rust-check.sh done .`，
`cargo check --workspace --all-targets --all-features` 报 E0252。三基线对照实测：
**只存在于本分支**（master `84cf7dd77` 与本分支开工前 `213215ce4` 都干净），
即历次合并（`e301f649f` 的 `-X theirs` / `ab65b3dc8` 的找回）留下的，与本轮
`flex/mod.rs` 那份重复 `probe_visit_children`（E0201）同类。

为什么长期看不见——全在编译面盲区：`panel_completer/*/v2.rs`、`input_classifier/src/onnx/*`、
`lsp/examples/rust-lsp` 在 **feature 门**后；`computer_use/src/linux/wayland/mod.rs` 是
**Linux 专属模块**，macOS 不参与编译（平台维度盲区，同 `panel-rename-landmines` 记的 paths.rs）。
已清 7 处；`cargo check -p panel_completer / -p lsp / -p input_classifier --all-targets
--all-features` 均 EXIT=0；Linux 那处**未机验**（本机无 linux target）。

### 四、闸口证据（2026-12-08，退出码直读）

```
cargo check -p panel --features gui_drive --all-targets        EXIT=0
caps_check <空临时目录>                                         通过 105 / 失败 0  EXIT=0
gui_drive 默认   RESULT summary: 258 lines, 0 failed            RUN_EXIT=0
gui_drive RASTER RESULT summary: 263 lines, 0 failed            RUN_EXIT=0
gui_drive FACE   RESULT summary: 303 lines, 0 failed            RUN_EXIT=0
python3 script/verify_role_faces.py                             EXIT=0
rustfmt left_panel.rs：改动前 5 个存量 hunk / 改动后 5 个，新增函数零 diff
rust-check.sh done .：RC=1，剩余项全部是**存量债**（clippy unwrap/todo/unimplemented 计数、
  --no-default-features 组合）——见下「未验证面」，不因本轮引入。
```

### 五、未验证面（沉默即谎报）

1. **真机肉眼点验头像观感**：TCC 无录屏权限，八张换色图标在 46px / 22.5px 格子里的实际效果
   （尤其群格底对齐裁切）仍需用户看一眼。这是本轮唯一无法自证的一条。
2. `computer_use/src/linux/wayland/mod.rs` 的修复未经编译验证（无 linux target）。
3. `rust-check.sh done` 仍 RC=1：`unimplemented!/todo!` 29 处、`unwrap/expect` 1870 处、
   unsafe 411 行 vs SAFETY 注释 52 处、clippy `-D warnings` 大面积存量红——**均为改造前既有**，
   本轮没有新增（rustfmt/clippy 按文件+行号范围过滤核对）。要不要单开一个「静态债」单元，请用户定。
4. `--no-default-features` 组合编译不过：未逐 feature 显式矩阵验证（`cargo hack --feature-powerset`
   未跑），该面**未机验**。

## 头像↔应用图标同源 + 两道新闸（2026-12-08，轮次：round 7）

用户原话（本轮四条，全部照录）：
「参考panel-bk和开源的orca继续的做升级」/「用cwork-do完成，用cwork-rust写」/
「master分支合并进当前分支，有冲突，优先使用master的」/
「**角色agent的头像使用应用的图标，这是改颜色，记得你之前有段时间这个是对的，你可以参考下panel-bk**」（同一口径第四次）。

### 一、两条与既有说法相反的事实

**1. 「把 master 并进来」今天已无 merge 可做，但确实有一处被历次合并吃掉了。**
`git log --oneline HEAD..master` 为空、`git merge-base --is-ancestor master HEAD` = YES，
且 origin 上根本没有 master 分支（`git ls-remote --heads origin` 只有 `main`、本特性分支、dependabot）。
round 5（`8107411ff`）已并完。**「优先用 master」在这棵树上唯一的真实落点是一个二进制**：
`app/channels/panel/icon/Panel.icns` —— 本分支 `ff5c9946…`/719107B，master `377b6017…`/3082570B
（后者正是 `c7ae8e5d6`「应用图标统一换成 panel-bk 那款」的产物，而 `c7ae8e5d6` **不在 HEAD 的祖先里**，
它是通过 master 进来的；`e301f649f` 那次「冲突以 master 为准」在二进制上并没有真的以 master 为准）。

**2. 头像与 Dock 图标从来没同时成立过（这才是「之前对、后来不对」的一半）。**
像素量出来的（`script/png_identity.py`，128×128 最近邻网格）：

| 对象 | alpha 覆盖 | 主色相 | 与 `appicon.png` 轮廓 IoU |
|---|---|---|---|
| 本分支旧 `Panel.icns`（ic10） | **1.000（整幅不透明=带底板）** | **190°（青蓝）** | **0.6254** |
| master 的 `Panel.icns`（ic10，已恢复） | 0.625 | 25°（品牌橙） | **1.0000** |
| `app/assets/bundled/png/appicon.png` | 0.625 | 25° | — |
| 八张 `seal-*.png` | 0.617 | 7°…325° 八档 | **0.9707** |

即：`no-padding/` 七档、`AppIcon.icon/Assets/4-2.png`（md5 `011af52b…` 与 `appicon.png` 全等）、
八张 seal 早已是 panel-bk 那只幽灵，**唯独 macOS 打包真正用的 `Panel.icns` 是上一代旧图**。
资产链条本身今天可自证：`appicon.png` 与 bk `buildResources/icon.png` md5 全等
（`011af52b321e01df4e03bf65e333fd60`），而 bk `scripts/gen-avatars.mjs:23/216-226` 确认
`ghost-<色>.png` 就是把这张母图**只转色相**（`HUES` 八档 delta，amber 的 delta=0）再 `sips` 降到 128。

### 二、为什么这种退化的闸门一个都不响（本轮真正修的是这个）

| 既有闸 | 为什么放行 |
|---|---|
| `script/generate_icons.py --verify` | `REQUIRED` 只含 `no-padding/*.png` + `icon.ico`，**不含 icns**（旧 `:46`） |
| `script/panel_icon.sh:85-91` | 比的是「bundle 里的 `AppIcon.icns` == canonical `Panel.icns`」，canonical 自己就是旧的 → 必然相等 |
| `script/verify_role_faces.py` | 只比 头像 ↔ bk 字节，不比 头像 ↔ **应用图标** 是否同一张图 |
| `gui_drive` U26c 腿 | 只核「实存 / IHDR 128×128 / 两两不同」，且八条路径取自生产表 `probe_role_face_seals` 本身（`gui_drive.rs:3159`），映射整体写反照绿 |

**头像口径从来没有一道闸把它和「应用图标」钉在一起，全靠肉眼 —— 这就是它反复回退的机制。**

### 三、做了什么（本轮零 `.rs` 改动，故不需编译闸；见下）

1. `git checkout master -- app/channels/panel/icon/Panel.icns`（恢复 master 那份，md5 与 master 全等）。
2. 新增 `script/png_identity.py`（**纯标准库**）：PNG 解码（8/16-bit、五种 filter 全还原，
   16-bit 取每样本高字节降位，与 bk 生成脚本同口径）、alpha 轮廓（最近邻 128 网格 —— 不用插值，
   否则阈值随缩放算法漂移就不可复现）、中位主色相（环量，取中位数不取均值：350° 与 10° 的均值是 180°）、
   `.icns` 容器条目遍历。阈值 `IOU_MIN_SAME_ART=0.95` 的实测依据写在文件头（同源 0.9707 / 换图 0.6254）。
3. `script/generate_icons.py` 新增 `check_mac_icns()` 并接进 `verify()`：icns 最大 PNG 档必须 ≥512、
   且与 `appicon.png` 轮廓同源；另钉 `AppIcon.icon/Assets/4-2.png == appicon.png` 逐字节。
4. `script/verify_role_faces.py` 新增 `check_homology()`：八张 seal 轮廓与应用图标同源；
   `amber` 档色相必须等于母图（bk `HUES` 里 amber delta=0）；其余七档必须偏离母图且八档两两相差 ≥12°。

### 四、闸口证据（正向 + 反向对照都做了，退出码直读）

```
python3 script/generate_icons.py --verify
  恢复前 → error: Panel.icns 的 ic10 档与 appicon.png 不是同一张图：轮廓 IoU=0.6254（阈值 0.95…）
           图标校验失败：1 处不一致                                RC≠0  ← 反向对照，证明这道闸会咬
  恢复后 → 图标校验通过：6 个渠道 × 8 个文件，与 canonical 逐字节一致   RC=0
python3 script/verify_role_faces.py
  → OK: 8 张头像资产与 panel-bk 产物逐字节一致（128x128），
        且轮廓与 appicon.png 同源、八档色相两两相差 ≥12°          RC=0
逐档实测：seal-amber/coral/sand/lime/teal/azure/violet/rose vs appicon  IoU 全 = 0.9707
  主色相 25/7/67/100/155/190/270/325°；与 amber 的环量色差 0/18/42/75/130/165/115/60°
  （amber=0° 正是 bk HUES delta=0 的那档，说明「换色」这一步真的只转了色相）
md5 app/channels/panel/icon/Panel.icns = 377b60171ae0642904073b4b60428176（与 master 逐字节一致）
```

### 五、上一轮写进文档的归因，有一条是错的，以本条为准

`40823c142` 的 commit message 与上一节「二」都写着「该路径在 headless 首帧恒 `AssetState::Loading`」。
**读代码证否**：`crates/panelui_core/src/assets/asset_cache.rs:288-323` —— `load_asset` 只对
`AssetSource::Async`（`:300`）与 `AssetSource::LocalFile`（`:325`）插 `loading()` 并异步装载；
`AssetSource::Bundled`（`:304-322`）是**同步**分支，成功即 `Loaded`、失败即 `Error`，**不存在 Loading 态**。
所以上一轮「条带 0 个图元」的真因只有一条：当时探针只数 `layer.images` 而头像走 `elements::Icon` 进
`layer.icons`。`gui_drive.rs` 那个「最多 12 轮重渲成帧」的循环对 bundled 资产是多余的（无害，
但它掩盖了「1 轮即达标」的真实原因）。这条纠正影响的是**归因**，不影响上一轮的结论与判据。

### 六、本轮未做 / 仍未验证（沉默即谎报）

1. **用户看到的还是旧产物** —— 这是「不对」的另一半，且与代码无关（实测取证）：
   - `/Applications/Panel.app/Contents/MacOS/panel` 构建于 **2026-12-07 16:11:33**，
     早于修复提交 `40823c142`（12-08 09:14）约 17 小时；
   - 那个二进制 `strings` 搜 `seal-coral`/`seal-amber` **0 命中**、`trae.svg` **3 命中**
     → 跑的是 `b283da1c4` 厂商 logo 那一版；同文件的 `x-close.svg` 能搜到，证明探针有效；
   - `ps` 显示本仓 Panel 自 **12-07 21:01** 起再没启动，12-08 15:47 起活着的是
     **`/Applications/Cute.app`（Electron，出自 `~/Study/gitea/cute`，`com.desk-mate.app`）**
     —— **必须先跟用户确认他说的是哪个窗口**，否则本轮所有修复都不解释他看到的现象；
   - 装载机制：`crates/panel_assets/src/lib.rs:7-10` 的 rust-embed（`folder = "../../app/assets"`）
     在 release 是**编译期内嵌**、debug（`debug_assertions`）走运行期读文件系统
     （`rust-embed-impl-8.7.2/src/lib.rs:47-51` / `:150-165`，`crates/panel_assets/Cargo.toml:20-23`
     只给 wasm 开了 `debug-embed`）→ **debug 包改图不重编就能看到新头像，所以 debug 观感不能当 release 产物正确的证据**；
   - 出包正解：`./script/macos/bundle --selfsign --nouniversal` → `target/release/Panel.app`，
     验产物 `strings -a target/release/Panel.app/Contents/MacOS/panel | grep -c "seal-coral"` 应为 1，
     再替换 `/Applications/Panel.app`。**本轮未执行**：`target/` 现为空（冷编译要几十分钟），
     且替换用户正在用的 App 属对外动作，等用户点头。
2. **6 处 Oz 编排头像不符合口径**（画的是「哈希色圆盘 + 首字母」，既非换色 seal 也非品牌 logo）：
   `app/src/ai/blocklist/agent_view/orchestration_pill_bar.rs:686`、`:706`、`:1353`、`:1355`，
   `app/src/ai/blocklist/usage/conversation_usage_view.rs:727`、`:730`；机制单一
   （`orchestration_pill_bar.rs:97 pill_avatar_color` + `:105 pill_initial` + `:2141 render_avatar_disc`）。
   它们是 Oz 云端编排的子 agent，不是 `panel_agent_group::Role` —— 要不要纳入「角色头像」口径，需用户裁定。
3. **一颗仍在仓里的地雷**：`app/scripts/gen-seals.mjs`（9923B，2026-11 那批「与 bk 8/8 字节不同、
   右下角带白弧边」自制产物的生成器）还在，且硬编码 `ROOT='/Users/caomunian/Study/cute'`、
   `SOURCE='/Users/caomunian/Study/panel/buildResources/icon.png'`（本仓无此文件，跑了必失败）。
   全仓无 build/CI 调用（只有 `left_panel.rs:4260` 一条注释提到），但**谁顺手跑一下就覆盖掉八张**。
   现在有 `verify_role_faces.py` 的 sha256 + 同源双闸兜着，但删掉它才是根治 —— 删文件属破坏性操作，待用户点头。
4. **欢迎页/开始页引用了不存在的资产**：`bundled/svg/panel-logo-neutral.svg` 被
   `app/src/pane_group/pane/welcome_view.rs:246` 与 `get_started_view.rs:211` 引用，但
   `app/assets/bundled/svg/` 里没有这个文件 → 按 `asset_cache.rs:320` 会落 `Error`，**静默不画**
   （bundled 路径无 `Loading` 态，所以也不会「等一下就有」）。
5. 与 panel-bk 渲染层的偏差（本轮只核对、未改）：已亲自复核两枚最要紧的——
   - `.group-face` 在 bk 是 `views.css:389-394` 的 **`object-fit: cover`**，
     而我们 `left_panel.rs:4427` 的注释写着「panel `.group-face`：无 `object-fit`」并据此实现成
     等比 + 底对齐（`seal_cell:4445-4449`）→ **注释与真值相反，n2/n3 的 22.5×46 长格会画小了**；
   - 座位行取色优先级：bk 是 `SidebarLists.tsx:709` 的 `agent.brandColor ?? role?.color`
     （brandColor 生产者 `electron/main/registry/agents.ts:82/97`，claude=orange、qoder=green），
     我们 `left_panel.rs:4510` 只用 `role.color`，不查 brandColor；
   其余（未读角标位置/配色、状态点尺寸、未知 agent 兜底散列的 32 位与裸 agentId、
   亮色档 `role_color_fill` 缺主题分支…**均来自本轮派出的只读审计，尚未逐条亲验**，
   动手前先按本节口径复核，不当既成事实用）；
6. 真机肉眼点验（46px 角色行、22.5px 群格、Dock 图标）：TCC 无录屏权限，仍需用户看一眼。
7. 本轮**没有任何 `.rs` 改动**（只动 1 个二进制资产 + 3 个 python 脚本 + 文档），
   故 `rust-check.sh done` 与 `gui_drive` 三套件**本轮未重跑**；`script/png_identity.py` 是新增
   纯标准库脚本，无 Rust 侧消费者。上一轮的闸口证据仍然有效（`changes.md` 上一节「四」）。
