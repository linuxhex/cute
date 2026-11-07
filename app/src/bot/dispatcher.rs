//! Message dispatcher for routing bot messages to appropriate handlers.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::RwLock;

use super::config::{BotConfig, GroupSettings};
use super::models::{BotMessage, BotResponse, ConversationId};
use super::handlers::CommandHandler;
use super::router::AgentRouter;

/// Dispatches incoming bot messages to appropriate handlers
pub struct MessageDispatcher {
    config: BotConfig,
    group_settings: GroupSettings,
    command_handler: CommandHandler,
    agent_router: AgentRouter,
    
    /// Track conversation history per chat
    conversations: Arc<RwLock<HashMap<String, ConversationHistory>>>,
    
    /// Rate limiting: track last response time per chat
    cooldowns: Arc<RwLock<HashMap<String, std::time::Instant>>>,
}

struct ConversationHistory {
    id: ConversationId,
    current_agent: String,
    message_count: usize,
}

impl MessageDispatcher {
    pub fn new(config: BotConfig) -> Self {
        Self {
            group_settings: GroupSettings::default(),
            command_handler: CommandHandler::new(),
            agent_router: AgentRouter::new(),
            conversations: Arc::new(RwLock::new(HashMap::new())),
            cooldowns: Arc::new(RwLock::new(HashMap::new())),
            config,
        }
    }
    
    /// Process an incoming message and return a response if applicable
    pub async fn process_message(&self, message: &BotMessage) -> Option<BotResponse> {
        // Check if bot is enabled
        if !self.config.enabled {
            return None;
        }
        
        // Check if group is allowed (for group chats)
        if message.is_group && !self.config.is_group_allowed(&message.chat_id) {
            log::debug!("Ignoring message from disallowed group: {}", message.chat_id);
            return None;
        }
        
        // Check rate limiting
        if !self.check_cooldown(&message.chat_id).await {
            log::debug!("Rate limit exceeded for chat: {}", message.chat_id);
            return None;
        }
        
        // Determine if we should respond to this message
        if !self.should_respond(message).await {
            return None;
        }
        
        // Update cooldown
        self.update_cooldown(&message.chat_id).await;
        
        // Get or create conversation
        let conv_key = message.conversation_key();
        let mut conversations = self.conversations.write().await;
        let conversation = conversations.entry(conv_key.clone()).or_insert_with(|| {
            ConversationHistory {
                id: ConversationId::new(),
                current_agent: "default".to_string(),
                message_count: 0,
            }
        });
        conversation.message_count += 1;
        let conv_id = conversation.id;
        let current_agent = conversation.current_agent.clone();
        drop(conversations);
        
        // Try to parse as command first
        if message.text.starts_with('/') {
            return self.command_handler.handle_command(message, &current_agent).await;
        }
        
        // Route to appropriate agent based on content
        let agent_type = self.agent_router.route_message(message, &current_agent);
        
        // Generate response (placeholder - would integrate with actual AI agent)
        let response_text = format!(
            "[{}] Processing your message via {} agent...\n\n(In production, this would call the AI agent API)",
            conv_id,
            agent_type.name()
        );
        
        Some(BotResponse {
            text: response_text,
            conversation_id: Some(conv_id),
            broadcast: false,
        })
    }
    
    /// Check if we should respond to this message
    async fn should_respond(&self, message: &BotMessage) -> bool {
        // Always respond in direct messages
        if !message.is_group {
            return true;
        }
        
        // In groups, only respond when:
        // 1. Bot is mentioned
        if message.mentions_bot {
            return true;
        }
        
        // 2. Replying to a bot message
        if message.reply_to_message_id.is_some() {
            return true;
        }
        
        // 3. It's a command
        if message.text.starts_with('/') {
            return true;
        }
        
        false
    }
    
    /// Check if cooldown period has passed
    async fn check_cooldown(&self, chat_id: &str) -> bool {
        let cooldowns = self.cooldowns.read().await;
        if let Some(last_time) = cooldowns.get(chat_id) {
            let elapsed = last_time.elapsed();
            if elapsed.as_secs() < self.group_settings.response_cooldown {
                return false;
            }
        }
        true
    }
    
    /// Update cooldown timestamp
    async fn update_cooldown(&self, chat_id: &str) {
        let mut cooldowns = self.cooldowns.write().await;
        cooldowns.insert(chat_id.to_string(), std::time::Instant::now());
    }
    
    /// Get current status of the bot
    pub async fn get_status(&self) -> String {
        let conversations = self.conversations.read().await;
        let active_conversations = conversations.len();
        
        format!(
            "🤖 OpenBot Status\n\
             ━━━━━━━━━━━━━━━━\n\
             Platform: {}\n\
             Enabled: {}\n\
             Active Conversations: {}\n\
             Allowed Groups: {}\n\
             \n\
             Available Agents:\n\
             • default - General purpose\n\
             • coder - Code generation\n\
             • reviewer - Security review\n\
             • terminal - Command execution\n\
             • research - Information gathering",
            self.config.platform,
            if self.config.enabled { "✅" } else { "❌" },
            active_conversations,
            if self.config.allowed_groups.is_empty() {
                "All groups".to_string()
            } else {
                format!("{} groups", self.config.allowed_groups.len())
            }
        )
    }
}
