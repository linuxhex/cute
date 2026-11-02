//! Agent 群聊编排核心：管理「协调者 + 动态 worker」的群生命周期。
//!
//! 设计要点（对照 Orca 的层级编排模型简化而来）：
//! - 一个群（AgentGroup）默认只有一个协调者（coordinator），由 Claude Code agent 担任。
//! - 协调者根据用户需求**动态创建**不限数量的 worker，每个 worker 也是一个本地 harness agent。
//! - 所有成员**共享同一个 git worktree**（WorktreeMode::Shared），不做 per-worker 隔离。
//! - 本 crate 只负责内存状态编排与消息路由元数据，**不 spawn 任何进程**；
//!   真正的 agent 启动由 app 层对接 cute 已有的本地 harness 管道（`claude` / `codex` 等 CLI）。

pub mod blocker;
pub mod ghost;
pub mod handoff;
pub mod scaleout;
pub mod signals;

pub use blocker::{
    BlockerKind, BlockerRow, OpenBlocker, DEFAULT_BLOCKER_TIMEOUT_MS, HANDOFF_MISSING_SUMMARY,
    LOG_BLOCKERS_OPEN, LOG_BLOCKERS_STALE,
};
pub use ghost::{ghost_target_check, ghost_target_check_full, GhostVerdict};
pub use handoff::{
    truncate_chars, ArtifactKind, HandoffIncomplete, HandoffSpec, TaskArtifact, TaskBoardRow,
};
pub use scaleout::{next_instance_name, role_base_of, MAX_GROUP_MEMBERS, MAX_ROLE_REPLICAS};

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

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
    /// 构建一个新成员。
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
            status: AgentStatus::Spawning,
            current_task: None,
            worktree_id,
            created_at: now_ms,
            updated_at: now_ms,
        }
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

impl GroupMessage {
    /// 创建用户消息。
    pub fn user_message(content: String, recipient_id: String, now_ms: u64) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            sender: MessageSender::User,
            recipient_id,
            content,
            timestamp_ms: now_ms,
            message_type: MessageType::Chat,
            image_paths: Vec::new(),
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
            sender: MessageSender::User,
            recipient_id,
            content,
            timestamp_ms: now_ms,
            message_type: MessageType::Chat,
            image_paths,
        }
    }

    /// 创建 agent 消息。
    pub fn agent_message(
        agent_id: String,
        content: String,
        recipient_id: String,
        now_ms: u64,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            sender: MessageSender::Agent(agent_id),
            recipient_id,
            content,
            timestamp_ms: now_ms,
            message_type: MessageType::Chat,
            image_paths: Vec::new(),
        }
    }

    /// 创建系统消息。
    pub fn system_message(content: String, now_ms: u64) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            sender: MessageSender::System,
            recipient_id: "all".to_string(),
            content,
            timestamp_ms: now_ms,
            message_type: MessageType::System,
            image_paths: Vec::new(),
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
            sender: MessageSender::Agent(from_agent),
            recipient_id: to_agent,
            content: task,
            timestamp_ms: now_ms,
            message_type: MessageType::TaskDispatch,
            image_paths: Vec::new(),
        }
    }
}

/// 一个 Agent 群：一个协调者 + 动态 worker 集合。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentGroup {
    pub id: String,
    pub name: String,
    /// 协调者成员 id。
    pub coordinator_id: String,
    /// 所有成员（含协调者），以 member_id 为键。
    pub members: HashMap<String, GroupMember>,
    /// 共享 worktree 的 id（Shared 模式）。
    pub shared_worktree_id: Option<String>,
    pub worktree_mode: WorktreeMode,
    /// 群聊消息流（按时间追加）。
    pub messages: Vec<GroupMessage>,
    /// 默认使用的 cwork 技能列表（如 ["cwork-do", "cwork-implement"]）。
    /// 所有成员在群内工作时默认使用这些技能。
    pub default_skills: Vec<String>,
    /// 活跃任务列表。
    pub active_tasks: Vec<AgentTask>,
    /// US-3 打开的阻塞记录；旧存档缺字段时 serde default → 空。
    #[serde(default)]
    pub open_blockers: Vec<OpenBlocker>,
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
    /// 创建新群，自动包含一个协调者成员。
    /// 默认启用 cwork 技能（cwork-do, cwork-implement）。
    pub fn new(
        name: String,
        coordinator_harness: String,
        shared_worktree_id: Option<String>,
        now_ms: u64,
    ) -> Self {
        let mut members = HashMap::new();
        let coordinator = GroupMember::new(
            "coordinator".to_string(),
            AgentRole::Coordinator,
            coordinator_harness,
            shared_worktree_id.clone(),
            now_ms,
        );
        let coordinator_id = coordinator.member_id.clone();
        members.insert(coordinator_id.clone(), coordinator);

        // 默认使用 cwork 技能
        let default_skills = vec![
            "cwork-do".to_string(),
            "cwork-implement".to_string(),
        ];

        Self {
            id: Uuid::new_v4().to_string(),
            name,
            coordinator_id,
            members,
            shared_worktree_id,
            worktree_mode: WorktreeMode::Shared,
            messages: Vec::new(),
            default_skills,
            active_tasks: Vec::new(),
            open_blockers: Vec::new(),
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

        // 协调者首先发言 — 介绍自己 + 团队 + cwork-do 工作流
        let greeting = "👋 **协调者上线。**\n\n\
            我是这个多 agent 开发团队的协调者，负责用 **cwork-do** 工作流拆解需求、分派任务：\n\n\
            ```\n\
            目标 → 拆解 → 分派 → 执行 → 验证 → 收敛\n\
            ```\n\n\
            **团队成员：**\n\
            - 📋 产品经理（product-manager）— 需求分析、PRD\n\
            - 🏗️ 架构师（architect）— 技术方案、架构审查\n\
            - 🎨 UI/UX 设计师（ui-ux）— 界面设计、交互\n\
            - 💻 前端工程师（frontend）— 前端实现\n\
            - ⚙️ 后端工程师（backend）— 后端实现\n\
            - 🚀 运维工程师（devops）— 部署、监控\n\
            - 🧪 测试工程师（qa）— 测试、质量保障\n\n\
            **告诉我你想做什么，我来拆解并分派给团队。**";

        let msg = GroupMessage::agent_message(
            group.coordinator_id.clone(),
            greeting.to_string(),
            "all".to_string(),
            now_ms,
        );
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
        let worker = GroupMember::new(
            name,
            AgentRole::Worker,
            harness_type,
            self.shared_worktree_id.clone(),
            now_ms,
        );
        let id = worker.member_id.clone();
        self.members.insert(id.clone(), worker);
        self.updated_at = now_ms;
        id
    }

    /// 按 member_id 摘除 worker（DESPAWN 在途排空后调用）。禁止删协调者。
    pub fn remove_worker(&mut self, member_id: &str, now_ms: u64) -> Result<(), &'static str> {
        if member_id == self.coordinator_id {
            return Err("cannot_remove_coordinator");
        }
        if self.members.remove(member_id).is_none() {
            return Err("member_not_found");
        }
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
    pub fn push_message(&mut self, msg: GroupMessage) {
        self.updated_at = msg.timestamp_ms;
        self.messages.push(msg);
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

    /// 预填分派自检项（写入面 B）；找不到任务则 no-op。
    pub fn set_task_acceptance(&mut self, task_id: &str, acceptance: Vec<String>, now_ms: u64) {
        if let Some(task) = self.active_tasks.iter_mut().find(|t| t.id == task_id) {
            task.handoff.acceptance = acceptance;
            task.updated_at = now_ms;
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
            self.upsert_handoff_missing_blocker(task_id, &worker_id, now_ms);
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
                "coordinator 强制收口".to_string(),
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
        self.updated_at = now_ms;
    }

    /// 缺产物时 upsert「交接物缺失」阻塞 + 系统消息（同源 source_message_id）。
    fn upsert_handoff_missing_blocker(
        &mut self,
        task_id: &str,
        opener_id: &str,
        now_ms: u64,
    ) {
        let content = blocker::handoff_missing_system_content(task_id);
        // 已有同 task 未关闭的交接物缺失 → 不重复开。
        let already = self.open_blockers.iter().any(|b| {
            b.is_open()
                && b.summary.contains(HANDOFF_MISSING_SUMMARY)
                && b.summary.contains(task_id)
        });
        let msg = GroupMessage::system_message(content, now_ms);
        if !already {
            let blocker = blocker::open_blocker_from_message(
                &msg,
                BlockerKind::Blocked,
                format!("{HANDOFF_MISSING_SUMMARY} (task={task_id})"),
                self.coordinator_id.clone(),
            );
            // opener 用 worker，覆盖 system 默认。
            let mut blocker = blocker;
            blocker.opener_id = opener_id.to_string();
            self.open_blockers.push(blocker);
        }
        self.push_message(msg);
        self.log_blocker_counts();
    }

    fn log_blocker_counts(&self) {
        let open = self.open_blockers.iter().filter(|b| b.is_open()).count();
        let stale = self
            .open_blockers
            .iter()
            .filter(|b| b.is_open() && b.escalated_at.is_some())
            .count();
        log::info!(
            target: "agent_group",
            "{LOG_BLOCKERS_OPEN}={{count={open}}} {LOG_BLOCKERS_STALE}={{count={stale}}}"
        );
    }

    /// US-1 看板投影：Pending|InProgress 全量 + 本会话最近终态 ≤5（按 updated_at）。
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
        terminal.truncate(5);

        active
            .into_iter()
            .chain(terminal)
            .map(|t| {
                let worker_name = self
                    .members
                    .get(&t.worker_id)
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|| t.worker_id.clone());
                let missing = t.handoff_enforced
                    && t.handoff.artifact_refs.is_empty()
                    && matches!(t.status, TaskStatus::Pending | TaskStatus::InProgress);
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
                }
            })
            .collect()
    }

    /// US-3：未关闭阻塞投影。
    pub fn open_blocker_rows(&self, now_ms: u64) -> Vec<BlockerRow> {
        self.open_blockers
            .iter()
            .filter(|b| b.is_open())
            .map(|b| {
                let opener_name = self
                    .members
                    .get(&b.opener_id)
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|| b.opener_id.clone());
                let owner_name = self
                    .members
                    .get(&b.owner_id)
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|| b.owner_id.clone());
                blocker::to_blocker_row(b, opener_name, owner_name, now_ms)
            })
            .collect()
    }

    /// 消息入列后开/闭 OpenBlocker。关闭宁漏勿误。
    pub fn observe_message_for_blockers(&mut self, msg: &GroupMessage) {
        if !blocker::should_observe(msg) {
            return;
        }
        let content = &msg.content;

        // 开：`[阻塞]` / `[待决]`
        if let Some((kind, summary)) = blocker::detect_open_kind(content) {
            // 同 source_message_id 不重复开。
            let dup = self
                .open_blockers
                .iter()
                .any(|b| b.source_message_id == msg.id);
            if !dup {
                let b = blocker::open_blocker_from_message(
                    msg,
                    kind,
                    summary,
                    self.coordinator_id.clone(),
                );
                self.open_blockers.push(b);
                self.log_blocker_counts();
            }
        }

        // 关：UNBLOCK 同门
        if let Some(gate) = blocker::parse_unblock_gate(content) {
            for b in self.open_blockers.iter_mut() {
                if b.is_open() && blocker::gate_matches_summary(&gate, &b.summary) {
                    b.closed_at = Some(msg.timestamp_ms);
                    b.close_reason = Some("unblock".to_string());
                }
            }
            self.log_blocker_counts();
        }

        // 关：`[决策]` 只关显式引用
        if blocker::is_decision_message(content) {
            let mut closed_any = false;
            for b in self.open_blockers.iter_mut() {
                if b.is_open() && blocker::decision_references_blocker(content, b) {
                    b.closed_at = Some(msg.timestamp_ms);
                    b.close_reason = Some("decision".to_string());
                    closed_any = true;
                }
            }
            if closed_any {
                self.log_blocker_counts();
            }
        }
    }

    /// 超时升级：只产文案，不改 task、不 SPAWN；同一 blocker 不重复刷屏。
    pub fn escalate_stale_blockers(&mut self, now_ms: u64, timeout_ms: u64) -> Vec<String> {
        let mut out = Vec::new();
        for b in self.open_blockers.iter_mut() {
            if !b.is_open() || b.escalated_at.is_some() {
                continue;
            }
            if now_ms.saturating_sub(b.opened_at) < timeout_ms {
                continue;
            }
            b.escalated_at = Some(now_ms);
            out.push(format!(
                "待你决策：{}（已等待 {} 分钟）",
                truncate_chars(&b.summary, 36),
                now_ms.saturating_sub(b.opened_at) / 60_000
            ));
        }
        if !out.is_empty() {
            self.log_blocker_counts();
        }
        out
    }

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
        self.updated_at = now_ms;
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

    /// 获取所有活跃任务。
    pub fn pending_tasks(&self) -> impl Iterator<Item = &AgentTask> {
        self.active_tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Pending || t.status == TaskStatus::InProgress)
    }
}

/// 群管理器：持有所有活跃群。
#[derive(Debug, Clone, Default)]
pub struct AgentGroupManager {
    groups: HashMap<String, AgentGroup>,
}

impl AgentGroupManager {
    pub fn new() -> Self {
        Self {
            groups: HashMap::new(),
        }
    }

    /// 创建群，返回群 id。
    pub fn create_group(
        &mut self,
        name: String,
        coordinator_harness: String,
        shared_worktree_id: Option<String>,
        now_ms: u64,
    ) -> String {
        let group = AgentGroup::new(name, coordinator_harness, shared_worktree_id, now_ms);
        let id = group.id.clone();
        self.groups.insert(id.clone(), group);
        id
    }

    /// 获取群（可变）。
    pub fn get_group_mut(&mut self, group_id: &str) -> Option<&mut AgentGroup> {
        self.groups.get_mut(group_id)
    }

    /// 获取群（不可变）。
    pub fn get_group(&self, group_id: &str) -> Option<&AgentGroup> {
        self.groups.get(group_id)
    }

    /// 列出所有群（用于 UI 标签栏）。
    pub fn list_groups(&self) -> impl Iterator<Item = &AgentGroup> {
        self.groups.values()
    }

    /// 删除群。
    pub fn remove_group(&mut self, group_id: &str) -> Option<AgentGroup> {
        self.groups.remove(group_id)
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
mod tests {
    use super::*;

    #[test]
    fn create_group_has_coordinator() {
        let g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        assert_eq!(g.members.len(), 1);
        assert!(g.coordinator().is_some());
        assert_eq!(g.coordinator().unwrap().role, AgentRole::Coordinator);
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

    #[test]
    fn status_summary_counts_correctly() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        // Set coordinator to Waiting (not active)
        g.coordinator_mut().unwrap().set_status(AgentStatus::Waiting, 0);

        let w1 = g.add_worker("worker-1".into(), "claude".into(), 0);
        let w2 = g.add_worker("worker-2".into(), "claude".into(), 0);

        g.dispatch_task(w1.clone(), "Task 1".into(), 100);
        g.find_member_by_id_mut(&w2).unwrap().set_status(AgentStatus::Done, 100);

        let summary = g.status_summary();
        assert!(summary.contains("Total: 3"));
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
        let msg = g
            .messages
            .iter()
            .find(|m| m.id == anchor)
            .expect("anchor must point to pushed TaskDispatch");
        assert_eq!(msg.message_type, MessageType::TaskDispatch);
        assert!(task.handoff_enforced);
    }

    #[test]
    fn try_complete_rejects_without_artifacts() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let wid = g.add_worker("backend".into(), "claude".into(), 10);
        let task_id = g.dispatch_task(wid.clone(), "实现 B1".into(), 20);
        let err = g
            .try_complete_task(&task_id, vec![], &[], false, 30)
            .unwrap_err();
        assert_eq!(err, HandoffIncomplete::MissingArtifacts);
        let task = g.active_tasks.iter().find(|t| t.id == task_id).unwrap();
        assert_eq!(task.status, TaskStatus::InProgress);
        assert_eq!(
            g.find_member_by_id(&wid).unwrap().status,
            AgentStatus::Waiting
        );
        assert!(
            g.messages.iter().any(|m| {
                m.message_type == MessageType::System
                    && m.content.contains(HANDOFF_MISSING_SUMMARY)
            }),
            "must emit [阻塞] 交接物缺失"
        );
        assert!(
            g.open_blockers.iter().any(|b| b.is_open()),
            "must open blocker"
        );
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
                .any(|m| m.content.contains("coordinator 强制收口"))
        );
    }

    #[test]
    fn legacy_task_unenforced_still_completes() {
        // 旧 JSON 缺 handoff 字段 → serde default：enforced=false，可直接 Completed。
        let json = r#"{
            "id": "g1",
            "name": "legacy",
            "coordinator_id": "c1",
            "members": {
                "c1": {
                    "member_id": "c1",
                    "name": "coordinator",
                    "role": "Coordinator",
                    "harness_type": "claude",
                    "status": "Waiting",
                    "current_task": null,
                    "worktree_id": null,
                    "created_at": 0,
                    "updated_at": 0
                },
                "w1": {
                    "member_id": "w1",
                    "name": "backend",
                    "role": "Worker",
                    "harness_type": "claude",
                    "status": "Working",
                    "current_task": "旧任务",
                    "worktree_id": null,
                    "created_at": 0,
                    "updated_at": 0
                }
            },
            "shared_worktree_id": null,
            "worktree_mode": "Shared",
            "messages": [],
            "default_skills": [],
            "active_tasks": [{
                "id": "t-legacy",
                "assignee_id": "c1",
                "worker_id": "w1",
                "description": "旧任务",
                "status": "InProgress",
                "created_at": 1,
                "updated_at": 1
            }],
            "created_at": 0,
            "updated_at": 0
        }"#;
        let mut g: AgentGroup = serde_json::from_str(json).expect("old JSON must deserialize");
        assert!(!g.active_tasks[0].handoff_enforced);
        assert!(g.active_tasks[0].dispatch_message_id.is_none());
        assert!(g.active_tasks[0].handoff.artifact_refs.is_empty());
        assert!(g.open_blockers.is_empty());

        g.update_task_status("t-legacy", TaskStatus::Completed, 99);
        assert_eq!(g.active_tasks[0].status, TaskStatus::Completed);
        assert_eq!(g.find_member_by_id("w1").unwrap().status, AgentStatus::Done);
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

    /// §5 GWT：enforced 空产物走 Failed/Cancelled 允许终态；不假装 Completed；不清业务阻塞。
    #[test]
    fn failed_cancelled_allow_without_artifacts() {
        for terminal in [TaskStatus::Failed, TaskStatus::Cancelled] {
            let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
            let wid = g.add_worker("backend".into(), "claude".into(), 10);
            let task_id = g.dispatch_task(wid.clone(), "实现 B1".into(), 20);
            assert!(g.active_tasks.iter().any(|t| t.id == task_id && t.handoff_enforced));
            assert!(g
                .active_tasks
                .iter()
                .find(|t| t.id == task_id)
                .unwrap()
                .handoff
                .artifact_refs
                .is_empty());

            // 先开一条业务阻塞（非交接物缺失），终态后必须仍开。
            let biz = GroupMessage::agent_message(
                wid.clone(),
                "[阻塞] 缺 schema".into(),
                "all".into(),
                25,
            );
            g.observe_message_for_blockers(&biz);
            assert_eq!(g.open_blockers.iter().filter(|b| b.is_open()).count(), 1);
            let biz_id = g.open_blockers[0].id.clone();

            g.update_task_status(&task_id, terminal, 30);

            let task = g.active_tasks.iter().find(|t| t.id == task_id).unwrap();
            assert_eq!(task.status, terminal, "{terminal:?} must reach terminal");
            assert_ne!(task.status, TaskStatus::Completed);
            assert_eq!(
                g.find_member_by_id(&wid).unwrap().status,
                AgentStatus::Waiting,
                "{terminal:?} worker back to Waiting"
            );

            let open: Vec<_> = g.open_blockers.iter().filter(|b| b.is_open()).collect();
            assert_eq!(open.len(), 1, "{terminal:?} must keep business blocker open");
            assert_eq!(open[0].id, biz_id);
            assert!(
                !open[0].summary.contains(HANDOFF_MISSING_SUMMARY),
                "remaining open blocker must be the business one, not handoff-missing"
            );
        }
    }

    #[test]
    fn blocker_opens_on_blocked_prefix() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let wid = g.add_worker("backend".into(), "claude".into(), 10);
        let msg = GroupMessage::agent_message(
            wid,
            "[阻塞] 缺 schema".into(),
            "all".into(),
            50,
        );
        g.observe_message_for_blockers(&msg);
        assert_eq!(g.open_blocker_rows(50).len(), 1);
        assert_eq!(g.open_blockers[0].source_message_id, msg.id);
        assert!(g.open_blockers[0].closed_at.is_none());
    }

    #[test]
    fn decision_closes_only_referenced_blocker() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let wid = g.add_worker("backend".into(), "claude".into(), 10);
        let m1 = GroupMessage::agent_message(
            wid.clone(),
            "[阻塞] 缺 schema".into(),
            "all".into(),
            50,
        );
        let m2 = GroupMessage::agent_message(
            wid,
            "[阻塞] 缺 API".into(),
            "all".into(),
            51,
        );
        g.observe_message_for_blockers(&m1);
        g.observe_message_for_blockers(&m2);
        assert_eq!(g.open_blockers.iter().filter(|b| b.is_open()).count(), 2);

        let b1_id = g.open_blockers[0].id.clone();
        let decision = GroupMessage::agent_message(
            g.coordinator_id.clone(),
            format!("[决策] 关闭 {b1_id}"),
            "all".into(),
            60,
        );
        g.observe_message_for_blockers(&decision);
        let open: Vec<_> = g.open_blockers.iter().filter(|b| b.is_open()).collect();
        assert_eq!(open.len(), 1, "unreferenced blocker must stay open");
        assert_ne!(open[0].id, b1_id);

        // 无引用的决策不得误关剩余
        let fuzzy = GroupMessage::agent_message(
            g.coordinator_id.clone(),
            "[决策] 大家都继续干".into(),
            "all".into(),
            70,
        );
        g.observe_message_for_blockers(&fuzzy);
        assert_eq!(g.open_blockers.iter().filter(|b| b.is_open()).count(), 1);
    }

    #[test]
    fn unblock_closes_same_gate_only() {
        let mut g = AgentGroup::new("test".into(), "claude".into(), None, 0);
        let wid = g.add_worker("backend".into(), "claude".into(), 10);
        let m1 = GroupMessage::agent_message(
            wid.clone(),
            "[阻塞] 等 master-ready".into(),
            "all".into(),
            50,
        );
        let m2 = GroupMessage::agent_message(
            wid,
            "[阻塞] 等 schema".into(),
            "all".into(),
            51,
        );
        g.observe_message_for_blockers(&m1);
        g.observe_message_for_blockers(&m2);

        let ub = GroupMessage::agent_message(
            g.coordinator_id.clone(),
            "UNBLOCK:master-ready".into(),
            "all".into(),
            60,
        );
        g.observe_message_for_blockers(&ub);
        let open: Vec<_> = g.open_blockers.iter().filter(|b| b.is_open()).collect();
        assert_eq!(open.len(), 1);
        assert!(open[0].summary.contains("schema"));
    }
}
