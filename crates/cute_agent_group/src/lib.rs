//! Agent 群聊编排核心：管理「协调者 + 动态 worker」的群生命周期。
//!
//! 设计要点（对照 Orca 的层级编排模型简化而来）：
//! - 一个群（AgentGroup）默认只有一个协调者（coordinator），由 Claude Code agent 担任。
//! - 协调者根据用户需求**动态创建**不限数量的 worker，每个 worker 也是一个本地 harness agent。
//! - 所有成员**共享同一个 git worktree**（WorktreeMode::Shared），不做 per-worker 隔离。
//! - 本 crate 只负责内存状态编排与消息路由元数据，**不 spawn 任何进程**；
//!   真正的 agent 启动由 app 层对接 cute 已有的本地 harness 管道（`claude` / `codex` 等 CLI）。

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

impl AgentTask {
    pub fn new(assignee_id: String, worker_id: String, description: String, now_ms: u64) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            assignee_id,
            worker_id,
            description,
            status: TaskStatus::Pending,
            created_at: now_ms,
            updated_at: now_ms,
        }
    }

    pub fn set_status(&mut self, status: TaskStatus, now_ms: u64) {
        self.status = status;
        self.updated_at = now_ms;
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

    /// 根据成员 id 查找。
    pub fn find_member_by_id(&self, id: &str) -> Option<&GroupMember> {
        self.members.get(id)
    }

    /// 根据成员 id 查找（可变）。
    pub fn find_member_by_id_mut(&mut self, id: &str) -> Option<&mut GroupMember> {
        self.members.get_mut(id)
    }

    /// 创建任务并分派给 worker。
    pub fn dispatch_task(
        &mut self,
        worker_id: String,
        description: String,
        now_ms: u64,
    ) -> String {
        let task = AgentTask::new(
            self.coordinator_id.clone(),
            worker_id.clone(),
            description.clone(),
            now_ms,
        );
        let task_id = task.id.clone();
        self.active_tasks.push(task);

        // 更新 worker 状态
        if let Some(worker) = self.members.get_mut(&worker_id) {
            worker.set_status(AgentStatus::Working, now_ms);
            worker.set_task(Some(description.clone()), now_ms);
        }

        // 添加任务分派消息
        let msg = GroupMessage::task_dispatch_message(
            self.coordinator_id.clone(),
            worker_id,
            description,
            now_ms,
        );
        self.push_message(msg);

        task_id
    }

    /// 更新任务状态。
    pub fn update_task_status(&mut self, task_id: &str, status: TaskStatus, now_ms: u64) {
        if let Some(task) = self.active_tasks.iter_mut().find(|t| t.id == task_id) {
            task.set_status(status, now_ms);

            // 如果任务完成，更新 worker 状态
            if status == TaskStatus::Completed || status == TaskStatus::Failed {
                if let Some(worker) = self.members.get_mut(&task.worker_id) {
                    worker.set_status(
                        if status == TaskStatus::Completed {
                            AgentStatus::Done
                        } else {
                            AgentStatus::Failed
                        },
                        now_ms,
                    );
                    worker.set_task(None, now_ms);
                }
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
/// 会去掉末尾的标点符号（，。！？、等），但保留名字内部的中文/字母/连字符。
pub fn parse_mentions(content: &str) -> Vec<String> {
    content
        .split_whitespace()
        .filter_map(|token| {
            // 去掉末尾的标点（中英文标点、括号等），但保留名字主体
            let t = token.trim_end_matches(|c: char| {
                c.is_ascii_punctuation()
                    || matches!(c, '，' | '。' | '！' | '？' | '、' | '；' | '：' | '（' | '）' | '(' | ')')
            });
            t.strip_prefix('@').map(|name| name.to_string())
        })
        .filter(|name| !name.is_empty())
        .collect()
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

        g.update_task_status(&task_id, TaskStatus::Completed, 200);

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
}
