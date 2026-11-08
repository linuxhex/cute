//! Bot data models.

use serde::{Deserialize, Serialize};
use std::time::SystemTime;
use uuid::Uuid;

use super::config::BotPlatform;

/// Unique identifier for a bot session/conversation
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ConversationId(pub Uuid);

impl ConversationId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for ConversationId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for ConversationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Represents a message from a messaging platform
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotMessage {
    /// Unique message ID
    pub id: String,
    
    /// Platform where the message originated
    pub platform: BotPlatform,
    
    /// Chat/group ID
    pub chat_id: String,
    
    /// Whether this is a group chat
    pub is_group: bool,
    
    /// Sender user ID
    pub from_user_id: String,
    
    /// Sender username (if available)
    pub from_username: Option<String>,
    
    /// Message text content
    pub text: String,
    
    /// Timestamp when message was received
    #[serde(default = "SystemTime::now")]
    pub timestamp: SystemTime,
    
    /// Whether this message mentions the bot
    pub mentions_bot: bool,
    
    /// Message this is replying to (if any)
    pub reply_to_message_id: Option<String>,
}

impl BotMessage {
    /// Create a unique key for this conversation (chat_id + optional thread)
    pub fn conversation_key(&self) -> String {
        format!("{}:{}", self.platform, self.chat_id)
    }
}

/// Bot commands that can be executed
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum BotCommand {
    /// Show welcome message and initialize bot
    Start,
    
    /// Show available commands
    Help,
    
    /// Check bot status and connected agents
    Status,
    
    /// Switch to a specific agent
    Agent { name: String },
    
    /// Execute a terminal command
    Run { command: String },
    
    /// Clear conversation history
    Clear,
    
    /// Unknown or unsupported command
    Unknown(String),
}

impl BotCommand {
    /// Parse a command from message text
    pub fn parse(text: &str) -> Self {
        let text = text.trim();
        
        if !text.starts_with('/') {
            return BotCommand::Unknown(text.to_string());
        }
        
        let parts: Vec<&str> = text[1..].splitn(2, ' ').collect();
        let command = parts[0].to_lowercase();
        let args = parts.get(1).map(|s| s.trim()).unwrap_or("");
        
        match command.as_str() {
            "start" => BotCommand::Start,
            "help" => BotCommand::Help,
            "status" => BotCommand::Status,
            "agent" => {
                if args.is_empty() {
                    BotCommand::Unknown("/agent requires an agent name".to_string())
                } else {
                    BotCommand::Agent { 
                        name: args.to_string() 
                    }
                }
            }
            "run" => {
                if args.is_empty() {
                    BotCommand::Unknown("/run requires a command".to_string())
                } else {
                    BotCommand::Run { 
                        command: args.to_string() 
                    }
                }
            }
            "clear" => BotCommand::Clear,
            _ => BotCommand::Unknown(format!("/{command}")),
        }
    }
    
    /// Get command description for help text
    pub fn description(&self) -> &'static str {
        match self {
            BotCommand::Start => "Initialize bot and show welcome message",
            BotCommand::Help => "Show available commands",
            BotCommand::Status => "Check bot status and connected agents",
            BotCommand::Agent { .. } => "Switch to specific agent (/agent <name>)",
            BotCommand::Run { .. } => "Execute terminal command (/run <cmd>)",
            BotCommand::Clear => "Clear conversation history",
            BotCommand::Unknown(_) => "Unknown command",
        }
    }
}

/// Available agent types for routing
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum AgentType {
    Default,
    Coder,
    Reviewer,
    Terminal,
    Research,
}

impl AgentType {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_lowercase().as_str() {
            "default" => Some(AgentType::Default),
            "coder" => Some(AgentType::Coder),
            "reviewer" => Some(AgentType::Reviewer),
            "terminal" => Some(AgentType::Terminal),
            "research" => Some(AgentType::Research),
            _ => None,
        }
    }
    
    pub fn name(&self) -> &'static str {
        match self {
            AgentType::Default => "default",
            AgentType::Coder => "coder",
            AgentType::Reviewer => "reviewer",
            AgentType::Terminal => "terminal",
            AgentType::Research => "research",
        }
    }
    
    pub fn description(&self) -> &'static str {
        match self {
            AgentType::Default => "General purpose assistant",
            AgentType::Coder => "Code generation and review",
            AgentType::Reviewer => "Security and quality analysis",
            AgentType::Terminal => "Command execution and automation",
            AgentType::Research => "Information gathering and analysis",
        }
    }
}

/// Response from bot processing
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotResponse {
    /// Text content of the response
    pub text: String,
    
    /// Optional conversation ID for tracking
    pub conversation_id: Option<ConversationId>,
    
    /// Whether this response should be sent to all group members
    pub broadcast: bool,
}
