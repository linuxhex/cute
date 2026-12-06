//! Command handler for processing bot commands.

use super::models::{BotMessage, BotResponse, BotCommand};

/// Handles bot commands like /help, /status, /agent, /run, etc.
pub struct CommandHandler;

impl CommandHandler {
    pub fn new() -> Self {
        Self
    }
    
    /// Process a command and return appropriate response
    pub async fn handle_command(&self, message: &BotMessage, current_agent: &str) -> Option<BotResponse> {
        let command = BotCommand::parse(&message.text);
        
        match command {
            BotCommand::Start => Some(self.handle_start(message)),
            BotCommand::Help => Some(self.handle_help()),
            BotCommand::Status => Some(self.handle_status()),
            BotCommand::Agent { name } => Some(self.handle_agent_switch(&name, current_agent)),
            BotCommand::Run { command } => Some(self.handle_run(&command)),
            BotCommand::Clear => Some(self.handle_clear()),
            BotCommand::Unknown(cmd) => Some(self.handle_unknown(&cmd)),
        }
    }
    
    fn handle_start(&self, message: &BotMessage) -> BotResponse {
        let greeting = if message.is_group {
            format!("👋 Hello {}! I'm OpenBot, your AI assistant.", 
                message.from_username.as_deref().unwrap_or("everyone"))
        } else {
            "👋 Hello! I'm OpenBot, your AI assistant.".to_string()
        };
        
        BotResponse {
            text: format!(
                "{}\n\n\
                 I can help you with:\n\
                 • 💻 Code generation and review\n\
                 • 🔍 Security analysis\n\
                 • ⚙️ Command execution\n\
                 • 📊 Research and information gathering\n\
                 \n\
                 Type /help to see all available commands.",
                greeting
            ),
            conversation_id: None,
            broadcast: message.is_group,
        }
    }
    
    fn handle_help(&self) -> BotResponse {
        BotResponse {
            text: "📖 Available Commands\n\
                   ━━━━━━━━━━━━━━━━\n\
                   /start - Initialize bot\n\
                   /help - Show this help message\n\
                   /status - Check bot status\n\
                   /agent <name> - Switch agent (default, coder, reviewer, terminal, research)\n\
                   /run <cmd> - Execute terminal command\n\
                   /clear - Clear conversation history\n\
                   \n\
                   In group chats, mention me (@panel) or reply to my messages to interact.".to_string(),
            conversation_id: None,
            broadcast: false,
        }
    }
    
    fn handle_status(&self) -> BotResponse {
        // This will be filled by the dispatcher which has access to full state
        BotResponse {
            text: "Checking status...".to_string(),
            conversation_id: None,
            broadcast: false,
        }
    }
    
    fn handle_agent_switch(&self, agent_name: &str, current_agent: &str) -> BotResponse {
        match super::models::AgentType::from_name(agent_name) {
            Some(agent_type) => {
                BotResponse {
                    text: format!(
                        "✅ Switched from '{}' to '{}' agent.\n\
                         \n\
                         {}\n\
                         \n\
                         Ready to assist!",
                        current_agent,
                        agent_type.name(),
                        agent_type.description()
                    ),
                    conversation_id: None,
                    broadcast: false,
                }
            }
            None => {
                BotResponse {
                    text: format!(
                        "❌ Unknown agent '{}'.\n\
                         \n\
                         Available agents:\n\
                         • default - General purpose\n\
                         • coder - Code generation\n\
                         • reviewer - Security review\n\
                         • terminal - Command execution\n\
                         • research - Information gathering",
                        agent_name
                    ),
                    conversation_id: None,
                    broadcast: false,
                }
            }
        }
    }
    
    fn handle_run(&self, command: &str) -> BotResponse {
        // Safety warning for command execution
        BotResponse {
            text: format!(
                "⚠️ Command Execution Request\n\
                 ━━━━━━━━━━━━━━━━\n\
                 Command: `{}`\n\
                 \n\
                 Note: Command execution is disabled in production for security reasons.\n\
                 This feature should only be enabled in trusted environments with admin controls.",
                command
            ),
            conversation_id: None,
            broadcast: false,
        }
    }
    
    fn handle_clear(&self) -> BotResponse {
        BotResponse {
            text: "🗑️ Conversation history cleared.".to_string(),
            conversation_id: None,
            broadcast: false,
        }
    }
    
    fn handle_unknown(&self, command: &str) -> BotResponse {
        BotResponse {
            text: format!(
                "❓ Unknown command: {}\n\
                 \n\
                 Type /help to see available commands.",
                command
            ),
            conversation_id: None,
            broadcast: false,
        }
    }
}
