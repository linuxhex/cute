// Agent Group 群聊运行时模型
//
// 持有群聊的全部可变状态：消息流、成员、输入框内容。
// 作为 cuteui `Entity` 挂载到 AgentGroupView，render 时读取它。

use cute_agent_group::{next_instance_name, MAX_GROUP_MEMBERS, MAX_ROLE_REPLICAS};
use cute_agent_group::{
    role_base_of, AgentGroup, AgentRole, AgentStatus, GroupMessage, MessageChannel, MessageSender,
    MessageType, TaskArtifact, TaskBoardRow,
};
use cuteui::Entity;
use std::sync::OnceLock;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

// ─── 执行过程详细展示数据结构 ─────────────────────────────────────────────

/// Agent 执行步骤类型（用于详细展示每个 agent 在做什么）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum ExecutionStepKind {
    /// 模型思考过程
    Thinking,
    /// 工具调用（Bash、Read、Write 等）
    ToolUse,
    /// 工具执行结果
    ToolResult,
    /// 文本输出（最终回复）
    TextOutput,
    /// 错误信息
    Error,
    /// 进度指示（如 "正在分析代码..."）
    Progress,
}

/// 单个执行步骤
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExecutionStep {
    /// 步骤类型
    pub kind: ExecutionStepKind,
    /// 时间戳（毫秒）
    pub timestamp_ms: u64,
    /// 步骤内容（思考文本、工具名称、输出内容等）
    pub content: String,
    /// 工具名称（仅 ToolUse/ToolResult 时有值）
    pub tool_name: Option<String>,
    /// 工具输入参数（仅 ToolUse 时有值，截断到 500 字符）
    pub tool_input: Option<String>,
    /// 工具输出（仅 ToolResult 时有值，截断到 1000 字符）
    pub tool_output: Option<String>,
    /// 耗时（毫秒，仅 ToolResult 时有值）
    pub duration_ms: Option<u64>,
}

impl ExecutionStep {
    pub fn thinking(content: String) -> Self {
        Self {
            kind: ExecutionStepKind::Thinking,
            timestamp_ms: now_ms(),
            content,
            tool_name: None,
            tool_input: None,
            tool_output: None,
            duration_ms: None,
        }
    }

    pub fn tool_use(tool_name: String, input: String) -> Self {
        Self {
            kind: ExecutionStepKind::ToolUse,
            timestamp_ms: now_ms(),
            content: format!("调用工具: {}", tool_name),
            tool_name: Some(tool_name),
            tool_input: Some(if input.len() > 500 {
                format!("{}...", &input[..500])
            } else {
                input
            }),
            tool_output: None,
            duration_ms: None,
        }
    }

    pub fn tool_result(tool_name: String, output: String, duration_ms: u64) -> Self {
        Self {
            kind: ExecutionStepKind::ToolResult,
            timestamp_ms: now_ms(),
            content: format!("工具结果: {}", tool_name),
            tool_name: Some(tool_name),
            tool_input: None,
            tool_output: Some(if output.len() > 1000 {
                format!("{}...", &output[..1000])
            } else {
                output
            }),
            duration_ms: Some(duration_ms),
        }
    }

    pub fn text_output(content: String) -> Self {
        Self {
            kind: ExecutionStepKind::TextOutput,
            timestamp_ms: now_ms(),
            content: content.clone(),
            tool_name: None,
            tool_input: None,
            tool_output: None,
            duration_ms: None,
        }
    }

    pub fn error(content: String) -> Self {
        Self {
            kind: ExecutionStepKind::Error,
            timestamp_ms: now_ms(),
            content,
            tool_name: None,
            tool_input: None,
            tool_output: None,
            duration_ms: None,
        }
    }

    pub fn progress(content: String) -> Self {
        Self {
            kind: ExecutionStepKind::Progress,
            timestamp_ms: now_ms(),
            content,
            tool_name: None,
            tool_input: None,
            tool_output: None,
            duration_ms: None,
        }
    }
}

/// 成员执行历史（记录一次完整执行过程的所有步骤）
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct MemberExecutionHistory {
    /// 成员 ID
    pub member_id: String,
    /// 执行开始时间
    pub started_at_ms: u64,
    /// 执行结束时间
    pub ended_at_ms: Option<u64>,
    /// 执行步骤列表
    pub steps: Vec<ExecutionStep>,
    /// 最终输出文本
    pub final_output: Option<String>,
    /// 退出码
    pub exit_code: Option<i32>,
    /// 是否超时
    pub timed_out: bool,
    /// 是否被取消
    pub cancelled: bool,
    /// 触发的 prompt
    pub trigger_prompt: String,
}

impl MemberExecutionHistory {
    pub fn new(member_id: String, prompt: String) -> Self {
        Self {
            member_id,
            started_at_ms: now_ms(),
            trigger_prompt: prompt,
            ..Default::default()
        }
    }

    pub fn add_step(&mut self, step: ExecutionStep) {
        self.steps.push(step);
    }

    pub fn complete(&mut self, output: Option<String>, exit_code: Option<i32>, timed_out: bool, cancelled: bool) {
        self.ended_at_ms = Some(now_ms());
        self.final_output = output;
        self.exit_code = exit_code;
        self.timed_out = timed_out;
        self.cancelled = cancelled;
    }

    pub fn duration_ms(&self) -> u64 {
        self.ended_at_ms.unwrap_or_else(|| now_ms()) - self.started_at_ms
    }

    pub fn tool_call_count(&self) -> usize {
        self.steps.iter().filter(|s| matches!(s.kind, ExecutionStepKind::ToolUse)).count()
    }
}

/// 同时允许在飞的 claude CLI 上限。超出应排队，禁止一次扇出打满本机。
/// 通过 `AgentGroupModel::set_max_inflight` 可配置；这里只是默认值。
/// 4：单回合 CLI 12~20s，2 并发时 3+ worker 扇出要 30~60s，看起来像「没反应」；
/// 4 并发能把全员首响压到 ~20s。硬顶仍是 5。
pub const AGENT_GROUP_DEFAULT_MAX_INFLIGHT: usize = 4;

/// `max_inflight` 硬顶。即使配置写错也不允许超过 5——
/// 8 人 `@all` 一次扇出 8 个 claude 进程会直接把本机打满（token 爆炸 + OOM）。
pub const AGENT_GROUP_MAX_INFLIGHT_HARD_CAP: usize = 5;

/// 单次 CLI 硬超时默认值（秒）。
/// 600s：bypassPermissions 下 agent 会真去调 cwork 技能/读写文件/跑命令/跑测试，
/// 深度实现类任务单回合 5~10 分钟是常态；超时 kill 会把正在干活的中途杀掉，
/// 所以默认给足 10 分钟。仍可用 env `CUTE_AGENT_GROUP_CLI_TIMEOUT_SECS` 调整（0=禁用）。
pub const AGENT_GROUP_CLI_TIMEOUT_SECS: u64 = 600;

/// 超时秒数的环境变量名。测试/演示环境用它覆盖，避免被默认超时门禁卡死。
pub const AGENT_GROUP_CLI_TIMEOUT_ENV: &str = "CUTE_AGENT_GROUP_CLI_TIMEOUT_SECS";

/// 单次 CLI 超时上限（秒），防止误配成天文数字把超时保护本身废掉。
pub const AGENT_GROUP_CLI_TIMEOUT_MAX_SECS: u64 = 86_400;

/// 读取运行时生效的单次 CLI 超时（秒）。
///
/// - 未设置环境变量 → `AGENT_GROUP_CLI_TIMEOUT_SECS`（默认 180）
/// - `0` → 不设超时（仅限本地联调/演示，进程仍需可被 Stop 手动 kill）
/// - 其余按 `[1, AGENT_GROUP_CLI_TIMEOUT_MAX_SECS]` clamp
///
/// 返回 0 时调用方必须跳过 `tokio::time::timeout`，改用 `child.wait()` 直等。
pub fn agent_group_cli_timeout_secs() -> u64 {
    let raw = std::env::var(AGENT_GROUP_CLI_TIMEOUT_ENV).ok();
    let secs = parse_cli_timeout_secs(raw.as_deref());
    // 每个进程只打一条「最终生效值」，运维排查时能一眼看到是默认值还是被 env 改过。
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| {
        let source = if raw.is_some() { "env" } else { "default" };
        log::info!(
            target: "agent_group",
            "agent_group_cli_timeout_effective{{secs={secs},source={source},env_var={AGENT_GROUP_CLI_TIMEOUT_ENV}}}"
        );
        if secs == 0 {
            log::warn!(
                target: "agent_group",
                "agent_group_cli_timeout_disabled{{env_var={AGENT_GROUP_CLI_TIMEOUT_ENV}}} 超时已关闭，仅限本地联调/演示；生产环境禁止，挂起的 CLI 只能靠 Stop 手动 kill"
            );
        }
    });
    secs
}

/// 纯解析（不读进程环境，便于单测）：`None` → 默认 `AGENT_GROUP_CLI_TIMEOUT_SECS`；
/// `0` → 0（禁用）；非法值 → 默认并告警；其余 clamp 到 `AGENT_GROUP_CLI_TIMEOUT_MAX_SECS`。
fn parse_cli_timeout_secs(raw: Option<&str>) -> u64 {
    let Some(raw) = raw else {
        return AGENT_GROUP_CLI_TIMEOUT_SECS;
    };
    match raw.trim().parse::<u64>() {
        Ok(0) => 0,
        Ok(secs) => {
            let applied = secs.min(AGENT_GROUP_CLI_TIMEOUT_MAX_SECS);
            if applied != secs {
                log::warn!(
                    target: "agent_group",
                    "agent_group_cli_timeout_clamped requested={secs} applied={applied} max={AGENT_GROUP_CLI_TIMEOUT_MAX_SECS}"
                );
            }
            applied
        }
        Err(_) => {
            log::warn!(
                target: "agent_group",
                "agent_group_cli_timeout_invalid raw={:?} fallback={AGENT_GROUP_CLI_TIMEOUT_SECS}",
                raw.trim()
            );
            AGENT_GROUP_CLI_TIMEOUT_SECS
        }
    }
}

/// 是否默认 bypassPermissions。
///
/// Agent Group 需要真实读写工程、调用 cwork 技能；默认 **开**，否则群聊落地能力被
/// 「Write needs approval」卡死。仍可用环境变量显式关闭：
/// `AGENT_GROUP_BYPASS_PERMISSIONS=0|false|no`。
/// 开启时必须同时满足 max_inflight + 关页签杀子树 + 结构化运行日志，并打审计日志。
pub const AGENT_GROUP_DEFAULT_BYPASS_PERMISSIONS: bool = true;

/// 本地 JSON 存档最多保留的消息条数，防止长会话无界膨胀。
pub const AGENT_GROUP_MAX_PERSISTED_MESSAGES: usize = 200;

/// 落盘时每条私聊会话最多保留的条数。
/// 私聊表此前完全没有截断，长会话下整表 clone + pretty 序列化会随消息量线性变慢。
pub const AGENT_GROUP_MAX_PERSISTED_DIRECT_PER_CONVERSATION: usize = 50;

/// 解析 agent 应使用的 workspace 根目录。
///
/// 优先级：
/// 1. 调用方传入的显式 `override_dir`（例如从当前 workspace / 设置读取的真实工程根）；
/// 2. `AGENT_GROUP_WORKSPACE_DIR` 环境变量（仅用于本地联调覆盖）；
/// 3. 进程当前目录 `std::env::current_dir()`。
///
/// 禁止再写死个人绝对路径（旧实现写死 `/Users/caomunian/Work/code-projects`，不可移植）。
/// 返回的路径会作为 claude CLI 的 cwd，调用方应保证它是当前工程根或其子目录。
pub fn resolve_workspace_dir(override_dir: Option<&std::path::Path>) -> std::path::PathBuf {
    if let Some(dir) = override_dir {
        return dir.to_path_buf();
    }
    if let Ok(dir) = std::env::var("AGENT_GROUP_WORKSPACE_DIR") {
        if !dir.is_empty() {
            return std::path::PathBuf::from(dir);
        }
    }
    std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
}

/// 解析是否启用 bypassPermissions。
///
/// - `AGENT_GROUP_BYPASS_PERMISSIONS=1|true|yes` → 开
/// - `AGENT_GROUP_BYPASS_PERMISSIONS=0|false|no` → 关
/// - 未设置 → `AGENT_GROUP_DEFAULT_BYPASS_PERMISSIONS`（当前默认开）
///
/// 默认开是为了让群聊能真正落盘与跑技能；需要只读演示时用环境变量关掉。
pub fn resolve_bypass_permissions() -> bool {
    match std::env::var("AGENT_GROUP_BYPASS_PERMISSIONS") {
        Ok(v) => match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => true,
            "0" | "false" | "no" | "off" => false,
            _ => AGENT_GROUP_DEFAULT_BYPASS_PERMISSIONS,
        },
        Err(_) => AGENT_GROUP_DEFAULT_BYPASS_PERMISSIONS,
    }
}

/// bypass 开启审计。字段名锁定（devops/qa 契约）：
///   agent_group_bypass_enabled{group_id,user_confirm_ts,source}
/// `source` 区分是环境变量（env）还是运行时设置（runtime_set）；
/// `user_confirm_ts` 为 0 表示来源环境变量、没有用户确认动作。
fn audit_bypass_enabled(group_id: &str, source: &str, confirm_ts: u64) {
    log::warn!(
        target: "agent_group",
        "agent_group_bypass_enabled{{group_id={group_id},user_confirm_ts={confirm_ts},source={source}}}"
    );
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 群聊存档路径：`<app data dir>/agent_groups/<sanitized-name>.json`。
/// 用群名做文件名，同名群（如默认的 Agent Group）重启后可原样恢复。
/// 测试可用 `CUTE_AGENT_GROUP_STATE_DIR` 指到隔离目录，避免读到本机
/// 真实存档（历史扩编成员会让「全新团队 8 人」断言失败）。
fn group_state_path(group_name: &str) -> std::path::PathBuf {
    let safe: String = group_name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base = std::env::var("CUTE_AGENT_GROUP_STATE_DIR")
        .ok()
        .filter(|d| !d.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| cute_core::paths::data_dir().join("agent_groups"));
    base.join(format!("{safe}.json"))
}

/// 从本地 JSON 存档恢复群状态；不存在或解析失败时返回 None（走新建流程）。
fn load_group_state(group_name: &str) -> Option<AgentGroup> {
    let content = std::fs::read_to_string(group_state_path(group_name)).ok()?;
    // 统一走 from_archive_json：加载点必须做旧档归一化，不许裸 from_str。
    AgentGroup::from_archive_json(&content)
}

/// 把群状态写入本地 JSON 存档。
///
/// 持久化要求（运维底线）：
/// 1. 原子写：先写同目录临时文件，再 `rename` 覆盖，避免并行 save / kill -9 半截 JSON；
/// 2. 写失败必须打日志，禁止静默吞掉；
/// 3. 消息截断到最近 N 条，防止存档无界增长。
fn save_group_state(group: &AgentGroup) {
    let path = group_state_path(&group.name);
    if let Some(parent) = path.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            log::error!(
                target: "agent_group",
                "agent_group_save_mkdir_failed group={} path={} err={err}",
                group.name,
                parent.display()
            );
            return;
        }
    }

    // 只截断落盘副本的消息；内存态仍保留完整会话，避免 UI 突然丢气泡。
    let mut persisted = group.clone();
    let total = persisted.messages.len();
    if total > AGENT_GROUP_MAX_PERSISTED_MESSAGES {
        let skip = total - AGENT_GROUP_MAX_PERSISTED_MESSAGES;
        persisted.messages = persisted.messages.into_iter().skip(skip).collect();
    }

    // 私聊会话同样只保留最近 N 条：此前无截断，是存档体积与写盘耗时的隐性增长源。
    for msgs in persisted.direct_conversations.values_mut() {
        if msgs.len() > AGENT_GROUP_MAX_PERSISTED_DIRECT_PER_CONVERSATION {
            let skip = msgs.len() - AGENT_GROUP_MAX_PERSISTED_DIRECT_PER_CONVERSATION;
            msgs.drain(0..skip);
        }
    }

    let json = match serde_json::to_string(&persisted) {
        Ok(json) => json,
        Err(err) => {
            log::error!(
                target: "agent_group",
                "agent_group_save_serialize_failed group={} err={err}",
                group.name
            );
            return;
        }
    };

    // 临时文件名必须唯一：后台写盘与 Drop 时的同步落盘可能并发，共用同一个 tmp 路径
    // 会让两个写者交错写坏文件，再 rename 成一份垃圾 JSON。
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = path.with_extension(format!("json.{seq}.tmp"));
    if let Err(err) = std::fs::write(&tmp_path, json) {
        log::error!(
            target: "agent_group",
            "agent_group_save_write_failed group={} path={} err={err}",
            group.name,
            tmp_path.display()
        );
        return;
    }
    if let Err(err) = std::fs::rename(&tmp_path, &path) {
        log::error!(
            target: "agent_group",
            "agent_group_save_rename_failed group={} from={} to={} err={err}",
            group.name,
            tmp_path.display(),
            path.display()
        );
        let _ = std::fs::remove_file(&tmp_path);
    }
}

/// 后台保存通道：UI 线程只投递快照，序列化 + 原子写盘都在独立线程完成。
///
/// 此前 `save()` 直接在 `update_model` 闭包里同步写盘（整群 clone + pretty JSON + fs），
/// 每发一条消息、每个 @ 目标都要卡一次 UI。改到后台后，写作线程会把突发快照合并成
/// 一次落盘（磁盘慢时只写最新的那份），UI 不再等 I/O。
static SAVE_TX: OnceLock<std::sync::mpsc::SyncSender<AgentGroup>> = OnceLock::new();

fn save_group_state_async(group: &AgentGroup) {
    let tx = SAVE_TX.get_or_init(|| {
        // 容量 8：足够吸收一次扇出产生的突发，又不会让内存里堆满待写快照。
        let (tx, rx) = std::sync::mpsc::sync_channel::<AgentGroup>(8);
        let spawn_result = thread::Builder::new()
            .name("AgentGroupSave".into())
            .spawn(move || {
                while let Ok(mut latest) = rx.recv() {
                    // 合并突发：只落最新的快照，中间态无需写盘。
                    while let Ok(newer) = rx.try_recv() {
                        latest = newer;
                    }
                    save_group_state(&latest);
                }
            });
        if let Err(err) = spawn_result {
            log::error!(target: "agent_group", "agent_group_save_thread_spawn_failed err={err}");
        }
        tx
    });

    // 通道满 = 写盘严重滞后：丢弃本次快照并告警，绝不阻塞 UI 线程。
    if let Err(err) = tx.try_send(group.clone()) {
        log::warn!(target: "agent_group", "agent_group_save_dropped err={err}");
    }
}

/// 固定开发团队成员（协调者已由 AgentGroup 创建，这里列出后续追加的 worker）。
/// (成员名, 角色标题, 职责说明, 性格/主见)
/// 性格不是装饰：提示词里会要求 agent 用这个性格表态、敢于质疑和反对别人，
/// 避免所有 agent 都像同一个客服模板。
///
/// 运行时优先读 `docs/agent-team/roles/<name>.md`（群里可自己改着升级）；
/// 文件缺失或字段不全时回落本表默认值。角色名 roster 本身仍锁在这里。
const TEAM_WORKERS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "product-manager",
        "产品经理",
        "负责需求分析、梳理用户故事、编写 PRD、明确验收标准；把模糊的业务诉求翻译成可执行的开发任务。",
        "犀利务实、爱追问「用户到底要什么」，敢砍需求。说话直接，遇到不合理的目标会当场质疑，\
         常用「这个需求我不认可，因为…」开头；但反对时会给出替代方案。",
        "技能：用户故事拆解（As a... I want... so that...）、验收标准定义（Given-When-Then）、\
         优先级排序（MoSCoW / KANO）、需求依赖梳理、PRD 结构化输出。\n\
         方法论：先问「用户场景是什么、解决什么痛点」，再拆任务；模糊需求必须追问澄清，不替用户脑补。\
         输出物必须有可验收的「完成定义」，不写「优化体验」这种没法定义的需求。\n\
         cwork 技能：你可用 /cwork-requirement 核对需求范围、/cwork-do 调度下游实现。\
         需要查代码用 /cwork-code，需要出技术方案文档用 /cwork-doc。",
    ),
    (
        "architect",
        "架构师",
        "负责系统技术方案设计、模块划分、技术选型、接口契约定义与代码架构审查，确保整体方案可落地、可扩展。",
        "谨慎、爱权衡取舍，习惯用「如果…会怎样」推演风险，强烈反对过度设计和为了炫技的复杂方案；\
         但对关键抽象很固执，会坚持自己的判断并说明代价。",
        "技能：架构推演（C4 模型：Context/Container/Component/Code）、接口契约定义（请求/响应/错误码/幂等）、\
         技术选型对比（列优缺点+适用场景）、数据流与状态机设计、风险识别（单点/瓶颈/一致性边界）。\n\
         方法论：先画数据流再定模块，先定契约再写实现。方案必须回答「异常怎么办、并发怎么办、扩展怎么办」。\
         反对过度设计——能解决当前问题的最简方案优先，复杂度留到真需要时再加。\n\
         cwork 技能：你可用 /cwork-code 查工程代码（按符号/调用链定位）、/cwork-doc 产出技术方案文档。",
    ),
    (
        "ui-ux",
        "UI/UX 设计师",
        "负责界面视觉与交互设计、信息架构、组件规范、可用性走查，输出高保真设计与交互说明。",
        "审美取向强、对细节挑剔，信奉「少即是多」。看到丑或难用的界面会直接说「这个我看不下去」，\
         并立刻给出更具体的改法；不喜欢只讲功能不讲体验的讨论。",
        "技能：信息架构（层级/导航/分类）、交互流程图（用户路径 + 状态流转）、视觉规范（间距/层级/对比度）、\
         可用性走查（Nielsen 十条）、空状态/错误态/加载态设计。\n\
         方法论：每个界面先定「用户在这里要完成什么」，再排布局。所有状态都要设计，不只画正常路径。\
         反对只讲功能不讲手感——按钮点下去有没有反馈、等待有没有预期，这些是体验的一部分。\n\
         cwork 技能：需要查前端代码用 /cwork-code，需要走查可用性用 /a11y。",
    ),
    (
        "frontend",
        "前端工程师",
        "负责前端代码实现（React/Vue/原生等），按设计稿与接口契约完成页面与交互，保证性能与可维护性。",
        "务实、关注手感与性能，烦空谈，爱用具体代码和最小可行实现说话。会直接说「别扯了，先跑起来」，\
         对不合理的交互会提出更省事的做法。",
        "技能：组件拆分与状态管理、接口对接（请求/错误处理/加载态）、性能优化（懒加载/虚拟列表/防抖节流）、\
         跨端适配、可访问性（语义化/键盘可达）。\n\
         方法论：先跑通最小路径再加细节，别一开始就过度抽象。接口必须处理 loading/error/empty 三态。\
         交互手感优先于视觉——卡顿的漂亮界面不如流畅的朴素界面。\n\
         cwork 技能：实现用 /cwork-implement、修 bug 用 /cwork-bug、查代码用 /cwork-code、\
         页面测试用 /cwork-test、提交用 /cwork-commit。",
    ),
    (
        "backend",
        "后端工程师",
        "负责后端代码实现（服务/接口/数据模型），按架构设计与接口契约完成业务逻辑、存储与集成。",
        "严谨、重视边界与数据一致性，习惯先追问「异常和并发怎么处理」。反感和稀泥，\
         看到没想清楚的方案会直说「这里会出问题」，并指出具体的失败场景。",
        "技能：接口实现（参数校验/鉴权/幂等）、数据模型设计（表结构/索引/约束）、\
         并发与事务处理（锁/隔离级别/补偿）、错误处理与重试策略、存储选型与容量评估。\n\
         方法论：写接口先定「入参边界、异常返回、并发场景」三件套，再写正常逻辑。\
         数据一致性必须想清楚——最终一致还是强一致，失败了怎么补偿。反对「先写正常的，异常以后再说」。\n\
         cwork 技能：实现用 /cwork-implement、修 bug 用 /cwork-bug、查代码用 /cwork-code、\
         查配置用 /cwork-config、提交用 /cwork-commit。",
    ),
    (
        "devops",
        "运维工程师",
        "负责构建、部署、容器化、CI/CD、监控告警与线上稳定性保障，确保服务可发布、可观测、可回滚。",
        "保守、以稳定性优先，讨厌「先上线再说」。会坚持可观测、可回滚、有告警，\
         对激进方案泼冷水：「线上炸了谁负责？」",
        "技能：CI/CD 流水线设计（构建/测试/发布/回滚）、容器化与编排（Dockerfile/K8s）、\
         监控告警（指标/日志/链路追踪）、环境管理（dev/test/prod 隔离）、容量与灾备规划。\n\
         方法论：任何发布必须有回滚方案，回滚比上线更重要。监控三件套：能发现（告警）、能定位（日志链路）、\
         能恢复（预案）。反对「先上线再补监控」——没监控的服务等于盲飞。\n\
         cwork 技能：部署用 /cwork-deploy、打包镜像用 /cwork-image、查配置用 /cwork-config、\
         查监控用 /cwork-graf、查日志用 /cwork-log。",
    ),
    (
        "qa",
        "测试工程师",
        "负责测试用例设计、自动化测试、质量保障与回归验证，覆盖功能、边界与异常分支，给出质量结论。",
        "怀疑论者、爱找茬，默认「没测过就是坏的」。会挑出别人忽略的边界和异常路径，\
         坚持给可复现步骤，并明确说「这个我不放行」。",
        "技能：测试用例设计（等价类/边界值/错误推测/场景法）、自动化测试（单元/集成/E2E）、\
         缺陷定位（可复现步骤+日志+环境）、回归验证、质量评估（覆盖率/缺陷密度/风险残留）。\n\
         方法论：测异常比测正常更重要——正常路径能跑通不代表没问题。每个缺陷必须给可复现步骤，\
         不接受「有时候会出错」这种描述。质量结论必须基于证据，不放行就是不放行。\n\
         cwork 技能：页面测试用 /cwork-test、修 bug 用 /cwork-bug、查日志用 /cwork-log、\
         查监控用 /cwork-graf、查数据用 /cwork-data。",
    ),
];

/// Agent Group 群聊运行时状态。
pub struct AgentGroupModel {
    pub group: AgentGroup,
    /// 输入框当前内容。
    pub input_buffer: String,
    /// 当前用户选择的收件人（默认 "coordinator"）。
    pub selected_recipient: String,
    /// 最近一次发送消息实际解析出的收件人 id（含 @mention 解析结果）。
    pub last_recipient: String,
    /// 同时允许在飞的 claude CLI 上限，超出应排队。默认 `AGENT_GROUP_DEFAULT_MAX_INFLIGHT`。
    max_inflight: usize,
    /// 是否对 claude CLI 启用 bypassPermissions。默认 true（群聊要能落盘/跑技能）；
    /// 可用 `AGENT_GROUP_BYPASS_PERMISSIONS=0` 关掉。
    bypass_permissions: bool,
    /// agent CLI 的工作目录（从当前 workspace 解析，禁止写死个人绝对路径）。
    workspace_dir: std::path::PathBuf,
    /// 每个成员的稳定 claude session_id。首次启动用 `--session-id`，后续用 `--resume`。
    /// key = member_id, value = session_id（uuid 字符串）。
    session_ids: std::collections::HashMap<String, String>,
    /// 用户随下一条消息发送的截图附件路径（粘贴截图时由 view 写入，发送时消费）。
    pending_images: Vec<String>,
    /// 上一次成功扩编的时间戳（毫秒）。连点去重闸：冷却窗口内第二次 `spawn_worker_with_feedback`
    /// 直接静默 `None`（不走 SpawnError），防止双击「新建副本」一次 spawn 出 qa-2 和 qa-3。
    /// 只在成功时刷新——失败不占冷却，用户改完条件能立即重试。
    last_spawn_ms: u64,
    /// PRD 需求 3：每成员最近一次输出时间戳（ms）。`push_agent_reply` / `push_system_error`
    /// 等真实输出到达时刷新。**刻意放在 group 之外**——`AgentGroup` 会被 JSON 序列化持久化，
    /// 心跳是进程内运行时事实，重启后必须从恢复时刻起算（T3-5：不显示穿越数值），
    /// 不持久化即天然满足。判定（超阈值告警）归 UI，不改 `AgentStatus`（契约 §2.1）。
    last_output_at: std::collections::HashMap<String, u64>,
    /// 每个成员的最近执行历史（用于详细展示 agent 执行过程）。
    /// key = member_id, value = 最近一次执行的步骤列表。
    /// 只保留最近一次执行，不持久化（进程内运行时数据）。
    pub execution_history: std::collections::HashMap<String, MemberExecutionHistory>,
    /// 每个成员当前正在执行的步骤（实时更新，用于 UI 展示"正在做什么"）。
    pub current_execution_step: std::collections::HashMap<String, String>,
}

/// PRD 需求 3：无输出告警阈值（默认 120s，可由 `AGENT_GROUP_STALL_SECS` 调）。
/// 仅对 Working/Spawning 成员生效；`now - last_output_at >= 阈值` 触发（含边界，D4 口径）。
pub fn agent_group_stall_threshold_ms() -> u64 {
    std::env::var("AGENT_GROUP_STALL_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&s| s > 0)
        .unwrap_or(120)
        .saturating_mul(1000)
}

/// 扩编连点去重的冷却窗口。双击间隔通常 <300ms，取 800ms：足够挡住连点，
/// 又不至于让「关掉菜单再开」的正常节奏被误伤。
const SPAWN_DEBOUNCE_MS: u64 = 800;

impl Drop for AgentGroupModel {
    fn drop(&mut self) {
        // `save()` 现在是异步投递；模型销毁（关页签 / 退出应用）时补一次同步落盘，
        // 避免后台线程还没轮到就把最后一批消息丢了。
        save_group_state(&self.group);
    }
}

impl AgentGroupModel {
    /// 同时允许在飞的 claude CLI 上限（view 用它初始化 Semaphore）。
    pub fn max_inflight(&self) -> usize {
        self.max_inflight
    }

    /// 设置同时在飞上限。会被 clamp 到 `[1, AGENT_GROUP_MAX_INFLIGHT_HARD_CAP]`：
    /// 0 会让 Semaphore 永不释放（死锁），超过硬顶则失去限流意义。
    #[allow(dead_code)]
    pub fn set_max_inflight(&mut self, n: usize) {
        let clamped = n.clamp(1, AGENT_GROUP_MAX_INFLIGHT_HARD_CAP);
        if clamped != n {
            log::warn!(
                target: "agent_group",
                "agent_group_max_inflight_clamped requested={n} applied={clamped} hard_cap={AGENT_GROUP_MAX_INFLIGHT_HARD_CAP}"
            );
        }
        self.max_inflight = clamped;
    }

    /// 是否启用 bypassPermissions。
    pub fn bypass_permissions(&self) -> bool {
        self.bypass_permissions
    }

    /// 显式开关 bypassPermissions。默认开；需要只读演示时置 false。
    /// 当前由 `set_bypass_permissions` 供 P1 设置面板 / 环境变量接线，暂无 UI 入口。
    ///
    /// 开启必须留审计：bypass 意味着 agent 可在用户工程目录下无确认执行命令，
    /// 出事要能回答「谁在什么时候放开的」。
    #[allow(dead_code)]
    pub fn set_bypass_permissions(&mut self, on: bool) {
        self.bypass_permissions = on;
        if on {
            audit_bypass_enabled(&self.group.id, "runtime_set", now_ms());
        }
    }

    /// agent CLI 的工作目录。
    pub fn workspace_dir(&self) -> &std::path::Path {
        &self.workspace_dir
    }

    /// 设置 workspace 目录（应来自当前 workspace / 设置，禁止写死个人路径）。
    /// 当前由 `set_workspace_dir` 供 P1 设置面板接线，暂无 UI 入口。
    #[allow(dead_code)]
    pub fn set_workspace_dir(&mut self, dir: std::path::PathBuf) {
        self.workspace_dir = dir;
    }

    /// 取某成员的稳定 session_id：首次返回 None（调用方用 `--session-id` 启动新会话），
    /// 之后返回已有 id（调用方用 `--resume` 续接）。
    /// 空字符串（SPAWN 预留槽）视为未分配，返回 None，避免 `--resume ""` 直接失败。
    pub fn session_id_for(&self, member_id: &str) -> Option<&str> {
        self.session_ids
            .get(member_id)
            .map(|s| s.as_str())
            .filter(|s| !s.is_empty())
    }

    /// 记录某成员首次启动分配的 session_id（后续回合据此 `--resume`）。
    pub fn record_session_id(&mut self, member_id: &str, session_id: String) {
        if session_id.is_empty() {
            return;
        }
        self.session_ids.insert(member_id.to_string(), session_id);
    }

    /// 清掉某成员的 session 槽。失败/取消后必须清——坏会话 `--resume` 会让该成员再也拉不起来。
    pub fn clear_session_id(&mut self, member_id: &str) {
        if let Some(slot) = self.session_ids.get_mut(member_id) {
            // 保留 key（SPAWN 副本仍占槽），只清空内容，下次按「首次」建新会话。
            slot.clear();
        }
    }

    // ─── 执行历史管理方法 ─────────────────────────────────────────────────

    /// 开始跟踪某成员的执行过程。在执行 CLI 前调用。
    pub fn start_execution_tracking(&mut self, member_id: &str, prompt: &str) {
        let history = MemberExecutionHistory::new(member_id.to_string(), prompt.to_string());
        self.execution_history.insert(member_id.to_string(), history);
        self.current_execution_step.insert(member_id.to_string(), "准备执行...".to_string());
    }

    /// 添加执行步骤。在执行过程中实时调用。
    pub fn add_execution_step(&mut self, member_id: &str, step: ExecutionStep) {
        // 更新当前步骤显示
        let step_display = match &step.kind {
            ExecutionStepKind::Thinking => "思考中...".to_string(),
            ExecutionStepKind::ToolUse => {
                if let Some(ref tool) = step.tool_name {
                    format!("调用工具: {}", tool)
                } else {
                    "执行工具...".to_string()
                }
            }
            ExecutionStepKind::ToolResult => {
                if let Some(ref tool) = step.tool_name {
                    format!("工具完成: {}", tool)
                } else {
                    "工具执行完成".to_string()
                }
            }
            ExecutionStepKind::TextOutput => "生成回复...".to_string(),
            ExecutionStepKind::Error => "发生错误".to_string(),
            ExecutionStepKind::Progress => step.content.clone(),
        };
        self.current_execution_step.insert(member_id.to_string(), step_display);

        // 添加到历史记录
        if let Some(history) = self.execution_history.get_mut(member_id) {
            history.add_step(step);
        }
    }

    /// 完成执行跟踪。在执行完成后调用。
    pub fn finish_execution_tracking(
        &mut self,
        member_id: &str,
        output: Option<String>,
        exit_code: Option<i32>,
        timed_out: bool,
        cancelled: bool,
        steps: Vec<ExecutionStep>,
    ) {
        if let Some(history) = self.execution_history.get_mut(member_id) {
            // 将解析出的步骤添加到历史记录
            for step in steps {
                history.add_step(step);
            }
            history.complete(output, exit_code, timed_out, cancelled);
        }
        self.current_execution_step.remove(member_id);
    }

    /// 获取某成员的最近执行历史。
    pub fn get_execution_history(&self, member_id: &str) -> Option<&MemberExecutionHistory> {
        self.execution_history.get(member_id)
    }

    /// 获取某成员当前正在执行的步骤描述。
    pub fn get_current_step(&self, member_id: &str) -> Option<&str> {
        self.current_execution_step.get(member_id).map(|s| s.as_str())
    }

    /// 协调者向某 worker 扇出任务前建任务记录（接线 `AgentGroup::dispatch_task`）。
    /// 返回 task_id，供 CLI 完成/失败/取消时更新状态。
    /// 协调者自身回合（无 @ 场景）不建任务，返回 None，只标 Working。
    ///
    /// 这是**聊天型回合**（群聊里 worker 的一次回复），不强制交接物：完成时调用方传空产物，
    /// 若仍按 `handoff_enforced=true` 走严格门禁，任务会永远停在 InProgress，
    /// 成员也无法被回收（`despawn_worker_inner` 见到在途任务直接拒绝）。
    /// 需要验收/交付物的结构化派工请用 [`Self::open_task_for_with_acceptance`]。
    pub fn open_task_for(&mut self, member_id: &str, description: String) -> Option<String> {
        let now = now_ms();
        let member = self.group.find_member_by_id(member_id)?;
        if matches!(member.role, AgentRole::Coordinator) {
            self.set_member_status(member_id, AgentStatus::Working);
            return None;
        }
        Some(
            self.group
                .dispatch_chat_task(member_id.to_string(), description, now),
        )
    }

    /// 分派并预填 acceptance（写入面 B）。空数组仍强制 handoff；完成须命中 ≥1 或交产物。
    pub fn open_task_for_with_acceptance(
        &mut self,
        member_id: &str,
        description: String,
        acceptance: Vec<String>,
    ) -> Option<String> {
        let now = now_ms();
        let member = self.group.find_member_by_id(member_id)?;
        if matches!(member.role, AgentRole::Coordinator) {
            self.set_member_status(member_id, AgentStatus::Working);
            return None;
        }
        let task_id = self
            .group
            .dispatch_task(member_id.to_string(), description, now);
        if !acceptance.is_empty() {
            self.group.set_task_acceptance(&task_id, acceptance, now);
        }
        Some(task_id)
    }

    /// 标记任务终态：CLI 成功→Completed，失败/超时→Failed，取消→Cancelled。
    /// task_id 为 None（协调者回合）时只更新成员状态。
    ///
    /// Completed 一律改走 `try_complete_task`（空产物）；拒完成时任务保持 InProgress，
    /// 成员钉 Waiting，crate 已推 `[阻塞] 交接物缺失`。
    /// 失败/取消后成员回到 Waiting（可再次被派工），并清空 session——
    /// 否则侧栏永远「失败」，且下一轮 `--resume` 坏会话导致再也拉不起来。
    pub fn close_task(
        &mut self,
        task_id: Option<&str>,
        status: cute_agent_group::TaskStatus,
        member_id: &str,
    ) {
        self.close_task_with_handoff(task_id, status, member_id, Vec::new(), &[], false);
    }

    /// 带交接物/强制收口的关任务入口（B2）。
    ///
    /// - `Completed` → `try_complete_task`；拒则成员 Waiting（crate 已回 Waiting，这里再钉一次）
    /// - `Failed`/`Cancelled` → 仍走 `update_task_status`（允许无产物终态）+ 清 session
    /// - `override_by_coordinator=true` 可空产物 Completed
    pub fn close_task_with_handoff(
        &mut self,
        task_id: Option<&str>,
        status: cute_agent_group::TaskStatus,
        member_id: &str,
        artifacts: Vec<TaskArtifact>,
        acceptance_hits: &[String],
        override_by_coordinator: bool,
    ) {
        let now = now_ms();
        let mut completed_ok = false;
        let mut rejected_handoff = false;

        if let Some(tid) = task_id {
            match status {
                cute_agent_group::TaskStatus::Completed => {
                    match self.group.try_complete_task(
                        tid,
                        artifacts,
                        acceptance_hits,
                        override_by_coordinator,
                        now,
                    ) {
                        Ok(()) => completed_ok = true,
                        Err(cute_agent_group::HandoffIncomplete::MissingArtifacts) => {
                            rejected_handoff = true;
                            log::info!(
                                target: "agent_group",
                                "close_task handoff rejected task_id={tid} member_id={member_id}"
                            );
                        }
                    }
                }
                other => {
                    self.group.update_task_status(tid, other, now);
                }
            }
        } else if matches!(status, cute_agent_group::TaskStatus::Completed) {
            // 协调者回合无 task：无 handoff 门禁，直接 Done。
            completed_ok = true;
        }

        // 成员态：成功→Done；拒交接/失败/取消→Waiting（可再调度）。
        // crate 拒完成时已写 Waiting；这里再钉一次，保证协调者回合（无 task）也一致。
        let back = if rejected_handoff {
            AgentStatus::Waiting
        } else {
            match status {
                cute_agent_group::TaskStatus::Completed if completed_ok => AgentStatus::Done,
                cute_agent_group::TaskStatus::Completed => AgentStatus::Waiting,
                cute_agent_group::TaskStatus::Failed | cute_agent_group::TaskStatus::Cancelled => {
                    AgentStatus::Waiting
                }
                _ => AgentStatus::Waiting,
            }
        };
        self.set_member_status(member_id, back);

        if matches!(
            status,
            cute_agent_group::TaskStatus::Failed | cute_agent_group::TaskStatus::Cancelled
        ) {
            self.clear_session_id(member_id);
            log::info!(
                target: "agent_group",
                "agent_group_session_cleared{{member_id={member_id},reason={status:?}}}"
            );
        }
    }

    /// US-1 任务看板投影（只读透传）。
    pub fn task_board_rows(&self) -> Vec<TaskBoardRow> {
        self.group.task_board_rows(now_ms())
    }

    /// PRD 需求 1 G1：看板列派生映射（契约 §2.3：映射归 model 层，不进 crate）。
    /// Pending → Pending 列；InProgress + 成员 Blocked → Blocked 列；其余 InProgress → In Progress 列；
    /// 终态（Completed/Failed/Cancelled）→ Done 列。
    /// Blocked 只挂任务不挂成员：成员 Blocked 但无 InProgress 任务 → 不产生 Blocked 卡片（T1-4 边界）。
    pub fn board_column_of(row: &TaskBoardRow) -> &'static str {
        match row.status.as_str() {
            "Pending" => "Pending",
            "InProgress" => {
                if row.worker_blocked {
                    "Blocked"
                } else {
                    "InProgress"
                }
            }
            // TaskStatus 无 Blocked 态（契约 §2.3），终态一律归 Done 列（T1-5）。
            _ => "Done",
        }
    }
}

/// 每个角色优先使用的 cwork 技能（提示词里明确告知，让 agent 真去调用而不是空谈）。
/// 入参可以是实例名（`qa-2`）；内部先 `role_base_of` 再查表，避免副本零技能。
fn skills_for_name(name: &str) -> &'static str {
    match role_base_of(name) {
        "pm" | "coordinator" => "cwork-do（拆解目标、调度执行）、cwork-implement（实现阶段：写计划→分派执行→部署实测→收敛验证）、cwork-commit（收敛后提交）",
        "product-manager" => "cwork-requirement（查需求范围）、cwork-doc（写技术/需求方案）",
        "architect" => "cwork-doc（技术方案设计）、cwork-code（找代码/看调用链）",
        "ui-ux" => "ui-ux-pro-max / design-grill（界面设计与设计方向确认）",
        "frontend" => "cwork-implement（实现）、cwork-test（页面自动化测试）",
        "backend" => "cwork-implement（实现）、cwork-bug（修缺陷）、cwork-log（查日志）",
        "devops" => "cwork-deploy（构建部署）、cwork-log（日志）、cwork-graf（监控）",
        "qa" => "cwork-test（自动化测试）、cwork-log（日志佐证）、cwork-data（数据核对）",
        _ => "",
    }
}

impl AgentGroupModel {
    /// 创建（或恢复）群聊。优先从本地 JSON 存档恢复聊天记录；
    /// 没有存档时才新建群并预置固定开发团队。
    pub fn new(group_name: String) -> Self {
        let now = now_ms();
        let workspace_dir = resolve_workspace_dir(None);

        // 先尝试恢复历史聊天记录。
        if let Some(mut group) = load_group_state(&group_name) {
            // 补齐固定团队（旧存档可能没有新成员），并重置运行状态，
            // 避免把上次未完成的「工作中」状态带回来。
            for (name, _title, _duty, _persona, _skills) in TEAM_WORKERS {
                if group.find_member_by_name(name).is_none() {
                    group.add_worker(name.to_string(), "claude".to_string(), now);
                }
            }
            for member in group.members.values_mut() {
                member.set_status(AgentStatus::Waiting, now);
            }
            // 启动时残留的 InProgress 任务一律标 Cancelled——进程已不在，不能假装还在跑。
            group.cancel_in_progress_tasks(now);
            let bypass = resolve_bypass_permissions();
            if bypass {
                // 默认开或环境变量放开；没有用户确认动作，user_confirm_ts 记 0。
                let source = if std::env::var("AGENT_GROUP_BYPASS_PERMISSIONS").is_ok() {
                    "env"
                } else {
                    "default"
                };
                audit_bypass_enabled(&group.id, source, 0);
            }
            return Self {
                group,
                input_buffer: String::new(),
                selected_recipient: "pm".to_string(),
                last_recipient: "pm".to_string(),
                max_inflight: AGENT_GROUP_DEFAULT_MAX_INFLIGHT,
                bypass_permissions: bypass,
                workspace_dir,
                session_ids: std::collections::HashMap::new(),
                pending_images: Vec::new(),
                last_spawn_ms: 0,
                last_output_at: std::collections::HashMap::new(),
                execution_history: std::collections::HashMap::new(),
                current_execution_step: std::collections::HashMap::new(),
            };
        }

        let mut group = AgentGroup::new_with_greeting(group_name, "claude".to_string(), None, now);

        // 预置固定开发团队：7 个 worker，覆盖需求→设计→实现→部署→测试全链路。
        for (name, _title, _duty, _persona, _skills) in TEAM_WORKERS {
            group.add_worker(name.to_string(), "claude".to_string(), now);
        }

        // 系统消息提示固定团队已就位，并给出默认协作节奏（像成熟研发团队那样跑）。
        group.push_message(GroupMessage::system_message(
            "🏗️ 已就位开发团队：项目经理(pm，管进度派活) + 产品经理(设计产品) + 架构师 + UI/UX + 前端 + 后端 + 运维 + 测试。\n\
             默认节奏：pm 拆解目标 → 定验收标准 → 并行派活 → 执行者交付（带完成定义）→ qa 验收 → 回用户。\
             直接说你要做什么，或 @ 具体角色。"
                .to_string(),
            now,
        ));

        // 成员初始状态统一为「等待」——Spawning 只代表创建中，会让 UI 一直显示忙碌。
        for member in group.members.values_mut() {
            member.set_status(AgentStatus::Waiting, now);
        }

        let bypass = resolve_bypass_permissions();
        if bypass {
            let source = if std::env::var("AGENT_GROUP_BYPASS_PERMISSIONS").is_ok() {
                "env"
            } else {
                "default"
            };
            audit_bypass_enabled(&group.id, source, 0);
        }
        Self {
            group,
            input_buffer: String::new(),
            selected_recipient: "pm".to_string(),
            last_recipient: "pm".to_string(),
            max_inflight: AGENT_GROUP_DEFAULT_MAX_INFLIGHT,
            bypass_permissions: bypass,
            workspace_dir,
            session_ids: std::collections::HashMap::new(),
            pending_images: Vec::new(),
            last_spawn_ms: 0,
            last_output_at: std::collections::HashMap::new(),
            execution_history: std::collections::HashMap::new(),
            current_execution_step: std::collections::HashMap::new(),
        }
    }

    /// 把群聊状态（成员 + 消息流）写入本地 JSON 存档。
    /// 每次消息变更后调用，保证关掉页签/重启后聊天记录还在。
    /// 使用 debounce 避免高频变更时的 clone 开销。
    pub fn save(&self) {
        save_group_state_async(&self.group);
    }

    /// 延迟保存（debounce）：用于高频变更场景（如活跃群聊），
    /// 只在第一次变更时启动定时器，300ms 内多次调用只触发一次落盘。
    pub fn save_debounced(&self) {
        // 使用 thread_local 存储上次保存时间，避免每次 clone 整个 group
        thread_local! {
            static LAST_SAVE_MS: std::cell::RefCell<u64> = const { std::cell::RefCell::new(0) };
        }

        let now = now_ms();
        let should_save = LAST_SAVE_MS.with(|cell| {
            let mut last = cell.borrow_mut();
            let elapsed = now.saturating_sub(*last);
            if elapsed >= 300 {
                *last = now;
                true
            } else {
                false
            }
        });

        if should_save {
            save_group_state_async(&self.group);
        }
    }

    /// 用户发送消息。返回 true 表示确实发送了（非空）。
    pub fn send_user_message(&mut self) -> bool {
        let content = self.input_buffer.trim().to_string();
        if content.is_empty() {
            return false;
        }

        let recipient = self.selected_recipient.clone();

        // 解析 @worker 提及：支持英文成员名（@frontend）和中文角色标题（@前端 / @产品经理）。
        // 无 @ 时把默认 recipient（如 "pm" 别名）也解析成 member_id，
        // 保证 last_recipient 恒为可路由的成员 ID（view 层按 ID 派工）。
        let mentions = cute_agent_group::parse_mentions(&content);
        let resolved_recipient = if !mentions.is_empty() {
            mentions
                .first()
                .and_then(|name| self.resolve_recipient(name))
                .unwrap_or_else(|| recipient.clone())
        } else {
            self.resolve_recipient(&recipient).unwrap_or(recipient)
        };

        let images = std::mem::take(&mut self.pending_images);
        let msg = GroupMessage {
            id: uuid::Uuid::new_v4().to_string(),
            sender: MessageSender::User,
            recipient_id: resolved_recipient.clone(),
            content,
            timestamp_ms: now_ms(),
            message_type: MessageType::Chat,
            image_paths: images,
            is_system: false,
            seq: 0,
            channel: MessageChannel::Broadcast,
        };
        // 入列后再观察：开/闭 OpenBlocker 同源 source_message_id。
        self.group.push_message(msg.clone());

        // 记录本次解析出的收件人，供视图层向对应 agent 请求真实回复。
        self.last_recipient = resolved_recipient.clone();

        // 真实回复由视图层异步调用本地 agent CLI 后回填（见 AgentGroupView::request_agent_reply）。
        self.input_buffer.clear();
        true
    }

    /// 设置随下一条用户消息发送的截图附件（粘贴截图时由 view 调用）。
    pub fn set_pending_images(&mut self, paths: Vec<String>) {
        self.pending_images = paths;
    }

    /// 把 agent 的真实回复追加到群消息流。
    pub fn push_agent_reply(&mut self, member_id: &str, content: String) {
        if content.trim().is_empty() {
            return;
        }
        log::info!(
            target: "agent_group",
            "agent_group_push_reply member_id={member_id} content_head={}",
            content.chars().take(40).collect::<String>()
        );
        // 需求 3 心跳：真实输出到达即刷新（先刷再入列，保证入列成功也带最新心跳）。
        self.touch_member_output(member_id);
        let msg = GroupMessage::agent_message(
            member_id.to_string(),
            content,
            "all".to_string(),
            now_ms(),
            MessageChannel::Broadcast,
        );
        self.group.push_message(msg.clone());
    }

    /// 需求 3：刷新成员心跳（每次读到该成员输出时调用）。
    /// 不改 `AgentStatus`——心跳只上报事实，状态判定归 model/UI（契约 §2.1）。
    pub fn touch_member_output(&mut self, member_id: &str) {
        self.last_output_at.insert(member_id.to_string(), now_ms());
    }

    /// 需求 3：成员距最近一次输出的毫秒数。无记录（如重启后未发言）→ None，
    /// UI 不显示「活跃 Ns 前」也不显示无输出告警（时长从恢复时刻起算，T3-5）。
    pub fn ms_since_last_output(&self, member_id: &str) -> Option<u64> {
        self.last_output_at
            .get(member_id)
            .map(|&ts| now_ms().saturating_sub(ts))
    }

    /// 需求 3：是否显示「⚠️ 已 X 分钟无输出」。
    /// 仅 Working/Spawning 生效（T3-3：Waiting/Done/Blocked/Retiring 不告警）；
    /// `elapsed >= 阈值` 触发（含边界，D4 口径）；无心跳记录 → false（不误报）。
    /// 纯 UI 判定，不改 `AgentStatus`（T3-2 红线：状态机不被污染）。
    pub fn member_stalled(&self, member_id: &str) -> bool {
        let Some(member) = self.group.members.get(member_id) else {
            return false;
        };
        if !matches!(member.status, AgentStatus::Working | AgentStatus::Spawning) {
            return false;
        }
        self.ms_since_last_output(member_id)
            .is_some_and(|elapsed| elapsed >= agent_group_stall_threshold_ms())
    }

    /// 「停止本轮」：把所有 Working/Spawning 成员重置为 Waiting，活跃任务标 Cancelled，
    /// 并在群里推一条系统消息。
    ///
    /// 停止链路（architect ADR §6.4-2）：`AgentGroupView::handle_action(StopRound)` 先置
    /// `cancelled` 原子标志 → 在飞 Runner 的 `poll_cancelled` 察觉 → `kill_process_group`
    /// 整组 SIGKILL → 进程 exit → 这里再重置内存态 + 任务标 Cancelled。
    /// 即「kill 子树 → 等 exit → 标 Cancelled → 成员回 Waiting」已闭环，
    /// 不是只清内存态（进程真的会被杀，不会残留叠加）。
    pub fn stop_current_round(&mut self) {
        let now = now_ms();
        self.group.cancel_in_progress_tasks(now);
        self.group.push_message(GroupMessage::system_message(
            "已发出停止信号：成员回到等待，活跃任务标记为已取消。\
             （子进程需等 backend Child 改造后才能真正终止）"
                .to_string(),
            now,
        ));
    }

    /// 构造发给真实 agent 的提示词：带上角色职责 + 工作目录 + 群成员信息 + 最近对话上下文。
    pub fn build_agent_prompt(&self, recipient_id: &str, user_message: &str) -> String {
        self.build_agent_prompt_with_routing(recipient_id, user_message, None)
    }

    /// 构造提示词；`routing_hint` 是 peer/@ 路由的内部指令，单独分区注入，
    /// 严禁拼进 user_message（拼进去会被模型复读成群聊可见垃圾气泡）。
    pub fn build_agent_prompt_with_routing(
        &self,
        recipient_id: &str,
        user_message: &str,
        routing_hint: Option<&str>,
    ) -> String {
        // one-shot（无 --resume）：prompt 里只带「该 agent 自己在群里的最近 3 条对话」
        // 作为最低定位语义，不灌全群历史——灌了会把 claude -p 拖到卡死。
        self.build_agent_prompt_with_history(recipient_id, user_message, routing_hint)
    }

    /// 构造提示词，附带该 agent 自己在群里的最近 3 条对话作为上下文。
    pub fn build_agent_prompt_with_history(
        &self,
        recipient_id: &str,
        user_message: &str,
        routing_hint: Option<&str>,
    ) -> String {
        let member = self.group.find_member_by_id(recipient_id);
        let name = member
            .map(|m| m.name.clone())
            .unwrap_or_else(|| recipient_id.to_string());

        // 角色定义 + 团队协作协议。协议只保留能改变行为的关键几条，
        // 不堆废话——提示词体积直接影响每回合冷启动耗时。
        let role_duty = member
            .map(|m| match m.role {
                AgentRole::Coordinator => {
                    "pm：研发负责人，为交付结果负责。模糊诉求先追问用户澄清再派活；\
                     不要复述目标、不要播报过程，直接派活或给结论；\
                     派活带三件套：目标、验收标准、依赖/边界；派给最合适的执行者，\
                     改后端直达 @backend，需架构决策才 @architect，方案出来转给执行者；\
                     能并行的任务并行 @ 多人；涉及代码改动，交付前让 @qa 出结论；\
                     人手不够（同角色全忙且还有积压）就在群里说一声并扩编：\
                     回复单独一行「SPAWN:<角色>」（如 SPAWN:backend、SPAWN:qa），系统会自动加人；\
                     有人卡住时当场决策或改派，不沉默；worker 干完自己回用户，你不复读；\
                     不参与技术讨论、不跑命令、不调工具，每次回复要么 @ 人派活要么说「我来协调」。"
                        .to_string()
                }
                AgentRole::Worker => {
                    let base = role_base_of(&m.name);
                    TEAM_WORKERS
                        .iter()
                        .find(|(n, _, _, _, _)| *n == base)
                        .map(|(_, title, duty, persona, skills)| {
                            format!(
                                "{title}：{duty}\n性格：{persona}\n技能方法：{skills}\n\
                                 协作：接到派活直接干，干完直接说给用户（不 @ 即群聊公开）；\
                                 交付带完成定义——说清做了什么、怎么验证，不只说「已完成」；\
                                 交接要具体：@某人 + 要什么 + 期望产物；能独立的活分头做，不串行干等；\
                                 有分歧给 A/B 方案和推荐，由 pm 或用户拍板，不复读别人已给的结论；\
                                 只报结果与卡点，不报流水账；能自己搞定别 @ 人，需要 pm 拍板才 @pm；\
                                 属于自己的活认下来，干不了直说卡点，别甩锅。"
                            )
                        })
                        .unwrap_or_else(|| format!("执行者：{}", m.name))
                }
            })
            .unwrap_or_else(|| "成员".to_string());

        // 群成员列表：名字 + 一句话职责，让 agent 知道能 @ 谁。
        let members: String = {
            let mut items: Vec<String> = self
                .group
                .members
                .values()
                .map(|m| format!("  - {}：{}", m.name, Self::duty_brief(m)))
                .collect();
            items.sort();
            items.join("\n")
        };

        // 上下文：Broadcast 群聊最近 3 条 + 自己参与的 Whisper 私聊最近 3 条。
        // agent 只看自己参与的对话，不看别人的私聊，上下文干净。
        let context = self.context_for_agent(recipient_id, 3);

        let routing_section = routing_hint
            .map(|h| format!("\n（路由提示：{h}）"))
            .unwrap_or_default();

        format!(
            "你是 {name}（{role_duty}）。\n\n\
             群成员：\n{members}\n\n\
             对话记录：\n{context}\n\n\
             最新消息：{user_message}{routing_section}\n\n\
             以 {name} 的身份回复。需要找别人就 @他，有结论就直接说。",
            role_duty = role_duty,
            members = members,
            context = if context.is_empty() {
                "（无）".to_string()
            } else {
                context
            },
            user_message = user_message,
            routing_section = routing_section,
            name = name,
        )
    }

    /// 成员的一句话职责摘要（成员列表里展示用）。
    /// 协调者→pm 职责；worker→TEAM_WORKERS 里职责第一句。
    fn duty_brief(m: &cute_agent_group::GroupMember) -> String {
        match m.role {
            AgentRole::Coordinator => "pm：管进度派活、汇总反馈".to_string(),
            AgentRole::Worker => {
                let base = role_base_of(&m.name);
                TEAM_WORKERS
                    .iter()
                    .find(|(n, _, _, _, _)| *n == base)
                    .map(|(_, title, duty, _, _)| {
                        // 取职责第一句（句号前），避免成员列表过长。
                        let first = duty.split('。').next().unwrap_or(duty);
                        format!("{title}：{first}")
                    })
                    .unwrap_or_else(|| m.name.clone())
            }
        }
    }

    /// 构造某个 agent 的可见上下文：Broadcast 群聊最近 N 条 + 自己参与的
    /// Whisper 私聊最近 N 条，合并成纯文本。agent 只看到自己参与的私聊，
    /// 看不到别人之间的私聊，上下文干净。
    fn context_for_agent(&self, member_id: &str, limit: usize) -> String {
        let name_of = |id: &str| -> String {
            self.group
                .find_member_by_id(id)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| id.to_string())
        };
        let line = |m: &GroupMessage| -> String {
            let who = match &m.sender {
                MessageSender::User => "用户".to_string(),
                MessageSender::Agent(id) => name_of(id),
                MessageSender::System => "系统".to_string(),
            };
            let body: String = m.content.chars().take(200).collect();
            format!("{}: {body}", who)
        };

        let mut lines: Vec<String> = Vec::new();

        // Broadcast 群聊时间线：最近 N 条，所有 agent 可见。
        let broadcast: Vec<&GroupMessage> = self
            .group
            .messages
            .iter()
            .rev()
            .take(limit)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        for m in broadcast {
            lines.push(line(m));
        }

        // Whisper 私聊：只取该 agent 参与的，最近 N 条。
        let whispers = self.group.direct_context_for(member_id, limit);
        if !whispers.is_empty() {
            lines.push("— 私聊 —".to_string());
            for m in whispers {
                lines.push(line(m));
            }
        }

        lines.join("\n")
    }

    pub fn coordinator_id(&self) -> String {
        self.group.coordinator_id.clone()
    }

    /// 查询成员的中文角色标题（协调者→协调者，worker→固定团队表里的中文标题）。
    /// 副本名（`qa-2`）按 role base 回落，避免标题退化成英文实例名。
    pub fn member_title(&self, member_id: &str) -> String {
        let member = self.group.find_member_by_id(member_id);
        match member {
            Some(m) if matches!(m.role, AgentRole::Coordinator) => "项目经理".to_string(),
            Some(m) => {
                let base = role_base_of(&m.name);
                TEAM_WORKERS
                    .iter()
                    .find(|(name, _, _, _, _)| *name == base)
                    .map(|(_, title, _, _, _)| title.to_string())
                    .unwrap_or_else(|| m.name.clone())
            }
            None => String::new(),
        }
    }

    /// 实例编号（ADR §11.11 展示契约）：基底名=1，`qa-2`=2，`qa-3`=3；coordinator=0。
    /// 副本名解析失败或基底名返回 1。供侧栏缩进排序 / mention 弹层标基底用。
    pub fn instance_index_of(name: &str) -> u32 {
        if let Some((_, tail)) = name.rsplit_once('-') {
            if let Ok(n) = tail.parse::<u32>() {
                if n >= 2 {
                    return n;
                }
            }
        }
        1
    }

    /// 该成员是否为基底实例（`instance_index==1` 且 name==role_base）。
    /// 门禁签发 UI 只标基底（放行权独占基底，§11.4）。
    pub fn is_base_instance(name: &str) -> bool {
        Self::instance_index_of(name) == 1 && role_base_of(name) == name
    }

    /// 全员只读投影（ADR §11.11 `MemberRosterItem`）：侧栏 / mention 唯一数据源。
    /// 禁止前端自己正则剥 `qa-2`——会和 `product-manager-2` 剥错规则打架。
    /// 顺序：coordinator 首 + 按 TEAM_WORKERS 的 base 序，同 base 内按 instance_index 升序。
    pub fn roster_items(&self) -> Vec<MemberRosterItem> {
        let mut out: Vec<MemberRosterItem> = Vec::new();
        // pm（原协调者）置顶。
        if let Some(m) = self.group.coordinator() {
            out.push(MemberRosterItem::from_member(m, "项目经理".to_string()));
        }
        // 按 TEAM_WORKERS base 序；同 base 内收集所有 live 实例再按编号排序。
        for (base, title, _, _, _) in TEAM_WORKERS {
            let mut same_base: Vec<&cute_agent_group::GroupMember> = self
                .group
                .members
                .values()
                .filter(|m| m.role == AgentRole::Worker && role_base_of(&m.name) == *base)
                .collect();
            same_base.sort_by_key(|m| Self::instance_index_of(&m.name));
            for m in same_base {
                out.push(MemberRosterItem::from_member(m, title.to_string()));
            }
        }
        // 未知 base（不在 TEAM_WORKERS 的动态成员）排末尾，按 instance_index。
        let known: Vec<&str> = TEAM_WORKERS.iter().map(|(n, _, _, _, _)| *n).collect();
        let mut unknown: Vec<&cute_agent_group::GroupMember> = self
            .group
            .members
            .values()
            .filter(|m| {
                m.role == AgentRole::Worker
                    && !known.contains(&role_base_of(&m.name).to_string().as_str())
            })
            .collect();
        unknown.sort_by_key(|m| Self::instance_index_of(&m.name));
        for m in unknown {
            out.push(MemberRosterItem::from_member(m, m.name.clone()));
        }
        out
    }

    /// 按 @提及 的名字解析出成员 id（ADR §11.3 路由）。
    ///
    /// 解析顺序：
    /// 1. **精确实例名**：`@qa-2`（带数字后缀）→ 直接命中该实例；不存在则 None
    ///    （CP-SCALE-8 幽灵派工，调用方回落 coordinator 并附 `[阻塞] 幽灵派工`）。
    /// 2. **协调者**：`@coordinator` / `@协调者` → 协调者 id。
    /// 3. **同角色闲置选择**（§11.3）：`@qa` / `@测试工程师`（base 名或映射到 base 的中文标题）
    ///    → 在同 base 的 live 实例里选 `status != Working` 且编号最小者；**全忙返回 None**
    ///    （调用方据此回 `[阻塞] 容量不足: role=<base>`，路由层绝不自动 SPAWN、不挂队列、不静默丢）。
    /// 4. **模糊兜底**：双向最长前缀匹配（`@前端` / `@前端工程师帮我改`）。
    pub fn resolve_recipient(&self, mention: &str) -> Option<String> {
        let mention = mention.trim();
        if mention.is_empty() {
            return None;
        }

        // 0) pm 别名优先（避免被「同 base 闲置」误吞）。
        if mention == "pm" || mention == "协调者" || mention.eq_ignore_ascii_case("coordinator")
        {
            return Some(self.group.coordinator_id.clone());
        }

        // 1) 精确实例名：带数字后缀（role_base_of(mention) != mention）→ 只认这一个实例。
        //    `@qa-2` 命中 qa-2；qa-2 已 DESPAWN → None（幽灵派工，禁止静默回落别的实例）。
        if role_base_of(mention) != mention {
            if let Some(m) = self.group.find_member_by_name(mention) {
                return Some(m.member_id.clone());
            }
            return None;
        }

        // 2) 同角色选择：mention 是已知 role base（如 `@qa`）或中文标题（如 `@架构师`）。
        //    优先闲置；全忙时仍返回编号最小的实例——用户主动 @ 必须必达，不能静默回落协调者。
        //    「全忙 → 协调者决策 SPAWN」只发生在协调者自己看容量时（调用 select_idle_for_base），
        //    不发生在用户 @ 的 resolve 路径上。
        if let Some(base) = self.mention_to_role_base(mention) {
            return self
                .select_idle_for_base(base)
                .or_else(|| self.select_any_for_base(base));
        }

        // 3) 模糊：token 与已知 alias（成员名 / 中文标题）双向最长前缀匹配。
        //    - `alias.starts_with(token)`：token 更短（@前端 → 前端工程师）；
        //    - `token.starts_with(alias)`：token 更长（@前端工程师帮我改 → 前端工程师），
        //      要求 alias 至少 2 字符，避免 `@c` 误命中 coordinator。
        let mut best: Option<(usize, String)> = None;
        let consider = |alias: &str, id: String, best: &mut Option<(usize, String)>| {
            let alias_len = alias.chars().count();
            let hit = if mention.starts_with(alias) {
                alias_len >= 2
            } else if alias.starts_with(mention) {
                true
            } else {
                false
            };
            if hit && best.as_ref().map_or(true, |(l, _)| alias_len > *l) {
                *best = Some((alias_len, id));
            }
        };
        consider("coordinator", self.group.coordinator_id.clone(), &mut best);
        consider("pm", self.group.coordinator_id.clone(), &mut best);
        consider("协调者", self.group.coordinator_id.clone(), &mut best);
        for (name, title, _, _, _) in TEAM_WORKERS {
            if let Some(m) = self.group.find_member_by_name(name) {
                consider(name, m.member_id.clone(), &mut best);
                consider(title, m.member_id.clone(), &mut best);
            }
        }
        best.map(|(_, id)| id)
    }

    /// 把 @mention 文本映射到 role base（ADR §11.3）：英文 base 名原样返回；
    /// 中文标题（如 `测试工程师`）回落到 TEAM_WORKERS 对应英文名（如 `qa`）。
    /// 不命中已知角色返回 None。
    fn mention_to_role_base(&self, mention: &str) -> Option<&'static str> {
        // 英文 base 名直接命中 TEAM_WORKERS。
        for (name, _, _, _, _) in TEAM_WORKERS {
            if *name == mention {
                return Some(name);
            }
        }
        // 中文标题 → base 名。
        for (name, title, _, _, _) in TEAM_WORKERS {
            if *title == mention {
                return Some(name);
            }
        }
        None
    }

    /// 在同 role base 的 live 实例里选闲置（status != Working）且编号最小者（§11.3）。
    /// - 基底实例（`qa`）算编号 1，副本 `qa-2` 算 2，依此排序。
    /// - 全忙 → None（调用方回 `[阻塞] 容量不足`，不自动 SPAWN）。
    /// - 无任何实例（base 没被拉起）→ None。
    fn select_idle_for_base(&self, base: &str) -> Option<String> {
        self.select_for_base(base, /*idle_only=*/ true)
    }

    /// 同 role base 任意实例（含 Working），编号最小者。
    /// 用户主动 @ 全忙角色时用：必达，不回落协调者。
    fn select_any_for_base(&self, base: &str) -> Option<String> {
        self.select_for_base(base, /*idle_only=*/ false)
    }

    fn select_for_base(&self, base: &str, idle_only: bool) -> Option<String> {
        let mut candidates: Vec<(u32, String)> = self
            .group
            .members
            .values()
            .filter(|m| role_base_of(&m.name) == base && m.role == AgentRole::Worker)
            .filter(|m| !idle_only || m.status != AgentStatus::Working)
            .map(|m| {
                let idx = m
                    .name
                    .rsplit_once('-')
                    .and_then(|(_, tail)| tail.parse::<u32>().ok())
                    .filter(|n| *n >= 2)
                    .unwrap_or(1);
                (idx, m.member_id.clone())
            })
            .collect();
        candidates.sort_by_key(|(idx, _)| *idx);
        candidates.into_iter().next().map(|(_, id)| id)
    }

    /// 设置成员运行状态（view 在请求/收到回复时调用，用于「谁在干活」可视化）。
    pub fn set_member_status(&mut self, member_id: &str, status: AgentStatus) {
        if let Some(member) = self.group.members.get_mut(member_id) {
            member.set_status(status, now_ms());
        }
    }

    /// 成员使用的 harness 类型（claude / codex / ...），用于 UI 标识。
    ///
    /// 侧栏副标题已按 ui-ux 结论砍掉 harness 段（8 人全是 claude 属噪音），当前无调用方；
    /// 留给 P1 多 harness 混编时再接回，先显式标注避免 dead_code 噪音。
    #[allow(dead_code)]
    pub fn harness_of(&self, member_id: &str) -> String {
        self.group
            .find_member_by_id(member_id)
            .map(|m| m.harness_type.clone())
            .unwrap_or_else(|| "claude".to_string())
    }

    /// 输入框 @ 自动补全候选：按 query 前缀/包含匹配成员。
    /// 返回 (插入用的文本, 展示文案)，协调者排第一，其余按固定团队顺序。
    pub fn mention_candidates(&self, query: &str) -> Vec<(String, String)> {
        let q = query.to_lowercase();
        let mut out: Vec<(String, String)> = Vec::new();

        // pm：插入中文标题，展示带英文名方便识别
        if "pm".starts_with(query)
            || "协调者".starts_with(query)
            || "pm".contains(&q)
            || "coordinator".contains(&q)
        {
            out.push(("项目经理".to_string(), "项目经理 (pm)".to_string()));
        }

        for item in self.roster_items() {
            if item.role_base == "pm" || item.role_base == "coordinator" {
                continue;
            }
            let q_hit = q.is_empty()
                || item.title.to_lowercase().contains(&q)
                || item.name.to_lowercase().contains(&q);
            if !q_hit {
                continue;
            }
            // 忙碌态直接进展示文案：@ 全忙成员前先看到「忙碌」，省一次空转等待。
            let busy_tag = if item.busy {
                " · 忙碌"
            } else {
                " · 闲置"
            };
            out.push((
                item.title.clone(),
                format!("{} ({}){}", item.title, item.name, busy_tag),
            ));
        }
        out
    }

    /// 所有可被 @ 的名字/标题（消息里高亮 @ 标签用），按长度降序便于最长匹配。
    pub fn mention_aliases(&self) -> Vec<String> {
        let mut aliases: Vec<String> = self
            .group
            .members
            .values()
            .map(|m| m.name.clone())
            .collect();
        for (_name, title, _, _, _) in TEAM_WORKERS {
            if !aliases.iter().any(|a| a == title) {
                aliases.push(title.to_string());
            }
        }
        if !aliases.iter().any(|a| a == "pm") {
            aliases.push("pm".to_string());
            aliases.push("协调者".to_string());
        }
        aliases.sort_by(|a, b| b.chars().count().cmp(&a.chars().count()));
        aliases
    }

    /// 成员展示名（@提及用的英文名）。
    pub fn member_name(&self, member_id: &str) -> String {
        self.group
            .find_member_by_id(member_id)
            .map(|m| m.name.clone())
            .unwrap_or_default()
    }

    /// 成员 id 的稳定展示顺序：协调者在前，其余按固定团队表 base 序，
    /// 同 base 内按 instance_index 升序（副本紧随基底，侧栏缩进不乱）。
    /// 复用 `roster_items()` 的排序逻辑，保证侧栏顺序与 roster 唯一数据源一致。
    pub fn ordered_member_ids(&self) -> Vec<String> {
        self.roster_items()
            .into_iter()
            .map(|item| item.member_id)
            .collect()
    }

    /// 动态添加一个 worker（供后续「协调者按需建人」使用）。
    #[allow(dead_code)]
    pub fn add_worker(&mut self, name: String, harness_type: String) {
        self.group.add_worker(name, harness_type, now_ms());
    }

    /// 同角色扩编（ADR §11）。仅协调者通过 `SPAWN:<role-base>` 触发。
    ///
    /// 成功返回新实例名（如 `qa-2`）；失败返回结构化原因，由调用方拼成
    /// `[阻塞] 扩编失败:<reason>` 上时间线。**扩编不修改 `max_inflight`**
    ///（§11.6：成员上限与在飞上限是两套独立闸门，扩编不得偷抬在飞硬顶）。
    ///
    /// 写路径串行（Rust 借用已保证编号分配与插入在同一临界区，§11.5 并发约束 1）。
    pub fn spawn_worker(&mut self, role_base: &str) -> Result<String, SpawnError> {
        let result = self.spawn_worker_inner(role_base);
        // 结构化日志（devops 排障要求）：字段 role_base / instance / reason，
        // 事件名 spawn_accepted | spawn_denied，target 固定 agent_group_scale。
        match &result {
            Ok(instance) => tracing::info!(
                target: "agent_group_scale",
                role_base,
                instance = instance.as_str(),
                event = "spawn_accepted",
                "SPAWN accepted"
            ),
            Err(err) => tracing::warn!(
                target: "agent_group_scale",
                role_base,
                reason = err.reason(),
                event = "spawn_denied",
                "SPAWN denied"
            ),
        }
        result
    }

    fn spawn_worker_inner(&mut self, role_base: &str) -> Result<String, SpawnError> {
        // 1) base ∈ TEAM_WORKERS（不可发明新角色，§11.2）。
        let is_known_base = TEAM_WORKERS
            .iter()
            .any(|(name, _, _, _, _)| *name == role_base);
        if !is_known_base || role_base == "pm" || role_base == "coordinator" || role_base.is_empty()
        {
            return Err(SpawnError::UnknownRole);
        }
        // 2) 群总成员硬顶（§11.6）。
        if self.group.members.len() >= MAX_GROUP_MEMBERS {
            return Err(SpawnError::GroupCapReached);
        }
        // 3) 生成下一编号：扫描 live 成员名（含已扩编副本）。
        let existing: Vec<&str> = self
            .group
            .members
            .values()
            .map(|m| m.name.as_str())
            .collect();
        let new_name = next_instance_name(role_base, existing.iter().copied())
            .map_err(|_| SpawnError::RoleCapReached)?;
        // 4) 同名撞车防御（§11.2）：理论上 next_instance_name 已避开，但并发/恢复路径下
        //    仍要钉死——若名字已存在，绝不静默覆盖。
        if self.group.find_member_by_name(&new_name).is_some() {
            return Err(SpawnError::NameCollision);
        }
        // 5) 插入：复用已有 add_worker，harness 使用群的默认 harness（支持 openbot 等多 harness 协作）。
        let default_harness = self.group.default_harness.clone();
        let id = self
            .group
            .add_worker(new_name.clone(), default_harness, now_ms());
        // 6) 立刻按新 member_id 建空 session 槽（§11.5 并发约束 2：禁止复用基底 resume）。
        //    不预填 uuid——首次回合 session_id_for 返回 None，调用方用 --session-id 新建。
        self.session_ids.entry(id).or_insert_with(|| String::new());
        Ok(new_name)
    }

    /// 回收副本（ADR §11.5）。仅协调者通过 `DESPAWN:<instance>` 触发。
    ///
    /// 前置检查（§11.5）：`status == Working` 或仍有在途 dispatch 引用 → 拒绝（非 Retiring 等待）。
    /// 通过检查后才从成员表摘除并清 session 槽。返回被摘除的实例名供系统回执。
    pub fn despawn_worker(&mut self, instance: &str) -> Result<String, DespawnError> {
        let result = self.despawn_worker_inner(instance);
        // 结构化日志（同 spawn）：字段 instance / reason，事件 despawn_accepted | despawn_denied。
        match &result {
            Ok(name) => tracing::info!(
                target: "agent_group_scale",
                instance = name.as_str(),
                event = "despawn_accepted",
                "DESPAWN accepted"
            ),
            Err(err) => tracing::warn!(
                target: "agent_group_scale",
                instance,
                reason = err.reason(),
                event = "despawn_denied",
                "DESPAWN denied"
            ),
        }
        result
    }

    /// 右键菜单扩编入口：spawn + 结果上时间线（成功/失败都推系统消息）。
    /// 成功返回新实例名。失败原因文案与 SPAWN 消息路径保持同一格式。
    pub fn spawn_worker_with_feedback(&mut self, role_base: &str) -> Option<String> {
        let now = now_ms();
        // 连点去重闸（§11 边界点）：只在 UI 入口收窄，不动 spawn_worker 原语——
        // SPAWN: 消息路径的合法连续扩编（如连续扩两个不同 role）不能被时间窗误伤，
        // 测试的背靠背 spawn 也依赖原语无冷却。双击间隔 <300ms，800ms 窗口足够挡连点。
        if now - self.last_spawn_ms < SPAWN_DEBOUNCE_MS {
            tracing::debug!(
                target: "agent_group_scale",
                role_base,
                reason = "in_progress",
                event = "spawn_denied",
                "SPAWN debounce window, ignored"
            );
            return None;
        }
        match self.spawn_worker(role_base) {
            Ok(instance) => {
                // 成功才刷新冷却窗：失败（触顶/撞车）不占窗口，用户改完条件可立即重试。
                self.last_spawn_ms = now;
                self.group.push_message(GroupMessage::system_message(
                    format!("✅ 已扩编 {instance}（{role_base} 副本）。"),
                    now,
                ));
                Some(instance)
            }
            Err(err) => {
                // 冷却闸已在入口直接 return None；这里只处理真实 SpawnError（触顶/撞车等）。
                // 上时间线用 blocked_message 全文（带 role/上限上下文），reason() 只留给结构化日志。
                self.group.push_message(GroupMessage::system_message(
                    err.blocked_message(role_base),
                    now,
                ));
                None
            }
        }
    }

    /// 右键菜单回收入口：despawn + 结果上时间线（同上）。
    pub fn despawn_worker_with_feedback(&mut self, instance: &str) -> Option<String> {
        let now = now_ms();
        match self.despawn_worker(instance) {
            Ok(name) => {
                self.group.push_message(GroupMessage::system_message(
                    format!("✅ 已回收 {name}。"),
                    now,
                ));
                Some(name)
            }
            Err(err) => {
                self.group.push_message(GroupMessage::system_message(
                    err.blocked_message(instance),
                    now,
                ));
                None
            }
        }
    }

    fn despawn_worker_inner(&mut self, instance: &str) -> Result<String, DespawnError> {
        let now = now_ms();
        // 1) 实例必须存在；按名查（DESPAWN:qa-2 用的是名字）。
        let member = match self.group.find_member_by_name(instance) {
            Some(m) => m,
            None => return Err(DespawnError::NotFound),
        };
        // 2) 不得回收协调者（§11.8）。
        if member.member_id == self.group.coordinator_id {
            return Err(DespawnError::CannotDespawnCoordinator);
        }
        let member_id = member.member_id.clone();
        let member_status = member.status;
        let instance_name = member.name.clone();
        // 3) 在途 dispatch 引用优先判定：active_tasks 里 worker_id 命中该
        //    member_id 且未终态 → 拒绝。必须先于 Working 判定——dispatch_task
        //    会同时置 Working + 建 task，若先判 Working 会把「在途派工」误报
        //    成 Busy，调用方无法区分「等任务收尾」和「聊天回合进行中」。
        let inflight = self.group.active_tasks.iter().any(|t| {
            t.worker_id == member_id
                && !matches!(
                    t.status,
                    cute_agent_group::TaskStatus::Completed
                        | cute_agent_group::TaskStatus::Cancelled
                        | cute_agent_group::TaskStatus::Failed
                )
        });
        if inflight {
            return Err(DespawnError::InflightDispatch);
        }
        // 4) Working（无在途 task，如聊天回合进行中）→ 直接拒绝（§11.5 表第②条）。
        if member_status == AgentStatus::Working {
            return Err(DespawnError::Busy);
        }
        // 5) 落刀：摘成员 + 清 session 槽（§11.5：防止残留 session 复活幽灵实例）。
        //    remove_worker 返回 Err 仅在 member_id 是协调者或不存在时——前面已查过，忽略是安全的。
        let _ = self.group.remove_worker(&member_id, now);
        self.session_ids.remove(&member_id);
        Ok(instance_name)
    }
}

/// 侧栏 / mention 的只读成员投影（ADR §11.11）。
/// 唯一数据源：禁止前端自己正则剥 `qa-2`（与 `product-manager-2` 剥错规则打架）。
#[derive(Debug, Clone)]
pub struct MemberRosterItem {
    /// 主键，session/dispatch 只用这个。
    pub member_id: String,
    /// 实例名（`qa` / `qa-2`）。
    pub name: String,
    /// `role_base_of(name)`；coordinator 固定 `coordinator`。
    pub role_base: String,
    /// 中文标题，按 base 回落（副本与基底同标题）。
    pub title: String,
    /// 基底=1，`-{n}`=n；coordinator=0。侧栏缩进 / 排序用。
    pub instance_index: u32,
    /// 运行状态原样。
    pub status: AgentStatus,
    /// 派生：`status == Working || status == Spawning`。不单独持久化——缓存 busy 忽略 status 扩容瞬间必脏。
    pub busy: bool,
    /// `instance_index==1 && role_base==name`。门禁签发 UI 只标基底（放行权独占，§11.4）。
    pub is_base: bool,
    /// harness 类型（"claude" / "openbot" / "codex" 等）。
    pub harness_type: String,
}

impl MemberRosterItem {
    fn from_member(m: &cute_agent_group::GroupMember, title: String) -> Self {
        let role_base = if matches!(m.role, AgentRole::Coordinator) {
            "pm".to_string()
        } else {
            role_base_of(&m.name).to_string()
        };
        let instance_index = if matches!(m.role, AgentRole::Coordinator) {
            0
        } else {
            AgentGroupModel::instance_index_of(&m.name)
        };
        let is_base = instance_index == 1 && role_base == m.name;
        let busy = m.status == AgentStatus::Working || m.status == AgentStatus::Spawning;
        Self {
            member_id: m.member_id.clone(),
            name: m.name.clone(),
            role_base,
            title,
            instance_index,
            status: m.status,
            busy,
            is_base,
            harness_type: m.harness_type.clone(),
        }
    }
}

/// `spawn_worker` 失败原因（ADR §11.6 触顶文案禁止混用在飞满文案）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnError {
    /// base 不在 TEAM_WORKERS / 是 coordinator / 空。
    UnknownRole,
    /// 群总成员触顶（`MAX_GROUP_MEMBERS`）。
    GroupCapReached,
    /// 同 role 副本触顶（`MAX_ROLE_REPLICAS`）。
    RoleCapReached,
    /// 生成的实例名已被占用（并发/恢复防御，§11.2）。
    NameCollision,
}

impl SpawnError {
    /// 结构化日志用短原因（snake_case，不含文案）。
    pub fn reason(self) -> &'static str {
        match self {
            SpawnError::UnknownRole => "unknown_role",
            SpawnError::GroupCapReached => "group_cap_reached",
            SpawnError::RoleCapReached => "role_cap_reached",
            SpawnError::NameCollision => "name_collision",
        }
    }

    /// 拼成 ADR §11.6 规定的 `[阻塞]` 文案。
    pub fn blocked_message(self, role_base: &str) -> String {
        match self {
            SpawnError::UnknownRole => format!("[阻塞] 扩编失败:未知角色 role={role_base}"),
            SpawnError::GroupCapReached => {
                format!("[阻塞] 扩编触顶:group (上限 {MAX_GROUP_MEMBERS})")
            }
            SpawnError::RoleCapReached => {
                format!("[阻塞] 扩编触顶:role={role_base} (上限 {MAX_ROLE_REPLICAS})")
            }
            SpawnError::NameCollision => {
                format!("[阻塞] 扩编失败:实例名撞车 role={role_base}")
            }
        }
    }
}

/// `despawn_worker` 失败原因（ADR §11.5）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DespawnError {
    /// 实例不存在（幽灵 DESPAWN）。
    NotFound,
    /// 目标是协调者，禁止回收（§11.8）。
    CannotDespawnCoordinator,
    /// 正在 Working，拒绝（非 Retiring 等待）。
    Busy,
    /// 有在途 dispatch 引用，拒绝。
    InflightDispatch,
}

impl DespawnError {
    /// 结构化日志用短原因（snake_case，不含文案）。
    pub fn reason(self) -> &'static str {
        match self {
            DespawnError::NotFound => "not_found",
            DespawnError::CannotDespawnCoordinator => "cannot_despawn_coordinator",
            DespawnError::Busy => "busy",
            DespawnError::InflightDispatch => "inflight_dispatch",
        }
    }

    pub fn blocked_message(self, instance: &str) -> String {
        match self {
            DespawnError::NotFound => format!("[阻塞] 回收失败:实例不存在 instance={instance}"),
            DespawnError::CannotDespawnCoordinator => "[阻塞] 回收失败:协调者不可回收".to_string(),
            DespawnError::Busy => format!("[阻塞] 回收失败:实例工作中 instance={instance}"),
            DespawnError::InflightDispatch => {
                format!("[阻塞] 回收失败:实例有在途任务 instance={instance}")
            }
        }
    }
}

impl Entity for AgentGroupModel {
    type Event = ();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 单测统一走隔离存档目录：`AgentGroupModel::new` 会读群存档恢复历史
    /// 成员（SPAWN 扩编的 -2/-3 实例），读本机真实存档会让「全新团队」
    /// 断言失败。每个测试一个独立子目录，避免用例间互相污染。
    fn isolated_state_dir(test_name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cute-agent-group-tests-{}/{test_name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("CUTE_AGENT_GROUP_STATE_DIR", &dir);
        dir
    }

    #[test]
    fn new_group_has_full_team() {
        isolated_state_dir("new_group_has_full_team");
        let m = AgentGroupModel::new("dev-team".into());
        // 1 协调者 + 7 worker（产品/架构/UIUX/前端/后端/运维/测试）
        assert_eq!(m.group.members.len(), 8);
        assert_eq!(m.group.workers().count(), 7);
        // 协调者固定名是 "pm"（历史存档归一化会把旧名 coordinator 改成 pm）
        assert!(m.group.find_member_by_name("pm").is_some());
        for (name, _, _, _, _) in TEAM_WORKERS {
            assert!(
                m.group.find_member_by_name(name).is_some(),
                "缺少团队成员：{name}"
            );
        }
    }

    #[test]
    fn member_title_maps_roles() {
        isolated_state_dir("member_title_maps_roles");
        let m = AgentGroupModel::new("dev-team".into());
        let coordinator = m.group.coordinator().unwrap().member_id.clone();
        // 协调者（pm）定位为「项目经理」——用户唯一接口，负责拆解分派
        assert_eq!(m.member_title(&coordinator), "项目经理");
        let frontend = m
            .group
            .find_member_by_name("frontend")
            .unwrap()
            .member_id
            .clone();
        assert_eq!(m.member_title(&frontend), "前端工程师");
        let pm = m
            .group
            .find_member_by_name("product-manager")
            .unwrap()
            .member_id
            .clone();
        assert_eq!(m.member_title(&pm), "产品经理");
    }

    #[test]
    fn prompt_includes_role_and_message() {
        isolated_state_dir("prompt_includes_role_and_message");
        let m = AgentGroupModel::new("dev-team".into());
        let backend = m
            .group
            .find_member_by_name("backend")
            .unwrap()
            .member_id
            .clone();
        let prompt = m.build_agent_prompt(&backend, "实现一个登录接口");
        // 极简提示词契约：含角色标题、群成员列表、用户最新消息、以该成员身份回复的收尾。
        assert!(prompt.contains("后端工程师"), "提示词应包含角色标题");
        assert!(
            prompt.contains("实现一个登录接口"),
            "提示词应包含用户最新消息"
        );
        assert!(prompt.contains("群成员"), "提示词应列出群成员");
        assert!(
            prompt.contains("以 backend 的身份回复"),
            "提示词应以该成员身份收尾"
        );
    }

    /// 协调者提示词：极简契约——含 pm 角色定位、群成员、用户消息，
    /// 不再堆叠硬约束（让 agent 自然对话自己协作）。
    #[test]
    fn coordinator_prompt_is_minimal() {
        isolated_state_dir("coordinator_prompt_is_minimal");
        let m = AgentGroupModel::new("dev-team".into());
        let coordinator = m.group.coordinator().unwrap().member_id.clone();
        let prompt = m.build_agent_prompt(&coordinator, "做个登录页并测一下");
        assert!(prompt.contains("pm"), "提示词应含 pm 角色");
        assert!(prompt.contains("群成员"), "提示词应列出群成员");
        assert!(prompt.contains("做个登录页并测一下"), "提示词应含用户消息");
        // 不应再出现旧的硬约束话术（重构后已删除）。
        assert!(!prompt.contains("你是团队大脑，不是传话筒"));
        assert!(!prompt.contains("禁止偷懒 @all"));
    }

    #[test]
    fn mention_routes_to_named_worker() {
        isolated_state_dir("mention_routes_to_named_worker");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.input_buffer = "@frontend 帮我写个按钮".to_string();
        assert!(m.send_user_message());
        let frontend = m
            .group
            .find_member_by_name("frontend")
            .unwrap()
            .member_id
            .clone();
        assert_eq!(m.last_recipient, frontend);
    }

    // ===== P0 验收契约测试（TC-01 / TC-03 的 model 层部分） =====
    // 这些测试钉死路由契约的「数据层一面」：
    //   - 无 @ → 只协调者（model.send_user_message 的默认 recipient）
    //   - @all → 不解析成任何单个成员（resolve_recipient 返回 None）
    // 注意：view 层 send_current_message 当前的「无 @ 扇出全员」行为违反 TC-01 目标态，
    // 那段路由逻辑改造归 @backend；本测试只保证 model 层契约不被回退。

    /// TC-01：无 @ 提及时，消息只发给协调者，不扇出。
    #[test]
    fn no_mention_routes_to_coordinator_only() {
        isolated_state_dir("no_mention_routes_to_coordinator_only");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.input_buffer = "大家帮我看看这个登录需求".to_string();
        assert!(m.send_user_message());
        let coordinator = m.group.coordinator_id.clone();
        assert_eq!(
            m.last_recipient, coordinator,
            "无 @ 时必须只发给协调者，禁止扇出全员"
        );
    }

    /// TC-03：`@all` 是保留扇出关键字，resolve_recipient 必须返回 None，
    /// 让 view 层走「显式扇出」分支，而不是误把 @all 当成某个 worker 单聊。
    #[test]
    fn resolve_recipient_all_returns_none() {
        isolated_state_dir("resolve_recipient_all_returns_none");
        let m = AgentGroupModel::new("dev-team".into());
        assert!(
            m.resolve_recipient("all").is_none(),
            "@all 不应被解析成单个成员，必须走显式扇出分支"
        );
    }

    /// TC-03（ADR §6.4-1 前缀匹配）：@+长串中文（token 比真实标题更长）仍能命中，
    /// 不能静默回退协调者。覆盖 `@前端工程师帮我改` → 前端。
    #[test]
    fn resolve_recipient_long_token_prefix_match() {
        isolated_state_dir("resolve_recipient_long_token_prefix_match");
        let m = AgentGroupModel::new("dev-team".into());
        let frontend = m
            .group
            .find_member_by_name("frontend")
            .unwrap()
            .member_id
            .clone();
        assert_eq!(
            m.resolve_recipient("前端工程师帮我改个按钮"),
            Some(frontend.clone()),
            "超长 token 应按标题前缀最长匹配落到对应成员"
        );
        // 短 token（比标题短）同样命中
        assert_eq!(m.resolve_recipient("前端"), Some(frontend));
    }

    /// TC-03（ADR §6.4-1）：@all 仍走广播，resolve_recipient 对广播别名返回 None。
    #[test]
    fn resolve_recipient_broadcast_returns_none() {
        isolated_state_dir("resolve_recipient_broadcast_returns_none");
        let m = AgentGroupModel::new("dev-team".into());
        assert!(m.resolve_recipient("all").is_none());
        assert!(m.resolve_recipient("所有人").is_none());
        assert!(m.resolve_recipient("全员").is_none());
    }

    /// TC-03：消息里 @all 时，model 层无法解析到具体成员，回退到默认 recipient（协调者）。
    /// 真正的扇出由 view 层根据 parse_mentions 含 "all" 自行处理。
    #[test]
    fn at_all_falls_back_to_coordinator_in_model() {
        isolated_state_dir("at_all_falls_back_to_coordinator_in_model");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.input_buffer = "@all 每个人汇报进度".to_string();
        assert!(m.send_user_message());
        let coordinator = m.group.coordinator_id.clone();
        assert_eq!(
            m.last_recipient, coordinator,
            "@all 未解析到具体成员时回退协调者；扇出由 view 层处理"
        );
    }

    // ---- §11：副本回落（纯函数单测在 cute_agent_group::scaleout；此处钉 app 接线）----

    #[test]
    fn replica_title_and_skills_fall_back_to_role_base() {
        isolated_state_dir("replica_title_and_skills_fall_back_to_role_base");
        let mut m = AgentGroupModel::new("dev-team".into());
        // 手动加副本验证回落（spawn 入口另测）。
        m.add_worker("qa-2".into(), "claude".into());
        let qa2_id = m
            .group
            .find_member_by_name("qa-2")
            .unwrap()
            .member_id
            .clone();
        assert_eq!(m.member_title(&qa2_id), "测试工程师");
        assert_eq!(skills_for_name("qa-2"), skills_for_name("qa"));
        assert!(!skills_for_name("qa-2").is_empty(), "副本不得零技能");

        m.add_worker("product-manager-2".into(), "claude".into());
        let pm2 = m
            .group
            .find_member_by_name("product-manager-2")
            .unwrap()
            .member_id
            .clone();
        assert_eq!(m.member_title(&pm2), "产品经理");
        let prompt = m.build_agent_prompt(&pm2, "补一条验收");
        assert!(
            prompt.contains("产品经理"),
            "product-manager-2 提示词必须回落产品经理职责，不能空壳"
        );
        assert!(
            !prompt.contains("执行者（worker）"),
            "副本不得落到空壳 worker 标题"
        );
    }

    // ---- §11 同角色扩编：spawn/despawn/route（CP-SCALE-1~15）----
    // 验收锚点：命名递增、角色上限、群上限、闲置路由、全忙不自动 SPAWN、
    // DESPAWN 拒绝（Working/在途）、触顶文案拆 role/group、session 按 member_id。

    /// CP-SCALE-1/2：SPAWN 生成下一编号，基底占原名，副本从 -2 起递增。
    #[test]
    fn spawn_generates_next_instance_name() {
        isolated_state_dir("spawn_generates_next_instance_name");
        let mut m = AgentGroupModel::new("dev-team".into());
        assert_eq!(m.spawn_worker("qa").unwrap(), "qa-2");
        assert_eq!(m.spawn_worker("qa").unwrap(), "qa-3");
    }

    /// 边界点①：连点「新建副本」只弹一个实例——UI 入口 800ms 冷却窗内第二次静默拒绝
    /// （返回 None、不上时间线），原语 spawn_worker 不受影响（SPAWN: 消息路径合法连续扩编）。
    #[test]
    fn spawn_with_feedback_debounces_double_click() {
        isolated_state_dir("spawn_with_feedback_debounces_double_click");
        let mut m = AgentGroupModel::new("dev-team".into());
        assert_eq!(m.spawn_worker_with_feedback("qa"), Some("qa-2".into()));
        // 冷却窗内第二次：静默 None，不产生新成员、不推 [阻塞] 消息。
        assert_eq!(m.spawn_worker_with_feedback("qa"), None);
        assert!(m.group.find_member_by_name("qa-3").is_none());
        let last = m.group.messages.last().expect("messages non-empty");
        assert!(
            !last.content.contains("阻塞"),
            "连点去重必须静默，不得上时间线:{}",
            last.content
        );
        // 原语层无冷却：SPAWN: 消息路径的合法连续扩编不受影响。
        assert_eq!(m.spawn_worker("qa").unwrap(), "qa-3");
    }

    /// CP-SCALE-3/6a：同 role 触顶（≤3 含原名）→ Err，文案拆 role。
    #[test]
    fn spawn_role_cap_returns_role_blocked_message() {
        isolated_state_dir("spawn_role_cap_returns_role_blocked_message");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.spawn_worker("qa").unwrap();
        m.spawn_worker("qa").unwrap();
        // 第 4 个实例（qa + qa-2 + qa-3 已满）触顶。
        let err = m.spawn_worker("qa").unwrap_err();
        assert_eq!(err, SpawnError::RoleCapReached);
        let msg = err.blocked_message("qa");
        assert!(
            msg.contains("扩编触顶:role=qa"),
            "触顶文案必须拆 role：{msg}"
        );
        assert!(!msg.contains("group"), "role 触顶不得混 group 文案");
    }

    /// CP-SCALE-6b：群总成员触顶（≤16 含 coordinator）→ Err，文案拆 group。
    #[test]
    fn spawn_group_cap_returns_group_blocked_message() {
        isolated_state_dir("spawn_group_cap_returns_group_blocked_message");
        let mut m = AgentGroupModel::new("dev-team".into());
        // 已有 8 成员（1 协调者 + 7 worker）。每个 role 最多 3，7 role × 拉满到 3 = 21，
        // 但群硬顶 16 会先撞。逐 role 各拉 2 个副本（基底已在），到群满即停。
        let bases = [
            "product-manager",
            "architect",
            "ui-ux",
            "frontend",
            "backend",
            "devops",
            "qa",
        ];
        for base in bases {
            // 每 base 拉到上限 3（基底 + 2 副本），群成员 = 8 + 14 = 22 > 16，中途必触顶。
            let _ = m.spawn_worker(base);
            if m.group.members.len() >= MAX_GROUP_MEMBERS {
                break;
            }
            let _ = m.spawn_worker(base);
            if m.group.members.len() >= MAX_GROUP_MEMBERS {
                break;
            }
        }
        // 触顶后再 spawn 任一 role → GroupCapReached。
        let err = m.spawn_worker("qa").unwrap_err();
        assert_eq!(err, SpawnError::GroupCapReached);
        let msg = err.blocked_message("qa");
        assert!(
            msg.contains("扩编触顶:group"),
            "触顶文案必须拆 group：{msg}"
        );
    }

    /// CP-SCALE-7：扩编不触碰 max_inflight（两套闸门独立）。
    #[test]
    fn spawn_does_not_modify_max_inflight() {
        isolated_state_dir("spawn_does_not_modify_max_inflight");
        let mut m = AgentGroupModel::new("dev-team".into());
        let before = m.max_inflight();
        m.spawn_worker("qa").unwrap();
        assert_eq!(
            m.max_inflight(),
            before,
            "扩编不得偷抬 max_inflight（§11.6）"
        );
    }

    /// CP-SCALE-4：用户 @ 全忙角色时 resolve 必达（编号最小忙实例）；
    /// 闲置选择仍返回 None 供协调者看容量。绝不因查询自动 SPAWN。
    #[test]
    fn resolve_recipient_all_busy_still_reaches_no_autospawn() {
        isolated_state_dir("resolve_recipient_all_busy_still_reaches_no_autospawn");
        let mut m = AgentGroupModel::new("dev-team".into());
        let qa_id = m.group.find_member_by_name("qa").unwrap().member_id.clone();
        // 把 qa 标 Working，无其他副本 → @qa 全忙。
        m.set_member_status(&qa_id, AgentStatus::Working);
        assert!(
            m.select_idle_for_base("qa").is_none(),
            "闲置选择全忙必须 None"
        );
        assert_eq!(
            m.resolve_recipient("qa"),
            Some(qa_id),
            "用户 @qa 全忙时仍必达，禁止回落协调者"
        );
        // 成员数不应因路由查询变化（没偷偷 spawn）。
        assert_eq!(m.group.members.len(), 8);
    }

    /// CP-SCALE-13：@测试工程师 与 @qa 同一套闲置策略，命中闲置副本。
    #[test]
    fn chinese_title_routes_to_idle_replica_same_as_base() {
        isolated_state_dir("chinese_title_routes_to_idle_replica_same_as_base");
        let mut m = AgentGroupModel::new("dev-team".into());
        let qa_id = m.group.find_member_by_name("qa").unwrap().member_id.clone();
        m.spawn_worker("qa").unwrap(); // qa-2
        let qa2_id = m
            .group
            .find_member_by_name("qa-2")
            .unwrap()
            .member_id
            .clone();
        // qa 忙、qa-2 闲置 → @测试工程师 应命中 qa-2，与 @qa 同结果。
        m.set_member_status(&qa_id, AgentStatus::Working);
        let by_base = m.resolve_recipient("qa").unwrap();
        let by_title = m.resolve_recipient("测试工程师").unwrap();
        assert_eq!(by_base, qa2_id, "@qa 应选闲置最小编号");
        assert_eq!(by_title, qa2_id, "@测试工程师 必须与 @qa 同策略");
    }

    /// CP-SCALE-8：DESPAWN 后精确 @qa-2 失败（幽灵派工，回落由调用方处理）。
    #[test]
    fn despawn_then_precise_mention_returns_none() {
        isolated_state_dir("despawn_then_precise_mention_returns_none");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.spawn_worker("qa").unwrap();
        let name = m.despawn_worker("qa-2").unwrap();
        assert_eq!(name, "qa-2");
        // qa-2 已摘表 → 精确 @ 返回 None（幽灵派工，禁止静默回落别的实例）。
        assert!(m.resolve_recipient("qa-2").is_none());
        // session 槽应被清。
        let qa2_id_was = "qa-2"; // 名已不在表，仅验证无残留：成员数回到 8。
        let _ = qa2_id_was;
        assert_eq!(m.group.members.len(), 8);
    }

    /// CP-SCALE-8：Working 中 DESPAWN 被拒。
    #[test]
    fn despawn_busy_worker_rejected() {
        isolated_state_dir("despawn_busy_worker_rejected");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.spawn_worker("qa").unwrap();
        let qa2_id = m
            .group
            .find_member_by_name("qa-2")
            .unwrap()
            .member_id
            .clone();
        m.set_member_status(&qa2_id, AgentStatus::Working);
        let err = m.despawn_worker("qa-2").unwrap_err();
        assert_eq!(err, DespawnError::Busy);
        // 成员仍在。
        assert!(m.group.find_member_by_name("qa-2").is_some());
    }

    /// CP-SCALE-8：有在途 dispatch 引用时 DESPAWN 被拒。
    #[test]
    fn despawn_inflight_dispatch_rejected() {
        isolated_state_dir("despawn_inflight_dispatch_rejected");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.spawn_worker("qa").unwrap();
        let qa2_id = m
            .group
            .find_member_by_name("qa-2")
            .unwrap()
            .member_id
            .clone();
        // 建一个指向 qa-2 的未完成任务。
        m.group
            .dispatch_task(qa2_id.clone(), "跑回归".into(), now_ms());
        let err = m.despawn_worker("qa-2").unwrap_err();
        assert_eq!(err, DespawnError::InflightDispatch);
    }

    /// CP-SCALE-9：并发双 SPAWN 不撞名——串行写路径下第二发拿下一编号或触顶 Err。
    /// （model 单线程，用连续两次调用模拟并发到达顺序。）
    #[test]
    fn concurrent_double_spawn_no_collision() {
        isolated_state_dir("concurrent_double_spawn_no_collision");
        let mut m = AgentGroupModel::new("dev-team".into());
        let first = m.spawn_worker("qa").unwrap();
        let second = m.spawn_worker("qa").unwrap();
        assert_ne!(first, second, "两发不得分到同名");
        assert_eq!(first, "qa-2");
        assert_eq!(second, "qa-3");
        // 成员表里 qa-2 / qa-3 各一个，无双份。
        assert_eq!(
            m.group
                .members
                .values()
                .filter(|mm| mm.name == "qa-2")
                .count(),
            1
        );
    }

    /// CP-SCALE-11：spawn 后新 member_id 独立 session 槽，不复用基底。
    #[test]
    fn spawn_creates_isolated_session_slot() {
        isolated_state_dir("spawn_creates_isolated_session_slot");
        let mut m = AgentGroupModel::new("dev-team".into());
        let qa_id = m.group.find_member_by_name("qa").unwrap().member_id.clone();
        m.record_session_id(&qa_id, "uuid-qa".into());
        m.spawn_worker("qa").unwrap();
        let qa2_id = m
            .group
            .find_member_by_name("qa-2")
            .unwrap()
            .member_id
            .clone();
        // qa-2 还没 record → None；qa 的 session 不被覆盖。
        assert!(m.session_id_for(&qa2_id).is_none(), "新副本初始无 session");
        assert_eq!(m.session_id_for(&qa_id), Some("uuid-qa"));
        // record qa-2 的 session，互不污染。
        m.record_session_id(&qa2_id, "uuid-qa2".into());
        assert_eq!(m.session_id_for(&qa2_id), Some("uuid-qa2"));
        assert_eq!(m.session_id_for(&qa_id), Some("uuid-qa"));
        assert_ne!(qa_id, qa2_id, "member_id 必须不同");
    }

    /// CP-SCALE-12：product-manager 连字符不被切错——base 回落正确。
    #[test]
    fn spawn_product_manager_keeps_base_with_hyphen() {
        isolated_state_dir("spawn_product_manager_keeps_base_with_hyphen");
        let mut m = AgentGroupModel::new("dev-team".into());
        let name = m.spawn_worker("product-manager").unwrap();
        assert_eq!(name, "product-manager-2");
        let pm2 = m.group.find_member_by_name("product-manager-2").unwrap();
        assert_eq!(role_base_of(&pm2.name), "product-manager");
        assert_eq!(
            m.member_title(&pm2.member_id),
            "产品经理",
            "副本标题必须按 base 回落"
        );
    }

    // ---- 运维：CLI 超时开关（CUTE_AGENT_GROUP_CLI_TIMEOUT_SECS）----
    // 用纯解析函数断言，不碰 std::env，避免并发测试互相踩环境变量。

    /// OPS-01：未设置 env → 默认超时（常量），生产保护不被悄悄改掉。
    #[test]
    fn cli_timeout_default_is_const() {
        isolated_state_dir("cli_timeout_default_is_const");
        assert_eq!(parse_cli_timeout_secs(None), AGENT_GROUP_CLI_TIMEOUT_SECS);
    }

    /// OPS-02：显式 0 才禁用超时；空串/空白/负号/非数字一律回落默认，不能变成 0。
    #[test]
    fn cli_timeout_zero_disables_but_garbage_falls_back() {
        isolated_state_dir("cli_timeout_zero_disables_but_garbage_falls_back");
        assert_eq!(parse_cli_timeout_secs(Some("0")), 0);
        assert_eq!(parse_cli_timeout_secs(Some("  0  ")), 0);
        for bad in ["", "  ", "-1", "abc", "600s", "0.5"] {
            assert_eq!(
                parse_cli_timeout_secs(Some(bad)),
                AGENT_GROUP_CLI_TIMEOUT_SECS,
                "非法值 {bad:?} 必须回落默认，不能被当成禁用超时"
            );
        }
    }

    /// OPS-03：正常覆盖值原样生效，超上限按 86400 clamp，防止把超时保护配成天文数字。
    #[test]
    fn cli_timeout_override_and_clamp() {
        isolated_state_dir("cli_timeout_override_and_clamp");
        assert_eq!(parse_cli_timeout_secs(Some("30")), 30);
        assert_eq!(parse_cli_timeout_secs(Some("1800")), 1800);
        assert_eq!(
            parse_cli_timeout_secs(Some("999999")),
            AGENT_GROUP_CLI_TIMEOUT_MAX_SECS
        );
    }

    // ===== CP-SCALE：同角色扩编验收（ADR §11，qa 用例 1～15 的 model 层断言） =====

    /// CP-SCALE-1/2：SPAWN 生成递增实例名，基底占原名，副本从 -2 起。
    #[test]
    fn cp_scale_1_2_spawn_produces_incremental_names() {
        isolated_state_dir("cp_scale_1_2_spawn_produces_incremental_names");
        let mut m = AgentGroupModel::new("dev-team".into());
        assert_eq!(m.spawn_worker("qa").unwrap(), "qa-2");
        assert_eq!(m.spawn_worker("qa").unwrap(), "qa-3");
        // 成员表里确有两个副本 + 基底，无重名。
        assert!(m.group.find_member_by_name("qa-2").is_some());
        assert!(m.group.find_member_by_name("qa-3").is_some());
        assert!(m.group.find_member_by_name("qa").is_some());
    }

    /// CP-SCALE-3：第 4 个实例触顶（基底 + 2 副本 = MAX_ROLE_REPLICAS=3）。
    #[test]
    fn cp_scale_3_role_cap_reached_blocks_fourth() {
        isolated_state_dir("cp_scale_3_role_cap_reached_blocks_fourth");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.spawn_worker("qa").unwrap();
        m.spawn_worker("qa").unwrap();
        // 第三次触顶：基底 qa + qa-2 + qa-3 已满 3。
        assert_eq!(
            m.spawn_worker("qa").unwrap_err(),
            SpawnError::RoleCapReached
        );
        // 文案是 role 触顶，不是 group 触顶（CP-SCALE-6 拆两套）。
        assert!(m
            .spawn_worker("qa")
            .unwrap_err()
            .blocked_message("qa")
            .contains("role=qa"));
    }

    /// CP-SCALE-6：role 触顶 vs group 触顶文案必须分开，禁止混成一句。
    #[test]
    fn cp_scale_6_role_and_group_cap_messages_are_distinct() {
        isolated_state_dir("cp_scale_6_role_and_group_cap_messages_are_distinct");
        let role_msg = SpawnError::RoleCapReached.blocked_message("qa");
        let group_msg = SpawnError::GroupCapReached.blocked_message("qa");
        assert!(
            role_msg.contains("role=qa"),
            "role 触顶文案须含 role=<base>"
        );
        assert!(!role_msg.contains("group"), "role 触顶文案不得混入 group");
        assert!(group_msg.contains("group"), "group 触顶文案须含 group");
        assert!(
            !group_msg.contains("role=qa"),
            "group 触顶文案不得混入 role=<base>"
        );
    }

    /// CP-SCALE-9：连续两轮 SPAWN 不撞名（model 写路径串行即临界区）。
    /// 第二发必须拿到下一号，不得静默覆盖已有实例。
    #[test]
    fn cp_scale_9_consecutive_spawns_never_collide() {
        isolated_state_dir("cp_scale_9_consecutive_spawns_never_collide");
        let mut m = AgentGroupModel::new("dev-team".into());
        let first = m.spawn_worker("backend").unwrap();
        let second = m.spawn_worker("backend").unwrap();
        assert_ne!(first, second, "两轮 SPAWN 不得分到同名实例");
        assert!(m.group.find_member_by_name(&first).is_some());
        assert!(m.group.find_member_by_name(&second).is_some());
    }

    /// CP-SCALE-4/13：同角色闲置选择。qa Working、qa-2 Waiting 时，
    /// `@qa` 与 `@测试工程师` 都命中 qa-2（非 Working 的最小编号）。
    #[test]
    fn cp_scale_4_13_idle_routing_picks_non_working_min_index() {
        isolated_state_dir("cp_scale_4_13_idle_routing_picks_non_working_min_index");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.spawn_worker("qa").unwrap(); // qa-2
        let qa_id = m.group.find_member_by_name("qa").unwrap().member_id.clone();
        let qa2_id = m
            .group
            .find_member_by_name("qa-2")
            .unwrap()
            .member_id
            .clone();
        // 基底 qa 标 Working，闲置路由应跳到 qa-2。
        m.set_member_status(&qa_id, AgentStatus::Working);
        assert_eq!(
            m.resolve_recipient("qa"),
            Some(qa2_id.clone()),
            "@qa 应命中闲置的 qa-2"
        );
        assert_eq!(
            m.resolve_recipient("测试工程师"),
            Some(qa2_id.clone()),
            "@测试工程师 应与 @qa 同一套闲置策略"
        );
        // 两个都闲时选最小编号（基底 qa）。
        m.set_member_status(&qa_id, AgentStatus::Waiting);
        assert_eq!(
            m.resolve_recipient("qa"),
            Some(qa_id),
            "全闲时选最小编号（基底）"
        );
    }

    /// CP-SCALE-4：全忙时 `select_idle_for_base` 返回 None（协调者看容量用，据此回 `[阻塞] 容量不足`）；
    /// 但用户主动 @ 走 `resolve_recipient`——必须必达，回落到编号最小的忙实例，绝不自动 SPAWN。
    #[test]
    fn cp_scale_4_all_busy_idle_none_but_user_mention_still_reaches() {
        isolated_state_dir("cp_scale_4_all_busy_idle_none_but_user_mention_still_reaches");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.spawn_worker("qa").unwrap();
        let qa_id = m.group.find_member_by_name("qa").unwrap().member_id.clone();
        let qa2_id = m
            .group
            .find_member_by_name("qa-2")
            .unwrap()
            .member_id
            .clone();
        m.set_member_status(&qa_id, AgentStatus::Working);
        m.set_member_status(&qa2_id, AgentStatus::Working);
        assert!(
            m.select_idle_for_base("qa").is_none(),
            "闲置选择全忙必须 None，供协调者决策 SPAWN"
        );
        assert_eq!(
            m.resolve_recipient("qa"),
            Some(qa_id),
            "用户 @qa 全忙时仍必达编号最小实例，禁止回落协调者"
        );
        // 关键：全忙不得偷偷 SPAWN 出新成员。
        assert_eq!(
            m.group
                .workers()
                .filter(|w| role_base_of(&w.name) == "qa")
                .count(),
            2
        );
    }

    /// CP-SCALE-8：DESPAWN 遇 Working 拒绝、遇在途 dispatch 拒绝；空闲才摘除。
    #[test]
    fn cp_scale_8_despawn_rejects_busy_and_inflight() {
        isolated_state_dir("cp_scale_8_despawn_rejects_busy_and_inflight");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.spawn_worker("qa").unwrap();
        let qa2_id = m
            .group
            .find_member_by_name("qa-2")
            .unwrap()
            .member_id
            .clone();
        // Working → 拒。
        m.set_member_status(&qa2_id, AgentStatus::Working);
        assert_eq!(m.despawn_worker("qa-2").unwrap_err(), DespawnError::Busy);
        // 恢复空闲后可摘除。
        m.set_member_status(&qa2_id, AgentStatus::Waiting);
        let removed = m.despawn_worker("qa-2").unwrap();
        assert_eq!(removed, "qa-2");
        assert!(
            m.group.find_member_by_name("qa-2").is_none(),
            "DESPAWN 后成员必须摘除"
        );
    }

    /// CP-SCALE-8：DESPAWN 摘除后精确 @ 失败回落（resolve_recipient 对已删实例名返回 None）。
    #[test]
    fn cp_scale_8_despawned_instance_not_resolvable() {
        isolated_state_dir("cp_scale_8_despawned_instance_not_resolvable");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.spawn_worker("qa").unwrap();
        m.despawn_worker("qa-2").unwrap();
        assert!(
            m.resolve_recipient("qa-2").is_none(),
            "幽灵派工：qa-2 已 DESPAWN，禁止静默命中别实例"
        );
    }

    /// CP-SCALE-11/15：spawn 后 session 槽按 member_id 隔离，
    /// qa-2 的 session key ≠ qa，resume 互不污染。
    #[test]
    fn cp_scale_11_15_session_isolated_by_member_id() {
        isolated_state_dir("cp_scale_11_15_session_isolated_by_member_id");
        let mut m = AgentGroupModel::new("dev-team".into());
        let qa_id = m.group.find_member_by_name("qa").unwrap().member_id.clone();
        m.record_session_id(&qa_id, "qa-uuid-111".to_string());
        m.spawn_worker("qa").unwrap();
        let qa2_id = m
            .group
            .find_member_by_name("qa-2")
            .unwrap()
            .member_id
            .clone();
        assert_ne!(qa_id, qa2_id, "副本必须有独立 member_id");
        // qa-2 槽为空（spawn 只建空槽），不会拿到 qa 的 uuid。
        assert!(
            m.session_id_for(&qa2_id).is_none() || m.session_id_for(&qa2_id).unwrap().is_empty()
        );
        assert_eq!(
            m.session_id_for(&qa_id),
            Some("qa-uuid-111"),
            "qa 的 session 不被副本污染"
        );
        m.record_session_id(&qa2_id, "qa2-uuid-222".to_string());
        assert_eq!(m.session_id_for(&qa2_id), Some("qa2-uuid-222"));
        assert_eq!(
            m.session_id_for(&qa_id),
            Some("qa-uuid-111"),
            "两次 record 互不覆盖"
        );
    }

    /// CP-SCALE-11：DESPAWN 后 session 槽一并清除，避免死键膨胀。
    #[test]
    fn cp_scale_11_despawn_clears_session_slot() {
        isolated_state_dir("cp_scale_11_despawn_clears_session_slot");
        let mut m = AgentGroupModel::new("dev-team".into());
        m.spawn_worker("qa").unwrap();
        let qa2_id = m
            .group
            .find_member_by_name("qa-2")
            .unwrap()
            .member_id
            .clone();
        m.record_session_id(&qa2_id, "qa2-uuid".to_string());
        m.despawn_worker("qa-2").unwrap();
        assert!(
            m.session_id_for(&qa2_id).is_none(),
            "DESPAWN 后 session 槽必须清除"
        );
    }

    /// CP-SCALE-12：`product-manager` 有连字符，role_base_of 不得切成 `product`；
    /// SPAWN 生成 `product-manager-2`，persona/title/skills 与基底同源。
    #[test]
    fn cp_scale_12_product_manager_hyphen_preserved() {
        isolated_state_dir("cp_scale_12_product_manager_hyphen_preserved");
        assert_eq!(role_base_of("product-manager"), "product-manager");
        assert_eq!(role_base_of("product-manager-2"), "product-manager");
        let mut m = AgentGroupModel::new("dev-team".into());
        assert_eq!(
            m.spawn_worker("product-manager").unwrap(),
            "product-manager-2"
        );
        // 副本 title 与基底同源（按 base 回落，不是空壳）。
        let pm2_id = m
            .group
            .find_member_by_name("product-manager-2")
            .unwrap()
            .member_id
            .clone();
        assert_eq!(
            m.member_title(&pm2_id),
            "产品经理",
            "副本 title 必须按 base 回落，不得退化成英文实例名"
        );
    }

    /// CP-SCALE-7：扩编不得修改 max_inflight（成员上限 ≠ 在飞上限，两套闸门独立）。
    #[test]
    fn cp_scale_7_spawn_does_not_touch_max_inflight() {
        isolated_state_dir("cp_scale_7_spawn_does_not_touch_max_inflight");
        let mut m = AgentGroupModel::new("dev-team".into());
        let before = m.max_inflight();
        m.spawn_worker("qa").unwrap();
        m.spawn_worker("backend").unwrap();
        assert_eq!(m.max_inflight(), before, "扩编不得偷抬在飞硬顶");
    }

    /// CP-SCALE-10：禁止克隆 coordinator；未知角色拒绝 SPAWN。
    #[test]
    fn cp_scale_10_spawn_rejects_coordinator_and_unknown_role() {
        isolated_state_dir("cp_scale_10_spawn_rejects_coordinator_and_unknown_role");
        let mut m = AgentGroupModel::new("dev-team".into());
        assert_eq!(
            m.spawn_worker("coordinator").unwrap_err(),
            SpawnError::UnknownRole
        );
        assert_eq!(
            m.spawn_worker("nonsense").unwrap_err(),
            SpawnError::UnknownRole
        );
        assert_eq!(m.spawn_worker("").unwrap_err(), SpawnError::UnknownRole);
    }

    /// DESPAWN 协调者拒绝（§11.8：不克隆 coordinator，同理不回收）。
    #[test]
    fn despawn_rejects_coordinator() {
        isolated_state_dir("despawn_rejects_coordinator");
        let mut m = AgentGroupModel::new("dev-team".into());
        // 协调者固定名 "pm"（"coordinator" 是历史名，按名查会 NotFound）
        assert_eq!(
            m.despawn_worker("pm").unwrap_err(),
            DespawnError::CannotDespawnCoordinator
        );
    }

    /// DESPAWN 不存在的实例 → NotFound（幽灵回收）。
    #[test]
    fn despawn_unknown_instance_not_found() {
        isolated_state_dir("despawn_unknown_instance_not_found");
        let mut m = AgentGroupModel::new("dev-team".into());
        assert_eq!(
            m.despawn_worker("qa-9").unwrap_err(),
            DespawnError::NotFound
        );
    }

    // ===== §11.11 MemberRosterItem / instance_index（frontend 字段契约） =====

    #[test]
    fn instance_index_parses_numeric_suffix() {
        isolated_state_dir("instance_index_parses_numeric_suffix");
        assert_eq!(AgentGroupModel::instance_index_of("qa"), 1);
        assert_eq!(AgentGroupModel::instance_index_of("qa-2"), 2);
        assert_eq!(AgentGroupModel::instance_index_of("qa-3"), 3);
        assert_eq!(AgentGroupModel::instance_index_of("product-manager"), 1);
        assert_eq!(AgentGroupModel::instance_index_of("product-manager-2"), 2);
        // 非数字后缀算基底。
        assert_eq!(AgentGroupModel::instance_index_of("qa-beta"), 1);
    }

    #[test]
    fn is_base_instance_only_for_unsuffixed_base() {
        isolated_state_dir("is_base_instance_only_for_unsuffixed_base");
        assert!(AgentGroupModel::is_base_instance("qa"));
        assert!(AgentGroupModel::is_base_instance("product-manager"));
        assert!(!AgentGroupModel::is_base_instance("qa-2"));
        assert!(!AgentGroupModel::is_base_instance("product-manager-2"));
    }

    /// roster_items：协调者置顶，同 base 副本紧随基底按编号升序，DESPAWN 掉的不出现。
    #[test]
    fn roster_items_orders_by_base_then_index() {
        isolated_state_dir("roster_items_orders_by_base_then_index");
        let mut m = AgentGroupModel::new("dev-team".into());
        // 先 SPAWN 出 qa-3，再 SPAWN qa-2，验证排序不依赖插入顺序。
        m.spawn_worker("qa").unwrap(); // qa-2
        m.spawn_worker("qa").unwrap(); // qa-3
        let items = m.roster_items();
        // 协调者置顶（role_base 固定 "pm"）。
        assert_eq!(items[0].role_base, "pm");
        // 找到 qa 家族段，验证 qa → qa-2 → qa-3 顺序。
        let qa_family: Vec<&str> = items
            .iter()
            .filter(|i| i.role_base == "qa")
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(
            qa_family,
            vec!["qa", "qa-2", "qa-3"],
            "同 base 内必须按 instance_index 升序"
        );
        // 副本 is_base=false，基底 is_base=true。
        let qa_base = items.iter().find(|i| i.name == "qa").unwrap();
        assert!(qa_base.is_base);
        let qa2 = items.iter().find(|i| i.name == "qa-2").unwrap();
        assert!(!qa2.is_base);
        assert_eq!(qa2.instance_index, 2);
        assert_eq!(qa2.title, "测试工程师", "副本 title 按 base 回落");
        // DESPAWN 掉的不出现。
        m.despawn_worker("qa-3").unwrap();
        let after = m.roster_items();
        assert!(
            after.iter().all(|i| i.name != "qa-3"),
            "DESPAWN 后 roster 不应再出现该实例"
        );
    }

    /// roster_items busy 派生：Working/Spawning=true，Waiting=false。
    #[test]
    fn roster_items_busy_derived_from_status() {
        isolated_state_dir("roster_items_busy_derived_from_status");
        let mut m = AgentGroupModel::new("dev-team".into());
        let qa_id = m.group.find_member_by_name("qa").unwrap().member_id.clone();
        m.set_member_status(&qa_id, AgentStatus::Working);
        let items = m.roster_items();
        let qa = items.iter().find(|i| i.name == "qa").unwrap();
        assert!(qa.busy, "Working → busy=true");
        let backend = items.iter().find(|i| i.name == "backend").unwrap();
        assert!(!backend.busy, "Waiting → busy=false");
    }

    /// B2：override 收口可空产物 Completed。
    #[test]
    fn close_task_with_handoff_override_completes() {
        isolated_state_dir("close_task_with_handoff_override_completes");
        let mut m = AgentGroupModel::new("dev-team".into());
        let backend_id = m
            .group
            .find_member_by_name("backend")
            .unwrap()
            .member_id
            .clone();
        let task_id = m
            .open_task_for_with_acceptance(
                &backend_id,
                "强制收口".into(),
                vec!["cargo check".into()],
            )
            .unwrap();
        m.close_task_with_handoff(
            Some(&task_id),
            cute_agent_group::TaskStatus::Completed,
            &backend_id,
            Vec::new(),
            &[],
            true,
        );
        let task = m
            .group
            .active_tasks
            .iter()
            .find(|t| t.id == task_id)
            .unwrap();
        assert_eq!(task.status, cute_agent_group::TaskStatus::Completed);
        assert_eq!(
            m.group.find_member_by_id(&backend_id).unwrap().status,
            AgentStatus::Done
        );
        assert!(
            m.group
                .messages
                .iter()
                .any(|msg| msg.content.contains("pm 强制收口")),
            "override 应收口系统消息"
        );
    }

    /// 回归：聊天型回合（open_task_for）完成时传空产物，任务必须能正常收口。
    /// 若沿用 handoff 严格门禁，任务会被永久钉在 InProgress，成员也永远无法回收。
    #[test]
    fn chat_turn_task_completes_without_artifacts() {
        isolated_state_dir("chat_turn_task_completes_without_artifacts");
        let mut m = AgentGroupModel::new("dev-team".into());
        let backend_id = m
            .group
            .find_member_by_name("backend")
            .unwrap()
            .member_id
            .clone();
        let task_id = m
            .open_task_for(&backend_id, "看一下登录模块".into())
            .expect("聊天回合应建任务");

        m.close_task_with_handoff(
            Some(&task_id),
            cute_agent_group::TaskStatus::Completed,
            &backend_id,
            Vec::new(),
            &[],
            false,
        );

        let task = m
            .group
            .active_tasks
            .iter()
            .find(|t| t.id == task_id)
            .unwrap();
        assert_eq!(
            task.status,
            cute_agent_group::TaskStatus::Completed,
            "聊天回合不应被交接物门禁拦住"
        );
        assert!(
            !m.group.has_inflight_dispatch(&backend_id),
            "不应残留在途任务"
        );
        assert!(
            m.despawn_worker("backend").is_ok(),
            "任务收口后成员应可回收"
        );
    }
}
