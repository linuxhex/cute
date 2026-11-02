//! 协作协议信号常量表（对应 ADR `docs/adr/20261102-agent-group-collab-protocol.md` §4 白名单规范）。
//!
//! 所有协议消息的格式、发起人、消费方以本模块为唯一事实来源；
//! 群消息判定（复述过滤、门推进、阻塞上报）一律引用这里的符号，禁止散落字符串字面量。

/// 一条协议信号的完整契约：格式 + 发起人 + 消费方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignalSpec {
    /// 消息前缀（字面格式，如 `UNBLOCK:`）。
    pub prefix: &'static str,
    /// 发起人角色。
    pub sender: &'static str,
    /// 消费方角色。
    pub consumer: &'static str,
    /// 语义说明。
    pub desc: &'static str,
}

/// 解除阻塞信号：`UNBLOCK:<门名>-ready`（如 `UNBLOCK:master-ready`）。
pub const UNBLOCK: SignalSpec = SignalSpec {
    prefix: "UNBLOCK:",
    sender: "上游负责人",
    consumer: "下游负责人",
    desc: "某门前置条件已满足，下游可开工；须附带可校验凭据（如 commit hash）",
};

/// 阻塞上报信号：`[阻塞] <卡点一句话>`。
pub const BLOCKED: SignalSpec = SignalSpec {
    prefix: "[阻塞]",
    sender: "任意成员",
    consumer: "coordinator",
    desc: "上报卡点请求拍板；发起人须说明已尝试的查证过程",
};

/// 待决上报信号：`[待决] <待拍板事项>`。
pub const PENDING: SignalSpec = SignalSpec {
    prefix: "[待决]",
    sender: "任意成员",
    consumer: "coordinator",
    desc: "存在需要协调者决策的悬而未决项",
};

/// 已拍板信号：`[决策] <结论>`，coordinator 专属，全员不得复议重开。
pub const DECISION: SignalSpec = SignalSpec {
    prefix: "[决策]",
    sender: "coordinator",
    consumer: "全员",
    desc: "已拍板事项即时冻结；该前缀同时豁免重复发言判定",
};

/// 完成回执信号：`<成员名>:<任务>-removed` 等任务回执格式。
pub const RECEIPT: SignalSpec = SignalSpec {
    prefix: ":",
    sender: "worker",
    consumer: "coordinator、qa",
    desc: "任务完成回执，格式为 `<成员名>:<交付物标记>`，须附带改动文件清单或验证输出",
};

/// 同角色扩编信号（ADR §11.5）：`SPAWN:<role-base>`（如 `SPAWN:qa`）。
/// 仅 coordinator 可发；消费方 = 运行时 / 全员可见的系统回执。
pub const SPAWN: SignalSpec = SignalSpec {
    prefix: "SPAWN:",
    sender: "coordinator",
    consumer: "运行时 / 全员可见系统回执",
    desc: "同角色扩编；仅协调者可发；成功后系统消息「已扩编 <instance>」",
};

/// 副本回收信号（ADR §11.5）：`DESPAWN:<instance>`（如 `DESPAWN:qa-2`）。
/// 仅 coordinator 可发；Working 或在途 dispatch 引用中拒绝。
pub const DESPAWN: SignalSpec = SignalSpec {
    prefix: "DESPAWN:",
    sender: "coordinator",
    consumer: "运行时 / 全员可见系统回执",
    desc: "回收副本；Working 或在途 dispatch 引用中拒绝；见 §11.5",
};

/// 所有信号前缀（用于 `parse_receipt` 排除：信号不是回执，两通道不得交叉污染）。
/// ADR §11.5 并发约束 3：`SPAWN:qa` 绝不能被 `split_once(':')` 误吞成回执 `(SPAWN, qa)`。
pub const SIGNAL_PREFIXES: &[&str] = &[UNBLOCK.prefix, SPAWN.prefix, DESPAWN.prefix];

/// 白名单前缀全集：命中任一前缀的消息不受「纯复述」判定拦截。
pub const WHITELIST_PREFIXES: &[&str] = &[
    UNBLOCK.prefix,
    BLOCKED.prefix,
    PENDING.prefix,
    DECISION.prefix,
    SPAWN.prefix,
    DESPAWN.prefix,
];

/// 判断消息是否命中白名单前缀（用于复述判定豁免）。
///
/// 仅匹配消息开头且至多允许一个前导空格（对应 ADR §7 规则 1），
/// 避免正文中间出现 `UNBLOCK:` 字样被误豁免。
pub fn is_whitelisted(message: &str) -> bool {
    let trimmed = message.strip_prefix(' ').unwrap_or(message);
    WHITELIST_PREFIXES.iter().any(|p| trimmed.starts_with(p))
}

/// 判断消息是否为空文本（复述过滤的兜底拦截对象）。
pub fn is_empty_text(message: &str) -> bool {
    message.trim().is_empty()
}

/// 解析完成回执 `<成员名>:<交付物标记>`，非回执格式返回 `None`。
///
/// 信号前缀（`UNBLOCK:` / `SPAWN:` / `DESPAWN:`）必须先排除（ADR §11.5 并发约束 3）：
/// 否则 `SPAWN:qa` 会被 `split_once(':')` 误解析成回执 `(SPAWN, qa)`，
/// 门控与回执通道交叉污染。信号走信号通道，回执走回执通道，不得互吞。
pub fn parse_receipt(message: &str) -> Option<(String, String)> {
    let trimmed = message.trim();
    // 先排除信号前缀：以任一信号前缀开头的消息不是回执。
    if SIGNAL_PREFIXES.iter().any(|p| trimmed.starts_with(p)) {
        return None;
    }
    let (name, marker) = trimmed.split_once(':')?;
    let name = name.trim();
    let marker = marker.trim();
    if name.is_empty() || marker.is_empty() || name.contains(' ') {
        return None;
    }
    Some((name.to_string(), marker.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitelist_prefixes_are_exempt_from_paraphrase_filter() {
        assert!(is_whitelisted("UNBLOCK:master-ready b1af26855"));
        assert!(is_whitelisted("[阻塞] 删除目标不明"));
        assert!(is_whitelisted("  [待决] 等协调者拍板") == false);
        // 至多允许一个前导空格（ADR §7 规则 1），多个前导空格不命中。
        assert!(is_whitelisted(" [阻塞] 单个前导空格"));
        assert!(is_whitelisted("[决策] 1546 正式关闭"));
    }

    #[test]
    fn mid_text_occurrence_is_not_whitelisted() {
        // 正文中间出现前缀字样不算协议信号，不得豁免复述过滤。
        assert!(!is_whitelisted("我记得之前有人发过 UNBLOCK:master-ready"));
        assert!(!is_whitelisted("普通讨论内容"));
    }

    #[test]
    fn empty_text_is_always_intercepted() {
        assert!(is_empty_text("   "));
        assert!(is_empty_text(""));
        assert!(!is_empty_text("[阻塞] x"));
    }

    #[test]
    fn receipt_parses_member_and_marker() {
        let (name, marker) = parse_receipt("backend:1546-removed").unwrap();
        assert_eq!(name, "backend");
        assert_eq!(marker, "1546-removed");
    }

    #[test]
    fn receipt_rejects_malformed() {
        assert!(parse_receipt("没有冒号").is_none());
        assert!(parse_receipt(":empty-name").is_none());
        assert!(parse_receipt("backend:").is_none());
        assert!(parse_receipt("bad name:marker").is_none());
    }

    #[test]
    fn spec_contract_fields_present() {
        // 契约完整性：每条信号必须写明发起人与消费方，禁止匿名信号入表。
        for spec in [UNBLOCK, BLOCKED, PENDING, DECISION, RECEIPT, SPAWN, DESPAWN] {
            assert!(!spec.prefix.is_empty());
            assert!(!spec.sender.is_empty());
            assert!(!spec.consumer.is_empty());
            assert!(!spec.desc.is_empty());
        }
    }

    #[test]
    fn spawn_despawn_are_whitelisted() {
        assert!(is_whitelisted("SPAWN:qa"));
        assert!(is_whitelisted("DESPAWN:qa-2"));
    }

    #[test]
    fn spawn_despawn_prefixes_are_halfwidth_ascii() {
        // ADR §7 规则 3 / §11.5：方括号与冒号前缀以半角为准（推翻早期「全角」口令）。
        // SPAWN: 的 ':' 是 0x3a，不是全角 `：`（0xff1a）；前缀不含方括号。
        assert_eq!(SPAWN.prefix.as_bytes()[5], b':');
        assert_eq!(DESPAWN.prefix.as_bytes()[7], b':');
        assert_eq!(SPAWN.prefix, "SPAWN:");
        assert_eq!(DESPAWN.prefix, "DESPAWN:");
        // 信号本身不应该是全角方括号前缀。
        assert!(!SPAWN.prefix.contains('【'));
        assert!(!DESPAWN.prefix.contains('【'));
    }

    #[test]
    fn parse_receipt_excludes_signal_prefixes() {
        // ADR §11.5 并发约束 3：信号绝不能被吞成回执。
        assert!(parse_receipt("SPAWN:qa").is_none());
        assert!(parse_receipt("DESPAWN:qa-2").is_none());
        assert!(parse_receipt("UNBLOCK:master-ready b1af26855").is_none());
        // 真回执仍正常解析。
        let (name, marker) = parse_receipt("backend:1546-removed").unwrap();
        assert_eq!(name, "backend");
        assert_eq!(marker, "1546-removed");
    }
}
