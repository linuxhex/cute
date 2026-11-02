//! US-3 阻塞链：开/闭 OpenBlocker、投影行、超时升级文案。
//!
//! 关闭规则（宁漏勿误）：
//! - `UNBLOCK:<门名>` 只关同门摘要；
//! - `[决策]` 只关正文显式引用的 blocker id / source_message_id；
//! - 关不上就留着，禁止按摘要模糊清全部。

use crate::handoff::truncate_chars;
use crate::signals::{BLOCKED, DECISION, PENDING, UNBLOCK};
use crate::{GroupMessage, MessageType};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 阻塞种类：`[阻塞]` / `[待决]`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockerKind {
    Blocked,
    Pending,
}

impl BlockerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Pending => "pending",
        }
    }
}

/// 一条未/已关闭的阻塞记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenBlocker {
    pub id: String,
    pub kind: BlockerKind,
    pub opener_id: String,
    pub summary: String,
    pub opened_at: u64,
    pub owner_id: String,
    pub source_message_id: String,
    #[serde(default)]
    pub closed_at: Option<u64>,
    #[serde(default)]
    pub close_reason: Option<String>,
    /// 已升级过则不再重复刷屏（crate 内记标）。
    #[serde(default)]
    pub escalated_at: Option<u64>,
}

impl OpenBlocker {
    pub fn is_open(&self) -> bool {
        self.closed_at.is_none()
    }
}

/// 阻塞条投影（只读，供 view；调用方可再截断默认最多 3）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockerRow {
    pub blocker_id: String,
    pub kind: BlockerKind,
    pub opener_name: String,
    /// 摘要截断 ≤36 字。
    pub summary: String,
    pub waited_minutes: u64,
    pub owner_name: String,
    pub source_message_id: String,
    pub escalated: bool,
}

/// 可观测日志字段名占位（devops 可再定版）。
pub const LOG_BLOCKERS_OPEN: &str = "agent_group.blockers.open";
pub const LOG_BLOCKERS_STALE: &str = "agent_group.blockers.stale";

/// 默认超时：10 分钟。
pub const DEFAULT_BLOCKER_TIMEOUT_MS: u64 = 600_000;

/// 从消息内容识别开阻塞：`[阻塞]` / `[待决]`。
pub fn detect_open_kind(content: &str) -> Option<(BlockerKind, String)> {
    let trimmed = content.strip_prefix(' ').unwrap_or(content);
    if let Some(rest) = trimmed.strip_prefix(BLOCKED.prefix) {
        let summary = rest.trim().to_string();
        if summary.is_empty() {
            return None;
        }
        return Some((BlockerKind::Blocked, summary));
    }
    if let Some(rest) = trimmed.strip_prefix(PENDING.prefix) {
        let summary = rest.trim().to_string();
        if summary.is_empty() {
            return None;
        }
        return Some((BlockerKind::Pending, summary));
    }
    None
}

/// 解析 `UNBLOCK:<门>` 门名（trim，可带 `-ready` 后缀原样保留供同门匹配）。
pub fn parse_unblock_gate(content: &str) -> Option<String> {
    let trimmed = content.strip_prefix(' ').unwrap_or(content);
    let rest = trimmed.strip_prefix(UNBLOCK.prefix)?;
    let gate = rest.trim();
    if gate.is_empty() {
        None
    } else {
        Some(gate.to_string())
    }
}

/// 是否为 `[决策]` 消息。
pub fn is_decision_message(content: &str) -> bool {
    let trimmed = content.strip_prefix(' ').unwrap_or(content);
    trimmed.starts_with(DECISION.prefix)
}

/// 同门匹配：blocker.summary 含门名，或门名含 summary 关键片段。
pub fn gate_matches_summary(gate: &str, summary: &str) -> bool {
    let g = gate.trim();
    let s = summary.trim();
    if g.is_empty() || s.is_empty() {
        return false;
    }
    // 精确/包含：`master-ready` 对 summary「等 master-ready」
    s.contains(g) || g.contains(s)
}

/// `[决策]` 正文是否显式引用该 blocker（id 或 source_message_id）。
pub fn decision_references_blocker(content: &str, blocker: &OpenBlocker) -> bool {
    if !is_decision_message(content) {
        return false;
    }
    content.contains(&blocker.id) || content.contains(&blocker.source_message_id)
}

/// 由消息构造一条新 OpenBlocker。
pub fn open_blocker_from_message(
    msg: &GroupMessage,
    kind: BlockerKind,
    summary: String,
    owner_id: String,
) -> OpenBlocker {
    let opener_id = match &msg.sender {
        crate::MessageSender::Agent(id) => id.clone(),
        crate::MessageSender::User => "user".to_string(),
        crate::MessageSender::System => "system".to_string(),
    };
    OpenBlocker {
        id: Uuid::new_v4().to_string(),
        kind,
        opener_id,
        summary,
        opened_at: msg.timestamp_ms,
        owner_id,
        source_message_id: msg.id.clone(),
        closed_at: None,
        close_reason: None,
        escalated_at: None,
    }
}

/// 交接物缺失专用系统阻塞摘要前缀（与 UI/US-2 文案对齐）。
pub const HANDOFF_MISSING_SUMMARY: &str = "交接物缺失";

/// 构造「交接物缺失」系统消息内容。
pub fn handoff_missing_system_content(task_id: &str) -> String {
    format!(
        "{} {} (task={})",
        BLOCKED.prefix,
        HANDOFF_MISSING_SUMMARY,
        task_id
    )
}

/// 把 OpenBlocker 投影成 BlockerRow。
pub fn to_blocker_row(
    b: &OpenBlocker,
    opener_name: String,
    owner_name: String,
    now_ms: u64,
) -> BlockerRow {
    let waited = now_ms.saturating_sub(b.opened_at) / 60_000;
    BlockerRow {
        blocker_id: b.id.clone(),
        kind: b.kind,
        opener_name,
        summary: truncate_chars(&b.summary, 36),
        waited_minutes: waited,
        owner_name,
        source_message_id: b.source_message_id.clone(),
        escalated: b.escalated_at.is_some(),
    }
}

/// 忽略非 Chat/System 以外？观察所有带正文的入列消息。
pub fn should_observe(msg: &GroupMessage) -> bool {
    !matches!(msg.message_type, MessageType::Error)
        && !msg.content.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_blocked_and_pending() {
        let (k, s) = detect_open_kind("[阻塞] 缺 schema").unwrap();
        assert_eq!(k, BlockerKind::Blocked);
        assert_eq!(s, "缺 schema");
        let (k, s) = detect_open_kind("[待决] 选 A 还是 B").unwrap();
        assert_eq!(k, BlockerKind::Pending);
        assert_eq!(s, "选 A 还是 B");
        assert!(detect_open_kind("普通闲聊").is_none());
    }

    #[test]
    fn unblock_gate_parse() {
        assert_eq!(
            parse_unblock_gate("UNBLOCK:master-ready").as_deref(),
            Some("master-ready")
        );
        assert!(parse_unblock_gate("UNBLOCK:").is_none());
    }

    #[test]
    fn decision_requires_explicit_ref() {
        let b = OpenBlocker {
            id: "blk-1".into(),
            kind: BlockerKind::Blocked,
            opener_id: "w".into(),
            summary: "缺 schema".into(),
            opened_at: 0,
            owner_id: "c".into(),
            source_message_id: "msg-9".into(),
            closed_at: None,
            close_reason: None,
            escalated_at: None,
        };
        assert!(!decision_references_blocker("[决策] 大家继续", &b));
        assert!(decision_references_blocker("[决策] 关闭 blk-1", &b));
        assert!(decision_references_blocker("[决策] 回应 msg-9", &b));
    }
}
