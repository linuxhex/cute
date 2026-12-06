use std::sync::Arc;

use panelui::elements::{
    ChildView, Container, CrossAxisAlignment, Expanded, Flex, MainAxisSize, ParentElement,
};
use panelui::prelude::Empty;
use panelui::{AppContext, Element, Entity, TypedActionView, View, ViewContext, ViewHandle};
use parking_lot::FairMutex;

use super::{AgentFooterButtonTheme, USE_AGENT_KEYSTROKE};
use crate::terminal::view::block_banner::PanelificationMode;
use crate::terminal::view::{TerminalModel, PADDING_LEFT};
use crate::ui_components::icons::Icon;
use crate::view_components::action_button::{
    ActionButton, ButtonSize, KeystrokeSource, TooltipAlignment,
};

/// Footer view rendered for detected subshell/SSH commands, offering both
/// "Panelify" and "Use agent" buttons in a horizontal row.
pub(super) struct PanelifyFooterView {
    terminal_model: Arc<FairMutex<TerminalModel>>,
    panelify_button: ViewHandle<ActionButton>,
    use_agent_button: ViewHandle<ActionButton>,
    dismiss_button: ViewHandle<ActionButton>,
    mode: Option<PanelificationMode>,
}

impl PanelifyFooterView {
    pub fn new(terminal_model: Arc<FairMutex<TerminalModel>>, ctx: &mut ViewContext<Self>) -> Self {
        let button_size = ButtonSize::XSmall;

        let panelify_button = ctx.add_typed_action_view(|_ctx| {
            ActionButton::new("Panelify subshell", AgentFooterButtonTheme::new(None))
                .with_icon(Icon::Panel)
                .with_size(button_size)
                .with_tooltip("Enable Panel shell integration in this session")
                .with_tooltip_alignment(TooltipAlignment::Left)
                .on_click(|ctx| {
                    ctx.dispatch_typed_action(PanelifyFooterViewAction::Panelify);
                })
        });

        let use_agent_button = ctx.add_typed_action_view(|ctx| {
            ActionButton::new("Use agent", AgentFooterButtonTheme::new(None))
                .with_icon(Icon::Oz)
                .with_keybinding(KeystrokeSource::Fixed(USE_AGENT_KEYSTROKE.clone()), ctx)
                .with_size(button_size)
                .with_tooltip("Ask the Panel agent to assist")
                .with_tooltip_alignment(TooltipAlignment::Left)
                .on_click(|ctx| {
                    ctx.dispatch_typed_action(PanelifyFooterViewAction::UseAgent);
                })
        });

        let dismiss_button = ctx.add_typed_action_view(|_ctx| {
            ActionButton::new("Dismiss", AgentFooterButtonTheme::new(None))
                .with_size(button_size)
                .on_click(|ctx| {
                    ctx.dispatch_typed_action(PanelifyFooterViewAction::Dismiss);
                })
        });

        Self {
            terminal_model,
            panelify_button,
            use_agent_button,
            dismiss_button,
            mode: None,
        }
    }

    /// Updates the panelify button label, keybinding, and stores the current panelification mode.
    pub fn set_mode(&mut self, mode: PanelificationMode, ctx: &mut ViewContext<Self>) {
        let (label, binding_name) = match mode {
            PanelificationMode::Ssh { .. } => {
                ("Panelify SSH session", "terminal:panelify_ssh_session")
            }
            PanelificationMode::Subshell { .. } => ("Panelify subshell", "terminal:panelify_subshell"),
        };
        self.panelify_button.update(ctx, |button, ctx| {
            button.set_label(label, ctx);
            button.set_keybinding(Some(KeystrokeSource::Binding(binding_name)), ctx);
        });
        self.mode = Some(mode);
        ctx.notify();
    }

    /// Returns the current panelification mode, if set.
    pub fn mode(&self) -> Option<&PanelificationMode> {
        self.mode.as_ref()
    }

    /// Clears the panelification mode.
    pub fn clear_mode(&mut self, ctx: &mut ViewContext<Self>) {
        self.mode = None;
        self.panelify_button.update(ctx, |button, ctx| {
            button.set_keybinding(None, ctx);
        });
        ctx.notify();
    }
}

#[derive(Debug, Clone)]
pub enum PanelifyFooterViewAction {
    Panelify,
    UseAgent,
    Dismiss,
}

pub enum PanelifyFooterViewEvent {
    Panelify { mode: PanelificationMode },
    UseAgent,
    Dismiss,
}

impl Entity for PanelifyFooterView {
    type Event = PanelifyFooterViewEvent;
}

impl View for PanelifyFooterView {
    fn ui_name() -> &'static str {
        "PanelifyFooterView"
    }

    fn render(&self, _app: &AppContext) -> Box<dyn Element> {
        let terminal_model = self.terminal_model.lock();

        let button_row = Flex::row()
            .with_spacing(4.)
            .with_main_axis_size(MainAxisSize::Max)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(ChildView::new(&self.panelify_button).finish())
            .with_child(ChildView::new(&self.use_agent_button).finish())
            .with_child(Expanded::new(1., Empty::new().finish()).finish())
            .with_child(ChildView::new(&self.dismiss_button).finish());

        let mut container = Container::new(button_row.finish())
            .with_horizontal_padding(*PADDING_LEFT)
            .with_vertical_padding(4.);

        if terminal_model.is_alt_screen_active() {
            if let Some(bg_color) = terminal_model.alt_screen().inferred_bg_color() {
                container = container.with_background(bg_color);
            }
        }

        container.finish()
    }
}

impl TypedActionView for PanelifyFooterView {
    type Action = PanelifyFooterViewAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            PanelifyFooterViewAction::Panelify => {
                if let Some(mode) = self.mode.clone() {
                    self.clear_mode(ctx);
                    ctx.emit(PanelifyFooterViewEvent::Panelify { mode });
                }
            }
            PanelifyFooterViewAction::UseAgent => {
                self.clear_mode(ctx);
                ctx.emit(PanelifyFooterViewEvent::UseAgent);
            }
            PanelifyFooterViewAction::Dismiss => {
                self.clear_mode(ctx);
                ctx.emit(PanelifyFooterViewEvent::Dismiss);
            }
        }
    }
}
