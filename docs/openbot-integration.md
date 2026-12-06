# OpenBot 集成方案

## 概述

OpenBot已成功集成到Panel的群组页面中，提供以下核心能力：

1. **消息转发** - 在群组和个人聊天中接收和发送消息
2. **命令执行** - 支持 `/start`, `/help`, `/status`, `/agent`, `/run`, `/clear` 等命令
3. **Agent路由** - 自动将消息路由到专用Agent（coder, reviewer, terminal, research）
4. **状态同步** - 实时显示Bot状态、活跃会话数等信息
5. **群组管理** - 配置允许的群组、管理员用户、响应策略

## 架构设计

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
                         │
                         ▼
                   ┌──────────────┐
                   │ Group Page UI│
                   └──────────────┘
```

## 文件结构

```
app/src/bot/
├── mod.rs              # 模块入口
├── config.rs           # 配置管理
├── models.rs           # 数据模型
├── dispatcher.rs       # 消息分发器
├── handlers.rs         # 命令处理器
├── router.rs           # Agent路由器
└── telegram.rs         # Telegram实现

app/src/workspace/view/
└── openbot_group_view.rs  # 群组管理UI
```

## 使用方法

### 1. 启用功能

在 `Cargo.toml` 中添加feature：
```bash
cargo build --features openbot
```

### 2. 配置环境变量

```bash
# Bot Token（从@BotFather获取）
export TELEGRAM_BOT_TOKEN="1234567890:ABCdefGHIjklMNOpqrsTUVwxyz"

# 可选：限制允许的群组（逗号分隔的群组ID）
export TELEGRAM_ALLOWED_GROUPS="-1001234567890,-1009876543210"

# 可选：管理员用户ID（逗号分隔）
export TELEGRAM_ADMIN_USERS="123456789,987654321"
```

### 3. 启动应用

```bash
cargo run --bin dev --features openbot
```

### 4. 在群组页面中管理

启动应用后，可以在workspace中找到OpenBot群组管理面板，进行以下操作：
- 查看Bot状态（启用/禁用）
- 打开设置页面
- 查看详细状态信息

## 可用命令

| 命令 | 描述 | 示例 |
|------|------|------|
| `/start` | 初始化Bot并显示欢迎消息 | `/start` |
| `/help` | 显示可用命令列表 | `/help` |
| `/status` | 检查Bot状态和连接的Agent | `/status` |
| `/agent <name>` | 切换到特定Agent | `/agent coder` |
| `/run <cmd>` | 执行终端命令 | `/run ls -la` |
| `/clear` | 清除对话历史 | `/clear` |

## Agent类型

- **default** - 通用助手
- **coder** - 代码生成和审查
- **reviewer** - 安全和质量分析
- **terminal** - 命令执行和自动化
- **research** - 信息收集和分析

## 群组聊天行为

在群组聊天中，Bot仅在以下情况响应：
1. 被直接提及（`@panel` 或 `@Panel`）
2. 回复Bot的消息
3. 使用命令（`/help` 等）

这样可以避免在繁忙的群组中产生垃圾消息。

## 安全考虑

1. **Token安全** - 永远不要将Bot token提交到版本控制
2. **允许的群组** - 仅限制受信任的群组访问
3. **管理员用户** - 指定可信用户为管理员
4. **命令执行** - 在生产环境中谨慎使用 `/run` 命令

## 扩展开发

要添加对新平台的支持：

1. 在 `app/src/bot/` 下创建新模块 `<platform>/`
2. 实现平台客户端
3. 添加消息处理器
4. 在dispatcher中注册
5. 更新本文档

参考 `app/src/bot/telegram.rs` 作为实现参考。

## 技术细节

### 消息流程

1. Telegram收到消息
2. 转换为内部 `BotMessage` 格式
3. Dispatcher检查权限和速率限制
4. 解析为命令或路由到Agent
5. 生成响应并发送回Telegram

### 速率限制

- 默认响应冷却时间：5秒
- 每个聊天独立计算
- 可在配置中调整

### 会话跟踪

- 每个聊天维护独立的对话历史
- 使用UUID标识会话
- 支持Agent切换

## 故障排除

### Bot无响应

1. 检查 `TELEGRAM_BOT_TOKEN` 是否正确设置
2. 验证Bot是否已添加到群组（如果使用群组）
3. 检查日志：`tail -f ~/Library/Logs/panel.log`

### 命令不工作

1. 确保命令以 `/` 开头
2. 检查用户是否在允许的群组列表中
3. 验证Bot在群组中有适当权限

### Agent切换不工作

1. 使用准确的Agent名称：`default`, `coder`, `reviewer`, `terminal`, `research`
2. 检查Bot日志中的Agent路由决策

## 未来增强

- [ ] Discord集成
- [ ] Slack集成
- [ ] WhatsApp支持
- [ ] 语音消息支持
- [ ] 文件共享
- [ ] 多语言支持
- [ ] 自定义命令插件
- [ ] Webhook模式（替代轮询）
- [ ] 消息加密
