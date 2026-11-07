//! OpenBot module for integrating bot capabilities into group pages.
//!
//! This module provides:
//! - Multi-platform bot support (Telegram, Discord, etc.)
//! - Group chat management
//! - Command system and agent routing
//! - Message forwarding and status synchronization

#[cfg(feature = "openbot")]
pub mod config;
#[cfg(feature = "openbot")]
pub mod dispatcher;
#[cfg(feature = "openbot")]
pub mod handlers;
#[cfg(feature = "openbot")]
pub mod router;
#[cfg(feature = "openbot")]
pub mod models;

#[cfg(feature = "openbot")]
pub mod telegram;

#[cfg(feature = "openbot")]
pub use config::BotConfig;
#[cfg(feature = "openbot")]
pub use dispatcher::MessageDispatcher;
#[cfg(feature = "openbot")]
pub use models::{BotPlatform, BotMessage, BotCommand};

#[cfg(feature = "openbot")]
pub use telegram::TelegramBot;
