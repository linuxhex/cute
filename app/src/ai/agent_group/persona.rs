//! persona 注入的 **harness 映射表**（与拼装语义分离；拼装语义在
//! `cute_agent_group::persona`，那边可以被构造校验真跑到）。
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

use cute_agent_group::persona::{Persona, PersonaChannel};
use cute_cli::agent::Harness;

use super::{RoleLookup, lookup_role};

pub(crate) use cute_agent_group::persona::apply;

/// harness → 注入通道。**这张表是全仓唯一的一份。**
pub(crate) fn channel_for(harness: Harness) -> PersonaChannel {
    match harness {
        // openbot 复用 ClaudeHarness 分发（`driver/harness/mod.rs:246-247`），通道一致。
        Harness::Claude | Harness::OpenBot => PersonaChannel::SystemPrompt,
        Harness::Codex | Harness::Qoder | Harness::Cursor => PersonaChannel::Preamble,
        Harness::Unknown => PersonaChannel::Unsupported,
    }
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
