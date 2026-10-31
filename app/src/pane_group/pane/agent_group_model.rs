// Agent Group 群聊运行时模型
//
// 持有群聊的全部可变状态：消息流、成员、输入框内容。
// 作为 cuteui `Entity` 挂载到 AgentGroupView，render 时读取它。

use cute_agent_group::{AgentGroup, GroupMessage, MessageSender, MessageType};
use cuteui::{Entity, ModelHandle};
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Agent Group 群聊运行时状态。
pub struct AgentGroupModel {
    pub group: AgentGroup,
    /// 输入框当前内容。
    pub input_buffer: String,
    /// 当前用户选择的收件人（默认 "coordinator"）。
    pub selected_recipient: String,
}

impl AgentGroupModel {
    /// 创建新群（协调者先说话）。
    pub fn new(group_name: String) -> Self {
        let group = AgentGroup::new_with_greeting(
            group_name,
            "claude".to_string(),
            None,
            now_ms(),
        );
        Self {
            group,
            input_buffer: String::new(),
            selected_recipient: "coordinator".to_string(),
        }
    }

    /// 用户发送消息。返回 true 表示确实发送了（非空）。
    pub fn send_user_message(&mut self) -> bool {
        let content = self.input_buffer.trim().to_string();
        if content.is_empty() {
            return false;
        }

        let recipient = self.selected_recipient.clone();

        // 解析 @worker 提及
        let mentions = cute_agent_group::parse_mentions(&content);
        let resolved_recipient = if !mentions.is_empty() {
            // 第一个 @ 的成员名作为收件人
            mentions
                .first()
                .and_then(|name| self.group.find_member_by_name(name))
                .map(|m| m.member_id.clone())
                .unwrap_or_else(|| recipient.clone())
        } else {
            recipient.clone()
        };

        let msg = GroupMessage {
            id: uuid::Uuid::new_v4().to_string(),
            sender: MessageSender::User,
            recipient_id: resolved_recipient.clone(),
            content,
            timestamp_ms: now_ms(),
            message_type: MessageType::Chat,
        };
        self.group.push_message(msg);

        // 模拟协调者/worker 的自动回复（占位演示：让群"活"起来）
        self.simulate_reply(&resolved_recipient);

        self.input_buffer.clear();
        true
    }

    /// 模拟群成员回复（展示 cwork-do 工作流执行过程）。
    /// 真实实现中应由 AgentGroupHarness 实际启动 claude/codex 进程并回传消息。
    fn simulate_reply(&mut self, recipient_id: &str) {
        let last_user_msg = self
            .group
            .messages
            .iter()
            .rev()
            .find(|m| matches!(m.sender, MessageSender::User))
            .map(|m| m.content.clone())
            .unwrap_or_default();

        let reply = if recipient_id == "coordinator" || self.group.find_member_by_id(recipient_id).is_none() {
            // 协调者使用 cwork-do 工作流分解任务
            Some((
                self.group.coordinator_id.clone(),
                format!(
                    "🎯 **cwork-do workflow activated**\n\n\
                     Received: \"{}\"\n\n\
                     **Step 1: Goal Clarification**\n\
                     Breaking down the requirement into concrete deliverables...\n\n\
                     **Step 2: Task Decomposition**\n\
                     - Task A: Analysis & design → @worker-1\n\
                     - Task B: Implementation → @worker-2\n\
                     - Task C: Testing & validation → @worker-3\n\n\
                     **Step 3: Dispatch to workers**\n\
                     Workers will execute using cwork-implement / cwork-test skills.\n\n\
                     *(Real agent harness integration pending — workers are simulated for now)*",
                    last_user_msg.chars().take(80).collect::<String>()
                ),
            ))
        } else {
            // Worker 使用 cwork 技能执行任务
            self.group.find_member_by_id(recipient_id).map(|w| {
                (
                    w.member_id.clone(),
                    format!(
                        "🔧 **Worker '{}' executing with cwork skills**\n\n\
                         - Skill: cwork-implement (requirement analysis + implementation)\n\
                         - Status: Working in shared worktree\n\
                         - Progress: Analyzing task → coding → running tests → verifying\n\n\
                         *(Simulated response — real harness will stream actual output)*",
                        w.name
                    ),
                )
            })
        };

        if let Some((sender_id, text)) = reply {
            let msg = GroupMessage::agent_message(
                sender_id,
                text,
                "all".to_string(),
                now_ms(),
            );
            self.group.push_message(msg);
        }
    }

    /// 添加一个 worker（演示用，真实实现由协调者动态创建）。
    pub fn add_worker(&mut self, name: String, harness_type: String) {
        self.group.add_worker(name, harness_type, now_ms());
    }
}

impl Entity for AgentGroupModel {
    type Event = ();
}
