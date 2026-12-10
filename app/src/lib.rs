// Suppress warnings about rustdoc style.
#![allow(clippy::doc_lazy_continuation)]

mod adaptive_throttle;
mod ai;
mod alloc;
#[cfg(target_os = "macos")]
mod app_menus;
mod app_services;
mod app_state;
mod auth;
mod banner;
mod brand_migration;
#[cfg(feature = "openbot")]
pub mod bot;
mod chip_configurator;
mod code;
mod code_review;
mod coding_entrypoints;
mod coding_panel_enablement_state;
mod completer;
#[allow(dead_code)]
mod context_chips;
#[cfg(enable_crash_recovery)]
mod crash_recovery;
mod panel_managed_paths_watcher;
mod debug_dump;
mod default_terminal;
mod download_method;
#[cfg(windows)]
mod dynamic_libraries;
mod env_vars;
mod external_secrets;
#[cfg(target_family = "wasm")]
mod font_fallback;
mod global_resource_handles;
mod gpu_state;
mod input_classifier;
mod interval_timer;
mod linear;
mod local_storage_types;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod login_item;
mod menu;
mod modal;
mod network;
mod notification;
mod palette;
mod persistence;
mod platform;
mod prefix;
#[cfg(target_os = "macos")]
mod preview_config_migration;
mod profiling;
mod projects;
mod prompt;
mod quit_warning;
mod resource_limits;
mod safe_triangle;
mod search_bar;
mod server;
mod shell_indicator;
mod suggestions;
mod system;
mod tab;
mod throttle;
mod tracing;
mod ui_components;
mod undo_close;
mod uri;
mod user_config;
pub mod util;
mod view_components;
mod vim_registers;
mod window_settings;

// PLEASE DO NOT ADD MORE PUBLIC MODULES!
//
// Any modules which we make public outside of the `panel` crate lose dead code
// checking support, as the compiler cannot make any assumptions about whether
// or not the function/type is used by another crate that pulls in this one as
// a dependency.
pub mod ai_assistant;
pub mod appearance;
pub mod channel;
pub mod editor;
pub mod features;
pub mod input_suggestions;
pub mod keyboard;
pub mod launch_configs;
pub mod pane_group;
pub mod root_view;
pub mod search;
mod session_ids;
pub mod settings;
pub mod settings_view;
pub mod tab_configs;
pub mod terminal;
pub mod themes;
mod welcome_tips;
use ::ai::index::full_source_code_embedding::manager::{
    CodebaseIndexManager, CodebaseIndexManagerConfig,
};
use ::ai::index::full_source_code_embedding::SyncTask;
use ::ai::index::DEFAULT_SYNC_REQUESTS_PER_MIN;
use ::ai::project_context::model::ProjectContextModel;
pub use ai::agent::todos::AIAgentTodoList;
pub use ai::agent::{AIAgentActionResultType, FileEdit, TodoOperation};
use ai::agent_conversations_model::AgentConversationsModel;
use ai::agent_management::AgentNotificationsModel;
use ai::blocklist::{BlocklistAIHistoryModel, BlocklistAIPermissions};
use ai::execution_profiles::editor::ExecutionProfileEditorManager;
use ai::execution_profiles::profiles::AIExecutionProfilesModel;
use ai::persisted_workspace::PersistedWorkspace;
use auth::auth_manager::AuthManager;
use auth::auth_state::{AuthState, AuthStateProvider};
use code::editor_management::CodeManager;
use code::opened_files::OpenedFilesModel;
use code_review::GlobalCodeReviewModel;
use panel_cli::agent::AgentCommand;
use panel_cli::{CliCommand, GlobalOptions};
use quit_warning::UnsavedStateSummary;
#[cfg(feature = "local_fs")]
use repo_metadata::{
    repositories::DetectedRepositories, watcher::DirectoryWatcher, RepoMetadataModel,
};
use server::telemetry::context_provider::AppTelemetryContextProvider;
#[cfg(feature = "local_fs")]
use settings::import::model::ImportedConfigModel;
use settings_view::pane_manager::SettingsPaneManager;
use terminal::general_settings::GeneralSettings;
use terminal::keys_settings::KeysSettings;
#[cfg(all(not(target_family = "wasm"), feature = "local_tty"))]
use terminal::local_shell::LocalShellState;
pub use util::bindings::cmd_or_ctrl_shift;
#[cfg(feature = "local_fs")]
use watcher::HomeDirectoryWatcher;

use crate::ai::active_agent_views_model::ActiveAgentViewsModel;
use crate::ai::mcp::{FileBasedMCPManager, FileMCPWatcher};
use crate::uri::web_intent_parser::maybe_rewrite_web_url_to_intent;
pub mod workflows;

pub mod workspace;

use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Deref;
use std::sync::Arc;

use ::settings::{Setting, ToggleableSetting};
#[cfg(feature = "local_tty")]
use anyhow::Context;
use anyhow::{anyhow, Result};
use appearance::{Appearance, AppearanceManager};
use channel::ChannelState;
pub use panel_core::errors::{report_error, report_if_error};
use panel_core::execution_mode::{AppExecutionMode, ExecutionMode};
use interval_timer::IntervalTimer;
use itertools::Itertools;
use server::server_api::ServerApiProvider;
use settings::{ExtraMetaKeys, PrivacySettings};
use terminal::input;
use terminal::session_settings::SessionSettings;
use url::Url;
// Re-export the debounce function to simplify imports.
pub use panel_core::r#async::debounce;
use panel_core::user_preferences::GetUserPreferences as _;
// Re-export the safe logging macros at the crate root level for backwards compatibility
pub use panel_core::{safe_debug, safe_error, safe_info, safe_warn};
#[cfg(feature = "local_fs")]
use panel_files::FileModel;
use panel_logging::LogDestination;
use panelui::platform::app::ApproveTerminateResult;
use panelui::platform::TerminationMode;
use panelui::windowing::state::ApplicationStage;
use panelui::TestDriver;
use panelui::{App, AppContext, Event, SingletonEntity, WindowId};
use window_settings::WindowSettings;
use workflows::manager::WorkflowManager;
use workspace::sync_inputs::SyncedInputState;

use self::features::FeatureFlag;
use crate::ai::agent::conversation::AIConversationId;
use crate::ai::ambient_agent_types::github_auth_notifier::GitHubAuthNotifier;
use crate::ai::document::ai_document_model::AIDocumentModel;
use crate::ai::facts::manager::AIFactManager;
use crate::ai::harness_availability::HarnessAvailabilityModel;
use crate::ai::llms::LLMPreferences;
use crate::ai::mcp::{MCPGalleryManager, TemplatableMCPServerManager};
use crate::ai::outline::RepoOutlines;
use crate::ai::restored_conversations::RestoredAgentConversations;
use crate::ai::skills::SkillManager;
use crate::ai::AIRequestUsageModel;
use crate::app_state::AppState;
use crate::code::global_buffer_model::GlobalBufferModel;
#[cfg(feature = "local_fs")]
use crate::code::language_server_shutdown_manager::LanguageServerShutdownManager;
use crate::context_chips::prompt::Prompt;
use crate::default_terminal::DefaultTerminal;
use crate::env_vars::manager::EnvVarCollectionManager;
pub use crate::global_resource_handles::{GlobalResourceHandles, GlobalResourceHandlesProvider};
use crate::local_storage_types::model::actions::ObjectActions;
use crate::local_storage_types::model::persistence::CloudModel;
use crate::local_storage_types::model::view::CloudViewModel;
pub use crate::local_storage_types::models::CloudFolder;
pub use crate::local_storage_types::models::CloudFolderModel;
pub use crate::local_storage_types::CloudObjectTypeAndId;
pub use crate::local_storage_types::ContentEditability;
pub use crate::local_storage_types::PanelDriveItem;
pub use crate::local_storage_types::DriveIndexVariant;
pub use crate::local_storage_types::IsSharedSessionCreator;
pub use crate::local_storage_types::SharedSessionSource;
pub use crate::local_storage_types::SharedSessionStatus;
pub use crate::local_storage_types::UserWorkspaces;
pub use crate::local_storage_types::UserWorkspacesEvent;
// Panel: session-sharing-protocol已删除，SessionSourceType类型已在local_storage_types中定义
pub use crate::local_storage_types::GenericStringObjectId;
pub use crate::local_storage_types::NotebookId;
pub use crate::local_storage_types::ObjectIdType;
pub use crate::local_storage_types::OpenPanelDriveObjectSettings;
pub use crate::local_storage_types::SessionSourceType;
pub use crate::local_storage_types::TeamMember;
pub use crate::local_storage_types::UserProfile;
pub use crate::local_storage_types::UserProfiles;
pub use crate::local_storage_types::WorkspaceMetadata;
pub use crate::local_storage_types::WorkspaceUid;
pub use crate::local_storage_types::GENERIC_STRING_OBJECT_PREFIX;
pub use crate::settings::AdminEnablementSetting;

// Session navigation types (moved from session_management module)
pub use crate::local_storage_types::model::actions::{
    ObjectAction, ObjectActionHistory, ObjectActionSubtype, ObjectActionType,
};
pub use crate::local_storage_types::models::CloudNotebook;
pub use crate::local_storage_types::models::CloudWorkflow;
pub use crate::local_storage_types::{
    CommandContext, PanelDriveItemId, PromptChipSnapshot, PromptGrid, RunningSessionSummary,
    SessionNavigationData, SessionNavigationPromptElements, SessionSource, TabNavigationData,
};
pub use panel_server_client::cloud_object::CloudObjectSyncStatus;
pub use panel_server_client::cloud_object::Owner;

use crate::gpu_state::GPUState;
use crate::local_storage_types::keys::NotebookKeybindings;
pub use crate::local_storage_types::CloudObjectMetadata;
pub use crate::local_storage_types::CloudObjectPermissions;
pub use crate::local_storage_types::CloudObjectStatuses;
use crate::local_storage_types::NotebookManager;
pub use crate::local_storage_types::UpdateManager;
pub use crate::local_storage_types::UserProfileWithUID;
use crate::network::NetworkStatus;
use crate::notification::NotificationContext;
use crate::persistence::model::AgentConversationData;
use crate::persistence::PersistenceWriter;
use crate::projects::ProjectManagementModel;
use crate::root_view::{
    quake_mode_window_id, quake_mode_window_is_open, OpenFromRestoredArg, OpenPath,
};

use crate::settings::manager::SettingsManager;
use crate::settings::{AISettings, AccessibilitySettings, ScrollSettings, SelectionSettings};
use crate::settings_view::keybindings::KeybindingChangedNotifier;
use crate::settings_view::DisplayCount;
use crate::suggestions::ignored_suggestions_model::IgnoredSuggestionsModel;
use crate::system::SystemStats;
use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
use crate::terminal::keys::TerminalKeybindings;
use crate::terminal::resizable_data::ResizableData;

use crate::panel_managed_paths_watcher::{ensure_panel_watch_roots_exist, PanelManagedPathsWatcher};
use crate::terminal::{AudibleBell, CustomSecretRegexUpdater, History};
use crate::undo_close::UndoCloseStack;
use crate::user_config::PanelConfig;
use crate::util::bindings::is_binding_cross_platform;
use crate::vim_registers::VimRegisters;
use crate::workflows::local_workflows::LocalWorkflows;
use crate::workspace::{
    ActiveSession, OneTimeModalModel, PaneViewLocator, ToastStack, WorkspaceAction,
};

/// Our embedded application assets.
pub static ASSETS: panel_assets::Assets = panel_assets::Assets;

fn determine_agent_source(
    launch_mode: &LaunchMode,
) -> Option<crate::ai::ambient_agent_types::AgentSource> {
    match launch_mode {
        LaunchMode::CommandLine { .. } => {
            if std::env::var("GITHUB_ACTIONS").ok().as_deref() == Some("true") {
                Some(crate::ai::ambient_agent_types::AgentSource::GitHubAction)
            } else {
                Some(crate::ai::ambient_agent_types::AgentSource::Cli)
            }
        }
        LaunchMode::App { .. } | LaunchMode::Test { .. } => {
            Some(crate::ai::ambient_agent_types::AgentSource::CloudMode)
        }
    }
}

/// Launch mode for how to start up Panel.
#[allow(clippy::large_enum_variant)]
pub enum LaunchMode {
    /// Run the regular GUI application.
    App {
        args: panel_cli::AppArgs,
        /// API key for server authentication, if provided via `--api-key` or `PANEL_API_KEY`.
        /// Only used on dogfood channels.
        api_key: Option<String>,
    },

    /// Run the Panel command-line SDK.
    CommandLine {
        command: panel_cli::CliCommand,
        global_options: GlobalOptions,
        debug: bool,
        /// Whether this CLI invocation is running in a sandboxed environment.
        is_sandboxed: bool,
        /// Override for computer use permission from CLI flags. If None, uses default behavior.
        computer_use_override: Option<bool>,
    },
    /// Run a test - this may be an integration test or an eval.
    Test {
        driver: Box<Option<TestDriver>>,
        is_integration_test: bool,
    },
}

impl LaunchMode {
    fn args(&self) -> Cow<'_, panel_cli::AppArgs> {
        match self {
            LaunchMode::App { args, .. } => Cow::Borrowed(args),
            LaunchMode::CommandLine { .. } | LaunchMode::Test { .. } => {
                Cow::Owned(panel_cli::AppArgs::default())
            }
        }
    }

    /// Returns `true` if this process is running an integration test.
    fn is_integration_test(&self) -> bool {
        match self {
            LaunchMode::Test {
                is_integration_test,
                ..
            } => *is_integration_test,
            LaunchMode::App { .. } | LaunchMode::CommandLine { .. } => false,
        }
    }

    fn take_test_driver(&mut self) -> Option<TestDriver> {
        match self {
            LaunchMode::Test { driver, .. } => driver.take(),
            LaunchMode::App { .. } | LaunchMode::CommandLine { .. } => None,
        }
    }

    fn execution_mode(&self) -> ExecutionMode {
        match self {
            LaunchMode::App { .. } => ExecutionMode::App,
            LaunchMode::CommandLine { .. } => ExecutionMode::Sdk,
            LaunchMode::Test { .. } => ExecutionMode::App,
        }
    }

    fn is_sandboxed(&self) -> bool {
        match self {
            LaunchMode::CommandLine { is_sandboxed, .. } => *is_sandboxed,
            LaunchMode::App { .. } | LaunchMode::Test { .. } => false,
        }
    }

    /// Returns `true` if Panel should run headlessly, without a visible UI.
    fn is_headless(&self) -> bool {
        match self {
            LaunchMode::CommandLine { command, .. } => match command {
                CliCommand::Agent(AgentCommand::Run(args)) => !args.gui,
                _ => true,
            },
            LaunchMode::App { .. } | LaunchMode::Test { .. } => false,
        }
    }

    /// Returns `true` if this process can build and sync codebase indices.
    fn supports_indexing(&self) -> bool {
        match self {
            LaunchMode::CommandLine { command, .. } => {
                matches!(command, CliCommand::Agent(AgentCommand::Run { .. }))
            }
            LaunchMode::App { .. } | LaunchMode::Test { .. } => true,
        }
    }

    /// Whether or not to start a crash recovery process (on platforms that support it).
    #[cfg(enable_crash_recovery)]
    pub(crate) fn crash_recovery_enabled(&self) -> bool {
        match self {
            LaunchMode::App { .. } => true,
            LaunchMode::CommandLine { .. } | LaunchMode::Test { .. } => false,
        }
    }

    /// Whether profiling and tracing should be initialized.
    pub(crate) fn needs_profiling(&self) -> bool {
        match self {
            LaunchMode::App { .. } | LaunchMode::CommandLine { .. } | LaunchMode::Test { .. } => {
                true
            }
        }
    }

    /// Log destination for this mode.
    fn log_destination(&self) -> Option<LogDestination> {
        match self {
            LaunchMode::CommandLine { debug, .. } => {
                if *debug {
                    Some(LogDestination::Stderr)
                } else {
                    Some(LogDestination::File)
                }
            }
            LaunchMode::App { .. } | LaunchMode::Test { .. } => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn new_for_unit_test() -> Self {
        LaunchMode::Test {
            driver: Box::new(None),
            is_integration_test: false,
        }
    }
}

/// If the given event is a key down event containing alt modifiers, and those
/// alt modifiers should be treated as meta keys, then remove the alts and
/// prefix the keys with an escape. See WAR-472.
fn apply_extra_meta_keys(event: &mut Event, extra_metas: ExtraMetaKeys) {
    if let Event::KeyDown {
        keystroke, details, ..
    } = event
    {
        let left_as_meta = extra_metas.left_alt && details.left_alt;
        let right_as_meta = extra_metas.right_alt && details.right_alt;
        if left_as_meta || right_as_meta {
            let side = match (left_as_meta, right_as_meta) {
                (true, true) => "left+right alt",
                (true, false) => "left alt",
                (false, true) => "right alt",
                (false, false) => unreachable!(),
            };
            log::info!("Treating {side} as meta");
            keystroke.alt = false;
            keystroke.meta = true;
        }
    }
}

fn apply_scroll_multiplier(event: &mut Event, app: &AppContext) {
    if let Event::ScrollWheel { delta, precise, .. } = event {
        if !*precise {
            let scroll_multiplier = *ScrollSettings::as_ref(app).mouse_scroll_multiplier.value();
            *delta *= scroll_multiplier;
        }
    }
}

/// Runs the app. If a subcommand was requested, it'll be run instead of the main application.
pub fn run() -> Result<()> {
    // Perform any necessary platform-specific initialization.
    platform::init();

    // Ensure feature flags are initialized before parsing command-line arguments.
    features::init_feature_flags();

    // Parse command-line arguments.
    let args = panel_cli::Args::from_env();

    // OSS version does not support server URL overrides.

    if let Some(command) = args.command() {
        #[cfg(windows)]
        if command.prints_to_stdout() {
            // We attach a console to ensure that all standard output gets printed correctly.
            panel_util::windows::attach_to_parent_console();
        }
        match command {
            #[cfg(all(feature = "local_tty", unix))]
            panel_cli::Command::Worker(panel_cli::WorkerCommand::TerminalServer(args)) => {
                // If we were asked to run as a terminal server (as opposed to the main
                // GUI application), do so immediately.  Ideally, the terminal server would
                // be a separate binary, but it's much easier to distribute a single binary,
                // so starting the terminal server event loop immediately is the closest
                // approximation we can get to running a separate binary.
                crate::terminal::local_tty::server::run_terminal_server(args);
                return Ok(());
            }
            #[cfg(feature = "local_tty")]
            panel_cli::Command::Worker(panel_cli::WorkerCommand::MinidumpServer { socket_name }) => {
                let _ = socket_name;
                panic!("The minidump server is not supported on this platform");
            }
            #[cfg(not(target_family = "wasm"))]
            panel_cli::Command::Worker(panel_cli::WorkerCommand::RipgrepSearch {
                parent,
                ignore_case,
                multiline,
                pattern,
                paths,
            }) => {
                panel_ripgrep::search::run_search_subprocess(
                    std::slice::from_ref(pattern),
                    paths.clone(),
                    *ignore_case,
                    *multiline,
                    parent.pid,
                )
                .map_err(|err| anyhow!(err.to_string()))?;
                return Ok(());
            }
            #[cfg(not(any(feature = "local_tty", not(target_family = "wasm"))))]
            panel_cli::Command::Worker(worker) => {
                // Need this case to handle platforms where there are no enum variants in
                // panel_cli::WorkerCommand, as we still need to check Command::Worker.

                // On wasm, specifically, we should fail spectacularly if we get here.
                #[cfg(target_family = "wasm")]
                panic!("Worker process not supported on WASM: {worker:?}")
            }
            panel_cli::Command::Completions { shell } => {
                return panel_cli::completions::generate_to_stdout(*shell);
            }
            panel_cli::Command::CommandLine(cmd) => {
                #[cfg(all(feature = "task_handoff", not(target_family = "wasm")))]
                if let Some(result) =
                    ai::blocklist::orchestration_events::task_handoff::local_finish::cli(
                        cmd,
                        args.output_format(),
                    )
                {
                    return result;
                }
                let (is_sandboxed, computer_use_override) = match cmd.as_ref() {
                    panel_cli::CliCommand::Agent(panel_cli::agent::AgentCommand::Run(run_args)) => (
                        run_args.sandboxed,
                        run_args.computer_use.computer_use_override(),
                    ),
                    _ => (false, None),
                };

                return run_internal(LaunchMode::CommandLine {
                    command: cmd.as_ref().clone(),
                    global_options: GlobalOptions {
                        output_format: args.output_format(),
                        api_key: args.api_key().cloned(),
                    },
                    debug: args.debug(),
                    is_sandboxed,
                    computer_use_override,
                });
            }
            panel_cli::Command::DumpDebugInfo => {
                return debug_dump::run();
            }
            #[cfg(not(target_family = "wasm"))]
            panel_cli::Command::PrintTelemetryEvents => {
                // Telemetry has been disabled
                println!("Telemetry has been disabled in this build.");
                return Ok(());
            }
        }
    }

    let api_key = args.api_key().cloned();
    run_internal(LaunchMode::App {
        args: args.into_app_args(),
        api_key,
    })
}

/// Runs the app (or CLI / daemon).
fn run_internal(mut launch_mode: LaunchMode) -> Result<()> {
    let mut timer = IntervalTimer::new();

    // ── Early initialization (pre-AppBuilder) ──────────────────────
    // These steps run before the platform event loop is started.
    // They must not depend on AppContext.

    #[cfg(windows)]
    dynamic_libraries::configure_library_loading();

    if launch_mode.needs_profiling() {
        profiling::init();
    }

    // The `run` function already initializes feature flags, but ensure they're initialized here
    // for other entrypoints.
    features::init_feature_flags();

    if launch_mode.needs_profiling() {
        tracing::init()?;
    }

    let log_destination = launch_mode.log_destination();
    let is_cli = log_destination.is_some();

    cfg_if::cfg_if! {
        if #[cfg(enable_crash_recovery)] {
            if crash_recovery::is_crash_recovery_process(launch_mode.args().as_ref()) {
                panel_logging::init_for_crash_recovery_process()?;
            } else {
                panel_logging::init(panel_logging::LogConfig {
                    is_cli,
                    log_destination,
                    ..Default::default()
                })?;
            }
        } else {
            panel_logging::init(panel_logging::LogConfig {
                is_cli,
                log_destination,
                ..Default::default()
            })?;
        }
    }

    timer.mark_interval_end("LOG_FILE_SETUP_COMPLETE");

    // Install panic hook to log panic details before abort
    std::panic::set_hook(Box::new(|info| {
        let location = info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
            .unwrap_or_else(|| "unknown location".to_string());

        let message = if let Some(s) = info.payload().downcast_ref::<&str>() {
            s.to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "Unknown panic".to_string()
        };

        eprintln!("\n=== PANIC DETECTED ===");
        eprintln!("Location: {}", location);
        eprintln!("Message: {}", message);
        eprintln!(
            "Backtrace:\n{:?}",
            std::backtrace::Backtrace::force_capture()
        );
        eprintln!("===================\n");

        // Also log to our log file if logging is initialized
        log::error!("PANIC at {}: {}", location, message);
    }));

    #[cfg(windows)]
    platform::windows::check_redirection_guard();

    // Adjust resource limits early, before doing other work, to ensure that
    // any children we spawn (like the terminal server) inherit our adjusted
    // rlimits.
    resource_limits::adjust_resource_limits();

    // Configure rustls to use its default crypto provider.  This MUST be called
    // before making any network requests that use TLS, otherwise rustls will
    // panic.
    #[cfg(not(target_family = "wasm"))]
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .expect("must be able to initialize crypto provider for TLS support");

    // For wasm builds we have this special case to parse out the intent
    // from the url that is used to visite the app on web.
    #[cfg(target_family = "wasm")]
    {
        use uri::web_intent_parser;
        if let Some(intent) = web_intent_parser::parse_web_intent_from_current_url() {
            launch_mode.add_url(intent);
        }
        web_intent_parser::set_context_flags_from_current_url();
    }

    // Collect errors that occur in run_internal() before the Sentry client is initialized,
    // so they can be replayed to Sentry once it's ready.
    #[cfg_attr(
        not(all(
            feature = "release_bundle",
            any(windows, any(target_os = "linux", target_os = "freebsd"))
        )),
        expect(unused_mut)
    )]
    let mut pre_sentry_errors: Vec<anyhow::Error> = Vec::new();

    #[cfg(all(
        feature = "release_bundle",
        any(target_os = "linux", target_os = "freebsd")
    ))]
    if let LaunchMode::App { .. } = launch_mode {
        match app_services::linux::pass_startup_args_to_existing_instance(
            launch_mode.args().as_ref(),
        ) {
            // If we were able to contact an existing application instance, quit -
            // we only want to run a single instance of Panel at a time.
            Ok(_) => std::process::exit(0),
            // If Panel isn't already running, we're good to go.
            Err(app_services::linux::StartupArgsForwardingError::NoExistingInstance) => {}
            // If we just finished an auto-update, we should continue running.
            Err(app_services::linux::StartupArgsForwardingError::IgnoredAfterAutoUpdate) => {}
            // If we were unable to perform the forwarding for an unknown reason,
            // it's better to run a second instance than potentially end up in a
            // state where Panel refuses to run even a first instance.
            Err(err) => {
                let err = anyhow::Error::from(err).context("Failed to forward startup args");
                log::error!("{err:#}");
                pre_sentry_errors.push(err);
            }
        }
    }

    #[cfg(all(feature = "release_bundle", windows))]
    if let LaunchMode::App { .. } = launch_mode {
        match app_services::windows::pass_startup_args_to_existing_instance(
            launch_mode.args().as_ref(),
        ) {
            // If we were able to contact an existing application instance, quit -
            // we only want to run a single instance of Panel at a time.
            Ok(_) => std::process::exit(0),
            // If Panel isn't already running, we're good to go.
            Err(app_services::windows::StartupArgsForwardingError::NoExistingInstance) => {}
            // If we just finished an auto-update, we should continue running.
            Err(app_services::windows::StartupArgsForwardingError::IgnoredAfterAutoUpdate) => {}
            // If we were unable to perform the forwarding for an unknown reason,
            // it's better to run a second instance than potentially end up in a
            // state where Panel refuses to run even a first instance.
            Err(err) => {
                let err = anyhow::Error::from(err).context("Failed to forward startup args");
                log::error!("{err:#}");
                pre_sentry_errors.push(err);
            }
        }
    }

    // Sets up a Job Object that we associate with the Panel process to handle
    // shared fate with its child processes. This should be called before we
    // start spawning any child processes.
    #[cfg(windows)]
    command::windows::init();

    let private_preferences = settings::init_private_user_preferences();
    let (public_preferences, startup_toml_parse_error) = settings::init_public_user_preferences();

    // When the SettingsFile feature flag is enabled, public settings live in
    // the TOML-backed store. When disabled, they live in the platform-native
    // store (same backend as private). Use the correct one for pre-app reads.
    #[cfg_attr(
        not(any(enable_crash_recovery, any(target_os = "linux", target_os = "freebsd"))),
        expect(unused)
    )]
    let prefs_for_public_settings: &dyn panelui_extras::user_preferences::UserPreferences =
        if FeatureFlag::SettingsFile.is_enabled() {
            public_preferences.as_ref()
        } else {
            private_preferences.deref()
        };

    #[cfg(enable_crash_recovery)]
    let crash_recovery =
        crash_recovery::CrashRecovery::new(&launch_mode, prefs_for_public_settings);

    // Set up the pty spawner before doing any meaningful work. We want to
    // ensure that the process is in the cleanest possible state (minimal opened
    // files, modified signal handlers, etc.) to avoid unexpected effects on
    // spawned ptys.
    #[cfg(feature = "local_tty")]
    let pty_spawner =
        terminal::local_tty::spawner::PtySpawner::new().context("Failed to create pty spawner")?;

    let mut app_builder = if launch_mode.is_headless() {
        panelui::platform::AppBuilder::new_headless(
            app_callbacks(launch_mode.is_integration_test()),
            Box::new(ASSETS),
            launch_mode.take_test_driver(),
        )
    } else {
        panelui::platform::AppBuilder::new(
            app_callbacks(launch_mode.is_integration_test()),
            Box::new(ASSETS),
            launch_mode.take_test_driver(),
        )
    };

    #[cfg(target_os = "macos")]
    {
        use panelui::platform::mac::AppExt;
        use panelui::AssetProvider as _;

        let activate_on_launch = !launch_mode.is_integration_test()
            || std::env::var("PANELUI_USE_REAL_DISPLAY_IN_INTEGRATION_TESTS").is_ok();
        app_builder.set_activate_on_launch(activate_on_launch);

        let dev_icon = ASSETS.get("bundled/png/local.png")?;
        app_builder.set_dev_icon(dev_icon);

        app_builder.set_menu_bar_builder(app_menus::menu_bar);
        app_builder.set_dock_menu_builder(|_| app_menus::dock_menu());
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        use panelui::platform::linux::{self, AppBuilderExt};

        use crate::settings::ForceX11;

        app_builder.set_window_class(ChannelState::app_id().to_string());

        let force_x11 = ForceX11::read_from_preferences(prefs_for_public_settings)
            .unwrap_or(ForceX11::default_value());
        // Force use of wayland if the user has passed the `PANEL_ENABLE_WAYLAND` env var.
        let allow_wayland = linux::is_wayland_env_var_set() || !force_x11;
        app_builder.force_x11(!allow_wayland);
    }

    #[cfg(target_os = "windows")]
    {
        use panelui::platform::windows::AppBuilderExt;
        app_builder.set_app_user_model_id(ChannelState::app_id().to_string());

        // Only use DXC for DirectX shader compilation if we're not running in a Parallels VM
        // Parallels VMs can have issues with DXC shader compilation
        let is_parallels_vm = crate::util::vm_detection::is_running_in_windows_parallels_vm();
        if !is_parallels_vm {
            log::info!("Using DXC for DirectX shader compilation");
            use panelui::platform::windows::DXCPath;

            app_builder.use_dxc_for_directx_shader_compilation(DXCPath {
                dxc_path: "dxcompiler.dll".to_string(),
                dxil_path: "dxil.dll".to_string(),
            });
        } else {
            log::info!("Skipping DXC for DirectX shader compilation; running in a Parallels VM");
        }
    }

    // Override any bindings that have a `Custom` trigger to a `Keystroke`-based trigger. In theory,
    // this should be a noop on Mac (since the keystrokes registered via the  Mac menus first
    // intercept the binding), but just to be safe we only enable this in cases where we don't
    // include mac menus.
    #[cfg(not(target_os = "macos"))]
    app_builder.convert_custom_triggers_to_keystroke_triggers(
        crate::util::bindings::custom_tag_to_keystroke,
    );

    #[cfg(target_os = "macos")]
    app_builder.register_default_keystroke_triggers_for_custom_actions(
        crate::util::bindings::custom_tag_to_keystroke,
    );

    app_builder.run(move |ctx| {
        #[cfg(not(target_family = "wasm"))]
        // Rotate the log files in the background.
        ctx.background_executor()
            .spawn(panel_logging::rotate_log_files())
            .detach();

        ctx.add_singleton_model(|ctx| {
            AppExecutionMode::new(
                launch_mode.execution_mode(),
                launch_mode.is_sandboxed(),
                ctx,
            )
        });
        // Add the terminal server singleton to the application.
        #[cfg(feature = "local_tty")]
        ctx.add_singleton_model(move |_ctx| pty_spawner);

        // Register user preferences.  This must be done before initializing
        // feature flags or experiments, both of which check user preferences for
        // overrides.
        ctx.add_singleton_model(move |_ctx| ::settings::PublicPreferences::new(public_preferences));
        ctx.add_singleton_model(move |_ctx| private_preferences);
        let startup_toml_parse_error = startup_toml_parse_error;

        #[cfg(enable_crash_recovery)]
        ctx.add_singleton_model(move |_ctx| crash_recovery);

        let app_state = initialize_app(
            &launch_mode,
            timer,
            startup_toml_parse_error,
            ctx,
            pre_sentry_errors,
        );

        launch(ctx, app_state, launch_mode);
    })
}

/// 群能力（OMJF-00000 融合）单例的**单点注册**入口。
///
/// 两个调用方：生产 `initialize_app`（lib.rs:878 那条链）与 headless 验收驱动
/// `gui_drive_probe::init_probe_singletons`。刻意收成一处——两侧各写一份时，
/// 一次 `-X theirs` 合并就能只删掉生产那份而 probe 那份照常工作，结果是
/// **验收全绿、真实 app 崩溃**。2026-12-07 合并 master 后审计发现本分支正是这个
/// 状态：取证 = `git show e301f649f^1:app/src/lib.rs`（合并前生产侧有这行）+
/// `SingletonEntity::handle` 的未注册即 panic 分支（`panelui_core/src/core/entity.rs:47`），
/// **未做真机复现**（要占用户键鼠，见 changes.md 待点验清单）。
///
/// 以后新增群能力单例只改这里，别在两个 init 里分别补。
///
/// 注册时机不敏感的说明：`SessionRoleModel` 无人订阅，只在「启动」与「面板卸载」
/// 两个时刻被显式读写（见 `ai::agent_group::bindings` 模块头）。
fn register_agent_group_singletons(ctx: &mut panelui::AppContext) {
    ctx.add_singleton_model(ai::agent_group::bindings::SessionRoleModel::new);
}

pub struct UpdateQuakeModeEventArg {
    active_window_id: Option<WindowId>,
}

pub(crate) fn initialize_app(
    launch_mode: &LaunchMode,
    mut timer: IntervalTimer,
    startup_toml_parse_error: Option<panelui_extras::user_preferences::Error>,
    ctx: &mut panelui::AppContext,
    _pre_sentry_errors: impl IntoIterator<Item = anyhow::Error>,
) -> Option<AppState> {
    // WARNING: Errors that happen here before crash_reporting::init will not be collected in
    // Sentry. Only the dependencies of crash_reporting should be initialized here. Avoid adding
    // any other stuff here, as failures will be silent. Push them to pre_sentry_errors instead.
    let data_domain = ChannelState::data_domain();

    // Register an implementation of the secure storage service.
    // 使用 no-op 存储避免 macOS keychain 弹窗提示
    panelui_extras::secure_storage::register_noop(&data_domain, ctx);

    // One-time migration: give Preview its own config directory by
    // symlinking contents from the shared ~/.panel location. Must run
    // before ensure_panel_watch_roots_exist() creates the new directory.
    #[cfg(target_os = "macos")]
    preview_config_migration::migrate_preview_config_dir_if_needed();

    // One-time brand migration (~/.cute* -> ~/.panel*, legacy preference
    // domain -> the current one, legacy login items, settings.toml keys).
    // Must run before ensure_panel_watch_roots_exist() creates the new
    // directories, or there is nothing left to move.
    brand_migration::run();

    ensure_panel_watch_roots_exist();
    ctx.add_singleton_model(PanelManagedPathsWatcher::new);

    ctx.add_singleton_model(PanelConfig::new);
    ctx.add_singleton_model(|_ctx| SettingsManager::default());

    let user_defaults_on_startup = settings::init(startup_toml_parse_error, ctx);
    timer.mark_interval_end("READ_USER_DEFAULTS_AND_INITIALIZE_SETTINGS");

    if FeatureFlag::UIZoom.is_enabled() {
        ctx.set_zoom_factor(WindowSettings::as_ref(ctx).zoom_level.as_zoom_factor());
    }

    // Extract API key from command line options, if applicable.
    let api_key = match launch_mode {
        LaunchMode::CommandLine { global_options, .. } => global_options.api_key.clone(),
        LaunchMode::App { api_key, .. } if ChannelState::channel().is_dogfood() => api_key.clone(),
        _ => None,
    };

    let auth_state = Arc::new(AuthState::initialize(ctx, api_key));
    timer.mark_interval_end("AUTH_MANAGER_SET_USER");

    let agent_source = determine_agent_source(launch_mode);

    let server_api_provider = ctx.add_singleton_model({
        let auth_state = auth_state.clone();
        move |ctx| ServerApiProvider::new(auth_state, agent_source, ctx)
    });
    let server_api = server_api_provider.as_ref(ctx).get();
    let ai_client = server_api_provider.as_ref(ctx).get_ai_client();

    ctx.add_singleton_model(|_ctx| AuthStateProvider::new(auth_state.clone()));

    ctx.add_singleton_model(|ctx| AppTelemetryContextProvider::new_context_provider(ctx));

    ctx.add_singleton_model(|ctx| {
        AuthManager::new(
            server_api.clone(),
            server_api_provider.as_ref(ctx).get_auth_client(),
            ctx,
        )
    });

    ctx.add_singleton_model(|_ctx| GPUState::new());

    PrivacySettings::register_singleton(ctx);

    // If any part of sqlite initialization fails, we just don't do session restoration (i.e.
    // feature degradation).
    let persistence_scope = persistence::PersistenceScope::App;
    let (sqlite_data, writer_handles) = persistence::initialize(ctx, persistence_scope);
    timer.mark_interval_end("SQLITE_INITIALIZED");

    let persistence_writer = PersistenceWriter::new(writer_handles);

    let model_event_sender = persistence_writer.sender();

    let tips_handle = ctx.add_model(|_| user_defaults_on_startup.tips_data);
    let user_default_shell_unsupported_banner_model_handle =
        ctx.add_model(|_| user_defaults_on_startup.user_default_shell_unsupported_banner_state);
    // Extract the full-file parse error (if any) before the settings_file_error
    // value is moved below. Only FileParseFailed gates the broken-file guard
    // in `initialize_cloud_preferences_syncer`; InvalidSettings means TOML
    // parsed but individual values were wrong, which doesn't mean local
    // state is unusable.
    let _startup_toml_parse_error_for_syncer = user_defaults_on_startup
        .settings_file_error
        .as_ref()
        .and_then(|err| match err {
            settings::SettingsFileError::FileParseFailed(msg) => Some(msg.clone()),
            settings::SettingsFileError::InvalidSettings(_) => None,
        });
    let settings_file_error = user_defaults_on_startup.settings_file_error;
    ctx.add_singleton_model(move |_ctx| {
        GlobalResourceHandlesProvider::new(GlobalResourceHandles {
            model_event_sender,
            tips_completed: tips_handle,
            user_default_shell_unsupported_banner_model_handle,
            settings_file_error,
        })
    });

    let (
        // 删除：云端功能已禁用 - cloud_objects
        // 删除：云端功能已禁用 - cached_workspaces
        // 删除：云端功能已禁用 - current_workspace_uid
        app_state,
        command_history,
        // 删除：云端功能已禁用 - restored_user_profiles
        // 删除：云端功能已禁用 - time_of_next_force_object_refresh
        // 删除：云端功能已禁用 - object_actions
        ai_queries,
        persisted_workspaces,
        workspace_language_servers,
        multi_agent_conversations,
        persisted_projects,
        persisted_project_rules,
        persisted_ignored_suggestions,
        persisted_mcp_server_installations,
        mcp_servers_to_restore,
        persisted_cloud_objects,
    ) = sqlite_data
        .map(|sqlite_data| {
            (
                // 删除：云端功能已禁用 - cloud_objects
                // 删除：云端功能已禁用 - workspaces
                // 删除：云端功能已禁用 - current_workspace_uid
                Some(sqlite_data.app_state),
                sqlite_data.command_history,
                // 删除：云端功能已禁用 - user_profiles
                // 删除：云端功能已禁用 - time_of_next_force_object_refresh
                // 删除：云端功能已禁用 - object_actions
                sqlite_data.ai_queries,
                sqlite_data.codebase_indices,
                sqlite_data.workspace_language_servers,
                sqlite_data.multi_agent_conversations,
                sqlite_data.projects,
                sqlite_data.project_rules,
                sqlite_data.ignored_suggestions,
                sqlite_data.mcp_server_installations,
                sqlite_data.mcp_servers_to_restore,
                sqlite_data.cloud_objects,
            )
        })
        .unwrap_or_else(|| {
            (
                // 删除：云端功能已禁用 - cloud_objects 默认值
                // 删除：云端功能已禁用 - workspaces 默认值
                // 删除：云端功能已禁用 - current_workspace_uid 默认值
                Default::default(),
                // 删除：云端功能已禁用 - user_profiles 默认值
                // 删除：云端功能已禁用 - time_of_next_force_object_refresh 默认值
                // 删除：云端功能已禁用 - object_actions 默认值
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
        });

    ctx.add_singleton_model(|ctx| AIRequestUsageModel::new(ai_client, ctx));

    // Register CloudModel as singleton (stub implementation for local version)
    ctx.add_singleton_model(move |ctx| {
        let model_event_sender = GlobalResourceHandlesProvider::as_ref(ctx)
            .get()
            .model_event_sender
            .clone();
        CloudModel::new(model_event_sender, persisted_cloud_objects, None)
    });

    // Register UserWorkspaces stub for local version
    ctx.add_singleton_model(|_ctx| UserWorkspaces::default());

    // Initialize ApiKeyManager after UserWorkspaces so it can subscribe to workspace/settings changes
    ctx.add_singleton_model(|ctx| {
        let manager = ::ai::api_keys::ApiKeyManager::new(ctx);
        manager
    });

    // Crash reporting has been removed; skip initialization.
    let _is_crash_reporting_enabled = false;
    timer.mark_interval_end("INIT_CRASH_REPORTING");

    ctx.set_fallback_font_source_provider(|url| ::asset_cache::url_source(url));

    ctx.set_default_binding_validator(is_binding_cross_platform);

    // Initialize timestamp for session id and last active event
    App::record_last_active_timestamp();

    ctx.add_singleton_model(|_| SettingsPaneManager::new());
    ctx.add_singleton_model(|_| AIFactManager::new());
    ctx.add_singleton_model(|_| ExecutionProfileEditorManager::default());
    // ManagedSecretManager singleton removed: get_managed_secrets_client() was deleted
    // (ManagedSecretsClient impl was dead code — returned "not supported in local version")

    #[cfg(target_os = "macos")]
    if !launch_mode.is_headless() {
        AppearanceManager::as_ref(ctx).set_app_icon(ctx);
    }

    #[cfg(feature = "local_tty")]
    terminal::available_shells::register(ctx);

    // Add truly global actions that don't depend on the existence of any view here
    ctx.add_global_action("app:toggle_user_ps1", move |_args: &(), ctx| {
        SessionSettings::handle(ctx).update(ctx, |session_settings, ctx| {
            report_if_error!(session_settings.honor_ps1.toggle_and_save_value(ctx));
        });
    });
    ctx.add_global_action("app:toggle_copy_on_select", move |_args: &(), ctx| {
        SelectionSettings::handle(ctx).update(ctx, |selection_settings, ctx| {
            report_if_error!(selection_settings.copy_on_select.toggle_and_save_value(ctx));
        });
    });

    ctx.add_singleton_model(|_ctx| SyncedInputState::new());

    log::info!(
        "Starting panel with channel state {} and version {:?}",
        ChannelState::debug_str(),
        ChannelState::app_version()
    );

    // Teach our app that sometimes option means meta.
    ctx.set_event_munger(move |event, ctx| {
        let extra_meta_keys = *KeysSettings::as_ref(ctx).extra_meta_keys;
        apply_extra_meta_keys(event, extra_meta_keys);
        apply_scroll_multiplier(event, ctx);
    });

    // Rewrite recognized Panel web URLs (sessions, Drive, settings, home) into local
    // intent URLs when possible so they open directly in the desktop app.
    ctx.set_before_open_url(|url_str, _ctx| {
        if let Ok(url) = Url::parse(url_str) {
            if let Some(intent) = maybe_rewrite_web_url_to_intent(&url) {
                return intent.to_string();
            }
        }
        url_str.to_owned()
    });

    ctx.set_a11y_verbosity(*AccessibilitySettings::as_ref(ctx).a11y_verbosity);

    #[cfg(enable_crash_recovery)]
    ctx.on_draw_frame_error(|ctx, window_id| {
        crash_recovery::CrashRecovery::handle(ctx).update(ctx, |crash_recovery, _ctx| {
            crash_recovery.on_draw_frame_error(window_id);
        });
    });

    let user_is_logged_in = auth_state.is_logged_in();

    if user_is_logged_in {
        // Skip refresh_user for CLI mode — the CLI handles auth refresh in
        // ensure_auth_state so it can detect invalid credentials before running
        // a command.
        if !matches!(launch_mode, LaunchMode::CommandLine { .. }) {
            AuthManager::handle(ctx).update(ctx, |auth_manager, ctx| {
                auth_manager.refresh_user(ctx);
            });
        }

        // Set the first frame callback to record the app's startup time.
        let _is_screen_reader_enabled = ctx.is_screen_reader_enabled();
        let _from_relaunch = launch_mode.args().finish_update;
        ctx.on_first_frame_drawn(move |ctx| {
            let _timing_data = IntervalTimer::handle(ctx).update(ctx, |timer, _| {
                timer.mark_interval_end("FIRST_FRAME_DRAWN");
                timer.compute_stats()
            });

            // 会话名链路引导：外部 agent 扫描器原本只在「新建会话目录侧栏」
            // 悬停时才 `ensure_scan_started`，冷启动后没有任何东西调用它 →
            // `session_title_by_id` 恒空、页签第 3 优先级永远拿不到会话名，
            // 且文件 watcher（负责首条对话后即时总结 + 回写）根本没起来。
            // 这里在首帧后拉一次，之后 watcher 增量跟进，无需在渲染路径触发
            // （reviewer 缺陷 12/14：总结触发要全表扫 + 起线程，绝不能放在每帧
            // 每页签都会调用的 `preferred_tab_title` 里；原计划的渲染路径入口
            // `request_title_summary` 已因缺调用方删除，触发点收敛到 watcher）。
            crate::ai::blocklist::external_agent_scanner::global_cache().ensure_scan_started();

            GPUState::handle(ctx).update(ctx, |gpu_state, ctx| {
                gpu_state
                    .set_has_lower_power_gpu(panelui::rendering::is_low_power_gpu_available(), ctx);
            });

            for window_id in ctx.window_ids().collect_vec() {
                // Skip windows with no settings pane (auxiliary windows such as the notch
                // 灵动岛), which have nothing to refresh here.
                if !SettingsPaneManager::as_ref(ctx).has_settings_view(window_id) {
                    continue;
                }
                SettingsPaneManager::handle(ctx)
                    .read(ctx, |model, _| model.settings_view(window_id))
                    .update(ctx, |settings, ctx| {
                        settings.refresh_preferred_graphics_backend_dropdown(ctx);
                    })
            }
        });

        #[cfg(enable_crash_recovery)]
        ctx.on_frame_drawn(|ctx, window_id| {
            crash_recovery::CrashRecovery::handle(ctx).update(ctx, |crash_recovery, ctx| {
                crash_recovery.on_frame_drawn(window_id, ctx);
            });
        })
    } else {
        // If the app was opened while logged out, record an event for measuring new users.
        // This is sent immediately in case they quit the app on the signup screen.
        download_method::determine_and_report(
            auth_state.clone(),
            ctx.background_executor().clone(),
        );
    }

    #[cfg(not(target_family = "wasm"))]
    {
        ctx.add_singleton_model(DirectoryWatcher::new);
        ctx.add_singleton_model(|_| DetectedRepositories::default());
        if let Some(home_dir) = dirs::home_dir() {
            ctx.add_singleton_model(|ctx| HomeDirectoryWatcher::new(home_dir, ctx));
        } else {
            log::info!("Home directory not found; skipping HomeDirectoryWatcher registration");
        }
    }

    #[cfg(feature = "local_fs")]
    {
        let imported_config_model = ctx.add_singleton_model(ImportedConfigModel::new);

        if ChannelState::channel() != panel_core::channel::Channel::Integration {
            imported_config_model.update(ctx, |model, ctx| {
                model.search_for_settings_to_import(ctx);
            });
        }

        ctx.add_singleton_model(|ctx| {
            let model = RepoMetadataModel::new(ctx);
            model.register_ignored_path_interests(
                ::ai::skills::SKILL_PROVIDER_DEFINITIONS
                    .iter()
                    .map(|provider| provider.skills_path.clone()),
                ctx,
            );

            model
        });
    }

    {
        use code_review::git_status_update::GitStatusUpdateModel;
        ctx.add_singleton_model(|_| GitStatusUpdateModel::new());
    }

    ctx.add_singleton_model(|ctx| {
        ProjectManagementModel::new(persisted_projects, persistence_writer.sender(), ctx)
    });

    ctx.add_singleton_model(move |_| History::new(command_history));

    ctx.add_singleton_model(CustomSecretRegexUpdater::new);

    // Telemetry has been disabled - skip telemetry collector initialization
    timer.mark_interval_end("INITIALIZE_TELEMETRY_COLLECTION");

    // Register initial keybindings prior to creating menus
    ai::init(ctx);
    app_services::init(ctx);
    // // TODO: Temporarily disabling keybindings for WASM builds. Will be implemented in future WASM support.
    #[cfg(not(target_family = "wasm"))]
    code::editor::find::view::init(ctx);
    workspace::init(ctx);
    pane_group::init(ctx);
    terminal::init(ctx);
    input::init(ctx);
    editor::init(ctx);
    menu::init(ctx);
    launch_configs::init(ctx);
    workflows::init(ctx);
    themes::theme_chooser::init(ctx);
    themes::theme_creator_modal::init(ctx);
    themes::theme_deletion_modal::init(ctx);
    root_view::init(ctx);
    // Panel OMJF-11111: Re-enable auth::init for skip_login event emission.
    // The original comment said "本地模式不注册登录/注册 UI", but auth::init
    // now only emits SkippedLogin in skip_login mode, which is required for
    // proper initialization of AI/agent features (LLMPreferences, TeamUpdateManager, etc.).
    auth::init(ctx);
    crate::view_components::find::init(ctx);
    prompt::editor_modal::init(ctx);
    ai::blocklist::agent_view::editor::init(ctx);
    undo_close::init(ctx);
    tab_configs::new_worktree_modal::init(ctx);
    tab_configs::params_modal::init(ctx);
    ai::blocklist::init(ctx);
    ai::blocklist::block::status_bar::init(ctx);
    ai_assistant::panel::init(ctx);
    settings_view::update_environment_form::init(ctx);
    env_vars::env_var_collection_block::init(ctx);
    terminal::ssh::install_tmux::init(ctx);
    terminal::ssh::panelify::init(ctx);
    terminal::ssh::error::init(ctx);
    context_chips::display_menu::init(ctx);
    context_chips::node_version_popup::init(ctx);
    env_vars::view::env_var_collection::init(ctx);
    ai::agent::todos::popup::init(ctx);
    terminal::view::init_environment::mode_selector::init(ctx);
    coding_entrypoints::project_buttons::init(ctx);
    if FeatureFlag::CodeReviewSaveChanges.is_enabled() {
        code_review::init(ctx);
    }

    let display_count = ctx.windows().display_count();
    ctx.add_singleton_model(|_| DisplayCount(display_count));

    ctx.add_singleton_model(|_| GitHubAuthNotifier::new());
    ctx.add_singleton_model(|_| NetworkStatus::new());
    ctx.add_singleton_model(|_| SystemStats::new());
    ctx.add_singleton_model(|_| KeybindingChangedNotifier::new());
    ctx.add_singleton_model(|_| search::command_palette::SelectedItems::new());
    ctx.add_singleton_model(search::files::model::FileSearchModel::new);
    ctx.add_singleton_model(|_| VimRegisters::new());
    ctx.add_singleton_model(UndoCloseStack::new);
    ctx.add_singleton_model(|_| ToastStack);
    ctx.add_singleton_model(|_| GlobalCodeReviewModel);
    ctx.add_singleton_model(workspace::OneTimeModalModel::new);
    #[cfg(feature = "local_fs")]
    ctx.add_singleton_model(FileModel::new);
    ctx.add_singleton_model(GlobalBufferModel::new);
    #[cfg(windows)]
    ctx.add_singleton_model(util::traffic_lights::windows::RendererState::new);
    #[cfg(feature = "local_fs")]
    ctx.add_singleton_model(|_| LanguageServerShutdownManager::new());

    // 删除：云端功能已禁用 - notebooks extraction
    // 删除：云端功能已禁用 - CloudModel creation
    // 删除：云端功能已禁用 - unsynced_actions
    // 删除：云端功能已禁用 - SyncQueue singleton

    // Seed the orchestration pin set from persisted conversation data
    // before the conversations vec is consumed by the singletons below.
    // Each conversation's `AgentConversationData.pinned` is the source of
    // truth; the singleton mirrors them in memory for fast cross-pane lookups.
    let initial_pinned_conversations: HashSet<AIConversationId> = multi_agent_conversations
        .iter()
        .filter_map(|conv| {
            let data =
                serde_json::from_str::<AgentConversationData>(&conv.conversation.conversation_data)
                    .ok()?;
            if !data.pinned {
                return None;
            }
            AIConversationId::try_from(conv.conversation.conversation_id.clone()).ok()
        })
        .collect();
    {
        let conversations = &multi_agent_conversations;
        ctx.add_singleton_model(move |_| BlocklistAIHistoryModel::new(ai_queries, conversations));
    }
    // Per-conversation queued prompts. Registered after the history model
    // since it subscribes to history events for cleanup.
    ctx.add_singleton_model(ai::blocklist::QueuedQueryModel::new);
    // Cross-pane UI state for the orchestration pill bar. Registered
    // after the history model since it subscribes to history events.
    ctx.add_singleton_model(move |ctx| {
        ai::blocklist::agent_view::orchestration_pill_bar_model::OrchestrationPillBarModel::new(
            initial_pinned_conversations,
            ctx,
        )
    });
    ctx.add_singleton_model(move |_| RestoredAgentConversations::new(multi_agent_conversations));
    ctx.add_singleton_model(|_| CLIAgentSessionsModel::new());
    // ActiveAgentViewsModel is used to track active agent conversations and notify listeners when they change.
    ctx.add_singleton_model(|_| ActiveAgentViewsModel::new());
    ctx.add_singleton_model(ai::agent_status::AgentTabLatchModel::new);
    // OMJF-00000 U3b：会话角色绑定的按面板登记（启动时写入，供子代理继承读取）。
    // 必须走下面的单点 helper，不要再在这里直写一行：上一次用 `-X theirs` 合并
    // master 时这一行被 master 侧覆盖丢失，而 headless probe 那份还活着，于是
    // gui_drive 验收 231 行全绿、真实 app 却一进 `AgentDriver::new`（driver.rs:548）
    // 或关面板（terminal_pane.rs:462）就 panic——`SingletonEntity::handle` 对未注册的
    // 类型是直接 `panic!("Cannot get singleton model of type … never registered")`。
    register_agent_group_singletons(ctx);
    // Panel (OMJF-00000 P3b): 物理刘海灵动岛控制器。订阅 agent 事件流、负责开/关/重排 island 窗口。
    // 必须在 AgentTabLatchModel / CLIAgentSessionsModel / BlocklistAIHistoryModel 之后注册（它订阅这些）。
    ctx.add_singleton_model(ai::session_island::SessionIslandController::new);
    ctx.add_singleton_model(AgentNotificationsModel::new);
    ctx.add_singleton_model(BlocklistAIPermissions::new);
    ctx.add_singleton_model(ai::blocklist::orchestration_events::OrchestrationEventService::new);
    ctx.add_singleton_model(
        ai::blocklist::local_agent_task_sync_model::LocalAgentTaskSyncModel::new,
    );

    if launch_mode.supports_indexing() {
        ctx.add_singleton_model(RepoOutlines::new);
    } else {
        ctx.add_singleton_model(|ctx| RepoOutlines::new_with_indexing_enabled(false, ctx));
    }
    ctx.add_singleton_model(|ctx| {
        panel_core::sync_queue::SyncQueue::<SyncTask>::new_with_rate_limit(
            &ctx.background_executor(),
            Some(DEFAULT_SYNC_REQUESTS_PER_MIN),
        )
    });

    ctx.add_singleton_model(|_| ObjectActions::new(Default::default()));

    ctx.add_singleton_model(|_| AudibleBell::new());

    // LogManager must be registered before any subsystem (e.g. MCP, LSP) that creates file-based loggers.
    ctx.add_singleton_model(|_| simple_logger::manager::LogManager::new());

    let running_mcp_servers = app_state
        .as_ref()
        .map(|app_state| app_state.running_mcp_servers.as_slice())
        .unwrap_or(&[]);

    // FileMCPWatcher must be registered before FileBasedMCPManager, which subscribes to it.
    ctx.add_singleton_model(FileMCPWatcher::new);
    ctx.add_singleton_model(FileBasedMCPManager::new);

    // TemplatableMCPServerManager must be registered after UpdateManager and MCPServerManager so it can migrate legacy MCPs on start up
    // It should also be registered after FileBasedMCPManager so it can receive file-based server updates.
    ctx.add_singleton_model(|ctx| {
        TemplatableMCPServerManager::new(
            persisted_mcp_server_installations,
            mcp_servers_to_restore,
            running_mcp_servers,
            ctx,
        )
    });

    // MCPGalleryManager subscribes to UpdateManager so that it can be notified when gallery items are updated.
    // The registration of this singleton must be after UpdateManager is registered.
    ctx.add_singleton_model(MCPGalleryManager::new);

    // SkillManager is used to cache SKILL.md files for all active terminal views and their working directories
    ctx.add_singleton_model(SkillManager::new);

    // CloudViewModel subscribes to UpdateManager so that it can be notified when objects are
    // created on the server.
    ctx.add_singleton_model(CloudViewModel::new);

    // AIDocumentModel subscribes to UpdateManager so that it can be notified when notebooks are created on the server.
    ctx.add_singleton_model(AIDocumentModel::new);

    // AgentConversationsModel subscribes to UpdateManager for RTC task updates.
    ctx.add_singleton_model(AgentConversationsModel::new);

    ctx.add_singleton_model(|ctx| NotebookManager::new(ctx));
    ctx.add_singleton_model(|_| CodeManager::default());
    ctx.add_singleton_model(|_| OpenedFilesModel::new());
    ctx.add_singleton_model(NotebookKeybindings::new);
    ctx.add_singleton_model(TerminalKeybindings::new);
    ctx.add_singleton_model(|_| ActiveSession::default());
    // ctx.add_singleton_model(|ctx| {
    //     Listener::new(
    //         server_api_provider.as_ref(ctx).get_cloud_objects_client(),
    //         ctx,
    //     )
    // });

    #[cfg(all(not(target_family = "wasm"), feature = "local_tty"))]
    {
        ctx.add_singleton_model(LocalShellState::new);
        ctx.add_singleton_model(system::SystemInfo::new);
    }

    // Add a singleton model that holds the current prompt configuration.
    ctx.add_singleton_model(Prompt::new);

    // Add a singleton model for resizable modals whose size should be persisted through restarts.
    ctx.add_singleton_model(|_| ResizableData::default());

    ctx.add_singleton_model(EnvVarCollectionManager::new);
    ctx.add_singleton_model(WorkflowManager::new);

    ctx.add_singleton_model(LocalWorkflows::new);

    ctx.add_singleton_model(LLMPreferences::new);
    ctx.add_singleton_model(HarnessAvailabilityModel::new);

    let tip_model_handle = ctx.add_singleton_model(|ctx| {
        ai::agent_tips::AITipModel::<ai::AgentTip>::new_for_agent_tips(ctx)
    });
    {
        // Rebuild the tip pool when AI settings change so tips whose applicability
        // depends on AI settings appear/disappear without waiting for the next cooldown cycle.
        let tip_model_handle_for_ai = tip_model_handle.clone();
        ctx.subscribe_to_model(&AISettings::handle(ctx), move |_, _, ctx| {
            tip_model_handle_for_ai.update(ctx, |model, ctx| {
                model.revalidate_tips(ctx);
            });
        });
        // Revalidate when any keybinding changes so tips with `<keybinding>`
        // placeholders are hidden/shown when the referenced binding is cleared
        // or reassigned.
        ctx.subscribe_to_model(&KeybindingChangedNotifier::handle(ctx), move |_, _, ctx| {
            tip_model_handle.update(ctx, |model, ctx| {
                model.revalidate_tips(ctx);
            });
        });
    }

    timer.mark_interval_end("SINGLETON_MODELS_REGISTERED");

    ctx.add_singleton_model(move |_| timer);

    let is_ssh_tmux_wrapper_enabled = ctx
        .private_user_preferences()
        .read_value("SshTmuxWrapperOverride")
        .ok()
        .flatten()
        .and_then(|s| s.parse().ok());

    if let Some(is_ssh_tmux_wrapper_enabled) = is_ssh_tmux_wrapper_enabled {
        FeatureFlag::SSHTmuxWrapper.set_user_preference(is_ssh_tmux_wrapper_enabled);
    }

    ctx.add_singleton_model(|ctx| AIExecutionProfilesModel::new(launch_mode, ctx));

    ctx.add_singleton_model(DefaultTerminal::new);

    ctx.add_singleton_model(|ctx| {
        let should_restore_indices = launch_mode.supports_indexing() && false; // UserWorkspaces::as_ref(ctx).is_codebase_context_enabled(ctx);
        let indices_to_restore = if should_restore_indices {
            persisted_workspaces.clone()
        } else {
            vec![]
        };

        let codebase_limits = AIRequestUsageModel::as_ref(ctx).codebase_context_limits();
        let codebase_index_config = CodebaseIndexManagerConfig::new(
            indices_to_restore,
            codebase_limits.max_indices_allowed,
            codebase_limits.max_files_per_repo,
            codebase_limits.embedding_generation_batch_size,
            server_api_provider.as_ref(ctx).get(),
            launch_mode.supports_indexing(),
        );

        CodebaseIndexManager::new_with_config(codebase_index_config, ctx)
    });

    ctx.add_singleton_model(|ctx| {
        ProjectContextModel::new_from_persisted(persisted_project_rules, ctx)
    });

    // Index global rules (e.g. ~/.agents/AGENTS.md) on a background task so
    // they are available to subsequent agent queries.
    ProjectContextModel::handle(ctx).update(ctx, |me, ctx| me.index_global_rules(ctx));

    ctx.add_singleton_model(|ctx| {
        PersistedWorkspace::new(
            persisted_workspaces,
            workspace_language_servers,
            persistence_writer.sender(),
            ctx,
        )
    });
    ctx.add_singleton_model(move |_| persistence_writer);

    ctx.add_singleton_model(input_classifier::InputClassifierModel::new);

    ctx.add_singleton_model(move |_| IgnoredSuggestionsModel::new(persisted_ignored_suggestions));

    // When running natively, add the http server singleton to the application.
    #[cfg(not(target_family = "wasm"))]
    ctx.add_singleton_model(move |ctx| {
        let routers = vec![
            app_installation_detection::make_router(),
            profiling::make_router(),
        ];
        http_server::HttpServer::new(routers, ctx)
    });

    // Start Telegram bot if token is configured
    start_telegram_bot_if_configured(ctx);

    app_state
}

/// Start Telegram bot if token is configured in settings
#[cfg(feature = "openbot")]
fn start_telegram_bot_if_configured(ctx: &mut panelui::AppContext) {
    use crate::bot::{BotConfig, BotPlatform, TelegramBot};

    let token = std::env::var("TELEGRAM_BOT_TOKEN")
        .ok()
        .filter(|t| !t.trim().is_empty());

    if let Some(token) = token {
        log::info!("Starting Telegram bot with configured token...");

        let config = BotConfig {
            platform: BotPlatform::Telegram,
            token,
            allowed_groups: vec![],
            admin_users: vec![],
            enabled: true,
            polling_interval: 1,
        };

        let mut bot = TelegramBot::new(config);

        ctx.background_executor()
            .spawn(async move {
                if let Err(e) = bot.start().await {
                    log::error!("Failed to start Telegram bot: {e:#}");
                }
            })
            .detach();

        log::info!("Telegram bot startup initiated");
    } else {
        log::debug!("Telegram bot not started - set TELEGRAM_BOT_TOKEN environment variable");
    }
}

#[cfg(not(feature = "openbot"))]
fn start_telegram_bot_if_configured(_ctx: &mut panelui::AppContext) {
    log::debug!("OpenBot feature disabled - enable with --features openbot");
}

pub(crate) fn app_callbacks(is_integration_test: bool) -> panelui::platform::AppCallbacks {
    panelui::platform::AppCallbacks {
        on_internet_reachability_changed: Some(Box::new(move |reachable, ctx| {
            NetworkStatus::handle(ctx)
                .update(ctx, move |me, ctx| me.reachability_changed(reachable, ctx));
        })),
        on_become_active: Some(Box::new(move |ctx| {
            let auth_state = AuthStateProvider::as_ref(ctx).get();
            ctx.record_app_focus(
                auth_state.user_id().map(|uid| uid.as_string()),
                auth_state.anonymous_id(),
            );
            // 回到前台 = 终端重新"开着"，状态载体交回页签，岛要立刻让位。
            ai::session_island::SessionIslandController::handle(ctx)
                .update(ctx, |island, ctx| island.on_app_focus_changed(ctx));
        })),
        on_screen_changed: Some(Box::new(move |ctx| {
            ctx.dispatch_global_action(
                "root_view:move_quake_mode_window_from_screen_change",
                &KeysSettings::as_ref(ctx)
                    .quake_mode_settings
                    .value()
                    .clone(),
            );

            ai::session_island::SessionIslandController::handle(ctx)
                .update(ctx, |island, ctx| island.on_display_changed(ctx));

            let new_display_count = ctx.windows().display_count();
            DisplayCount::handle(ctx).update(ctx, |display_count, ctx| {
                display_count.0 = new_display_count;
                ctx.notify();
            });
        })),
        on_cpu_awakened: Some(Box::new(move |ctx| {
            SystemStats::handle(ctx).update(ctx, move |system, ctx| {
                log::info!("System has returned from sleep");
                system.dispatch_cpu_was_awakened(ctx);
            });
            ai::session_island::SessionIslandController::handle(ctx)
                .update(ctx, |island, ctx| island.on_display_changed(ctx));
        })),
        on_cpu_will_sleep: Some(Box::new(move |ctx| {
            SystemStats::handle(ctx).update(ctx, move |system, ctx| {
                log::info!("System is going to sleep...");
                system.dispatch_cpu_will_sleep(ctx);
            });
        })),
        on_resigned_active: Some(Box::new(move |ctx| {
            let active_window_id = ctx.windows().active_window();
            let update_quake_mode_arg = UpdateQuakeModeEventArg { active_window_id };

            ctx.dispatch_global_action("root_view:update_quake_mode_state", &update_quake_mode_arg);

            let auth_state = AuthStateProvider::as_ref(ctx).get();
            ctx.record_app_blur(
                auth_state.user_id().map(|uid| uid.as_string()),
                auth_state.anonymous_id(),
            );
            // 切走 = 用户不在终端里了，正是需要岛的场景（是否真出现还要过去抖判定）。
            ai::session_island::SessionIslandController::handle(ctx)
                .update(ctx, |island, ctx| island.on_app_focus_changed(ctx));
        })),
        on_will_terminate: Some(Box::new(move |ctx| {
            NotebookManager::handle(ctx).update(ctx, |manager, ctx| {
                // Notebooks are only saved periodically, so ensure that any pending changes have
                // been sent to the writer thread before terminating.
                manager.close_notebooks(ctx);
            });

            // Save all terminal working directories to PersistedWorkspace before terminating,
            // so the "Recent Workspaces" dropdown shows them on next launch.
            let working_dirs = ai::persisted_workspace::all_working_directories(ctx);
            PersistedWorkspace::handle(ctx).update(ctx, |persisted, _ctx| {
                for directory in working_dirs {
                    persisted.ensure_workspace_for_path(&directory);
                }
            });

            PersistenceWriter::handle(ctx).update(ctx, |writer, _ctx| {
                writer.terminate();
            });

            let auth_state = AuthStateProvider::as_ref(ctx).get();
            ctx.try_record_daily_app_focus_duration(
                auth_state.user_id().map(|uid| uid.as_string()),
                auth_state.anonymous_id(),
            );
            // Telemetry has been disabled - skip telemetry flush

            // Shutdown all LSP servers gracefully before app termination
            lsp::LspManagerModel::handle(ctx).update(ctx, |manager, ctx| {
                manager.terminate(ctx);
            });

            // We want to tear down the terminal server before app termination,
            // to ensure we're not running any extra Panel processes.
            // Additionally, this must occur after terminating the persistence writer,
            // so we don't keep track of the fact that the shell sessions terminated.
            #[cfg(feature = "local_tty")]
            terminal::local_tty::spawner::PtySpawner::handle(ctx).update(ctx, |pty_spawner, _| {
                pty_spawner.prepare_for_app_termination();
            });

            #[cfg(all(feature = "local_tty", windows))]
            terminal::local_tty::shutdown_all_pty_event_loops(ctx);

            // Tear down app services before spawning the new process, to
            // ensure that the new process doesn't find the old process while
            // attempting to enforce our single-instance policy on Linux.
            app_services::teardown(ctx);

            // Tear down any application profilers that are running, writing
            // results to disk.
            profiling::teardown();

            #[cfg(enable_crash_recovery)]
            crash_recovery::CrashRecovery::handle(ctx).update(ctx, |crash_recovery, _ctx| {
                crash_recovery.teardown();
            });
        })),
        on_should_close_window: Some(Box::new(move |window_id, ctx| {
            let general_settings = GeneralSettings::as_ref(ctx);
            // On Linux or Windows, if we're about to close the final window, we should quit the app instead.
            // On Mac, we do this conditionally based on a user setting.
            let quit_on_last_window_closed =
                cfg!(any(target_os = "linux", target_os = "freebsd", windows))
                    || *general_settings.quit_on_last_window_closed;
            if ctx.window_ids().count() == 1 && quit_on_last_window_closed {
                log::info!("No windows left, terminating app");
                ctx.terminate_app(TerminationMode::Cancellable, None);
                return ApproveTerminateResult::Cancel;
            }

            let summary = UnsavedStateSummary::for_window(window_id, ctx);

            // Don't show dialog on integration test. Machine can't press buttons.
            if !is_integration_test && summary.should_display_warning(ctx) {
                let shown = summary
                    .dialog()
                    .on_confirm(move |ctx| {
                        ctx.windows()
                            .close_window(window_id, TerminationMode::ForceTerminate);
                    })
                    .on_cancel(move |ctx| {
                        on_close_window_cancelled(window_id, false, ctx);
                    })
                    .on_show_processes(move |ctx| {
                        on_close_window_cancelled(window_id, true, ctx);
                    })
                    .show(ctx);
                if shown {
                    ApproveTerminateResult::Cancel
                } else {
                    ApproveTerminateResult::Terminate
                }
            } else {
                ApproveTerminateResult::Terminate
            }
        })),
        on_should_terminate_app: Some(Box::new(move |ctx| {
            let summary = UnsavedStateSummary::for_app(ctx);
            // Don't show dialog on integration test. Machine can't press buttons.
            if !is_integration_test && summary.should_display_warning(ctx) {
                let shown = summary
                    .dialog()
                    .on_confirm(|ctx| ctx.terminate_app(TerminationMode::ForceTerminate, None))
                    .on_show_processes(|ctx| on_close_app_cancelled(true, ctx))
                    .on_cancel(|ctx| on_close_app_cancelled(false, ctx))
                    .show(ctx);
                if shown {
                    return ApproveTerminateResult::Cancel;
                }
            }

            ApproveTerminateResult::Terminate
        })),
        on_disable_warning_modal: Some(Box::new(move |ctx| {
            GeneralSettings::handle(ctx).update(ctx, |general_settings, ctx| {
                report_if_error!(general_settings
                    .show_warning_before_quitting
                    .toggle_and_save_value(ctx));
            });
        })),
        on_notification_clicked: Some(Box::new(move |notification_response, ctx| {
            if let Some(notification_data) = notification_response.data() {
                let context: serde_json::Result<NotificationContext> =
                    serde_json::from_str(notification_data);
                if let Ok(NotificationContext::BlockOrigin {
                    window_id,
                    pane_group_id,
                    pane_id,
                }) = context
                {
                    // Ensure the window ID exists, if so dispatch an action to focus
                    // the correct pane.
                    if ctx.window_ids().contains(&window_id) {
                        if let Some(root_view_id) = ctx.root_view_id(window_id) {
                            ctx.dispatch_action(
                                window_id,
                                &[root_view_id],
                                "root_view:handle_notification_click",
                                &PaneViewLocator {
                                    pane_group_id,
                                    pane_id,
                                },
                                log::Level::Info,
                            );
                        }
                    }
                }
            }
        })),
        on_new_window_requested: Some(Box::new(move |ctx| {
            // This one is called when the app is requested to open a new window,
            // e.g. clicking on the Dock icon. It is NOT called from the New Window
            // menu item.
            App::record_last_active_timestamp();
            ctx.dispatch_global_action("root_view:open_new", &());
            ctx.dispatch_global_action("workspace:save_app", &());
        })),
        on_open_urls: Some(Box::new(move |urls, ctx| {
            for url in &urls {
                let parsed_url = Url::parse(url);
                match parsed_url {
                    Ok(url) => uri::handle_incoming_uri(&url, ctx),
                    Err(e) => log::warn!("Unable to parse received url: {e}"),
                }
            }
        })),
        on_os_appearance_changed: Some(Box::new(move |ctx| {
            AppearanceManager::handle(ctx).update(ctx, |appearance_manager, ctx| {
                appearance_manager.refresh_theme_state(ctx);
            });
        })),
        on_active_window_changed: Some(Box::new(move |ctx| {
            let windowing_model = ctx.windows();
            let active_window_id = windowing_model.active_window();
            let key_window_is_modal_panel = windowing_model.key_window_is_modal_panel();

            if !key_window_is_modal_panel {
                let update_quake_mode_arg = UpdateQuakeModeEventArg { active_window_id };
                ctx.dispatch_global_action(
                    "root_view:update_quake_mode_state",
                    &update_quake_mode_arg,
                );
            }

            if let Some(active_window_id) = active_window_id {
                OneTimeModalModel::handle(ctx).update(ctx, |model, ctx| {
                    model.update_target_window_id(active_window_id, ctx);
                });
            }

            // 最小化 / deminiaturize 都会改焦点窗口，所以这条回调是岛「该出现 / 该让位」
            // 的即时触发源之一，不等 2s 轮询。
            ai::session_island::SessionIslandController::handle(ctx)
                .update(ctx, |island, ctx| island.on_app_focus_changed(ctx));

            ctx.dispatch_global_action("workspace:save_app", &());
        })),
        on_window_will_close: Some(Box::new(move |closed_window_data, ctx| {
            if ctx.windows().stage() == ApplicationStage::Terminating {
                return;
            }

            if let Some(window_data) = closed_window_data {
                UndoCloseStack::handle(ctx).update(ctx, |stack, ctx| {
                    stack.handle_window_closed(window_data, ctx);
                });
            }
            ctx.dispatch_global_action("workspace:save_app", &());
        })),
        on_window_moved: Some(Box::new(move |ctx| {
            ctx.dispatch_global_action("workspace:save_app", &());
        })),
        on_window_resized: Some(Box::new(move |ctx| {
            ctx.dispatch_global_action("workspace:save_app", &());
        })),
        ..Default::default()
    }
}

fn on_close_app_cancelled(_open_navigation_palette: bool, _ctx: &mut AppContext) {
    // RunningSessionSummary disabled
}

fn on_close_window_cancelled(
    _window_id: WindowId,
    _open_navigation_palette: bool,
    _ctx: &mut AppContext,
) {
    // RunningSessionSummary disabled
}

fn is_cloud_agent_web_home_launch_url(url: &Url) -> bool {
    url.scheme() == ChannelState::url_scheme()
        && url.host_str() == Some("action")
        && url.path() == "/new_cloud_agent_conversation"
        && url
            .query_pairs()
            .any(|(key, value)| key == "source" && value == "web_home")
}
fn launch(ctx: &mut panelui::AppContext, app_state: Option<AppState>, launch_mode: LaunchMode) {
    IntervalTimer::handle(ctx).update(ctx, |timer, _ctx| {
        timer.mark_interval_end("APP_LAUNCHED");
    });

    #[cfg(not(test))]
    keyboard::load_custom_keybindings(ctx);

    IntervalTimer::handle(ctx).update(ctx, |timer, _ctx| {
        timer.mark_interval_end("KEYBINDINGS_LOADED");
    });

    // For now, we only specify application-level fallback fonts on web.
    #[cfg(target_family = "wasm")]
    ctx.set_fallback_font_fn(font_fallback::fallback_font_fn);

    match launch_mode {
        LaunchMode::App { .. } | LaunchMode::Test { .. } => {
            let should_skip_restore = launch_mode
                .args()
                .urls
                .iter()
                .any(is_cloud_agent_web_home_launch_url)
                || true;
            let app_state = if should_skip_restore { None } else { app_state };
            // Attempt to restore windows from the persisted application state.
            let arg = OpenFromRestoredArg { app_state };
            ctx.dispatch_global_action("root_view:open_from_restored", &arg);

            // Process any URLs that were provided on the command line (which may be
            // file:// URLs or ones using our custom URL scheme).
            for url in launch_mode.args().urls.iter() {
                uri::handle_incoming_uri(url, ctx);
            }

            // If, after session restoration and command-line argument handling, we
            // haven't opened any windows, open a new window.
            if ctx.window_ids().count() == 0 {
                ctx.dispatch_global_action("root_view:open_new", &());
            }

            IntervalTimer::handle(ctx).update(ctx, |timer, _| {
                timer.mark_interval_end("WINDOWS_CREATED");
            });

            // Panel (OMJF-00000 P3b): 主窗口建好后做一次岛同步——此时 add_window 安全，
            // 若有可信 agent 活动会话且存在硬件刘海，岛会出现在刘海处；否则保持隐藏。
            ai::session_island::SessionIslandController::sync_initial(ctx);

            // Panel OMJF-11111: 本地模式不注册系统登录项
            {
                use crate::login_item::maybe_register_app_as_login_item;
                use crate::terminal::general_settings::GeneralSettingsChangedEvent;
                // Note that we put this here because it depends on settings already having been initialized.
                ctx.subscribe_to_model(&GeneralSettings::handle(ctx), |_, event, ctx| {
                    if matches!(event, GeneralSettingsChangedEvent::LoginItem { .. }) {
                        maybe_register_app_as_login_item(ctx);
                    }
                });
                maybe_register_app_as_login_item(ctx);
            }
        }
        #[cfg_attr(target_family = "wasm", allow(unused_variables))]
        LaunchMode::CommandLine {
            command,
            global_options,
            ..
        } => {
            cfg_if::cfg_if! {
                if #[cfg(target_family = "wasm")] {
                    panic!("Cannot execute CLI command {command:?} on the web");
                } else {
                    if let Err(err) = crate::ai::agent_sdk::run(ctx, command.clone(), global_options.clone()) {
                        eprintln!("{err:#}");
                        report_error!(err);
                        std::process::exit(1);
                    }
                }
            }
        }
    }
}

/// Initializes the logger before running tests.
///
/// The `ctor` attribute here means that this runs BEFORE main(), whenever the
/// binary is executed. For this reason, we need to ensure that this function
/// only exists within unit test code. Production bundles and integration tests
/// also initialize the logging system, and initializing it twice causes a panic.
///
/// Additionally, we must not write anything to stdout in this function, as it
/// can interfere with test harnesses collecting the set of tests to run. (This
/// is why we're not simply calling the init() function above.)
#[ctor::ctor]
#[cfg(test)]
fn init_logging_for_unit_tests_glue() {
    // Initialize terminal-friendly logging for tests from the shared logger crate.
    panel_logging::init_logging_for_unit_tests();
}

// ---------------------------------------------------------------------------
// OMJF-00000：headless GUI 验收驱动（`--bin gui_drive --features gui_drive`）
// 的唯一生产入口。本分支是它的原产地（579b6fb62 起）；master 侧 84cf7dd77
// 移植的是同一层的子集（无名单/群/角色/任务板/右栏双标签那套 UI 的 probe）。
// 合并口径：**两侧取并集**——本分支既有面全部保留，master 新增的「三处修复
// 验收面」整块接在后面，不用 -X ours/theirs 单方面覆盖。
// ---------------------------------------------------------------------------
pub mod gui_drive_probe {
    use crate::code::file_tree::FileTreeView;
    use crate::pane_group::WorkingDirectoriesModel;
    use crate::workspace::view::left_panel::{LeftPanelAction, LeftPanelView, ToolPanelView};
    use crate::workspace::view::right_panel::{
        RightPanelAction, RightPanelActiveView, RightPanelView,
    };
    use crate::{GlobalResourceHandles, GlobalResourceHandlesProvider};
    use panelui::{AppContext, EntityId, ModelHandle, TypedActionView, ViewHandle, WindowId};

    /// 驱动步骤直接使用的动作/视图类型（模块本身保持 pub(crate)，零扩散）。
    pub type LeftAction = LeftPanelAction;
    pub type LeftActiveView = ToolPanelView;
    pub type RightAction = RightPanelAction;
    pub type RightActiveView = RightPanelActiveView;

    /// headless 驱动的最小单例注册（镜像 initialize_app 的 settings 前置项；
    /// 仅注册模型，不触碰 auth/telemetry/网络等重初始化）。
    pub fn init_probe_singletons(ctx: &mut AppContext) {
        use std::sync::Arc;

        ctx.add_singleton_model(crate::panel_managed_paths_watcher::PanelManagedPathsWatcher::new);
        ctx.add_singleton_model(crate::user_config::PanelConfig::new);
        ctx.add_singleton_model(|_ctx| settings::manager::SettingsManager::default());
        ctx.add_singleton_model(|_ctx| crate::terminal::resizable_data::ResizableData::default());
        // `SettingsView::new` 会 eager 构造 `EnvironmentsPageView` → `UpdateEnvironmentForm::new`，
        // 后者订阅 `GitHubAuthNotifier` 单例（initialize_app 在 lib.rs:1354 登记）。
        // 驱动不跑 initialize_app，缺这一条就会在 `add_window(Workspace::new)` 里 panic。
        ctx.add_singleton_model(|_| {
            crate::ai::ambient_agent_types::github_auth_notifier::GitHubAuthNotifier::new()
        });
        ctx.add_singleton_model(|_| crate::network::NetworkStatus::new());
        ctx.add_singleton_model(|_| {
            crate::settings_view::keybindings::KeybindingChangedNotifier::new()
        });
        // 驱动环境走已登出的真实 initialize 路径（不发网络请求）。
        let auth_state = Arc::new(crate::auth::auth_state::AuthState::initialize(ctx, None));
        let server_api_provider = ctx.add_singleton_model({
            let auth_state = auth_state.clone();
            move |_ctx| crate::server::server_api::ServerApiProvider::new(auth_state, None, _ctx)
        });
        ctx.add_singleton_model(move |_ctx| {
            crate::auth::AuthStateProvider::new(auth_state.clone())
        });
        ctx.add_singleton_model({
            let server_api = server_api_provider.as_ref(ctx).get();
            let auth_client = server_api_provider.as_ref(ctx).get_auth_client();
            move |ctx: &mut panelui::ModelContext<_>| {
                crate::auth::auth_manager::AuthManager::new(
                    server_api.clone(),
                    auth_client.clone(),
                    ctx,
                )
            }
        });
        ctx.add_singleton_model(|_ctx| crate::gpu_state::GPUState::new());
        let display_count = ctx.windows().display_count();
        ctx.add_singleton_model(move |_| crate::settings_view::DisplayCount(display_count));
        // DefaultTerminal 构造订阅 WindowManager（headless 平台后端已登记）。
        ctx.add_singleton_model(crate::default_terminal::DefaultTerminal::new);
        ctx.add_singleton_model(|_ctx| crate::local_storage_types::UserWorkspaces::default());
        // ApiKeyManager 读安全存储（真实初始化同样用 noop，避免 keychain 弹窗）。
        panelui_extras::secure_storage::register_noop(
            &panel_core::channel::ChannelState::data_domain(),
            ctx,
        );
        // AIExecutionProfilesModel 构造读 CloudModel；probe 未跑 settings::init，无事件线程，sender 传 None。
        ctx.add_singleton_model(move |_ctx| {
            crate::local_storage_types::CloudModel::new(None, vec![], None)
        });
        // FileSearchModel 构造依赖 RepoMetadataModel 单例，注册顺序有向。
        ctx.add_singleton_model(|_ctx| {
            repo_metadata::repositories::DetectedRepositories::default()
        });
        ctx.add_singleton_model(repo_metadata::RepoMetadataModel::new);
        // 设置组单例（SessionSettings 等）必须先于 Prompt / LocalShellState / FileBasedMCPManager。
        crate::settings::register_all_settings(ctx);
        // PrivacyPageView 读 PrivacySettings 单例（真实 app 在 initialize 早期登记）。
        crate::settings::PrivacySettings::register_singleton(ctx);
        ctx.add_singleton_model(crate::ai::blocklist::BlocklistAIPermissions::new);
        // CodeSettingsPageView 构造读 LspManagerModel（真实 app 经 lsp::init 登记）。
        ctx.add_singleton_model(|_| lsp::LspManagerModel::new());
        #[cfg(all(not(target_family = "wasm"), feature = "local_tty"))]
        {
            ctx.add_singleton_model(crate::terminal::available_shells::AvailableShells::new);
            ctx.add_singleton_model(crate::terminal::local_shell::LocalShellState::new);
            ctx.add_singleton_model(crate::system::SystemInfo::new);
        }
        // AIExecutionProfilesModel 构造订阅 TemplatableMCPServerManager（镜像 initialize_app 的 MCP 链）。
        ctx.add_singleton_model(|ctx| {
            panel_core::execution_mode::AppExecutionMode::new(
                panel_core::execution_mode::ExecutionMode::App,
                false,
                ctx,
            )
        });
        ctx.add_singleton_model(repo_metadata::watcher::DirectoryWatcher::new);
        if let Some(home_dir) = dirs::home_dir() {
            ctx.add_singleton_model(|ctx| watcher::HomeDirectoryWatcher::new(home_dir, ctx));
        }
        ctx.add_singleton_model(crate::ai::mcp::file_mcp_watcher::FileMCPWatcher::new);
        ctx.add_singleton_model(crate::ai::mcp::file_based_manager::FileBasedMCPManager::new);
        ctx.add_singleton_model(|ctx| {
            crate::ai::mcp::TemplatableMCPServerManager::new(Default::default(), vec![], &[], ctx)
        });
        ctx.add_singleton_model(crate::ai::mcp::gallery::MCPGalleryManager::new);
        ctx.add_singleton_model(|_| crate::settings_view::pane_manager::SettingsPaneManager::new());
        ctx.add_singleton_model(|_| crate::ai::facts::manager::AIFactManager::new());
        ctx.add_singleton_model(|_| {
            crate::terminal::cli_agent_sessions::CLIAgentSessionsModel::new()
        });
        // 群能力单例走与生产 initialize_app 同一个入口，两侧不再各写一份。
        // （必须带 `crate::`：这里是 gui_drive_probe 子模块，根模块的私有项不在作用域内。
        // 不带时 `cargo build` 报 E0425，实测踩过。）
        crate::register_agent_group_singletons(ctx);
        ctx.add_singleton_model(crate::ai::agent_conversations_model::AgentConversationsModel::new);
        ctx.add_singleton_model(crate::ai::harness_availability::HarnessAvailabilityModel::new);
        // 持久化子系统（agent 历史链 / PersistedWorkspace / ProjectContextModel 消费其数据）。
        let (mut sqlite_data, writer_handles) =
            crate::persistence::initialize(ctx, crate::persistence::PersistenceScope::App);
        let command_history_for_model = sqlite_data
            .as_mut()
            .map(|d| std::mem::take(&mut d.command_history))
            .unwrap_or_default();
        let ignored_suggestions_for_model = sqlite_data
            .as_mut()
            .map(|d| std::mem::take(&mut d.ignored_suggestions))
            .unwrap_or_default();
        let (persisted_queries, persisted_conversations) = sqlite_data
            .as_ref()
            .map(|d| (d.ai_queries.clone(), d.multi_agent_conversations.clone()))
            .unwrap_or_default();
        // agent 历史链（BlocklistAIHistoryModel 及订阅它的队列/恢复模型）。
        let conversations_for_history = persisted_conversations.clone();
        ctx.add_singleton_model(move |_ctx| {
            crate::ai::blocklist::BlocklistAIHistoryModel::new(
                persisted_queries.clone(),
                &conversations_for_history,
            )
        });
        ctx.add_singleton_model(crate::ai::blocklist::QueuedQueryModel::new);
        ctx.add_singleton_model(crate::ai::agent_status::AgentTabLatchModel::new);
        ctx.add_singleton_model(|ctx| {
            crate::ai::blocklist::agent_view::orchestration_pill_bar_model::OrchestrationPillBarModel::new(
                Default::default(),
                ctx,
            )
        });
        ctx.add_singleton_model(|_| {
            crate::ai::active_agent_views_model::ActiveAgentViewsModel::new()
        });
        // U5 提议闸：编排服务（S18b 腿走真 send_message 链）。镜像 initialize_app 的
        // 注册序——订阅历史模型，必须在其之后。
        ctx.add_singleton_model(
            crate::ai::blocklist::orchestration_events::OrchestrationEventService::new,
        );
        ctx.add_singleton_model(|_| crate::workspace::ActiveSession::default());
        ctx.add_singleton_model(|_| crate::workspace::ToastStack);
        ctx.add_singleton_model(crate::undo_close::UndoCloseStack::new);
        ctx.add_singleton_model(|_ctx| crate::workspace::sync_inputs::SyncedInputState::new());
        ctx.add_singleton_model(|_| crate::workspace::WorkspaceRegistry::new());
        ctx.add_singleton_model(crate::terminal::keys::TerminalKeybindings::new);
        ctx.add_singleton_model(|_| {
            crate::workspace::cross_window_tab_drag::CrossWindowTabDrag::new()
        });
        #[cfg(feature = "local_tty")]
        {
            // 驱动不 spawn PTY：用 server=None 的测试构造，避免真实 terminal server 子进程。
            ctx.add_singleton_model(move |_ctx| {
                crate::terminal::local_tty::spawner::PtySpawner::new_for_test()
            });
        }
        ctx.add_singleton_model(crate::workspace::OneTimeModalModel::new);
        ctx.add_singleton_model(crate::workflows::local_workflows::LocalWorkflows::new);
        ctx.add_singleton_model(crate::ai::document::ai_document_model::AIDocumentModel::new);
        ctx.add_singleton_model(crate::ai::skills::SkillManager::new);
        ctx.add_singleton_model(|ctx| {
            crate::ai::agent_tips::AITipModel::<crate::ai::AgentTip>::new_for_agent_tips(ctx)
        });
        ctx.add_singleton_model(|ctx| {
            crate::ai::outline::RepoOutlines::new_with_indexing_enabled(false, ctx)
        });
        ctx.add_singleton_model(move |_ctx| {
            crate::terminal::history::History::new(command_history_for_model)
        });
        ctx.add_singleton_model(move |_ctx| {
            crate::suggestions::ignored_suggestions_model::IgnoredSuggestionsModel::new(
                ignored_suggestions_for_model,
            )
        });
        ctx.add_singleton_model(crate::ai::agent_management::AgentNotificationsModel::new);
        ctx.add_singleton_model(move |_ctx| {
            crate::ai::restored_conversations::RestoredAgentConversations::new(
                persisted_conversations.clone(),
            )
        });
        ctx.add_singleton_model(|_ctx| {
            crate::ai::execution_profiles::profiles::AIExecutionProfilesModel::new(
                &crate::LaunchMode::Test {
                    driver: Box::new(None),
                    is_integration_test: false,
                },
                _ctx,
            )
        });
        // ApiKeyManager 构造可能读 UserWorkspaces 单例，用注册闭包延迟构造。
        ctx.add_singleton_model(|ctx| ::ai::api_keys::ApiKeyManager::new(ctx));
        ctx.add_singleton_model(crate::ai::llms::LLMPreferences::new);
        crate::appearance::register(ctx);
        ctx.add_singleton_model(crate::context_chips::prompt::Prompt::new);
        // FileSearchModel 构造依赖 RepoMetadataModel 单例，注册顺序有向。
        ctx.add_singleton_model(crate::search::files::model::FileSearchModel::new);
        // Workspace 根视图链上的 AI 索引相关单例（镜像 initialize_app 的构造式）。
        let usage_model = ctx.add_singleton_model({
            let ai_client = server_api_provider.as_ref(ctx).get_ai_client();
            move |ctx: &mut panelui::ModelContext<_>| {
                crate::ai::request_usage_model::AIRequestUsageModel::new(ai_client.clone(), ctx)
            }
        });
        ctx.add_singleton_model({
            let server_api = server_api_provider.as_ref(ctx).get();
            let limits = usage_model.as_ref(ctx).codebase_context_limits();
            move |ctx: &mut panelui::ModelContext<_>| {
                let config = ai::index::full_source_code_embedding::manager::CodebaseIndexManagerConfig::new(
                    vec![],
                    limits.max_indices_allowed,
                    limits.max_files_per_repo,
                    limits.embedding_generation_batch_size,
                    server_api.clone(),
                    true,
                );
                ai::index::full_source_code_embedding::manager::CodebaseIndexManager::new_with_config(
                    config, ctx,
                )
            }
        });
        // PersistedWorkspace / ProjectContextModel（Workspace 根视图直接消费）。
        let project_rules: Vec<::ai::project_context::model::ProjectRulePath> = sqlite_data
            .as_ref()
            .map(|d| d.project_rules.clone())
            .unwrap_or_default();
        let persisted_workspaces: Vec<::ai::workspace::WorkspaceMetadata> = sqlite_data
            .as_ref()
            .map(|d| d.codebase_indices.clone())
            .unwrap_or_default();
        let workspace_language_servers = sqlite_data
            .as_ref()
            .map(|d| d.workspace_language_servers.clone())
            .unwrap_or_default();
        drop(sqlite_data);
        ctx.add_singleton_model(move |ctx| {
            ::ai::project_context::model::ProjectContextModel::new_from_persisted(
                project_rules.clone(),
                ctx,
            )
        });
        ctx.add_singleton_model(move |ctx| {
            crate::ai::persisted_workspace::PersistedWorkspace::new(
                persisted_workspaces.clone(),
                workspace_language_servers.clone(),
                None,
                ctx,
            )
        });
        ctx.add_singleton_model(move |_| {
            crate::persistence::PersistenceWriter::new(writer_handles)
        });
    }

    /// Workspace::new 需要的资源句柄（镜像 lib.rs 初始化时的构造）。
    pub fn global_resource_handles(ctx: &mut AppContext) -> GlobalResourceHandles {
        let tips_handle = ctx.add_model(|_| crate::welcome_tips::TipsCompleted::default());
        let banner_handle = ctx.add_model(|_| crate::banner::BannerState::default());
        let handles = GlobalResourceHandles {
            model_event_sender: None,
            tips_completed: tips_handle,
            user_default_shell_unsupported_banner_model_handle: banner_handle,
            settings_file_error: None,
        };
        let provider = GlobalResourceHandlesProvider::new(handles.clone());
        ctx.add_singleton_model(move |_ctx| provider);
        handles
    }

    fn left_panel_view(ctx: &AppContext, window_id: WindowId) -> Option<ViewHandle<LeftPanelView>> {
        ctx.views_of_type(window_id)?.into_iter().next()
    }

    /// 驱动专用：把 pending effects（含面板 emit 的 LeftPanelEvent）冲刷到订阅者。
    /// 真实点击链里 dispatch 收尾会调 flush_effects；headless 探针嵌套 update 时
    /// pending_flushes 被抬回 >0，门控断裂导致事件滞留——改用测试面强制排空，
    /// 投递语义与真实链一致（同一 subscriptions / emit_event 总线）。
    fn flush_effects(ctx: &mut AppContext, _window_id: WindowId) {
        ctx.force_drain_effects_for_probe();
    }

    fn right_panel_view(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<ViewHandle<RightPanelView>> {
        ctx.views_of_type(window_id)?.into_iter().next()
    }

    pub fn left_panel_active(ctx: &AppContext, window_id: WindowId) -> Option<ToolPanelView> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.active_view()))
    }

    /// 与鼠标点击同一处理链：dispatch 后回读 active_view。
    pub fn left_panel_action(
        ctx: &mut AppContext,
        window_id: WindowId,
        action: LeftPanelAction,
    ) -> Option<ToolPanelView> {
        let lp = left_panel_view(ctx, window_id)?;
        // 嵌套 update（run_steps 在 ctx.update 内）时 pending_flushes>0，emit 的
        // 事件不会立即投递；显式 flush 让 LeftPanelEvent 走真实订阅链到达 Workspace。
        flush_effects(ctx, window_id);
        lp.update(ctx, move |lp, cx| {
            lp.handle_action_with_force_open(&action, false, cx)
        });
        flush_effects(ctx, window_id);
        // ctx.update 会 flush pending effects，把本次 emit 的 LeftPanelEvent
        // 真实投递给 Workspace 订阅者（与 responder-chain 同一事件总线）。
        Some(lp.read(ctx, |lp, _| lp.active_view()))
    }

    pub fn right_panel_active(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<RightPanelActiveView> {
        let rp = right_panel_view(ctx, window_id)?;
        Some(rp.read(ctx, |rp, _| rp.active_tab()))
    }

    /// 右栏是否已接线左栏工具排来源（布局指令：按钮归右侧）。
    pub fn right_panel_toolbelt_wired(ctx: &AppContext, window_id: WindowId) -> Option<bool> {
        let rp = right_panel_view(ctx, window_id)?;
        Some(rp.read(ctx, |rp, _| rp.has_left_panel_view()))
    }

    /// 左栏工具排按钮 tooltip（探测私有字段，验证目录按钮已移除）。
    pub fn left_toolbelt_labels(ctx: &AppContext, window_id: WindowId) -> Option<Vec<String>> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| {
            lp.toolbelt_buttons
                .iter()
                .map(|b| b.tooltip_text.clone())
                .collect()
        }))
    }

    /// U20b：右栏目录头行名单钮当前图标（开合方向断言；映射源与渲染共用）。
    #[doc(hidden)]
    pub fn probe_roster_toolbelt_icon(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<panel_core::ui::Icon> {
        let rp = right_panel_view(ctx, window_id)?;
        rp.read(ctx, |rp, app| rp.roster_toolbelt_icon_for_probe(app))
    }

    /// U20f：右栏对称侧开钮当前图标（开合方向断言；映射源与渲染共用）。
    #[doc(hidden)]
    pub fn probe_right_side_toggle_icon(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<panel_core::ui::Icon> {
        let rp = right_panel_view(ctx, window_id)?;
        rp.read(ctx, |rp, app| rp.side_toggle_icon_for_probe(app))
    }

    /// headless 驱动（U23b）：右栏开态真值回读（收起后锚点陈旧，判定走视图状态）。
    #[doc(hidden)]
    pub fn probe_right_panel_open(ctx: &AppContext, window_id: WindowId) -> Option<bool> {
        let rp = right_panel_view(ctx, window_id)?;
        rp.read(ctx, |rp, app| rp.is_right_panel_open_for_probe(app))
    }

    /// 设置订阅链触发视图重算（镜像 CodeSettings 事件处理），回读工具排标签。
    pub fn refresh_left_toolbelt_labels(
        ctx: &mut AppContext,
        window_id: WindowId,
    ) -> Option<Vec<String>> {
        let ws = ctx.root_view::<crate::workspace::Workspace>(window_id)?;
        ws.update(ctx, |w, cx| {
            w.update_left_panel_available_views(cx);
        });
        left_toolbelt_labels(ctx, window_id)
    }

    /// 右栏当前是否展开（pane_group.right_panel_open 真值）。
    pub fn right_panel_open(ctx: &AppContext, window_id: WindowId) -> Option<bool> {
        let ws = ctx.root_view::<crate::workspace::Workspace>(window_id)?;
        Some(ws.read(ctx, |w, cx| {
            w.active_tab_pane_group().as_ref(cx).right_panel_open
        }))
    }

    /// 左栏当前是否展开（右栏工具排按钮定向断言用）。
    pub fn left_panel_open(ctx: &AppContext, window_id: WindowId) -> Option<bool> {
        let ws = ctx.root_view::<crate::workspace::Workspace>(window_id)?;
        Some(ws.read(ctx, |w, cx| {
            w.active_tab_pane_group().as_ref(cx).left_panel_open
        }))
    }

    /// SessionRoleModel 当前绑定数与键列表（群行点击绑定回读用）。
    pub fn session_role_bindings(ctx: &AppContext) -> Option<(usize, Vec<String>)> {
        let models: Vec<panelui::ModelHandle<crate::ai::agent_group::bindings::SessionRoleModel>> =
            ctx.models_of_type();
        let model = models.into_iter().next()?;
        Some(model.read(ctx, |m, _| {
            (m.probe_binding_count(), m.probe_binding_keys())
        }))
    }

    /// headless 驱动（U10 S17）：种一条会话角色绑定 + 可选建角色档案，返回面板 id。
    /// key 走 `record` 真入口（与坐下/群绑定同一写路径），不绕过模型。
    #[doc(hidden)]
    pub fn seed_session_binding(
        ctx: &mut AppContext,
        window_id: WindowId,
        binding_key: &str,
        role_file: Option<(&str, &str)>,
    ) -> Option<panelui::EntityId> {
        use crate::ai::agent_group::bindings::SessionRoleModel;
        if let Some((name, description)) = role_file {
            let dir = crate::ai::agent_group::roles_dir();
            let _ = std::fs::create_dir_all(&dir);
            let role = panel_agent_group::Role::create(panel_agent_group::contract::NewRole {
                name: name.to_owned(),
                description: description.to_owned(),
                persona: "驱动造数：仅徽标链路验证".to_owned(),
                model: None,
                color: panel_agent_group::RoleColor::Blue,
                magpie_route: None,
                builtin: false,
            })
            .ok()?;
            let path = panel_agent_group::roles_file::write_role_file(&dir, &role).ok()?;
            // 记下路径供腿尾清理。
            ROLES_SEED.with(|p| *p.borrow_mut() = Some(path));
        }
        let tv = ctx
            .views_of_type::<crate::terminal::TerminalView>(window_id)?
            .into_iter()
            .next()?;
        let model: panelui::ModelHandle<SessionRoleModel> =
            ctx.models_of_type().into_iter().next()?;
        model.update(ctx, |m, _| m.record(tv.id(), Some(binding_key.to_owned())));
        Some(tv.id())
    }

    thread_local! {
        static ROLES_SEED: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
    }

    /// headless 驱动（U10 S17）：清理 seed 的角色档。
    #[doc(hidden)]
    pub fn clear_seeded_role_file() {
        ROLES_SEED.with(|p| {
            if let Some(path) = p.borrow_mut().take() {
                let _ = std::fs::remove_file(path);
            }
        });
    }

    /// headless 驱动（U10 S17）：改写某面板的绑定键（record 真入口，None=清除）。
    #[doc(hidden)]
    pub fn set_session_binding(
        ctx: &mut AppContext,
        terminal_view_id: panelui::EntityId,
        binding_key: Option<String>,
    ) -> bool {
        use crate::ai::agent_group::bindings::SessionRoleModel;
        let models: Vec<panelui::ModelHandle<SessionRoleModel>> = ctx.models_of_type();
        match models.into_iter().next() {
            Some(model) => {
                model.update(ctx, |m, _| m.record(terminal_view_id, binding_key));
                true
            }
            None => false,
        }
    }

    /// Drive the existing window's display and launch binding paths separately.
    #[doc(hidden)]
    pub fn probe_sidebar_binding_inheritance(
        ctx: &mut AppContext,
        terminal_view_id: EntityId,
    ) -> bool {
        use crate::ai::agent_group::bindings::SessionRoleModel;
        use panelui::SingletonEntity;
        SessionRoleModel::handle(ctx).update(ctx, |model, _| {
            model.record_display_binding(terminal_view_id, "验收群@proj".to_owned());
            let display_only = model.inheritable_role_for(terminal_view_id).is_none();
            model.record(terminal_view_id, Some("验收角色U10x".to_owned()));
            model.record_display_binding(terminal_view_id, "claude::座位角色".to_owned());
            let inherited = model.inheritable_role_for(terminal_view_id);
            let display = model.role_for(terminal_view_id);
            model.unbind(terminal_view_id);
            display_only
                && inherited.as_deref() == Some("验收角色U10x")
                && display.as_deref() == Some("claude::座位角色")
        })
    }

    /// headless 驱动（U10 S17）：某面板的详情徽标文案（与竖排详情同一判读函数）。
    #[doc(hidden)]
    pub fn probe_session_role_badge(
        ctx: &AppContext,
        terminal_view_id: panelui::EntityId,
    ) -> Option<String> {
        crate::workspace::view::vertical_tabs::probe_session_role_badge_text(terminal_view_id, ctx)
    }

    /// headless 驱动（U22）：某面板绑定角色档案的颜色下标（与页签徽标同一判读源）。
    #[doc(hidden)]
    pub fn probe_session_role_color_index(
        ctx: &AppContext,
        terminal_view_id: panelui::EntityId,
    ) -> Option<u8> {
        crate::workspace::view::vertical_tabs::probe_session_role_color_index(terminal_view_id, ctx)
    }

    /// headless 驱动（U23）：切换竖排/横排 tab 布局（真 setter，与 appearance
    /// 开关同一条 set_value 链），供双渲染路径一致性腿用。
    #[doc(hidden)]
    pub fn set_use_vertical_tabs_for_probe(ctx: &mut AppContext, value: bool) -> bool {
        use crate::workspace::tab_settings::TabSettings;
        use panelui::SingletonEntity as _;
        use settings::Setting as _;
        TabSettings::handle(ctx).update(ctx, |settings, cx| {
            settings.use_vertical_tabs.set_value(value, cx).is_ok()
        })
    }

    /// headless 驱动（U22b）：改写 header toolbar chip 配置并同步面板方位——
    /// 走真 setter（set_value，与 header_toolbar_editor 同款），供负例腿验证
    /// 「ToolsPanel∈right ⇒ 名单方位翻右」。返回 set_value 是否成功。
    #[doc(hidden)]
    pub fn set_chip_selection_for_probe(
        ctx: &mut AppContext,
        window_id: WindowId,
        selection: crate::workspace::tab_settings::HeaderToolbarChipSelection,
    ) -> bool {
        use crate::workspace::tab_settings::TabSettings;
        use panelui::SingletonEntity as _;
        use settings::Setting as _;
        let ok = TabSettings::handle(ctx).update(ctx, |settings, cx| {
            settings
                .header_toolbar_chip_selection
                .set_value(selection, cx)
                .is_ok()
        });
        if let Some(ws) = ctx.root_view::<crate::workspace::Workspace>(window_id) {
            ws.update(ctx, |w, cx| w.sync_panel_positions_for_probe(cx));
        }
        ok
    }

    /// headless 驱动（U11 S18）：种一个源会话——新会话 + server token 走真 setter 链。
    /// token 是 send_message 里 sender/roster 的同款机器货币；群反查按它命中成员键。
    #[doc(hidden)]
    pub fn seed_source_conversation(
        ctx: &mut AppContext,
        window_id: WindowId,
        token: &str,
    ) -> Option<crate::ai::agent::conversation::AIConversationId> {
        use crate::ai::blocklist::BlocklistAIHistoryModel;
        let tv = ctx
            .views_of_type::<crate::terminal::TerminalView>(window_id)?
            .into_iter()
            .next()?;
        let history: panelui::ModelHandle<BlocklistAIHistoryModel> =
            ctx.models_of_type().into_iter().next()?;
        let cid = history.update(ctx, |m, cx| {
            m.start_new_conversation(tv.id(), false, false, true, cx)
        });
        let ok = history.update(ctx, |m, _| {
            m.set_server_conversation_token_for_conversation(cid, token.to_owned())
        });
        if ok {
            Some(cid)
        } else {
            None
        }
    }

    /// headless 驱动（U11 S18）：直调 `strip_handoff_and_validate` 真函数体，
    /// 返回 (剥离后正文, Option<(目标token, 群名)>)。校验判定全在函数内，探针零复制。
    #[doc(hidden)]
    pub fn strip_handoff_probe(
        source: &crate::ai::agent::conversation::AIConversationId,
        body: &str,
        ctx: &AppContext,
    ) -> Option<(String, Option<(String, String)>)> {
        use crate::ai::blocklist::BlocklistAIHistoryModel;
        let history = ctx
            .models_of_type::<BlocklistAIHistoryModel>()
            .into_iter()
            .next()?;
        Some(history.read(ctx, |m, _| {
            crate::ai::blocklist::orchestration_events::strip_handoff_and_validate_public(
                source, body, m,
            )
        }))
    }

    /// headless 驱动（U5 提议闸）：读待确认交接提议快照（渲染卡同源，判读零复制）。
    #[doc(hidden)]
    pub fn probe_handoff_proposals(
        ctx: &AppContext,
    ) -> Vec<crate::ai::blocklist::orchestration_events::HandoffProposal> {
        use crate::ai::blocklist::orchestration_events::OrchestrationEventService;
        use panelui::SingletonEntity;
        let svc = OrchestrationEventService::handle(ctx);
        svc.read(ctx, |svc, _| svc.handoff_proposals_snapshot())
    }

    /// headless 驱动（U5 提议闸）：清空全部提议——S18 腿间隔离用，防跨腿串扰。
    #[doc(hidden)]
    pub fn reset_handoff_proposals(ctx: &mut AppContext) {
        use crate::ai::blocklist::orchestration_events::OrchestrationEventService;
        use panelui::SingletonEntity;
        let svc = OrchestrationEventService::handle(ctx);
        svc.update(ctx, |svc, _| svc.reset_handoff_proposals());
    }

    /// headless 驱动（U5 提议闸）：走**真 send_message 链**触发提议闸——群会话带
    /// `[[HANDOFF]]` 必须返回 `Proposed` 且提议入表；非群保留旧直投语义。
    #[doc(hidden)]
    pub fn send_message_gate_probe(
        ctx: &mut AppContext,
        source: crate::ai::agent::conversation::AIConversationId,
        target_token: &str,
        body: &str,
    ) -> Option<(&'static str, usize)> {
        use crate::ai::blocklist::orchestration_events::{
            OrchestrationEventService, SendMessageResult,
        };
        use panelui::SingletonEntity;
        let svc = OrchestrationEventService::handle(ctx);
        let result = svc.update(ctx, |svc, mctx| {
            svc.send_message(
                source,
                &[target_token.to_owned()],
                "gate probe".to_owned(),
                body.to_owned(),
                mctx,
            )
        });
        let tag = match &result {
            SendMessageResult::MessageSent { .. } => "sent",
            SendMessageResult::Proposed => "proposed",
            SendMessageResult::Error(_) => "error",
        };
        Some((
            tag,
            svc.read(ctx, |svc, _| svc.handoff_proposals_snapshot())
                .len(),
        ))
    }

    /// headless 驱动（U5 提议闸）：某会话排队中的编排事件数（确认投递的证据）。
    #[doc(hidden)]
    pub fn pending_event_count_probe(
        ctx: &AppContext,
        conversation_id: &crate::ai::agent::conversation::AIConversationId,
    ) -> usize {
        use crate::ai::blocklist::orchestration_events::OrchestrationEventService;
        use panelui::SingletonEntity;
        let svc = OrchestrationEventService::handle(ctx);
        svc.read(ctx, |svc, _| svc.pending_event_count_for(conversation_id))
    }

    /// headless 驱动（U5 提议闸）：给目标 token 登记一个假在线会话 id——仅用于
    /// 「确认→投递」分支的对拍（真实在线会话的验证归 Path B）。返回是否新插入。
    #[doc(hidden)]
    pub fn fake_online_target_probe(ctx: &mut AppContext, token: &str) -> bool {
        use crate::ai::blocklist::BlocklistAIHistoryModel;
        let Some(history) = ctx
            .models_of_type::<BlocklistAIHistoryModel>()
            .into_iter()
            .next()
        else {
            return false;
        };
        history.update(ctx, |m, _| m.register_fake_agent_route_for_probe(token))
    }

    /// headless 驱动（U5 提议闸）：摘掉假在线路由。
    #[doc(hidden)]
    pub fn remove_fake_agent_route_probe(ctx: &mut AppContext, token: &str) {
        use crate::ai::blocklist::BlocklistAIHistoryModel;
        let Some(history) = ctx
            .models_of_type::<BlocklistAIHistoryModel>()
            .into_iter()
            .next()
        else {
            return;
        };
        history.update(ctx, |m, _| m.remove_fake_agent_route_for_probe(token));
    }

    /// headless 驱动（U5 提议闸）：某 token 当前是否有可解析会话（路由在场即真）。
    #[doc(hidden)]
    pub fn probe_pending_route(ctx: &AppContext, token: &str) -> Option<bool> {
        use crate::ai::blocklist::BlocklistAIHistoryModel;
        let history = ctx
            .models_of_type::<BlocklistAIHistoryModel>()
            .into_iter()
            .next()?;
        Some(history.read(ctx, |m, _| m.conversation_id_for_agent_id(token).is_some()))
    }

    /// headless 驱动（U5 提议闸）：取某 token 当前路由到的会话 id（投递证据按它查）。
    #[doc(hidden)]
    pub fn probe_route_conv(
        ctx: &AppContext,
        token: &str,
    ) -> Option<crate::ai::agent::conversation::AIConversationId> {
        use crate::ai::blocklist::BlocklistAIHistoryModel;
        let history = ctx
            .models_of_type::<BlocklistAIHistoryModel>()
            .into_iter()
            .next()?;
        history.read(ctx, |m, _| m.conversation_id_for_agent_id(token))
    }

    /// headless 驱动探测：某 agent 名下**裸键**（未被 `::角色` 认领）会话的 id 列表。
    /// 「坐下」绑定回读用——直接扫模型，不依赖渲染快照。
    #[doc(hidden)]
    pub fn bare_session_ids(ctx: &AppContext, agent_key: &str) -> Vec<panelui::EntityId> {
        use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
        let models: Vec<panelui::ModelHandle<CLIAgentSessionsModel>> = ctx.models_of_type();
        let Some(model) = models.into_iter().next() else {
            return Vec::new();
        };
        model.read(ctx, |m, _| {
            m.all_sessions_with_ids()
                .filter(|(_, s)| {
                    s.agent.to_serialized_name() == agent_key
                        && !s
                            .session_context
                            .project
                            .as_deref()
                            .is_some_and(|p| p.contains("::"))
                })
                .map(|(id, _)| id)
                .collect()
        })
    }

    /// headless 驱动造数：把「agent key + cwd」伪装成一条活跃 CLI 会话塞进
    /// CLIAgentSessionsModel，让群绑定正向链（RosterRowClicked → bind_group_to_sessions）
    /// 在驱动里可被实测。仅 gui_drive 使用。
    pub fn seed_probe_session(ctx: &mut AppContext, agent_key: &str, cwd: &str) -> bool {
        use crate::terminal::cli_agent_sessions::{
            CLIAgentInputState, CLIAgentSession, CLIAgentSessionContext, CLIAgentSessionStatus,
            CLIAgentSessionsModel,
        };
        let agent = crate::terminal::CLIAgent::from_serialized_name(agent_key);
        if agent.to_serialized_name() != agent_key {
            return false;
        }
        let Some(model): Option<panelui::ModelHandle<CLIAgentSessionsModel>> =
            ctx.models_of_type().into_iter().next()
        else {
            return false;
        };
        model.update(ctx, |m, cx| {
            m.set_session(
                panelui::EntityId::new(),
                CLIAgentSession {
                    agent,
                    status: CLIAgentSessionStatus::InProgress,
                    session_context: CLIAgentSessionContext {
                        cwd: Some(cwd.to_owned()),
                        ..Default::default()
                    },
                    input_state: CLIAgentInputState::Closed,
                    should_auto_toggle_input: false,
                    listener: None,
                    plugin_version: None,
                    remote_host: None,
                    draft_text: None,
                    custom_command_prefix: None,
                    probe_block: None,
                    detected_at: std::time::SystemTime::now(),
                },
                cx,
            );
        });
        true
    }

    /// headless 驱动造数：种一条归属「{agent}::{角色名}」认领键的活跃会话。
    pub fn seed_role_session(
        ctx: &mut AppContext,
        agent_key: &str,
        role_name: &str,
    ) -> Option<usize> {
        use crate::terminal::cli_agent_sessions::{
            CLIAgentInputState, CLIAgentSession, CLIAgentSessionContext, CLIAgentSessionStatus,
            CLIAgentSessionsModel,
        };
        let agent = crate::terminal::CLIAgent::from_serialized_name(agent_key);
        if agent.to_serialized_name() != agent_key {
            return None;
        }
        let owned = format!("{agent_key}::{role_name}");
        let Some(model): Option<panelui::ModelHandle<CLIAgentSessionsModel>> =
            ctx.models_of_type().into_iter().next()
        else {
            return None;
        };
        model.update(ctx, |m, cx| {
            m.set_session(
                panelui::EntityId::new(),
                CLIAgentSession {
                    agent,
                    status: CLIAgentSessionStatus::InProgress,
                    session_context: CLIAgentSessionContext {
                        project: Some(owned.clone()),
                        ..Default::default()
                    },
                    input_state: CLIAgentInputState::Closed,
                    should_auto_toggle_input: false,
                    listener: None,
                    plugin_version: None,
                    remote_host: None,
                    draft_text: None,
                    custom_command_prefix: None,
                    probe_block: None,
                    detected_at: std::time::SystemTime::now(),
                },
                cx,
            );
        });
        Some(model.read(ctx, |m, _| {
            m.all_sessions_with_ids()
                .filter(|(_, s)| s.session_context.project.as_deref() == Some(owned.as_str()))
                .count()
        }))
    }

    /// headless 驱动探测：某角色名是否已被认领到活跃会话。
    pub fn role_has_live_session(
        ctx: &AppContext,
        window_id: WindowId,
        role_name: &str,
    ) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, app| {
            lp.probe_role_has_live_session(app, role_name)
        }))
    }

    /// headless 驱动探测：某角色 id（文件载体真值，按名字逐字匹配）。
    /// 走 AppContext 取数据目录（与 seed_* 同环境；进程级 paths::data_dir() 在
    /// headless 下可能指向别处）。
    #[doc(hidden)]
    pub fn probe_role_id_by_name(ctx: &AppContext, role_name: &str) -> Option<String> {
        role_id_by_name(ctx, role_name)
    }

    /// headless 驱动探测：按 **id** 读回角色载体（改名后名字变了、id 不变——
    /// 这就是「id 寻址不受改名影响」的文件层证据）。返回 (name, persona)。
    #[doc(hidden)]
    pub fn probe_role_id_by_id(ctx: &AppContext, role_id: &str) -> Option<(String, String)> {
        let _ = ctx;
        let dir = crate::ai::agent_group::roles_dir();
        let outcome = panel_agent_group::roles_file::load_roles_dir(&dir);
        // 文件载体的 id 来自文件名 `--{id8}.md` 段，与内存 Role.id 同口径比对。
        let want = role_id.chars().take(8).collect::<String>();
        outcome
            .roles
            .into_iter()
            .find(|r| r.id.as_str() == want || r.id.as_str() == role_id)
            .map(|r| (r.name, r.persona))
    }

    /// headless 驱动写入：把角色人设缓冲整体设为给定文本。
    #[doc(hidden)]
    pub fn set_role_form_persona(
        ctx: &mut AppContext,
        window_id: WindowId,
        text: &str,
    ) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        let text = text.to_string();
        lp.update(ctx, move |lp, cx| lp.set_role_persona_text(&text, cx));
        Some(true)
    }

    /// headless 驱动读取：角色表单当前缓冲文本（改名提交前置校验用）。
    #[doc(hidden)]
    pub fn probe_role_form_text(ctx: &AppContext, window_id: WindowId) -> Option<(String, String)> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, app| lp.probe_role_form_text(app)))
    }

    /// headless 驱动写入：把角色「模型」行缓冲整体设为给定文本（U21 验收腿）。
    #[doc(hidden)]
    pub fn set_role_model_form(
        ctx: &mut AppContext,
        window_id: WindowId,
        text: &str,
    ) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        let text = text.to_string();
        lp.update(ctx, move |lp, cx| lp.set_role_model_text(&text, cx));
        Some(true)
    }

    /// headless 驱动读取：角色「模型」行当前缓冲（U21 验收腿）。
    #[doc(hidden)]
    pub fn probe_role_model_form(ctx: &AppContext, window_id: WindowId) -> Option<String> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, app| lp.probe_role_model_text(app)))
    }

    /// headless 驱动读取：群表单当前缓冲文本（群名/目录）。
    #[doc(hidden)]
    pub fn probe_group_form_text(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<(String, String)> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, app| lp.probe_group_form_text(app)))
    }

    /// headless 驱动写入：把角色名缓冲整体设为给定文本（改名提交用）。
    #[doc(hidden)]
    pub fn set_role_form_name(
        ctx: &mut AppContext,
        window_id: WindowId,
        text: &str,
    ) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        let text = text.to_string();
        lp.update(ctx, move |lp, cx| lp.set_role_name_text(&text, cx));
        Some(true)
    }

    /// headless 驱动写入：把群名缓冲整体设为给定文本（改名提交用）。
    #[doc(hidden)]
    pub fn set_group_form_name(
        ctx: &mut AppContext,
        window_id: WindowId,
        text: &str,
    ) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        let text = text.to_string();
        lp.update(ctx, move |lp, cx| lp.set_group_name_text(&text, cx));
        Some(true)
    }

    /// headless 驱动写入：把群表单的「工作目录」缓冲整体设为给定文本。
    /// P3 的归一/冲突闸必须有真输入口，否则验收只能证明「代码没崩」。
    #[doc(hidden)]
    pub fn set_group_form_cwd(
        ctx: &mut AppContext,
        window_id: WindowId,
        text: &str,
    ) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        let text = text.to_string();
        lp.update(ctx, move |lp, cx| lp.set_group_cwd_text(&text, cx));
        Some(true)
    }

    /// headless 驱动读取：最近一次用户可见提示（toast 正文镜像）。
    #[doc(hidden)]
    pub fn probe_last_notice(ctx: &AppContext, window_id: WindowId) -> Option<String> {
        let lp = left_panel_view(ctx, window_id)?;
        lp.read(ctx, |lp, _| lp.probe_last_notice())
    }

    /// headless 驱动读取：展开的 bot 行 id（排序后）。
    #[doc(hidden)]
    pub fn probe_expanded_bots(ctx: &AppContext, window_id: WindowId) -> Option<Vec<String>> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.probe_expanded_bots()))
    }

    /// headless 驱动读取：bot 行派生量（id, 需要你, 最后活动毫秒, 摘要条数）。
    #[doc(hidden)]
    pub fn probe_bot_derived(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<Vec<(String, usize, i64, usize)>> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, app| lp.probe_bot_derived(app)))
    }

    /// headless 驱动读取：某群线程的磁盘真相（作者, 署名 bot, 正文, 毫秒）。
    #[doc(hidden)]
    pub fn probe_group_thread(
        ctx: &AppContext,
        window_id: WindowId,
        group_id: &str,
    ) -> Option<Vec<(String, String, String, i64)>> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.probe_group_thread(group_id)))
    }

    /// headless 驱动：群消息输入框状态（是否已建 / 写入文本）。
    #[doc(hidden)]
    pub fn probe_group_editor_open(ctx: &AppContext, window_id: WindowId) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.probe_group_editor_open()))
    }

    #[doc(hidden)]
    pub fn set_group_message_text(
        ctx: &mut AppContext,
        window_id: WindowId,
        text: &str,
    ) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        let text = text.to_string();
        lp.update(ctx, move |lp, cx| lp.set_group_message_text(&text, cx));
        Some(true)
    }

    /// headless 驱动读取：群组创建守卫的用户可见结论 + 同名确认闸状态。
    #[doc(hidden)]
    pub fn probe_group_guard(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<(Option<String>, bool)> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.probe_group_guard()))
    }

    /// headless 驱动读取：契约载体根目录（`<data_dir>/agent_group`，绝对）。
    /// 验收 harness 用它把「真往盘上写一遍」落在 app 实际读写的目录上。
    #[doc(hidden)]
    pub fn probe_carrier_dir() -> String {
        panel_core::paths::data_dir()
            .join("agent_group")
            .display()
            .to_string()
    }

    /// 驱动诊断：菜单宿主视图是否已建、item 数。
    #[doc(hidden)]
    pub fn probe_row_menu_items(ctx: &AppContext, window_id: WindowId) -> Option<usize> {
        use crate::workspace::view::Workspace;
        let ws = ctx.root_view::<Workspace>(window_id)?;
        Some(ws.read(ctx, |w, cx| w.probe_row_menu_item_count(cx)))
    }

    /// headless 驱动探测：Workspace 的名单行右键菜单宿主状态（显示位置）。
    /// views_of_type 在根视图未登记类型索引时返回 None（实测），故走 root_view。
    pub fn row_menu_position(ctx: &AppContext, window_id: WindowId) -> Option<(f32, f32)> {
        use crate::workspace::view::Workspace;
        let ws = ctx.root_view::<Workspace>(window_id)?;
        ws.read(ctx, |w, _| w.probe_row_menu_position())
    }

    /// headless 驱动：显式失效名单缓存（同秒批量落盘时指纹可能不变）。
    #[doc(hidden)]
    pub fn invalidate_roster(ctx: &mut AppContext, window_id: WindowId) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        lp.update(ctx, |lp, cx| lp.invalidate_roster_cache(cx));
        Some(true)
    }

    /// headless 驱动：走 Workspace 动作链派发（菜单项 on_select 的同款路由）。
    /// 嵌套 update 内 dispatch 的事件要显式 flush 才到达 handler（同 left_panel_action）。
    /// 注意：这里刻意不用 `dispatch_typed_action_for_view`——它与真实鼠标链一样会抬升
    /// `pending_flushes`，在 probe 的嵌套 `ctx.update` 里把后续排空门控掐断（S6o 实测：
    /// action 进入 dispatch 但 handler 永不执行）。与 `left_panel_action` 同理，用
    /// `ws.update + dispatch_typed_action + 前后显式 flush` 保证投递。
    #[doc(hidden)]
    pub fn dispatch_workspace_action(
        ctx: &mut AppContext,
        window_id: WindowId,
        action: crate::workspace::WorkspaceAction,
    ) -> Option<bool> {
        use crate::workspace::view::Workspace;
        let ws = ctx.root_view::<Workspace>(window_id)?;
        flush_effects(ctx, window_id);
        ws.update(ctx, move |_, cx| cx.dispatch_typed_action(&action));
        flush_effects(ctx, window_id);
        Some(true)
    }

    /// headless 驱动：直调 LeftPanelView 的处理链（跳过 Workspace 事件路由）。
    /// 与 `left_panel_action` 同一形态；用于验证 mutate 本身是否落盘。
    #[doc(hidden)]
    pub fn left_panel_direct(
        ctx: &mut AppContext,
        window_id: WindowId,
        action: LeftPanelAction,
    ) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        flush_effects(ctx, window_id);
        lp.update(ctx, move |lp, cx| {
            lp.handle_action_with_force_open(&action, false, cx)
        });
        flush_effects(ctx, window_id);
        Some(true)
    }

    /// headless 驱动造数：把一条**裸序列化名**成员塞进群档（write_group_file 原子写）。
    /// seed_group_on_disk 现在同样直存裸名（外部种档方形态），本函数保留给
    /// 「往既有群档补第二条成员」的场景。
    #[doc(hidden)]
    pub fn seed_bare_member(
        ctx: &AppContext,
        group_id: &str,
        agent_key: &str,
    ) -> Option<std::path::PathBuf> {
        use panel_agent_group::contract::{now_millis, GroupMember};
        let _ = ctx;
        let dir = crate::ai::agent_group::groups_dir();
        let outcome = panel_agent_group::groups_file::load_groups_dir(&dir);
        let mut group = outcome
            .groups
            .into_iter()
            .find(|g| g.id.as_str() == group_id)?;
        if group
            .members
            .iter()
            .any(|m| m.agent_id.as_str() == agent_key)
        {
            return None;
        }
        group.members.push(GroupMember {
            agent_id: panel_agent_group::contract::AgentId::from_raw(agent_key),
            added_at: now_millis(),
        });
        panel_agent_group::groups_file::write_group_file(&dir, &group).ok()
    }

    /// headless 驱动探测：某群当前成员键列表（文件真值）。
    /// 注：数据目录取的是 `panel_core::paths::data_dir()` 全局函数（工程内仅此一个
    /// data_dir，无按 ctx 通道），`ctx` 参数保留以统一探针签名。
    #[doc(hidden)]
    pub fn probe_group_members(_ctx: &AppContext, group_id: &str) -> Option<Vec<String>> {
        let dir = crate::ai::agent_group::groups_dir();
        let outcome = panel_agent_group::groups_file::load_groups_dir(&dir);
        let group = outcome.groups.iter().find(|g| g.id.as_str() == group_id)?;
        Some(
            group
                .members
                .iter()
                .map(|m| m.agent_id.as_str().to_string())
                .collect(),
        )
    }

    /// headless 驱动诊断：Workspace 根视图是否存在（dispatch_workspace_action 的前置）。
    #[doc(hidden)]
    pub fn probe_group_ws_exists(ctx: &AppContext, window_id: WindowId) -> bool {
        use crate::workspace::view::Workspace;
        ctx.root_view::<Workspace>(window_id).is_some()
    }

    /// headless 驱动探测：设左栏搜索词，让名单只剩目标行（拼脸验收逐布局隔离用）。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn set_roster_query_for_probe(
        ctx: &mut AppContext,
        window_id: WindowId,
        query: &str,
    ) -> Option<()> {
        let lp = left_panel_view(ctx, window_id)?;
        lp.update(ctx, |lp, cx| lp.set_roster_query_for_probe(query, cx));
        Some(())
    }

    /// headless 驱动探测：当前渲染可见的名单行键（隔离断言用）。
    #[doc(hidden)]
    pub fn probe_roster_visible_keys(ctx: &AppContext, window_id: WindowId) -> Option<Vec<String>> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.probe_roster_visible_keys()))
    }

    /// headless 驱动：把窗口全部视图标脏并同步成帧。
    /// build_scene 只重画失效视图，探针直写 RefCell 不触发通知，强制整窗重渲染取证。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn force_full_reframe(ctx: &mut AppContext, window_id: WindowId) {
        let Some(presenter) = ctx.presenter(window_id) else {
            return;
        };
        // build_scene 只重画失效视图（rendered_views 是 paint 输入）；探针直写
        // RefCell 不触发通知，这里直接标脏全部已渲染视图再同步成帧。
        let ids: Vec<_> = presenter.borrow().rendered_view_ids();
        let mut invalidation = panelui::WindowInvalidation::default();
        for id in ids {
            invalidation.updated.insert(id);
        }
        presenter.borrow_mut().invalidate(invalidation, ctx);
        ctx.drive_render_frame(window_id);
    }

    /// headless 驱动探测：新建弹层当前是否挂载（坐下/取消后应关闭）。
    #[doc(hidden)]
    pub fn probe_create_overlay_open(ctx: &AppContext, window_id: WindowId) -> Option<bool> {
        let ws = ctx.root_view::<crate::workspace::Workspace>(window_id)?;
        Some(ws.read(ctx, |w, _| w.probe_left_panel_overlay_open()))
    }

    /// headless 驱动探测：某角色名对应的文件载体 id（走 AppContext 数据目录）。
    #[doc(hidden)]
    pub fn role_id_by_name(ctx: &AppContext, role_name: &str) -> Option<String> {
        let dir = crate::ai::agent_group::roles_dir();
        let outcome = panel_agent_group::roles_file::load_roles_dir(&dir);
        outcome
            .roles
            .into_iter()
            .find(|r| r.name == role_name)
            .map(|r| r.id.as_str().to_string())
    }

    /// headless 驱动探测：行菜单候选数据（群成员键 / 可加入的活会话 agent 键）。
    /// 非群 id → None。
    #[doc(hidden)]
    pub fn probe_group_menu_state(
        ctx: &AppContext,
        window_id: WindowId,
        group_id: &str,
    ) -> Option<Option<(Vec<String>, Vec<String>)>> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, app| lp.group_menu_state(group_id, app)))
    }

    /// headless 驱动探测：某行的钉住态（钉住表, 该行是否已钉）。
    #[doc(hidden)]
    pub fn probe_pin_state(
        ctx: &AppContext,
        window_id: WindowId,
        key: &str,
    ) -> Option<(Vec<String>, bool)> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.pin_state(key)))
    }

    /// headless 驱动探测：改名模式状态（改名目标 id / 预填现值）。
    #[doc(hidden)]
    pub fn probe_rename_state(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<(Option<String>, Option<String>)> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| {
            (lp.probe_rename_target(), lp.probe_rename_prefill())
        }))
    }

    /// headless 驱动探测：名单拖拽排序状态（手动序档 / 可见序快照 / 落盘文件内容）。
    #[doc(hidden)]
    pub fn roster_order_probe_state(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<(Option<Vec<String>>, Vec<String>, Option<Vec<String>>)> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| {
            let file = std::fs::read_to_string(
                panel_core::paths::data_dir()
                    .join("agent_group")
                    .join("roster_order.json"),
            )
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok());
            (
                lp.probe_roster_order(),
                lp.probe_roster_visible_keys(),
                file,
            )
        }))
    }

    /// headless 驱动：注入某行的未读计数（headless 无真实 paint，走不了渲染期采样）。
    #[doc(hidden)]
    pub fn probe_set_unread(
        ctx: &mut AppContext,
        window_id: WindowId,
        id: &str,
        count: usize,
    ) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        lp.update(ctx, |lp, _| lp.probe_set_unread(id, count));
        Some(true)
    }

    /// headless 驱动探测：某行当前未读计数。
    #[doc(hidden)]
    pub fn probe_unread(ctx: &AppContext, window_id: WindowId, id: &str) -> Option<usize> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.probe_unread(id)))
    }

    /// headless 驱动探测：名单持久选中行 id（行点击链的真值）。
    #[doc(hidden)]
    pub fn probe_roster_selected(ctx: &AppContext, window_id: WindowId) -> Option<Option<String>> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.probe_selected_roster_id()))
    }

    /// headless 驱动：任务板载体目录（S15b 造数与 residue 对账用）。
    #[doc(hidden)]
    pub fn tasks_dir_for_probe() -> std::path::PathBuf {
        crate::ai::agent_group::tasks_dir()
    }

    /// headless 驱动：群档载体目录（U9 S16 造数与 residue 对账用）。
    #[doc(hidden)]
    pub fn groups_dir_for_probe() -> std::path::PathBuf {
        crate::ai::agent_group::groups_dir()
    }

    /// headless 驱动（U9）：左栏「＋建任务」输入框是否已懒建（渲染期挂载判据）。
    #[doc(hidden)]
    pub fn probe_task_form_open(ctx: &AppContext, window_id: WindowId) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.probe_task_form_open()))
    }

    /// headless 驱动探测：选中群展开任务板的渲染真值（可见任务 id / 拒绝原因数）；
    /// 未选中群 → `None`。
    #[doc(hidden)]
    pub fn probe_group_tasks(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<Option<(Vec<String>, usize)>> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.probe_group_tasks()))
    }

    /// headless 驱动：派工写路径三动作直连运行时 API（create/set-status/delete）。
    /// 返回人读结果串；失败以 `Err` 回传原因，绝不静默。
    #[doc(hidden)]
    pub fn dispatch_probe(action: &str) -> Result<String, String> {
        use panel_agent_group::{AgentId, GroupId, Task, TaskId};
        match action {
            "create" => {
                // group 用 S15b 验收群的真名：bin 侧先 seed_group_on_disk 拿真 id，
                // 这里按同一名字查回真 id 写进任务档（tasks_in_group 按 GroupId 相等
                // 过滤，假键会查空——与 S15b 上一轮的坑同源）。
                let group = match crate::ai::agent_group::lookup_group("任务板验收群T6x") {
                    crate::ai::agent_group::GroupLookup::Found(g) => {
                        Some(GroupId::from_raw(g.id.as_str()))
                    }
                    _ => None,
                };
                let mut task = Task::new("[验收] 派工任务T7x", "由派工写路径创建", group)
                    .map_err(|e| e.to_string())?;
                task.assignee = Some(AgentId::from_raw("agent-t7x"));
                let path =
                    crate::ai::agent_group::dispatch_create(&task).map_err(|e| e.to_string())?;
                Ok(format!("{} {}", task.id.as_str(), path.display()))
            }
            s if s.starts_with("status:") => {
                let (id, status) = s["status:".len()..].split_once(':').ok_or_else(|| {
                    "status 动作格式应为 status:<id>:<pending|in_progress|completed|blocked>"
                        .to_owned()
                })?;
                let status = match status {
                    "pending" => panel_agent_group::TaskStatus::Pending,
                    "in_progress" => panel_agent_group::TaskStatus::InProgress,
                    "completed" => panel_agent_group::TaskStatus::Completed,
                    "blocked" => panel_agent_group::TaskStatus::Blocked,
                    other => return Err(format!("未知状态：{other}")),
                };
                crate::ai::agent_group::dispatch_set_status(&TaskId::from_raw(id), status)
                    .map_err(|e| e.to_string())?;
                Ok(format!("{id} -> {status:?}"))
            }
            d if d.starts_with("delete:") => {
                let id = &d["delete:".len()..];
                let n = crate::ai::agent_group::dispatch_delete(&TaskId::from_raw(id))
                    .map_err(|e| e.to_string())?;
                Ok(format!("deleted {n}"))
            }
            other => Err(format!("未知派工动作：{other}")),
        }
    }

    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn fill_task_form(ctx: &mut AppContext, window_id: WindowId, title: &str, detail: &str) -> Option<()> {
        let lp = left_panel_view(ctx, window_id)?;
        lp.update(ctx, |lp, ctx| lp.probe_fill_task_form(title, detail, ctx));
        Some(())
    }

    /// headless 驱动（U9）：任务标题 → dispatch_create 落进真选中群，返回 `id path`。
    /// 与 UI「＋建任务」提交同一条写路径（Task::new 校验 + dispatch_create），
    /// 验收腿借此证明按钮背后确实有能写的通道，而不是只画了个控件。
    #[doc(hidden)]
    pub fn task_quick_add_probe(group_id: &str, title: &str) -> Result<String, String> {
        use panel_agent_group::{GroupId, Task};
        let gid = GroupId::build(group_id).map_err(|e| e.to_string())?;
        let task = Task::new(title, "", Some(gid)).map_err(|e| e.to_string())?;
        let path = crate::ai::agent_group::dispatch_create(&task).map_err(|e| e.to_string())?;
        Ok(format!("{} {}", task.id.as_str(), path.display()))
    }

    /// headless 驱动（U12）：建一条带 detail 的任务（详情展开的载体生产者验证）。
    #[doc(hidden)]
    pub fn task_seed_with_detail(
        group_id: &str,
        title: &str,
        detail: &str,
    ) -> Result<String, String> {
        use panel_agent_group::{GroupId, Task};
        let gid = GroupId::build(group_id).map_err(|e| e.to_string())?;
        let task = Task::new(title, detail, Some(gid)).map_err(|e| e.to_string())?;
        let path = crate::ai::agent_group::dispatch_create(&task).map_err(|e| e.to_string())?;
        Ok(format!("{} {}", task.id.as_str(), path.display()))
    }

    /// headless 驱动（U25）：seed 一条**已完成**任务——「重开」钮与 has_more=false 负例的
    /// 载体（Task::new 恒 pending，状态走 dispatch_set_status 真写路径置 completed）。
    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn task_seed_completed(group_id: &str, title: &str) -> Result<String, String> {
        use panel_agent_group::{GroupId, Task, TaskStatus};
        let gid = GroupId::build(group_id).map_err(|e| e.to_string())?;
        let task = Task::new(title, "", Some(gid)).map_err(|e| e.to_string())?;
        crate::ai::agent_group::dispatch_create(&task).map_err(|e| e.to_string())?;
        crate::ai::agent_group::dispatch_set_status(&task.id, TaskStatus::Completed)
            .map_err(|e| e.to_string())?;
        let dir = crate::ai::agent_group::tasks_dir();
        let path = dir.join(panel_agent_group::tasks_file::task_filename(
            &task.title,
            task.id.as_str(),
        ));
        Ok(format!("{} {}", task.id.as_str(), path.display()))
    }

    /// headless 驱动（U12）：依赖边写路径直调（与「设为挡住」钮同一 dispatch 函数），
    /// 成功返回 "ok"；失败原样带出（自环/未知 id 的契约拒绝也是证据）。
    #[doc(hidden)]
    pub fn task_link_probe(blocked: &str, blocker: &str) -> Result<String, String> {
        use panel_agent_group::TaskId;
        let blocked = TaskId::build(blocked).map_err(|e| e.to_string())?;
        let blocker = TaskId::build(blocker).map_err(|e| e.to_string())?;
        crate::ai::agent_group::dispatch_add_dependency(&blocked, &blocker)
            .map(|()| "ok".to_owned())
            .map_err(|e| e.to_string())
    }

    /// headless 驱动（U12）：整表重读，返回 (blocked 的 blocked_by, blocker 的 blocks)
    /// 是否各含对方——双向边落盘自证，不靠内存态。
    #[doc(hidden)]
    pub fn task_edges_probe(blocked: &str, blocker: &str) -> (bool, bool) {
        use panel_agent_group::TaskId;
        let Ok(blocked) = TaskId::build(blocked) else {
            return (false, false);
        };
        let Ok(blocker) = TaskId::build(blocker) else {
            return (false, false);
        };
        let dir = crate::ai::agent_group::tasks_dir();
        let board = panel_agent_group::tasks_file::load_tasks_dir(&dir).board;
        let in_blocked_by = board
            .get(&blocked)
            .is_some_and(|t| t.blocked_by.contains(&blocker));
        let in_blocks = board
            .get(&blocker)
            .is_some_and(|t| t.blocks.contains(&blocked));
        (in_blocked_by, in_blocks)
    }

    /// headless 驱动（U12）：左栏任务详情展开态查询。
    #[doc(hidden)]
    pub fn probe_task_expanded(
        ctx: &AppContext,
        window_id: WindowId,
        task_id: &str,
    ) -> Option<bool> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.probe_task_expanded(task_id)))
    }

    /// headless 驱动（U12 复查补强）：任务卡展开区元素级断言——走真实渲染函数体的
    /// `debug_text_content` 通道，返回各标记命中行数（判定逻辑在 left_panel 侧零复制）。
    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn probe_task_card_lines(
        ctx: &AppContext,
        window_id: WindowId,
        group_id: &str,
        task_title: &str,
        blocker_title: &str,
        detail_literal: &str,
    ) -> Option<crate::workspace::view::left_panel::TaskCardProbe> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, app| {
            lp.probe_task_card_lines(group_id, task_title, blocker_title, detail_literal, app)
        }))
    }

    /// headless 驱动（U24/U25）：任务卡按钮 hit-test——对 `render_group_tasks` 新建元素树按
    /// 「标题+按钮字面」配对定位，返回 (结构命中, 构造期矩形)。类型别名同 left_panel
    /// （gui_drive 下共用）。锚点几何走
    /// `probe_element_rect(TASK_BUTTON_ANCHOR_PREFIX + "{task_id}:{word}")`（post-paint）。
    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn probe_task_button_rect(
        ctx: &AppContext,
        window_id: WindowId,
        group_id: &str,
        task_title: &str,
        button_text: &str,
    ) -> Option<crate::workspace::view::left_panel::ButtonProbeRect> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, app| {
            lp.probe_task_button_rect(group_id, task_title, button_text, app)
        }))
    }

    /// headless 驱动（U25）：任务卡按钮锚点 id（渲染层与驱动层共用前缀常量，判读零复制）。
    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn task_button_anchor_id(task_id: &str, button_text: &str) -> String {
        format!(
            "{}{task_id}:{button_text}",
            crate::workspace::view::left_panel::TASK_BUTTON_ANCHOR_PREFIX
        )
    }

    /// headless 驱动（U9）：模拟行菜单加成员——先按 `AgentId::build` 口径校验裸序列化名
    /// （菜单 actionable 的同一判据），过了再走 mutate_group_members 等价的 add_member +
    /// 原子重写；回读载体确认成员真的在档里。
    #[doc(hidden)]
    pub fn group_add_member_probe(group_id: &str, agent_key: &str) -> Result<String, String> {
        use panel_agent_group::contract::AgentId;
        let aid = AgentId::build(agent_key).map_err(|e| format!("actionable=false: {e}"))?;
        let dir = crate::ai::agent_group::groups_dir();
        let outcome = panel_agent_group::groups_file::load_groups_dir(&dir);
        let mut group = outcome
            .groups
            .into_iter()
            .find(|g| g.id.as_str() == group_id)
            .ok_or_else(|| "群里查无此 id".to_owned())?;
        group.add_member(aid).map_err(|e| e.to_string())?;
        panel_agent_group::groups_file::write_group_file(&dir, &group).map_err(|e| e.reason)?;
        let reread = panel_agent_group::groups_file::load_groups_dir(&dir);
        let in_file = reread
            .groups
            .iter()
            .find(|g| g.id.as_str() == group_id)
            .is_some_and(|g| g.members.iter().any(|m| m.agent_id.as_str() == agent_key));
        if !in_file {
            return Err("写后回读未见成员".to_owned());
        }
        Ok(format!("{agent_key} in {group_id}"))
    }

    /// Drive ordinary CLI lifecycle notifications through the session model in the GUI fixture.
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn drive_task_unrelated_session(
        ctx: &mut AppContext,
        window_id: WindowId,
        session_id: &str,
    ) -> Option<()> {
        use crate::terminal::cli_agent_sessions::event::{CLIAgentEvent, CLIAgentEventType};
        use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
        let view = seed_probe_session_full(ctx, window_id, "Claude", false, Some(session_id))?;
        let model: panelui::ModelHandle<CLIAgentSessionsModel> =
            ctx.models_of_type().into_iter().next()?;
        for event in [
            CLIAgentEventType::PromptSubmit,
            CLIAgentEventType::IdlePrompt,
            CLIAgentEventType::Stop,
            CLIAgentEventType::Stop,
        ] {
            model.update(ctx, |m, cx| {
                m.update_from_event(
                    view,
                    &CLIAgentEvent {
                        v: 1,
                        agent: crate::terminal::CLIAgent::Claude,
                        event,
                        session_id: Some(session_id.to_owned()),
                        cwd: None,
                        project: None,
                        payload: Default::default(),
                    },
                    cx,
                );
            });
            ctx.force_drain_effects_for_probe();
        }
        model.update(ctx, |m, cx| m.remove_session(view, cx));
        ctx.force_drain_effects_for_probe();
        Some(())
    }

    /// headless 驱动探测：Workspace 侧弹层状态——＋菜单/行菜单锚点坐标、建群表单开合、
    /// 右栏已开且挂载（入口钮渲染后应为真）。
    #[doc(hidden)]
    pub fn probe_ui_state(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<(Option<(f32, f32)>, Option<(f32, f32)>, bool, bool)> {
        use crate::workspace::view::right_panel::RightPanelView;
        use crate::workspace::view::Workspace;
        let ws = ctx.root_view::<Workspace>(window_id)?;
        let (add_menu, row_menu, create_open, right_open) = ws.read(ctx, |w, cx| {
            (
                w.add_menu_probe().map(|p| (p.x(), p.y())),
                w.row_menu_probe().map(|p| (p.x(), p.y())),
                w.create_overlay_probe(cx),
                w.active_tab_pane_group().as_ref(cx).right_panel_open,
            )
        });
        let right_mounted = !ctx
            .views_of_type::<RightPanelView>(window_id)
            .unwrap_or_default()
            .is_empty();
        Some((add_menu, row_menu, create_open, right_mounted && right_open))
    }

    /// headless 驱动探测：上次渲染的虚拟组头计数（未读总数, 等待数）。
    #[doc(hidden)]
    pub fn probe_roster_head(ctx: &AppContext, window_id: WindowId) -> Option<(usize, usize)> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.probe_roster_head()))
    }

    /// headless 驱动：合成一次真实鼠标点击（LeftMouseDown+Up 走 presenter 事件链，
    /// 与 mac 平台 NSEvent→Event 同形）。返回框架判定「是否被消费」。
    /// 这是「点击功能」像素级验收的底座：先取元素 rect，再点 rect 中心。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_click(ctx: &mut AppContext, window_id: WindowId, x: f32, y: f32) -> Option<bool> {
        use panelui::event::{Event, ModifiersState};
        let presenter = ctx.presenter(window_id)?;
        let position = pathfinder_geometry::vector::Vector2F::new(x, y);
        let modifiers = ModifiersState::default();
        // 先合成 MouseMoved：headless 无平台 hover，Hoverable 的 up 命中判定
        // 依赖此前置（真实 mac 上鼠标进入按钮即有该事件）。
        ctx.simulate_window_event(
            Event::MouseMoved {
                position,
                cmd: false,
                shift: false,
                is_synthetic: false,
            },
            window_id,
            presenter.clone(),
        );
        let down = ctx.simulate_window_event(
            Event::LeftMouseDown {
                position,
                modifiers,
                click_count: 1,
                is_first_mouse: false,
            },
            window_id,
            presenter.clone(),
        );
        let up = ctx.simulate_window_event(
            Event::LeftMouseUp {
                position,
                modifiers,
            },
            window_id,
            presenter,
        );
        Some(down || up)
    }

    /// headless 驱动探测：上一帧场景里完全落在 x∈[x0,x1]、y∈[y0,y1] 条带内的
    /// 图片数量（拼脸头像纹理计数）。U20b 名单右置后脸区坐标不能写死，
    /// driver 先按锚点矩形算条带再调本探针——断言判据不变、坐标自适应。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    /// 条带内的「图元」计数：`layer.images`（位图元素）**加** `layer.icons`
    /// （`Scene::draw_icon` 走的是这条，scene.rs:637）。2026-12-07 实测补上 icons：
    /// 左栏品牌脸从 seal PNG 改成 bundled SVG 之后画的是 `Icon`，只数 images 会让
    /// 这条腿恒为 0——那是量错容器，不是没画。
    pub fn probe_scene_faces_in_band(
        ctx: &AppContext,
        window_id: WindowId,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
    ) -> Option<usize> {
        let presenter = ctx.presenter(window_id)?;
        let scene = {
            let borrowed = presenter.borrow();
            borrowed.scene()?.clone()
        };
        let mut count = 0usize;
        for layer in scene.layers() {
            for b in layer
                .images
                .iter()
                .map(|image| image.bounds)
                .chain(layer.icons.iter().map(|icon| icon.bounds))
            {
                // Cover-sized images extend past the cell, but only the clipped portion is drawn.
                let Some(visible) = layer.clip_bounds.map_or(Some(b), |clip| b.intersection(clip)) else {
                    continue;
                };
                let (ix, iy) = (visible.origin().x(), visible.origin().y());
                let (iw, ih) = (visible.size().x(), visible.size().y());
                if iw > 0. && ih > 0. && ix >= x0 && iy >= y0 && ix + iw <= x1 && iy + ih <= y1 {
                    count += 1;
                }
            }
        }
        Some(count)
    }

    /// headless 驱动探测：上一帧某 SavePosition 元素的屏幕矩形。
    #[doc(hidden)]
    pub fn probe_element_rect(
        ctx: &AppContext,
        window_id: WindowId,
        position_id: &str,
    ) -> Option<(f32, f32, f32, f32)> {
        let rect = ctx.element_position_by_id_at_last_frame(window_id, position_id)?;
        Some((
            rect.origin().x(),
            rect.origin().y(),
            rect.size().x(),
            rect.size().y(),
        ))
    }

    /// 名单行锚点 id：前缀直接取渲染层常量，驱动侧不另写一份字面量
    /// （否则改前缀时驱动会静默量不到、断言退化成「没测」）。
    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn roster_row_anchor_id(row_id: &str) -> String {
        format!(
            "{}{row_id}",
            crate::workspace::view::left_panel::ROSTER_ROW_ANCHOR_PREFIX
        )
    }

    /// 顶栏 ＋ 按钮锚点 id（同上，取渲染层常量）。
    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn roster_add_button_anchor_id() -> &'static str {
        crate::workspace::view::left_panel::LEFT_PANEL_ADD_BUTTON_POSITION_ID
    }

    /// 名单行的声明口径 (行高, 行内边距)：驱动用它和真帧矩形对账，两侧同一处真源，
    /// 改常量不会让断言悄悄变成「量了个别的数」。
    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn roster_row_metrics() -> (f32, f32) {
        crate::workspace::view::left_panel::roster_row_metrics()
    }

    /// 顶栏 ＋ 的声明口径 (边长, 圆角)，与 roster_row_metrics 同一动机。
    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn roster_add_button_metrics() -> (f32, f32) {
        crate::workspace::view::left_panel::roster_add_button_metrics()
    }

    /// headless 驱动：显式冲刷 pending effects（真实链在平台回调里做，headless 无）。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_flush_effects(ctx: &mut AppContext) {
        ctx.force_drain_effects_for_probe();
    }

    /// headless 驱动诊断：合成 MouseMoved→Down→Up 到 presenter 元素树，并把每次
    /// dispatch_event 返回的 actions 立即按 responder chain 投递（与真实链
    /// handle_non_keybound_event 收尾同语义）。先对指定视图的元素树派发并回传
    /// handled 序列，用于区分「根链路由断」与「元素 hit-test 断」。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_click_on_left_panel(
        ctx: &mut AppContext,
        window_id: WindowId,
        x: f32,
        y: f32,
    ) -> Option<bool> {
        use panelui::event::{Event, ModifiersState};
        use panelui::presenter::DispatchedActionKind;
        let lp = left_panel_view(ctx, window_id)?;
        let presenter = ctx.presenter(window_id)?;
        let position = pathfinder_geometry::vector::Vector2F::new(x, y);
        let modifiers = ModifiersState::default();
        let _ = lp.id();
        for event in [
            Event::MouseMoved {
                position,
                cmd: false,
                shift: false,
                is_synthetic: false,
            },
            Event::LeftMouseDown {
                position,
                modifiers,
                click_count: 1,
                is_first_mouse: false,
            },
            Event::LeftMouseUp {
                position,
                modifiers,
            },
        ] {
            let is_up = matches!(event, Event::LeftMouseUp { .. });
            let tag = if is_up {
                "up"
            } else if matches!(event, Event::LeftMouseDown { .. }) {
                "down"
            } else {
                "moved"
            };
            // 根树未覆盖到左栏元素时，视图级派发补链（先冲刷根链滞留的 effects）。
            let up_consumed =
                ctx.simulate_window_event(event.clone(), window_id, presenter.clone());
            ctx.force_drain_effects_for_probe();
            {
                let view_id = lp.id();
                let dispatched = panelui::event::DispatchedEvent::from(event.clone());
                let (view_handled, view_actions) = presenter
                    .borrow_mut()
                    .probe_dispatch_event_on_view(view_id, &dispatched, ctx);
                eprintln!(
                    "S16DBG view-dispatch {tag} root_consumed={up_consumed} handled={view_handled} actions={}",
                    view_actions.len()
                );
                for action in view_actions {
                    match action.kind {
                        DispatchedActionKind::Typed(boxed) => {
                            let is_lp = boxed
                                .as_any()
                                .downcast_ref::<crate::workspace::view::left_panel::LeftPanelAction>()
                                .is_some();
                            eprintln!("S16DBG view-action LeftPanelAction={is_lp}");
                            let chain = presenter.borrow().ancestors(action.view_id);
                            ctx.dispatch_typed_action(
                                window_id,
                                &chain,
                                boxed.as_ref(),
                                log::Level::Info,
                            );
                        }
                        DispatchedActionKind::Legacy { .. } => {}
                    }
                }
                ctx.force_drain_effects_for_probe();
            }
        }
        ctx.force_drain_effects_for_probe();
        Some(true)
    }

    /// headless 驱动造数：种一条带真视图与给定状态的会话（terminal view id 回传，
    /// 供 `probe_seed_activity` 定位同一块）。status_blocked=true → Blocked(waiting)，
    /// false → InProgress(working)；session_id 决定 `{agent}::{sid}` 认领键。
    #[doc(hidden)]
    pub fn seed_probe_session_full(
        ctx: &mut AppContext,
        window_id: WindowId,
        agent_key: &str,
        status_blocked: bool,
        session_id: Option<&str>,
    ) -> Option<panelui::EntityId> {
        use crate::terminal::cli_agent_sessions::{
            CLIAgentInputState, CLIAgentSession, CLIAgentSessionContext, CLIAgentSessionStatus,
            CLIAgentSessionsModel,
        };
        let agent = crate::terminal::CLIAgent::from_serialized_name(agent_key);
        if agent.to_serialized_name() != agent_key {
            return None;
        }
        let tv = ctx
            .views_of_type::<crate::terminal::TerminalView>(window_id)?
            .into_iter()
            .next()?;
        let terminal_view_id = tv.id();
        let model: panelui::ModelHandle<CLIAgentSessionsModel> =
            ctx.models_of_type().into_iter().next()?;
        model.update(ctx, |m, cx| {
            m.set_session(
                terminal_view_id,
                CLIAgentSession {
                    agent,
                    status: if status_blocked {
                        CLIAgentSessionStatus::Blocked {
                            message: Some("驱动：等待授权".to_owned()),
                        }
                    } else {
                        CLIAgentSessionStatus::InProgress
                    },
                    session_context: CLIAgentSessionContext {
                        session_id: session_id.map(str::to_owned),
                        ..Default::default()
                    },
                    input_state: CLIAgentInputState::Closed,
                    should_auto_toggle_input: false,
                    listener: None,
                    plugin_version: None,
                    remote_host: None,
                    draft_text: None,
                    custom_command_prefix: None,
                    probe_block: None,
                    detected_at: std::time::SystemTime::now(),
                },
                cx,
            );
        });
        Some(terminal_view_id)
    }

    /// headless 驱动造数：对某会话面板强制走真实未读采样链（盖 completed_ts /
    /// last_painted_at 戳并调基线）。count==0 为清零腿。
    #[doc(hidden)]
    pub fn probe_seed_activity(
        ctx: &mut AppContext,
        window_id: WindowId,
        terminal_view_id: panelui::EntityId,
        activity_offset_secs: i64,
        count: usize,
    ) -> Option<usize> {
        let lp = left_panel_view(ctx, window_id)?;
        lp.update(ctx, |lp, app| {
            lp.probe_seed_activity(app, terminal_view_id, activity_offset_secs, count)
        })
    }

    /// headless 驱动对账：按「{agent}::{key}」序列化名扫在册会话的 mood
    /// （0=idle 1=working 2=waiting）——与 `agent_session_mood` 同判据。
    #[doc(hidden)]
    pub fn probe_session_mood_by_key(ctx: &AppContext, key: &str) -> u8 {
        use crate::terminal::cli_agent_sessions::{CLIAgentSessionStatus, CLIAgentSessionsModel};
        let Some(model): Option<panelui::ModelHandle<CLIAgentSessionsModel>> =
            ctx.models_of_type().into_iter().next()
        else {
            return 0;
        };
        model.read(ctx, |m, _| {
            m.all_sessions()
                .filter(|s| s.agent.to_serialized_name() == key)
                .map(|s| match s.status {
                    CLIAgentSessionStatus::InProgress => 1u8,
                    CLIAgentSessionStatus::Blocked { .. } => 2,
                    CLIAgentSessionStatus::Success => 0,
                })
                .max()
                .unwrap_or(0)
        })
    }

    /// headless 驱动造数：往 roster 群缓存注入一个测试群（含给定成员 key），
    /// 让「群行点击 → 绑定活跃会话」正向链可在驱动里实测。仅 gui_drive 使用。
    pub fn seed_probe_group(
        ctx: &mut AppContext,
        window_id: WindowId,
        name: &str,
        cwd: &str,
        member_keys: &[&str],
    ) -> Option<String> {
        use panel_agent_group::contract::{AgentId, Group};
        let lp = left_panel_view(ctx, window_id)?;
        let mut group = Group::new(name, cwd).ok()?;
        for key in member_keys {
            if let Ok(aid) = AgentId::try_from(String::from(*key)) {
                let _ = group.add_member(aid);
            }
        }
        let id = group.id.as_str().to_owned();
        lp.update(ctx, move |lp, _cx| {
            lp.seed_group_for_probe(group.clone());
        });
        Some(id)
    }

    /// headless 驱动探测：名单缓存快照（选中态 / 缓存是否已清空 / 群名是否在缓存里）。
    pub fn roster_probe_state(
        ctx: &AppContext,
        window_id: WindowId,
        group_name: &str,
    ) -> Option<(bool, bool, bool)> {
        let lp = left_panel_view(ctx, window_id)?;
        Some(lp.read(ctx, |lp, _| lp.probe_roster_state(group_name)))
    }

    /// headless 驱动造数：走真链把测试群落盘到 groups_dir()（write_group_file
    /// = 渲染 + tmp + rename 原子写）。文件名含驱动标记，测完由删链清理。
    pub fn seed_group_on_disk(
        name: &str,
        cwd: &str,
        member_keys: &[&str],
    ) -> Option<(String, std::path::PathBuf)> {
        use panel_agent_group::contract::{AgentId, Group};
        let mut group = Group::new(name, cwd).ok()?;
        for key in member_keys {
            // 裸序列化名（"Claude"）**本来就符合** AgentId 契约（try_from 只查非空
            // 与 ≤128，见 contract.rs string_id!）——旧注释「需实例后缀」是误判。
            // build 优先保留校验语义，from_raw 兜给未来更严的形态留余地。
            let key = key.to_string();
            let aid = AgentId::build(key.clone()).unwrap_or_else(|_| AgentId::from_raw(key));
            let _ = group.add_member(aid);
        }
        let dir = crate::ai::agent_group::groups_dir();
        let path = panel_agent_group::groups_file::write_group_file(&dir, &group).ok()?;
        let reread = panel_agent_group::groups_file::load_groups_dir(&dir);
        log::info!(
            "seed 群 id={} path={} exists={} 含id={}",
            group.id.as_str(),
            path.display(),
            path.exists(),
            reread
                .groups
                .iter()
                .any(|g| g.id.as_str() == group.id.as_str()),
        );
        Some((group.id.as_str().to_owned(), path))
    }

    /// headless 驱动造数：走真链把测试角色落盘到 roles_dir()。返回 (role id, 路径)。
    #[doc(hidden)]
    pub fn seed_role_on_disk(
        name: &str,
        description: &str,
        persona: &str,
    ) -> Option<(String, std::path::PathBuf)> {
        use panel_agent_group::contract::{NewRole, Role, RoleColor};
        let role = Role::create(NewRole {
            name: name.to_owned(),
            description: description.to_owned(),
            persona: persona.to_owned(),
            model: None,
            color: RoleColor::from_index(0),
            magpie_route: None,
            builtin: true,
        })
        .ok()?;
        let dir = crate::ai::agent_group::roles_dir();
        let path = panel_agent_group::roles_file::write_role_file(&dir, &role).ok()?;
        // 载体读回口径：id 真值归一为文件名 `--{id8}` 段（parse→render 往返保真），
        // 驱动断言统一使用该 short 形态。
        let short = panel_agent_group::roles_file::load_roles_dir(&dir)
            .roles
            .into_iter()
            .find(|r| r.name == name)
            .map(|r| r.id.as_str().to_owned())?;
        log::info!("seed 角色 short={short} path={}", path.display());
        Some((short, path))
    }

    /// headless 驱动探测：磁盘角色档的模型名真值（按名字查；无档=None，
    /// 有档未设模型=Some(None)）。U21 model 表单入口验收腿用。
    #[doc(hidden)]
    pub fn probe_role_model_on_disk(name: &str) -> Option<Option<String>> {
        let dir = crate::ai::agent_group::roles_dir();
        let outcome = panel_agent_group::roles_file::load_roles_dir(&dir);
        outcome
            .roles
            .into_iter()
            .find(|r| r.name == name)
            .map(|r| r.model)
    }

    /// T1c：当前生效主题的 background RGB（`user_config` 是私有模块，bin 侧经此取）。
    pub fn probe_active_theme_bg_rgb(ctx: &AppContext) -> [u8; 3] {
        use crate::settings::{active_theme_kind, ThemeSettings};
        use crate::themes::theme::ThemeKind;
        use panelui::SingletonEntity as _;
        let kind = active_theme_kind(ThemeSettings::as_ref(ctx), ctx);
        let theme = match &kind {
            ThemeKind::InMemory(m) => m.theme(),
            _ => crate::user_config::PanelConfig::as_ref(ctx)
                .theme_config()
                .theme(&kind),
        };
        let c = theme.background().into_solid();
        [c.r, c.g, c.b]
    }

    /// T1c 诊断：直接读 ThemeSettings 各字段当前值（绕开 active_theme_kind 推导）。
    #[doc(hidden)]
    pub fn probe_theme_settings_values(ctx: &AppContext) -> (String, bool, String) {
        use crate::settings::ThemeSettings;
        use panelui::SingletonEntity as _;
        use settings::Setting as _;
        let s = ThemeSettings::as_ref(ctx);
        (
            format!("{:?}", s.theme_kind.value()),
            *s.use_system_theme.value(),
            format!("{:?}", s.selected_system_themes.value()),
        )
    }

    /// T1c：Appearance 渲染真值源的 background RGB（与 probe_active_theme_bg_rgb 对照，
    /// 可二分「设置端已翻但 Appearance 未同步」vs「两端同步但场景未重绘」）。
    #[doc(hidden)]
    pub fn probe_appearance_bg_rgb(ctx: &AppContext) -> [u8; 3] {
        use panelui::SingletonEntity as _;
        let c = crate::Appearance::as_ref(ctx)
            .theme()
            .background()
            .into_solid();
        [c.r, c.g, c.b]
    }

    thread_local! {
        /// T1c 诊断：订阅回调进入次数（fail 行取证「从未挂上」vs「挂上没触发」）。
        pub static AM_SUB_ENTER_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// T1c 诊断：当前 AppContext 里 ThemeSettings(entity) 的订阅条目数。
    #[doc(hidden)]
    pub fn probe_theme_sub_count(ctx: &AppContext) -> usize {
        use crate::settings::ThemeSettings;
        use panelui::SingletonEntity as _;
        ctx.subscription_count_for_model(ThemeSettings::handle(ctx).id())
    }

    /// T1c：headless probe 初始化只登记了 Appearance/AppearanceManager 单例、没跑
    /// settings::init 的订阅接线（本文件 init_probe_singletons 注释自证）——真实链
    /// （appearance.rs:43）里 ThemeSettings→refresh_theme_state→Appearance::set_theme
    /// 在驱动环境断在订阅这一环。按真实链同式补挂订阅，让换肤像素腿验的是应用同款
    /// 联动而不是绕过它。只在 T1 块首调用一次（早于任何 set_value；驱动全程无其他
    /// ThemeSettings 订阅方）。headless 没有平台帧循环兜底 flush，dispatch/update
    /// 收尾的投递受 pending_flushes 嵌套门控，驱动侧须在取数前显式排空。
    #[doc(hidden)]
    pub fn probe_ensure_appearance_manager(ctx: &mut AppContext) -> bool {
        use crate::appearance::AppearanceManager;
        use crate::settings::ThemeSettings;
        use panelui::SingletonEntity as _;
        let handle = ThemeSettings::handle(ctx);
        // AppearanceManager 单例在 probe init 已登记（lib.rs:1826 appearance::register）；
        // 取既有 handle 闭包捕获，避免嵌套 update 里再查句柄。
        let am_handle = AppearanceManager::handle(ctx);
        // 挂载即排空：真实链里 settings::init 的订阅早于一切驱动期写设置；probe 补挂
        // 晚于 init，期间滞留的 ThemeSettings 事件（携带旧值）若留到 T1c dispatch 后
        // 一起投递，会用陈旧值覆盖 Appearance（headless 实测坐实）。先清历史再挂新链。
        ctx.force_drain_effects_for_probe();
        ctx.subscribe_to_model(&handle, move |_me, _event, ctx| {
            AM_SUB_ENTER_COUNT.with(|c| c.set(c.get() + 1));
            am_handle.update(ctx, |am, cx| am.refresh_theme_state(cx));
            // set_theme 的 invalidate_all_views effect 同样会被嵌套门控掐断；
            // 真实链下一帧 update_windows 必做这件事，headless 显式补做。
            ctx.invalidate_all_views();
        });
        true
    }

    /// T1c：workspace 根容器实际铺的 background fill（get_terminal_background_fill
    /// 同式：theme.background() × window background_opacity），返回 (rgb, alpha)。
    /// 光栅器按 src-over 合成该 rect，像素判据必须用这个真值而不是主题裸色。
    pub fn probe_root_bg_fill(ctx: &AppContext, window_id: WindowId) -> ([u8; 3], u8) {
        use crate::window_settings::WindowSettings;
        use panelui::SingletonEntity as _;
        let theme = crate::Appearance::as_ref(ctx).theme();
        let opacity = WindowSettings::as_ref(ctx)
            .background_opacity
            .effective_opacity(window_id, ctx);
        let c = theme.background().with_opacity(opacity).into_solid();
        ([c.r, c.g, c.b], c.a)
    }

    pub fn right_panel_action(
        ctx: &mut AppContext,
        window_id: WindowId,
        action: RightPanelAction,
    ) -> Option<RightPanelActiveView> {
        let rp = right_panel_view(ctx, window_id)?;
        rp.update(ctx, move |rp, cx| rp.handle_action(&action, cx));
        Some(rp.read(ctx, |rp, _| rp.active_tab()))
    }

    pub fn file_tree_view(
        ctx: &AppContext,
        pane_group_id: EntityId,
    ) -> Option<ViewHandle<FileTreeView>> {
        // WorkingDirectoriesModel 是 per-workspace 普通模型（非单例），按类型枚举取实例。
        let wd: ModelHandle<WorkingDirectoriesModel> = ctx.models_of_type().into_iter().next()?;
        wd.read(ctx, |m: &WorkingDirectoriesModel, _cx| {
            m.get_file_tree_view(pane_group_id)
        })
    }

    /// OMJF-00000 品牌脸验收探针：查「左栏会不会给这个 agent 画脸」。
    /// 直调生产判据 `brand_face_decidable`（与 brand_face / render_role_face /
    /// member_face / render_agent_pick_row 同源），不在测试侧另写一份规则。
    /// 入参用枚举而非序列化名，避免 `from_serialized_name` 的 serde 口径引入歧义。
    pub fn roster_brand_face(agent: crate::terminal::CLIAgent) -> bool {
        crate::workspace::view::left_panel::brand_face_decidable(agent)
    }

    /// 取该 agent 期望的品牌字形（`CLIAgent::icon()` 原值），供验收腿比对
    /// 「左栏画的确实是这张 logo，而不是换色剪影」。
    pub fn roster_brand_glyph(agent: crate::terminal::CLIAgent) -> Option<String> {
        agent.icon().map(|icon| format!("{icon:?}"))
    }

    /// OMJF-00000 R-1 生产者存在性证明：返回该 agent 品牌字形对应的 bundled SVG
    /// 源码树路径。图标走 `elements::Icon` → `AssetSource::Bundled` 异步栅格化，
    /// headless 单帧内资源恒为 `Loading`（`repaint_after_load` 只排队不出图），
    /// 所以像素图无法证明「logo 真能画出来」；改为直接验资源文件本体存在且非空。
    /// headless 驱动验收用：把品牌 logo 的 SVG 字节交给与生产同一份 usvg 解析器，
    /// 只问「能不能解析」。用来挡住「文件在且非空、但内容写坏」这一类
    /// 存在性检查与像素检查都看不见的缺陷（见 `panelui::image_cache::probe_svg_parses`
    /// 的 trae.svg 实测案例）。
    /// headless 驱动验收用：按 `ROLE_COLORS` 顺序取**生产表**里的八张头像资产路径。
    /// 验收腿拿它去核对「文件实存、真是 128×128、八张互不相同」，而不是在腿里
    /// 再抄一份文件名——抄一份就是两处真相（表改了，腿还绿）。
    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn probe_role_face_seals() -> Vec<&'static str> {
        panel_agent_group::contract::ROLE_COLORS
            .iter()
            .map(|c| crate::workspace::view::left_panel::role_face_seal(*c))
            .collect()
    }

    #[cfg(feature = "gui_drive")]
    #[doc(hidden)]
    pub fn probe_svg_parses(data: &[u8]) -> Result<(), String> {
        panelui::image_cache::probe_svg_parses(data)
    }

    pub fn roster_brand_svg_path(agent: crate::terminal::CLIAgent) -> Option<&'static str> {
        agent.icon().map(|icon| -> &'static str { icon.into() })
    }

    // ======================================================================
    // OMJF-00000 三处修复的验收面（master 移植后新增，融合分支没有这些腿）
    // ======================================================================

    /// 验收腿1（需求2 悬停跑马灯）：让竖排页签真渲一遍，取回
    /// `render_pane_title_slot` 在构造外层 `Hoverable` 处记下的配对
    /// （外层 Arc 指针 vs 标题子树里 `MarqueeTextElement` 实际持有的 Arc 指针）。
    ///
    /// 刻意不走「整窗元素树遍历」：那要给 panelui 二十多个容器元素逐个开
    /// `probe_visit_children`，生产面铺得太宽；而配对关系唯一的决策点就在这一个
    /// 函数里，就地取证的判据更强、也更贴被测代码。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_marquee_hover_captures(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Vec<crate::workspace::view::MarqueeHoverCapture> {
        // 清掉上一帧残留，否则会把旧 pane 的配对当成本帧证据。
        let stale = crate::workspace::view::probe_drain_marquee_hover_captures().len();
        log::debug!("[gui_drive] marquee captures: dropped {stale} stale");
        let Ok(elements) = ctx.render_views(window_id) else {
            return Vec::new();
        };
        drop(elements);
        crate::workspace::view::probe_drain_marquee_hover_captures()
    }

    /// 验收腿2/3/4 共用：取当前活动 PaneGroup 里第一个可见终端视图句柄。
    #[cfg(feature = "gui_drive")]
    fn active_terminal_view(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<panelui::ViewHandle<crate::terminal::TerminalView>> {
        use crate::workspace::view::Workspace;
        let ws = ctx.root_view::<Workspace>(window_id)?;
        let pg = ws.read(ctx, |w, _| w.active_tab_pane_group().clone());
        let view = pg.read(ctx, |pg, cx| pg.visible_terminal_views(cx).into_iter().next())?;
        Some(view)
    }

    #[cfg(all(feature = "gui_drive", feature = "task_handoff"))]
    pub fn seed_task_receiver(
        ctx: &mut AppContext,
        window: WindowId,
        token: &str,
        parent: Option<crate::ai::agent::conversation::AIConversationId>,
    ) -> Option<crate::ai::agent::conversation::AIConversationId> {
        use crate::ai::blocklist::BlocklistAIHistoryModel;
        use panelui::SingletonEntity;
        let view = active_terminal_view(ctx, window)?;
        BlocklistAIHistoryModel::handle(ctx).update(ctx, |history, cx| {
            let id = history.start_new_conversation(view.id(), false, false, false, cx);
            if let Some(parent) = parent {
                history.set_parent_for_conversation(id, parent);
            }
            history
                .set_server_conversation_token_for_conversation(id, token.into())
                .then_some(id)
        })
    }

    #[cfg(all(feature = "gui_drive", feature = "task_handoff"))]
    pub fn select_task_receiver(
        ctx: &mut AppContext,
        window: WindowId,
        id: crate::ai::agent::conversation::AIConversationId,
        replay: bool,
    ) -> Option<()> {
        let view = active_terminal_view(ctx, window)?;
        use crate::ai::blocklist::agent_view::AgentViewEntryOrigin;
        let origin = if replay {
            AgentViewEntryOrigin::RestoreExistingConversation
        } else {
            AgentViewEntryOrigin::ConversationSelector
        };
        view.update(ctx, |v, cx| {
            v.enter_agent_view_for_conversation(None, origin, id, cx)
        });
        ctx.force_drain_effects_for_probe();
        (view.read(ctx, |v, cx| v.active_conversation_id(cx)) == Some(id)).then_some(())
    }

    /// Isolated stand-in for a host-owned child callback. Only the driver seeds runs.
    #[cfg(all(feature = "gui_drive", feature = "task_handoff"))]
    pub struct ProbeFinishOrigin(
        crate::ai::blocklist::orchestration_events::task_handoff::HostTaskRun,
    );

    #[cfg(all(feature = "gui_drive", feature = "task_handoff"))]
    pub fn seed_finish_origin(
        ctx: &mut AppContext,
        window: WindowId,
        conversation: crate::ai::agent::conversation::AIConversationId,
    ) -> Option<ProbeFinishOrigin> {
        use crate::ai::blocklist::{
            orchestration_events::task_handoff::HostTaskRun, BlocklistAIHistoryModel,
        };
        use panelui::SingletonEntity;
        let view = active_terminal_view(ctx, window)?;
        let run = uuid::Uuid::new_v4().to_string().parse().ok()?;
        BlocklistAIHistoryModel::handle(ctx).update(ctx, |history, _| {
            history.conversation_mut(&conversation)?.set_task_id(run);
            Some(())
        })?;
        let controller = view.read(ctx, |v, _| v.ai_controller().clone());
        controller.update(ctx, |c, cx| c.set_ambient_agent_task_id(Some(run), cx));
        view.read(ctx, |v, cx| HostTaskRun::capture(v, cx))
            .map(ProbeFinishOrigin)
    }

    #[cfg(all(feature = "gui_drive", feature = "task_handoff", unix))]
    pub fn start_pty_finish_probe(
        ctx: &mut AppContext,
        window: WindowId,
        source: crate::ai::agent::conversation::AIConversationId,
    ) -> anyhow::Result<()> {
        use crate::ai::{agent::StartAgentExecutionMode, blocklist::StartAgentRequest};
        let view = active_terminal_view(ctx, window)
            .ok_or_else(|| anyhow::anyhow!("missing source terminal"))?;
        anyhow::ensure!(
            view.as_ref(ctx).active_session_shell_type(ctx).is_some(),
            "source shell has not bootstrapped"
        );
        view.update(ctx, |_, cx| {
            cx.emit(crate::terminal::Event::StartAgentConversation(
                StartAgentRequest {
                    id: Default::default(),
                    name: "runtime-accept".into(),
                    prompt: "local-finish-probe".into(),
                    execution_mode: StartAgentExecutionMode::Local {
                        harness_type: Some("qoder".into()),
                        model_id: None,
                        role_name: None,
                    },
                    lifecycle_subscription: None,
                    parent_conversation_id: source,
                    parent_run_id: None,
                },
            ))
        });
        Ok(())
    }

    #[cfg(all(feature = "gui_drive", feature = "task_handoff", unix))]
    pub fn reveal_pty_finish_child(
        ctx: &mut AppContext,
        window: WindowId,
        token: &str,
    ) -> Option<crate::ai::agent::conversation::AIConversationId> {
        use crate::ai::blocklist::BlocklistAIHistoryModel;
        use panelui::SingletonEntity;
        let conversation =
            BlocklistAIHistoryModel::as_ref(ctx).conversation_id_for_agent_id(token)?;
        let parent = active_terminal_view(ctx, window)?;
        parent.update(ctx, |_, cx| {
            cx.emit(crate::terminal::Event::SwapPaneToConversation {
                conversation_id: conversation,
            })
        });
        ctx.force_drain_effects_for_probe();
        Some(conversation)
    }

    #[cfg(all(feature = "gui_drive", feature = "task_handoff", unix))]
    pub fn prepare_probe_finish_child(
        ctx: &mut AppContext,
        window: WindowId,
        conversation: crate::ai::agent::conversation::AIConversationId,
    ) -> Result<std::collections::HashMap<std::ffi::OsString, std::ffi::OsString>, String> {
        use crate::ai::blocklist::{
            orchestration_events::OrchestrationEventService, BlocklistAIHistoryModel,
        };
        use crate::pane_group::pane::local_harness_launch::prepare_local_harness_child_launch;
        use crate::server::server_api::ServerApiProvider;
        use panelui::SingletonEntity;
        let view = active_terminal_view(ctx, window).ok_or("missing terminal")?;
        let launch = futures::executor::block_on(prepare_local_harness_child_launch(
            "controlled local CLI exercise".into(),
            "qoder".into(),
            None,
            None,
            None,
            None,
            Some(crate::terminal::shell::ShellType::Zsh),
            None,
            ServerApiProvider::as_ref(ctx).get_ai_client(),
        ))?;
        let run = launch.task_id;
        println!(
            "prepared local child: conversation={conversation} run={run} command={}",
            launch.command
        );
        BlocklistAIHistoryModel::handle(ctx).update(ctx, |history, cx| {
            history.assign_run_id_for_conversation(
                conversation,
                launch.run_id,
                Some(run),
                view.id(),
                cx,
            );
        });
        view.as_ref(ctx)
            .ai_controller()
            .clone()
            .update(ctx, |c, cx| c.set_ambient_agent_task_id(Some(run), cx));
        OrchestrationEventService::handle(ctx).update(ctx, |service, cx| {
            service.register_finish_channel(launch.finish_channel, &view, conversation, run, cx);
        });
        Ok(launch.env_vars)
    }

    #[cfg(all(feature = "gui_drive", feature = "task_handoff"))]
    pub fn probe_finish_receipt(
        ctx: &mut AppContext,
        origin: Option<&ProbeFinishOrigin>,
        task: &panel_agent_group::TaskId,
        attempt: uuid::Uuid,
        status: panel_cli::harness_support::TaskStatus,
    ) -> Result<bool, String> {
        use crate::ai::blocklist::orchestration_events::OrchestrationEventService;
        use panelui::SingletonEntity;
        OrchestrationEventService::handle(ctx).update(ctx, |service, cx| {
            service.finish_accepted_task(origin.map(|o| &o.0), task, attempt, status, cx)
        })
    }

    #[cfg(all(feature = "gui_drive", feature = "task_handoff"))]
    pub fn probe_local_finish_client(ctx: &AppContext) -> Result<(), String> {
        use crate::server::server_api::ServerApiProvider;
        use futures::FutureExt;
        use panelui::SingletonEntity;
        ServerApiProvider::as_ref(ctx)
            .get_harness_support_client()
            .finish_task(true, "isolated driver finish")
            .now_or_never()
            .ok_or("local finish did not return synchronously")?
            .map_err(|e| e.to_string())
    }

    #[cfg(all(feature = "gui_drive", feature = "task_handoff"))]
    pub fn probe_handoff_body(
        ctx: &AppContext,
        target: crate::ai::agent::conversation::AIConversationId,
        title: &str,
    ) -> Option<String> {
        use crate::ai::blocklist::orchestration_events::OrchestrationEventService;
        use panelui::SingletonEntity;
        OrchestrationEventService::as_ref(ctx)
            .probe_message_body(target, title)
            .map(str::to_owned)
    }

    #[cfg(all(feature = "gui_drive", feature = "task_handoff"))]
    pub fn exhaust_offer_delivery(
        ctx: &mut AppContext,
        target: crate::ai::agent::conversation::AIConversationId,
    ) -> bool {
        use crate::ai::blocklist::orchestration_events::OrchestrationEventService;
        use panelui::SingletonEntity;
        OrchestrationEventService::handle(ctx).update(ctx, |service, cx| {
            for _ in 0..3 {
                if service.drain_events_for_request(target, cx).is_none() {
                    return false;
                }
                service.requeue_awaiting_events(target, cx);
            }
            true
        })
    }

    #[cfg(all(feature = "gui_drive", feature = "task_handoff"))]
    pub fn stale_offer_action(
        ctx: &mut AppContext,
        window: WindowId,
        task: &panel_agent_group::TaskId,
        target: crate::ai::agent::conversation::AIConversationId,
    ) -> Option<uuid::Uuid> {
        use crate::ai::blocklist::orchestration_events::OrchestrationEventService;
        use panelui::SingletonEntity;
        let view = active_terminal_view(ctx, window)?;
        let action = OrchestrationEventService::as_ref(ctx)
            .offers_for(target, view.id())
            .find(|(t, _, _)| t.id == *task)
            .map(|(_, attempt, message)| {
                (
                    attempt,
                    crate::terminal::view::TerminalAction::AcceptTaskOffer(
                        task.clone(),
                        attempt,
                        message.to_owned(),
                    ),
                )
            })?;
        ctx.dispatch_typed_action_for_view(window, view.id(), &action.1);
        ctx.force_drain_effects_for_probe();
        Some(action.0)
    }

    /// 验收腿2/3：把一条合成 CLI agent 会话按**真实终端视图 id** 装进
    /// `CLIAgentSessionsModel`。与 `seed_probe_session` 的区别是后者用
    /// `EntityId::new()` 造了个对不上任何 pane 的键，页签取标题时根本查不到，
    /// 因此测不到 `bound_agent_session_id` 这条链。
    ///
    /// `session_id = None` 正是需求1 的真实场景：CLI 插件未安装、插件事件链没上报
    /// session_id，此时 `bound_agent_session_id` 必须靠 cwd + detected_at 下界认领。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_seed_cli_session_for_active_terminal(
        ctx: &mut AppContext,
        window_id: WindowId,
        cwd: &str,
        session_id: Option<&str>,
        detected_at: std::time::SystemTime,
    ) -> Option<String> {
        use crate::terminal::cli_agent_sessions::{
            CLIAgentInputState, CLIAgentSession, CLIAgentSessionContext, CLIAgentSessionStatus,
            CLIAgentSessionsModel,
        };
        let view = active_terminal_view(ctx, window_id)?;
        let view_id = view.id();
        let agent = crate::terminal::CLIAgent::Claude;
        let model: panelui::ModelHandle<CLIAgentSessionsModel> =
            ctx.models_of_type().into_iter().next()?;
        let cwd = cwd.to_owned();
        let session_id = session_id.map(str::to_owned);
        model.update(ctx, |m, cx| {
            m.set_session(
                view_id,
                CLIAgentSession {
                    agent,
                    status: CLIAgentSessionStatus::InProgress,
                    session_context: CLIAgentSessionContext {
                        cwd: Some(cwd),
                        session_id,
                        ..Default::default()
                    },
                    input_state: CLIAgentInputState::Closed,
                    should_auto_toggle_input: false,
                    listener: None,
                    plugin_version: None,
                    remote_host: None,
                    draft_text: None,
                    custom_command_prefix: None,
                    probe_block: None,
                    detected_at,
                },
                cx,
            );
        });
        Some(format!("{view_id:?}"))
    }

    /// 验收腿2/3：直接调被测对象 `TerminalView::bound_agent_session_id`。
    /// 外层 Option = 有没有活动终端 pane；内层 Option = 认领到会话没有。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_bound_agent_session_id(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<Option<String>> {
        let view = active_terminal_view(ctx, window_id)?;
        Some(view.read(ctx, |v, cx| v.bound_agent_session_id(cx)))
    }

    /// 验收腿2/3：直接调被测对象 `TerminalView::preferred_tab_title`。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_preferred_tab_title(ctx: &AppContext, window_id: WindowId) -> Option<String> {
        let view = active_terminal_view(ctx, window_id)?;
        Some(view.read(ctx, |v, cx| v.preferred_tab_title(cx)))
    }

    /// 验收腿2/3：活动 pane 的工作目录（用来断言「标题不是目录名」）。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_display_working_directory(
        ctx: &AppContext,
        window_id: WindowId,
    ) -> Option<Option<String>> {
        let view = active_terminal_view(ctx, window_id)?;
        Some(view.read(ctx, |v, cx| v.display_working_directory(cx)))
    }

    /// 验收腿4：走真实改名入口 `TerminalView::rename_current_conversation`，
    /// 把 `TabRenamePersistence` 翻成可读串回传（Err 带原因）。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_rename_active_terminal_tab(
        ctx: &mut AppContext,
        window_id: WindowId,
        title: &str,
    ) -> Option<Result<&'static str, String>> {
        let view = active_terminal_view(ctx, window_id)?;
        let title = title.to_owned();
        Some(view.update(ctx, |v, cx| {
            match v.rename_current_conversation(&title, cx) {
                Ok(crate::terminal::view::TabRenamePersistence::Durable) => Ok("Durable"),
                Ok(crate::terminal::view::TabRenamePersistence::DisplayOnly) => Ok("DisplayOnly"),
                Err(e) => Err(e),
            }
        }))
    }

    /// 验收腿2/3/4 造数前置：在隔离 HOME 下种一份**合成** Claude 会话档，
    /// 形态与真 CLI 一致——头部若干条系统元记录（`mode` / `permission-mode` /
    /// `file-history-snapshot`，都会被解析器跳过），之后才是一条 `type=="user"`
    /// 的真实文本。目录名用 CLI 的编码口径（`/` → `-`）。
    ///
    /// 只写 `HOME`（驱动侧已强制指向 /tmp 下的隔离目录）指向的 projects 目录，
    /// 绝不读、也绝不复制用户真实 `~/.claude/projects` 里的任何会话内容。
    ///
    /// 返回 (session_id, jsonl 路径, 编码后的 projects 子目录)。
    /// `mtime` 用于反例腿：把文件修改时间钉到指定时刻（模拟「旧会话」）。
    /// 把文件 mtime 设成指定时刻（unix `utimes`，µs 粒度）。返回 Err 描述。
    #[cfg(feature = "gui_drive")]
    fn set_mtime(path: &std::path::Path, when: std::time::SystemTime) -> Option<()> {
        let dur = when
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        #[cfg(unix)]
        {
            let tv = [
                libc::timeval {
                    tv_sec: dur.as_secs() as libc::time_t,
                    tv_usec: dur.subsec_micros() as libc::suseconds_t,
                },
                libc::timeval {
                    tv_sec: dur.as_secs() as libc::time_t,
                    tv_usec: dur.subsec_micros() as libc::suseconds_t,
                },
            ];
            let c = match std::ffi::CString::new(path.to_string_lossy().into_owned()) {
                Ok(c) => c,
                Err(_) => return None,
            };
            // SAFETY: `c` is a valid NUL-terminated path and `tv` is a live
            // 2-element array passed with the length `utimes` expects.
            let rc = unsafe { libc::utimes(c.as_ptr(), tv.as_ptr()) };
            if rc == 0 {
                Some(())
            } else {
                None
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (path, when);
            None
        }
    }

    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_write_synthetic_session(
        session_dir: &std::path::Path,
        session_id: &str,
        user_text: &str,
        mtime: std::time::SystemTime,
    ) -> Option<(String, String, String)> {
        use std::io::Write;

        let encoded = session_dir
            .to_string_lossy()
            .replace('/', "-");
        let home = dirs::home_dir()?;
        let projects = home.join(".claude").join("projects");
        let target_dir = projects.join(&encoded);
        std::fs::create_dir_all(&target_dir).ok()?;
        let file_path = target_dir.join(format!("{session_id}.jsonl"));

        let lines = [
            format!(r#"{{"type":"mode","mode":"normal","sessionId":"{session_id}"}}"#),
            format!(r#"{{"type":"permission-mode","permissionMode":"default"}}"#),
            format!(
                r#"{{"type":"file-history-snapshot","messageId":"{}","snapshot":{{"traceHash":"0000"}}}}"#,
                session_id
            ),
            format!(
                r#"{{"type":"user","message":{{"role":"user","content":"{escaped}"}},"cwd":"{}","sessionId":"{session_id}"}}"#,
                session_dir.to_string_lossy().replace('\\', "\\\\"),
                escaped = user_text.replace('\\', "\\\\").replace('"', "\\\"")
            ),
        ];
        let mut f = std::fs::File::create(&file_path).ok()?;
        for line in &lines {
            f.write_all(line.as_bytes()).ok()?;
            f.write_all(b"\n").ok()?;
        }
        f.flush().ok()?;
        drop(f);

        // 把 mtime 钉到调用方指定的时刻（正例=晚于 detected_at，反例=早于）。
        // 用已有的 libc 依赖（`utimes`，µs 粒度足够），不为此新增 crate。
        if set_mtime(&file_path, mtime).is_none() {
            return None;
        }

        Some((
            session_id.to_owned(),
            file_path.to_string_lossy().into_owned(),
            target_dir.to_string_lossy().into_owned(),
        ))
    }

    /// 验收腿2/3：种完合成档后强制外部会话索引重扫，并轮询等待本 cwd 命中
    /// `expected_session_id`（扫描在后台线程做，是真实生产链路，不能同步假定完成）。
    /// 返回 (是否命中, 该目录索引到的会话数, 等待轮次)。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_rescan_and_wait_for_session(
        cwd: &std::path::Path,
        expected_session_id: &str,
        max_polls: usize,
    ) -> (bool, usize, usize) {
        use crate::ai::blocklist::external_agent_scanner::global_cache;

        let cache = global_cache();
        let polled = cache.invalidate_last_scan_for_probe();
        let mut hits = 0usize;
        for i in 0..max_polls {
            let sessions = cache.sessions_for_directory(cwd);
            hits = sessions.iter().filter(|s| s.session_id == expected_session_id).count();
            if hits > 0 {
                return (true, sessions.len(), i + 1);
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let sessions = cache.sessions_for_directory(cwd);
        (hits > 0, sessions.len(), max_polls + usize::from(!polled))
    }

    /// 验收腿2/3：按 session_id 查索引里的标题（确认合成档的首条用户消息真被解析出来）。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_session_title_by_id(session_id: &str) -> Option<String> {
        crate::ai::blocklist::external_agent_scanner::global_cache()
            .session_title_by_id(session_id)
    }

    /// 验收腿4：`external_cli_session_title_overrides.json` 的落盘路径。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_manual_title_override_path() -> Option<String> {
        let dir = panel_core::paths::secure_state_dir()
            .unwrap_or_else(panel_core::paths::state_dir);
        Some(dir.join("external_cli_session_title_overrides.json").to_string_lossy().into_owned())
    }

    /// 验收腿4：**从磁盘回读** override 档，拿 session_id 对应的手动标题。
    /// 刻意不复用内存里的 MANUAL_SESSION_TITLES——那证明不了「真落盘」。
    #[doc(hidden)]
    #[cfg(feature = "gui_drive")]
    pub fn probe_read_manual_title_override(session_id: &str) -> Option<String> {
        let path = probe_manual_title_override_path()?;
        let bytes = std::fs::read(&path).ok()?;
        let map: std::collections::HashMap<String, String> =
            serde_json::from_slice(&bytes).ok()?;
        map.get(session_id).cloned()
    }
}
