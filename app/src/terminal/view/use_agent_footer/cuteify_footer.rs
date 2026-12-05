use std::sync::Arc;

use cuteui::elements::{
    ChildView, Container, CrossAxisAlignment, Expanded, Flex, MainAxisSize, ParentElement,
};
use cuteui::prelude::Empty;
use cuteui::{AppContext, Element, Entity, TypedActionView, View, ViewContext, ViewHandle};
use parking_lot::FairMutex;

use super::{AgentFooterButtonTheme, USE_AGENT_KEYSTROKE};
use crate::terminal::view::block_banner::CuteificationMode;
use crate::terminal::view::{TerminalModel, PADDING_LEFT};
use crate::ui_components::icons::Icon;
use crate::view_components::action_button::{
    ActionButton, ButtonSize, KeystrokeSource, TooltipAlignment,
};

/// Footer view rendered for detected subshell/SSH commands, offering both
/// "Cuteify" and "Use agent" buttons in a horizontal row.
pub(super) struct CuteifyFooterView {
    terminal_model: Arc<FairMutex<TerminalModel>>,
    cuteify_button: ViewHandle<ActionButton>,
    use_agent_button: ViewHandle<ActionButton>,
    dismiss_button: ViewHandle<ActionButton>,
    mode: Option<CuteificationMode>,
}

impl CuteifyFooterView {
    pub fn new(terminal_model: Arc<FairMutex<TerminalModel>>, ctx: &mut ViewContext<Self>) -> Self {
        let button_size = ButtonSize::XSmall;

        let cuteify_button = ctx.add_typed_action_view(|_ctx| {
            ActionButton::new("Cuteify subshell", AgentFooterButtonTheme::new(None))
                .with_icon(Icon::Cute)
                .with_size(button_size)
                .with_tooltip("Enable Panel shell integration in this session")
                .with_tooltip_alignment(TooltipAlignment::Left)
                .on_click(|ctx| {
                    ctx.dispatch_typed_action(CuteifyFooterViewAction::Cuteify);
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
                    ctx.dispatch_typed_action(CuteifyFooterViewAction::UseAgent);
                })
        });

        let dismiss_button = ctx.add_typed_action_view(|_ctx| {
            ActionButton::new("Dismiss", AgentFooterButtonTheme::new(None))
                .with_size(button_size)
                .on_click(|ctx| {
                    ctx.dispatch_typed_action(CuteifyFooterViewAction::Dismiss);
                })
        });

        Self {
            terminal_model,
            cuteify_button,
            use_agent_button,
            dismiss_button,
            mode: None,
        }
    }

    /// Updates the cuteify button label, keybinding, and stores the current cuteification mode.
    pub fn set_mode(&mut self, mode: CuteificationMode, ctx: &mut ViewContext<Self>) {
        let (label, binding_name) = match mode {
            CuteificationMode::Ssh { .. } => {
                ("Cuteify SSH session", "terminal:cuteify_ssh_session")
            }
            CuteificationMode::Subshell { .. } => ("Cuteify subshell", "terminal:cuteify_subshell"),
        };
        self.cuteify_button.update(ctx, |button, ctx| {
            button.set_label(label, ctx);
            button.set_keybinding(Some(KeystrokeSource::Binding(binding_name)), ctx);
        });
        self.mode = Some(mode);
        ctx.notify();
    }

    /// Returns the current cuteification mode, if set.
    pub fn mode(&self) -> Option<&CuteificationMode> {
        self.mode.as_ref()
    }

    /// Clears the cuteification mode.
    pub fn clear_mode(&mut self, ctx: &mut ViewContext<Self>) {
        self.mode = None;
        self.cuteify_button.update(ctx, |button, ctx| {
            button.set_keybinding(None, ctx);
        });
        ctx.notify();
    }
}

#[derive(Debug, Clone)]
pub enum CuteifyFooterViewAction {
    Cuteify,
    UseAgent,
    Dismiss,
}

pub enum CuteifyFooterViewEvent {
    Cuteify { mode: CuteificationMode },
    UseAgent,
    Dismiss,
}

impl Entity for CuteifyFooterView {
    type Event = CuteifyFooterViewEvent;
}

impl View for CuteifyFooterView {
    fn ui_name() -> &'static str {
        "CuteifyFooterView"
    }

    fn render(&self, _app: &AppContext) -> Box<dyn Element> {
        let terminal_model = self.terminal_model.lock();

        let button_row = Flex::row()
            .with_spacing(4.)
            .with_main_axis_size(MainAxisSize::Max)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(ChildView::new(&self.cuteify_button).finish())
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

impl TypedActionView for CuteifyFooterView {
    type Action = CuteifyFooterViewAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            CuteifyFooterViewAction::Cuteify => {
                if let Some(mode) = self.mode.clone() {
                    self.clear_mode(ctx);
                    ctx.emit(CuteifyFooterViewEvent::Cuteify { mode });
                }
            }
            CuteifyFooterViewAction::UseAgent => {
                self.clear_mode(ctx);
                ctx.emit(CuteifyFooterViewEvent::UseAgent);
            }
            CuteifyFooterViewAction::Dismiss => {
                self.clear_mode(ctx);
                ctx.emit(CuteifyFooterViewEvent::Dismiss);
            }
        }
    }
}
