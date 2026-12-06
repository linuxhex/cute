//! persona 注入的 **harness 映射表**（与拼装语义分离；拼装语义在
//! `panel_agent_group::persona`，那边可以被构造校验真跑到）。
//!
//! 为什么要单点：cute 有两条起会话的路径（`agent_sdk::driver::prepare_harness` 与
//! `pane_group::pane::local_harness_launch`），各家 harness 的参数通道又各不相同——
//! claude 有真的 `--append-system-prompt-file`，codex 只能写机器级文件，qoder/cursor
//! 直接把 `system_prompt` 参数丢掉。规则散在两处必然漂移，漂移的后果是
//! 「用户在 UI 上看到角色已生效，实际根本没进模型」。
//!
//! 三条硬约束：
//! - **codex 不写 `~/.codex/AGENTS.override.md`**。那是机器级文件，`codex.rs:552-554`
//!   自己的注释就承认「只因当前只服务云端 agent 才这么做」。为一个人设盖掉用户已有文件
//!   是不可逆副作用，宁可降级为正文前置并说明。
//! - **降级必须可见**。走正文前置时提示里写清注入方式（见 `Persona::notice`），不冒充 system prompt。
//! - **完全不可注入时报错退出**，不静默丢掉 `--role`。

use panel_agent_group::persona::{Persona, PersonaChannel};
use panel_cli::agent::Harness;

use super::{lookup_role, RoleLookup};

pub(crate) use panel_agent_group::persona::apply;

/// harness → 注入通道。**这张表是全仓唯一的一份。**
pub(crate) fn channel_for(harness: Harness) -> PersonaChannel {
    match harness {
        // openbot 复用 ClaudeHarness 分发（`driver/harness/mod.rs:246-247`），通道一致。
        Harness::Claude | Harness::OpenBot => PersonaChannel::SystemPrompt,
        Harness::Codex | Harness::Qoder | Harness::Cursor => PersonaChannel::Preamble,
        Harness::Unknown => PersonaChannel::Unsupported,
    }
}

/// 角色档里设了模型名、但这条 harness 没有可用的模型通道时的可见提示。
///
/// 为什么要单点：U21 补了 model 表单入口后，「填了却没生效」成了新的静默风险。
/// claude/openbot 走 `ANTHROPIC_MODEL`（harness_model_env_vars），qoder/codex/
/// cursor 连这条 env 都不消费——与其让用户以为模型已切换，不如把差异摆出来。
pub(crate) fn model_notice(role_name: &str, model: &str, harness: Harness) -> String {
    format!(
        "角色「{role_name}」指定了模型「{model}」，但 harness {harness:?} 的启动路径不消费角色模型，本次运行沿用现有模型设置。"
    )
}

/// harness → 角色模型通道是否可用。**与 `channel_for` 同表纪律：全仓唯一一份。**
/// claude/openbot 走 `ANTHROPIC_MODEL`（driver/harness/mod.rs:409），其余不消费。
fn channel_for_model(harness: Harness) -> bool {
    matches!(harness, Harness::Claude | Harness::OpenBot)
}

/// 把 `--role` 解析成一条 [`Persona`]。
///
/// 失败一律 `Err` 且原因可直接展示：**没这个角色**和**角色目录里有坏档**是两件事，
/// 后者绝不能被当成「没指定角色」继续跑。
pub(crate) fn resolve(role: Option<&str>, harness: Harness) -> anyhow::Result<Option<Persona>> {
    let Some(name) = role else {
        return Ok(None);
    };
    match lookup_role(name) {
        RoleLookup::Found(found) => {
            let channel = channel_for(harness);
            if channel == PersonaChannel::Unsupported {
                anyhow::bail!(
                    "角色「{name}」无法注入到 harness {harness:?}：这条路径不经过可注入的启动参数。改用 claude/openbot（真 system prompt）或 codex/qoder/cursor（正文前置），或去掉 --role。"
                );
            }
            // 角色模型名：claude/openbot 有 ANTHROPIC_MODEL 通道（driver/harness/mod.rs
            // harness_model_env_vars），此处只作可见提示，实际生效在 SDK 侧；
            // 其余 harness 不消费角色模型，必须明说而不是静默忽略（R-3）。
            if let Some(model) = found.model.as_deref().filter(|m| !m.is_empty()) {
                if channel_for_model(harness) {
                    log::info!(
                        "角色「{name}」指定模型「{model}」：将随 ANTHROPIC_MODEL 生效（harness {harness:?}）。"
                    );
                } else {
                    log::warn!("{}", model_notice(name, model, harness));
                }
            }
            Ok(Some(Persona::from_role(&found, channel)))
        }
        RoleLookup::NotFound { available } => {
            if available.is_empty() {
                anyhow::bail!(
                    "找不到角色「{name}」，而且角色目录里一个角色都没有：{} 下放一个 `<slug>--<id>.md`（frontmatter 写 name，正文写人设）再来。",
                    super::roles_dir().display()
                );
            }
            anyhow::bail!(
                "找不到角色「{name}」。现有：{}。名字要逐字相同（含空格与标点）。",
                available.join(" / ")
            )
        }
        RoleLookup::Broken { reasons } => anyhow::bail!(
            "角色目录里有文件没通过校验，先修好再用 --role：\n{}",
            reasons.join("\n")
        ),
    }
}
