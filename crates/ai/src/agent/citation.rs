use std::fmt::Display;

use cute_multi_agent_api as api;

/// A citation listed in an AI response.
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub enum AIAgentCitation {
    CuteDriveObject { uid: String },
    CuteDocumentation { path: String },
    WebPage { url: String },
}

impl Display for AIAgentCitation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AIAgentCitation::CuteDriveObject { uid } => {
                write!(f, "Panel Drive Object: {uid}")
            }
            AIAgentCitation::CuteDocumentation { path } => {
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
        let doc_type = api::DocumentType::try_from(citation.document_type)
            .unwrap_or(api::DocumentType::Unknown);

        match doc_type {
            // 这些变体名来自 proto 生成代码（Wire 协议名，必须与服务端一致），不能改名。
            api::DocumentType::CuteDriveWorkflow
            | api::DocumentType::CuteDriveNotebook
            | api::DocumentType::CuteDriveEnvVar
            | api::DocumentType::Rule => Ok(AIAgentCitation::CuteDriveObject {
                uid: citation.document_id,
            }),
            api::DocumentType::CuteDocumentation => Ok(AIAgentCitation::CuteDocumentation {
                path: citation.document_id,
            }),
            api::DocumentType::WebPage => Ok(AIAgentCitation::WebPage {
                url: citation.document_id,
            }),
            api::DocumentType::Unknown => Err(UnknownCitationTypeError),
        }
    }
}
