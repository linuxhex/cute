use serde::{Deserialize, Serialize};
use settings::Setting as _;
use cuteui::{AppContext, SingletonEntity};

use crate::auth::AuthStateProvider;
use crate::features::FeatureFlag;
use crate::settings::AISettings;
use crate::ui_components::icons::Icon;
use crate::workspace::tab_settings::TabSettings;

/// A configurable item in the vertical tabs header toolbar.
///
/// Each variant represents a panel toggle button that can be placed on either
/// the left or right side of the toolbar. The side determines which side of the
/// main content area the panel opens on.
#[derive(
    Clone,
    Debug,
    Eq,
    PartialEq,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
    settings_value::SettingsValue,
)]
#[schemars(rename_all = "snake_case")]
pub enum HeaderToolbarItemKind {
    TabsPanel,
    ToolsPanel,
    AgentManagement,
    CodeReview,
    AgentGroup,
    /// "N" 入口：工作台面板（待办 / 消息 / 对话），背后接 Obsidian MCP。
    AgentNote,
    NotificationsMailbox,
}

impl HeaderToolbarItemKind {
    pub fn display_label(&self) -> &'static str {
        match self {
            Self::TabsPanel => "Tabs Panel",
            Self::ToolsPanel => "Tools Panel",
            Self::AgentManagement => "Agent Management",
            Self::CodeReview => "Code Review",
            Self::AgentGroup => "Agent Team",
            Self::AgentNote => "工作台",
            Self::NotificationsMailbox => "Notifications",
        }
    }

    pub fn icon(&self) -> Icon {
        match self {
            Self::TabsPanel => Icon::Menu,
            Self::ToolsPanel => Icon::Tool2,
            Self::AgentManagement => Icon::Grid,
            Self::CodeReview => Icon::Diff,
            Self::AgentGroup => Icon::AgentMode,
            Self::AgentNote => Icon::Notebook,
            Self::NotificationsMailbox => Icon::Inbox,
        }
    }

    /// Whether this item is supported on the current platform/configuration
    /// (feature flags, compile-time features, AI enabled, auth state).
    /// Does not check user show/hide preferences — use `is_available` for that.
    pub fn is_supported(&self, app: &AppContext) -> bool {
        match self {
            Self::TabsPanel => {
                FeatureFlag::VerticalTabs.is_enabled()
                    && *TabSettings::as_ref(app).use_vertical_tabs
            }
            Self::ToolsPanel => true,
            Self::AgentManagement => {
                let is_web_anonymous_user = AuthStateProvider::as_ref(app)
                    .get()
                    .is_user_web_anonymous_user()
                    .unwrap_or_default();
                AISettings::as_ref(app).is_any_ai_enabled(app)
                    && FeatureFlag::AgentManagementView.is_enabled()
                    && !is_web_anonymous_user
            }
            Self::CodeReview => cfg!(feature = "local_fs"),
            Self::AgentGroup => {
                // Agent Group Chat 功能 - 只需要 AI 启用即可
                AISettings::as_ref(app).is_any_ai_enabled(app)
            }
            Self::AgentNote => {
                // 知识库对话入口，同样只需 AI 启用
                AISettings::as_ref(app).is_any_ai_enabled(app)
            }
            Self::NotificationsMailbox => FeatureFlag::HOANotifications.is_enabled(),
        }
    }

    /// Whether this item should be shown in the toolbar.
    /// Checks both `is_supported` and user show/hide preferences.
    pub fn is_available(&self, app: &AppContext) -> bool {
        if !self.is_supported(app) {
            return false;
        }
        match self {
            Self::CodeReview => *TabSettings::as_ref(app).show_code_review_button.value(),
            Self::NotificationsMailbox => *AISettings::as_ref(app).show_agent_notifications,
            _ => true,
        }
    }

    /// Whether this item opens a side panel (as opposed to replacing the content
    /// area or opening a popover).
    pub fn is_panel(&self) -> bool {
        matches!(self, Self::TabsPanel | Self::ToolsPanel | Self::CodeReview)
    }

    pub fn default_left() -> Vec<Self> {
        Self::DEFAULT_LEFT.to_vec()
    }

    pub fn default_right() -> Vec<Self> {
        Self::DEFAULT_RIGHT.to_vec()
    }

    /// Default layouts as static slices so [`super::tab_settings::HeaderToolbarChipSelection`]
    /// can hand them out without allocating — the toolbar is rebuilt every frame.
    pub(crate) const DEFAULT_LEFT: &'static [Self] =
        &[Self::TabsPanel, Self::ToolsPanel, Self::AgentManagement];
    pub(crate) const DEFAULT_RIGHT: &'static [Self] =
        &[Self::AgentGroup, Self::AgentNote, Self::CodeReview];

    /// All toolbar item variants (availability filtering is done at the call site).
    pub fn all_items() -> Vec<Self> {
        vec![
            Self::TabsPanel,
            Self::ToolsPanel,
            Self::AgentManagement,
            Self::AgentGroup,
            Self::AgentNote,
            Self::CodeReview,
            Self::NotificationsMailbox,
        ]
    }
}
