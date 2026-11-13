//! Agent 群聊编排核心：管理「协调者 + 动态 worker」的群生命周期。
//!
//! 设计要点（对照 Orca 的层级编排模型简化而来）：
//! - 一个群（AgentGroup）默认只有一个协调者（coordinator），由 Claude Code agent 担任。
//! - 协调者根据用户需求**动态创建**不限数量的 worker，每个 worker 也是一个本地 harness agent。
//! - 所有成员**共享同一个 git worktree**（WorktreeMode::Shared），不做 per-worker 隔离。
//! - 本 crate 只负责内存状态编排与消息路由元数据，**不 spawn 任何进程**；
//!   真正的 agent 启动由 app 层对接 cute 已有的本地 harness 管道（`claude` / `codex` 等 CLI）。

pub mod cli_backend;
pub mod ghost;
pub mod handoff;
pub mod local_agent_detector;
pub mod signals;
pub mod storage;

pub use ghost::{ghost_target_check, ghost_target_check_full, GhostVerdict};
pub use handoff::{
    blocker_summary_of, truncate_chars, ArtifactKind, HandoffIncomplete, HandoffSpec, TaskArtifact,
    TaskBoardRow, BLOCKER_SUMMARY_MAX_CHARS, TERMINAL_ROWS_LIMIT,
};
pub use cli_backend::{
    backend_for, backend_for_with_endpoint, ClaudeBackend, CliBackend, CodexBackend,
    RemoteAgentError, RemoteAgentResponse, RemoteAgentStep, RemoteBackend, SessionSpec, TraeBackend,
};
pub use local_agent_detector::{
    agent_catalog, detect_local_agents, install_agent, AgentCatalogEntry, DetectedAgent,
};
pub use storage::{
    AgentConfig, AttachmentConfig, ConversationConfig, ConversationStorage,
    GroupConfig, GroupStorage, MessageConfig, MessageSenderConfig, MessageStatusConfig,
    PriorityConfig, ProjectConfig, SubtaskConfig, TaskConfig,
    TaskStatusConfig, TaskStorage, AgentStorage,
};

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

/// 每 role base 最多实例数（含基底原名）。与 ADR §11.6 对齐。
pub const MAX_ROLE_REPLICAS: u32 = 3;

/// 群总成员硬顶（含 coordinator）。与 ADR §11.6 对齐。
pub const MAX_GROUP_MEMBERS: usize = 16;

/// 运行期内存消息上限（治「跑久了卡死」根因 1）。
///
/// cuteui 无局部重绘：每帧 `timeline_messages` 与每次保存 `group.clone()` 的成本
/// 都 ∝ 内存里的消息总量。落盘副本早已截断（200 / 每对话 50），但内存态此前**只 push 不清**，
/// 于是会话越长每帧/每次克隆越贵，最终拖垮全窗口重排。这里给内存态设一个**远高于渲染窗口**
/// （`TIMELINE_MESSAGE_LIMIT=120`）的上限，超出即丢最早的、已滚出屏幕的远古气泡，
/// 把单帧成本钳成 O(上限) 的常数。
pub const MAX_IN_MEMORY_MESSAGES: usize = 1000;

/// 单条 Direct 私聊对话的内存上限（同理，对齐渲染窗口的放大余量）。
pub const MAX_IN_MEMORY_DIRECT_PER_CONV: usize = 200;

/// 剥实例后缀得到 role base。
///
/// **只**剥尾部 `-\d+`：
/// - `qa-2` → `qa`
/// - `product-manager-2` → `product-manager`（中间连字符保留）
/// - `product-manager` / `qa` → 原样
pub fn role_base_of(name: &str) -> &str {
    if let Some((head, tail)) = name.rsplit_once('-') {
        if !head.is_empty() && !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
            return head;
        }
    }
    name
}

/// 在已占用名字集合上生成下一实例名。
///
/// - 已有 `qa` → `Ok("qa-2")`
/// - 已有 `qa`/`qa-2` → `Ok("qa-3")`
/// - 已满 `MAX_ROLE_REPLICAS` → `Err("role_replica_cap_reached")`
/// - `base == "coordinator"` 或空 → `Err("cannot_spawn_coordinator_or_empty_base")`
pub fn next_instance_name<'a>(
    base: &str,
    existing_names: impl IntoIterator<Item = &'a str>,
) -> Result<String, &'static str> {
    if base == "coordinator" || base == "pm" || base.is_empty() {
        return Err("cannot_spawn_coordinator_or_empty_base");
    }
    let mut occupied: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    let mut has_base = false;
    for name in existing_names {
        if name == base {
            has_base = true;
            occupied.insert(1);
            continue;
        }
        if role_base_of(name) == base {
            if let Some((_, tail)) = name.rsplit_once('-') {
                if let Ok(n) = tail.parse::<u32>() {
                    if n >= 2 {
                        occupied.insert(n);
                    }
                }
            }
        }
    }
    if !has_base && occupied.is_empty() {
        return Ok(base.to_string());
    }
    if occupied.len() as u32 >= MAX_ROLE_REPLICAS {
        return Err("role_replica_cap_reached");
    }
    for n in 2..=MAX_ROLE_REPLICAS {
        if !occupied.contains(&n) {
            return Ok(format!("{base}-{n}"));
        }
    }
    Err("role_replica_cap_reached")
}

/// Agent 在群内的角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentRole {
    /// 协调者：接收用户需求、负责分工、可动态创建 worker。
    Coordinator,
    /// 工作 agent：由协调者创建，在共享 worktree 内执行具体任务。
    Worker,
}

/// Agent 的运行时状态（精简自 Orca 的 AGENT_STATUS_STATES）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentStatus {
    /// 正在工作。
    Working,
    /// 阻塞（如文件冲突、等待协调者决策）。
    Blocked,
    /// 等待输入/任务。
    Waiting,
    /// 已完成。
    Done,
    /// 创建中（harness 尚未回执）。
    Spawning,
    /// 回收中：DESPAWN 已受理，等待在途 hop 排空后摘表（ADR §11.5）。
    Retiring,
    /// 失败。
    Failed,
}

impl AgentStatus {
    /// 是否仍处于活跃工作状态（用于 UI 高亮）。
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Working | Self::Spawning)
    }

    /// 状态图标（用于 UI 显示）。
    pub fn icon(&self) -> &'static str {
        match self {
            Self::Working => "⚙️",
            Self::Blocked => "🚫",
            Self::Waiting => "⏳",
            Self::Done => "✅",
            Self::Spawning => "🚀",
            Self::Retiring => "🏁",
            Self::Failed => "❌",
        }
    }
}

/// Worktree 隔离策略。第一版只实现 Shared。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorktreeMode {
    /// 所有成员共享协调者的 worktree。
    Shared,
    /// （预留）每个 worker 独立 worktree —— Orca 默认模式，后续迭代可选。
    #[allow(dead_code)]
    Isolated,
}

/// 消息发送者类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageSender {
    /// 用户消息。
    User,
    /// Agent 消息（成员 id）。
    Agent(String),
    /// 系统消息。
    System,
}

/// 群内单个成员（协调者或 worker）的状态投影。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupMember {
    /// 群内唯一成员 id（与 harness 启动后回执的 pane/agent id 关联）。
    pub member_id: String,
    /// 展示名（如 "coordinator" / "worker-1" / 用户自定义）。
    pub name: String,
    /// 角色。
    pub role: AgentRole,
    /// 使用的本地 harness 类型（"claude" / "codex" / "gemini" / ...）。
    pub harness_type: String,
    /// 该成员对应的**用户自建 agent 存档 id**（`AgentConfig.id`，UUID）。
    ///
    /// 为什么必须有（审计幽灵成员 / 改名断链 / 按名查色三处同源隐患）：
    /// 成员名是**加群瞬间的名称快照**且不带 agent id，于是
    /// - 删掉 agent 后群里仍留着它，花名册照样列出、@ 起来还真去拉 CLI 进程；
    /// - 用户改了 agent 名，群里的旧名再也查不到头像色/配置，加同 id 的新名会被当成另一个人；
    /// - 名册只能按名回查，重名 agent 直接串号。
    /// 旧存档无此字段 → `None`（诚实表示"历史成员，无法回溯身份"），调用方按名兜底。
    #[serde(default)]
    pub agent_id: Option<String>,
    /// 远端 agent 端点 URL（如 "http://localhost:8080"）。
    /// 当此字段有值时，使用 HTTP 后端而非本地 CLI。
    pub endpoint_url: Option<String>,
    /// 运行时状态。
    pub status: AgentStatus,
    /// 当前正在处理的任务提示（最近一次分派/对话内容）。
    pub current_task: Option<String>,
    /// 关联的 worktree id（Shared 模式下所有成员相同）。
    pub worktree_id: Option<String>,
    /// 创建时间戳（ms）。
    pub created_at: u64,
    /// 最近更新时间戳（ms）。
    pub updated_at: u64,
}

impl GroupMember {
    /// 构建一个新成员（本地 CLI）。
    pub fn new(
        name: String,
        role: AgentRole,
        harness_type: String,
        worktree_id: Option<String>,
        now_ms: u64,
    ) -> Self {
        Self {
            member_id: Uuid::new_v4().to_string(),
            name,
            role,
            harness_type,
            // 未绑定用户自建 agent（扩编副本 / 协调者 / 直接按 harness 建的成员）。
            agent_id: None,
            endpoint_url: None,
            status: AgentStatus::Spawning,
            current_task: None,
            worktree_id,
            created_at: now_ms,
            updated_at: now_ms,
        }
    }

    /// 构建一个远端 agent 成员（通过 HTTP endpoint 通信）。
    pub fn new_remote(
        name: String,
        role: AgentRole,
        endpoint_url: String,
        worktree_id: Option<String>,
        now_ms: u64,
    ) -> Self {
        Self {
            member_id: Uuid::new_v4().to_string(),
            name,
            role,
            harness_type: "remote".to_string(),
            // 远端成员同样可绑定用户自建 agent；默认未绑定。
            agent_id: None,
            endpoint_url: Some(endpoint_url),
            status: AgentStatus::Spawning,
            current_task: None,
            worktree_id,
            created_at: now_ms,
            updated_at: now_ms,
        }
    }

    /// 是否为远端 agent（有 endpoint_url）。
    pub fn is_remote(&self) -> bool {
        self.endpoint_url.is_some()
    }

    /// 更新状态并刷新时间戳。
    pub fn set_status(&mut self, status: AgentStatus, now_ms: u64) {
        self.status = status;
        self.updated_at = now_ms;
    }

    /// 设置当前任务。
    pub fn set_task(&mut self, task: Option<String>, now_ms: u64) {
        self.current_task = task;
        self.updated_at = now_ms;
    }
}

/// 一条群聊消息（无论来自用户、协调者还是 worker）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupMessage {
    pub id: String,
    /// 全群单调递增序号；push 入列时由 AgentGroup.next_seq 分配。
    /// 构造时为 0（哨兵），旧存档无此字段 serde default → 0；不补序。
    #[serde(default)]
    pub seq: u64,
    /// 发送者。
    pub sender: MessageSender,
    /// 接收者成员 id；"all" 表示群发（如发给协调者）。
    pub recipient_id: String,
    pub content: String,
    pub timestamp_ms: u64,
    /// 消息类型（用于 UI 渲染）。
    pub message_type: MessageType,
    /// 随消息附带的截图绝对路径（粘贴截图发图）。旧存档无此字段，serde default 兜底。
    #[serde(default)]
    pub image_paths: Vec<String>,
    /// 系统消息标记位（UnknownMention 等）。旧存档无此字段 → false；
    /// 判定请用 `is_system()`，它对旧存档按 message_type==System 兜底。
    #[serde(default)]
    pub is_system: bool,
    /// 消息投递通道。旧存档无此字段 → serde default = Broadcast（兼容）。
    #[serde(default = "default_channel_broadcast")]
    pub channel: MessageChannel,
}

/// 消息类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageType {
    /// 普通对话消息。
    Chat,
    /// 任务分派消息。
    TaskDispatch,
    /// 任务完成消息。
    TaskComplete,
    /// 系统通知。
    System,
    /// 错误消息。
    Error,
}

/// 消息投递通道。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageChannel {
    /// 群聊时间线：所有人可见，UI 渲染为气泡。
    Broadcast,
    /// a2a 定向：只投递给 recipient，不进群聊时间线。
    Direct,
}

/// serde default：旧存档无 channel 字段时默认为 Broadcast。
fn default_channel_broadcast() -> MessageChannel {
    MessageChannel::Broadcast
}

impl GroupMessage {
    /// 创建用户消息。
    pub fn user_message(content: String, recipient_id: String, now_ms: u64) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            seq: 0,
            sender: MessageSender::User,
            recipient_id,
            content,
            timestamp_ms: now_ms,
            message_type: MessageType::Chat,
            image_paths: Vec::new(),
            is_system: false,
            channel: MessageChannel::Broadcast,
        }
    }

    /// 创建带截图附件的用户消息（粘贴截图发图）。
    pub fn user_message_with_images(
        content: String,
        recipient_id: String,
        image_paths: Vec<String>,
        now_ms: u64,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            seq: 0,
            sender: MessageSender::User,
            recipient_id,
            content,
            timestamp_ms: now_ms,
            message_type: MessageType::Chat,
            image_paths,
            is_system: false,
            channel: MessageChannel::Broadcast,
        }
    }

    /// 创建 agent 消息。
    pub fn agent_message(
        agent_id: String,
        content: String,
        recipient_id: String,
        now_ms: u64,
        channel: MessageChannel,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            seq: 0,
            sender: MessageSender::Agent(agent_id),
            recipient_id,
            content,
            timestamp_ms: now_ms,
            message_type: MessageType::Chat,
            image_paths: Vec::new(),
            is_system: false,
            channel,
        }
    }

    /// 创建系统消息。
    pub fn system_message(content: String, now_ms: u64) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            seq: 0,
            sender: MessageSender::System,
            recipient_id: "all".to_string(),
            content,
            timestamp_ms: now_ms,
            message_type: MessageType::System,
            image_paths: Vec::new(),
            is_system: true,
            channel: MessageChannel::Broadcast,
        }
    }

    /// 创建任务分派消息。
    pub fn task_dispatch_message(
        from_agent: String,
        to_agent: String,
        task: String,
        now_ms: u64,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            seq: 0,
            sender: MessageSender::Agent(from_agent),
            recipient_id: to_agent,
            content: task,
            timestamp_ms: now_ms,
            message_type: MessageType::TaskDispatch,
            image_paths: Vec::new(),
            is_system: false,
            channel: MessageChannel::Direct,
        }
    }

    /// 是否为系统消息（UnknownMention 等）。
    ///
    /// 对旧存档（无 `is_system` 字段）按 `message_type == System` 兜底，
    /// dispatch 解析侧据此跳过系统消息，避免系统通知被当成触发源扇出。
    pub fn is_system(&self) -> bool {
        self.is_system || self.message_type == MessageType::System
    }
}

/// worker 注入上下文的预算配置：控制群聊变长后的 token 膨胀。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBudget {
    /// 注入给 worker 的最近消息条数上限（按与该成员相关的消息过滤后取尾）。
    pub recent_message_count: usize,
    /// 单条消息注入时的最大字符数（超出截断，加省略号标记）。
    pub max_message_chars: usize,
}

impl Default for ContextBudget {
    fn default() -> Self {
        Self {
            recent_message_count: 20,
            max_message_chars: 400,
        }
    }
}

/// 旧存档缺 `AgentGroup.next_seq` 时的 serde 默认：从 1 起算。
/// legacy 消息 seq 保持 0（哨兵），不补序；恢复后第一条新消息拿 seq=1，不撞。
fn default_next_seq() -> u64 {
    1
}

/// 旧存档缺 `AgentGroup.default_harness` 时的 serde 默认：回落 "claude"。
fn default_harness() -> String {
    "claude".to_string()
}

/// 存档归属类型。单 agent 会话与多 agent 工作群**共用同一套运行时与存档格式**
/// （成员/消息/relay/持久化零改动复用），但展示位置不同：工作群进右栏群列表，
/// 单 agent 会话只属于左栏那个 agent，不该混进群列表。
///
/// 旧存档无此字段 → `Workgroup`（旧存档都是用户显式建的群，语义正确）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GroupKind {
    /// 用户显式创建的多 agent 工作群（右栏群列表展示）。
    #[default]
    Workgroup,
    /// 点左栏某个 agent 产生的单 agent 会话（由该 agent 承载，不进群列表）。
    AgentConversation,
}

/// 一个 Agent 群：一个协调者 + 动态 worker 集合。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentGroup {
    pub id: String,
    /// 存档主键（等于存档文件名派生源）。**创建后永不修改** —— 改名只动
    /// [`AgentGroup::display_name`]（A3）。
    pub name: String,
    /// 展示用群名（A3）。用户可见、可改。
    /// 旧档无此字段 → `serde(default)` 为空串，**渲染必须经 [`AgentGroup::display_label`]
    /// 回落到 `name`**，否则所有存量群一上线就显示空白。
    #[serde(default)]
    pub display_name: String,
    /// 协调者成员 id。
    pub coordinator_id: String,
    /// 所有成员（含协调者），以 member_id 为键。
    pub members: HashMap<String, GroupMember>,
    /// 共享 worktree 的 id（Shared 模式）。
    pub shared_worktree_id: Option<String>,
    pub worktree_mode: WorktreeMode,
    /// 群聊消息流：只有 Broadcast 消息。
    pub messages: Vec<GroupMessage>,
    /// a2a 定向对话：Direct 消息按对话分组。
    /// key = 对话键（排序后的 "memberA:memberB"）。
    /// 旧存档无此字段 → serde default = 空 HashMap。
    #[serde(default)]
    pub direct_conversations: HashMap<String, Vec<GroupMessage>>,
    /// 新鲜度：每个 agent 上次注入上下文时看到的最新 seq。
    /// dispatch 前检查 lag，差太大则强制刷新上下文注入。
    /// 旧存档无此字段 → serde default = 空。
    #[serde(default)]
    pub last_seen_seq: HashMap<String, u64>,
    /// 下一条消息的全群序号；push 时自增分配。旧存档无此字段 serde default → 1 起算。
    #[serde(default = "default_next_seq")]
    pub next_seq: u64,
    /// 群状态版本号；每次 mutation（push 消息 / 改成员状态 / 改任务状态）+1。
    /// 旧存档无此字段 serde default → 0；不补历史序号。
    #[serde(default)]
    pub revision: u64,
    /// 默认使用的 cwork 技能列表（如 ["cwork-do", "cwork-implement"]）。
    /// 所有成员在群内工作时默认使用这些技能。
    pub default_skills: Vec<String>,
    /// 默认 harness 类型（如 "claude" / "openbot"）。
    /// 扩编 worker 时若未指定 harness，则使用此默认值。
    #[serde(default = "default_harness")]
    pub default_harness: String,
    /// 活跃任务列表。
    pub active_tasks: Vec<AgentTask>,
    /// 上下文预算；旧存档缺字段 → serde default。
    #[serde(default)]
    pub context_budget: ContextBudget,
    /// 存档归属类型（工作群 vs 单 agent 会话）。旧存档缺字段 → `Workgroup`。
    /// 用途见 [`GroupKind`]：单 agent 会话复用群运行时但不得出现在右栏群列表。
    #[serde(default)]
    pub kind: GroupKind,
    /// N3 安全边界：本群是否允许 worker 以 `bypassPermissions` 无确认执行命令/读写。
    /// **默认关**（`#[serde(default)]` → 旧档/新档一律 false）：安全边界默认拒绝，
    /// 用户必须在聊天输入框显式打开并留审计记录，worker 才会带 bypass。
    #[serde(default)]
    pub bypass_permissions: bool,
    /// F4：群用途描述。此前 `AgentGroup` 根本没有该字段（审计 O13），侧栏 `description` 恒 None；
    /// 现补齐为权威存档字段，群 tab 设置条可编辑并持久化。旧档无字段 → 空串。
    #[serde(default)]
    pub description: String,
    pub created_at: u64,
    pub updated_at: u64,
}

/// Agent 任务。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTask {
    pub id: String,
    /// 任务分派者（通常是协调者）。
    pub assignee_id: String,
    /// 任务执行者。
    pub worker_id: String,
    /// 任务描述。
    pub description: String,
    /// 任务状态。
    pub status: TaskStatus,
    /// 创建时间。
    pub created_at: u64,
    /// 更新时间。
    pub updated_at: u64,
    /// US-1：分派消息锚点；旧存档缺字段 → None。
    #[serde(default)]
    pub dispatch_message_id: Option<String>,
    /// US-2 交接契约；旧存档缺字段 → Default。
    #[serde(default)]
    pub handoff: HandoffSpec,
    /// 新任务默认 true；`#[serde(default)]` → false 兼容旧 JSON。
    #[serde(default)]
    pub handoff_enforced: bool,
}

/// 任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::InProgress => "InProgress",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

impl AgentTask {
    /// 新建任务：默认开启 handoff 强制（B1 新派路径）。
    pub fn new(assignee_id: String, worker_id: String, description: String, now_ms: u64) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            assignee_id,
            worker_id,
            description,
            status: TaskStatus::Pending,
            created_at: now_ms,
            updated_at: now_ms,
            dispatch_message_id: None,
            handoff: HandoffSpec::default(),
            handoff_enforced: true,
        }
    }

    pub fn set_status(&mut self, status: TaskStatus, now_ms: u64) {
        self.status = status;
        self.updated_at = now_ms;
    }

    /// 是否允许在无 override 时标 Completed（写入面 B）。
    pub fn handoff_satisfied(&self, artifacts: &[TaskArtifact], acceptance_hits: &[String]) -> bool {
        if !self.handoff_enforced {
            return true;
        }
        let has_artifacts = !artifacts.is_empty() || !self.handoff.artifact_refs.is_empty();
        let has_hit = acceptance_hits.iter().any(|h| {
            self.handoff
                .acceptance
                .iter()
                .any(|a| a == h)
        });
        has_artifacts || has_hit
    }
}

impl AgentGroup {
    /// 展示名（A3 唯一入口）：`display_name` 为空（旧档 / 未经 UI 建程）时回落主键 `name`。
    ///
    /// 侧栏标题、tab 标题、事件载荷的"给人看的那一份"都必须走这里；
    /// 反过来，**寻址/读写存档仍一律用 `name`**，两者不可混用。
    pub fn display_label(&self) -> String {
        let trimmed = self.display_name.trim();
        if trimmed.is_empty() {
            self.name.clone()
        } else {
            trimmed.to_string()
        }
    }

    /// 创建新群。**扁平模型：不预置任何成员/协调者**，成员全部由用户后续添加。
    /// `coordinator_id` 置空串表示「暂无协调者」；所有依赖协调者的路径都对空值安全降级。
    pub fn new(
        name: String,
        coordinator_harness: String,
        shared_worktree_id: Option<String>,
        now_ms: u64,
    ) -> Self {
        // 默认 harness（成员未指定时沿用）。注意：这里不再创建任何默认成员。
        let default_harness = coordinator_harness.clone();

        // 扁平模型：群成员为空，由用户自建 agent 后加入。
        let members = HashMap::new();
        let coordinator_id = String::new();

        // 默认使用 cwork 技能
        let default_skills = vec![
            "cwork-do".to_string(),
            "cwork-implement".to_string(),
        ];


        Self {
            id: Uuid::new_v4().to_string(),
            // 建群即定名：展示名初值 = 主键，之后改名只动 `display_name`（A3）。
            // 必须写在 `name` 之前 —— 下一行会把 `name` move 走。
            display_name: name.clone(),
            name,
            coordinator_id,
            members,
            shared_worktree_id,
            worktree_mode: WorktreeMode::Shared,
            messages: Vec::new(),
            direct_conversations: HashMap::new(),
            last_seen_seq: HashMap::new(),
            next_seq: 1,
            revision: 0,
            default_skills,
            default_harness,
            active_tasks: Vec::new(),
            context_budget: ContextBudget::default(),
            // 默认「工作群」；`ensure_agent_conversation_group` 建单 agent 会话时显式改成
            // `AgentConversation`，右栏群列表据此过滤、不被单聊污染。
            kind: GroupKind::default(),
            // N3：安全边界默认拒绝 —— 新群一律不 bypass，用户在输入框显式开启才生效。
            bypass_permissions: false,
            // F4：新群描述留空，用户在群 tab 设置条里补。
            description: String::new(),
            created_at: now_ms,
            updated_at: now_ms,
        }
    }

    /// 创建新群，并添加协调者的初始化问候消息（协调者先说话）。
    pub fn new_with_greeting(
        name: String,
        coordinator_harness: String,
        shared_worktree_id: Option<String>,
        now_ms: u64,
    ) -> Self {
        let mut group = Self::new(name, coordinator_harness, shared_worktree_id, now_ms);

        // 扁平模型：不预置协调者、不列出任何默认团队成员。
        // 仅发一条中性系统提示，告诉用户群是空的、需要自己添加 agent。
        let note = "👋 群已创建。这里还没有成员——请在左侧 Agent 列表创建你的 agent，\
            然后添加进群成员开始协作。";
        let msg = GroupMessage::system_message(note.to_string(), now_ms);
        group.push_message(msg);
        group
    }

    /// 添加一个 worker 成员（由协调者动态创建时调用）。
    pub fn add_worker(
        &mut self,
        name: String,
        harness_type: String,
        now_ms: u64,
    ) -> String {
        self.add_worker_bound(name, harness_type, None, now_ms)
    }

    /// [`add_worker`] 的**绑定版**：成员带上用户自建 agent 的 `agent_id`（B1）。
    ///
    /// 有了它，"删 agent → 群里清掉幽灵成员"、"改 agent 名 → 群里同步改名"、
    /// "头像色按身份而不是按名字字符串猜"才都有可靠依据。
    /// 按名匹配去重是**不安全**的：重名 agent 会被误判成同一成员（审计 R2 的可见症状）。
    pub fn add_worker_bound(
        &mut self,
        name: String,
        harness_type: String,
        agent_id: Option<String>,
        now_ms: u64,
    ) -> String {
        let worker = GroupMember {
            agent_id,
            ..GroupMember::new(
                name,
                AgentRole::Worker,
                harness_type,
                self.shared_worktree_id.clone(),
                now_ms,
            )
        };
        let id = worker.member_id.clone();
        self.members.insert(id.clone(), worker);
        self.revision = self.revision.saturating_add(1);
        self.updated_at = now_ms;
        id
    }

    /// 是否已有该 agent 的成员。判定优先用 `agent_id`，只有历史成员（无 id）才按名兜底。
    pub fn has_agent_member(&self, agent_id: &str, name: &str) -> bool {
        self.members.values().any(|m| match &m.agent_id {
            Some(id) => id == agent_id,
            // 旧存档成员没有 agent_id：只能按名比对，宁可判"已在"也不重复加同一身份。
            None => m.name == name,
        })
    }

    /// 按 agent id 找成员 id（供删/改名级联使用）。
    pub fn member_id_of_agent(&self, agent_id: &str) -> Option<String> {
        self.members
            .iter()
            .find(|(_, m)| m.agent_id.as_deref() == Some(agent_id))
            .map(|(id, _)| id.clone())
    }

    /// 把某 agent 的成员改名（agent 改名级联）。返回是否有改动。
    pub fn rename_member_of_agent(&mut self, agent_id: &str, new_name: &str, now_ms: u64) -> bool {
        let mut changed = false;
        for m in self.members.values_mut() {
            if m.agent_id.as_deref() == Some(agent_id) {
                m.name = new_name.to_string();
                m.updated_at = now_ms;
                changed = true;
            }
        }
        if changed {
            self.revision = self.revision.saturating_add(1);
            self.updated_at = now_ms;
        }
        changed
    }

    /// 移除某 agent 的成员（删 agent 级联）。返回移除个数。
    pub fn remove_members_of_agent(&mut self, agent_id: &str, now_ms: u64) -> usize {
        let before = self.members.len();
        self.members
            .retain(|_, m| m.agent_id.as_deref() != Some(agent_id));
        let removed = before - self.members.len();
        if removed > 0 {
            self.revision = self.revision.saturating_add(1);
            self.updated_at = now_ms;
        }
        removed
    }

    /// 按 member_id 摘除 worker（DESPAWN 在途排空后调用）。禁止删协调者。
    pub fn remove_worker(&mut self, member_id: &str, now_ms: u64) -> Result<(), &'static str> {
        if member_id == self.coordinator_id {
            return Err("cannot_remove_coordinator");
        }
        if self.members.remove(member_id).is_none() {
            return Err("member_not_found");
        }
        self.revision = self.revision.saturating_add(1);
        self.updated_at = now_ms;
        Ok(())
    }

    /// 是否仍有未完成任务引用该 worker（Pending/InProgress）。
    pub fn has_inflight_dispatch(&self, member_id: &str) -> bool {
        self.active_tasks.iter().any(|t| {
            t.worker_id == member_id
                && matches!(t.status, TaskStatus::Pending | TaskStatus::InProgress)
        })
    }

    /// 追加一条消息。
    ///
    /// seq 在此分配：取 `next_seq`，写入消息后自增。构造器留下的 seq=0 哨兵
    /// 在这里被真实序号覆盖；旧存档反序列化的消息 seq 保持原值不补序。
    /// 这是消息流的唯一写入入口，revision 同步 +1。
    ///
    /// 按 channel 分流：Broadcast 入群聊时间线，Direct 入对话表。
    pub fn push_message(&mut self, msg: GroupMessage) {
        match msg.channel {
            MessageChannel::Broadcast => self.push_broadcast(msg),
            MessageChannel::Direct => self.push_direct_message(msg),
        }
    }

    /// Broadcast 消息入群聊时间线（保留现有 5s 去重闸口）。
    fn push_broadcast(&mut self, mut msg: GroupMessage) {
        // 幂等去重闸口：同一 sender 在 5 秒内连发完全相同内容 → 丢弃第 2 条起。
        //
        // 背景：archive 证据显示 pm/architect/backend 的回复被 push 2~5 次
        //（seq 连续、内容逐字节相同、timestamp_ms 相差 1ms~500ms）。
        // 根因是上游 dispatch/回调层对同一回合触发了多次写入（具体入口待 backtrace 定位），
        // 纯静态追不到，故在最后闸口止血。
        //
        // 窗口=5s：archive 重复全在 500ms 内，5s 足够覆盖；同时正常协作里
        // 同一 agent 在 5s 内逐字重复回复几乎不可能（除非是 bug），
        // 误杀率可忽略。用户连发相同消息导致 pm 回相同话的概率极低，
        // 且即使误杀也只丢一条重复气泡，不影响功能。
        if let Some(last) = self
            .messages
            .iter()
            .rev()
            .find(|m| m.sender == msg.sender)
        {
            let dup = last.content == msg.content
                && msg.timestamp_ms.saturating_sub(last.timestamp_ms) < 5_000;
            if dup {
                // 抓真凶：第 2 条起打调用栈，定位是哪个上层路径在短时内连调 push_message。
                // （backtrace 开销只在命中去重时产生，且采样以降低热路径开销。）
                thread_local! {
                    static DUP_COUNT: std::cell::RefCell<u32> = const { std::cell::RefCell::new(0) };
                }
                let should_capture = DUP_COUNT.with(|cell| {
                    let mut count = cell.borrow_mut();
                    *count = count.saturating_add(1);
                    // 每 10 次重复消息只捕获 1 次 backtrace
                    *count % 10 == 0
                });

                let bt = if should_capture {
                    format!("{}", std::backtrace::Backtrace::force_capture())
                } else {
                    "<sampled: skipped to reduce overhead>".to_string()
                };

                log::warn!(
                    target: "agent_group",
                    "push_message_dedup sender={:?} seq_hint={} ts={} delta_ms={} content_head={} bt={}",
                    msg.sender,
                    self.next_seq,
                    msg.timestamp_ms,
                    msg.timestamp_ms.saturating_sub(last.timestamp_ms),
                    msg.content.chars().take(30).collect::<String>(),
                    bt
                );
                return;
            }
        }
        msg.seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        self.updated_at = msg.timestamp_ms;
        self.revision = self.revision.saturating_add(1);
        self.messages.push(msg);
        // 内存上限：丢最早的、已滚出渲染窗口的远古气泡，把每帧/每次克隆成本钳成常数。
        if self.messages.len() > MAX_IN_MEMORY_MESSAGES {
            let excess = self.messages.len() - MAX_IN_MEMORY_MESSAGES;
            self.messages.drain(0..excess);
        }
    }

    /// 投递一条 Direct 消息：进对应对话表，不进群聊时间线。
    ///
    /// 同样走 5s 去重闸口逻辑。
    pub fn push_direct_message(&mut self, mut msg: GroupMessage) {
        // 5s 去重闸口（同 push_broadcast）
        let key = self.direct_conversation_key(&msg);
        if let Some(msgs) = self.direct_conversations.get(&key) {
            if let Some(last) = msgs.iter().rev().filter(|m| m.sender == msg.sender).last() {
                let dup = last.content == msg.content
                    && msg.timestamp_ms.saturating_sub(last.timestamp_ms) < 5_000;
                if dup {
                    log::warn!(
                        target: "agent_group",
                        "push_direct_message_dedup sender={:?} key={} ts={} delta_ms={} content_head={}",
                        msg.sender,
                        key,
                        msg.timestamp_ms,
                        msg.timestamp_ms.saturating_sub(last.timestamp_ms),
                        msg.content.chars().take(30).collect::<String>()
                    );
                    return;
                }
            }
        }
        msg.seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        self.updated_at = msg.timestamp_ms;
        self.revision = self.revision.saturating_add(1);
        let convo = self.direct_conversations.entry(key).or_default();
        convo.push(msg);
        // 内存上限：单对话超限丢最早（已滚出窗口）的消息，防长会话私聊无限增长。
        if convo.len() > MAX_IN_MEMORY_DIRECT_PER_CONV {
            let excess = convo.len() - MAX_IN_MEMORY_DIRECT_PER_CONV;
            convo.drain(0..excess);
        }
    }

    /// 群时间线：Broadcast 组播与各条 Direct 私聊按 `seq` 合并，取最近 `limit` 条。
    ///
    /// Direct 消息此前只躺在 `direct_conversations` 里、不参与渲染，导致用户看不到
    /// agent 之间的协作过程（界面表现为"agent 在干活但没反应"）。渲染层用弱化样式展示它们，
    /// 与组播消息区分。`seq` 由同一个 `next_seq` 分配，合并后即为全局时间序；
    /// 旧存档的 `seq` 可能为 0，用时间戳兜底排序。
    pub fn timeline_messages(&self, limit: usize) -> Vec<&GroupMessage> {
        // 热路径：每帧 render 都会调用。消息按 seq 追加，Broadcast 本身已有序；
        // 有 Direct 时才需要合并。超过 limit 时用 select_nth（O(n)）取末窗，
        // 只对窗口做排序，避免每次全量 O(n log n)。
        if limit == 0 {
            return Vec::new();
        }
        let direct_count: usize = self.direct_conversations.values().map(|v| v.len()).sum();
        if direct_count == 0 {
            let n = self.messages.len();
            if n <= limit {
                return self.messages.iter().collect();
            }
            return self.messages[n - limit..].iter().collect();
        }

        // TaskDispatch 类型的私聊消息是内部任务记录（dispatch_task 自动复述
        // 派工内容），pm 的原话已作为 Broadcast 进了时间线——再合并渲染就是
        // 同一句话显示两遍。真人团队模式下派工记录不进聊天流。
        let mut all: Vec<&GroupMessage> = self
            .messages
            .iter()
            .chain(
                self.direct_conversations
                    .values()
                    .flat_map(|msgs| msgs.iter())
                    .filter(|m| m.message_type != MessageType::TaskDispatch),
            )
            .collect();
        if all.len() > limit {
            let split_at = all.len() - limit;
            all.select_nth_unstable_by_key(split_at, |m| (m.seq, m.timestamp_ms));
            all = all.split_off(split_at);
        }
        all.sort_by_key(|m| (m.seq, m.timestamp_ms));
        all
    }

    /// 对话键：两个 member_id 排序后拼接，保证 A:B 和 B:A 是同一个 key。
    fn direct_conversation_key(&self, msg: &GroupMessage) -> String {
        let sender_id = match &msg.sender {
            MessageSender::Agent(id) => id.clone(),
            _ => return "unknown".to_string(),
        };
        let mut pair = [sender_id.as_str(), msg.recipient_id.as_str()];
        pair.sort();
        format!("{}:{}", pair[0], pair[1])
    }

    /// 获取某 agent 参与的所有 Direct 对话（按时间序合并，最近 N 条）。
    ///
    /// 包含该 agent 发出的和发给该 agent 的消息。
    pub fn direct_context_for(&self, member_id: &str, limit: usize) -> Vec<&GroupMessage> {
        if limit == 0 {
            return Vec::new();
        }
        let mut all: Vec<&GroupMessage> = self
            .direct_conversations
            .values()
            .flat_map(|msgs| msgs.iter())
            .filter(|m| match &m.sender {
                MessageSender::Agent(id) => id == member_id || m.recipient_id == member_id,
                _ => m.recipient_id == member_id,
            })
            .collect();
        // 旧实现扫两遍（发出的 + 收到的），这里合并成一次过滤。
        if all.len() > limit {
            let split_at = all.len() - limit;
            all.select_nth_unstable_by_key(split_at, |m| m.timestamp_ms);
            all = all.split_off(split_at);
        }
        all.sort_by_key(|m| m.timestamp_ms);
        all
    }

    /// 新鲜度检查（简化 Freshness Gate）：agent 落后当前 seq 多少条。
    /// dispatch 前调用，lag 过大说明 agent 的上下文已过时（基于旧群状态回复）。
    /// 旧存档无 last_seen_seq → 返回当前 seq（视为完全过时，会触发刷新）。
    pub fn freshness_lag(&self, agent_id: &str) -> u64 {
        let last = self.last_seen_seq.get(agent_id).copied().unwrap_or(0);
        self.next_seq.saturating_sub(last)
    }

    /// 标记 agent 已看到当前 seq（上下文注入后 / dispatch 时调用）。
    /// 保证下一轮 dispatch 的 lag 从当前点起算。
    pub fn mark_seen(&mut self, agent_id: &str) {
        self.last_seen_seq.insert(agent_id.to_string(), self.next_seq);
    }

    /// 获取协调者引用。
    pub fn coordinator(&self) -> Option<&GroupMember> {
        self.members.get(&self.coordinator_id)
    }

    /// 获取协调者可变引用。
    pub fn coordinator_mut(&mut self) -> Option<&mut GroupMember> {
        self.members.get_mut(&self.coordinator_id)
    }

    /// 获取所有 worker（不含协调者）。
    pub fn workers(&self) -> impl Iterator<Item = &GroupMember> {
        self.members
            .values()
            .filter(|m| m.role == AgentRole::Worker)
    }

    /// 根据成员名查找（用于 @worker 解析）。
    pub fn find_member_by_name(&self, name: &str) -> Option<&GroupMember> {
        self.members
            .values()
            .find(|m| m.name.eq_ignore_ascii_case(name))
    }

    /// 根据成员名查找（可变）。
    pub fn find_member_by_name_mut(&mut self, name: &str) -> Option<&mut GroupMember> {
        self.members
            .values_mut()
            .find(|m| m.name.eq_ignore_ascii_case(name))
    }

    /// 根据成员 id 查找。
    pub fn find_member_by_id(&self, id: &str) -> Option<&GroupMember> {
        self.members.get(id)
    }

    /// 根据成员 id 查找（可变）。
    pub fn find_member_by_id_mut(&mut self, id: &str) -> Option<&mut GroupMember> {
        self.members.get_mut(id)
    }

    /// 创建任务并分派给 worker。
    ///
    /// 顺序硬约束：先造 `TaskDispatch` msg → 写 `dispatch_message_id` → push task → push msg。
    /// 新任务 `handoff_enforced=true`。
    pub fn dispatch_task(
        &mut self,
        worker_id: String,
        description: String,
        now_ms: u64,
    ) -> String {
        let mut task = AgentTask::new(
            self.coordinator_id.clone(),
            worker_id.clone(),
            description.clone(),
            now_ms,
        );
        // 先造消息拿锚点，再写 task，再 push——保证 US-1 同源。
        let msg = GroupMessage::task_dispatch_message(
            self.coordinator_id.clone(),
            worker_id.clone(),
            description.clone(),
            now_ms,
        );
        task.dispatch_message_id = Some(msg.id.clone());
        let task_id = task.id.clone();
        self.active_tasks.push(task);

        if let Some(worker) = self.members.get_mut(&worker_id) {
            worker.set_status(AgentStatus::Working, now_ms);
            worker.set_task(Some(description), now_ms);
        }

        self.push_message(msg);
        task_id
    }

    /// 聊天型回合的派工：与 [`Self::dispatch_task`] 唯一区别是不强制交接物（`handoff_enforced=false`）。
    ///
    /// 群聊里 worker 的一次回复是对话，不存在"交付物/验收项"。若沿用严格门禁，
    /// 完成时只能传空产物（`close_task_with_handoff` 不伪造 override），任务会被永久钉在
    /// `InProgress`——成员永远无法回收（`despawn_worker_inner` 见到在途任务直接拒绝），
    /// 看板也会一直显示"缺交接物"。结构化派工仍应走 `dispatch_task`。
    pub fn dispatch_chat_task(
        &mut self,
        worker_id: String,
        description: String,
        now_ms: u64,
    ) -> String {
        let task_id = self.dispatch_task(worker_id, description, now_ms);
        if let Some(task) = self.active_tasks.iter_mut().find(|t| t.id == task_id) {
            task.handoff_enforced = false;
        }
        task_id
    }

    /// 预填分派自检项（写入面 B）；找不到任务则 no-op。
    pub fn set_task_acceptance(&mut self, task_id: &str, acceptance: Vec<String>, now_ms: u64) {
        if let Some(task) = self.active_tasks.iter_mut().find(|t| t.id == task_id) {
            task.handoff.acceptance = acceptance;
            task.updated_at = now_ms;
            self.revision = self.revision.saturating_add(1);
            self.updated_at = now_ms;
        }
    }

    /// US-2 严格完成门禁。
    ///
    /// - enforced + 无产物且无命中 acceptance + 非 override → `Err(MissingArtifacts)`，
    ///   状态保持/回到 InProgress，并 upsert「交接物缺失」阻塞 + 系统消息。
    /// - override 或满足产物 → Completed，合并 artifacts。
    pub fn try_complete_task(
        &mut self,
        task_id: &str,
        artifacts: Vec<TaskArtifact>,
        acceptance_hits: &[String],
        override_by_coordinator: bool,
        now_ms: u64,
    ) -> Result<(), HandoffIncomplete> {
        let Some(task_idx) = self.active_tasks.iter().position(|t| t.id == task_id) else {
            return Ok(());
        };

        let satisfied = {
            let task = &self.active_tasks[task_idx];
            override_by_coordinator || task.handoff_satisfied(&artifacts, acceptance_hits)
        };

        if !satisfied {
            // 拒 Completed：钉 InProgress；成员 Waiting 属 B2，crate 侧先回 Waiting 以免挂死 Working。
            let worker_id = self.active_tasks[task_idx].worker_id.clone();
            self.active_tasks[task_idx].set_status(TaskStatus::InProgress, now_ms);
            if let Some(worker) = self.members.get_mut(&worker_id) {
                worker.set_status(AgentStatus::Waiting, now_ms);
            }
            self.updated_at = now_ms;
            return Err(HandoffIncomplete::MissingArtifacts);
        }

        {
            let task = &mut self.active_tasks[task_idx];
            for a in artifacts {
                if !task
                    .handoff
                    .artifact_refs
                    .iter()
                    .any(|x| x.kind == a.kind && x.ref_path == a.ref_path)
                {
                    task.handoff.artifact_refs.push(a);
                }
            }
        }

        // 走内部完成路径（已满足，不再二次门禁）。
        self.apply_task_terminal(task_id, TaskStatus::Completed, now_ms);
        if override_by_coordinator {
            let sys = GroupMessage::system_message(
                "pm 强制收口".to_string(),
                now_ms,
            );
            self.push_message(sys);
        }
        Ok(())
    }

    /// 更新任务状态。
    ///
    /// Completed + enforced + 无产物：拒绝静默完成（no-op + warn），须走 `try_complete_task`。
    /// Failed/Cancelled：允许直接终态（失败不是交付逃逸）。
    pub fn update_task_status(&mut self, task_id: &str, status: TaskStatus, now_ms: u64) {
        let Some(task) = self.active_tasks.iter().find(|t| t.id == task_id) else {
            return;
        };
        if status == TaskStatus::Completed
            && task.handoff_enforced
            && task.handoff.artifact_refs.is_empty()
        {
            log::warn!(
                target: "agent_group",
                "update_task_status refused Completed on enforced empty-artifact task={{task_id={task_id}}}"
            );
            return;
        }
        self.apply_task_terminal(task_id, status, now_ms);
    }

    /// 内部终态写入（Completed 调用方须已通过门禁，或 Failed/Cancelled）。
    fn apply_task_terminal(&mut self, task_id: &str, status: TaskStatus, now_ms: u64) {
        let Some(task) = self.active_tasks.iter_mut().find(|t| t.id == task_id) else {
            return;
        };
        task.set_status(status, now_ms);
        let worker_id = task.worker_id.clone();

        // 终态：Completed / Failed / Cancelled 都要把 worker 从 Working 收回。
        // Failed 也回 Waiting——失败是任务结果，不是成员永久禁闭；否则再派工永远拉不起来。
        if matches!(
            status,
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
        ) {
            if let Some(worker) = self.members.get_mut(&worker_id) {
                worker.set_status(
                    match status {
                        TaskStatus::Completed => AgentStatus::Done,
                        TaskStatus::Failed | TaskStatus::Cancelled => AgentStatus::Waiting,
                        _ => unreachable!(),
                    },
                    now_ms,
                );
                worker.set_task(None, now_ms);
            }
        }
        self.revision = self.revision.saturating_add(1);
        self.updated_at = now_ms;
    }

    /// 缺产物时 upsert「交接物缺失」阻塞 + 系统消息（同源 source_message_id）。
    /// US-1 看板投影：Pending|InProgress 全量 + 本会话最近终态 ≤10（按 updated_at）。
    ///
    /// P0 三件套扩展（契约 §2.3 / PRD 需求 1 G1-G3）：
    /// - `worker_blocked`：执行成员是否 `AgentStatus::Blocked`（事实投影；Blocked 列
    ///   的派生映射归 model/UI 层，不改 TaskStatus 状态机）。
    /// - `terminal_total`：终态任务总数（不受 truncate(10) 影响），供「展开全部 (N)」。
    /// - `blocker_summary`：worker_blocked 时取该成员最近一条 Blocked/Error 语义
    ///   消息截 80 字（crate 内拼好，UI 不回查）；无 → None。
    pub fn task_board_rows(&self, _now_ms: u64) -> Vec<TaskBoardRow> {
        let mut active: Vec<&AgentTask> = self
            .active_tasks
            .iter()
            .filter(|t| matches!(t.status, TaskStatus::Pending | TaskStatus::InProgress))
            .collect();
        active.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

        let mut terminal: Vec<&AgentTask> = self
            .active_tasks
            .iter()
            .filter(|t| t.status.is_terminal())
            .collect();
        terminal.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        // G2：5 → 10（PRD 需求 1：Done 列默认最近 10 条，可展开看全部）。
        let terminal_total = terminal.len();
        terminal.truncate(TERMINAL_ROWS_LIMIT);

        active
            .into_iter()
            .chain(terminal)
            .map(|t| {
                let worker = self.members.get(&t.worker_id);
                let worker_name = worker
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|| t.worker_id.clone());
                let worker_blocked = worker
                    .is_some_and(|m| m.status == AgentStatus::Blocked);
                let missing = t.handoff_enforced
                    && t.handoff.artifact_refs.is_empty()
                    && matches!(t.status, TaskStatus::Pending | TaskStatus::InProgress);
                // G3：仅 Blocked 成员的行带卡点摘要（Blocked 只挂任务不挂成员，
                // 成员 Blocked 但无 InProgress 任务不产生行，自然不产生摘要）。
                let blocker_summary = if worker_blocked {
                    self.latest_blocker_message(&t.worker_id)
                        .and_then(|m| blocker_summary_of(&m.content))
                } else {
                    None
                };
                TaskBoardRow {
                    task_id: t.id.clone(),
                    worker_id: t.worker_id.clone(),
                    worker_name,
                    status: t.status.as_str().to_string(),
                    description_truncated: truncate_chars(&t.description, 28),
                    updated_at: t.updated_at,
                    dispatch_message_id: t.dispatch_message_id.clone(),
                    artifact_count: t.handoff.artifact_refs.len(),
                    missing_artifacts: missing,
                    worker_blocked,
                    terminal_total,
                    blocker_summary,
                }
            })
            .collect()
    }

    /// G3：某成员最近一条「Blocked/Error 语义」消息（时间线倒序找）。
    /// 语义 = `MessageType::Error`，或内容含「阻塞/卡点/Blocked」的 System 消息。
    /// 找不到 → None（不显示空摘要行）。
    fn latest_blocker_message(&self, worker_id: &str) -> Option<&GroupMessage> {
        self.messages
            .iter()
            .rev()
            .filter(|m| m.sender == MessageSender::Agent(worker_id.to_string()))
            .find(|m| {
                m.message_type == MessageType::Error
                    || (m.message_type == MessageType::System && {
                        let c = m.content.as_str();
                        c.contains("阻塞") || c.contains("卡点") || c.contains("Blocked")
                    })
            })
            .or_else(|| {
                // 成员自己没发过，再看系统侧关于该成员的 Error 消息（如 kill 失败回执）。
                self.messages
                    .iter()
                    .rev()
                    .filter(|m| m.message_type == MessageType::Error)
                    .find(|m| m.content.contains(worker_id) || {
                        self.members
                            .get(worker_id)
                            .is_some_and(|w| m.content.contains(&w.name))
                    })
            })
    }

    /// US-3：未关闭阻塞投影。
    /// 把所有残留的 Pending / InProgress 任务标为 Cancelled。
    ///
    /// 用于群聊启动恢复时：上次进程已不在，不能假装还在跑。
    /// 对应 worker 若仍处于 Working / Spawning，也一并回到 Waiting。
    pub fn cancel_in_progress_tasks(&mut self, now_ms: u64) {
        for task in self.active_tasks.iter_mut() {
            if matches!(task.status, TaskStatus::Pending | TaskStatus::InProgress) {
                task.set_status(TaskStatus::Cancelled, now_ms);
            }
        }
        for member in self.members.values_mut() {
            if matches!(member.status, AgentStatus::Working | AgentStatus::Spawning) {
                member.set_status(AgentStatus::Waiting, now_ms);
                member.set_task(None, now_ms);
            }
        }
        self.revision = self.revision.saturating_add(1);
        self.updated_at = now_ms;
    }

    /// 旧存档归一化（幂等）：把无 `is_system` 字段的旧消息按
    /// `message_type == System` 补齐标记位，落盘后新旧字段单源。
    ///
    /// 必须满足 fixpoint：对同一份存档跑两遍，第二遍输出与第一遍逐字节一致。
    /// 只动 `messages[].is_system`，不改消息顺序 / 内容 / 时间戳。
    pub fn normalize_legacy(&mut self) {
        for msg in &mut self.messages {
            if msg.message_type == MessageType::System {
                msg.is_system = true;
            }
        }
        // 迁移：旧档 coordinator 实例名统一改成 pm（角色仍是 Coordinator）。
        // 历史气泡里的「协调者」显示文本不动（那是当时的成员标题快照），只改成员表的 name。
        for m in self.members.values_mut() {
            if matches!(m.role, AgentRole::Coordinator) && m.name == "coordinator" {
                m.name = "pm".to_string();
            }
        }
    }

    /// 从存档 JSON 反序列化并做旧档归一化。所有加载点（生产 + 测试）
    /// 都应走这里，禁止各自裸 `from_str` 绕过 `normalize_legacy`。
    pub fn from_archive_json(content: &str) -> Option<Self> {
        let mut group: Self = serde_json::from_str(content).ok()?;
        group.normalize_legacy();
        Some(group)
    }

    /// 获取成员的状态摘要（用于 UI 显示）。
    pub fn status_summary(&self) -> String {
        let total = self.members.len();
        let working = self.members.values().filter(|m| m.status.is_active()).count();
        let done = self.members.values().filter(|m| m.status == AgentStatus::Done).count();
        let failed = self.members.values().filter(|m| m.status == AgentStatus::Failed).count();

        format!(
            "Total: {} | Working: {} | Done: {} | Failed: {}",
            total, working, done, failed
        )
    }

    /// 生成 agent 启动时的技能上下文提示。
    /// 返回一段文本，告知 agent 当前处于群聊模式，应默认使用指定的 cwork 技能。
    pub fn build_skill_context_prompt(&self) -> String {
        if self.default_skills.is_empty() {
            return String::new();
        }

        let skills_list = self.default_skills.join(", ");
        format!(
            "\n\n## Agent Group Context\n\
             You are working in an Agent Group Chat with other agents.\n\
             Default skills available: {}\n\
             When working on tasks, prefer using these skills:\n\
             - cwork-do: For goal-driven autonomous workflows\n\
             - cwork-implement: For requirement analysis and implementation\n\
             - cwork-bug: For bug fixing\n\
             - cwork-test: For automated testing\n\
             - cwork-deploy: For deployment\n\
             \n\
             Coordinate with other agents in the group when needed.\n",
            skills_list
        )
    }

    /// 获取最近 N 条消息（用于 UI 显示）。
    pub fn recent_messages(&self, count: usize) -> &[GroupMessage] {
        let start = self.messages.len().saturating_sub(count);
        &self.messages[start..]
    }

    /// 解析消息发送者的展示标签。
    fn sender_label(&self, sender: &MessageSender) -> String {
        match sender {
            MessageSender::User => "user".to_string(),
            MessageSender::System => "system".to_string(),
            MessageSender::Agent(id) => self
                .members
                .get(id)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| id.clone()),
        }
    }

    /// 某条消息是否与该成员相关（发给它、它发的、或全员广播）。
    fn message_relevant_to(&self, msg: &GroupMessage, member_id: &str) -> bool {
        if msg.recipient_id == member_id {
            return true;
        }
        if matches!(&msg.sender, MessageSender::Agent(id) if id == member_id) {
            return true;
        }
        is_broadcast_alias(&msg.recipient_id)
    }

    /// 生成 worker 注入用的群聊上下文（带预算：最近 N 条相关消息 + 单条截断）。
    ///
    /// 与 `build_skill_context_prompt` 的技能提示配合使用；消息只取与目标成员
    /// 相关的部分（发给它 / 它发的 / @全员广播），避免全量拼贴导致 token 爆炸。
    /// 成员不存在时返回空串（harness 侧不应给已摘除的成员注入）。
    pub fn build_worker_context_prompt(&self, member_id: &str) -> String {
        let Some(member) = self.members.get(member_id) else {
            return String::new();
        };

        let budget = &self.context_budget;
        let mut out = format!(
            "\n## Group Chat Context\n\
             You are `{}` ({}) in an agent group chat.\n",
            member.name,
            match member.role {
                AgentRole::Coordinator => "coordinator",
                AgentRole::Worker => "worker",
            }
        );

        let relevant: Vec<&GroupMessage> = self
            .messages
            .iter()
            .filter(|m| self.message_relevant_to(m, member_id))
            .collect();
        let start = relevant.len().saturating_sub(budget.recent_message_count);
        if relevant.len() > start {
            out.push_str(&format!(
                "Recent messages (last {}, older truncated; total {} relevant):\n",
                relevant.len() - start,
                relevant.len()
            ));
            for m in &relevant[start..] {
                out.push_str(&format!(
                    "[{}] {}\n",
                    self.sender_label(&m.sender),
                    truncate_chars(&m.content, budget.max_message_chars)
                ));
            }
        } else {
            out.push_str("No group messages yet.\n");
        }
        out
    }

    /// 获取所有活跃任务。
    pub fn pending_tasks(&self) -> impl Iterator<Item = &AgentTask> {
        self.active_tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Pending || t.status == TaskStatus::InProgress)
    }
}

/// 解析消息中的 @提及，返回被 @ 的成员名列表。
/// 支持英文（@frontend）、带连字符（@product-manager）、中文（@前端、@产品经理）。
/// 名字在遇到标点、空白或任何非名字字符时立即结束，因此 `@前端，看一下` /
/// `@所有人。` / `@frontend!` 都能正确解析，不要求 @ 后面跟空格。
///
/// 注意：`@all` / `@所有人` / `@全员` 是「全员广播」标记，不在成员列表里返回，
/// 由 `is_broadcast_mention` 单独判定，调用方据此决定是否扇出给全体 worker。
pub fn parse_mentions(content: &str) -> Vec<String> {
    scan_mention_tokens(content)
        .into_iter()
        .filter(|name| !is_broadcast_alias(name))
        .collect()
}

/// 判定一个 @ 提及是否为「全员广播」。
/// 支持 `@all`、`@所有人`、`@全员`（忽略大小写，标点/空格紧贴均可识别）。
pub fn is_broadcast_mention(content: &str) -> bool {
    scan_mention_tokens(content)
        .iter()
        .any(|name| is_broadcast_alias(name))
}

/// 解析一条群消息应当派发给哪些成员（P0 路由真源，view 只调这一个函数）。
///
/// 规则（产品已签字）：
/// 1. 显式 `@all` / `@所有人` / `@全员` → 全员（含协调者）；
/// 2. 普通 `@某人` → 只派给被提及者（按出现顺序，去重由 dispatch 的 spoken 负责）；
/// 3. 无 `@` → 只派给协调者，**禁止**默认全员扇出。
///
/// `resolve_name` 负责把成员名解析成成员 id（大小写/中文映射在 model 层）。
/// 提名的成员一个都解析不出来时，同样回落给协调者，避免消息石沉大海。
pub fn resolve_dispatch_targets<F>(
    content: &str,
    coordinator_id: &str,
    all_member_ids: &[String],
    resolve_name: F,
) -> Vec<String>
where
    F: Fn(&str) -> Option<String>,
{
    if is_broadcast_mention(content) {
        return all_member_ids.to_vec();
    }
    let mentioned: Vec<String> = parse_mentions(content)
        .iter()
        .filter_map(|name| resolve_name(name))
        .collect();
    if mentioned.is_empty() {
        vec![coordinator_id.to_string()]
    } else {
        mentioned
    }
}

/// dispatch 解析用的消息过滤器：跳过系统消息（UnknownMention、系统通知等）。
/// 任何「扫消息流再触发路由」的调用方都必须过这一层，防止系统消息被当触发源扇出。
pub fn dispatchable(msgs: &[GroupMessage]) -> impl Iterator<Item = &GroupMessage> {
    msgs.iter().filter(|m| !m.is_system())
}

/// 名字主体允许的字符：字母、数字、连字符、下划线。
/// CJK 文字走 `is_alphanumeric`；中文标点、空白、ASCII 标点都不算，
/// 遇到即视为名字结束——这是「@前端，」能解析、而「@所有人，看一下」不会把
/// 「看一下」吞进名字的关键。
fn is_mention_char(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '_'
}

/// 扫描文本里所有 `@名字` 的主体（不做广播别名过滤）。
///
/// 只有「紧跟在 ASCII 字母/数字后面的 @」才忽略，用来挡掉 `a@b.com` 这类邮箱；
/// 中文正文里直接写 `请@产品经理。确认`（@ 前是汉字、没有空格）仍然要识别。
///
/// 兼容装饰写法（LLM 高频产出，实测截图）：
/// - `@⚙️ 后端工程师`：@ 与名字之间夹 emoji/空格（最多跳 4 个装饰字符）；
/// - `@🔧 测试工程师 (qa)` / `@架构师（architect）`：括号里的真名/实例名
///   （如 `qa-2`）也作为候选一并返回，优先级高于装饰后的展示名。
fn scan_mention_tokens(content: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut prev: Option<char> = None;
    let mut chars = content.chars().peekable();

    while let Some(c) = chars.next() {
        let follows_word_ascii =
            prev.is_some_and(|p| p.is_ascii_alphanumeric() || p == '_' || p == '-');
        if c == '@' && !follows_word_ascii {
            // 跳过装饰字符：emoji/符号（最多 4 个），其后可再跟一段空白；
            // 纯空格不算装饰（`@ 空提及` 仍是空提及），@/括号/名字字符即停。
            let mut skipped_symbol = false;
            let mut skipped = 0;
            while let Some(&next) = chars.peek() {
                if next == '('
                    || next == '（'
                    || next == '@'
                    || next == '{'  // git upstream 写法 @{u}/@{upstream}，不是 @mention
                    || is_mention_char(next)
                    || skipped >= 4
                {
                    break;
                }
                if next == ' ' || next == '\u{00A0}' {
                    if !skipped_symbol {
                        break;
                    }
                    chars.next();
                    skipped += 1;
                    continue;
                }
                chars.next();
                skipped_symbol = true;
                skipped += 1;
            }
            let mut name = String::new();
            while let Some(&next) = chars.peek() {
                if is_mention_char(next) {
                    name.push(next);
                    chars.next();
                } else {
                    break;
                }
            }
            if !name.is_empty() {
                names.push(name.clone());
            }
            // `@名字 (真名)`：可选空格后跟括号 → 括号内文本也作为候选（截断 64 字符防吞全文）。
            let mut saw_space = false;
            while let Some(&next) = chars.peek() {
                if next == ' ' || next == '\u{00A0}' {
                    if saw_space {
                        break;
                    }
                    saw_space = true;
                    chars.next();
                } else if next == '(' || next == '（' {
                    chars.next();
                    let mut inner = String::new();
                    for inner_c in chars.by_ref() {
                        if inner_c == ')' || inner_c == '）' || inner == "@" {
                            break;
                        }
                        if inner.chars().count() >= 64 {
                            break;
                        }
                        inner.push(inner_c);
                    }
                    let inner = inner.trim().to_string();
                    if !inner.is_empty() && inner != name {
                        names.push(inner);
                    }
                    break;
                } else {
                    break;
                }
            }
        }
        prev = Some(c);
    }

    names
}

/// 一个 @ 名字是否属于全员广播别名（不区分大小写）。
fn is_broadcast_alias(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower == "all" || name == "所有人" || name == "全员"
}

#[cfg(test)]
#[path = "board_tests.rs"]
mod board_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_group_is_empty_flat() {
        // 扁平模型：新建群不预置任何成员/协调者。
        let g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        assert_eq!(g.members.len(), 0);
        assert!(g.coordinator().is_none());
        assert!(g.coordinator_id.is_empty());
    }

    #[test]
    fn add_workers_unlimited() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        for i in 0..5 {
            let id = g.add_worker(format!("worker-{i}"), "claude".into(), 0);
            assert!(g.members.contains_key(&id));
        }
        assert_eq!(g.workers().count(), 5);
    }

    #[test]
    fn parse_mentions_finds_workers() {
        let mentions = parse_mentions("hey @worker-1 can you check @worker-2 file?");
        assert_eq!(mentions, vec!["worker-1".to_string(), "worker-2".to_string()]);
    }

    #[test]
    fn parse_mentions_supports_chinese() {
        // 中文 @、末尾中文标点、带连字符的英文名都要能解析出来
        let mentions = parse_mentions("请 @前端 评估，然后 @产品经理 确认。最后 @product-manager 同步");
        assert_eq!(
            mentions,
            vec![
                "前端".to_string(),
                "产品经理".to_string(),
                "product-manager".to_string()
            ]
        );
    }

    #[test]
    fn dispatch_task_updates_worker_status() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let worker_id = g.add_worker("worker-1".into(), "claude".into(), 100);

        let task_id = g.dispatch_task(worker_id.clone(), "Fix bug".into(), 200);

        let worker = g.find_member_by_id(&worker_id).unwrap();
        assert_eq!(worker.status, AgentStatus::Working);
        assert_eq!(worker.current_task, Some("Fix bug".to_string()));
        assert_eq!(g.active_tasks.len(), 1);
        assert_eq!(g.active_tasks[0].id, task_id);
    }

    #[test]
    fn complete_task_updates_status() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let worker_id = g.add_worker("worker-1".into(), "claude".into(), 0);
        let task_id = g.dispatch_task(worker_id.clone(), "Fix bug".into(), 100);

        // 新任务 handoff_enforced=true：须走 try_complete（产物或 override）。
        g.try_complete_task(
            &task_id,
            vec![TaskArtifact::new(ArtifactKind::Path, "src/lib.rs")],
            &[],
            false,
            200,
        )
        .unwrap();

        let worker = g.find_member_by_id(&worker_id).unwrap();
        assert_eq!(worker.status, AgentStatus::Done);
        assert_eq!(worker.current_task, None);
        assert_eq!(g.active_tasks[0].status, TaskStatus::Completed);
    }

    /// 时间线合并：Broadcast 与 Direct 按 seq 交错出现，私聊不再对 UI 不可见。
    #[test]
    fn timeline_merges_broadcast_and_direct() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let w1 = g.add_worker("worker-1".into(), "claude".into(), 0);
        let w2 = g.add_worker("worker-2".into(), "claude".into(), 0);

        g.push_message(GroupMessage::user_message("开始".into(), "u".into(), 10));
        g.push_message(GroupMessage::agent_message(
            w1.clone(),
            "收到".into(),
            g.coordinator_id.clone(),
            20,
            MessageChannel::Direct,
        ));
        g.push_message(GroupMessage::user_message("继续".into(), "u".into(), 30));

        let timeline = g.timeline_messages(100);
        assert_eq!(timeline.len(), 3, "私聊应并入时间线");
        assert!(
            timeline
                .iter()
                .any(|m| m.channel == MessageChannel::Direct),
            "Direct 私聊必须出现在时间线里"
        );
        // 按 seq 单调递增（全局时间序）
        let seqs: Vec<u64> = timeline.iter().map(|m| m.seq).collect();
        assert!(
            seqs.windows(2).all(|w| w[0] <= w[1]),
            "时间线必须按 seq 有序: {seqs:?}"
        );
        assert_eq!(g.timeline_messages(2).len(), 2, "limit 生效");
        let _ = w2;
    }

    /// 内存上限：Broadcast 消息超过上限即丢最早的，把每帧/每次克隆成本钳成常数
    /// （治「跑久了卡死」根因 1 的回归守卫）。
    #[test]
    fn memory_message_cap_trims_oldest() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let n = MAX_IN_MEMORY_MESSAGES + 50;
        for i in 0..n {
            // 内容逐条不同 + 时间戳递增，绕开 5s 去重闸口，模拟长会话真实增长。
            g.push_message(GroupMessage::user_message(
                format!("消息 {i}"),
                "u".into(),
                (i as u64 + 1) * 10_000,
            ));
        }
        assert_eq!(
            g.messages.len(),
            MAX_IN_MEMORY_MESSAGES,
            "内存消息必须被钳在上限"
        );
        // 最早的已被丢弃，最新的仍在。
        assert_eq!(
            g.messages.first().unwrap().content,
            format!("消息 {}", n - MAX_IN_MEMORY_MESSAGES)
        );
        assert_eq!(g.messages.last().unwrap().content, format!("消息 {}", n - 1));
        // 渲染窗口仍是最近 limit 条。
        let tl = g.timeline_messages(120);
        assert_eq!(tl.len(), 120);
        assert_eq!(tl.last().unwrap().content, format!("消息 {}", n - 1));
    }

    /// 内存上限：单条 Direct 对话同样受 `MAX_IN_MEMORY_DIRECT_PER_CONV` 钳制。
    #[test]
    fn memory_direct_cap_trims_oldest() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let w1 = g.add_worker("worker-1".into(), "claude".into(), 0);
        let w2 = g.add_worker("worker-2".into(), "claude".into(), 0);
        let n = MAX_IN_MEMORY_DIRECT_PER_CONV + 30;
        for i in 0..n {
            g.push_message(GroupMessage::agent_message(
                w1.clone(),
                format!("私聊 {i}"),
                w2.clone(),
                (i as u64 + 1) * 10_000,
                MessageChannel::Direct,
            ));
        }
        let key = {
            let mut p = [w1.as_str(), w2.as_str()];
            p.sort();
            p.join(":")
        };
        let convo = g.direct_conversations.get(&key).unwrap();
        assert_eq!(
            convo.len(),
            MAX_IN_MEMORY_DIRECT_PER_CONV,
            "单对话私聊必须被钳在上限"
        );
    }

    /// 聊天型回合：不强制交接物，空产物也能收口，且在途任务随之为空。
    #[test]
    fn chat_task_completes_without_artifacts() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let worker_id = g.add_worker("worker-1".into(), "claude".into(), 0);
        let task_id = g.dispatch_chat_task(worker_id.clone(), "看一下登录模块".into(), 100);

        assert!(
            !g.active_tasks[0].handoff_enforced,
            "聊天任务不应强制交接物"
        );
        g.try_complete_task(&task_id, Vec::new(), &[], false, 200)
            .expect("聊天回合空产物也应可完成");

        assert_eq!(g.active_tasks[0].status, TaskStatus::Completed);
        assert!(!g.has_inflight_dispatch(&worker_id), "不应残留在途任务");
    }

    /// 结构化派工仍走严格门禁：空产物必须被拒。
    #[test]
    fn structured_task_still_enforces_handoff() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let worker_id = g.add_worker("worker-1".into(), "claude".into(), 0);
        let task_id = g.dispatch_task(worker_id.clone(), "交付报告".into(), 100);

        assert!(
            g.try_complete_task(&task_id, Vec::new(), &[], false, 200)
                .is_err(),
            "结构化派工不能被空产物绕过"
        );
    }

    #[test]
    fn status_summary_counts_correctly() {
        // 扁平模型：群只有用户添加的 worker，没有协调者。
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);

        let w1 = g.add_worker("worker-1".into(), "claude".into(), 0);
        let w2 = g.add_worker("worker-2".into(), "claude".into(), 0);

        g.dispatch_task(w1.clone(), "Task 1".into(), 100);
        g.find_member_by_id_mut(&w2).unwrap().set_status(AgentStatus::Done, 100);

        let summary = g.status_summary();
        assert!(summary.contains("Total: 2"));
        assert!(summary.contains("Working: 1"));
        assert!(summary.contains("Done: 1"));
    }

    #[test]
    fn build_skill_context_includes_skills() {
        let g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let context = g.build_skill_context_prompt();
        assert!(context.contains("cwork-do"));
        assert!(context.contains("cwork-implement"));
        assert!(context.contains("Agent Group Context"));
    }

    // ===== P0 验收补充用例（TC-01～TC-04 的纯逻辑部分） =====
    // 路由/hop 的并发与递归逻辑在 app 层（agent_group_view.rs），归 @backend；
    // 这里只钉死 parse_mentions 的边界行为，让 backend 改路由时不会回退这些契约。

    /// TC-01：无 @ 提及时，parse_mentions 必须返回空向量。
    /// 路由层据此判定「只发给协调者」，禁止无 @ 时扇出全员。
    #[test]
    fn parse_mentions_empty_when_no_at() {
        assert!(parse_mentions("大家好，帮我看看这个需求").is_empty());
        assert!(parse_mentions("plain text no mentions here").is_empty());
        assert!(parse_mentions("").is_empty());
    }

    /// TC-02：英文标点紧贴 @ 名字时，标点被剥离，名字仍能解析。
    /// 覆盖 `@frontend!` / `@backend,` / `@qa?` 等常见写法。
    #[test]
    fn parse_mentions_strips_ascii_punctuation_suffix() {
        let m = parse_mentions("@frontend! check this @backend, and @qa?");
        assert_eq!(
            m,
            vec![
                "frontend".to_string(),
                "backend".to_string(),
                "qa".to_string(),
            ]
        );
    }

    /// TC-02：中文标点紧贴 @ 名字时（无空格），标点被剥离，中文角色名仍能解析。
    /// 覆盖 `@前端，` / `@产品经理。` / `@后端？` 等中文写法。
    /// 注意：parse_mentions 按 whitespace 分词，中文若中间无空格会被当成一个 token，
    /// 这里钉死当前行为，backend 若改分词策略需同步更新此契约。
    #[test]
    fn parse_mentions_strips_chinese_punctuation_suffix() {
        // 用空格分隔的中文 @，末尾带中文标点
        let m = parse_mentions("@前端， 帮我看下 @产品经理。");
        assert_eq!(m, vec!["前端".to_string(), "产品经理".to_string()]);
    }

    /// TC-03：`@all` / `@所有人` / `@全员` 是保留的「全员广播」关键字。
    /// parse_mentions **不会**把它们当成普通成员名返回（避免被路由层误当单聊），
    /// 而是由 `is_broadcast_mention` 单独判定，调用方据此显式扇出给全体 worker。
    #[test]
    fn parse_mentions_excludes_broadcast_aliases() {
        // @all 不进成员列表
        assert!(parse_mentions("@all 每个人汇报一下进度").is_empty());
        assert!(parse_mentions("@所有人 看一下").is_empty());
        assert!(parse_mentions("@全员 评审").is_empty());
        // 大小写不敏感
        assert!(parse_mentions("@ALL 看一下").is_empty());
        // 与普通 @ 混合时，广播关键字被剔除，普通成员保留
        let m = parse_mentions("@all @frontend @backend 都看下");
        assert_eq!(m, vec!["frontend".to_string(), "backend".to_string()]);
    }

    /// TC-02：中文 @ 后面**没有空格**、紧跟中文标点或正文时，名字仍要正确截断。
    /// 这是 PM 验收口径里「@前端（无空格、带标点）」的硬约束：
    /// 旧实现按 whitespace 分词，会把「前端，看一下」整体当名字，导致路由回退到协调者。
    #[test]
    fn parse_mentions_stops_at_non_name_char_without_space() {
        assert_eq!(parse_mentions("@前端，看一下"), vec!["前端".to_string()]);
        assert_eq!(parse_mentions("请@产品经理。确认"), vec!["产品经理".to_string()]);
        assert_eq!(parse_mentions("@backend!看下"), vec!["backend".to_string()]);
        // 邮箱/包名里的 @ 不算提及（@ 前一个字符是名字主体）
        assert!(parse_mentions("发给 a@b.com 就行").is_empty());
    }

    /// TC-03：`is_broadcast_mention` 正确识别全员广播关键字（含中文/标点紧贴）。
    #[test]
    fn is_broadcast_mention_detects_aliases() {
        assert!(is_broadcast_mention("@all 每个人汇报一下进度"));
        assert!(is_broadcast_mention("@所有人，看一下"));
        assert!(is_broadcast_mention("@全员。"));
        assert!(is_broadcast_mention("@ALL"));
        assert!(!is_broadcast_mention("@frontend 帮我看下"));
        assert!(!is_broadcast_mention("大家好，无 @"));
    }

    /// TC-01：无 @ 时只派给协调者，禁止默认全员扇出。
    #[test]
    fn resolve_targets_without_mention_only_coordinator() {
        let all = vec!["coord".to_string(), "frontend".to_string(), "backend".to_string()];
        let resolve = |name: &str| match name {
            "frontend" => Some("frontend".to_string()),
            "backend" => Some("backend".to_string()),
            _ => None,
        };

        assert_eq!(
            resolve_dispatch_targets("大家看下这个需求", "coord", &all, resolve),
            vec!["coord".to_string()]
        );
        // 未命中任何成员的 @ 也不能静默丢消息，回落协调者。
        assert_eq!(
            resolve_dispatch_targets("@不存在的人 看下", "coord", &all, resolve),
            vec!["coord".to_string()]
        );
    }

    /// TC-02：单个 @ 只派给被点名者（中文 / 无空格 / 带标点）。
    #[test]
    fn resolve_targets_single_mention_only_named() {
        let all = vec!["coord".to_string(), "frontend".to_string(), "backend".to_string()];
        let resolve = |name: &str| match name {
            "frontend" | "前端" => Some("frontend".to_string()),
            "backend" => Some("backend".to_string()),
            _ => None,
        };

        for text in ["@frontend 帮我看下", "@前端，帮我改一下", "@backend。跟一下"] {
            let targets = resolve_dispatch_targets(text, "coord", &all, resolve);
            assert_eq!(targets.len(), 1, "text={text} targets={targets:?}");
            assert_ne!(targets[0], "coord", "text={text} 不能回落协调者");
        }
    }

    /// TC-03：`@all` / `@所有人` / `@全员` 才扇出全员；普通 @ 不受影响。
    #[test]
    fn resolve_targets_broadcast_fans_out_all() {
        let all = vec!["coord".to_string(), "frontend".to_string(), "backend".to_string()];
        let resolve = |name: &str| match name {
            "frontend" => Some("frontend".to_string()),
            _ => None,
        };

        for text in ["@all 汇报进度", "@所有人，开会", "@全员。"] {
            assert_eq!(
                resolve_dispatch_targets(text, "coord", &all, resolve),
                all,
                "text={text}"
            );
        }
        // 广播词与具体成员混写：广播优先，仍是全员。
        assert_eq!(
            resolve_dispatch_targets("@all @frontend 看下", "coord", &all, resolve),
            all
        );
    }

    /// TC-03b：装饰写法（LLM 高频产出）——@ 与名字夹 emoji/空格、括号补真名，
    /// 必须能解析出提及，否则路由断链（实测：`@⚙️ 后端工程师 (backend)` 无响应）。
    #[test]
    fn parse_mentions_supports_decorated_and_parenthesized_names() {
        // emoji 装饰 + 中文标题。
        assert_eq!(
            parse_mentions("@⚙️后端工程师 (backend) 你认领第1条"),
            vec!["后端工程师".to_string(), "backend".to_string()]
        );
        // emoji + 空格 + 括号英文实例名。
        assert_eq!(
            parse_mentions("@🔧 测试工程师 (qa) 守住把关端"),
            vec!["测试工程师".to_string(), "qa".to_string()]
        );
        // 全角括号。
        assert_eq!(
            parse_mentions("@🧠 架构师（architect） 认领第2条"),
            vec!["架构师".to_string(), "architect".to_string()]
        );
        // 括号实例名（qa-2）优先可用。
        assert_eq!(
            parse_mentions("@🧪 QA (qa-2) 跑回归"),
            vec!["QA".to_string(), "qa-2".to_string()]
        );
        // 老写法不受影响；邮箱不被误吞。
        assert_eq!(parse_mentions("@frontend 帮我看下"), vec!["frontend".to_string()]);
        assert!(parse_mentions("联系我 a@b.com").is_empty());
    }

    /// TC-04：`cancel_in_progress_tasks` 把残留 Pending/InProgress 标 Cancelled，
    /// 并把仍在 Working/Spawning 的 worker 收回 Waiting。已 Done/Failed 的不动。
    #[test]
    fn cancel_in_progress_tasks_resets_runtime_state() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let w1 = g.add_worker("worker-1".into(), "claude".into(), 0);
        let w2 = g.add_worker("worker-2".into(), "claude".into(), 0);
        let w3 = g.add_worker("worker-3".into(), "claude".into(), 0);

        let t1 = g.dispatch_task(w1.clone(), "running".into(), 100); // Pending→Working
        let t2 = g.dispatch_task(w2.clone(), "done".into(), 100);
        g.try_complete_task(
            &t2,
            vec![TaskArtifact::new(ArtifactKind::Test, "cargo test -p x")],
            &[],
            false,
            200,
        )
        .unwrap(); // Done

        // w3 手动塞成 Spawning（模拟上次崩溃残留）
        g.find_member_by_id_mut(&w3).unwrap().set_status(AgentStatus::Spawning, 100);

        g.cancel_in_progress_tasks(300);

        assert_eq!(
            g.active_tasks.iter().find(|t| t.id == t1).unwrap().status,
            TaskStatus::Cancelled
        );
        // 已完成的不应被改成 Cancelled
        assert_eq!(
            g.active_tasks.iter().find(|t| t.id == t2).unwrap().status,
            TaskStatus::Completed
        );
        // w1 从 Working→Waiting
        assert_eq!(
            g.find_member_by_id(&w1).unwrap().status,
            AgentStatus::Waiting
        );
        // w2 保持 Done
        assert_eq!(g.find_member_by_id(&w2).unwrap().status, AgentStatus::Done);
        // w3 从 Spawning→Waiting
        assert_eq!(
            g.find_member_by_id(&w3).unwrap().status,
            AgentStatus::Waiting
        );
    }

    /// TC-03：多个 @ 提及按出现顺序全部解析，不去重。
    /// 去重由路由层负责；parse_mentions 只负责忠实提取。
    #[test]
    fn parse_mentions_preserves_order_and_duplicates() {
        let m = parse_mentions("@frontend @backend @frontend 都看下");
        assert_eq!(
            m,
            vec![
                "frontend".to_string(),
                "backend".to_string(),
                "frontend".to_string(),
            ]
        );
    }

    /// TC-02：单独的 `@` 后面无内容（只有标点/空格）不应产出空名字。
    #[test]
    fn parse_mentions_ignores_bare_at_sign() {
        assert!(parse_mentions("@ 空提及").is_empty());
        assert!(parse_mentions("结尾@").is_empty());
        assert!(parse_mentions("@, @! @？").is_empty());
    }

    // ===== B1 / US-1·2·3 验收四件套 =====

    #[test]
    fn dispatch_sets_message_anchor() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let wid = g.add_worker("backend".into(), "claude".into(), 10);
        let task_id = g.dispatch_task(wid, "实现 B1".into(), 20);
        let task = g.active_tasks.iter().find(|t| t.id == task_id).unwrap();
        let anchor = task.dispatch_message_id.clone().expect("must set anchor");
        // TaskDispatch 是 Direct 通道，进 direct_conversations 不进 messages
        let msg = g
            .direct_conversations
            .values()
            .flat_map(|msgs| msgs.iter())
            .find(|m| m.id == anchor)
            .expect("anchor must point to pushed TaskDispatch");
        assert_eq!(msg.message_type, MessageType::TaskDispatch);
        assert!(task.handoff_enforced);
    }

    #[test]
    fn try_complete_override_ok() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let wid = g.add_worker("backend".into(), "claude".into(), 10);
        let task_id = g.dispatch_task(wid.clone(), "实现 B1".into(), 20);
        g.try_complete_task(&task_id, vec![], &[], true, 30)
            .unwrap();
        let task = g.active_tasks.iter().find(|t| t.id == task_id).unwrap();
        assert_eq!(task.status, TaskStatus::Completed);
        assert_eq!(g.find_member_by_id(&wid).unwrap().status, AgentStatus::Done);
        assert!(
            g.messages
                .iter()
                .any(|m| m.content.contains("pm 强制收口"))
        );
    }

    #[test]
    fn update_task_status_completed_enforced_noop() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let wid = g.add_worker("backend".into(), "claude".into(), 10);
        let task_id = g.dispatch_task(wid, "实现 B1".into(), 20);
        g.update_task_status(&task_id, TaskStatus::Completed, 30);
        let task = g.active_tasks.iter().find(|t| t.id == task_id).unwrap();
        assert_ne!(task.status, TaskStatus::Completed);
        assert!(matches!(task.status, TaskStatus::Pending | TaskStatus::InProgress));
    }


    #[test]
    fn worker_context_unknown_member_empty() {
        let g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        assert_eq!(g.build_worker_context_prompt("ghost-id"), String::new());
    }

    #[test]
    fn worker_context_filters_and_truncates() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let w = g.add_worker("worker-1".into(), "claude".into(), 0);
        let other = g.add_worker("worker-2".into(), "claude".into(), 0);
        // 相关：发给 worker-1 的定向消息
        g.messages
            .push(GroupMessage::user_message("定向给1".into(), w.clone(), 1));
        // 相关：worker-2 发的，与 worker-1 无关，应被过滤
        g.messages.push(GroupMessage::agent_message(
            other.clone(),
            "别人聊的".into(),
            g.coordinator_id.clone(),
            2,
            MessageChannel::Broadcast,
        ));
        // 相关：@全员广播
        g.messages
            .push(GroupMessage::user_message("全员看".into(), "all".into(), 3));
        // 超长消息要被截断
        let long = "x".repeat(1000);
        g.messages
            .push(GroupMessage::user_message(long, w.clone(), 4));

        let ctx = g.build_worker_context_prompt(&w);
        assert!(ctx.contains("定向给1"));
        assert!(ctx.contains("全员看"));
        assert!(!ctx.contains("别人聊的"));
        assert_eq!(ctx.matches('x').count(), 400); // max_message_chars
        assert!(ctx.contains("…")); // 截断标记

        // 预算可配：只留最近 1 条
        g.context_budget.recent_message_count = 1;
        let ctx2 = g.build_worker_context_prompt(&w);
        assert!(!ctx2.contains("定向给1"));
        assert!(ctx2.contains("xxx"));
    }

    // ===== UnknownMention 系统消息（is_system 标记位）=====

    /// 旧存档没有 is_system 字段：serde default → false，但旧系统消息靠
    /// message_type==System 在 is_system() 里兜底，不会被 dispatch 误扇出。
    #[test]
    fn legacy_system_message_falls_back_to_message_type() {
        let json = r#"{
            "id": "m1",
            "sender": "System",
            "recipient_id": "all",
            "content": "旧系统通知",
            "timestamp_ms": 1,
            "message_type": "System"
        }"#;
        let m: GroupMessage = serde_json::from_str(json).unwrap();
        assert!(!m.is_system, "serde default");
        assert!(m.is_system(), "must fall back to message_type");
    }

    /// 旧存档（缺 image_paths / is_system）整体反序列化不炸，fixture 见
    /// tests/fixtures/legacy_group_v1.json，集成断言在 tests/legacy_archive.rs。
    #[test]
    fn legacy_group_json_deserializes_with_is_system_default() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/legacy_group_v1.json"
        );
        let raw = std::fs::read_to_string(path).expect("fixture must exist");
        let g: AgentGroup = serde_json::from_str(&raw).expect("legacy JSON must deserialize");
        assert!(g.messages.iter().any(|m| m.is_system()));
        assert!(g.messages.iter().any(|m| !m.is_system()));
    }

    /// 重复消息去重闸口：同 sender + 同内容 + 5 秒内 → 只收一条。
    /// 复现 archive 里的真实 bug（timestamp_ms 相差 1ms~500ms、连续 seq、同内容被 push 多次）。
    #[test]
    fn push_message_dedups_within_5s_same_content() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let wid = g.add_worker("backend".into(), "claude".into(), 0);
        let ts = 1_000_000u64;

        // 第 1 条收下
        let m1 = GroupMessage::agent_message(wid.clone(), "工程摸清了".into(), "all".into(), ts, MessageChannel::Broadcast);
        g.push_message(m1);
        // 第 2 条：+8ms（archive 里真实间隔），5s 内 → 丢弃
        let m2 = GroupMessage::agent_message(wid.clone(), "工程摸清了".into(), "all".into(), ts + 8, MessageChannel::Broadcast);
        g.push_message(m2);
        // 第 3 条：+500ms（archive 里真实间隔），5s 内 → 丢弃
        let m3 = GroupMessage::agent_message(wid.clone(), "工程摸清了".into(), "all".into(), ts + 500, MessageChannel::Broadcast);
        g.push_message(m3);

        let cnt = g
            .messages
            .iter()
            .filter(|m| m.content == "工程摸清了")
            .count();
        assert_eq!(cnt, 1, "5 秒内同内容同 sender 必须只收一条");
    }

    /// 合法的连续相同回复不被误杀：同内容但 timestamp_ms 相差 >5 秒 → 两条都收。
    /// 场景：用户隔很久连发两次相同消息，pm 两次都回相同话，必须都入列。
    #[test]
    fn push_message_keeps_same_content_beyond_5s() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let cid = g.coordinator_id.clone();

        let m1 = GroupMessage::agent_message(cid.clone(), "正在推进".into(), "all".into(), 100, MessageChannel::Broadcast);
        g.push_message(m1);
        // 相差 >5 秒的相同回复 → 合法，必须保留
        let m2 = GroupMessage::agent_message(cid.clone(), "正在推进".into(), "all".into(), 100 + 6_000, MessageChannel::Broadcast);
        g.push_message(m2);

        let cnt = g
            .messages
            .iter()
            .filter(|m| m.content == "正在推进")
            .count();
        assert_eq!(cnt, 2, "相差 >5 秒的相同回复是合法的，不能误杀");
    }

    /// 不同 sender 的同内容同毫秒消息互不干扰（pm 和 worker 同时说了同样的话）。
    #[test]
    fn push_message_dedup_is_per_sender() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let wid = g.add_worker("backend".into(), "claude".into(), 0);
        let cid = g.coordinator_id.clone();
        let ts = 5_000_000u64;

        g.push_message(GroupMessage::agent_message(
            cid.clone(),
            "收到".into(),
            "all".into(),
            ts,
            MessageChannel::Broadcast,
        ));
        // 同毫秒同内容但不同 sender（pm vs backend）→ 必须都收
        g.push_message(GroupMessage::agent_message(
            wid.clone(),
            "收到".into(),
            "all".into(),
            ts,
            MessageChannel::Broadcast,
        ));

        let cnt = g.messages.iter().filter(|m| m.content == "收到").count();
        assert_eq!(cnt, 2, "不同 sender 的同内容消息互不干扰");
    }
}
