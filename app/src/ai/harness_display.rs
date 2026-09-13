//! Shared display metadata for [`Harness`] variants.
//!
//! Any UI surface that shows a harness to the user — the harness selector
//! dropdown, the conversation details sidebar, etc. — should source its label,
//! icon, and brand color from here so the two surfaces cannot drift.

use pathfinder_color::ColorU;
use cute_cli::agent::Harness;
use cute_core::ui::theme::color::internal_colors;
use cute_core::ui::theme::{Fill as CuteThemeFill, CuteTheme};

use crate::ai::agent::conversation::AIAgentHarness;
use crate::ai::blocklist::CLAUDE_ORANGE;
use crate::terminal::cli_agent::{OPENAI_COLOR, OPENCODE_COLOR, CURSOR_COLOR};
use crate::ui_components::icons::Icon;

/// User-visible display name for a [`Harness`].
pub fn display_name(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "Claude Code",
        Harness::Qoder => "Qoder",
        Harness::Codex => "Codex",
        Harness::Cursor => "Cursor",
        Harness::Unknown => "Unknown",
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
    }
}

/// Circle background fill for a [`Harness`] icon rendered in a branded circle.
/// Matches the treatment used in the vertical-tabs sidebar.
pub fn circle_background(harness: Harness, theme: &CuteTheme) -> CuteThemeFill {
    match harness {
        Harness::Claude => CuteThemeFill::Solid(CLAUDE_ORANGE),
        Harness::Codex => CuteThemeFill::Solid(OPENAI_COLOR),
        Harness::Qoder => CuteThemeFill::Solid(OPENCODE_COLOR),
        Harness::Cursor => CuteThemeFill::Solid(CURSOR_COLOR),
        Harness::Unknown => internal_colors::fg_overlay_2(theme),
    }
}

/// Icon fill color when rendered on the branded circle background.
pub fn icon_fill_on_circle(harness: Harness, theme: &CuteTheme) -> CuteThemeFill {
    match harness {
        Harness::Claude | Harness::Codex | Harness::Qoder | Harness::Cursor => {
            CuteThemeFill::Solid(ColorU::white())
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
