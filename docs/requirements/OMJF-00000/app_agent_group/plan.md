# Agent Group 群聊重构实现计划 — app/agent_group 模块

> 需求 ID：OMJF-00000
> 技术方案：docs/agent-team/REFACTOR_DESIGN.md
> 需求分析：docs/requirements/OMJF-00000/app_agent_group/analysis.md

## 实施步骤

### 步骤 1：dispatch_agent_turn 重写

**文件**：`app/src/pane_group/pane/agent_group_view.rs:586~920`

**改动**：
1. 简化 `dispatch_agent_turn()` 从 330 行到 ~120 行
2. 新增 `route_channel()` 函数
3. 删除补丁机制：
   - `reply_pushed` CAS
   - `coordinator_reentries` 计数
   - `pm_already_spoke` 变量
   - `coordinator_fallback` 兜底
   - `MAX_RESPONSES_PER_MEMBER` 常量
   - `MAX_COORDINATOR_REENTRIES` 常量
   - `mentions_requiring_action` 调用
   - `is_echo_of_trigger` 调用
   - `dup_trigger` 逻辑
   - `pm_queue_overrun` 逻辑
   - `norm()` 函数
4. 简化 drain 排队逻辑（直接弹一个）
5. 删除 `unknown_mentions` push

**预估**：-200 行，+120 行

---

### 步骤 2：Prompt 大幅简化

**文件**：`app/src/pane_group/pane/agent_group_model.rs`

**改动**：
1. 删除 `HARD_ROUTING_CONSTRAINTS_COORDINATOR` 常量（491 字符）
2. 删除 `HARD_ROUTING_CONSTRAINTS_WORKER` 常量（125 字符）
3. 删除 `load_collab_overlay()` 函数
4. 删除 `load_role_overlay()` 函数
5. 删除 `md_section()` 函数
6. 删除 Worker 通用纪律 fallback（~200 字符）
7. 删除 pm duty 大段 fallback（~300 字符）
8. 新增 `build_agent_prompt()` 方法（极简模板，< 1000 字符）
9. 新增 `context_for_agent()` 方法
10. 新增 `duty_brief()` 辅助函数（已存在，保留）

**预估**：-800 行，+50 行

---

### 步骤 3：删除 blocker 相关

**文件**：`app/src/pane_group/pane/agent_group_model.rs`

**改动**：
1. 删除 `escalate_stale_blockers()` 方法
2. 删除 `push_unknown_mention()` 方法
3. 删除 `observe_message_for_blockers()` 调用

**预估**：-50 行

---

### 步骤 4：UI 渲染变更

**文件**：`app/src/pane_group/pane/agent_group_view.rs`

**改动**：
1. 新增 `render_direct_summaries()` 方法
2. 在群聊渲染逻辑中插入 Direct 对话折叠摘要行
3. 摘要行按最新消息时间倒序排列

**预估**：+40 行

---

### 步骤 5：更新 GroupMessage::agent_message 调用

**文件**：`app/src/pane_group/pane/agent_group_model.rs` + `agent_group_view.rs`

**改动**：
1. 所有 `GroupMessage::agent_message()` 调用增加 `channel` 参数
2. `push_agent_reply()` 方法更新为使用 `MessageChannel::Broadcast`
3. 新增 Direct 消息构造逻辑（使用 `MessageChannel::Direct`）

**预估**：改 ~30 行

---

### 步骤 6：删除 collab.md

**文件**：`docs/agent-team/collab.md`

**改动**：
1. 删除文件（prompt 不再读盘）

**预估**：-79 行

---

### 步骤 7：删除旧设计文档

**文件**：`AGENT_GROUP_ROUTING_STATE_SYNC_DESIGN.md`

**改动**：
1. 删除文件（旧设计）

**预估**：删除

---

### 步骤 8：编译检查

**命令**：
```bash
cargo check -p cute
cargo test -p cute
```

**预期**：编译通过，测试通过

---

## 实施顺序

```
步骤 1 → 步骤 2 → 步骤 3 → 步骤 4 → 步骤 5 → 步骤 6 → 步骤 7 → 步骤 8
```

## 风险点

1. **dispatch_agent_turn 重写**：核心逻辑变更，需要仔细测试
2. **Prompt 简化**：可能影响 agent 行为，需要观察实际效果
3. **GroupMessage::agent_message 参数变更**：所有调用方都需要更新
4. **UI 渲染**：Direct 对话摘要行的渲染位置需要调试

## 验收标准

- [ ] `cargo check -p cute` 通过
- [ ] `cargo test -p cute` 通过
- [ ] `grep -r "HARD_ROUTING_CONSTRAINTS" app/src/pane_group/pane` 无结果
- [ ] `grep -r "load_collab_overlay" app/src/pane_group/pane` 无结果
- [ ] `grep -r "reply_pushed\|coordinator_reentries\|pm_already_spoke" app/src/pane_group/pane` 无结果
- [ ] `build_agent_prompt()` 输出 < 1000 字符
- [ ] Direct 对话折叠摘要行在群聊里可见
- [ ] 运行后 archive 里无同内容连续 seq（不再重复消息）
- [ ] agent 回复里无 @coordinator（prompt 不教了）
