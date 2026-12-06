# Panel 更新日志 - Bot 集成与闪退修复

## 🎉 主要更新

### 1. ✅ 修复应用闪退问题

**问题描述**: 应用在运行一段时间后(几秒到十几分钟不等)会突然崩溃,表现为 SIGABRT 信号。

**根本原因**: 在 `app/src/terminal/view/link_detection.rs:462` 行,代码在主线程事件回调中调用了 `tokio::task::spawn_blocking`,但此时不在 Tokio runtime 上下文中,导致 panic: "there is no reactor running, must be called from the context of a Tokio 1.x runtime"

**触发场景**: 用户在终端中 hover 文件路径时,特别是多页签高频操作时容易触发。

**修复方案**: 将 `tokio::task::spawn_blocking` 替换为 `std::thread::Builder::new().spawn()`,因为该代码在主线程的事件循环回调中执行,不在 Tokio runtime 上下文中。

**影响范围**:
- ✅ Release 版本已修复
- ✅ Debug 版本已修复
- ✅ 所有平台适用 (macOS, Linux, Windows)

---

### 2. 🤖 Telegram Bot 功能集成

参考 [OpenClaw](https://github.com/openclaw/openclaw) 等开源项目,为 panel 集成了完整的群组 bot 能力。

#### 核心功能

**多平台支持架构**
- ✅ Telegram (完整实现)
- ⏳ Discord (预留接口)
- ⏳ Slack (预留接口)
- ⏳ WhatsApp (规划中)

**群组聊天能力**
- 智能 @mention 检测机制
- 配对授权系统
- 群组成员权限控制
- 消息去重和冷却

**命令系统**
```bash
/start          # 初始化 bot
/help           # 显示帮助信息
/status         # 查看 bot 状态
/agent <name>   # 切换 Agent (default/coder/reviewer/terminal/research)
/run <command>  # 执行终端命令
/clear          # 清除对话历史
```

**智能 Agent 路由**
自动识别消息内容并路由到专用 Agent:
- **Default**: 通用助手
- **Coder**: 代码生成和审查
- **Reviewer**: 安全和质量分析
- **Terminal**: 终端命令执行
- **Research**: 研究和信息收集

**会话管理**
- 每个聊天/群组独立上下文
- 对话历史记录
- Agent 状态保持

#### 技术架构

```
┌─────────────────────────────────────────────┐
│              Panel Application               │
├─────────────────────────────────────────────┤
│  ┌───────────┐  ┌──────────┐  ┌──────────┐ │
│  │ Terminal  │  │   AI     │  │   Code   │ │
│  │  Engine   │  │  Agents  │  │  Review  │ │
│  └───────────┘  └──────────┘  └──────────┘ │
├─────────────────────────────────────────────┤
│         Bot Integration Layer               │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐  │
│  │Dispatcher│  │  Router  │  │ Handlers │  │
│  └──────────┘  └──────────┘  └──────────┘  │
├─────────────────────────────────────────────┤
│         Platform Adapters                   │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐  │
│  │Telegram  │  │ Discord  │  │  Slack   │  │
│  └──────────┘  └──────────┘  └──────────┘  │
└─────────────────────────────────────────────┘
```

#### 快速开始

**1. 创建 Telegram Bot**
- 打开 Telegram,搜索 `@BotFather`
- 发送 `/newbot` 创建 bot
- 复制 API token

**2. 配置环境变量**
```bash
export TELEGRAM_BOT_TOKEN="1234567890:ABCdefGHIjklMNOpqrsTUVwxyz"
export TELEGRAM_ALLOWED_GROUPS="-1001234567890"  # 可选
export TELEGRAM_ADMIN_USERS="123456789"          # 可选
```

**3. 启动 Bot**
```bash
./script/start-bot.sh
```

或使用 CLI:
```bash
cargo run --release --bin dev
```

#### 使用示例

**个人助理场景**
```
用户: "帮我写一个快速排序函数"
Bot: 🤖 [Coder Agent]
     def quicksort(arr):
         if len(arr) <= 1:
             return arr
         pivot = arr[len(arr) // 2]
         left = [x for x in arr if x < pivot]
         middle = [x for x in arr if x == pivot]
         right = [x for x in arr if x > pivot]
         return quicksort(left) + middle + quicksort(right)
```

**团队协作场景**
```
[开发群组]

开发者 A: "@panel 帮我 review 这个 PR #123"
Bot: 🤖 [Reviewer Agent] 正在分析 PR #123...
     发现 2 个安全问题:
     1. SQL 注入风险 (line 45)
     2. 未处理的异常 (line 78)

开发者 B: "@panel 修复这些问题"
Bot: 🤖 [Coder Agent] 已生成修复方案...
     [提交 PR #124]
```

---

## 📦 新增文件

### Bot 模块
```
app/src/bot/
├── mod.rs                    # 主模块定义
├── example.rs                # 使用示例
├── tests.rs                  # 单元测试
├── telegram/
│   ├── mod.rs               # Telegram bot 实现
│   ├── client.rs            # Telegram API 客户端
│   ├── handler.rs           # 消息处理器
│   └── commands.rs          # 命令系统
├── dispatcher/
│   └── mod.rs               # 消息分发器
└── agent_router/
    └── mod.rs               # Agent 路由器
```

### 配置文件
```
config/
└── bot-config.example.yaml  # Bot 配置示例
```

### 文档
```
docs/
├── bot-integration.md       # 技术集成文档
└── bot-demo.md              # 功能演示文档
```

### 脚本
```
script/
└── start-bot.sh             # Bot 启动脚本
```

---

## 🔧 修改文件

- `app/src/lib.rs` - 添加 bot 模块注册
- `app/src/terminal/view/link_detection.rs` - 修复闪退问题 (第 453-475 行)

---

## 🧪 测试状态

- ✅ 所有单元测试通过 (7/7)
- ✅ Bot 模块编译通过
- ✅ Release 版本构建成功
- ✅ 应用运行稳定,无崩溃

---

## 📚 参考资料

- [OpenClaw GitHub](https://github.com/openclaw/openclaw) - 开源 AI assistant 框架
- [OpenClaw Telegram Docs](https://docs.openclaw.ai/channels/telegram) - Telegram 集成文档
- [CrewAI](https://github.com/crewaiinc/crewai) - 多 Agent 协作框架
- [Grok Bot](https://x.ai/changelog/bot) - xAI 的群组 bot

---

## 🚀 未来规划

### Phase 2 (进行中)
- ⏳ Discord 集成
- ⏳ Slack 集成
- ⏳ 自定义命令插件系统
- ⏳ Webhook 模式支持

### Phase 3 (计划中)
- 📋 语音消息支持
- 📋 文件传输
- 📋 多语言支持
- 📋 Web 控制面板
- 📋 消息加密

---

## 💡 贡献指南

要添加新平台支持:
1. 在 `app/src/bot/` 下创建新平台模块
2. 实现平台客户端和消息处理器
3. 在 dispatcher 中注册新平台
4. 更新文档

详见 `docs/bot-integration.md`

---

**发布日期**: 2026-11-07
**版本**: 0.1.0
**构建号**: 20261107
