use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai::skills::ParsedSkill;
use anyhow::{anyhow, Context as _};
use panel_cli::agent::{Harness, OutputFormat};
use panel_cli::mcp::MCPSpec;
use panel_cli::share::ShareRequest;
use panel_core::features::FeatureFlag;
use panel_core::{report_error, report_if_error, safe_debug, safe_error, safe_info};
use panel_graphql::ai::AgentTaskState;
use panel_managed_secrets::ManagedSecretValue;
use panelui::r#async::{FutureExt, TimeoutError};
use panelui::{AppContext, Entity, ModelContext, ModelHandle, ModelSpawner, SingletonEntity};
use futures::channel::oneshot;
use futures::FutureExt as _;
use oneshot::Canceled;
use uuid::Uuid;

use crate::ai::agent::conversation::AIConversationId;
use crate::ai::agent::{CancellationReason, RenderableAIError};
use crate::ai::agent_sdk::driver::harness::{
    harness_model_env_vars, task_env_vars, HarnessCleanupDisposition, HarnessKind, HarnessRunner,
    ResumePayload, SavePoint, ThirdPartyHarness, ThirdPartyHarnessTelemetryEvent,
};
use crate::ai::agent_sdk::setup_observability::{SetupClientEventReporter, SetupStep};
use crate::ai::ambient_agent_types::task::HarnessModelConfig;
use crate::ai::ambient_agent_types::AmbientAgentTaskId;
use crate::ai::blocklist::local_agent_task_sync_model::LocalAgentTaskSyncModel;
use crate::ai::blocklist::orchestration_event_streamer::{
    register_agent_event_consumer, unregister_agent_event_consumer,
};
use crate::ai::blocklist::BlocklistAIHistoryModel;
use crate::ai::cloud_environments::{
    AmbientAgentEnvironment, CloudAmbientAgentEnvironment, GithubRepo,
};
use crate::ai::llms::LLMId;
use crate::ai::mcp::parsing::{normalize_mcp_json, resolve_json, ParsedTemplatableMCPServerResult};
use crate::ai::mcp::{
    JSONMCPServer, TemplatableMCPServerInstallation, TemplatableMCPServerManager,
};
use crate::ai::skills::resolve_skill_repos;
use crate::auth::AuthStateProvider;
use crate::local_storage_types::{CloudObject, CloudObjectLookup};
use crate::server::server_api::ai::AIClient;
use crate::server::server_api::harness_support::{
    HarnessSupportClient, ResolvePromptAttachedSkill, ResolvePromptRequest,
};
use crate::server::server_api::ServerApiProvider;
use crate::terminal::cli_agent_sessions::plugin_manager::{
    plugin_manager_for, CliAgentPluginManager,
};
use crate::terminal::cli_agent_sessions::{
    CLIAgentSessionStatus, CLIAgentSessionsModel, CLIAgentSessionsModelEvent,
};
use crate::terminal::model::BlockId;
use crate::terminal::view::ConversationRestorationInNewPaneType;

pub(crate) mod attachments;
pub(crate) mod environment;
mod error_classification;
pub(crate) mod git_credentials;
pub(crate) mod harness;
mod harness_output_monitor;
pub(super) mod output;
mod snapshot;
pub(crate) mod terminal;

use environment::PrepareEnvironmentError;
use terminal::TerminalDriverEvent;

const HARNESS_SAVE_INTERVAL: Duration = Duration::from_secs(30);
/// Timeout for individual harness auth preflight commands.
const PREFLIGHT_CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const SETUP_FAILED_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Signals to Claude child-harness hooks that Panel already owns the background
/// message-listener lifecycle, so the plugin should reuse the shared state
/// files instead of spawning and cleaning up its own listener.
///
/// When this variable is absent, the Claude plugin falls back to its legacy
/// self-managed listener path so older Panel builds and standalone plugin
/// invocations keep working.
pub(crate) const OZ_MESSAGE_LISTENER_MANAGED_EXTERNALLY_ENV: &str =
    "OZ_MESSAGE_LISTENER_MANAGED_EXTERNALLY";
/// Optional root directory for the per-session Claude message-listener state
/// that Panel and the Claude hook scripts share.
pub(crate) const OZ_MESSAGE_LISTENER_STATE_ROOT_ENV: &str = "OZ_MESSAGE_LISTENER_STATE_ROOT";
// Keep exporting the legacy `OZ_PARENT_*` names to child hooks until the
// external Claude plugin has fully migrated to the canonical
// `OZ_MESSAGE_LISTENER_*` names.
const LEGACY_OZ_PARENT_LISTENER_MANAGED_EXTERNALLY_ENV: &str =
    "OZ_PARENT_LISTENER_MANAGED_EXTERNALLY";
const LEGACY_OZ_PARENT_STATE_ROOT_ENV: &str = "OZ_PARENT_STATE_ROOT";

/// IdleTimeoutSender is wrapper around a sender that signals when a run is done after
/// an idle timeout. Used for both Oz runs and third-party harnesses.
///
/// We use a generation-based approach to cancel timers instead of storing timer handles:
///
/// - `tx_cell` holds the completion sender; taking it ensures we only complete once.
/// - `timer_generation` starts at 0 and is incremented each time we want to cancel
///   existing timers and potentially start a new one. When a timer fires, it checks
///   if its generation still matches the current generation. If not, the timer was
///   "cancelled" by a newer timer and should not complete the conversation.
///
/// This approach avoids the complexity of storing and cancelling timer handles,
/// while allowing multiple events to safely race without double-completion.
struct IdleTimeoutSender<T: Send + 'static> {
    tx_cell: Arc<Mutex<Option<oneshot::Sender<T>>>>,
    generation: Arc<AtomicUsize>,
}

impl<T: Send + 'static> IdleTimeoutSender<T> {
    fn new(tx: oneshot::Sender<T>) -> Self {
        Self {
            tx_cell: Arc::new(Mutex::new(Some(tx))),
            generation: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// End the run by sending `value` immediately.
    fn end_run_now(&self, value: T) {
        if let Ok(mut guard) = self.tx_cell.lock() {
            if let Some(sender) = guard.take() {
                let _ = sender.send(value);
            }
        }
    }

    /// End the run after `timeout` by sending `value`, unless cancelled before then.
    ///
    /// 定时任务跑在 background executor（tokio 线程池）上：此前每次排定时器
    /// 都裸起一个 OS 线程睡满整个 idle 超时（可达数分钟），多 agent 会话
    /// 反复触发时线程持续堆积。async Timer 由 executor 调度，零新增线程。
    fn end_run_after(
        &self,
        executor: &panelui::r#async::executor::Background,
        timeout: Duration,
        value: T,
    ) {
        // Increment the generation counter to invalidate any existing timers,
        // then capture the new generation for our timer to check against.
        let current_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let tx_cell = Arc::clone(&self.tx_cell);
        let generation = Arc::clone(&self.generation);

        // Spawn a background task that will complete the oneshot after the idle
        // timeout, unless a follow-up query resets the timer (by bumping the
        // generation counter).
        executor
            .spawn(async move {
                panelui::r#async::Timer::after(timeout).await;

                // Check if our timer generation is still current. If not, a follow-up
                // query or other activity has "cancelled" this timer by bumping the generation.
                if generation.load(Ordering::SeqCst) != current_gen {
                    return;
                }
                if let Ok(mut guard) = tx_cell.lock() {
                    if let Some(sender) = guard.take() {
                        // Send the value after the idle timeout expires.
                        let _ = sender.send(value);
                    }
                }
            })
            .detach();
    }

    /// Cancel any pending idle timers.
    fn cancel_idle_timeout(&self) {
        if self.generation.load(Ordering::SeqCst) > 0 {
            self.generation.fetch_add(1, Ordering::SeqCst);
        }
    }
}

/// How to resume an existing conversation when starting an agent run.
///
/// Third-party harnesses round-trip a harness-specific payload
/// (see [`ResumePayload`]).
pub enum ResumeOptions {
    ThirdParty(Box<ResumePayload>),
}

/// Options for initializing the agent driver.
pub struct AgentDriverOptions {
    /// Initial working directory for the agent's terminal session.
    pub working_dir: PathBuf,
    /// Secrets to inject into the agent's terminal session.
    pub secrets: HashMap<String, ManagedSecretValue>,
    /// ID of the task being executed.
    pub task_id: Option<AmbientAgentTaskId>,
    /// Parent run ID for child orchestration flows, if this task was spawned by another run.
    pub parent_run_id: Option<String>,
    /// Whether the agent run should share its session.
    pub should_share: bool,
    /// How long to keep the session alive after the agent run completes, if at all.
    pub idle_on_complete: Option<Duration>,
    /// If set, resume an existing conversation instead of starting fresh. The variant
    /// determines which harness-specific path is taken (Oz transcript restore vs.
    /// third-party-harness payload rehydration).
    pub resume: Option<ResumeOptions>,
    /// Resolved environment configuration, if any.
    pub environment: Option<AmbientAgentEnvironment>,
    /// Selected execution harness for this run.
    pub selected_harness: Harness,
    /// Model config for the selected harness. Only used for non-Oz harnesses.
    pub third_party_harness_model_config: Option<HarnessModelConfig>,
    /// 「工作群」角色（persona）注入。`None` = 没指定 `--role`。
    /// 注入方式（真 system prompt / 正文前置 / 不可注入）由
    /// [`crate::ai::agent_group::persona`] 单点判定，两条起会话的路径共用同一结论，
    /// 免得在两处各写一份 harness 规则而漂移。
    pub persona: Option<panel_agent_group::persona::Persona>,
}

/// `AgentDriver` is a model for driving an ambient Panel agent to completion.
///
/// Its primary responsibility is to configure a headless terminal pane and execute an AI query within it.
pub struct AgentDriver {
    terminal_driver: ModelHandle<terminal::TerminalDriver>,
    working_dir: PathBuf,

    /// Secrets available to the running agent.
    /// - Secrets are injected as environment variables when the terminal session is created.
    /// - Secrets are passed to MCP servers during spawning.
    secrets: Arc<HashMap<String, ManagedSecretValue>>,

    /// Env vars passed to the terminal session, including resolved secrets, cloud
    /// provider vars, task vars, and sandbox flags. Passed to
    /// `build_runner` so harnesses can look up resolved secret values
    /// without re-deriving precedence.
    resolved_env_vars: Arc<HashMap<OsString, OsString>>,

    output_format: OutputFormat,

    // The associated task ID for this agent run, if any.
    task_id: Option<AmbientAgentTaskId>,

    /// 角色注入正文与其可达方式；`None` = 这次运行没带 `--role`。
    persona: Option<panel_agent_group::persona::Persona>,

    /// Harness adapter for the running agent. This is only set if:
    /// - The harness has started successfully.
    /// - We're using a third-party harness.
    /// In the future, we _may_ use the harness abstraction for the Oz agent as well.
    harness: Option<Arc<dyn HarnessRunner>>,

    // Optional idle timeout after completion. If set, the process will stay alive for follow-ups
    // and exit after this period of inactivity.
    idle_on_complete: Option<Duration>,

    // The conversation ID to continue (if provided) - used only during construction.
    // Stored temporarily via conversation_restoration in TerminalDriverOptions.
    /// If set, a third-party-harness conversation to resume. Consumed when
    /// preparing the harness runner and cleared afterward.
    resume_payload: Option<ResumePayload>,

    /// Resolved environment configuration.
    environment: Option<AmbientAgentEnvironment>,

    /// Conversation ID this driver is running. Set at construction for
    /// resumed runs and on `ConversationServerTokenAssigned` for fresh
    /// runs; consumed by `unregister_streamer_consumer` at end of run.
    run_conversation_id: Option<AIConversationId>,

    /// Parent agent run's `run_id` from the server task metadata, when
    /// this driver run was spawned by another agent. Stamped onto the
    /// conversation's `parent_agent_id` field at register time so the
    /// streamer recognizes the child role in driver-hosted processes.
    third_party_harness_model_config: Option<HarnessModelConfig>,
}

/// Task configuration for running an agent.
#[derive(Debug)]
pub struct Task {
    /// The prompt for the agent.
    pub prompt: AgentRunPrompt,
    #[allow(dead_code)]
    pub model: Option<LLMId>,
    /// ID of the profile to run as (SyncId string). If None, use the default profile.
    #[allow(dead_code)]
    pub profile: Option<String>,
    /// MCP server specifications to start prior to execution.
    pub mcp_specs: Vec<MCPSpec>,
    /// Which harness to use for executing the agent run.
    pub harness: HarnessKind,
}

struct GlobalSkillResolution {
    repos: Vec<GithubRepo>,
}

/// Prompt that we initialize an agent driver with. Can represent either a local prompt or
/// a prompt that we resolve server-side.
#[derive(Debug, Clone)]
pub enum AgentRunPrompt {
    /// Prompt is provided locally (already resolved to a plain string).
    Local(String),
    /// Server resolves prompt from the task's stored prompt.
    /// Used when task_id is provided without an explicit prompt.
    ServerSide {
        /// Optional skill whose instructions are sent to the agent.
        skill: Option<ParsedSkill>,
        /// Directory where task attachments were downloaded.
        attachments_dir: Option<String>,
    },
}

#[derive(Debug, thiserror::Error)]
#[allow(dead_code)]
pub enum AgentDriverError {
    #[error("Terminal session is not available.")]
    TerminalUnavailable,
    #[error("Invalid runtime state - please file a bug report.")]
    InvalidRuntimeState,
    #[error("Requested MCP server not found: {0}")]
    MCPServerNotFound(uuid::Uuid),
    #[error("Failed to start MCP servers")]
    MCPStartupFailed,
    #[error("Failed to parse MCP server JSON: {0}")]
    MCPJsonParseError(String),
    #[error("MCP server configuration is missing required variables")]
    MCPMissingVariables,
    #[error("Agent profile \"{0}\" not found")]
    ProfileError(String),
    #[error(
        "Failed to authenticate with server - please log in via 'oz login', provide an API key via '--api-key <key>', or set the PANEL_API_KEY environment variable"
    )]
    NotLoggedIn,
    #[error("Saved prompt not found for id {0}")]
    AIWorkflowNotFound(String),
    #[error("Terminal bootstrap failed")]
    BootstrapFailed,
    #[error("Unable to share agent session")]
    ShareSessionFailed {
        #[source]
        error: terminal::ShareSessionError,
    },
    #[error("Error syncing Panel Drive")]
    PanelDriveSyncFailed,
    #[error("Requested environment not found: {0}")]
    EnvironmentNotFound(String),
    #[error("Environment setup failed: {0}")]
    EnvironmentSetupFailed(String),
    #[error("Could not resolve working directory {}", path.display())]
    InvalidWorkingDirectory {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{error}")]
    ConversationError { error: RenderableAIError },
    #[error("Conversation was canceled: {reason}")]
    ConversationCancelled { reason: CancellationReason },
    #[error("The agent got stuck waiting for user confirmation on the action: {blocked_action}")]
    ConversationBlocked { blocked_action: String },
    #[error("Timed out refreshing team metadata")]
    TeamMetadataRefreshTimeout,
    #[error("{0}")]
    SkillResolutionFailed(String),
    #[error("Failed to build agent configuration")]
    ConfigBuildFailed(#[source] anyhow::Error),
    #[error("Failed to resolve server-side prompt")]
    PromptResolutionFailed(#[source] anyhow::Error),
    #[error("Failed to fetch task secrets")]
    SecretsFetchFailed(#[source] anyhow::Error),
    #[error("Failed to load conversation: {0}")]
    ConversationLoadFailed(String),
    #[error(
        "Conversation {conversation_id} was produced by the {expected} harness, but --harness {got} was requested. \
         Re-run with --harness {expected} (or omit --harness to match) to continue this conversation."
    )]
    ConversationHarnessMismatch {
        conversation_id: String,
        expected: String,
        got: String,
    },
    #[error(
        "Task {task_id} was created with the {expected} harness, but --harness {got} was requested. \
         Re-run with --harness {expected} (or omit --harness to match) to continue this task."
    )]
    TaskHarnessMismatch {
        task_id: String,
        expected: String,
        got: String,
    },
    #[error(
        "Conversation {conversation_id} has no stored transcript for the {harness} harness. \
         The prior run may have crashed before saving any state."
    )]
    ConversationResumeStateMissing {
        harness: String,
        conversation_id: String,
    },
    #[error("Harness command exited with code {exit_code}")]
    HarnessCommandFailed { exit_code: i32 },
    #[error("Harness '{harness}' setup failed: {reason}")]
    HarnessSetupFailed { harness: String, reason: String },
    #[error("Harness '{harness}' config setup failed")]
    HarnessConfigSetupFailed {
        harness: String,
        #[source]
        error: anyhow::Error,
    },
    #[error("Harness '{harness}' auth preflight failed")]
    HarnessAuthCheckFailed {
        harness: String,
        /// Stderr/stdout captured from the failing command, for logs.
        detail: String,
    },
    #[error("Harness '{harness}' reported a runtime failure matching '{pattern}'")]
    HarnessRuntimeFailureDetected {
        harness: String,
        /// The originating needle from `runtime_error_patterns` that hit.
        pattern: String,
        /// Matching row(s) from the harness block, trimmed and capped.
        excerpt: String,
    },
}

impl From<panelui::ModelDropped> for AgentDriverError {
    fn from(_: panelui::ModelDropped) -> Self {
        AgentDriverError::InvalidRuntimeState
    }
}

impl From<PrepareEnvironmentError> for AgentDriverError {
    fn from(error: PrepareEnvironmentError) -> Self {
        match error {
            PrepareEnvironmentError::InvalidRuntimeState => AgentDriverError::InvalidRuntimeState,
            PrepareEnvironmentError::TerminalDriver { source } => source,
            error => AgentDriverError::EnvironmentSetupFailed(error.to_string()),
        }
    }
}

impl AgentDriver {
    pub fn new(
        options: AgentDriverOptions,
        ctx: &mut ModelContext<Self>,
    ) -> Result<Self, AgentDriverError> {
        let AgentDriverOptions {
            working_dir,
            task_id,
            parent_run_id,
            should_share,
            idle_on_complete,
            secrets,
            resume,
            environment,
            selected_harness,
            third_party_harness_model_config,
            persona,
            ..
        } = options;

        // Split the unified resume option into the two internal slots that the rest of
        // the driver consumes: third-party harness payload rehydration.
        let (conversation_restoration, resume_payload) = match resume {
            Some(ResumeOptions::ThirdParty(payload)) => (None, Some(*payload)),
            None => (None, None),
        };

        safe_info!(
            safe: ("Initializing agent driver: share={should_share}, idle_on_complete={idle_on_complete:?}"),
            full: (
                "Initializing agent driver: share={should_share}, idle_on_complete={idle_on_complete:?}, working_dir={}",
                working_dir.display()
            )
        );

        // If we're not logged in, the root view will go to an auth screen, and all subsequent steps will fail.
        // This should be impossible, since we enforce login before reaching this point.
        if !AuthStateProvider::as_ref(ctx).get().is_logged_in() {
            return Err(AgentDriverError::NotLoggedIn);
        }

        // Extract the conversation ID if we're restoring a conversation.
        // This will be used when submitting the initial query to continue the conversation.
        let restored_conversation_id =
            conversation_restoration
                .as_ref()
                .and_then(|restoration| match restoration {
                    ConversationRestorationInNewPaneType::Historical { conversation, .. } => {
                        Some(conversation.id())
                    }
                    _ => None,
                });

        let mut env_vars = build_secret_env_vars(&secrets);

        // Clone before consuming for env vars; the field on `Self` is
        // also needed at register time.
        let parent_run_id_for_self = parent_run_id.clone();
        env_vars.extend(task_env_vars(
            task_id.as_ref(),
            parent_run_id.as_deref(),
            selected_harness,
        ));
        env_vars.extend(harness_model_env_vars(
            selected_harness,
            third_party_harness_model_config.as_ref(),
        ));

        // Signal to third-party harnesses (e.g. Claude Code) that we're in a sandbox
        // so they allow root execution with permissive flags.
        if panel_isolation_platform::detect().is_some() {
            env_vars.insert(OsString::from("IS_SANDBOX"), OsString::from("1"));
        }

        let resolved_env_vars = Arc::new(env_vars);

        let terminal_driver = terminal::TerminalDriver::create(
            terminal::TerminalDriverOptions {
                working_dir: working_dir.clone(),
                env_vars: HashMap::clone(&resolved_env_vars),
                should_share,
                task_id,
                conversation_restoration,
            },
            ctx,
        )?;

        // Subscribe to TerminalDriver events for task-specific handling.
        ctx.subscribe_to_model(&terminal_driver, |me, event, ctx| {
            me.handle_terminal_driver_event(event, ctx);
        });

        // U3b：把「本次启动绑定了哪个角色」按面板登记下来。此前 `role_name` 只活在这一帧的
        // 参数里、往下不再传播，所以所有构造点只能硬写 `None`，面板侧的注入说明因此不可达。
        // 从这里开始它有了生产者：子代理经 `terminal_pane.rs` 的 `launch_local_harness_child`
        // 读这张表来继承（**不是** `propagate_parent_agent_settings`——那个 helper 被 Oz 内嵌
        // 分支和错误面板共用，把角色放进去会给根本带不了角色的面板盖上绑定）。
        //
        // 必须写在 terminal 建好之后——更早（`agent_sdk/mod.rs` 解析 `--role` 处）还没有任何
        // 可作键的身份。`persona` 马上要被 move 进 `Self`，所以这里只取角色名。
        // 记在 `new` 而不是记在跑成功之后，是有意的：预检/harness 构造失败的那次运行，
        // 面板上仍应能看到「这次启动本来声明了哪个角色」，不该看起来像没声明。
        let bound_role_name = persona.as_ref().map(|spec| spec.role_name.clone());
        let bound_terminal_view_id = terminal_driver.as_ref(ctx).terminal_view().id();
        crate::ai::agent_group::bindings::SessionRoleModel::handle(ctx).update(ctx, |roles, _| {
            roles.record(bound_terminal_view_id, bound_role_name)
        });

        let mut run_conversation_id: Option<AIConversationId> = None;

        // For a resumed conversation the ID is known up front; register
        // immediately so the streamer can satisfy the parent gate as soon
        // as the first child is registered.
        if let Some(conv_id) = restored_conversation_id {
            stamp_parent_agent_id_if_some(conv_id, parent_run_id_for_self.as_deref(), ctx);
            register_agent_event_consumer(conv_id, ctx.model_id(), ctx);
            run_conversation_id = Some(conv_id);
        }

        Ok(Self {
            terminal_driver,
            working_dir,
            secrets: Arc::new(secrets),
            resolved_env_vars,
            output_format: OutputFormat::default(),
            task_id,
            persona,
            harness: None,
            idle_on_complete,
            resume_payload,
            environment,
            run_conversation_id,
            third_party_harness_model_config,
        })
    }

    /// Minimal constructor for unit tests that need a live `AgentDriver` model to call
    /// methods on (e.g. `load_environment_skills`, `load_global_skills`) without
    /// bootstrapping a full agent run.
    ///
    /// The caller is responsible for creating the `TerminalDriver` handle beforehand
    /// (e.g. via `TerminalDriver::create_from_existing_view`) and for registering all
    /// required singleton models before constructing the driver.
    #[cfg(test)]
    pub(crate) fn new_for_test(
        working_dir: PathBuf,
        terminal_driver: ModelHandle<terminal::TerminalDriver>,
        ctx: &mut ModelContext<Self>,
    ) -> Self {
        ctx.subscribe_to_model(&terminal_driver, |me, event, ctx| {
            me.handle_terminal_driver_event(event, ctx);
        });
        Self {
            terminal_driver,
            working_dir,
            secrets: Arc::new(HashMap::new()),
            resolved_env_vars: Arc::new(HashMap::new()),
            output_format: OutputFormat::default(),
            task_id: None,
            // persona 是「工作群」角色注入位；测试构造按「没传 --role」口径留空。
            persona: None,
            harness: None,
            idle_on_complete: None,
            resume_payload: None,
            environment: None,
            run_conversation_id: None,
            third_party_harness_model_config: None,
        }
    }

    /// Pair to the registration in `new` / `execute_run`. No-op when
    /// nothing was registered.
    fn unregister_streamer_consumer(&self, ctx: &mut ModelContext<Self>) {
        let Some(conversation_id) = self.run_conversation_id else {
            return;
        };
        unregister_agent_event_consumer(conversation_id, ctx.model_id(), ctx);
    }

    pub fn set_output_format(&mut self, output_format: OutputFormat) {
        self.output_format = output_format;
    }

    pub fn add_share_requests(
        &self,
        share_requests: impl IntoIterator<Item = ShareRequest>,
        ctx: &mut ModelContext<Self>,
    ) {
        self.terminal_driver.update(ctx, |td, ctx| {
            td.add_share_requests(share_requests, ctx);
        });
    }

    pub fn run(
        &mut self,
        task: Task,
        ctx: &mut ModelContext<Self>,
    ) -> impl Future<Output = Result<(), AgentDriverError>> {
        let (tx, rx) = oneshot::channel();
        let foreground = ctx.spawner();
        let server_api = ServerApiProvider::as_ref(ctx).get_ai_client();
        let task_id = self.task_id;
        let idle_on_complete = self.idle_on_complete;

        ctx.spawn(
            async move {
                // Mark the task as IN_PROGRESS before starting work. This covers
                // the gap during environment setup, MCP startup, etc. — before any
                // conversation exists and LocalAgentTaskSyncModel can fire.
                if let Some(task_id) = task_id {
                    if let Err(e) = server_api
                        .update_agent_task(
                            task_id,
                            Some(AgentTaskState::InProgress),
                            None,
                            None,
                            None,
                        )
                        .await
                    {
                        log::error!("Failed to update agent task state to InProgress: {e}");
                    }
                }
                let result = Self::run_internal(task, foreground.clone()).await;

                // Unregister the driver consumer now that the run is done.
                // The streamer will tear down the SSE if no other consumer
                // remains and the conversation isn't a child.
                let _ = foreground
                    .spawn(|me, ctx| me.unregister_streamer_consumer(ctx))
                    .await;

                // Run the snapshot upload before signaling the caller. The caller resumes and
                // triggers process termination as soon as it receives `result`; the snapshot
                // upload depends on the event loop that termination tears down, so anything
                // async it awaits (presigned URL fetch, uploads, timers) would get abandoned
                // mid-flight. Provider cleanup is just local temp-file teardown, so it's safe
                // to run after the send.
                Self::run_snapshot_upload(&foreground).await;

                if tx.send(result).is_err() {
                    log::error!("Caller did not wait for agent driver to finish");
                }

                Self::cleanup(foreground).await;
            },
            |_, _, _| {},
        );

        let server_api_for_error = ServerApiProvider::as_ref(ctx).get_ai_client();

        async move {
            if let Some(ref task_id) = task_id {
                log::info!("Executing task {task_id}");
            }

            let result = match rx.await {
                Ok(result) => result,
                Err(Canceled) => {
                    log::error!("Agent driver exited abruptly");
                    Err(AgentDriverError::InvalidRuntimeState)
                }
            };

            // Report driver-level errors directly to the server. These errors
            // occur before or outside a conversation (e.g. bootstrap, MCP startup,
            // environment setup) so LocalAgentTaskSyncModel never fires for them.
            // Success/blocked/cancelled are handled by LocalAgentTaskSyncModel.
            if let (Some(task_id), Err(err)) = (task_id, &result) {
                report_driver_error(task_id, err, &server_api_for_error).await;

                // Keep the session alive after environment setup failures so
                // the viewer can connect, receive scrollback, and see the error.
                if let (Some(idle_timeout), true) = (
                    idle_on_complete,
                    matches!(err, AgentDriverError::EnvironmentSetupFailed(_)),
                ) {
                    let timeout = idle_timeout.min(SETUP_FAILED_IDLE_TIMEOUT);
                    log::info!("Environment setup failed; keeping session alive for {timeout:?}");
                    panelui::r#async::Timer::after(timeout).await;
                }
            }

            result
        }
    }

    /// Log all valid environment IDs for the user.
    pub(super) fn log_valid_environments(app: &AppContext) {
        let environments = CloudAmbientAgentEnvironment::get_all(app);
        if environments.is_empty() {
            log::error!("No environments available for this user.");
        } else {
            log::error!("Valid environment IDs:");
            for env in environments {
                log::error!("  - {} ({})", env.sync_id(), env.model().string_model.name);
            }
        }
    }

    /// Check that the working directory exists. Since it's user-specified, we don't automatically
    /// create the directory (in case they made a typo).
    fn check_working_dir(&self) -> impl Future<Output = Result<(), AgentDriverError>> {
        let working_dir = self.working_dir.clone();
        async move {
            match async_fs::metadata(&working_dir).await {
                Ok(metadata) => {
                    if metadata.is_dir() {
                        Ok(())
                    } else {
                        Err(AgentDriverError::InvalidWorkingDirectory {
                            path: working_dir.to_owned(),
                            source: io::ErrorKind::NotADirectory.into(),
                        })
                    }
                }
                Err(err) => Err(AgentDriverError::InvalidWorkingDirectory {
                    path: working_dir.to_owned(),
                    source: err,
                }),
            }
        }
    }

    /// Resolve MCP specs into a map of MCP name to `JSONMCPServer` for use in
    /// third-party harnesses. Each spec is fully resolved (secrets applied, templates
    /// rendered) so harnesses can serialize directly into their native config format.
    fn resolve_mcp_specs_to_json(
        specs: &[MCPSpec],
        secrets: &HashMap<String, ManagedSecretValue>,
        ctx: &ModelContext<Self>,
    ) -> Result<HashMap<String, JSONMCPServer>, AgentDriverError> {
        let (existing_uuids, mut ephemeral_installations) = Self::resolve_mcp_specs(specs)?;
        let mut result = HashMap::new();

        // Resolve UUID-referenced servers from the TemplatableMCPServerManager.
        let manager = TemplatableMCPServerManager::as_ref(ctx);
        for uuid in &existing_uuids {
            let installation = manager
                .get_installed_server(uuid)
                .ok_or(AgentDriverError::MCPServerNotFound(*uuid))?
                .clone();
            let mut installation = installation;
            installation.apply_secrets(secrets);
            let resolved = resolve_json(&installation);
            let servers: HashMap<String, JSONMCPServer> = serde_json::from_str(&resolved)
                .map_err(|e| AgentDriverError::MCPJsonParseError(e.to_string()))?;
            result.extend(servers);
        }

        // Resolve ephemeral (inline JSON) servers.
        for installation in ephemeral_installations.iter_mut() {
            installation.apply_secrets(secrets);
            let resolved = resolve_json(installation);
            let servers: HashMap<String, JSONMCPServer> = serde_json::from_str(&resolved)
                .map_err(|e| AgentDriverError::MCPJsonParseError(e.to_string()))?;
            result.extend(servers);
        }

        Ok(result)
    }

    /// Resolve MCP specs into UUIDs for existing servers and ephemeral installations for inline specs.
    ///
    /// Returns (existing_server_uuids, ephemeral_installations)
    fn resolve_mcp_specs(
        specs: &[MCPSpec],
    ) -> Result<(Vec<Uuid>, Vec<TemplatableMCPServerInstallation>), AgentDriverError> {
        let mut existing_uuids = Vec::new();
        let mut ephemeral_installations = Vec::new();

        for spec in specs {
            match spec {
                MCPSpec::Uuid(uuid) => {
                    existing_uuids.push(*uuid);
                }
                MCPSpec::Json(json_str) => {
                    // Normalize the JSON - if it's a single server definition (has command or url
                    // at top level), wrap it with a generated name.
                    let normalized_json = normalize_mcp_json(json_str)
                        .map_err(|e| AgentDriverError::MCPJsonParseError(e.to_string()))?;

                    // Parse as inline MCP server configuration
                    let parsed_results =
                        ParsedTemplatableMCPServerResult::from_user_json(&normalized_json)
                            .map_err(|e| AgentDriverError::MCPJsonParseError(e.to_string()))?;

                    for result in parsed_results {
                        let installation = result
                            .templatable_mcp_server_installation
                            .ok_or(AgentDriverError::MCPMissingVariables)?;
                        ephemeral_installations.push(installation);
                    }
                }
            }
        }

        Ok((existing_uuids, ephemeral_installations))
    }

    /// Resolve global skill specs and the GitHub repositories that should be cloned for them.
    async fn resolve_global_skills(
        foreground: &ModelSpawner<Self>,
    ) -> Result<GlobalSkillResolution, AgentDriverError> {
        if !FeatureFlag::OzPlatformSkills.is_enabled() {
            return Ok(GlobalSkillResolution { repos: Vec::new() });
        }

        let raw_global_specs = foreground
            .spawn(|_, ctx| AuthStateProvider::as_ref(ctx).get().global_skills())
            .await?;
        let (_global_specs, global_repos) = resolve_skill_repos(&raw_global_specs);
        if !global_repos.is_empty() {
            log::info!("Resolving {} global skill repo(s)", global_repos.len());
        }
        Ok(GlobalSkillResolution {
            repos: global_repos,
        })
    }

    /// Clone all passed-in global skill repositories.
    ///
    /// These repositories are not registered with the `DetectedRepositories`
    /// model, so that we don't automatically detect *all* skills they contain.
    /// This is important when using registry-like skill repos where loading all
    /// skills would bloat the context window.
    async fn clone_global_skill_repos(
        foreground: &ModelSpawner<Self>,
        global_skill_repos: &[GithubRepo],
    ) -> Result<(), AgentDriverError> {
        for repo in global_skill_repos {
            let repo = repo.clone();
            let repo_for_log = repo.clone();
            let clone_future = foreground
                .spawn(move |me, ctx| {
                    let working_dir = me.working_dir.clone();
                    me.terminal_driver.update(ctx, |_, ctx| {
                        let spawner = ctx.spawner();
                        async move { environment::clone_repo(&repo, &working_dir, &spawner).await }
                    })
                })
                .await?;

            if let Err(err) = clone_future.await {
                log::warn!("Failed to clone global-skill repo {repo_for_log}: {err}");
            }
        }

        Ok(())
    }

    /// Runs the agent to completion.
    /// Driving the agent mostly requires main-thread UI framework updates, but using `async` and
    /// a `ModelSpawner` lets us express the high-level process linearly rather than in a
    /// series of callbacks and state machine updates.
    async fn run_internal(
        task: Task,
        foreground: ModelSpawner<Self>,
    ) -> Result<(), AgentDriverError> {
        safe_debug!(
            safe: ("Running agent driver"),
            full: ("Running agent driver for query `{:?}`", task.prompt)
        );
        let setup_events = foreground
            .spawn(|me, ctx| {
                let ai_client = ServerApiProvider::as_ref(ctx).get_ai_client().clone();
                match me.task_id {
                    Some(task_id) => {
                        SetupClientEventReporter::new(task_id, ai_client, ctx.background_executor())
                    }
                    None => {
                        log::error!("No task ID found for driver - cannot report client events");
                        SetupClientEventReporter::noop(ai_client, ctx.background_executor())
                    }
                }
            })
            .await?;

        foreground
            .spawn(|me, _| me.check_working_dir())
            .await?
            .await?;

        // IMPORTANT: Wait for the terminal session to bootstrap before starting MCP servers.
        // Some of the initializations are necessary for the MCP servers to start correctly.
        //
        // Why: MCP server startup can happen before we actually execute the agent prompt. For
        // `TransportType::CLIServer` MCPs we currently depend on `AISettings.mcp_execution_path`,
        // which is populated as part of terminal bootstrap. Waiting for the session bootstrap
        // here avoids a subtle race where MCP spawn runs with an unset PATH and then the driver
        // only fails via a timeout.
        setup_events
            .record_result(SetupStep::TerminalBootstrap, async {
                foreground
                    .spawn(|me, ctx| {
                        me.terminal_driver
                            .as_ref(ctx)
                            .wait_for_session_bootstrapped()
                    })
                    .await?
                    .await
            })
            .await?;

        // For all harnesses: wait for the shared session and prepare the environment.
        setup_events
            .record_result(SetupStep::SharedSessionEstablishment, async {
                foreground
                    .spawn(|me, ctx| {
                        me.terminal_driver
                            .update(ctx, |driver, _| driver.wait_for_session_shared())
                    })
                    .await?
                    .await
            })
            .await?;
        let global_skill_resolution = setup_events
            .record_result(
                SetupStep::GlobalSkillResolution,
                Self::resolve_global_skills(&foreground),
            )
            .await?;
        // Clone global skill repos before environment prep can change the
        // terminal's cwd into a single environment repo.
        // We do this for all harnesses, so that the skills *may* be discovered by third-party
        // harnesses if appropriate.
        setup_events
            .record_result(
                SetupStep::GlobalSkillRepoClone,
                Self::clone_global_skill_repos(&foreground, &global_skill_resolution.repos),
            )
            .await?;
        let environment_opt = foreground.spawn(|me, _| me.environment.clone()).await?;

        if let Some(environment) = environment_opt {
            log::info!("Loading environment...");
            let _environment_github_repos = environment.github_repos.clone();

            let harness = task.harness.harness();
            let setup_events_for_environment = setup_events.clone();
            foreground
                .spawn(move |me, ctx| {
                    let working_dir = me.working_dir.clone();
                    me.terminal_driver.update(ctx, |_, ctx| {
                        environment::prepare_environment(
                            environment,
                            working_dir,
                            false, /* is_sandbox */
                            harness,
                            setup_events_for_environment,
                            ctx,
                        )
                    })
                })
                .await?
                .await
                .map_err(AgentDriverError::from)?;
        }

        let (task_id_for_refresh, ai_client_for_refresh) = foreground
            .spawn(|me, ctx| {
                let task_id = if FeatureFlag::GitCredentialRefresh.is_enabled() {
                    me.task_id.map(|id| id.to_string())
                } else {
                    None
                };
                let ai_client = ServerApiProvider::as_ref(ctx).get_ai_client().clone();
                (task_id, ai_client)
            })
            .await?;

        // Run the harness with a prompt, racing it against an infinite git-credentials
        // refresh loop. The refresh future never resolves on its own — it is dropped
        // automatically when `select!` resolves on the harness result.
        match task.harness {
            HarnessKind::ThirdParty(harness) => {
                let (harness_exit_rx, runner) = setup_events
                    .record_result(SetupStep::ThirdPartyHarnessPreparation, async {
                        let harness_exit_rx =
                            Self::setup_harness(harness.as_ref(), &foreground).await?;
                        let runner = Self::prepare_harness(
                            &task.prompt,
                            &task.mcp_specs,
                            harness.as_ref(),
                            &foreground,
                        )
                        .await?;

                        Self::run_preflight_checks(harness.as_ref(), &foreground).await?;
                        Ok::<_, AgentDriverError>((harness_exit_rx, runner))
                    })
                    .await?;
                let runtime_error_patterns = harness.runtime_error_patterns();

                if let Some(task_id) = task_id_for_refresh {
                    let harness_fut = Self::run_harness(
                        runner,
                        runtime_error_patterns,
                        &foreground,
                        harness_exit_rx,
                        &setup_events,
                    )
                    .fuse();
                    let refresh =
                        git_credentials::refresh_loop(task_id, ai_client_for_refresh).fuse();
                    futures::pin_mut!(harness_fut, refresh);
                    futures::select! {
                        result = harness_fut => result,
                        _ = refresh => unreachable!("git credentials refresh loop resolved unexpectedly"),
                    }
                } else {
                    Self::run_harness(
                        runner,
                        runtime_error_patterns,
                        &foreground,
                        harness_exit_rx,
                        &setup_events,
                    )
                    .await
                }
            }
            HarnessKind::Unsupported(harness) => Err(AgentDriverError::HarnessSetupFailed {
                harness: harness.to_string(),
                reason: format!(
                    "The {harness} harness is only supported for local child agent launches."
                ),
            }),
        }
    }

    /// Run the authentication preflight check for a third-party harness.
    ///
    /// Uses `execute_command` so the check appears as a collapsible block in
    /// the shared session UI, mirroring how environment setup commands
    /// surface.
    async fn run_preflight_checks(
        harness: &dyn ThirdPartyHarness,
        foreground: &ModelSpawner<Self>,
    ) -> Result<(), AgentDriverError> {
        let harness_name = harness.cli_agent().command_prefix().to_owned();

        if let Some(cmd) = harness.auth_check_command() {
            log::info!("Running auth check for {harness_name}: {cmd}");
            Self::run_single_preflight(&cmd, &harness_name, foreground).await?;
        }

        Ok(())
    }

    /// Run a single preflight check command and return an error if it fails.
    async fn run_single_preflight(
        command: &str,
        harness_name: &str,
        foreground: &ModelSpawner<Self>,
    ) -> Result<(), AgentDriverError> {
        let cmd = command.to_owned();
        let start_future = foreground
            .spawn(move |me, ctx| {
                me.terminal_driver
                    .update(ctx, |driver, ctx| driver.execute_command(&cmd, ctx))
            })
            .await??;

        let command_handle = start_future.await?;
        let block_id = command_handle.block_id().clone();

        let exit_code = match command_handle.with_timeout(PREFLIGHT_CHECK_TIMEOUT).await {
            Err(TimeoutError) => {
                log::error!("Preflight auth check timed out for {harness_name}");
                return Err(AgentDriverError::HarnessAuthCheckFailed {
                    harness: harness_name.to_owned(),
                    detail: "command timed out".to_owned(),
                });
            }
            Ok(result) => result?,
        };

        if !exit_code.was_successful() {
            let output_text = Self::fetch_preflight_block_output(&block_id, foreground).await;
            let detail = if output_text.is_empty() {
                format!("exit code {}", exit_code.value())
            } else {
                format!("exit code {}: {}", exit_code.value(), output_text)
            };
            safe_error!(
                safe: (
                    "Preflight auth check failed for {harness_name} (exit code {})",
                    exit_code.value()
                ),
                full: ("Preflight auth check failed for {harness_name}. {detail}")
            );
            return Err(AgentDriverError::HarnessAuthCheckFailed {
                harness: harness_name.to_owned(),
                detail,
            });
        }

        log::info!("Preflight auth check passed for {harness_name}");
        Ok(())
    }

    async fn fetch_preflight_block_output(
        block_id: &BlockId,
        foreground: &ModelSpawner<Self>,
    ) -> String {
        let block_id = block_id.clone();
        let plaintext = foreground
            .spawn(move |me, ctx| {
                me.terminal_driver
                    .as_ref(ctx)
                    .block_output_plaintext(&block_id, ctx)
            })
            .await;
        match plaintext {
            Ok(Some(text)) => text.trim().to_owned(),
            Ok(None) | Err(_) => String::new(),
        }
    }

    /// Sets up the third-party harness by subscribing to CLI session events and
    /// installing the Panel plugin and platform plugin, if applicable.
    ///
    /// Returns a oneshot receiver that fires when the harness should exit
    /// (either immediately on completion or after the idle-on-complete timeout).
    async fn setup_harness(
        harness: &dyn ThirdPartyHarness,
        foreground: &ModelSpawner<Self>,
    ) -> Result<oneshot::Receiver<()>, AgentDriverError> {
        let (exit_tx, exit_rx) = oneshot::channel();
        let harness_exit = IdleTimeoutSender::new(exit_tx);

        // Subscribe to CLI agent session events so we can update the task
        // state as the harness emits stop/blocked notifications.
        foreground
            .spawn(move |me, ctx| me.subscribe_to_cli_agent_session_events(harness_exit, ctx))
            .await?;

        // Install plugins before running the harness command.
        let plugin_manager: Option<Box<dyn CliAgentPluginManager>> =
            plugin_manager_for(harness.cli_agent());
        if let Some(manager) = plugin_manager {
            let plugin_result = if manager.needs_update() {
                manager.update().await
            } else if !manager.is_installed() {
                manager.install().await
            } else {
                Ok(())
            };
            if let Err(e) = plugin_result {
                log::warn!("Plugin installation/update failed (continuing): {e}");
            }
            let platform_plugin_result = if manager.platform_plugin_needs_update() {
                manager.update_platform_plugin().await
            } else if !manager.is_platform_plugin_installed() {
                manager.install_platform_plugin().await
            } else {
                Ok(())
            };
            if let Err(e) = platform_plugin_result {
                log::warn!("Platform plugin installation failed (continuing): {e}");
            }
        }

        Ok(exit_rx)
    }

    /// Configure a third-party harness for execution. This will set `self.harness` and
    /// return a handle to the harness runner.
    async fn prepare_harness(
        prompt: &AgentRunPrompt,
        mcp_specs: &[MCPSpec],
        harness: &dyn ThirdPartyHarness,
        foreground: &ModelSpawner<Self>,
    ) -> Result<Arc<dyn harness::HarnessRunner>, AgentDriverError> {
        let (working_dir, task_id, server_api, terminal_driver) = foreground
            .spawn(|me, ctx| {
                if me.harness.is_some() {
                    log::error!(
                        "Attempted to prepare a third-party harness, but one was already configured"
                    );
                    return Err(AgentDriverError::InvalidRuntimeState);
                }

                Ok((
                    me.working_dir.clone(),
                    me.task_id,
                    ServerApiProvider::as_ref(ctx).get(),
                    me.terminal_driver.clone(),
                ))
            })
            .await
            .map_err(|_| AgentDriverError::InvalidRuntimeState)
            .flatten()?;

        // 角色注入。以前本地跑的 `system_prompt` 恒为 `None`（只有服务端 resolve_prompt 会给），
        // 所以 `--role` 的人设只能从这里进去。读 self 状态沿用本函数既有的 `foreground.spawn` 写法。
        let persona = foreground
            .spawn(|me, _| me.persona.clone())
            .await
            .map_err(|_| AgentDriverError::InvalidRuntimeState)?;
        if let Some(spec) = persona.as_ref() {
            // 注入方式必须让用户看得见（走正文前置时尤其重要）：U2c 起这条 notice
            // 同时进会话转录（inline banner）与日志，不再只有日志一份。
            let notice = spec.notice();
            log::info!("{}", notice);
            let terminal_driver = foreground
                .spawn(|me, _| me.terminal_driver.clone())
                .await
                .map_err(|_| AgentDriverError::InvalidRuntimeState)?;
            foreground
                .spawn(move |_, ctx| {
                    terminal_driver.update(ctx, |td, ctx| {
                        td.with_terminal_view(ctx, |view, ctx| {
                            view.insert_persona_notice(notice, ctx);
                        });
                    });
                })
                .await
                .map_err(|_| AgentDriverError::InvalidRuntimeState)?;
        }

        let (prompt_text, system_prompt, resumption_prompt, server_context): (
            Cow<'_, str>,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = match prompt {
            AgentRunPrompt::Local(text) => {
                let (prompt, system_prompt) =
                    crate::ai::agent_group::persona::apply(persona.as_ref(), text);
                (Cow::Owned(prompt), system_prompt, None, None)
            }
            AgentRunPrompt::ServerSide {
                skill,
                attachments_dir,
            } => {
                let skill = skill
                    .as_ref()
                    .map(|parsed_skill| ResolvePromptAttachedSkill {
                        name: parsed_skill.name.clone(),
                        content: parsed_skill.content.clone(),
                        path: Some(parsed_skill.path.display_path()),
                    });
                let request = ResolvePromptRequest {
                    skill,
                    attachments_dir: attachments_dir.clone(),
                };
                let resolved = server_api
                    .resolve_prompt(request)
                    .await
                    .map_err(AgentDriverError::PromptResolutionFailed)?;
                (
                    Cow::Owned(resolved.prompt),
                    resolved.system_prompt,
                    resolved.resumption_prompt,
                    resolved.context,
                )
            }
        };

        let (secrets, third_party_harness_model_config) = foreground
            .spawn(|me, _| {
                (
                    Arc::clone(&me.secrets),
                    me.third_party_harness_model_config.clone(),
                )
            })
            .await
            .map_err(|_| AgentDriverError::InvalidRuntimeState)?;

        // Clone the raw secrets before the MCP closure consumes the Arc, so the
        // harness can read structured fields (e.g. OpenAI `base_url`) directly.
        let secrets_for_harness = Arc::clone(&secrets);

        // Resolve MCP specs into harness-native JSON format.
        let mcp_specs = mcp_specs.to_vec();
        let resolved_mcp_servers = foreground
            .spawn(move |_, ctx| Self::resolve_mcp_specs_to_json(&mcp_specs, &secrets, ctx))
            .await
            .map_err(|_| AgentDriverError::InvalidRuntimeState)?;
        let resolved_mcp_servers = resolved_mcp_servers?;
        if !resolved_mcp_servers.is_empty() {
            log::info!(
                "Resolved {} MCP server(s) for third-party harness",
                resolved_mcp_servers.len()
            );
        }

        let resolved_env_vars = foreground
            .spawn(|me, _| Arc::clone(&me.resolved_env_vars))
            .await
            .map_err(|_| AgentDriverError::InvalidRuntimeState)?;
        let resume = foreground
            .spawn(|me, _| me.resume_payload.take())
            .await
            .map_err(|_| AgentDriverError::InvalidRuntimeState)?;

        let runner: Arc<dyn HarnessRunner> = harness
            .build_runner(
                prompt_text.as_ref(),
                system_prompt.as_deref(),
                resumption_prompt.as_deref(),
                server_context.as_deref(),
                &working_dir,
                task_id,
                server_api,
                terminal_driver,
                resume,
                &resolved_env_vars,
                &secrets_for_harness,
                &resolved_mcp_servers,
                third_party_harness_model_config.as_ref(),
            )?
            .into();

        let stored_runner = runner.clone();
        foreground
            .spawn(move |me, _| me.harness = Some(stored_runner))
            .await?;

        Ok(runner)
    }

    /// Execute a configured external harness in the terminal.
    ///
    /// The `harness_exit_rx` oneshot fires when the subscription determines it's
    /// time to exit (either immediately on completion or after the idle timeout).
    ///
    /// While the harness runs, a background scanner watches its block for
    /// known runtime failure substrings (e.g. invalid API key, exhausted
    /// credits). If one is detected we send `/exit` to the harness and
    /// synthesize a [`AgentDriverError::HarnessRuntimeFailureDetected`]
    /// failure, which `report_driver_error` reports to the server with the
    /// same `AuthenticationRequired` error code used by the auth preflight.
    async fn run_harness(
        runner: Arc<dyn harness::HarnessRunner>,
        runtime_error_patterns: &'static [&'static str],
        foreground: &ModelSpawner<Self>,
        harness_exit_rx: oneshot::Receiver<()>,
        setup_events: &SetupClientEventReporter,
    ) -> Result<(), AgentDriverError> {
        let harness_name = runner.harness_name().to_owned();

        // Start the third-party harness.
        let command_handle = runner.start(foreground, setup_events).await?;
        let block_id = command_handle.block_id().clone();
        let mut command_handle = command_handle.fuse();
        let mut harness_exit_rx = harness_exit_rx.fuse();

        let scanner_fut = harness_output_monitor::watch_block_for_errors(
            block_id,
            runtime_error_patterns,
            foreground,
        )
        .fuse();
        futures::pin_mut!(scanner_fut);

        // Detected runtime error, if any. Promoted to the final return
        // value below after final-save + cleanup run.
        let mut detected_runtime_failure: Option<harness_output_monitor::DetectedHarnessError> =
            None;

        // Periodically save the conversation while the command is running and handle
        // exiting gracefully once the idle timeout elapses.
        let command_result = loop {
            futures::select! {
                exit_code = command_handle => break exit_code,
                _ = panelui::r#async::Timer::after(HARNESS_SAVE_INTERVAL).fuse() => {
                    log::debug!("Triggering periodic save of harness conversation data");
                    report_if_error!(runner
                        .save_conversation(SavePoint::Periodic, foreground)
                        .await
                        .context("Failed to save harness conversation (periodic)"));
                }
                _ = harness_exit_rx => {
                    log::debug!("Requesting harness exit");
                    report_if_error!(runner
                        .exit(foreground)
                        .await
                        .context("Failed to exit harness"));
                }
                detected = scanner_fut => {
                    if let Some(error) = detected {
                        log::warn!(
                            "Runtime failure detected for {harness_name}: pattern={}, excerpt={}",
                            error.pattern,
                            error.excerpt,
                        );
                        let telemetry_harness = harness_name.clone();
                        let telemetry_pattern = error.pattern.clone();
                        let _ = foreground
                            .spawn(move |_, _ctx| {
                                let _event =
                                    ThirdPartyHarnessTelemetryEvent::RuntimeErrorDetected {
                                        harness: telemetry_harness,
                                        pattern: telemetry_pattern,
                                    };
                            })
                            .await;
                        let session_status = foreground
                            .spawn(|me, ctx| {
                                let view_id =
                                    me.terminal_driver.as_ref(ctx).terminal_view().id();
                                CLIAgentSessionsModel::handle(ctx)
                                    .as_ref(ctx)
                                    .session(view_id)
                                    .map(|session| session.status.clone())
                            })
                            .await
                            .ok()
                            .flatten();
                        if harness_output_monitor::should_suppress_runtime_failure(
                            session_status.as_ref(),
                        ) {
                            log::info!(
                                "Ignoring runtime failure for {harness_name}: \
                                 session already marked Success (pattern={}, excerpt={})",
                                error.pattern,
                                error.excerpt,
                            );
                        } else {
                            report_if_error!(runner
                                .exit(foreground)
                                .await
                                .context(
                                    "Failed to exit harness after runtime failure detection",
                                ));
                            detected_runtime_failure = Some(error);
                        }
                    }
                    // When the schedule exhausts without a hit, the `Fuse`
                    // wrapper makes this branch stay Pending forever, so
                    // we don't busy-loop.
                }
            }
        };

        // Final save after the command finishes.
        log::debug!("Triggering final save of harness conversation data");
        let final_save_succeeded = match runner
            .save_conversation(SavePoint::Final, foreground)
            .await
            .context("Failed to save harness conversation (final)")
        {
            Ok(()) => true,
            Err(err) => {
                report_error!(err);
                false
            }
        };
        let cleanup_disposition = if final_save_succeeded
            && detected_runtime_failure.is_none()
            && matches!(command_result.as_ref(), Ok(exit_code) if exit_code.was_successful())
        {
            HarnessCleanupDisposition::PreserveResumptionStateIfSupported
        } else {
            HarnessCleanupDisposition::DropResumptionState
        };
        if let Err(err) = runner
            .cleanup(cleanup_disposition, foreground)
            .await
            .context("Failed to clean up harness runtime state")
        {
            report_error!(err);
        }

        // A runtime failure detected mid-run takes precedence over the
        // harness's own exit code: surface the actionable detail rather
        // than a generic "exit code N".
        if let Some(error) = detected_runtime_failure {
            return Err(AgentDriverError::HarnessRuntimeFailureDetected {
                harness: harness_name,
                pattern: error.pattern,
                excerpt: error.excerpt,
            });
        }

        let exit_code = command_result?;
        log::debug!("Agent harness exited with status {exit_code}");

        if exit_code.was_successful() {
            Ok(())
        } else {
            Err(AgentDriverError::HarnessCommandFailed {
                exit_code: exit_code.value(),
            })
        }
    }

    /// Subscribe to the singleton `CLIAgentSessionsModel` so that idle-on-complete
    /// timers are driven by CLI agent session status changes.
    ///
    /// Task state reporting is handled centrally by `LocalAgentTaskSyncModel`;
    /// the driver only registers the `terminal_view_id → task_id` mapping
    /// so that the sync model can look up the task for each session.
    fn subscribe_to_cli_agent_session_events(
        &self,
        harness_exit: IdleTimeoutSender<()>,
        ctx: &mut ModelContext<Self>,
    ) {
        let terminal_view_id = self.terminal_driver.as_ref(ctx).terminal_view().id();

        // Register this session with LocalAgentTaskSyncModel so CLI agent
        // status changes are reported to the server.
        if let Some(task_id) = self.task_id {
            LocalAgentTaskSyncModel::handle(ctx).update(ctx, |model, ctx| {
                model.register_cli_session(terminal_view_id, task_id, ctx);
            });
        }

        ctx.subscribe_to_model(
            &CLIAgentSessionsModel::handle(ctx),
            move |me, event, ctx| match event {
                CLIAgentSessionsModelEvent::StatusChanged {
                    terminal_view_id: event_tid,
                    status,
                    ..
                } => {
                    if *event_tid != terminal_view_id {
                        return;
                    }

                    // Drive idle-on-complete timer for the harness exit signal.
                    match status {
                        CLIAgentSessionStatus::Success | CLIAgentSessionStatus::Blocked { .. } => {
                            if let Some(idle_timeout) = me.idle_on_complete {
                                log::info!(
                                    "Ambient agent CLI lifecycle: event=idle_timeout_scheduled task_id={:?} terminal_view_id={terminal_view_id:?} timeout={idle_timeout:?}",
                                    me.task_id
                                );
                                harness_exit.end_run_after(&ctx.background_executor(), idle_timeout, ());
                            } else {
                                log::info!(
                                    "Ambient agent CLI lifecycle: event=run_completion_immediate task_id={:?} terminal_view_id={terminal_view_id:?}",
                                    me.task_id
                                );
                                harness_exit.end_run_now(());
                            }
                        }
                        CLIAgentSessionStatus::InProgress => {
                            log::info!(
                                "Ambient agent CLI lifecycle: event=idle_timeout_cancel_requested task_id={:?} terminal_view_id={terminal_view_id:?} trigger=session_in_progress",
                                me.task_id
                            );
                            harness_exit.cancel_idle_timeout();
                        }
                    }
                }
                CLIAgentSessionsModelEvent::SessionUpdated {
                    terminal_view_id: event_tid,
                    ..
                } => {
                    if *event_tid != terminal_view_id {
                        return;
                    }

                    let Some(runner) = me.harness.clone() else {
                        return;
                    };
                    let spawner = ctx.spawner();
                    ctx.spawn(
                        async move {
                            log::debug!(
                                "Triggering post-turn harness session update from CLI agent event"
                            );
                            report_if_error!(runner
                                .handle_session_update(&spawner)
                                .await
                                .context("Failed to update harness state from CLI session event"));
                            log::debug!("Triggering post-turn save of harness conversation data");
                            report_if_error!(runner
                                .save_conversation(SavePoint::PostTurn, &spawner)
                                .await
                                .context("Failed to save harness conversation (post-turn)"));
                        },
                        |_, _, _| {},
                    );
                }
                CLIAgentSessionsModelEvent::Started { .. }
                | CLIAgentSessionsModelEvent::InputSessionChanged { .. }
                | CLIAgentSessionsModelEvent::Ended { .. } => {}
            },
        );
    }

    /// Handle events re-emitted by the `TerminalDriver`.
    fn handle_terminal_driver_event(
        &mut self,
        event: &TerminalDriverEvent,
        ctx: &mut ModelContext<Self>,
    ) {
        match event {
            TerminalDriverEvent::SlowBootstrap => {
                eprintln!(
                    "Warning: Terminal session is slow to bootstrap. See https://localhost/support-and-community/troubleshooting-and-support/known-issues#shells to troubleshoot."
                );
            }
            TerminalDriverEvent::EstablishedSharedSession {
                session_id,
                join_url,
            } => {
                write_session_joined(join_url, self.output_format);

                // If running as part of a task, store the session-sharing link.
                if let Some(task_id) = self.task_id {
                    let server_api = ServerApiProvider::as_ref(ctx).get_ai_client();
                    let session_id = session_id.clone();
                    ctx.spawn(
                        async move {
                            report_if_error!(server_api
                                .update_agent_task(task_id, None, Some(session_id), None, None)
                                .await
                                .context("Error setting ambient agent shared session ID"));
                        },
                        |_, _, _| {},
                    );
                }
            }
        }
    }

    /// Perform cleanup after the agent has finished running.
    async fn cleanup(spawner: ModelSpawner<Self>) {
        let Ok(task_id) = spawner.spawn(|me, _| me.task_id.clone()).await else {
            log::error!("Unable to retrieve task_id for cleanup");
            return;
        };

        log::info!(
            "Ambient agent lifecycle: event=driver_cleanup_started task_id={task_id:?} next=terminal_process_exit"
        );
    }

    /// Invoke the end-of-run snapshot upload pipeline if the feature flag is enabled and this
    /// driver is associated with a cloud task. Errors are logged internally; this helper always
    /// returns so cleanup can proceed.
    /// Cloud handoff feature has been removed in local version, so this function does nothing.
    async fn run_snapshot_upload(_spawner: &ModelSpawner<Self>) {
        // Cloud handoff feature has been removed in local version.
        // This function is no longer used but kept for compatibility.
    }
}

/// Build the env-var map for the agent terminal session from managed secrets.
///
/// Invariant: the server resolves at most one typed auth secret per harness, so
/// env-var collisions between typed secrets cannot occur in practice.
///
/// Precedence order:
/// 1. Worker-injected process env (already non-empty in `std::env`). Never overridden.
/// 2. Typed auth secrets (`AnthropicApiKey`). Inserted atomically:
///    if any one env var for a typed secret is already worker-injected, the entire
///    secret is skipped.
/// 3. Generic `RawValue` secrets. Skipped on collision with either of the above.
fn build_secret_env_vars(
    secrets: &HashMap<String, ManagedSecretValue>,
) -> HashMap<OsString, OsString> {
    let mut env_vars = HashMap::with_capacity(secrets.len() + 1);

    // Phase 1: Record which env-var names are claimed by typed auth secrets.
    let typed_env_names = typed_secret_env_names(secrets);

    // Phase 2: Insert typed auth secrets atomically.
    for (name, secret) in secrets {
        let entries = typed_secret_entries(secret);
        if entries.is_empty() {
            continue;
        }

        if let Some((conflict, _)) = entries
            .iter()
            .find(|(env_name, _)| std::env::var(env_name).is_ok_and(|v| !v.is_empty()))
        {
            log::warn!(
                "Skipping auth secret '{name}' ({:?}): '{conflict}' is already set \
                 in the process environment",
                secret.secret_type(),
            );
            continue;
        }

        for (env_name, env_value) in entries {
            env_vars.insert(OsString::from(env_name), OsString::from(env_value));
        }
    }

    // Phase 3: Insert generic RawValue secrets, skipping any that collide
    // with worker-injected env vars or typed-secret-claimed names.
    for (name, secret) in secrets {
        let ManagedSecretValue::RawValue { value } = secret else {
            continue;
        };
        let env_name = name.as_str();

        if std::env::var(env_name).is_ok_and(|v| !v.is_empty()) {
            log::warn!("Skipping managed secret {env_name}: already set in environment");
            continue;
        }
        if typed_env_names.contains(env_name) {
            log::warn!("Skipping generic secret '{env_name}': overridden by a typed auth secret");
            continue;
        }

        env_vars.insert(OsString::from(env_name), OsString::from(value.as_str()));
    }

    env_vars
}

/// The env-var names that any typed auth secret in `secrets` will populate.
/// Used for phase-3 collision detection and by the suffix resolver.
fn typed_secret_env_names(secrets: &HashMap<String, ManagedSecretValue>) -> HashSet<&'static str> {
    let mut names = HashSet::new();
    for secret in secrets.values() {
        for (env_name, _) in typed_secret_entries(secret) {
            names.insert(env_name);
        }
    }
    names
}

fn typed_secret_entries(secret: &ManagedSecretValue) -> Vec<(&'static str, &str)> {
    match secret {
        ManagedSecretValue::RawValue { .. } => vec![],
        ManagedSecretValue::AnthropicApiKey { api_key } => {
            vec![("ANTHROPIC_API_KEY", api_key.as_str())]
        }
        ManagedSecretValue::OpenaiApiKey { api_key, .. } => {
            vec![("OPENAI_API_KEY", api_key.as_str())]
        }
    }
}

impl Entity for AgentDriver {
    type Event = ();
}

/// The only reason that `AgentDriver` is a singleton entity is to ensure the UI framework
/// doesn't drop it. Generally, we should not assume there's only one running agent.
impl SingletonEntity for AgentDriver {}

/// Write the run ID to stdout using the appropriate output format.
pub(super) fn write_run_started(run_id: &str, output_format: OutputFormat) {
    report_if_error!(output::with_stdout_buffered(|buf| match output_format {
        OutputFormat::Json | OutputFormat::Ndjson => output::json::run_started(run_id, buf),
        OutputFormat::Text | OutputFormat::Pretty => output::text::run_started(run_id, buf),
    })
    .context("Failed to write run ID"));
}

/// Report a driver-level error to the server for the given task.
///
/// Used for errors that occur before or outside a conversation. Errors
/// that occur while the agent is running should be reported through
/// the `LocalAgentTaskSyncModel`.
pub(super) async fn report_driver_error(
    task_id: AmbientAgentTaskId,
    err: &AgentDriverError,
    server_api: &Arc<dyn AIClient>,
) {
    let (state, status_update) = error_classification::classify_driver_error(err);
    if let Err(e) = server_api
        .update_agent_task(task_id, Some(state), None, None, Some(status_update))
        .await
    {
        report_error!(
            anyhow!(e).context(format!("Failed to report driver error for task {task_id}"))
        );
    }
}

/// Stamps `parent_agent_id` (= parent's `run_id` under v2) onto the
/// driver-hosted conversation so the streamer's child-role check
/// succeeds. No-op when `parent_run_id` is `None` (a top-level run).
fn stamp_parent_agent_id_if_some(
    conv_id: AIConversationId,
    parent_run_id: Option<&str>,
    ctx: &mut ModelContext<AgentDriver>,
) {
    let Some(parent_run_id) = parent_run_id else {
        return;
    };
    let parent_run_id = parent_run_id.to_owned();
    BlocklistAIHistoryModel::handle(ctx).update(ctx, |history, _| {
        if let Some(conv) = history.conversation_mut(&conv_id) {
            conv.set_parent_agent_id(parent_run_id);
        }
    });
}

/// Write the session URL to stdout using the appropriate output format
fn write_session_joined(join_url: &str, output_format: OutputFormat) {
    report_if_error!(output::with_stdout_buffered(|buf| match output_format {
        OutputFormat::Json | OutputFormat::Ndjson =>
            output::json::shared_session_established(join_url, buf),
        OutputFormat::Text | OutputFormat::Pretty => {
            output::text::shared_session_established(join_url, buf)
        }
    })
    .context("Failed to write shared session event"));
}
