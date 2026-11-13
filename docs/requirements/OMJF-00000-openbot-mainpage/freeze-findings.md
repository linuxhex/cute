# Cute「运行一段时间后 UI 卡死」根因调查报告

> 只读调查产物（源码级取证，未改代码）。本机缺内网 `cute-channel-config`，无法启动 GUI 实机复现，
> 结论基于源码 + 现有日志 + git 历史；修复后需在有 claude CLI 的机器按第四节采样闭环确认。

## 一、最可能根因（排序）

### 根因 1（高置信）：内存态消息流无上限增长 × 无局部重绘 → 每帧/每次保存成本随会话时长线性变差

证据链：
- `crates/cute_agent_group/src/lib.rs:467` `pub messages: Vec<GroupMessage>`、`:472`
  `pub direct_conversations: HashMap<String, Vec<GroupMessage>>`，写入侧**只有 push**
  （`:767` push_broadcast、`:798-801` push_direct_message），内存态无 drain/truncate/retain/clear。
- 截断只发生在**落盘副本**：`app/src/pane_group/pane/agent_group_model.rs:417-429` 先 `group.clone()`
  再把副本 messages 截 200、direct 每对话截 50。注释（`:416`）明确"内存态仍保留完整会话"。
- 两个 O(全部消息) 的 UI 线程热点：
  - 每次 render：`agent_group_view.rs:2697 group.timeline_messages(120)`，有私聊时走
    `lib.rs:829-838`：把全部 messages + 全部 direct chain 进一个 Vec 再 select_nth+sort → ∝ 整场会话。
  - 每次保存：`agent_group_model.rs:499 tx.try_send(group.clone())`，**克隆整个无上限 AgentGroup
    发生在 UI 线程**（300ms 节流只降频不降单帧体积）。
- 放大器：cuteui 无局部重绘，`cuteui_core/src/presenter.rs:390-411` 任一视图脏 → 从 root 全树 layout。
  每次 `ctx.notify()`（agent 每步/每回复都触发）都重跑上面 O(n) 的 render。

为何符合"跑一段时间才卡"：消息单调增长 → 每帧 render 与每次 clone 的常数持续变大 → 全窗口重排被拖垮。

### 根因 2（中置信）：notify 频率放大根因 1
- tab.rs 分级降频**确实生效**（`app/src/tab.rs:143` 非活跃 500ms=2fps，`:192-195` 失焦 0fps），
  且 2fps tick 只 paint 不 layout，本身不是根因。真正 layout 风暴来自 agent 每步 `ctx.notify()`
  （`agent_group_view.rs:862-869, 948-973`）——是真实状态变化，但把根因 1 的单帧成本放大成可感卡顿。

### 根因 3（次要，terminal/shutdown 路径）：阻塞式 send()
- `app/src/terminal/local_tty/terminal_manager.rs:112` `event_loop_tx.lock().send(...)` 先持锁再阻塞 send。
- `pty_controller.rs:177/340`、`in_band_command_executor.rs:252` 多处 `block_on(...send())`。
- agent group 自身写盘用 try_send（满则丢弃告警），**不阻塞**——方向 3 对群聊主路径不成立。

## 二、已排除（非本次主因）
- 死锁/锁顺序：`external_agent_scanner.rs` watcher 线程已 try_lock 化（commit 370446db0），
  仅 `:258` 一处 `.lock()` 待核。未见明显锁序反转实锤。
- 线程/定时器泄漏：Save 线程 OnceLock 单例只 spawn 一次；scanner 有 scanning/last_complete 闸。
- 僵尸子进程：`run_agent_cli` 已持 Child + process_group(0) + kill_on_drop(true) + 超时/取消
  kill_process_group（`agent_group_view.rs:3326-3332`）。已闭环。
- 死代码告警（非 bug）：`right_panel.rs:1592 render_group_list_content` / `:1610 load_agent_groups`
  含每帧磁盘读，但当前无调用者（render 走 `ChildView(agent_group_sidebar_view)`）；若被接回会立刻变每帧磁盘 I/O。

## 三、建议修复（按收益/风险）

1. 【最高收益，低风险】内存态消息设上限截断：`lib.rs:767 push_broadcast` / `:798 push_direct_message`
   末尾按运行期上限（内存侧 500~1000，direct 每对话对齐落盘 50）截断；或滚动窗口 + 早期归档。
2. 【高收益】把 `group.clone()` 挪出 UI 线程 / 改 `Arc<AgentGroup>` 传快照，使 clone 廉价。
3. 【中收益】`timeline_messages` 用 `revision`（`lib.rs:766`）缓存上次结果，避免每帧重建全量 Vec。
4. 【低风险】删死代码 `right_panel.rs:1592/1610`。
5. 【验证后再动】`external_agent_scanner.rs:258` 改 try_lock；评估 terminal 侧阻塞 send 能否降级 try_send。

## 四、验证方案（证明卡死消失）
- 指标 1（内存）：长会话周期打印 `group.messages.len()` 与 `sum(direct len)`；修复前单调涨，修复后稳定在上限附近。
- 指标 2（帧成本）：macOS `sample`/`spindump` 主线程，比较 1 小时前后
  `AgentGroupView::render→timeline_messages` 与 `save_debounced→group.clone()` CPU 占比是否平稳。
- 指标 3（端到端）：连发 N 轮 @all，末轮首帧延迟 vs 首轮；修复后差值收敛。
- 回归守卫：灌入 >上限 条 push_agent_reply 后断言 `messages.len() <= 上限` 且 timeline 仍返回最近窗口。
- 日志关键字（target=agent_group）：`agent_group_save_dropped`（满则罕见）、`agent_group_callback_replay`、`Failed to send Shutdown`。

## 五、一句话结论
不是死锁、不是 notify 自激、不是子进程/线程泄漏（均已排除/闭环），而是
**无局部重绘 × 群内存消息流无上限增长**：每帧 `timeline_messages` 全量 collect + 每次保存全量
`group.clone()`，成本 ∝ 会话总消息数，随时间恶化直至冻结。优先落方案 1+2+3 即可从根上消除。
