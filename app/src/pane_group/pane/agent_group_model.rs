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

    /// 模拟群成员回复（当前没有真实 harness 接入时的占位逻辑）。
    /// 真实实现中应由 AgentGroupHarness 实际启动 claude/codex 进程并回传消息。
    fn simulate_reply(&mut self, recipient_id: &str) {
        let reply = if recipient_id == "coordinator" || self.group.find_member_by_id(recipient_id).is_none() {
            Some((
                self.group.coordinator_id.clone(),
                "📋 Received your request. I'll coordinate the worker agents and break this down into tasks. (Coordinator mode — real agent harness integration coming next.)".to_string(),
            ))
        } else {
            // 发给某个 worker
            self.group.find_member_by_id(recipient_id).map(|w| {
                (
                    w.member_id.clone(),
                    format!(
                        "🔧 Worker '{}' acknowledged the task. Working on it with cwork skills...",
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
