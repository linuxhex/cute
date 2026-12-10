use std::sync::mpsc;

use futures::future::LocalBoxFuture;

use super::delegate::{self, AppDelegate};
use super::event_loop::{self, AppEvent};
use super::windowing::WindowManager;
use crate::platform::app::TerminationResult;
use crate::platform::{self};
use crate::{AppContext, AssetProvider};

pub struct App {
    callbacks: platform::app::AppCallbacks,
    assets: Box<dyn AssetProvider>,
    fonts: Box<dyn platform::FontDB>,
}

impl App {
    pub(in crate::platform) fn new(
        callbacks: platform::app::AppCallbacks,
        assets: Box<dyn AssetProvider>,
        fonts: Box<dyn platform::FontDB>,
    ) -> Self {
        Self {
            callbacks,
            assets,
            fonts,
        }
    }

    pub(in crate::platform) fn run(
        self,
        init_fn: impl FnOnce(&mut AppContext, LocalBoxFuture<'static, crate::App>) + 'static,
    ) -> TerminationResult {
        let App {
            callbacks,
            assets,
            fonts,
        } = self;

        let (sender, receiver) = mpsc::channel::<AppEvent>();

        // Mark this thread as the main thread for DispatchDelegate checks.
        delegate::mark_current_thread_as_main();

        let platform_delegate = Box::new(AppDelegate::new(sender.clone()));
        let window_manager = Box::new(WindowManager::new(sender.clone()));
        let ui_app = crate::App::new(platform_delegate, window_manager, fonts, assets)
            .expect("should not fail to construct application");

        let mut callbacks =
            panelui_core::platform::app::AppCallbackDispatcher::new(callbacks, ui_app.clone());

        // Run the event loop until the app terminates.
        event_loop::run(ui_app, &mut callbacks, Box::new(init_fn), receiver, sender)
    }
}
