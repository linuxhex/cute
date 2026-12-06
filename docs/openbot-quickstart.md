# OpenBot 快速开始指南

## 5分钟快速上手

### 1. 创建Telegram Bot

1. 在Telegram中搜索 `@BotFather`
2. 发送 `/newbot` 命令
3. 按提示设置Bot名称
4. 复制获得的API Token（格式如：`1234567890:ABCdefGHIjklMNOpqrsTUVwxyz`）

### 2. 配置环境变量

```bash
# macOS/Linux
export TELEGRAM_BOT_TOKEN="你的token在这里"

# Windows (PowerShell)
$env:TELEGRAM_BOT_TOKEN="你的token在这里"
```

### 3. 构建并运行

```bash
# 构建（首次需要下载依赖）
cargo build --features openbot

# 运行
cargo run --bin dev --features openbot
```

### 4. 测试Bot

在Telegram中：
- 向你的Bot发送 `/start` - 应该收到欢迎消息
- 发送 `/help` - 查看可用命令列表
- 发送 `/status` - 检查Bot状态

### 5. 添加到群组

1. 在Telegram中创建或选择一个群组
2. 将你的Bot添加为成员
3. 在群组中发送 `@你的Bot名 /help` 测试

## 常用命令示例

```bash
# 切换到代码助手
/agent coder

# 执行命令（注意安全）
/run ls -la

# 清除对话历史
/clear

# 查看当前状态
/status
```

## 核心能力

✅ **智能路由** - 自动识别消息类型并路由到合适的Agent
✅ **群组支持** - 在群组中通过提及或回复与Bot交互
✅ **命令系统** - 完整的命令行界面
✅ **会话管理** - 每个聊天独立的上下文
✅ **速率限制** - 防止消息洪水

## 故障排除

**问题**: Bot没有响应
- 检查Token是否正确设置
- 确认使用了 `--features openbot`
- 查看日志文件

**问题**: 编译失败
- 确保Rust版本 >= 1.70
- 运行 `cargo update` 更新依赖

**问题**: 群组中不响应
- 确认Bot已添加到群组
- 使用 `@Bot名` 提及Bot
- 检查是否是管理员设置的允许群组

## 下一步

- 阅读完整文档：`docs/openbot-integration.md`
- 查看配置示例：`config/bot-config.example.yaml`
- 探索高级功能：自定义Agent、Webhook模式等

## 技术支持

遇到问题？查看日志：
```bash
tail -f ~/Library/Logs/panel.log | grep -i bot
```
