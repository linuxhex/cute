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

/// 注入正文的形状：`description` 给人看（列表/选单），`persona` 才是给模型的行为权威。
/// 把两者混起来会让选单变成读论文，也会让模型读到的其实是给人看的那句。
pub fn persona_body(role: &Role) -> String {
    if role.description.trim().is_empty() {
        format!("[Cute 角色 · {}]\n{}", role.name, role.persona)
    } else {
        format!(
            "[Cute 角色 · {}] 能力定位：{}\n{}",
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
