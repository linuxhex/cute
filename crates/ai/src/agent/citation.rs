use std::fmt::Display;

use panel_multi_agent_api as api;

/// A citation listed in an AI response.
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub enum AIAgentCitation {
    PanelDriveObject { uid: String },
    PanelDocumentation { path: String },
    WebPage { url: String },
}

impl Display for AIAgentCitation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AIAgentCitation::PanelDriveObject { uid } => {
                write!(f, "Panel Drive Object: {uid}")
            }
            AIAgentCitation::PanelDocumentation { path } => {
                write!(f, "Panel Documentation: {path}")
            }
            AIAgentCitation::WebPage { url } => {
                write!(f, "Web Page: {url}")
            }
        }
    }
}

/// Error type for Citation conversion errors
#[derive(Debug, thiserror::Error)]
#[error("Unknown citation type")]
pub struct UnknownCitationTypeError;

impl TryFrom<api::Citation> for AIAgentCitation {
    type Error = UnknownCitationTypeError;

    fn try_from(citation: api::Citation) -> Result<Self, Self::Error> {
        // NOTE: the `api::DocumentType::*` variants below come from vendored
        // proto code (vendor/panel-proto-apis/apis/multi_agent/v1/citations.proto),
        // whose enum values are still CUTE_DRIVE_* / CUTE_DOCUMENTATION. They
        // rename only when the vendored package is renamed.
        let doc_type = api::DocumentType::try_from(citation.document_type)
            .unwrap_or(api::DocumentType::Unknown);

        match doc_type {
            // 这些变体名来自 proto 生成代码（Wire 协议名，必须与服务端一致），不能改名。
            api::DocumentType::CuteDriveWorkflow
            | api::DocumentType::CuteDriveNotebook
            | api::DocumentType::CuteDriveEnvVar
            | api::DocumentType::Rule => Ok(AIAgentCitation::PanelDriveObject {
                uid: citation.document_id,
            }),
            api::DocumentType::CuteDocumentation => Ok(AIAgentCitation::PanelDocumentation {
                path: citation.document_id,
            }),
            api::DocumentType::WebPage => Ok(AIAgentCitation::WebPage {
                url: citation.document_id,
            }),
            api::DocumentType::Unknown => Err(UnknownCitationTypeError),
        }
    }
}
