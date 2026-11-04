# Agent Group 群聊重构实现计划 — cute_agent_group crate

> 需求 ID：OMJF-00000
> 技术方案：docs/agent-team/REFACTOR_DESIGN.md
> 需求分析：docs/requirements/OMJF-00000/cute_agent_group/analysis.md

## 实施步骤

### 步骤 1：GroupMessage 增加 channel 字段

**文件**：`crates/cute_agent_group/src/lib.rs:162`

**改动**：
1. 新增 `MessageChannel` 枚举
2. `GroupMessage` 结构体增加 `channel: MessageChannel` 字段
3. 新增 `default_channel_broadcast()` 函数
4. 更新构造函数：
   - `user_message` → `channel: Broadcast`
   - `user_message_with_images` → `channel: Broadcast`
   - `agent_message` → 新增参数 `channel: MessageChannel`
   - `system_message` → `channel: Broadcast`
   - `task_dispatch_message` → `channel: Direct`
5. 删除 `unknown_mention_message()` 构造函数

**预估**：+30 行

---

### 步骤 2：AgentGroup 增加 direct_conversations

**文件**：`crates/cute_agent_group/src/lib.rs:338`

**改动**：
1. `AgentGroup` 结构体增加 `direct_conversations: HashMap<String, Vec<GroupMessage>>` 字段
2. 新增 `push_direct_message()` 方法
3. 新增 `direct_conversation_key()` 方法
4. 新增 `direct_context_for()` 方法
5. 删除 `open_blockers` 字段
6. 删除 `observe_message_for_blockers()` 方法

**预估**：+60 行，-50 行

---

### 步骤 3：push_message 分通道

**文件**：`crates/cute_agent_group/src/lib.rs:590`

**改动**：
1. `push_message()` 改为按 `channel` 分流
2. 新增 `push_broadcast()` 方法（保留现有 5s 去重闸口）
3. 调用 `push_direct_message()` 处理 Direct 消息

**预估**：改 ~20 行

---

### 步骤 4：删除 blocker.rs + scaleout.rs

**文件**：
- `crates/cute_agent_group/src/blocker.rs`（删除）
- `crates/cute_agent_group/src/scaleout.rs`（删除，`role_base_of` 迁移到 lib.rs）
- `crates/cute_agent_group/src/lib.rs`（更新 `pub use`）

**改动**：
1. 删除 `blocker.rs` 文件
2. 将 `scaleout.rs` 中的 `role_base_of()` 函数迁移到 `lib.rs`
3. 删除 `scaleout.rs` 文件
4. 更新 `lib.rs` 的 `pub use` 语句
5. 删除 `lib.rs` 中的 `pub mod blocker;` 和 `pub mod scaleout;`

**预估**：-492 行，+30 行（迁移）

---

### 步骤 5：删除 unknown_mention 相关

**文件**：`crates/cute_agent_group/src/lib.rs`

**改动**：
1. 删除 `unknown_mention_message()` 构造函数（步骤 1 已删）
2. 删除 `mentions_requiring_action()` 函数
3. 删除 `route_by_topic()` 函数
4. 删除 `TopicRoute` 枚举
5. 删除 `is_fyi_line()` 函数
6. 删除 `FYI_MARKERS` 常量
7. 保留 `dispatchable()` 函数（仍需过滤系统消息）

**预估**：-80 行

---

### 步骤 6：更新测试

**文件**：`crates/cute_agent_group/src/lib.rs` 测试模块

**改动**：
1. 更新所有 `GroupMessage::agent_message()` 调用，增加 `channel` 参数
2. 删除 `unknown_mention_message_is_system` 测试
3. 删除 `dispatchable_skips_system_messages` 测试（或更新）
4. 新增 `push_direct_message` 测试
5. 新增 `direct_conversation_key` 测试
6. 新增 `direct_context_for` 测试
7. 新增 `push_message_broadcast` 测试
8. 新增 `push_message_direct` 测试

**预估**：+100 行，-50 行

---

### 步骤 7：编译检查

**命令**：
```bash
cargo check -p cute_agent_group
cargo test -p cute_agent_group
```

**预期**：编译通过，测试通过

---

## 实施顺序

```
步骤 1 → 步骤 2 → 步骤 3 → 步骤 4 → 步骤 5 → 步骤 6 → 步骤 7
```

## 风险点

1. **role_base_of 迁移**：需要确保所有调用方都更新导入路径
2. **agent_message 参数变更**：所有调用方都需要增加 `channel` 参数
3. **测试更新**：需要更新所有使用 `agent_message` 的测试用例

## 验收标准

- [ ] `cargo check -p cute_agent_group` 通过
- [ ] `cargo test -p cute_agent_group` 通过
- [ ] `grep -r "blocker\|unknown_mention" crates/cute_agent_group/src` 无结果
- [ ] `grep -r "scaleout" crates/cute_agent_group/src` 无结果
- [ ] 新增测试覆盖 `push_direct_message`、`direct_conversation_key`、`direct_context_for`
