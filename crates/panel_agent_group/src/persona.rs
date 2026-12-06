//! persona 注入的**拼装语义**（与 harness 无关的那一半）。
//!
//! 分成两半放是有理由的：`Harness` 是 app/cli 侧概念，本 crate 不该依赖它；
//! 而「正文怎么拼、走哪条通道、提示怎么说」是契约级不变量，放这里才能被
//! `caps_check` 真构造、真断言——否则这部分语义就只能靠推演交差。
//!
//! 通道判定表（哪个 harness 走哪条）留在 app 侧 `ai/agent_group/persona.rs`，
//! 那张表同样只有一份。

use crate::contract::Role;

/// 人设进模型的通道。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PersonaChannel {
    /// 真 system prompt 通道（claude 的 `--append-system-prompt-file` 走这条）。
    SystemPrompt,
    /// 只能拼在任务正文前面。**必须在提示里说明**，不冒充 system prompt。
    Preamble,
    /// 这条执行路径不经过可注入的启动参数——调用方应当报错而不是静默继续。
    Unsupported,
}

/// 一次运行确定要注入的角色正文。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Persona {
    pub role_name: String,
    pub body: String,
    pub channel: PersonaChannel,
}

impl Persona {
    /// 本地子 pane 的诚实边界提示：这条启动路径没有 system prompt 槽，
    /// 不能把「表说 SystemPrompt」谎报成「人设真的进了模型」。
    /// 单数函数名刻意与运行时通道无关，文案不冒充已注入。
    pub fn local_child_limitation() -> String {
        "这条本地子会话启动路径暂不注入人设正文；要用角色请用主会话 `--role <角色名>`。".to_string()
    }

    /// 由角色与通道拼一条注入。`description` 为空时不写「能力定位：」那一行，
    /// 免得给用户看一行空值。
    pub fn from_role(role: &Role, channel: PersonaChannel) -> Self {
        Self {
            role_name: role.name.clone(),
            body: persona_body(role),
            channel,
        }
    }

    /// 给用户看的注入说明。会话已开始后再改角色不影响这一条，所以说明里就写清，
    /// 不让用户以为改一下当前对话就换人。
    pub fn notice(&self) -> String {
        match self.channel {
            PersonaChannel::SystemPrompt => format!(
                "已按角色「{}」注入人设正文（system prompt）；改角色只影响之后开的会话。",
                self.role_name
            ),
            PersonaChannel::Preamble => format!(
                "角色「{}」以正文前置方式注入：该 harness 的启动参数不收 system prompt。改角色只影响之后开的会话。",
                self.role_name
            ),
            PersonaChannel::Unsupported => format!(
                "角色「{}」无法注入：这条执行路径不经过可注入的启动参数。",
                self.role_name
            ),
        }
    }
}

/// 子代理的启动种类——只回答一个问题：**这条路径能不能把人设带进模型**。
///
/// 为什么要单独建模而不是在 UI 里写 `if harness_type.is_none()`：这条规则决定
/// 「显式指定的角色该报错还是该跳过」和「继承的角色该不该登记绑定」，散在 UI 注释里
/// 就没人能验证它（本仓的硬约束是不写单测，可执行证据只有构造校验）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildLaunchKind {
    /// 第三方 CLI harness 子面板：有可注入的启动参数（system prompt 或正文前置）。
    ThirdPartyHarness,
    /// Oz 内嵌子代理：没有可注入的启动参数。
    OzEmbedded,
    /// 远端子代理：连本地启动参数都不经过。
    Remote,
}

impl ChildLaunchKind {
    /// 这条路径能不能承载人设。注意与 [`PersonaChannel`] 不同层：
    /// 通道说的是「用哪种方式注入」，这里说的是「有没有注入这件事」。
    pub fn supports_persona_injection(self) -> bool {
        matches!(self, Self::ThirdPartyHarness)
    }
}

/// 一次子代理启动的角色裁决。三个槽**互斥且至多一个非空**，调用方按槽行事：
/// - `inject`：拿这个名字去解析并注入。
/// - `rejected`：用户**显式**要的角色这条路径给不了 → 必须报错，不静默降级。
/// - `skipped`：**继承**来的角色这条路径给不了 → 跳过且不登记绑定，但**不报错**。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildRoleDecision {
    pub inject: Option<String>,
    pub rejected: Option<String>,
    pub skipped: Option<String>,
}

/// 子代理角色继承的唯一规则。
///
/// 为什么 `rejected` 与 `skipped` 必须分开（这是本函数存在的全部理由）：
/// - 显式指定 = 用户/模型真的点了名，给不了就该响亮失败——静默降级等于让用户以为人设生效了。
/// - 继承 = 上一级面板的角色自动往下传，没人对**这个孩子**提过要求。此时若也报错，
///   一个带角色的主会话会**丧失 spawn Oz 子代理的能力**（每个 Oz 孙辈都硬失败），
///   那是把「路径能力差异」升级成「启动故障」，是相对今天的严格倒退。
///
/// 同理，`skipped` 时**不登记绑定**：否则表里会出现「声称绑定了角色、而该会话的模型
/// 根本没见过它」，再往下孙辈就把这张没验证过的脸真注进 system prompt——身份洗白。
pub fn decide_child_role(
    kind: ChildLaunchKind,
    requested: Option<String>,
    inherited: Option<String>,
) -> ChildRoleDecision {
    let mut decision = ChildRoleDecision {
        inject: None,
        rejected: None,
        skipped: None,
    };
    if let Some(name) = requested {
        // 显式指定的优先级最高，且**绝不**因为路径不支持就退化成继承。
        if kind.supports_persona_injection() {
            decision.inject = Some(name);
        } else {
            decision.rejected = Some(name);
        }
        return decision;
    }
    match inherited {
        None => decision,
        Some(name) if kind.supports_persona_injection() => {
            decision.inject = Some(name);
            decision
        }
        Some(name) => {
            decision.skipped = Some(name);
            decision
        }
    }
}

/// agent 名字的归一化：trim + 小写。**寻址的唯一归一化口径**，U4 的名字回退与
/// `RunAgents` 的同名去重都走这里；两侧不一致就会出现「这边认为同名、那边找不到」。
pub fn normalize_agent_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_ascii_lowercase())
}

/// 把一串 `send_message_to_agent` 地址解析成可供投递的目标 token。
///
/// **规则（顺序不可换）**：
/// 1. 地址本身就是 token（`resolve_direct` 命中）→ 直接用。主货币，模型被告知优先用它。
/// 2. 否则按归一化名字查本会话 `RunAgents` 拉起过的孩子名册（`roster`）：
///    - 名字去重**先到先得**（名册按交换顺序给出，重复名字取第一个）；
///    - 同名条目再多也只解析出一个目标，绝不扇出到多个会话。
/// 3. 两者都不命中 → 返回该地址，由调用方报可见错误。
///
/// 为什么放在 crate 里而不是 UI：本仓不写单测，规则留在 `send_message` 的循环里就
/// 没有任何可执行证据；抽成纯函数后 `caps_check` 可以把「token 优先 / 名字回退 /
/// 先到先得 / 未命中」全跑到。
///
/// 纯函数不碰 IO：两个查询以闭包传入，调用方（`orchestration_events.rs`）负责把
/// `BlocklistAIHistoryModel` 的查表包进去。
pub fn resolve_agent_addresses<T, F, R>(
    addresses: &[String],
    roster: &[(String, String)],
    mut resolve_direct: F,
    mut resolve_token: R,
) -> Vec<Result<T, String>>
where
    F: FnMut(&str) -> Option<T>,
    R: FnMut(&str) -> Option<T>,
{
    let mut by_name: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for (name, token) in roster {
        if let Some(normalized) = normalize_agent_name(name) {
            // entry API 保证先到先得：同名后来者不改第一个解析结果。
            by_name.entry(normalized).or_insert_with(|| token.clone());
        }
    }
    addresses
        .iter()
        .map(|address| {
            if let Some(token) = resolve_direct(address) {
                return Ok(token);
            }
            // 名字回退只在直查失败后发生；「名字恰好撞上别人的 token」不会误伤，
            // 因为那种情况第一步就已经命中了。
            let token = normalize_agent_name(address)
                .and_then(|name| by_name.get(&name).cloned())
                .and_then(|token| resolve_token(&token));
            token.ok_or_else(|| address.clone())
        })
        .collect()
}

/// 注入正文的形状：`description` 给人看（列表/选单），`persona` 才是给模型的行为权威。
/// 把两者混起来会让选单变成读论文，也会让模型读到的其实是给人看的那句。
pub fn persona_body(role: &Role) -> String {
    if role.description.trim().is_empty() {
        format!("[Panel 角色 · {}]\n{}", role.name, role.persona)
    } else {
        format!(
            "[Panel 角色 · {}] 能力定位：{}\n{}",
            role.name, role.description, role.persona
        )
    }
}

/// 把注入落到 `(prompt, system_prompt)` 这一对上。两条起会话的路径共用这一处。
///
/// 走 `SystemPrompt` 时**任务正文一字不动**（人设走独立通道）；走 `Preamble` 时
/// 人设在最前、空一行接任务正文——顺序也是契约，反了模型会把人设当成任务描述。
pub fn apply(persona: Option<&Persona>, prompt: &str) -> (String, Option<String>) {
    match persona {
        None => (prompt.to_owned(), None),
        Some(spec) if spec.channel == PersonaChannel::SystemPrompt => {
            (prompt.to_owned(), Some(spec.body.clone()))
        }
        Some(spec) => (format!("{}\n\n{prompt}", spec.body), None),
    }
}
