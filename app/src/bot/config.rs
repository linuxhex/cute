//! Bot configuration and initialization.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Supported bot platforms
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum BotPlatform {
    Telegram,
    // Discord,  // Future support
    // Slack,    // Future support
}

impl std::fmt::Display for BotPlatform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BotPlatform::Telegram => write!(f, "telegram"),
        }
    }
}

/// Bot configuration loaded from environment or config file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotConfig {
    /// Platform type
    pub platform: BotPlatform,
    
    /// Bot authentication token
    pub token: String,
    
    /// Allowed group IDs (empty means all groups)
    #[serde(default)]
    pub allowed_groups: Vec<String>,
    
    /// Admin user IDs
    #[serde(default)]
    pub admin_users: Vec<String>,
    
    /// Whether the bot is enabled
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    
    /// Polling interval in seconds (for polling-based platforms)
    #[serde(default = "default_polling_interval")]
    pub polling_interval: u64,
}

fn default_enabled() -> bool {
    false
}

fn default_polling_interval() -> u64 {
    1
}

impl BotConfig {
    /// Load bot configuration from environment variables
    pub fn from_env(platform: BotPlatform) -> Option<Self> {
        let token_key = match platform {
            BotPlatform::Telegram => "TELEGRAM_BOT_TOKEN",
        };
        
        let token = std::env::var(token_key).ok()?;
        if token.trim().is_empty() {
            return None;
        }
        
        let allowed_groups = std::env::var("TELEGRAM_ALLOWED_GROUPS")
            .ok()
            .map(|s| s.split(',').map(|s| s.trim().to_string()).collect())
            .unwrap_or_default();
        
        let admin_users = std::env::var("TELEGRAM_ADMIN_USERS")
            .ok()
            .map(|s| s.split(',').map(|s| s.trim().to_string()).collect())
            .unwrap_or_default();
        
        Some(Self {
            platform,
            token,
            allowed_groups,
            admin_users,
            enabled: true,
            polling_interval: 1,
        })
    }
    
    /// Check if a group ID is allowed
    pub fn is_group_allowed(&self, group_id: &str) -> bool {
        self.allowed_groups.is_empty() || self.allowed_groups.contains(&group_id.to_string())
    }
    
    /// Check if a user is an admin
    pub fn is_admin(&self, user_id: &str) -> bool {
        !self.admin_users.is_empty() && self.admin_users.contains(&user_id.to_string())
    }
}

/// Group chat settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupSettings {
    /// Only respond when mentioned
    #[serde(default = "default_require_mention")]
    pub require_mention: bool,
    
    /// Mention keywords to trigger response
    #[serde(default = "default_mention_keywords")]
    pub mention_keywords: Vec<String>,
    
    /// Maximum message length to process
    #[serde(default = "default_max_message_length")]
    pub max_message_length: usize,
    
    /// Cooldown between responses in seconds
    #[serde(default = "default_response_cooldown")]
    pub response_cooldown: u64,
}

fn default_require_mention() -> bool {
    true
}

fn default_mention_keywords() -> Vec<String> {
    vec!["@panel".to_string(), "@Panel".to_string(), "@bot".to_string()]
}

fn default_max_message_length() -> usize {
    2000
}

fn default_response_cooldown() -> u64 {
    5
}

impl Default for GroupSettings {
    fn default() -> Self {
        Self {
            require_mention: true,
            mention_keywords: default_mention_keywords(),
            max_message_length: default_max_message_length(),
            response_cooldown: default_response_cooldown(),
        }
    }
}
