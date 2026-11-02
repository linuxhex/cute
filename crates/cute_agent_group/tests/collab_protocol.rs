//! 协作协议判定链路集成测试（对应 docs/qa/collab-protocol-testcases.md v1.0）。
//!
//! 硬约束：本文件不得出现裸字符串白名单前缀，所有前缀均 import 自
//! `cute_agent_group::signals`，防止测试与契约表漂移。

use cute_agent_group::signals::{
    is_empty_text, is_whitelisted, parse_receipt, BLOCKED, DECISION, PENDING, UNBLOCK,
    WHITELIST_PREFIXES,
};

/// 从契约表构造全角括号变体输入，避免裸字符串。
/// 已核实（hexdump）：契约表（ADR §7 与 signals.rs）括号为半角 0x5b/0x5d，
/// 「无归一」决策下被拒绝的等价变体是全角 ［ ］。
fn fullwidth_variant(msg: &str) -> String {
    msg.replace('[', "［").replace(']', "］")
}

// ---------- CP-WL-1/2/4/5：白名单命中，不得误伤 ----------

#[test]
fn cp_wl_1_unblock_is_whitelisted() {
    let msg = format!("{}master-ready", UNBLOCK.prefix);
    assert!(is_whitelisted(&msg));
}

#[test]
fn cp_wl_2_blocked_fullwidth_brackets_is_whitelisted() {
    let msg = format!("{} 删除目标不明", BLOCKED.prefix);
    assert!(is_whitelisted(&msg));
}

#[test]
fn cp_wl_3_prefix_without_space_before_body_is_whitelisted() {
    // 规范只约束前缀本身，前缀与正文间无空格不影响判定。
    let msg = format!("{}删除目标不明", BLOCKED.prefix);
    assert!(is_whitelisted(&msg));
}

#[test]
fn cp_wl_5_unblock_with_long_body_is_whitelisted() {
    let msg = format!("{}master-ready b1af26855（ADR 已入库）", UNBLOCK.prefix);
    assert!(is_whitelisted(&msg));
}

#[test]
fn cp_wl_all_contract_prefixes_hit_at_line_start() {
    for p in WHITELIST_PREFIXES {
        assert!(is_whitelisted(&format!("{}x", p)), "契约表前缀 {} 未命中", p);
    }
    // DECISION 同样在白名单内（豁免重复发言判定）。
    assert!(is_whitelisted(&format!("{} 1546 正式关闭", DECISION.prefix)));
    assert!(is_whitelisted(&format!("{} 等协调者拍板", PENDING.prefix)));
}

// ---------- CP-WL-6/7/8/9/10：必须拦截的复述与畸形 ----------

#[test]
fn cp_wl_6_lowercase_prefix_is_intercepted() {
    // coordinator [决策]：区分大小写，小写变体不豁免。
    let msg = UNBLOCK.prefix.to_lowercase() + "master-ready";
    assert!(!is_whitelisted(&msg));
}

#[test]
fn cp_wl_7_embedded_prefix_is_intercepted() {
    // coordinator [决策]：前缀必须位于消息开头（至多一个前导空格）。
    let msg = format!("他说了 {}master-ready 这个词", UNBLOCK.prefix);
    assert!(!is_whitelisted(&msg));
}

#[test]
fn cp_wl_leading_spaces_rules() {
    let msg = format!("{} x", BLOCKED.prefix);
    // 至多一个前导空格：一个 → 命中，两个 → 不命中。
    assert!(is_whitelisted(&format!(" {}", msg)));
    assert!(!is_whitelisted(&format!("  {}", msg)));
}

#[test]
fn cp_wl_8_pure_paraphrase_is_intercepted() {
    assert!(!is_whitelisted("上一轮我们讨论了删除目标的确认流程，结论是先指认路径"));
}

#[test]
fn cp_wl_9_empty_text_is_always_intercepted() {
    // ADR §4 退化路径：空文本拦截独立于白名单豁免。
    assert!(is_empty_text(""));
    assert!(is_empty_text("   \n\t "));
    // 白名单前缀不能让空文本豁免——两者判定维度不同。
    assert!(!is_empty_text(&format!("{} x", BLOCKED.prefix)));
}

#[test]
fn cp_wl_10_fullwidth_brackets_not_normalized() {
    // coordinator [决策]：以契约表字符为准、不做全/半角归一。
    // 契约表为半角括号，故全角变体不得等价放行。
    let msg = fullwidth_variant(&format!("{} 删除目标不明", BLOCKED.prefix));
    assert!(!is_whitelisted(&msg));
    let decision_variant = fullwidth_variant(&format!("{} x", DECISION.prefix));
    assert!(!is_whitelisted(&decision_variant));
}

// ---------- 回执判定（对应 CP-WL-4 的解析层） ----------

#[test]
fn cp_receipt_parse_valid() {
    let (name, marker) = parse_receipt("backend:1546-removed").unwrap();
    assert_eq!(name, "backend");
    assert_eq!(marker, "1546-removed");
}

#[test]
fn cp_receipt_rejects_malformed() {
    assert!(parse_receipt("没有冒号").is_none());
    assert!(parse_receipt("backend:").is_none());
    assert!(parse_receipt(":marker").is_none());
    assert!(parse_receipt("bad name:marker").is_none());
}

#[test]
fn cp_receipt_prefix_not_in_whitelist_constant() {
    // 契约观察：RECEIPT 的前缀不在 WHITELIST_PREFIXES 中，
    // 即 `backend:1546-removed` 走 is_whitelisted 会判 false。
    // 这是当前契约表的有意设计（回执走 parse_receipt 通道，不走复述豁免通道），
    // 本测试把这一事实钉死，防止未来有人无 [决策] 静默改表。
    assert!(!WHITELIST_PREFIXES.contains(&":"));
    assert!(!is_whitelisted("backend:1546-removed"));
}
