//! Shared display metadata for [`Harness`] variants.
//!
//! Any UI surface that shows a harness to the user — the harness selector
//! dropdown, the conversation details sidebar, etc. — should source its label,
//! icon, and brand color from here so the two surfaces cannot drift.

use panel_cli::agent::Harness;
use panel_core::ui::theme::color::internal_colors;
use panel_core::ui::theme::{PanelTheme, Fill as PanelThemeFill};
use pathfinder_color::ColorU;

use crate::ai::agent::conversation::AIAgentHarness;
use crate::ai::blocklist::CLAUDE_ORANGE;
use crate::terminal::cli_agent::{CURSOR_COLOR, OPENAI_COLOR, OPENCODE_COLOR};
use crate::ui_components::icons::Icon;

/// User-visible display name for a [`Harness`].
pub fn display_name(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "Claude Code",
        Harness::Qoder => "Qoder",
        Harness::Codex => "Codex",
        Harness::Cursor => "Cursor",
        Harness::Unknown => "Unknown",
        Harness::OpenBot => "OpenBot",
    }
}

/// Leading icon for a [`Harness`].
pub fn icon_for(harness: Harness) -> Icon {
    match harness {
        Harness::Claude => Icon::ClaudeLogo,
        Harness::Qoder => Icon::OpenCodeLogo,
        Harness::Codex => Icon::OpenAILogo,
        Harness::Cursor => Icon::CursorLogo,
        Harness::Unknown => Icon::HelpCircle,
        Harness::OpenBot => Icon::ClaudeLogo, // OpenBot 复用 Claude 图标
    }
}

/// Brand tint for a [`Harness`]'s icon. `None` means "use the surface's
/// default foreground color".
pub fn brand_color(harness: Harness) -> Option<ColorU> {
    match harness {
        Harness::Claude => Some(CLAUDE_ORANGE),
        Harness::Qoder => None,
        Harness::Codex => Some(OPENAI_COLOR),
        Harness::Cursor => None,
        Harness::Unknown => None,
        Harness::OpenBot => Some(CLAUDE_ORANGE), // OpenBot 使用 Claude 品牌色
    }
}

/// Circle background fill for a [`Harness`] icon rendered in a branded circle.
/// Matches the treatment used in the vertical-tabs sidebar.
pub fn circle_background(harness: Harness, theme: &PanelTheme) -> PanelThemeFill {
    match harness {
        Harness::Claude => PanelThemeFill::Solid(CLAUDE_ORANGE),
        Harness::Codex => PanelThemeFill::Solid(OPENAI_COLOR),
        Harness::Qoder => PanelThemeFill::Solid(OPENCODE_COLOR),
        Harness::Cursor => PanelThemeFill::Solid(CURSOR_COLOR),
        Harness::Unknown => internal_colors::fg_overlay_2(theme),
        Harness::OpenBot => PanelThemeFill::Solid(CLAUDE_ORANGE), // OpenBot 使用 Claude 品牌色
    }
}

/// Icon fill color when rendered on the branded circle background.
pub fn icon_fill_on_circle(harness: Harness, theme: &PanelTheme) -> PanelThemeFill {
    match harness {
        Harness::Claude | Harness::Codex | Harness::Qoder | Harness::Cursor | Harness::OpenBot => {
            PanelThemeFill::Solid(ColorU::white())
        }
        Harness::Unknown => theme.main_text_color(internal_colors::fg_overlay_2(theme)),
    }
}

/// Map [`AIAgentHarness`] (from `ServerAIConversationMetadata`) to the
/// canonical [`Harness`].
impl From<AIAgentHarness> for Harness {
    fn from(harness: AIAgentHarness) -> Self {
        match harness {
            AIAgentHarness::ClaudeCode => Harness::Claude,
            AIAgentHarness::Codex => Harness::Codex,
            AIAgentHarness::Unknown => Harness::Unknown,
        }
    }
}

impl PartialEq<Harness> for AIAgentHarness {
    fn eq(&self, other: &Harness) -> bool {
        Harness::from(*self) == *other
    }
}
