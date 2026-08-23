use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Role for a shared session participant
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Role {
    Reader,
    Executor,
    /// Executor, and can change ACLs of others
    Full,
}

impl Role {
    /// Returns true if this role has execution permissions.
    pub fn can_execute(&self) -> bool {
        matches!(self, Role::Executor | Role::Full)
    }

    /// Downgrades `Full` to `Executor` for clients that don't support the Full role.
    pub fn downgrade_full(&mut self) {
        if *self == Role::Full {
            *self = Role::Executor;
        }
    }
}

impl Default for Role {
    fn default() -> Self {
        Self::Reader
    }
}

/// An ID for a shared session participant
#[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct ParticipantId(String);

impl ParticipantId {
    pub fn new() -> ParticipantId {
        ParticipantId(Uuid::new_v4().to_string())
    }
}

impl Default for ParticipantId {
    fn default() -> Self {
        ParticipantId::new()
    }
}

impl std::fmt::Display for ParticipantId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

/// An ID for a shared session
#[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct SessionId(String);

impl SessionId {
    pub fn new() -> SessionId {
        SessionId(Uuid::new_v4().to_string())
    }
}

impl Default for SessionId {
    fn default() -> Self {
        SessionId::new()
    }
}

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

impl std::str::FromStr for SessionId {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(SessionId(s.to_string()))
    }
}

/// Point in a terminal
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Point {
    pub row: usize,
    pub column: usize,
}

impl std::fmt::Display for Point {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "({}, {})", self.row, self.column)
    }
}

/// Agent attachment
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum AgentAttachment {
    /// Reference to a terminal block
    BlockReference { block_id: String },
    /// Plain text attachment
    PlainText { content: String },
    /// Reference to an uploaded file
    FileReference {
        attachment_id: String,
        file_name: String,
    },
}

/// Server conversation token
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct ServerConversationToken(String);

impl std::fmt::Display for ServerConversationToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.as_str())
    }
}

impl std::str::FromStr for ServerConversationToken {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(ServerConversationToken(s.to_string()))
    }
}

impl ServerConversationToken {
    /// Creates a ServerConversationToken from a UUID string.
    pub fn from_uuid(uuid: uuid::Uuid) -> Self {
        ServerConversationToken(uuid.to_string())
    }

    /// Returns the token as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Long running command agent interaction state
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum LongRunningCommandAgentInteractionState {
    InControl,
    TaggedIn,
    NotInteracting,
}

/// Ordered terminal event type
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum OrderedTerminalEventType {
    AgentResponseEvent {
        response_initiator: ParticipantId,
        response_event: String,
        forked_from_conversation_token: Option<String>,
    },
    AgentConversationReplayStarted,
    AgentConversationReplayEnded,
    CommandExecutionStarted {
        command: String,
    },
    CommandExecutionFinished {
        command: String,
        exit_code: i32,
    },
    Resize {
        width: u16,
        height: u16,
    },
    PtyBytesRead {
        data: Vec<u8>,
    },
}
