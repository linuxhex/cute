use futures::future::BoxFuture;
use cuteui::ModelContext;

use ai::api_keys::{ApiKeyManager, AwsCredentialsState};

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum LoadAwsCredentialsError {
    NotConfigured,
    CredentialsLoadFailed(String),
}

impl std::fmt::Display for LoadAwsCredentialsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConfigured => write!(f, "No AWS credentials configured"),
            Self::CredentialsLoadFailed(msg) => {
                write!(f, "Failed to load AWS credentials: {msg}")
            }
        }
    }
}

impl std::error::Error for LoadAwsCredentialsError {}

pub(crate) fn aws_role_session_name(run_id: &str) -> String {
    format!("Oz_Run_{run_id}")
}

pub trait AwsCredentialRefresher {
    fn register_model_event_dispatcher(
        &mut self,
        model_events: &cuteui::ModelHandle<crate::terminal::model_events::ModelEventDispatcher>,
        ctx: &mut ModelContext<Self>,
    ) where
        Self: Sized;

    fn subscribe_to_settings_changes(&mut self, ctx: &mut ModelContext<Self>)
    where
        Self: Sized;
}

impl AwsCredentialRefresher for ApiKeyManager {
    fn register_model_event_dispatcher(
        &mut self,
        _model_events: &cuteui::ModelHandle<crate::terminal::model_events::ModelEventDispatcher>,
        _ctx: &mut ModelContext<Self>,
    ) {
    }

    fn subscribe_to_settings_changes(&mut self, _ctx: &mut ModelContext<Self>) {}
}

pub(crate) fn refresh_aws_credentials(
    manager: &mut ApiKeyManager,
    ctx: &mut ModelContext<ApiKeyManager>,
) -> BoxFuture<'static, Result<(), String>> {
    manager.set_aws_credentials_state(AwsCredentialsState::Disabled, ctx);
    Box::pin(async { Ok(()) })
}
