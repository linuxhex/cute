# Panel 融合续跑

## 目标

让同一份 Panel 构建中的任务上下文、接单、完成、重派和中断恢复可用，并回归已融合的主题、头像和角色绑定。用户要求「用cwork-do完成，不要停止」。

## 验收标准

1. 任务从真实表单创建，多行上下文只到指定接手会话，正常接单和完成可落盘。
2. 已完成任务能重开。进行中任务可从详情退回待办，保留上下文并重新派工。旧派工回执零写入。
3. 冷启动读取归属，但拒绝没有本次握手的回执；真实 PTY 完成、主题菜单、群头像和角色绑定回归通过。
4. 记录被测产物与验证边界。原生窗口验收及全仓 Rust 检查单独记录。

## 当前状态

- 开发和验证工作区：`/Users/caomunian/orca/workspaces/panel/panel-combined-verification`。主融合分支工作区保留未提交改动。
- 已验证重开与重派、冷启动零写、真实 PTY 完成。见 `/tmp/panel-autotest-matrix.uuCpHQ`。
- 最新沙箱回归通过退回待办、依赖阻断、再次派工、旧回执拒绝、冷启动和真实 PTY。全套无头驱动 310 行，0 失败。证据保存在 `/tmp/panel-autotest-matrix.uuCpHQ/final-*`，报告见 `test-report.md`。
- 发现无头启动的「今日简报」会干扰回执测试，目前已限定它只在非无头模式运行。最终宿主和 PTY 场景均通过，日志无简报执行记录。
- 默认 Panel 类型检查通过。全仓 `cwork-rust` 退出 1，有格式、Clippy 和编译失败；单独捕获的全特性日志确认可选 `ort-sys` 构建脚本输出空的 `cargo:rustc-link-search=native=`，编译器拒绝空 `-L`。证据 `/tmp/panel-autotest-matrix.uuCpHQ/final-default-check.log`、`final-rust-done.log` 和 `final-all-features-detail.log:499`。
- 拒绝接单入口已在沙箱实点。非接收者无法拒绝，旧邀约不可接单，任务上下文保留并可重新派发。最新无头回归 310 行、0 失败，真实 PTY、冷启动和默认配置编译通过。证据为同一目录的 `decline-*`。
- 依赖编辑已改为锁内读取/校验/写入，并阻止新增循环依赖；已有环仍可解除。最新无头回归 270 行、0 失败，契约 105 项通过，冷启动/PTY/默认编译通过。证据为 `/tmp/panel-autotest-matrix.uuCpHQ/cycle4-*`。
- 任务卡详情、状态、接单、拒绝接单、退回待办均有应用侧真实点击链证据。菜单项仍为动作链回读，不能冒充原生点击。原生验收还需要可用的 Peekaboo 桥接 socket。
- **已把验证过的候选整体落到产品分支** `feature/20261120_panel_capabilities_merge`：36 个文件（含 `task_handoff` 模块、派工回执、依赖事务、启动修复、UI 三项）。产品分支两种配置（含/不含 `task_handoff`）均编译通过。合并后必须在产品分支重跑全套，证据目录 `/tmp/panel-product-matrix.*`。
- `script/macos/bundle` 的 `FEATURES` 已加 `task_handoff`（否则发布包没有转办），并给 DMG 打包加 `hdiutil` 兜底（`create-dmg` 的 rw 中间镜像在本机 /Volumes 上会报无剩余空间）。

## 尚存的交付边界

原生 macOS Peekaboo 缺桥接。转办仍为 `task_handoff` 特性。角色私有记忆、项目共享记忆与完整权限产品流程尚未交付。

## 第 N 轮续跑状态（2026-12-10 17:0x）

- 阶段：2/4 迭代循环；被测产物已换成产品分支 16:46:51 重建件，无头四腿（310/1/宿主/PTY）加契约 105 项全绿，见 `test-report.md` 同名新章节。
- **纠正一条错误结论**：原记「33 个改动文件无新增格式偏差」判据不成立（在 `/tmp` 副本跑 rustfmt，读不到根目录 `.rustfmt.toml`）。HEAD 游离工作树同判据重测后本轮实际新增 3 个格式债文件，已修；新增债现为 0。
- 用户反馈「现在就是很难用，而且现在差距太大了」。取证坐实根因不在功能实现：`/Applications/Panel.app`（12-09 12:04）对 `退回待办`/`选择主题模式` 均 0 命中，用户用的是旧包；今天 15:07 的 release 包含能力但比 16:40 改动旧且从未安装、从未原生验收。交付链路断在最后一米。
- 断点比「GUI 旧包」更深一层：`/Applications/Panel.app/Contents/Resources/bin` 在 `PATH` 里，`which -a panel` 只命中该目录的 121 字节 shim（exec 同包 `Contents/MacOS/panel`，12-09 12:04，`退回待办` 0 命中）。即终端里敲 `panel` 同样跑旧构建，CLI 腿和 GUI 腿一起停在最后一米。
- `task_handoff` 转正前置已做代码核查（未跑 cargo，构建占 target 锁）：`app/Cargo.toml` 的 `default` 共 130 项，确认**不含** `task_handoff`；仓库内 `tasks_file` 消费者 10 个文件中生产读者只走 `app/src/ai/agent_group/mod.rs`，解析只认 frontmatter，尾部 `# panel-dispatch:` 注释被旧读者忽略。写侧关键：`dispatch_set_status`（`mod.rs:197`，**无 cfg**）已改走 `dispatch::set_manual_status`，`Snapshot` 保留原始 `bytes`，故非 `task_handoff` 构建的回退待办/依赖编辑不会静默丢回执；`accept`/`decline` 在标记丢失时 `attribution=None` 直接拒（fail-closed）。仓库外无读者（`~/.qoder` 全量 grep 只命中会话日志）。残留风险仅「混用更旧构建重写同一共享任务目录」。
- 现有 4 条验收标准全是「能力可用 + 落盘正确」，**没有一条约束「用户上手能做完一件事」**，这是锚点偏窄，不是用户期望有问题。

## 验证口径变更（2026-12-10 17:2x，用户指令）

用户明确否决旧口径：「无头套件 310 行不要再用了，你之前测试的和实际使用的都不一样」「就真是的包，运行，只是在沙箱去操作去测试」。取证坐实这条批评成立：

- 发布包 features 串原为 `release_bundle,extern_plist,gui,task_handoff`，**不含 `gui_drive`**；310 行断言全跑在 `target/debug/gui_drive` 这个 debug 专用件上。被测产物与交付产物从来不是同一个二进制。
- 驱动逻辑在独立 bin（`app/Cargo.toml:48-50` → `app/src/bin/gui_drive.rs`），它确实构造真实 `Workspace::new`（`gui_drive.rs:644`），但 `panel` 本体只带锚点不带驱动，所以发布包**没有任何可编程入口**。
- 真包沙箱实测（`/tmp/panel-real-run.XjsX8j`）：`Contents/MacOS/panel`（17:18，148255080 字节）能在断网 + 隔离 HOME 下拉起并存活，建出空的 `.panel-oss`；`Library/Logs/panel.log` **0 行**；`--dump-debug-info` 输出 `Panel version: None`（发布件不报版本，用户无法自证用的是哪个构建）。也就是说：真包能跑，但既看不见也操作不了——这就是过去所有「全绿」与用户体感断裂的机制。

新口径（替换旧的行数为判据）：

1. 被测产物必须是**与交付同形态**的构建：`script/macos/bundle` 的 `FEATURES` 已加 `gui_drive`，配套 `cargo build --profile release --bin gui_drive` 用同一 features 串，驱动件与发布件同源同 profile。
2. 一律用 `/tmp/panel-p6/run-real.sh <用例名> [驱动参数]` 跑：沙箱断网 + 隔离 HOME + 记录驱动件与 app 件的 SHA-256/mtime/size + commit + 脏文件数 + features 行（`artifacts.txt`/`commit.txt`/`source-status.txt`/`features.txt`）。debug 件结论不再作为交付证据，只允许作为编译期快速回归。
3. `RESULT summary: N lines, M failed` 只是驱动件的回归护栏，**不构成「能用」的证据**；能用与否由真包窗口腿判定（截图 + 坐标点击 + 应用侧回读，需 Peekaboo 三项授权）。
4. 已知取舍：把 `gui_drive` 编进发布包会让交付件带上测试锚点元素。换来的是「测的就是发的」，本轮按用户选择保留，正式发版前需再决策是否剥离。

## 范围纠偏（2026-12-10 17:3x，用户两条指令）

1. **「不是增加座位，是增加角色 agent 和 agent 群」**——现有建模确实错了：`app/src/workspace/view/left_panel.rs:101` 的步骤②b 是「新建角色表单里『坐下并保存』，座位绑定到步骤①选中的 agent」，`changes.md:41` 的契约也是按座位容量写的（座位第 13 拒 / 同 `(agent,role)` 不重复占位 / 换角色 id 不变 / 删角色只降级不丢椅子）。也就是说今天的「新建角色」不是新增一个角色 agent 实体，而是往既有 agent 身上占一个座位；「新建群」同理是容器加座位。交付目标要改成：**能新增角色 agent 实体**（自带人设、可被复用、可起会话）**+ 能新增 agent 群**（多 agent 成群、群本身是一等实体），座位只是群里的一个附属概念。
2. **「还有很多二级页面的功能都没法使用」**——既往验收只盯主面板一条链，二级页面从没被系统性覆盖过。规模：`app/src/settings_view/` 39 个 `.rs`、全仓 `*modal*/*dialog*/*overlay*` 32 个 `.rs`（文件数≠页面数，需枚举成页面口径并给比例）。这条列为锚点第 8 条。

锚点补第 8 条：**二级页面可用性**——按页面口径枚举出全部二级页面/弹窗，逐页判定「能打开 / 能输入 / 能保存 / 保存后回读一致」四态，任一态不成立即为缺陷；未覆盖的页面必须显式记「未验证」，不许并入「通过」。

## 参照物已定位（2026-12-10 17:4x，用户指令「参考 panel / openbot / orca 是怎么完的」）

- **`/Users/caomunian/Study/panel-bk` 才是「已完成的那一份」**，且是 **Electron/TS 栈**（`electron/{main,ipc,preload}` + asar），不是同一套 Rust。它与我们共用文件约定（`collab/groupFile.ts` 明写「cute load_groups_dir 同口径」，落盘 `<dir>/<slug>--<id8>.md`，我们 Rust 侧任务档就是 `restart--coldtask.md` 这个形状）→ 它是前身实现，应当**照它的模型移植**，而不是继续自己发明。
- 高价值落点：`electron/main/collab/{groupFile.ts,store.ts,address.ts}`（群文件/存储/成员寻址）、`electron/main/registry/agents.ts`（agent 注册表 = 角色作为独立实体的最可能答案）、`electron/main/runtime.ts`、`electron/ipc/{contract.ts,channels.ts}`（**二级页面可操作面的完整清单来源**，可直接对照出我们缺了哪些页）。
- **Orca = Electron 成品**（`/Applications/Orca.app` 1.4.300，`app.asar` 26562587 字节；运行时数据 `~/Library/Application Support/orca/`）。坑：`Contents/MacOS/` 第一个可执行件是通知 helper，拿它 grep 中文会全 0 假阴性；asar 解包工具未装，需用 node 直接解析 asar 头部 JSON 再按 offset/size 切片。
- **OpenBot 不是独立模型**：panel 侧它只是 claude 马甲（`app/src/pane_group/pane/local_harness_launch.rs:283-310`，靠 `CLAUDE_AGENT_SDK_CLIENT_APP=openbot` 标来源），参照价值仅在数据目录结构，不要深挖。
- 结论方向：既往三周走偏，是**在没有对齐前身模型的情况下重写了实体语义**——把「角色」降级成座位（`left_panel.rs:101`），把「群」降级成容器加座位。修复口径应以 panel-bk 的实体模型为准做移植对照，而非再补 UI 按钮。

## 我此前两处判断需要自我更正（17:5x，来自 `realpkg-audit` 反证）

1. **「发布包加 `gui_drive` = 测的就是发的」这句说过头了**。`gui_drive` 是独立 bin（`app/Cargo.toml:49-52`），打包只 `cargo bundle --bin panel`（`script/macos/bundle:185`），且驱动件在自己的进程里 `Workspace::new` 起 headless 后端，**从不接管用户那个 `.app`**。加 features 只会让发布件多带锚点元素，不产生可操作性。真窗口点击的唯一路径仍是系统授权。
2. **第一次打包被我 17:30 中止的代价已经落地**：那个 17:18 的包 `Contents/Resources/` 只剩 `Panel.icns`，缺 `settings_schema.json`/`bundled/`/`bin/panel`/DockTilePlugin/6 个 plist 键且未签名。第二次打包（`ba104ovr4`）必须先跑完再谈任何交付形态结论。

## 本轮 P0 修复清单（按证据直接可动，等 target 释放）

1. `app/src/workspace/view/left_panel.rs:1749` 存纯 uuid 与 `5288/5309` 按 `split("::")` 前缀读 agent 名口径不一致 → **UI 自建角色恒空态**（用户体感「新建了没用」的直接机制）。
2. 同文件 `2363` 的 `OpenCreate` 强制先 `PickAgent`、`5136` 弹层标题「添加座位」、`5810` 新建角色按钮埋在该流程内层 → 与用户「要新增角色 agent 实体」正面冲突，需拆成独立的建角色流程。
3. 群成员类型锁 `CLIAgent` 15 个厂商枚举且过滤 `Unknown`（`5612/5282`）→ 角色 agent 进不了群；`2972` 的「群 → 起一批角色」仍是 TODO（只给首个成员建一个会话）。
4. 事件路由 3 处 `no view handled it`（含 `LeftPanelRemoveGroupMember`），绿勾靠 `left_panel_direct` 旁路取得 → 断链本身要修，**且要先把这些空心断言改成真判据**。
5. 二级页面 5/61 无注册落地页（`app/src/settings_view/mod.rs:1741` 静默早退）+ 7 页侧栏无入口。
6. 发布件 `-V` 报 `<unknown>`、默认 `panel.log` 0 行、release 忽略 `PANEL_DATA_PROFILE`（`app/src/state.rs:98-104`）——这三条让「用户到底在用哪个构建」不可自证，是本次三周错位没被早发现的原因之一。
7. `changes.md:41` 的座位类闸口证据作废（`Seat/SeatBoard/SEAT_LIMIT` 已于 12-06 删除，`contract.rs:409-424`），caps 需按现存实体重跑。

## 参照模型已产出，转入移植而非自研（2026-12-10 17:5x，agent `reference-model`）

`/tmp/panel-p6/reference-model.md`（212 行）结论，逐条改写本轮方向：

- **角色是独立实体**：panel-bk `roles.json` 一张表，主键 `r+sha256(name:at).slice(0,16)`（`store.ts:544`），与 agent 无关；六档内置靠 `seeded` 标记只种一次不回填（`store.ts:125-168/287-306`）；会话只带 `roleId`+`roleName` 快照，正文由主进程注入（`runtime.ts:1165-1184`）。**`grep seat electron/ipc/contract.ts` 零命中**——座位纯属渲染层 localStorage（`UiStore.tsx:164-197`），不进契约。用户那句「不是增加座位」由此被字面证实：我们把座位写进了契约与创建流程，参照工程里它压根不是领域概念。
- **群是数据不是进程**：`GroupWire{id,name,threadId,cwd,members[{agentId}]}`（`store.ts:34-45`），成员是 agentId（既非角色也非会话），归属判据是 realpath 规范化后的 `cwd`（`runtime.ts:1013-1019`）；接力靠 `[[HANDOFF member=…]]` + `hop: 0..1` 双闸（`runtime.ts:711/731`）。
- **完整流程 9 步 / 53 条 IPC 通道**：建角色→建群→加成员→群内发消息→建任务→连依赖→派工→完成→退回归档。我们只覆盖到「建群/建任务/派工/完成」，**「群内发消息」与部分派工入口整环节缺失**。
- **可操作面数量对比**：panel-bk 协作面 67 点 / 13 个二级面 / 6 视图；Rust 侧 34 点（且 `task_handoff` 默认关）/ 3 面 / 2 视图 = **1:1.97、1:4.3、1:3**。这就是「差距太大」的量化答案，不是感觉问题。
- **最严重的三处差异**：① `storage.rs` 的 JSON 真相层整套未接线（app 侧零引用），md 目录反成真相，而 `lib.rs:23-25` 自家规矩明文禁止「名字→文件名」映射、三个 `*_file.rs` 正在这么干，`left_panel.rs:1854` 自承同名会静默覆盖既有群；② `roles_file.rs:274` 把 id 截成 8 字写盘、读回原样采纳（32 字 uuid 一次编辑即断链），而 `groups_file.rs` 写全量——同仓两载体互斥；③ 群归属无 cwd 判定，改成反扫成员表 `.find()`（`orchestration_events.rs:1546`）→ 一个 agent 属两群时只有第一个有路由权，实盘 `前端小组`/`单人组` 共含 `qoder` 且 cwd 同 inode。

**决策**：后续不再自研实体语义，一律以 panel-bk 模型为准移植。已按目录切开放两个修复 agent：`fix-contract`（`crates/**` + 仅 `orchestration_events.rs` 的归属判据：id 口径、群归属、去座位语义、定群消息契约、storage 真相层决策材料）与 `fix-ui`（`app/src/**`：自建角色恒空态、创建流程拆分与文案、同名覆盖、3 处 `no view handled it` 与空心断言改真判据、5 页无落地页/7 页无入口、群聊视图与 cwd 传递）。两者都被告知：`BUNDLE2_EXIT` 出现前禁止 cargo（抢锁+磁盘），不许放宽既有断言，不许把 debug 件当交付证据。

## 下一步（恢复即可执行）

1. ✅ 已完成（两次）：`script/macos/bundle` 收尾会把 `.app` 与 `.dmg` **从中间目录搬走**，最终交付件在 **`target/release/Panel.app`** 与 `target/release/Panel.dmg`（`target/aarch64-apple-darwin/release/bundle/{osx,dmg}/` 只是过程态，第二次打包后 `bundle/osx/` 已空）。此前我在这里记过两回错路径，判路径要看脚本最后一步「Copying dmg and app to target/release」。**第二次打包（18:08:51，二进制 148306520 字节）补齐了资源**：`AppIcon.icns`/`Panel.icns`/`THIRD_PARTY_LICENSES.txt`/`bin`/`bundled`/`settings_schema.json` 全在（第一次被我 17:30 中止时只剩 `Panel.icns`）。features 串 `release_bundle,extern_plist,gui,task_handoff,gui_drive`；基线 `175608cc3` + 44 个未提交文件。文案实测：`退回待办`=1、`新建角色`=2、**`添加座位`=1（用户抱怨的那句文案确实出厂了）**、`选择主题模式`=1。两处新坐实的交付缺陷：`spctl` 报 `code has no resources but signature indicates they must be present`（签名与资源不一致，Gatekeeper 会拦）；`-V` 输出 **`Oz <unknown>`**（品牌串泄漏成旧名 + 版本号缺失，用户无法自证在用哪个构建）。
2. 用户勾选 `/Applications/Peekaboo.app` 的屏幕录制与辅助功能后：`peekaboo daemon restart` → `node "$CWORK_HOME/skills/test/scripts/peekaboo-run.cjs" --check` 期望 `AVAILABLE`。
3. 按用户已定口径：`open /Users/caomunian/Study/panel/target/aarch64-apple-darwin/release/bundle/osx/Panel.app`（**不覆盖** `/Applications` 旧包）→ 窗口挪副屏（x=-1710）→ 原生腿走截图 + `clickAt` 后台坐标 + `assertVisual` + 应用侧回读；`task_handoff` 暂不转正，等原生验收结论。

## 锚点收紧（2026-12-10 17:2x，响应用户「差距太大」）

原 4 条只约束「能力可用 + 落盘正确」，一周多来全靠它判「通过」，所以每轮都是绿的而用户仍用不上。补 3 条，方向是加严：

5. **首启可用**：默认构建（不开 `task_handoff`、不看日志、不看文档）的真实窗口里，第一次用的人能在有限步数内走完「建群任务 → 派工 → 接单 → 完成 → 退回待办」；每处需要用户理解内部概念（会话握手/回执/依赖锁）才能继续的地方都算缺陷。
6. **同源交付才算收敛**：用户实际打开的构建必须与验证过的构建同一产物身份（路径 + 构建时刻 + commit + 脏文件数）。凡是「无头全绿在沙箱、用户手上是旧包」的组合，一律判**未收敛**，不允许报通过。
7. **缺陷从体验路径来**：问题清单必须按用户动作路径组织（点下去发生什么、卡在哪、有无反馈），并给出可复现步骤与证据；契约通过率、行数、0 失败只能作为回归护栏，不能当作「能用」的证据。
4. 待用户确认是否把第 5 条并入锚点：在当前分支 `.app` 真实窗口里，不看日志、不手工开 flag，走完「建群任务 → 派工 → 接单 → 完成 → 退回待办」。
5. 人工决策项：`crates/panel_core/src/paths.rs:375` 的改名残留（`#[cfg(test)]` 引用 `CUTE_CONFIG_DIR`/`config_dir_name_with_profile`）导致全仓 `cargo check --all-targets` 失败。修它等于改单测，按现行口径不做，需用户点头。
6. 人工决策项（新增）：要让终端 `panel` 也用上新构建，只有两条路——把新包装进 `/Applications`（覆盖旧包，用户此前明确选了**不覆盖**），或调整 `PATH` 顺序（改 shell 配置）。两者都属系统级变更，需用户点头才做；在此之前 CLI 腿一律以 `target/{debug,release}/panel` 的绝对路径取证，不认 `which panel`。

## 已验证事实（避免重复探索）

- 判定 `.app` 是否含中文文案只能 `LC_ALL=C grep -ac`；BSD `strings -a` 只提 ASCII，会对全部中文串假阴性。
- 本机双屏：主 2560×1440 @x=0，副 1710×1112 @x=-1710。原生腿可挪副屏不占主屏；但副屏态后台 `type`/`press` 被系统拒，真实键入需前台并单独同意占用物理鼠标。
- Panel 是即时模式 UI，无 AX 控件树，原生验收只能用「截图 + 坐标 + 应用侧回读」，语义选择器断言注定失效。
- 无头套件判据是日志末行 `RESULT summary: N lines, M failed`；默认 270 行，`GUI_DRIVE_FACE_CASE=1`（目录名含 `face`）加拼脸视觉腿到 310 行。
- 本轮夹具在 `/tmp/panel-p5/`，`run-case.sh <名称> <策略=noip|loopback> [驱动参数]`；`--check-restarted-task` 需 `ACCEPTED_SEED` 指向上一轮产出的 `accepted-task.md`。

## 提交后基线（2026-12-10 18:50，`2bdb8f3f6`，已推 origin）

57 文件 / +5842 −986。入库前自跑的闸：`cargo check --profile release --bin panel --bin gui_drive --features "release_bundle,extern_plist,gui,task_handoff,gui_drive"` EXIT=0；去掉 `task_handoff` 同样 EXIT=0；`cargo check -p panel_agent_group --all-targets` EXIT=0；新增格式债清零（**只判本次改动文件**，且按各 crate 自身 edition——`panel_agent_group` 是 2024，仓内其余 2021，混用会把 let-chains 误判成脏）；敏感信息闸通过；暂存区无测试产物；`.cwork-rust-clippy.json` 属工具产物不入库。

两个修复 agent 的实际交回情况（**fix-ui 撞 300 轮上限，只拿到部分进度**）：
- 契约层完整：caps 147 通过/0 失败（改前 105），clippy 0 告警。
- 驱动件遗留编译错由我接手补齐：动作 `SitExistingRole` 改名 `SeatRoleWithAgent` 且流程从「agent 优先」翻成「角色优先」，S6q 的两步序列随之改为 `OpenRolePicker → SeatRoleWithAgent → PickAgentForCreate`，判据未放宽（仍要求绑定键 `Claude::<角色名>` 且弹层关闭）。
- **仍未做**：群消息载体在 `app/src` 零消费者；`left_panel.rs` 内「座位」16 处、「坐下」3 处文案未清；`~/.panel` 与 `~/.panel-oss` 双根未收口；绑定层仍以角色 name 为键（`app/src/ai/agent_group/bindings.rs:43,66,102`）。

## 数据层实测（18:35 版 caps_check 只读 probe，两份都是真盘）

1. 恒空态真根因：`~/.panel-oss/agent_group/roles/` 7 个档**全部没有 `id:` 键**，读侧每次现掷 32 字 uuid → 主键在磁盘上不存在，任何按 id 的绑定/过滤都站不住。
2. 双数据根硬冲突：代码 `crates/panel_core/src/paths.rs:29` 写 `PANEL_CONFIG_DIR=".panel"`，发布包实际写 `~/.panel-oss/`。`~/.panel` 里的存量档是上一代写侧产物（`role001`/`grp00001` 序列 id、正文为空被全拒「正文就是要注入给模型的人设」），同名「前端小组」在两根里 id 与成员表完全不同 → 换根即换一套身份，无兼容读。
3. 写侧去重、读侧没去重：`groups_file.rs:226` 新档名 `<slug>--<id8>.md`，但 `load_groups_dir:275` 只是 `groups.push(group)`，**不按 id 去重**，旧 `前端小组.md` 未迁移 → 实测加载 4 个群 = 2 个逻辑群 × 2 份文件，用户看到的重复群项就是它。
4. `threads/*.jsonl` 在两个根里都是「尚无」→ 群聊有壳无载体。
5. `~/.panel-oss/agent_group/tasks/` 空目录 → 用户从未从界面建出可读任务。

## 阶段 B 验收清单（逐功能，页面全集用代码权威口径）

设置页权威口径（`app/src/settings_view/mod.rs:1159-1177`）：`SettingsSection` 共 **21** 个，实际注册进 `settings_pages` 的只有 **10** 个 backing page（ai/code/appearance/features/keybindings/panelify/mcp_servers/privacy/about/environments），侧栏 `nav_items` 只挂 **8** 个 section。差的 11 个（Account、Teams、PanelDrive、PanelAgent、AgentProfiles、AgentMCPServers、Knowledge、ThirdPartyCLIAgents、OzCloudAPIKeys、AI、Code）每一项都必须给出四态之一：**有页面 / 有意隐藏并写明原因 / 点了有诊断 / 缺失即缺陷**——`mod.rs:1765` 已把静默 return 改成点名诊断，实测要回读这条日志。

每个功能按同一模板验：`进入动作（导航/URI/按钮）→ 首屏是否非空 → 一次真实写（落盘文件回读）→ 重开进程是否还在 → 失败时是否有可见反馈`。优先级：
1. 建角色（不选 agent）→ 角色列表立即可见 → 重开仍在 → 改名不换主键且绑定不断。
2. 建群（含 cwd 归一）→ 不再出现同名双档 → 群列表去重后计数正确。
3. 群内发消息 → 必须落到 `threads/<group_id>.jsonl` 并能读回（当前零消费者，预期失败，失败即坐实缺陷而非空断言）。
4. 群加/移成员、群任务新增/派工/接单/完成/退回（`task_handoff` 打开态）。
5. 角色下新增各类任务会话（对应 LeftPanelAction 全集 31 个动作逐个可达性）。
6. 冷启动恢复：杀进程重启后任务档状态机不丢标记。
7. 主题/群头像/角色绑定三项回归（融合带入的能力）。

**产物身份纠正（别把用户的判断挂错包上）**：对 `target/release/Panel.app/Contents/MacOS/panel`（18:08、148306520 字节）逐串实测命中数：`为已有角色开工`=0、`选已有角色`=0、`添加座位`=1、`坐下并保存`=1。→ 用户 18:32 手工点选、并给出「现在对很多了」评价的那一份，**仍是座位优先的旧 UI**；角色优先流程是 fix-ui 在 18:2x 之后写入的，没进这个包。因此 18:32 的盘上变化（新增 `--a1b2c3d4` 群档、`roles/` 零新增）只能作为**旧包行为**的证据，不能当作修复后的验收。新包在 `2bdb8f3f6` 重建（`/tmp/panel-p6/build3.log`）。

## 覆盖率缺口盘点（决定第二轮要补什么，全部为代码级取证）

- 驱动件有 **43 个 S 编号**（S1–S19，其中 S6a–S6q 17 条腿），但 `grep -c "settings_view|SettingsSection"` 在 `app/src/bin/gui_drive.rs` 与 `gui_drive/runtime_finish.rs` 均为 **0** → **21 个设置 section 一条验收腿都没有**，「二级页面没法用」此前只被静态数过、从未被点过。
- `grep -rc "messages_file|threads/"` 同样 **0** → 群消息载体既无 app 侧消费者，也无驱动腿，属双重空层。
- 发布的 `panel` 二进制**没有驱动入口**：`gui_drive` 是独立 bin（`app/Cargo.toml` 的 `[[bin]]`），`app/src/lib.rs:2072` 的 `gui_drive_probe` 只是探子集合。→ 我此前「发布包加 gui_drive 就等于测的就是发的」的判断只对了一半：**锚点进了发布二进制，操作器没有**，真 `.app` 依然不可自动驱动。这条必须记为未完成，不能拿 `--bin gui_drive` 的绿冒充真包绿。
- 参照实现核对（`/Users/caomunian/Study/panel-bk/electron/main/runtime.ts:1013-1019`）：`groupFor(agentId, cwd)` 是**取第一个命中即返回**，不做歧义拒绝。我们的 `GroupMatch::Ambiguous → 拒绝路由` 比参照更严，而在真实数据上「两个群配同一个仓库目录」是常态（用户机器上 `前端小组` 与 `单人组` 归一后同为 `Study/panel`）→ 严格化直接把派工打死。第二轮口径：**先去重（同主键双档是数据 bug，不该进判定），真·不同群同目录保留显式歧义但必须给现场可见的原因**，并把「一群一目录」做成建群时的硬校验而不是事后拒。

## 派工死锁的修法已在数据层验掉（未触碰线上数据）

在 `/tmp/panel-p6/migrated/agent_group`（`~/.panel-oss/agent_group` 的副本）上只删掉两份遗留裸名档 `前端小组.md`/`单人组.md`，保留带主键段的新档，再用 18:35 版 `caps_check --probe` 复探：

| 状态 | 加载群数 | 歧义条数 | `claude` 接力 | `qoder` 接力 |
|---|---|---|---|---|
| 现状 | 4（=2 逻辑群 × 2 文件） | 6 | 被拒（与自身冲突） | 被拒 |
| 去重后 | 2 | 2 | **可路由** | 仍被拒（真·共用目录） |

拆成两个不同性质的修法：
1. 读侧按主键去重属**数据 bug**（`groups_file.rs:275` 的 `groups.push` 无去重）——它会把本来无歧义的成员一起打死，优先级最高。
2. `qoder` 剩余歧义是**合法歧义**（用户确实把两个群配在同一仓库）。第二轮不是放松 fail-closed，而是把「一群一工作目录」提前到建群校验并给现场可见的提示；存量冲突要有可读诊断，禁止留到派工那一刻静默拒绝。

## 第二轮编排（18:55 起，两个 agent 并行，文件所有权硬切分）

上一批的教训是并发写入互相覆盖（fix-contract 报告 `crates/panel_agent_group/**` 在 18:12–18:19 被另一写者替换回旧版，`orchestration_events.rs` 从 1789 行缩到 1639 行、`try_consume_direct_handoff` 整块消失；我这边 progress.md 一次编辑也被打回，靠 git 跟踪后才知道没丢主体）。所以本轮按目录切死归属，且**两边都禁止碰 docs/**：

- `r2-contract`（a21f931742ba5b085）：只改 `crates/panel_agent_group/**` + `app/src/ai/agent_group/bindings.rs`。交付：群读侧按主键去重（含重复计数/明细，不许静默丢）、角色无 id 键档的一次性回写补齐、绑定键 name→roleId（含存量兼容）、`storage.rs` JSON 层删除决策。
- `r2-ui`（aab34c1744d181bb3）：只改 `app/src/**`（除 bindings.rs）+ `script/**`。交付优先级 1→3：驱动入口做进 `panel` 本体（让真 `.app` 自己可被沙箱驱动，替掉被 TCC 挡死的原生腿）、建群写侧 cwd 归一 + 一群一目录当场校验、群消息 threads 载体接线（发消息必须磁盘回读），其次座位文案清理与 21 个设置 section 的可达性腿。
- 两者都以哨兵 `/tmp/panel-p6/R2_GO` 为开工闸（我看到 release 驱动件产出、跑完基线套件后才创建），避免和持锁构建抢身份。

## 本轮决策：跳过中间那次 bundle

驱动件一旦产出就**掐掉脚本后续的 `script/macos/bundle`**：那份 `.app` 会被第二轮改动立刻覆盖，重打一次约 30–100 分钟不划算。基线改用同 profile / 同 features / 同提交（`2bdb8f3f6`）的 release 驱动件跑 43 条 S 腿，`.app` 级验收留到第二轮之后，且那时用「发布二进制内嵌驱动入口」跑，才是字面意义的测的就是发的。

## 命名与布局定稿（19:05，用户三张实机截图为准，头像资产不动）

截图（本机已装那份 Panel 的真实侧栏，项目名 brook-content/叁保融合--门户/增强 panel 可证）确立口径：**面向用户的实体名是 bot 与群组，不是 agent、不是座位、不是「角色」**。原图存于 `/Users/caomunian/.qoder/tmp/-Users-caomunian-Study-panel/images/18c9e17f-9e73-4528-8b4f-94648cfb2e97/`（0-clipboard…1796901178413.png 侧栏全貌、1-…1796901224230.png ＋ 菜单、2-…1796901236632.png 创建工作树弹窗）。

侧栏结构（自上而下）：搜索框 → 「入门清单」行（右侧「隐藏」）→ **区标题「Bots」** + 右侧 🔍 与 ＋ → bot 行（头像 + 名称 + 次行「N 个需要你」+ 右侧 💡计数；选中态浅底、行尾 ›）→ 展开子项 🏠「主聊天」+ 相对时间 › → 消息摘要行 💬「**<bot名>**: <内容摘要>」+ 相对时间 → 空行分隔 → 区标题「项目」+ ＋ → 项目行（徽标 + 名称）/ 分支行（`master` 🏠、`feature/…` 🏠 🌙）/ 进行中 spinner / 「已隐藏 N 个检测到的工作树 ›」+ ✕。

＋ 菜单**只有两项**：「新建 bot」（带 › 二级）、「新建群组」。

「创建工作树」弹窗字段：标题 + ✕；两列「项目」（下拉带徽标）/「运行于」（下拉，值如「本地 Mac」）；「创建来源 [可选]」+ 右侧 `origin/master` 选择器；四个 tab（智能 / 工单 / 分支 / 文本 Aa）；搜索框占位「输入名称、#1234、分支、GitHub、GitLab 或 Jira URL」+ 表情按钮；「代理 [可选]」+ 设置图标，下拉值带徽标（Claude）+ 行尾 💬 与 ⌄；「高级 ⌄」折叠；底部「创建更多」开关 + 「创建 ⌘↵」。

口径边界（防跑偏）：**只改布局与用户可见名称**，头像沿用提交 40823c142 定下的「应用图标换色」产物、逐字节不动；内部契约字段（`Role`/`Group`/`AgentId`）不改名，避免无意义 churn；bot 在语义上 = 角色 + 其运行代理（弹窗里「代理[可选]」正对应我们「为该角色选 agent」这一步）。
