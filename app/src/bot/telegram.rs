//! Telegram bot implementation.

use std::sync::Arc;
use tokio::sync::RwLock;

use teloxide::prelude::*;
use teloxide::types::{ChatId, Message, Update};

use super::config::BotConfig;
use super::models::{BotMessage, BotResponse};
use super::dispatcher::MessageDispatcher;

/// Telegram bot client
pub struct TelegramBot {
    config: BotConfig,
    dispatcher: Arc<RwLock<MessageDispatcher>>,
    client: Option<Arc<Teloxide>>,
}

impl TelegramBot {
    pub fn new(config: BotConfig) -> Self {
        Self {
            config: config.clone(),
            dispatcher: Arc::new(RwLock::new(MessageDispatcher::new(config))),
            client: None,
        }
    }
    
    /// Start the bot and begin polling for messages
    pub async fn start(&mut self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        log::info!("Starting Telegram bot...");
        
        let client = Teloxide::builder(&self.config.token)
            .build()
            .map_err(|e| format!("Failed to create Telegram client: {}", e))?;
        
        self.client = Some(Arc::new(client));
        
        // Set up update handler
        let dispatcher = self.dispatcher.clone();
        let allowed_groups = self.config.allowed_groups.clone();
        let admin_users = self.config.admin_users.clone();
        
        // Create update stream handler
        tokio::spawn(async move {
            Self::run_polling(dispatcher, allowed_groups, admin_users).await;
        });
        
        log::info!("Telegram bot started successfully");
        Ok(())
    }
    
    async fn run_polling(
        dispatcher: Arc<RwLock<MessageDispatcher>>,
        _allowed_groups: Vec<String>,
        _admin_users: Vec<String>,
    ) {
        log::info!("Polling loop started");
        
        // In a real implementation, this would use teloxide's update stream
        // For now, this is a placeholder showing the structure
        
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            // Process updates here
        }
    }
    
    /// Convert a Telegram message to our internal BotMessage format
    fn convert_telegram_message(msg: &Message) -> BotMessage {
        let chat_id = msg.chat.id.0.to_string();
        let is_group = matches!(msg.chat.kind, teloxide::types::ChatKind::PublicGroup(_) | teloxide::types::ChatKind::PrivateGroup(_));
        
        let from_user_id = msg.from.as_ref()
            .map(|u| u.id.0.to_string())
            .unwrap_or_default();
        
        let from_username = msg.from.as_ref()
            .and_then(|u| u.username.clone());
        
        let text = msg.text().unwrap_or("").to_string();
        
        // Check if bot is mentioned (simplified - in production check properly)
        let mentions_bot = text.contains("@panel") || text.contains("@Panel");
        
        let reply_to = msg.reply_to_message.as_ref()
            .map(|m| m.id.0.to_string());
        
        BotMessage {
            id: msg.id.0.to_string(),
            platform: super::config::BotPlatform::Telegram,
            chat_id,
            is_group,
            from_user_id,
            from_username,
            text,
            timestamp: std::time::SystemTime::now(),
            mentions_bot,
            reply_to_message_id: reply_to,
        }
    }
    
    /// Send a response back to Telegram
    async fn send_response(
        &self,
        chat_id: &str,
        response: &BotResponse,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let Some(ref client) = self.client else {
            return Err("Client not initialized".into());
        };
        
        let chat_id: ChatId = chat_id.parse()
            .map_err(|e| format!("Invalid chat ID: {}", e))?
            .into();
        
        client
            .send_message(chat_id, &response.text)
            .await
            .map_err(|e| format!("Failed to send message: {}", e))?;
        
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_bot_creation() {
        let config = BotConfig {
            platform: super::super::config::BotPlatform::Telegram,
            token: "test_token".to_string(),
            allowed_groups: vec![],
            admin_users: vec![],
            enabled: true,
            polling_interval: 1,
        };
        
        let bot = TelegramBot::new(config);
        assert_eq!(bot.config.platform, super::super::config::BotPlatform::Telegram);
    }
}
