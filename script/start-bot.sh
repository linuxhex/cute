#!/bin/bash
# Start Panel Telegram Bot
# Usage: ./script/start-bot.sh

set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

echo "🦞 Starting Panel Telegram Bot..."

# Check if token is set
if [ -z "$TELEGRAM_BOT_TOKEN" ]; then
    echo "❌ Error: TELEGRAM_BOT_TOKEN environment variable is not set"
    echo ""
    echo "Please set it:"
    echo "  export TELEGRAM_BOT_TOKEN='your_token_here'"
    echo ""
    echo "Or create a .env file in the project root with:"
    echo "  TELEGRAM_BOT_TOKEN=your_token_here"
    exit 1
fi

# Load .env file if it exists
if [ -f "$PROJECT_ROOT/.env" ]; then
    echo "📋 Loading environment from .env file..."
    export $(grep -v '^#' "$PROJECT_ROOT/.env" | xargs)
fi

# Build the project
echo "🔨 Building project..."
cd "$PROJECT_ROOT"
cargo build --release

# Run the bot
echo "🚀 Starting bot..."
RUST_LOG=info cargo run --release --bin dev

echo "✅ Bot stopped"
