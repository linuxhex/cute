//! OpenBot group management view for the workspace.

use cuteui::elements::{
    ChildView, Container, CrossAxisAlignment, Element, Empty, Flex, MainAxisAlignment,
    MainAxisSize, ParentElement, Shrinkable, Text,
};
use cuteui::{AppContext, View, ViewContext, ViewHandle};
use pathfinder_geometry::vector::vec2f;

use crate::appearance::Appearance;
use crate::ui_components::icons::Icon;
use crate::workspace::Workspace;

/// Events from the OpenBot group management view
#[derive(Clone, Debug)]
pub enum OpenBotGroupEvent {
    /// Toggle bot enabled/disabled
    ToggleEnabled,
    /// Open bot settings
    OpenSettings,
    /// Show bot status
    ShowStatus,
}

/// View for managing OpenBot in group chats
pub struct OpenBotGroupView {
    workspace: ViewHandle<Workspace>,
}

impl OpenBotGroupView {
    pub fn new(workspace: ViewHandle<Workspace>) -> Self {
        Self { workspace }
    }
    
    /// Check if bot is currently enabled
    fn is_bot_enabled(&self, app: &AppContext) -> bool {
        std::env::var("TELEGRAM_BOT_TOKEN")
            .ok()
            .map(|t| !t.trim().is_empty())
            .unwrap_or(false)
    }
    
    /// Get bot status text
    fn get_status_text(&self, app: &AppContext) -> String {
        if self.is_bot_enabled(app) {
            "✅ Bot Enabled".to_string()
        } else {
            "❌ Bot Disabled".to_string()
        }
    }
}

impl View for OpenBotGroupView {
    fn ui_name() -> &'static str {
        "OpenBotGroupView"
    }
    
    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        
        let is_enabled = self.is_bot_enabled(app);
        let status_text = self.get_status_text(app);
        
        // Main container
        let content = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_spacing(12.0)
            .with_child(
                // Header
                Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_spacing(8.0)
                    .with_child(
                        Text::new("🤖 OpenBot Group Management")
                            .with_color(theme.foreground().into_solid())
                            .with_font_size(14.0)
                            .finish()
                    )
                    .finish()
            )
            .with_child(
                // Status indicator
                Container::new(
                    Flex::row()
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_spacing(6.0)
                        .with_child(
                            Text::new(&status_text)
                                .with_color(if is_enabled {
                                    theme.success_color().into_solid()
                                } else {
                                    theme.error_color().into_solid()
                                })
                                .with_font_size(12.0)
                                .finish()
                        )
                        .finish()
                )
                .with_padding_all(8.0)
                .with_background(
                    if is_enabled {
                        theme.success_color().with_alpha(0.1)
                    } else {
                        theme.error_color().with_alpha(0.1)
                    }
                )
                .finish()
            )
            .with_child(
                // Info text
                Text::new(
                    "Manage your OpenBot integration for group chats.\n\
                     Configure allowed groups, admin users, and agent routing."
                )
                .with_color(theme.sub_text_color(theme.background()).into_solid())
                .with_font_size(11.0)
                .finish()
            )
            .with_child(
                // Action buttons
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::Start)
                    .with_spacing(8.0)
                    .with_child(
                        Self::render_action_button(
                            appearance,
                            if is_enabled { "Disable" } else { "Enable" },
                            OpenBotGroupEvent::ToggleEnabled,
                        )
                    )
                    .with_child(
                        Self::render_action_button(
                            appearance,
                            "Settings",
                            OpenBotGroupEvent::OpenSettings,
                        )
                    )
                    .with_child(
                        Self::render_action_button(
                            appearance,
                            "Status",
                            OpenBotGroupEvent::ShowStatus,
                        )
                    )
                    .finish()
            )
            .finish();
        
        Container::new(content)
            .with_padding_all(16.0)
            .finish()
    }
}

impl OpenBotGroupView {
    fn render_action_button(
        appearance: &Appearance,
        label: &str,
        event: OpenBotGroupEvent,
    ) -> Box<dyn Element> {
        use crate::ui_components::buttons::Button;
        
        Button::new(label)
            .build()
            .on_click(move |ctx, _, _| {
                ctx.emit(event.clone());
            })
            .finish()
    }
}
