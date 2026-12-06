# Panel Bot Integration

Panel now supports integration with messaging platforms like Telegram, enabling AI assistant capabilities in group chats and direct messages.

## Features

- **Multi-platform Support**: Telegram (more platforms coming)
- **Group Chat Support**: Respond to mentions in groups
- **Command System**: `/help`, `/status`, `/agent`, `/run`, etc.
- **Agent Routing**: Automatically route messages to specialized agents (coder, reviewer, terminal, research)
- **Conversation History**: Track context per chat/group
- **Security**: Admin controls and allowed groups list

## Setup Telegram Bot

### 1. Create a Bot

1. Open Telegram and search for `@BotFather`
2. Send `/newbot` command
3. Follow the instructions to create your bot
4. Copy the API token provided

### 2. Configure Environment Variables

```bash
# Required: Your bot token from BotFather
export TELEGRAM_BOT_TOKEN="1234567890:ABCdefGHIjklMNOpqrsTUVwxyz"

# Optional: Restrict to specific groups (comma-separated group IDs)
export TELEGRAM_ALLOWED_GROUPS="-1001234567890,-1009876543210"

# Optional: Admin user IDs (comma-separated)
export TELEGRAM_ADMIN_USERS="123456789,987654321"
```

### 3. Start the Bot

```rust
use panel::bot::example::start_telegram_bot;

#[tokio::main]
async fn main() {
    start_telegram_bot().await.expect("Failed to start bot");
}
```

Or use the CLI:

```bash
cargo run --bin dev --features telegram-bot
```

## Available Commands

| Command | Description | Example |
|---------|-------------|---------|
| `/start` | Initialize bot and show welcome message | `/start` |
| `/help` | Show available commands | `/help` |
| `/status` | Check bot status and connected agents | `/status` |
| `/agent <name>` | Switch to specific agent | `/agent coder` |
| `/run <cmd>` | Execute terminal command | `/run ls -la` |
| `/clear` | Clear conversation history | `/clear` |

## Agent Types

The bot can automatically route messages to specialized agents:

- **Default**: General purpose assistant
- **Coder**: Code generation and review
- **Reviewer**: Security and quality analysis
- **Terminal**: Command execution and automation
- **Research**: Information gathering and analysis

## Group Chat Behavior

In group chats, the bot only responds when:
1. Mentioned directly (`@panel` or `@Panel`)
2. Replying to a bot message
3. A command is used (`/help`, etc.)

This prevents spam in busy groups.

## Security Considerations

1. **Token Security**: Never commit your bot token to version control
2. **Allowed Groups**: Restrict bot access to trusted groups only
3. **Admin Users**: Designate trusted users as admins
4. **Command Execution**: Be cautious with `/run` command in production

## Architecture

```
┌─────────────┐     ┌──────────────┐     ┌─────────────┐
│  Telegram   │────▶│  Dispatcher  │────▶│Agent Router │
│   Client    │◀────│              │◀────│             │
└─────────────┘     └──────────────┘     └─────────────┘
                         │                    │
                         ▼                    ▼
                   ┌──────────────┐    ┌─────────────┐
                   │   Handlers   │    │   Agents    │
                   │  (Commands)  │    │(Coder, etc.)│
                   └──────────────┘    └─────────────┘
```

## Future Enhancements

- [ ] Discord integration
- [ ] Slack integration
- [ ] WhatsApp support
- [ ] Voice message support
- [ ] File sharing
- [ ] Multi-language support
- [ ] Custom command plugins
- [ ] Webhook mode (instead of polling)
- [ ] Message encryption

## Troubleshooting

### Bot not responding

1. Check if `TELEGRAM_BOT_TOKEN` is set correctly
2. Verify bot is added to the group (if using groups)
3. Check logs for error messages: `tail -f ~/Library/Logs/panel.log`

### Commands not working

1. Ensure commands start with `/`
2. Check if user is in allowed groups list
3. Verify bot has proper permissions in group

### Agent switching not working

1. Use exact agent names: `default`, `coder`, `reviewer`, `terminal`, `research`
2. Check bot logs for agent routing decisions

## Contributing

To add support for new platforms:

1. Create a new module under `app/src/bot/<platform>/`
2. Implement the platform client
3. Add message handlers
4. Register in the dispatcher
5. Update this documentation

See `app/src/bot/telegram/` for reference implementation.
