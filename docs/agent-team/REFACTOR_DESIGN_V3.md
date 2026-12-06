# Agent Team 群聊全面重构技术方案 V3

> 核心：a2a 定向对话（Whisper）+ 群发双通道 + prompt 极简 + 简化新鲜度检查
> 骨架取自 V1，吸收 V2 的 Whisper 命名和 Freshness Gate 思路（简化版），砍掉 V2 的 QoS/Atomic Claims。

## 一、系统本质与设计原则

### 1.1 系统约束（决定设计边界）

- **单进程 Mac 桌面应用**，panelui 单线程事件循环（`ctx.spawn` 回调排队执行）
- 每个群成员 = 一次性 `claude -p` CLI 调用（3~20s），不是常驻 agent
- 无网络、无多机、无并发线程争抢——消息 push 到 `Vec` 不会失败
- 因此：**不需要分布式协调机制**（QoS/网络重试/持久化订阅）

### 1.2 设计原则

1. **只解决真实问题**——不为虚构的分布式场景设计基础设施
2. **简单优先**——能用一个字段解决的不搞框架
3. **让 agent 自然对话**——prompt 只给角色+成员+上下文，不堆约束
4. **a2a 是主线**——两人私聊讨论是默认模式，群发是显式汇报

## 二、真实问题 → 方案对应

| 真实问题 | 根因 | 方案 |
|---|---|---|
| 重复消息（pm 同内容发 2~4 遍） | 广播扇出：N 个 worker 各自回复后各自 @ pm → pm 被重复 dispatch | Whisper 一对一，消灭扇出 |
| @coordinator 残留 | prompt 教 agent @coordinator（成员名是 pm） | prompt 极简，不教具体 @ 名字 |
| 聊天中断 | @ 触发链树形扇出，深了被 reentry 上限砍断 | Whisper 两人对话自然收敛 |
| UnknownMention 刷屏 | agent 回复里非 @ 文本被误解析 | prompt 不约束 @ 格式 + 不再产生 UnknownMention |
| prompt 太重 | 491+125 字符硬约束 + 79 行 collab.md + Worker 纪律 | 删全部约束，极简模板 |
| 协作变差 | 所有事在大群说，上下文互相污染 | agent 只看自己参与的 Whisper + 全部 Broadcast |
| 截图粘不进输入框 | 剪贴板读不到 image（UTI 时机问题） | 单独修（见第八节） |

## 三、数据结构变更

### 3.1 MessageChannel（吸收 V2 的 Whisper 命名）

```rust
/// 消息投递通道。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageChannel {
    /// 群聊广播：所有人可见，UI 渲染为气泡，进 messages 时间线
    Broadcast,
    /// 私聊（Whisper）：只投递给 recipient，进 direct_conversations，不进群聊时间线
    Whisper,
}

impl MessageChannel {
    pub fn is_whisper(&self) -> bool {
        matches!(self, MessageChannel::Whisper)
    }
}
```

### 3.2 GroupMessage 增加 channel

```rust
pub struct GroupMessage {
    // ... 现有字段保留 ...
    /// 消息投递通道。旧存档无此字段 → serde default = Broadcast（兼容）。
    #[serde(default = "default_channel_broadcast")]
    pub channel: MessageChannel,
}

fn default_channel_broadcast() -> MessageChannel {
    MessageChannel::Broadcast
}
```

构造函数：
- `user_message` / `system_message` → `channel: Broadcast`
- `agent_message` → 新增 `channel` 参数
- `unknown_mention_message` → **删除**（不再产生）
- `task_dispatch_message` → `channel: Whisper`

### 3.3 AgentGroup 增加 direct_conversations + last_seen_seq

```rust
pub struct AgentGroup {
    // ... 现有字段 ...
    pub messages: Vec<GroupMessage>,  // 只含 Broadcast

    /// Whisper 私聊对话，按两人对话分组。
    /// key = 排序后的 "memberA:memberB"（保证 A:B == B:A）。
    #[serde(default)]
    pub direct_conversations: HashMap<String, Vec<GroupMessage>>,

    /// 新鲜度：每个 agent 上次注入上下文时看到的最新 seq。
    /// dispatch 前检查 lag，差太大则强制刷新上下文注入。
    /// 旧存档无此字段 → serde default = 空。
    #[serde(default)]
    pub last_seen_seq: HashMap<String, u64>,

    // 删除：
    // pub open_blockers: Vec<OpenBlocker>,  — 删（view 层 0 引用）
}
```

新增方法：

```rust
impl AgentGroup {
    /// 投递 Whisper 消息：进对话表，不进群聊时间线。
    pub fn push_whisper(&mut self, mut msg: GroupMessage) {
        msg.seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        let key = self.conversation_key(&msg);
        self.direct_conversations.entry(key).or_default().push(msg);
        self.revision = self.revision.saturating_add(1);
    }

    /// 对话键：两个 member_id 排序后拼接。
    fn conversation_key(&self, msg: &GroupMessage) -> String {
        let sender = match &msg.sender {
            MessageSender::Agent(id) => id.as_str(),
            _ => "user",
        };
        let mut pair = [sender, msg.recipient_id.as_str()];
        pair.sort_unstable();
        format!("{}:{}", pair[0], pair[1])
    }

    /// 某 agent 参与的所有 Whisper 消息（最近 N 条，按时间序）。
    pub fn whisper_context_for(&self, member_id: &str, limit: usize) -> Vec<&GroupMessage> {
        let mut all: Vec<&GroupMessage> = self.direct_conversations.values()
            .flat_map(|msgs| msgs.iter())
            .filter(|m| match &m.sender {
                MessageSender::Agent(id) => id == member_id,
                _ => false,
            })
            .collect();
        let mut received: Vec<&GroupMessage> = self.direct_conversations.values()
            .flat_map(|msgs| msgs.iter())
            .filter(|m| m.recipient_id == member_id)
            .collect();
        all.append(&mut received);
        all.sort_by_key(|m| m.timestamp_ms);
        all.into_iter().rev().take(limit).collect()
    }

    /// 新鲜度检查：agent 落后多少条消息。
    pub fn freshness_lag(&self, agent_id: &str) -> u64 {
        let last = self.last_seen_seq.get(agent_id).copied().unwrap_or(0);
        self.next_seq.saturating_sub(last)
    }

    /// 标记 agent 已看到当前 seq（上下文注入后调用）。
    pub fn mark_seen(&mut self, agent_id: &str) {
        self.last_seen_seq.insert(agent_id.to_string(), self.next_seq);
    }
}
```

### 3.4 push_message 分通道

```rust
pub fn push_message(&mut self, mut msg: GroupMessage) {
    match msg.channel {
        MessageChannel::Broadcast => {
            // 现有 5s 去重闸口保留（最后防线）
            self.push_broadcast(msg);
        }
        MessageChannel::Whisper => {
            self.push_whisper(msg);
        }
    }
}
```

## 四、消息路由重构

### 4.1 route_channel 路由判定

```rust
/// 根据回复里的 @ 目标判定消息通道。
/// @ 即定向：agent @ 一个人 → Whisper；没 @ 或多 @ → Broadcast
fn route_channel(mentions: &[String], model: &AgentGroupModel, sender_id: &str) -> MessageChannel {
    let targets: Vec<String> = mentions.iter()
        .filter_map(|name| model.resolve_recipient(name))
        .filter(|id| id != sender_id)  // 不把自己算进去（pm 回复可能 @pm 自己被 prompt 残留）
        .collect();

    match targets.len() {
        1 => MessageChannel::Whisper,   // 1 个 @ = a2a 私聊
        _ => MessageChannel::Broadcast, // 0 或 2+ = 群发（结论/汇报/多目标）
    }
}
```

**边界处理**：
- agent 回复里 @ 一个人 + 对用户说结论 → 1 个 @ = Whisper。这是对的——agent 先私聊对方，对方处理完再群发汇报。
- pm @ architect 派活 → Whisper（pm 和 architect 私聊）
- architect 回复不带 @（纯结论）→ Broadcast（进群聊汇报）

### 4.2 dispatch_agent_turn 重构

当前 330 行 → 重构后 ~130 行：

```rust
fn dispatch_agent_turn(
    &mut self,
    recipient: String,
    trigger: String,
    depth: usize,
    ctx: &mut ViewContext<Self>,
) {
    // 1. 忙则排队
    if already_busy {
        self.pending_turns.entry(recipient.clone()).or_default().push(trigger);
        return;
    }

    // 2. 新鲜度检查（简化版 Freshness Gate）
    let lag = model.group.freshness_lag(&recipient);
    if lag > 20 {
        log::warn!(target: "agent_group", "freshness_stale agent={} lag={}", recipient, lag);
        // 不阻塞——只是标记，上下文注入时自然拿最新的
    }

    // 3. 标记 Working
    ctx.update_model(&self.model, |m, _| {
        m.set_member_status(&recipient, AgentStatus::Working);
        m.group.mark_seen(&recipient);  // dispatch 时标记已看到当前 seq
    });

    // 4. 构造 prompt（极简）
    let prompt = model.build_agent_prompt(&recipient, &trigger);

    // 5. ack 3s（仅 depth==0，用户回合）
    if depth == 0 { /* ack 定时器，同现有 */ }

    // 6. spawn CLI
    ctx.spawn(
        async move { run_agent_cli(...).await },
        move |me, outcome, ctx| {
            // 7. 回写状态
            ctx.update_model(&model_handle, |m, _| {
                m.close_task_with_handoff(..., override: true);
            });

            // 8. 路由回复
            if let Some(reply) = &outcome.text {
                if reply.trim().is_empty() { return; }

                let mentions = parse_mentions(reply);
                let channel = route_channel(&mentions, &model, &recipient);

                match channel {
                    MessageChannel::Whisper => {
                        // 找到唯一 @ 目标
                        let target_id = mentions.iter()
                            .filter_map(|n| model.resolve_recipient(n))
                            .find(|id| *id != recipient)
                            .unwrap();

                        // Whisper 消息进对话表，不进群聊
                        ctx.update_model(&me.model, |m, _| {
                            let msg = GroupMessage::agent_message(
                                recipient.clone(), reply.clone(),
                                target_id.clone(), now_ms(),
                                MessageChannel::Whisper,
                            );
                            m.group.push_whisper(msg);
                            m.save();
                        });

                        // 触发 target 的回合（trigger = 这条 Whisper 消息）
                        me.dispatch_agent_turn(target_id, reply.clone(), depth + 1, ctx);
                    }
                    MessageChannel::Broadcast => {
                        // 群发：进群聊时间线
                        ctx.update_model(&me.model, |m, _| {
                            m.push_agent_reply(&recipient, reply.clone());
                            m.save();
                        });
                        // Broadcast 不扇出——结论不触发别人
                    }
                }
            }

            // 9. drain 排队（简化：直接弹第一个）
            if let Some(mut queue) = me.pending_turns.remove(&recipient) {
                if !queue.is_empty() {
                    let next_trigger = queue.remove(0);
                    if !queue.is_empty() {
                        me.pending_turns.insert(recipient.clone(), queue);
                    }
                    me.dispatch_agent_turn(recipient, next_trigger, depth, ctx);
                }
            }
        },
    );
}
```

### 4.3 删除的补丁机制

| 机制 | 行数 | 删除原因 |
|---|---|---|
| `reply_pushed` CAS | ~15 | Whisper 一对一不需要防重复触发 |
| `coordinator_reentries_this_round` | ~25 | 不存在多 worker 并行 fallback |
| `pm_already_spoke` | 死变量 | - |
| `coordinator_fallback` | ~15 | a2a 不需要兜底 |
| `MAX_RESPONSES_PER_MEMBER` / `MAX_COORDINATOR_REENTRIES` | ~10 | Whisper 自然收敛 |
| `mentions_requiring_action` | ~40 | 死代码（零调用方） |
| `is_echo_of_trigger` | ~10 | a2a 不需要复读检测 |
| `dup_trigger` / `pm_queue_overrun` / `norm()` | ~30 | drain 复杂去重 |
| peer 接力段（`peers`/`next_spoken`/`coordinator_reentries`） | ~70 | 替换为 route_channel |
| `unknown_mentions` push | ~10 | 不再产生 UnknownMention |
| **合计** | **~235 行** | |

保留：`pending_turns`、`inflight_semaphore`、`cancelled`、ack 3s、`push_message` 5s 去重。

## 五、Prompt 极简重写

### 5.1 删除

| 删除项 | 位置 | 量 |
|---|---|---|
| `HARD_ROUTING_CONSTRAINTS_COORDINATOR` | model.rs:303 | 491 字符 |
| `HARD_ROUTING_CONSTRAINTS_WORKER` | model.rs:316 | 125 字符 |
| `collab.md` overlay 读取（`load_collab_overlay`） | model.rs:885 | 7301 字节 |
| `load_role_overlay` / `md_section` | model.rs:356/322 | 仅服务于 overlay |
| Worker 通用纪律 fallback | model.rs:922~931 | ~200 字符 |
| pm duty 大段 fallback | model.rs:891~901 | ~300 字符 |

### 5.2 新 prompt 模板

```rust
pub fn build_agent_prompt(&self, recipient_id: &str, trigger: &str) -> String {
    let member = self.group.find_member_by_id(recipient_id);
    let name = member.map(|m| m.name.clone()).unwrap_or_default();
    let role_duty = member.map(|m| match m.role {
        AgentRole::Coordinator => "pm（项目经理）：管进度和派活，汇总结果反馈用户".to_string(),
        AgentRole::Worker => {
            let base = role_base_of(&m.name);
            TEAM_WORKERS.iter()
                .find(|(n, _, _, _)| *n == base)
                .map(|(_, title, duty, _)| format!("{title}：{duty}"))
                .unwrap_or_default()
        }
    }).unwrap_or_default();

    // 群成员列表（名字 + 一句话职责）
    let members: String = self.group.members.values()
        .map(|m| format!("  - {}：{}", m.name, duty_brief(m)))
        .collect::<Vec<_>>().join("\n");

    // 上下文：Broadcast 最近 3 条 + 自己参与的 Whisper 最近 3 条
    let context = self.context_for_agent(recipient_id, 3);

    format!(
        "你是 {name}（{role_duty}）。\n\n\
         群成员：\n{members}\n\n\
         对话记录：\n{context}\n\n\
         最新消息：{trigger}\n\n\
         以 {name} 的身份回复。需要找别人就 @他，有结论就直接说。",
    )
}
```

**不教**：@ 格式、SPAWN 契约、防广播、FYI 语义、收口规则、Worker 纪理——agent 自然对话。

### 5.3 context_for_agent

```rust
fn context_for_agent(&self, member_id: &str, n: usize) -> String {
    let mut lines = Vec::new();

    // Broadcast：群聊时间线最近 N 条
    let broadcast: Vec<&GroupMessage> = self.group.messages.iter()
        .rev().take(n).collect::<Vec<_>>().into_iter().rev().collect();
    for m in broadcast {
        lines.push(format!("{}：{}", sender_label(&m.sender), truncate(m.content, 200)));
    }

    // Whisper：自己参与的最近 N 条
    let whispers = self.group.whisper_context_for(member_id, n);
    for m in whispers {
        let dir = if matches!(&m.sender, MessageSender::Agent(id) if id == member_id) {
            format!("→ @{}", member_name(&m.recipient_id))
        } else {
            format!("← @{}", sender_name(&m.sender))
        };
        lines.push(format!("[私聊 {dir}] {}", truncate(m.content, 200)));
    }

    lines.join("\n")
}
```

## 六、UI 渲染

### 6.1 群聊时间线

只渲染 `messages`（Broadcast）。Direct 不进 `messages`，天然不显示。

### 6.2 Whisper 对话折叠摘要

在 Broadcast 气泡之间，插入 Whisper 对话摘要行：

```rust
fn render_whisper_summaries(&self, model: &AgentGroupModel) -> Vec<Box<dyn Element>> {
    let mut rows = Vec::new();
    for (key, msgs) in &model.group.direct_conversations {
        if msgs.is_empty() { continue; }
        let (a, b) = key.split_once(':').unwrap();
        let name_a = model.member_name(a);
        let name_b = model.member_name(b);
        let count = msgs.len();
        let last = msgs.last().unwrap();
        let preview: String = last.content.chars().take(30).collect();
        rows.push(render_summary_row(
            format!("💬 {} ↔ {}（{} 条，最新：{}…）", name_a, name_b, count, preview)
        ));
    }
    rows
}
```

摘要行样式：浅色背景 + 小字号 + 可点击（点击展开细节——P1 先做折叠行，展开交互后续）。

## 七、删除清单

| 删除项 | 文件 | 行数 |
|---|---|---|
| `blocker.rs` 整个文件 | crates/panel_agent_group/src/blocker.rs | 241 |
| `scaleout.rs` 整个文件 | crates/panel_agent_group/src/scaleout.rs | 251 |
| `collab.md` | docs/agent-team/collab.md | 79 行 |
| `AGENT_GROUP_ROUTING_STATE_SYNC_DESIGN.md` | 根目录 | 旧设计 |
| `AgentGroup.open_blockers` 字段 | lib.rs | - |
| `observe_message_for_blockers` | lib.rs | ~60 |
| `escalate_stale_blockers` | model.rs | ~15 |
| `push_unknown_mention` / `unknown_mention_message` | model.rs/lib.rs | ~15 |
| `role_base_of` 从 scaleout 迁到 lib.rs | - | 保留函数，删文件 |
| **合计** | | **~660 行** |

## 八、截图粘贴修复（单独修，不在重构主路径）

### 8.1 已确认的事实

- `delegate_paste_handling = true` 已生效（`[paste] delegate=true`）
- `handle_paste` 被调到了
- 但 `has_image = false`——剪贴板读不到图片数据

### 8.2 待查

macOS 截图剪贴板的 UTI 可能不在 `supported_pasteboard_types`（png/jpeg/gif/webp/svg）里。已加诊断 dump 所有 UTI 到 `/tmp/paste_diag.log`。下一步：用户粘贴一次 → 读 UTI 列表 → 确认截图存的是什么类型 → 补到 `read_image_data_from_pasteboard` 的支持列表里。

如果是 `public.tiff`（macOS 截屏有时存 tiff），补：
```rust
ns_string!("public.tiff"),
// ...
"public.tiff" => "image/tiff",
```

## 九、存档兼容

| 新字段 | serde default | 旧存档行为 |
|---|---|---|
| `channel` | `Broadcast` | 旧消息全当群发 |
| `direct_conversations` | 空 HashMap | 无私聊历史 |
| `last_seen_seq` | 空 HashMap | 无新鲜度记录 |
| 删除 `open_blockers` | - | serde 忽略旧 JSON 里的多余字段 |

无需数据迁移脚本——serde default 自动兜底。

## 十、实施步骤

### 当前代码状态（全面检查后）

**已落地**（之前某轮改的，不用重做）：
- ✅ `MessageChannel` enum（Broadcast/Direct）—— lib.rs:261
- ✅ `GroupMessage.channel` 字段 + serde default —— lib.rs:241
- ✅ `AgentGroup.direct_conversations` 字段 + serde default —— lib.rs:421
- ✅ `open_blockers` 已从 AgentGroup 删除
- ✅ blocker.rs / scaleout.rs 文件已删除（只剩 ghost/handoff/signals）

**未落地**（本次要做的）：
- ❌ `push_whisper` / `conversation_key` / `whisper_context_for` 方法
- ❌ `push_message` 分通道
- ❌ `last_seen_seq` / `freshness_lag` / `mark_seen`（简化 Freshness Gate）
- ❌ `route_channel` 路由判定函数
- ❌ `dispatch_agent_turn` 重写
- ❌ prompt 极简重写
- ❌ 删除补丁机制
- ❌ UI Whisper 折叠摘要
- ❌ 截图粘贴修复
- ❌ 多 CLI 后端支持（claude/codex/trae）

### 步骤

| 步骤 | 内容 | 优先级 | 预估 | 状态 |
|---|---|---|---|---|
| 1 | MessageChannel + GroupMessage.channel | P0 | +30 行 | ✅ 已有 |
| 2 | AgentGroup + direct_conversations | P0 | +70 行 | ✅ 已有 |
| 3 | push_whisper + conversation_key + whisper_context_for 方法 | P0 | +50 行 | ❌ 待做 |
| 4 | push_message 分通道 | P0 | 改 20 行 | ❌ 待做 |
| 5 | last_seen_seq + freshness_lag + mark_seen | P1 | +25 行 | ❌ 待做 |
| 6 | route_channel 路由判定函数 | P0 | +20 行 | ❌ 待做 |
| 7 | prompt 极简重写（删约束/overlay + 新模板） | P0 | -800 行 +50 行 | ❌ 待做 |
| 8 | dispatch_agent_turn 重写 | P0 | -235 行 +130 行 | ❌ 待做 |
| 9 | 删除补丁机制 | P0 | -235 行 | ❌ 待做 |
| 10 | UI：Whisper 折叠摘要行 | P1 | +40 行 | ❌ 待做 |
| 11 | 截图粘贴：补剪贴板 UTI 支持 | P0 | +5 行 | ❌ 待做 |
| 12 | 多 CLI 后端：抽象 CliBackend trait | P1 | +60 行 | ❌ 待做 |
| 13 | 编译 + 推演验证 | P0 | - | ❌ 待做 |

## 十一、多 CLI 后端支持

### 11.1 问题

当前 `run_agent_cli` 硬编码 `claude -p --permission-mode bypassPermissions`。
要支持 codex/trae/gemini 等，参数格式不同。

### 11.2 设计：CliBackend trait

```rust
/// CLI 后端抽象：不同 agent CLI 的参数构造。
pub trait CliBackend: Send + Sync {
    /// 可执行文件名（"claude" / "codex" / "trae"）
    fn binary(&self) -> &str;

    /// 构造非交互 one-shot 命令的参数。
    /// prompt 是完整提示词，bypass 是是否放行权限。
    fn build_args(&self, prompt: &str, bypass: bool) -> Vec<String>;
}

/// Claude Code CLI。
pub struct ClaudeBackend;
impl CliBackend for ClaudeBackend {
    fn binary(&self) -> &str { "claude" }
    fn build_args(&self, prompt: &str, bypass: bool) -> Vec<String> {
        let mut args = vec!["-p".to_string()];
        if bypass {
            args.push("--permission-mode".to_string());
            args.push("bypassPermissions".to_string());
        }
        args.push(prompt.to_string());
        args
    }
}

/// Codex CLI。
pub struct CodexBackend;
impl CliBackend for CodexBackend {
    fn binary(&self) -> &str { "codex" }
    fn build_args(&self, prompt: &str, _bypass: bool) -> Vec<String> {
        // codex 非交互模式参数（按实际 CLI 调整）
        vec!["--quiet".to_string(), prompt.to_string()]
    }
}

/// Trae CLI。
pub struct TraeBackend;
impl CliBackend for TraeBackend {
    fn binary(&self) -> &str { "trae" }
    fn build_args(&self, prompt: &str, _bypass: bool) -> Vec<String> {
        vec!["-p".to_string(), prompt.to_string()]
    }
}

/// 按成员的 harness_type 选后端。
pub fn backend_for(harness_type: &str) -> Box<dyn CliBackend> {
    match harness_type {
        "codex" => Box::new(CodexBackend),
        "trae" => Box::new(TraeBackend),
        _ => Box::new(ClaudeBackend), // 默认 claude
    }
}
```

### 11.3 run_agent_cli 改造

```rust
async fn run_agent_cli(
    backend: Box<dyn CliBackend>,
    member: String,
    prompt: String,
    workspace_dir: PathBuf,
    cancelled: Arc<AtomicBool>,
) -> AgentRunOutcome {
    let mut cmd = Command::new(backend.binary());
    for arg in backend.build_args(&prompt, /* bypass */ true) {
        cmd.arg(arg);
    }
    cmd.current_dir(&workspace_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // ... 其余逻辑不变（timeout/kill/exit 处理） ...
}
```

### 11.4 会话记录兼容

存档里 `GroupMember.harness_type` 已有字段（"claude"/"codex"/"trae"）。
dispatch 时按 `member.harness_type` 选后端，会话记录按成员隔离，天然支持混合后端。

---

**预估净减约 1500 行代码**（删约束+补丁），新增约 200 行（a2a 路由+多后端）。

## 十一、验证标准

| 验证项 | 方法 | 通过标准 |
|---|---|---|
| 不再重复消息 | 运行后查 archive | 无同内容连续 seq |
| 不再 @coordinator | agent 回复 | 无 @coordinator |
| Whisper 对话可见 | 群聊 UI | 显示折叠摘要行 |
| 群聊时间线干净 | UI | 只有 Broadcast 消息 |
| 不再中断 | 运行观察 | Whisper 两人对话自然结束 |
| prompt 简短 | build_agent_prompt 输出 | < 1000 字符 |
| 编译通过 | cargo check | 无 error |
| 存档兼容 | 旧 archive 加载 | 不 panic，旧消息当 Broadcast |
| 截图可粘贴 | 群聊输入框 Cmd+V | 插入 `[截图N]` token |
