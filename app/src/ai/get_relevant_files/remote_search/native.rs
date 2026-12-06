use std::path::PathBuf;

use panelui::{AppContext, ModelContext};

use crate::ai::agent::{SearchCodebaseFailureReason, SearchCodebaseResult};
use crate::ai::blocklist::SessionContext;
use crate::ai::get_relevant_files::controller::GetRelevantFilesController;

pub(super) enum RemoteSearchRequest {
    #[allow(dead_code)]
    Pending(futures_util::stream::AbortHandle),
    Ready(SearchCodebaseResult),
}

pub(super) fn root_directory_for_search(
    session_context: &SessionContext,
    _requested_codebase_path: Option<&str>,
    _app: &AppContext,
) -> Option<PathBuf> {
    session_context
        .current_working_directory()
        .as_ref()
        .map(|s| PathBuf::from(s))
}

pub(super) fn send_request(
    _query: String,
    _partial_paths: Option<Vec<String>>,
    _session_context: SessionContext,
    _requested_codebase_path: Option<String>,
    _action_id: crate::ai::agent::AIAgentActionId,
    _ctx: &mut ModelContext<GetRelevantFilesController>,
) -> RemoteSearchRequest {
    RemoteSearchRequest::Ready(SearchCodebaseResult::Failed {
        reason: SearchCodebaseFailureReason::ClientError,
        message: "Remote codebase search is unavailable because the remote server module has been removed.".to_string(),
    })
}
