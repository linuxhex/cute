//! US-2 交接契约：产物种类、自检清单、完成门禁错误。
//!
//! P0 写入面 = B：分派预填 `acceptance`；完成只认显式传入的 artifacts / acceptance_hits。
//! 不做 CLI 输出启发式抽取。

use serde::{Deserialize, Serialize};

/// 交付物种类（对齐 PRD `diff|path|test|grep|url|other`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Diff,
    Path,
    Test,
    Grep,
    Url,
    Other,
}

/// 单条交付物引用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskArtifact {
    pub kind: ArtifactKind,
    /// 路径 / commit / URL / 命令摘要。
    pub ref_path: String,
    /// 可选说明；可空串。
    #[serde(default)]
    pub note: String,
}

impl TaskArtifact {
    pub fn new(kind: ArtifactKind, ref_path: impl Into<String>) -> Self {
        Self {
            kind,
            ref_path: ref_path.into(),
            note: String::new(),
        }
    }
}

/// 任务交接规格：自检项 + 产物引用 + 可选上游阻塞。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffSpec {
    /// 分派时预填的自检清单（对齐 PRD `self_check`）。
    #[serde(default)]
    pub acceptance: Vec<String>,
    /// 已提交交付物；空则严格模式下不可 Completed。
    #[serde(default)]
    pub artifact_refs: Vec<TaskArtifact>,
    /// 可选：阻塞的上游 task_id。
    #[serde(default)]
    pub blocker_of: Option<String>,
}

/// `try_complete_task` 在严格模式下拒绝完成时的错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HandoffIncomplete {
    #[error("handoff incomplete: missing artifacts")]
    MissingArtifacts,
}

/// 看板行投影（只读，供 view）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskBoardRow {
    pub task_id: String,
    pub worker_id: String,
    pub worker_name: String,
    pub status: String,
    /// 描述截断 ≤28 字。
    pub description_truncated: String,
    pub updated_at: u64,
    pub dispatch_message_id: Option<String>,
    pub artifact_count: usize,
    /// 缺产物：enforced 且 artifacts 空且仍非终态 Completed。
    pub missing_artifacts: bool,
    /// G1（PRD 需求 1）：执行成员当前是否处于 `AgentStatus::Blocked`。
    /// 只投影事实，看板「Blocked 列」的派生映射（InProgress + worker_blocked → Blocked 列）
    /// 归 model/UI 层（契约 §2.3：TaskStatus 无 Blocked 态，不改状态机）。
    /// 旧存档无此字段 → false。
    #[serde(default)]
    pub worker_blocked: bool,
    /// G2：本会话终态任务总数（不受 truncate(10) 截断影响），供「展开全部 (N)」显示。
    /// 旧存档无此字段 → 0。
    #[serde(default)]
    pub terminal_total: usize,
    /// G3：卡点摘要 = 该成员最近一条 Blocked/Error 语义消息截断到 80 字符；
    /// 无此类消息 → None。由 crate 拼好（消息存储在 crate 内），UI 不做消息回查。
    /// 仅 worker_blocked=true 的行有值；旧存档无此字段 → None。
    #[serde(default)]
    pub blocker_summary: Option<String>,
}

/// 截断描述到至多 `max_chars` 个 Unicode 标量（UI 字宽近似）。
pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// G3：卡点摘要截断到恰好 80 个 Unicode 标量（含结尾省略号）。
/// 短于 80 字原样返回；空串返回 None（不显示空行）。
pub fn blocker_summary_of(content: &str) -> Option<String> {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_chars(trimmed, BLOCKER_SUMMARY_MAX_CHARS))
}

/// G3：卡点摘要上限（PRD 需求 1：截断到 80 字符）。
pub const BLOCKER_SUMMARY_MAX_CHARS: usize = 80;

/// G2：终态任务看板默认保留条数（PRD 需求 1：Done 列默认最近 10 条，可展开）。
pub const TERMINAL_ROWS_LIMIT: usize = 10;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_chars_keeps_short() {
        assert_eq!(truncate_chars("短", 28), "短");
    }

    #[test]
    fn truncate_chars_cuts_long() {
        // 必须 >28 个 Unicode 标量，才触发截断 + 省略号。
        let s = "一二三四五六七八九十十一十二十三十四十五十六十七十八十九二十";
        assert!(s.chars().count() > 28, "fixture must exceed max_chars");
        let t = truncate_chars(s, 28);
        assert_eq!(t.chars().count(), 28);
        assert!(t.ends_with('…'));
    }
}
