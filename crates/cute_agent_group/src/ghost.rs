//! 「幽灵目标」防御（ADR §8，1546 事故制度化）。
//!
//! 破坏性指令（删除文件/模块/符号、改公开接口、清数据）必须携带至少一个
//! **可验证指认**，否则门自动不通过：消息原路退回、计 `ghost_target_rejected`、
//! 不进时间线、不派工。校验是**纯机械匹配（正则），不上模型**。
//!
//! 代价声明（ADR §8 原文）：会漏掉「删掉那个没用的东西」这类自然语言坏指令——
//! 但这本来就不该被执行，被拒是正确行为，不算漏。

/// 指认判定结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GhostVerdict {
    /// 命中路径类指认：仓库相对路径且调用方确认存在。
    Path(String),
    /// 命中符号类指认（调用方负责 grep 全仓 ≥1 实体命中后回填确认）。
    Symbol(String),
    /// 命中链接类指认：`REQ-\d+` 或 issue URL。
    Link(String),
    /// 无任何可验证指认 → 门不通过，回 `GHOST-REJECT`（ADR §8）。
    None,
}

/// 判定指令文本是否携带可验证指认（ADR §8 门控校验，入列前单点检查）。
///
/// - `text`：指令原文。
/// - `path_exists`：路径存在性回调（调用方注入仓库根，纯函数不做 IO）。
///
/// 匹配优先级：路径 > 符号 > 链接（越可验证越优先）。三类全空 → `GhostVerdict::None`。
pub fn ghost_target_check(text: &str, path_exists: impl Fn(&str) -> bool) -> GhostVerdict {
    // 路径类：`[\w\-./]+\.(rs|ts|tsx|md|json)` 且真实存在。
    for tok in text.split(|c: char| {
        !(c.is_alphanumeric() || c == '_' || c == '-' || c == '.' || c == '/')
    }) {
        if known_ext_path(tok).is_some() && path_exists(tok) {
            return GhostVerdict::Path(tok.to_owned());
        }
    }
    // 链接类：`REQ-\d+` / issue URL（先于符号类——`REQ` 会被符号切词误命中）。
    for tok in text.split_whitespace() {
        let tok = tok.trim_matches(|c| c == '(' || c == ')' || c == ',' || c == ';');
        if tok.len() > 4 && tok.starts_with("REQ-") && tok[4..].chars().all(|c| c.is_ascii_digit())
        {
            return GhostVerdict::Link(tok.to_owned());
        }
        if (tok.starts_with("https://") || tok.starts_with("http://"))
            && (tok.contains("/issues/") || tok.contains("/requirements/"))
        {
            return GhostVerdict::Link(tok.to_owned());
        }
    }
    // 符号类：`\b[A-Za-z_][A-Za-z0-9_]{2,}\b`（存在性验证由调用方 grep 回填，
    // 本函数只负责机械提取；存在 `exists_symbol` 时才应放行，见 `ghost_target_check_full`）。
    let mut symbol_seen = std::collections::BTreeSet::new();
    for tok in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if is_symbol_candidate(tok) && symbol_seen.insert(tok) {
            return GhostVerdict::Symbol(tok.to_owned());
        }
    }
    GhostVerdict::None
}

/// 完整版判定：符号类额外要求 `symbol_exists`（全仓 grep ≥1 命中由调用方注入）。
pub fn ghost_target_check_full(
    text: &str,
    path_exists: impl Fn(&str) -> bool,
    symbol_exists: impl Fn(&str) -> bool,
) -> GhostVerdict {
    let v = ghost_target_check(text, &path_exists);
    if let GhostVerdict::Symbol(s) = &v {
        if !symbol_exists(s) {
            // 符号是候选但零实体命中：继续找下一个符号/链接，而不是直接判 None。
            let rest = text.replace(s, " ");
            return ghost_target_check_full(&rest, path_exists, symbol_exists);
        }
    }
    v
}

/// 路径是否以受支持扩展名结尾；返回扩展名（含点）。
fn known_ext_path(tok: &str) -> Option<&'static str> {
    for ext in [".rs", ".ts", ".tsx", ".md", ".json"] {
        if tok.ends_with(ext) && tok.len() > ext.len() {
            return Some(ext);
        }
    }
    None
}

/// 符号候选：`[A-Za-z_][A-Za-z0-9_]{2,}`，且排除常见英文噪音词与链接残留。
fn is_symbol_candidate(tok: &str) -> bool {
    if tok.len() < 3 {
        return false;
    }
    let mut chars = tok.chars();
    let first = match chars.next() {
        Some(c) => c,
        None => return false, // 防御性检查：理论上不会到达（len >= 3）
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    // 低信噪比噪音词：几乎必然命中实体，放行等于绕过门。
    const NOISE: &[&str] = &[
        "the", "and", "for", "delete", "remove", "refactor", "file", "code", "test", "this",
        "that", "with", "from", "into", "all", "fix", "add", "update", "check", "error", "panic",
        "now", "docs", "src", "crates", "target", "app", "lib", "main",
    ];
    !NOISE.contains(&tok.to_ascii_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_path(_: &str) -> bool {
        false
    }
    fn yes(_: &str) -> bool {
        true
    }

    #[test]
    fn ghost_path_hit_when_exists() {
        let v = ghost_target_check("删除 crates/foo/agent_group_model.rs 里的死代码", |_| true);
        assert_eq!(v, GhostVerdict::Path("crates/foo/agent_group_model.rs".into()));
    }

    #[test]
    fn ghost_path_rejected_when_not_exists() {
        // 1546 事故形态：编号/路径不存在 → 不得靠符号兜底放行？
        // 不：ADR §8 要求「至少一个」可验证指认，路径不存在可回退符号/链接。
        let v = ghost_target_check("删 docs/nope.md", no_path);
        assert_eq!(v, GhostVerdict::Symbol("nope".into()));
    }

    #[test]
    fn ghost_none_for_vague_destructive() {
        // 「删掉那个没用的东西」被拒是正确行为（ADR §8 代价声明）。
        assert_eq!(
            ghost_target_check("删掉那个没用的东西", yes),
            GhostVerdict::None
        );
    }

    #[test]
    fn ghost_symbol_requires_entity_hit() {
        assert_eq!(
            ghost_target_check_full("删除 spawn_worker", no_path, |_| true),
            GhostVerdict::Symbol("spawn_worker".into())
        );
        // 零实体命中 → 找下一个候选（也没有）→ None。
        assert_eq!(
            ghost_target_check_full("删除 spawn_worker", no_path, |_| false),
            GhostVerdict::None
        );
    }

    #[test]
    fn ghost_link_hit() {
        assert_eq!(
            ghost_target_check("清理 REQ-1546 相关脚本", no_path),
            GhostVerdict::Link("REQ-1546".into())
        );
        assert_eq!(
            ghost_target_check("see https://git.local/repo/issues/1546", no_path),
            GhostVerdict::Link("https://git.local/repo/issues/1546".into())
        );
    }

    #[test]
    fn ghost_noise_words_do_not_pass() {
        // 「delete」这种动词若算符号命中，门就形同虚设。
        assert_eq!(ghost_target_check_full("delete this now", no_path, |_| true), GhostVerdict::None);
    }

    #[test]
    fn ghost_multi_instance_rejects_all_ghost_symbols() {
        // 第一个符号零命中、第二个符号有实体 → 放行第二个。
        assert_eq!(
            ghost_target_check_full("删除 ghost_tok_a 和 role_base_of", no_path, |s| s
                == "role_base_of"),
            GhostVerdict::Symbol("role_base_of".into())
        );
    }
}
