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

    pub fn step_count(&self) -> usize {
        self.steps.len()
    }

    /// 是否仍在进行中（结束时间未记录）。
    pub fn is_running(&self) -> bool {
        self.ended_at_ms.is_none()
    }

    /// 人类可读的执行摘要，用于左侧成员卡片第三行。
    /// 例如「3 步 · 2 次工具 · 12.4s」或「12 步 · 5 次工具 · 运行中」。
    pub fn summary_line(&self) -> String {
        let steps = self.step_count();
        let tools = self.tool_call_count();
        let dur = self.duration_ms();
        let dur_s = dur as f64 / 1000.0;
        if self.is_running() {
            format!("{steps} 步 · {tools} 次工具 · 运行中 {dur_s:.1}s")
        } else if dur_s < 1.0 {
            format!("{steps} 步 · {tools} 次工具 · {dur_ms}ms", dur_ms = dur)
        } else {
            format!("{steps} 步 · {tools} 次工具 · {dur_s:.1}s")
        }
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
/// N3 安全边界：**默认关**。`bypassPermissions` 让 worker 在用户工程目录里无确认
/// 读写文件 / 跑命令 / 跑测试，属于不可逆的外向能力，绝不能默认打开。
/// 用户要在**聊天输入框**里逐群显式打开（`set_group_bypass_permissions`），并留审计记录后，
/// 该群 worker 才会带 bypass。仍可用环境变量做全局联调覆盖：
/// `AGENT_GROUP_BYPASS_PERMISSIONS=1|true|yes`（显式开）/ `=0|false|no`（显式关）。
/// 开启时必须同时满足 max_inflight + 关页签杀子树 + 结构化运行日志，并打审计日志。
pub const AGENT_GROUP_DEFAULT_BYPASS_PERMISSIONS: bool = false;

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

/// N3：某群运行期**实际**是否 bypass。
///
/// 优先级：环境变量显式覆盖（联调用）> 该群持久化的 `group.bypass_permissions`
/// （用户在聊天输入框显式打开并留审计后才为 true）> 全局默认（关）。
/// 返回 `(是否 bypass, 来源标签)`，来源写进审计日志，出事能回答"是谁放开的"。
pub fn resolve_group_bypass(group: &cute_agent_group::AgentGroup) -> (bool, &'static str) {
    if let Ok(v) = std::env::var("AGENT_GROUP_BYPASS_PERMISSIONS") {
        let on = matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on");
        return (on, "env");
    }
    if group.bypass_permissions {
        // 持久化为 true 只可能来自用户在输入框的显式开启（新档/旧档默认都是 false）。
        return (true, "user_toggle");
    }
    (AGENT_GROUP_DEFAULT_BYPASS_PERMISSIONS, "default")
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

/// 测试隔离目录覆盖统一走 crate 的 `storage::set_test_data_dir`（线程本地）。
///
/// 这里原有第二套覆盖（thread-local `TEST_STATE_DIR` + 进程级环境变量
/// `CUTE_AGENT_GROUP_STATE_DIR`）已删除：它与 crate 侧那套互不相通，导致
/// 「写档认 app 的根、右栏列表认 `cute_core::paths::data_dir()`」两种根并存，
/// 设了任一覆盖时写入的群在列表里永远看不见（A0-1）。
/// 现在根目录只有 [`groups_dir`] 一个出口。

/// 群存档所在目录：`<数据根>/agent_groups`。
///
/// 数据根由 crate 单点解析（线程本地测试目录 → `CUTE_AGENT_GROUP_DATA_DIR` →
/// `cute_core::paths::data_dir()`）。**写侧与扫侧都必须用它**，否则又会出现
/// 两根并存的老问题。
pub fn groups_dir() -> std::path::PathBuf {
    cute_agent_group::storage::data_root().join("agent_groups")
}

/// 群聊存档路径：`<数据根>/agent_groups/<sanitized-name>.json`。
/// 用群名做文件名，同名群重启后可原样恢复。
///
/// `pub`（A1）：sanitize 规则**只此一处**。名册与其测试需要按主键反推路径时，
/// 必须调用本函数，不许再抄一遍字符替换 —— 抄一份就会漂移，正是本轮要消灭的重复权威。
pub fn group_state_path(group_name: &str) -> std::path::PathBuf {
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
    groups_dir().join(format!("{safe}.json"))
}

/// 存档加载结果（S1 毁档闸门）。
///
/// 为什么必须有第三态：原先 `load_group_state` 把「文件不存在」和「文件存在但解析失败」
/// 都压成 `None`，调用方一律走"新建空群"，而 `Drop`/`save_group_state` 又会无条件按同名
/// 路径写回 —— 于是一份只是半截/被手工改坏的 JSON，会被一次普通的打开-关闭**不可逆覆盖**。
/// 用户数据丢失，且没有任何提示或备份。
#[derive(Debug)]
enum ArchiveLoad {
    /// 无存档：正常走新建。
    NotFound,
    /// 存档可用（已做旧档归一化）。
    Loaded(AgentGroup),
    /// 存档存在但读不出/解不开 —— 必须先隔离备份，禁止直接覆盖。
    Corrupt,
}

/// 被判定"不可安全写回"的存档路径集合（S1 兜底闸门）。
///
/// **按路径屏蔽而非按群名**：`group_state_path` 会把非字母数字统一转 `_`，
/// `a b` 与 `a_b` 落到同一个文件；若按名字屏蔽，另一个名字就能绕过闸门把档写坏。
static QUARANTINED_ARCHIVES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashSet::new()));

fn is_quarantined(path: &std::path::Path) -> bool {
    // 数据安全闸门**不得失效开放**：锁中毒只说明有人持锁时 panic 过，
    // HashSet 本身仍是有效状态，因此穿透 poison 读真值，而不是 Err 就当"没屏蔽"。
    let guard = match QUARANTINED_ARCHIVES.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.contains(path)
}

fn mark_quarantined(path: &std::path::Path) {
    let mut guard = match QUARANTINED_ARCHIVES.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.insert(path.to_path_buf());
}

/// 把坏档挪走备份，返回备份路径；挪不动则标记该路径禁止写回。
///
/// 顺序要求：必须在任何一次 `save_group_state` 之前调用，否则备份的就是被覆盖后的空档。
fn quarantine_corrupt_archive(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let stamp = now_ms();
    let backup = path.with_extension(format!("json.corrupt-{stamp}"));
    match std::fs::rename(path, &backup) {
        Ok(()) => {
            log::error!(
                target: "agent_group",
                "agent_group_archive_corrupt_quarantined path={} backup={}",
                path.display(),
                backup.display()
            );
            Some(backup)
        }
        Err(err) => {
            // 挪不动就绝不写：宁可这个群本次不可用，也不能覆盖用户字节。
            mark_quarantined(path);
            log::error!(
                target: "agent_group",
                "agent_group_archive_corrupt_backup_failed path={} err={err} → 已禁止写回",
                path.display()
            );
            None
        }
    }
}

/// 从本地 JSON 存档恢复群状态，并区分"没有档"与"档坏了"（S1）。
fn load_group_state(group_name: &str) -> ArchiveLoad {
    let path = group_state_path(group_name);
    if is_quarantined(&path) {
        // 已经确认不可安全写回的坏档：按空群对待，但写侧仍被闸门拦住。
        log::warn!(
            target: "agent_group",
            "agent_group_archive_still_quarantined path={}",
            path.display()
        );
        return ArchiveLoad::Corrupt;
    }
    if !path.exists() {
        return ArchiveLoad::NotFound;
    }
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(err) => {
            log::error!(
                target: "agent_group",
                "agent_group_archive_read_failed path={} err={err}",
                path.display()
            );
            return ArchiveLoad::Corrupt;
        }
    };
    // 统一走 from_archive_json：加载点必须做旧档归一化，不许裸 from_str。
    match AgentGroup::from_archive_json(&content) {
        Some(group) => ArchiveLoad::Loaded(group),
        None => {
            log::error!(
                target: "agent_group",
                "agent_group_archive_parse_failed path={} len={}",
                path.display(),
                content.len()
            );
            ArchiveLoad::Corrupt
        }
    }
}

/// 把群状态写入本地 JSON 存档。
///
/// 持久化要求（运维底线）：
/// 1. 原子写：先写同目录临时文件，再 `rename` 覆盖，避免并行 save / kill -9 半截 JSON；
/// 2. **写失败必须回传**（S5）：原先返回 `()`、只打日志，于是 `create_group_archive`
///    忽略结果直接 `Ok(())`、UI 报"创建成功"但列表刷新后什么都没有；
/// 3. 消息截断到最近 N 条，防止存档无界增长。
///
/// 返回 `Err` 表示**这次落盘没成功**；调用方凡是用户主动操作（建群/改名/加减成员）
/// 都必须把它冒到 UI，不能只写日志。
fn save_group_state(group: &AgentGroup) -> Result<(), String> {
    // 同步落盘入口：在调用线程解析路径（thread-local 测试隔离在此线程有效）。
    let path = group_state_path(&group.name);
    save_group_state_to(&path, group)
}

/// [`save_group_state`] 的路径显式变体：后台写线程用。
///
/// 线程隔离要求：路径必须由**调用线程**解析后传进来。写线程若自己按 `group.name`
/// 反推，就读不到调用线程的 thread-local 隔离目录，会把测试数据写进用户真实存档
/// （本轮实测踩过，见 `PendingArchiveWrite` 注释）。
fn save_group_state_to(path: &std::path::Path, group: &AgentGroup) -> Result<(), String> {
    // S1 闸门：坏档未成功备份前绝不写回。宁可本次改动不落盘（可由用户感知后重试），
    // 也不能把解不开但仍有内容的存档覆盖成空群 —— 那是不可逆的用户数据丢失。
    if is_quarantined(&path) {
        log::error!(
            target: "agent_group",
            "agent_group_save_blocked_quarantined group={} path={}",
            group.name,
            path.display()
        );
        return Err(format!("群「{}」存档已损坏且未能备份，已禁止写回以保护原始数据", group.name));
    }
    if let Some(parent) = path.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            log::error!(
                target: "agent_group",
                "agent_group_save_mkdir_failed group={} path={} err={err}",
                group.name,
                parent.display()
            );
            return Err(format!("创建存档目录失败: {err}"));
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
            return Err(format!("序列化群存档失败: {err}"));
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
        return Err(format!("写群存档失败: {err}"));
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
        return Err(format!("群存档原子替换失败: {err}"));
    }
    Ok(())
}

/// Stage C：统一的「建群落库」入口——把用户选定的真实 agent 作为一个扁平群的成员，
/// 写到运行期同一条权威存档路径 `agent_groups/{sanitized-name}.json`（原子写，经
/// [`save_group_state`]）。此前建群按钮写 `{id}.json`、右键 NewGroup 写 `GroupConfig`，
/// 与运行期 `load_group_state(name)` 键/形状都对不上，导致「建了群重开带不出成员」。
///
/// 契约：
/// - 群主键 = 群名（用户拍板的最小改动方案）；同名存档不覆盖，返回 Err 让 UI 提示改名。
/// - 扁平：所有成员都是 Worker，不设 coordinator（`coordinator_id` 为空）。
/// - 成员来自 [`cute_agent_group::AgentStorage`] 里用户自建的 `AgentConfig`，取其 name/harness；
///   查不到的 id 跳过（不塞幽灵成员）。空成员也允许（用户可进群后再加）。
/// - harness 取 `AgentConfig.model`（用户建 agent 时选的模型即 CLI harness）。
pub fn create_group_archive(
    group_name: &str,
    member_ids: &[String],
) -> Result<(), String> {
    create_group_archive_with_kind(
        group_name,
        member_ids,
        cute_agent_group::GroupKind::Workgroup,
        // 用户手建群：展示名初值 = 群名（AgentGroup::new 已如此设置）。
        None,
    )
}

/// [`create_group_archive`] 的带类型变体：额外指定存档归属 [`cute_agent_group::GroupKind`]。
///
/// 为什么需要：单 agent 会话**复用整套群运行时**（成员/消息/relay/持久化零改动），但它属于
/// 左栏那个 agent，必须能被右栏群列表过滤掉，否则"点一下 agent"就往工作群列表里塞一条假群。
pub fn create_group_archive_with_kind(
    group_name: &str,
    member_ids: &[String],
    kind: cute_agent_group::GroupKind,
    display_name: Option<String>,
) -> Result<(), String> {
    let name = group_name.trim();
    if name.is_empty() {
        return Err("群名不能为空".to_string());
    }
    let path = group_state_path(name);
    if path.exists() {
        return Err(format!("群名「{name}」已存在，请换一个"));
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let now = now_ms();
    // 扁平空群起步（不预置任何成员/协调者）。
    let mut group = AgentGroup::new(name.to_string(), "claude".to_string(), None, now);
    // 载入用户选定的真实 agent 作为成员；harness 用其 model。
    for id in member_ids {
        if let Some(cfg) = cute_agent_group::AgentStorage::load(id) {
            let harness = if cfg.model.trim().is_empty() {
                "claude".to_string()
            } else {
                cfg.model.clone()
            };
            // B1：成员绑定 agent id（`cfg.name` 会被 move，故先取 id）。
            // 此后"删 agent 清成员 / 改名级联 / 按身份查色"才有可靠依据，
            // 不再依赖"名字字符串恰好一样"这种重名即串号的判定。
            group.add_worker_bound(cfg.name, harness, Some(cfg.id.clone()), now);
        }
    }
    // 存档归属：工作群 / 单 agent 会话。右栏群列表只认 Workgroup。
    group.kind = kind;
    // A3b：展示名与主键解耦。单聊档主键是内部 `agent-conv-<id>`，
    // 若不显式给展示名，tab 标题与群名就会直接显示一串 UUID 给用户。
    if let Some(display) = display_name {
        let trimmed = display.trim();
        if !trimmed.is_empty() {
            group.display_name = trimmed.to_string();
        }
    }
    // S5：以前这里是 `save_group_state(&group); Ok(())` —— 写盘失败也回 Ok，
    // UI 因此能报「创建成功」而列表刷新后什么都没有。直接把落盘结果当返回值。
    save_group_state(&group)
}

/// 删除一个群存档（按群名 → sanitized 路径），与 [`create_group_archive`] 同键。
pub fn delete_group_archive(group_name: &str) -> Result<(), String> {
    let path = group_state_path(group_name.trim());
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("删除群失败: {e}"))?;
    }
    Ok(())
}

/// 改群展示名（A3）。
///
/// **主键不变、不迁移文件**：第一个参数是存档主键（= 文件名 stem = `AgentGroup.name`），
/// 第二个参数是新的展示名，只写进 `display_name`。
///
/// 为什么不再迁文件：原先"群名当主键 + 改名迁文件"派生出一整类不可逆事故 ——
/// 活模型仍持旧名、`Drop` 按旧名把已删档写回来（档复活）；SQLite `agent_group_panes`
/// 记的是旧群名、重启按旧名恢复不到档而**新建空群**；改名预填又是 sanitize 后的脏名。
/// 主键不可变之后，这些引用方**天然不需要同步**（P0-2 从根上消除，而不是补一处漏一处）。
///
/// 展示名允许重复（主键才唯一），因此不再有「目标名已存在」这一拒绝分支。
pub fn rename_group_archive(key: &str, new_display_name: &str) -> Result<(), String> {
    let key = key.trim();
    let new = new_display_name.trim();
    if key.is_empty() || new.is_empty() {
        return Err("群名不能为空".to_string());
    }
    // 坏档必须明确拒绝并可分辨（S1）：读不懂的档不做改名，字节留在原处。
    let mut group = match load_group_state(key) {
        ArchiveLoad::Loaded(group) => group,
        ArchiveLoad::NotFound => return Err(format!("群「{key}」不存在")),
        ArchiveLoad::Corrupt => {
            return Err(format!("群「{key}」存档已损坏，不能改名（原始文件已保留，不会覆盖）"))
        }
    };
    // 旧档没有 display_name（serde default 空串）时，先把"当前可见名"补成主键，
    // 否则主键会在回落链之外凭空变成唯一真相，后续再改名就无从回落。
    if group.display_name.trim().is_empty() {
        group.display_name = group.name.clone();
    }
    if group.display_name == new {
        return Ok(());
    }
    group.display_name = new.to_string();
    group.updated_at = now_ms();
    // 写回**同一个路径**（路径由主键派生，主键没动）→ 无需删旧档、无需迁文件。
    save_group_state(&group)
}

/// 供「点 agent → 基于该 agent 直接开会话」复用整套已验证群运行时的入口：
/// 确保存在一个**仅含该 agent 的单人会话群**（群名固定 `与 {agent名} 的会话`），返回群名。
/// 幂等——已存在则直接返回不重建（重复点同一 agent 回到同一会话）。单人群天然就是 1v1：
/// 无 @ 广播全体 = 广播这唯一成员 = 与该 agent 对话，@ 也只它，协作运行时（claude CLI/持久化/relay）零改动复用。
pub fn ensure_agent_conversation_group(agent_id: &str) -> Result<String, String> {
    let cfg = cute_agent_group::AgentStorage::load(agent_id)
        .ok_or_else(|| "agent 不存在，无法创建会话".to_string())?;

    // A4：定位单聊档**先按 agent_id**，不再按"与 {名字} 的会话"这种由显示名派生的键。
    //
    // 原实现只判 `group_state_path(&format!("与 {name} 的会话")).exists()`，于是：
    // - 删掉 agent「Bob」再新建同名 Bob（新 UUID）→ 命中旧档 → **新 agent 继承上一个已删
    //   agent 的全部聊天历史**（审计 P0-4，最恶劣的一条串号）；
    // - 两个重名 agent 共用一份会话档；
    // - agent 改一次名，旧档立刻变游离档（右栏按 kind 过滤掉、左栏又没了入口，UI 里再也删不掉）。
    if let Some(existing) = find_conversation_key_for_agent(agent_id, &cfg.name) {
        return Ok(existing);
    }

    // 新建档：键按 agent_id 派生，与显示名彻底解耦（改名不再产生游离档）。
    let key = format!("agent-conv-{agent_id}");
    create_group_archive_with_kind(
        &key,
        std::slice::from_ref(&cfg.id),
        cute_agent_group::GroupKind::AgentConversation,
        // 展示名保留原来的人话格式；键是内部 id，用户永远不该看到它。
        Some(format!("与 {} 的会话", cfg.name)),
    )?;
    Ok(key)
}

/// C1：编辑某 agent 的「高阶配置」——`tools` / `memory_enabled` / `memory_limit`。
/// 这三个字段 `AgentConfig` 早就有、能落盘，但此前**没有任何 UI 能改**；「编辑 Agent」对话框
/// 只管名字/描述/模型/系统提示/颜色。单聊会话 tab 的设置条调用本函数补齐这一段。
///
/// 走权威写入器：按 id `AgentStorage::load` 载真配置 → 改这三项 → `save` 落回同一 `{id}.json`。
/// 只动这三项，绝不触碰 name/model 等（那些归「编辑 Agent」，一个字段只一个入口）。
/// agent 不存在返回 Err（调用方 R-3 可见化）。
pub fn update_agent_advanced_config(
    agent_id: &str,
    tools: Vec<String>,
    memory_enabled: bool,
    memory_limit: usize,
) -> Result<(), String> {
    let mut cfg = cute_agent_group::AgentStorage::load(agent_id)
        .ok_or_else(|| "要配置的 agent 不存在".to_string())?;
    // tools 去空、去重、保序（用户可能每行一个，含空行）。
    let mut seen = std::collections::HashSet::new();
    cfg.tools = tools
        .into_iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty() && seen.insert(t.clone()))
        .collect();
    cfg.memory_enabled = memory_enabled;
    cfg.memory_limit = memory_limit;
    cfg.updated_at = chrono::Utc::now().timestamp_millis();
    cute_agent_group::AgentStorage::save(&cfg)
}

/// 读某 agent 的高阶配置，供单聊会话 tab 设置条预填（不存在返回 None）。
pub fn read_agent_advanced_config(agent_id: &str) -> Option<(Vec<String>, bool, usize)> {
    let cfg = cute_agent_group::AgentStorage::load(agent_id)?;
    Some((cfg.tools.clone(), cfg.memory_enabled, cfg.memory_limit))
}

/// 取某存档主键对应的**展示名**（A3b 单点）。
///
/// 读不到档 / 解析失败 / `display_name` 为空时回落主键本身。
/// 用途：tab 标题、事件载荷里"给人看的那一份"。寻址仍一律用主键，两者不许混用。
pub fn group_display_name(key: &str) -> String {
    match load_group_state(key) {
        ArchiveLoad::Loaded(group) => group.display_label(),
        // 主键本身已经是人话（用户手建群）时，回落它就够了；
        // 内部键（agent-conv-<uuid>）理论上不会走到这里，因为建档时必写了展示名。
        _ => key.to_string(),
    }
}

/// 按 agent 身份找出它的单聊档主键。
///
/// 两级判定，保证"能复用旧档"又不串号：
/// 1. 权威：`kind == AgentConversation` 且某成员 `agent_id` 命中（B1 之后新建的档都走这条）；
/// 2. 旧档兜底：`kind == AgentConversation` 且**恰好 1 名成员**且成员名等于该 agent 当前名。
///    这只在 B1 之前写的档上生效；之所以敢用名字兜底，是因为 `kind` 已经是权威标记，
///    名字只用来在"同一份单聊档 + 无 id"的窄场景里做二次确认。
///
/// 找不到返回 `None`（调用方新建按 id 派生的档）。
/// B1 级联（删除 agent）：清掉该 agent 在**所有工作群存档里留下的成员**（幽灵成员），
/// 并删掉它专属的单聊群存档（`agent-conv-<id>`，A4 主键）。
///
/// 为什么必须做：删掉 agent 后，它曾加入的工作群里还留着 `member.agent_id` 指向
/// 一个已不存在的 agent —— 这就是审计里"1 个 group 带着 1 个零 agent 的 `qa` 成员"
/// 的现场。右栏群列表按 kind 扫存档，幽灵成员会让群头像/计数失真；单聊档则会变成
/// 右栏按 kind 过滤掉、左栏又没了入口的"游离档"，永远删不掉。
///
/// 全程按 `agent_id` 精确匹配，**绝不用 agent 名字串去猜删**，否则会误删同名/旧档。
/// 每个存档独立处理，一处坏档不连累其他；返回被改动的存档数（含被删的单聊档）。
pub fn purge_agent_from_all_archives(agent_id: &str) -> usize {
    let now = now_ms();
    let dir = groups_dir();
    let mut changed = 0usize;
    let mut conv_key: Option<String> = None;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let content = match std::fs::read_to_string(&path) {
                Ok(c) => c,
                Err(_) => continue,
            };
            let mut group = match AgentGroup::from_archive_json(&content) {
                Some(g) => g,
                None => continue,
            };
            if group.kind == cute_agent_group::GroupKind::AgentConversation {
                // 单聊档本身是为这个 agent 建的：整档删除（不在这类档里留成员）。
                if group
                    .members
                    .values()
                    .any(|m| m.agent_id.as_deref() == Some(agent_id))
                {
                    conv_key = Some(group.name.clone());
                }
                continue;
            }
            // 工作群：摘掉指向该 agent 的成员（幽灵成员）。
            if group.remove_members_of_agent(agent_id, now) > 0
                && save_group_state_to(&path, &group).is_ok()
            {
                changed += 1;
            }
        }
    }
    if let Some(key) = conv_key {
        // 删的是人话主键的同一文件：delete_group_archive 走 group_state_path 重新派生路径。
        let _ = delete_group_archive(&key);
        changed += 1;
    }
    changed
}

/// B1 级联（改名 agent）：把**所有存档里以该 agent 为成员的身份**一并改回新名字，
/// 并改它专属单聊档的展示名（`与 {新名} 的会话`）。
///
/// 否则群里还显示旧名、单聊档 tab 标题也是旧名，用户改了名却"哪儿都没变"。
/// 同样按 `agent_id` 精确匹配；历史脏成员（无 `agent_id` 字段）不动，避免误改同名他人。
/// 返回被改动的存档数。
pub fn rename_agent_everywhere(agent_id: &str, new_name: &str) -> usize {
    let now = now_ms();
    let dir = groups_dir();
    let mut changed = 0usize;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let content = match std::fs::read_to_string(&path) {
                Ok(c) => c,
                Err(_) => continue,
            };
            let mut group = match AgentGroup::from_archive_json(&content) {
                Some(g) => g,
                None => continue,
            };
            let mut did = group.rename_member_of_agent(agent_id, new_name, now);
            // 单聊档：展示名跟随 agent 名（主键不变，只改 display_name）。
            if group.kind == cute_agent_group::GroupKind::AgentConversation
                && group
                    .members
                    .values()
                    .any(|m| m.agent_id.as_deref() == Some(agent_id))
            {
                let new_disp = format!("与 {new_name} 的会话");
                if group.display_name != new_disp {
                    group.display_name = new_disp;
                    group.updated_at = now;
                    did = true;
                }
            }
            if did && save_group_state_to(&path, &group).is_ok() {
                changed += 1;
            }
        }
    }
    changed
}

/// 按 agent 身份找出它的单聊档主键。
///
/// 两级判定，保证"能复用旧档"又不串号：
/// 1. 权威：`kind == AgentConversation` 且某成员 `agent_id` 命中（B1 之后新建的档都走这条）；
/// 2. 旧档兜底：`kind == AgentConversation` 且**恰好 1 名成员**且成员名等于该 agent 当前名。
///    这只在 B1 之前写的档上生效；之所以敢用名字兜底，是因为 `kind` 已经是权威标记，
///    名字只用来在"同一份单聊档 + 无 id"的窄场景里做二次确认。
///
/// 找不到返回 `None`（调用方新建按 id 派生的档）。
pub fn find_conversation_key_for_agent(agent_id: &str, agent_name: &str) -> Option<String> {
    let dir = groups_dir();
    let entries = std::fs::read_dir(&dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Some(group) = AgentGroup::from_archive_json(&content) else {
            continue;
        };
        if group.kind != cute_agent_group::GroupKind::AgentConversation {
            continue;
        }
        let matched = group
            .members
            .values()
            .any(|m| m.agent_id.as_deref() == Some(agent_id))
            || (group.members.len() == 1
                && group.members.values().next().map(|m| m.name.as_str())
                    == Some(agent_name));
        if matched {
            return Some(group.name);
        }
    }
    None
}

/// 往一个已存在的群里**加入**一个用户自建 agent（按 `agent_id` 载入真实 AgentConfig），
/// 落回同一条 name-keyed 存档。同名成员去重；群/agent 不存在报错。
/// 供群设置 UI「加成员」调用——此前加减成员只在内存、重开即丢，这里补持久化。
pub fn add_member_to_group(group_name: &str, agent_id: &str) -> Result<(), String> {
    let name = group_name.trim();
    // 「没有档」与「档坏了」必须分开报错：后者若被当成前者，调用方会新建并落盘，覆盖坏档字节。
    let mut group = match load_group_state(name) {
        ArchiveLoad::Loaded(group) => group,
        ArchiveLoad::NotFound => return Err(format!("群「{name}」不存在")),
        ArchiveLoad::Corrupt => {
            return Err(format!("群「{name}」存档已损坏，成员变更已中止（原始文件保留）"))
        }
    };
    let cfg = cute_agent_group::AgentStorage::load(agent_id)
        .ok_or_else(|| "要加入的 agent 不存在".to_string())?;
    // B1：去重按 agent_id 判定（旧存档成员无 id 时才按名兜底）。
    // 只按名判会有两个后果：重名 agent 被当成同一人；改名后同一个 agent 能被重复加进去。
    if group.has_agent_member(agent_id, &cfg.name) {
        return Err("该成员已在群里".to_string());
    }
    let now = now_ms();
    let harness = if cfg.model.trim().is_empty() {
        "claude".to_string()
    } else {
        cfg.model.clone()
    };
    group.add_worker_bound(cfg.name, harness, Some(cfg.id.clone()), now);
    // S5：成员变更是否真的落盘必须回传给调用方（群设置 UI / 协作视图），
    // 不能再"改完内存就当成功"。
    save_group_state(&group)
}

/// 把一个成员按**成员名**移出群，落回存档。群/成员不存在报错。
pub fn remove_member_from_group(group_name: &str, member_name: &str) -> Result<(), String> {
    let name = group_name.trim();
    // 「没有档」与「档坏了」必须分开报错：后者若被当成前者，调用方会新建并落盘，覆盖坏档字节。
    let mut group = match load_group_state(name) {
        ArchiveLoad::Loaded(group) => group,
        ArchiveLoad::NotFound => return Err(format!("群「{name}」不存在")),
        ArchiveLoad::Corrupt => {
            return Err(format!("群「{name}」存档已损坏，成员变更已中止（原始文件保留）"))
        }
    };
    let member = group
        .find_member_by_name(member_name)
        .cloned()
        .ok_or_else(|| "该成员不在群里".to_string())?;
    group
        .remove_worker(&member.member_id, now_ms())
        .map_err(|e| format!("移出成员失败: {e}"))?;
    // S5：成员变更是否真的落盘必须回传给调用方（群设置 UI / 协作视图），
    // 不能再"改完内存就当成功"。
    save_group_state(&group)
}

/// 后台保存通道：UI 线程只投递快照，序列化 + 原子写盘都在独立线程完成。
///
/// 此前 `save()` 直接在 `update_model` 闭包里同步写盘（整群 clone + pretty JSON + fs），
/// 每发一条消息、每个 @ 目标都要卡一次 UI。改到后台后，写作线程会把突发快照合并成
/// 一次落盘（磁盘慢时只写最新的那份），UI 不再等 I/O。
///
/// S3/S4 修掉两个会丢用户数据的设计缺陷：
/// 1. **原通道容量 8 + `try_send` 失败即 `log::warn` 丢弃** → 磁盘稍慢就永久丢一批快照，
///    而且丢的正好是最新那次改动。现改用 std 的**无界** `mpsc::channel`：投递永不失败，
///    因此不可能丢写；
///    积压由写线程按存档路径 **latest-wins 合并**压平（同群连续 100 次改动只落最后一份）。
///    （v4 计划原写"通道满则降级同步写"，但 send 在 UI 线程，降级同步写=卡 UI，自相矛盾，
///    此处以"不丢写且绝不阻塞 UI"为准，覆盖计划里那条。）
/// 2. **原合并逻辑跨群串快照**（`while let Ok(newer) = try_recv { latest = newer }`
///    不分群）→ A 群的快照被 B 群覆盖后直接不落盘。现按**存档路径**分桶。
static SAVE_TX: OnceLock<std::sync::mpsc::Sender<PendingArchiveWrite>> = OnceLock::new();

/// 把一批待写快照按**存档路径**合并：同一路径只保留最后一个。
///
/// 键必须是路径而不是群名：`group_state_path` 会把非 `[A-Za-z0-9_-]` 一律转 `_`，
/// `a b` 与 `a_b` 落到同一个文件；若按群名分桶，两个名字会各自写同一个路径、互相覆盖，
/// 等于把 sanitize 碰撞的隐患从磁盘挪进内存再演一遍。
/// 纯函数、可确定性单测（R-1：用真 `AgentGroup` 构造，不喂字面量断言）。
/// 一次待写的存档：快照 + **已在调用线程解析好的目标路径**。
///
/// 为什么路径必须随快照一起投递（而不是写线程自己 `group_state_path(name)`）——
/// 这是本轮实测抓到的真问题：测试隔离目录是 **thread-local** 的，
/// 写线程读不到它，于是 `save_debounced` 走异步通道的落盘会**越过隔离、
/// 直接写进用户真实的 `~/.cute-oss/agent_groups/`**。
/// 本轮就因此在你的数据目录里留下了一个 `probe-team.json`（已移出留证）。
///
/// 调用线程解析路径同时解决两件事：
/// 1. 测试隔离生效（TLS 在调用线程上是对的）；
/// 2. S4 的分桶键与 quarantine 闸门用的是**同一个路径值**，不再两处各推一遍。
pub struct PendingArchiveWrite {
    pub path: std::path::PathBuf,
    pub group: AgentGroup,
}

fn coalesce_snapshots(
    items: Vec<PendingArchiveWrite>,
) -> Vec<(std::path::PathBuf, AgentGroup)> {
    use std::collections::HashMap;
    // 保序：按各路径**首次出现**的顺序落盘，避免同一批里写入顺序随 HashMap 抖动。
    let mut order: Vec<std::path::PathBuf> = Vec::new();
    let mut latest: HashMap<std::path::PathBuf, AgentGroup> = HashMap::new();
    for item in items {
        let path = item.path;
        if !latest.contains_key(&path) {
            order.push(path.clone());
        }
        latest.insert(path, item.group);
    }
    order
        .into_iter()
        .filter_map(|path| latest.remove(&path).map(|group| (path, group)))
        .collect()
}

/// 在调用线程解析存档路径（测试隔离目录在此线程有效）。
fn resolve_archive_path(group: &AgentGroup) -> std::path::PathBuf {
    group_state_path(&group.name)
}

fn save_group_state_async(group: &AgentGroup) {
    let tx = SAVE_TX.get_or_init(|| {
        // 投递侧永不阻塞、永不失败；背压完全由写线程的合并承担。
        // std 的 `mpsc::channel` 本身就是无界队列（`sync_channel` 才是有界的），
        // 这里要的正是"投递永不失败"，所以用 channel，绝不阻塞 UI 线程。
        let (tx, rx) = std::sync::mpsc::channel::<PendingArchiveWrite>();
        let spawn_result = thread::Builder::new()
            .name("AgentGroupSave".into())
            .spawn(move || {
                loop {
                    // 阻塞等第一份，保证不空转；再把当下堆积的一次性吸进来合并。
                    let Ok(first) = rx.recv() else { break };
                    let mut batch = vec![first];
                    while let Ok(next) = rx.try_recv() {
                        batch.push(next);
                    }
                    // 路径来自调用线程的解析结果（见 PendingArchiveWrite 注释），
                    // 写线程绝不自行按名反推 —— 那会读不到调用方的隔离目录而写进真实数据。
                    for (path, group) in coalesce_snapshots(batch) {
                        // 写线程里无法向调用方传播，但至少不再静默 —— 失败必须留错误日志。
                        if let Err(err) = save_group_state_to(&path, &group) {
                            log::error!(
                                target: "agent_group",
                                "agent_group_async_save_failed group={} path={} err={err}",
                                group.name,
                                path.display()
                            );
                        }
                    }
                }
            });
        if let Err(err) = spawn_result {
            log::error!(target: "agent_group", "agent_group_save_thread_spawn_failed err={err}");
        }
        tx
    });

    // 路径在**本（调用）线程**解析：测试隔离目录是 thread-local 的，
    // 交给写线程反推就会读不到隔离而写进用户真实数据。
    let pending = PendingArchiveWrite {
        path: resolve_archive_path(group),
        group: group.clone(),
    };
    if let Err(err) = tx.send(pending) {
        // 只可能在写线程已退出（进程收尾）时发生；此时 Drop 的同步落盘是最后兜底。
        log::error!(target: "agent_group", "agent_group_save_send_failed err={err}");
    }
}

/// 同一份存档的**写所有权队列**（S2 写仲裁，也是 A1 活模型注册表的雏形）。
///
/// 为什么必须有：入口去重只能挡住"从 UI 再点开一次"，挡不住**恢复路径**
/// （`pane_group/mod.rs:2045 AgentGroupPane::restore` 不走 `add_tab_with_pane_layout`）——
/// 旧版本存的重复 tab 一开机就是两个实例，各自 `save_debounced` / `Drop` 按同一主键
/// 路径**全量覆盖**，互相抹掉对方的消息与成员（审计 P0-3）。
///
/// 规则：同一存档路径同时只有一个"持有者"能落盘；后来的实例只读并**打错误日志**，
/// 持有者释放时按 FIFO 把所有权交给下一个（不永久静默冻结某个 tab）。
/// 键用**路径**不用群名：sanitize 会让 `a b` 与 `a_b` 撞同一个文件。
static ARCHIVE_WRITERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Vec<usize>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// 实例全局单调编号。
///
/// **不能**用「该路径队列的当前长度」当编号：队首释放后队列会收缩，
/// 例如 `[0]` → 新实例拿 1 → 0 释放剩 `[1]` → 再一个新实例又算出 `len()==1`，
/// 于是两个实例同为 1，`is_archive_writer` 对两者都返回真 → **双双落盘**，
/// 等于把这条仲裁正要防的互写原样放回来。编号必须全局唯一、永不复用。
static NEXT_WRITER_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 领取存档写所有权：返回本实例的全局编号，**该路径队首**才持有写权。
fn claim_archive_writer(path: &std::path::Path) -> usize {
    let id = NEXT_WRITER_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut guard = match ARCHIVE_WRITERS.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.entry(path.to_path_buf()).or_default().push(id);
    id
}

/// 释放写所有权并把队列头交给下一个等待者。返回是否已有新的持有者。
fn release_archive_writer(path: &std::path::Path, index: usize) -> bool {
    let mut guard = match ARCHIVE_WRITERS.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(queue) = guard.get_mut(path) {
        if let Some(pos) = queue.iter().position(|i| *i == index) {
            queue.remove(pos);
        }
        if queue.is_empty() {
            guard.remove(path);
            return false;
        }
        // 队列头换了人：由下一个实例负责落盘。
        log::info!(
            target: "agent_group",
            "agent_group_write_ownership_transferred path={} remaining={}",
            path.display(),
            queue.len()
        );
        true
    } else {
        false
    }
}

/// 是否本实例持有该存档的写所有权（队首）。
fn is_archive_writer(path: &std::path::Path, index: usize) -> bool {
    let guard = match ARCHIVE_WRITERS.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.get(path).map(|q| q.first() == Some(&index)).unwrap_or(false)
}

/// 供测试与诊断：当前登记在册的存档路径数量。
#[cfg(test)]
pub fn archive_writer_count() -> usize {
    let guard = match ARCHIVE_WRITERS.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.len()
}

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
    /// 本实例的存档路径（S2 写仲裁的键；由主键派生，**不是**展示名）。
    archive_path: std::path::PathBuf,
    /// 本实例在 `ARCHIVE_WRITERS` 队列里的序号；只有队首才允许落盘（S2）。
    writer_index: usize,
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
        // S5：`Drop` 无法向调用方返回错误，这里只能记录；真正面向用户的失败提示
        // 由各主动操作入口（建群/改名/加减成员）的传播路径负责。
        // S2：非持有者不得刷盘（否则关一个重复 tab 就把持有者的状态覆盖掉）；
        //     但**一定要释放登记**，让等待队列里的下一个实例接手写权。
        if is_archive_writer(&self.archive_path, self.writer_index) {
            if let Err(err) = save_group_state(&self.group) {
                log::error!(
                    target: "agent_group",
                    "agent_group_drop_flush_failed group={} err={err}",
                    self.group.name
                );
            }
        } else {
            log::info!(
                target: "agent_group",
                "agent_group_drop_skip_flush_not_writer group={} waiter={}",
                self.group.name,
                self.writer_index,
            );
        }
        let _ = release_archive_writer(&self.archive_path, self.writer_index);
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

    /// 该群运行期**实际**是否 bypass（含逐群持久化 + env 覆盖的最终判定）。
    pub fn bypass_permissions(&self) -> bool {
        self.bypass_permissions
    }

    /// 用户在聊天输入框点「开启工具权限」时调用（N3）。
    ///
    /// - 写入**内存字段**（当前会话立即生效）；
    /// - 写入 `group.bypass_permissions`（持久化，重启后仍是开 / 关，不用每次重开）；
    /// - 打开时打审计（出事能回答"谁在什么时候放开哪个群"）；
    /// - 返回本次改动是否需要落盘（true=改了持久字段）。
    ///
    /// 关闭同样持久化，让"关掉"也是稳定状态而非仅本次会话。
    /// 调用方（视图）拿到 `true` 后须触发 `save`（见 agent_group_view 的开关动作）。
    pub fn set_group_bypass_permissions(&mut self, on: bool) -> bool {
        if self.group.bypass_permissions == on {
            // 持久字段没变（例如仅 env 覆盖导致运行期值不同），只同步内存镜像即可。
            self.bypass_permissions = on;
            return false;
        }
        self.group.bypass_permissions = on;
        self.group.updated_at = now_ms();
        // 重算运行期值：env 覆盖优先，否则尊重刚写入的持久字段。
        self.bypass_permissions = resolve_group_bypass(&self.group).0;
        if on {
            audit_bypass_enabled(&self.group.id, "user_toggle", now_ms());
        } else {
            log::info!(
                target: "agent_group",
                "agent_group_bypass_disabled group={} source=user_toggle",
                self.group.id
            );
        }
        true
    }

    /// F4：当前群/会话的描述（存档权威值）。
    pub fn group_description(&self) -> String {
        self.group.description.clone()
    }

    /// F4：设置群/会话描述并落盘。写入 `group.description`（存档字段，非影子），
    /// 更新 `updated_at` 让 C6 激活刷新能感知。返回是否真有变化（相同则不刷盘）。
    pub fn set_description(&mut self, text: String) -> bool {
        let trimmed = text.trim().to_string();
        if self.group.description == trimmed {
            return false;
        }
        self.group.description = trimmed;
        self.group.updated_at = now_ms();
        true
    }

    /// C1：单聊会话 tab 判定——`kind==AgentConversation` 且恰好 1 名带 `agent_id` 的成员时，
    /// 返回那个 agent 的 id（设置条据此决定要不要露 tools/memory 三件套）。
    /// 工作群（多成员 / Workgroup）返回 None —— 群里按成员编辑单个 agent 配置不属于本设置条职责，
    /// 成员配置改走侧栏「编辑 Agent」，避免一个字段两处入口漂移。
    pub fn solo_conversation_agent_id(&self) -> Option<String> {
        if self.group.kind != cute_agent_group::GroupKind::AgentConversation {
            return None;
        }
        if self.group.members.len() != 1 {
            return None;
        }
        self.group.members.values().next()?.agent_id.clone()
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

    /// 获取某成员执行历史摘要（含步数/工具次数/耗时），用于左侧卡片第三行展示。
    pub fn get_execution_summary(&self, member_id: &str) -> Option<String> {
        self.execution_history
            .get(member_id)
            .map(|h| h.summary_line())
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
        // S2 写仲裁：进入本函数即登记一个实例，取得该路径写队列里的**队首**者才有写权。
        // 路径由主键派生（与 `save_group_state` 完全同源），恢复与新建两条分支共用同一份登记。
        let archive_path = group_state_path(&group_name);
        let writer_index = claim_archive_writer(&archive_path);
        if !is_archive_writer(&archive_path, writer_index) {
            log::error!(
                target: "agent_group",
                "agent_group_duplicate_instance group={} path={} writer_id={writer_index}（本次改动只读，落盘交给持有者）",
                group_name,
                archive_path.display(),
            );
        }

        // 先尝试恢复历史聊天记录。
        // S1：`Corrupt`（有档但解不开）必须**先隔离备份**再走新建 —— 否则这里建出的空群
        // 会在 Drop/保存时按同名路径写回，把用户原本的字节不可逆覆盖掉。
        let archive = load_group_state(&group_name);
        if matches!(archive, ArchiveLoad::Corrupt) {
            quarantine_corrupt_archive(&group_state_path(&group_name));
        }
        if let ArchiveLoad::Loaded(mut group) = archive {
            // 扁平模型：不再补齐任何固定团队成员。用户删掉的成员不会在重载时长回来。
            // 只重置运行状态，避免把上次未完成的「工作中」状态带回来。
            for member in group.members.values_mut() {
                member.set_status(AgentStatus::Waiting, now);
            }
            // 启动时残留的 InProgress 任务一律标 Cancelled——进程已不在，不能假装还在跑。
            group.cancel_in_progress_tasks(now);
            let (bypass, source) = resolve_group_bypass(&group);
            if bypass {
                // 恢复的群：来源可能是该档持久化的用户开关（user_confirm_ts 未知记 0）或 env。
                audit_bypass_enabled(&group.id, source, 0);
            }
            return Self {
                group,
                input_buffer: String::new(),
                selected_recipient: String::new(),
                last_recipient: String::new(),
                max_inflight: AGENT_GROUP_DEFAULT_MAX_INFLIGHT,
                bypass_permissions: bypass,
                workspace_dir,
                session_ids: std::collections::HashMap::new(),
                pending_images: Vec::new(),
                last_spawn_ms: 0,
                last_output_at: std::collections::HashMap::new(),
                execution_history: std::collections::HashMap::new(),
                current_execution_step: std::collections::HashMap::new(),
                // S2：恢复出来的实例同样要登记进写仲裁，否则恢复路径完全游离在保护之外。
                archive_path: archive_path.clone(),
                writer_index,
            };
        }

        // 扁平模型：新建群**不含任何默认成员**。`new_with_greeting` 现在只发一条
        // 中性系统提示（"还没有成员，请添加 agent"），不预置 pm/固定团队。
        let group = AgentGroup::new_with_greeting(group_name, "claude".to_string(), None, now);

        let (bypass, source) = resolve_group_bypass(&group);
        if bypass {
            // 新建群持久化恒 false，除非 env 强制放开；这里只为审计把 env 情况记下。
            audit_bypass_enabled(&group.id, source, 0);
        }
        Self {
            group,
            input_buffer: String::new(),
            selected_recipient: String::new(),
            last_recipient: String::new(),
            max_inflight: AGENT_GROUP_DEFAULT_MAX_INFLIGHT,
            bypass_permissions: bypass,
            workspace_dir,
            session_ids: std::collections::HashMap::new(),
            pending_images: Vec::new(),
            last_spawn_ms: 0,
            last_output_at: std::collections::HashMap::new(),
            execution_history: std::collections::HashMap::new(),
            current_execution_step: std::collections::HashMap::new(),
            // S2 写仲裁登记（与 new() 开头领取的序号一致）。
            archive_path: archive_path.clone(),
            writer_index,
        }
    }

    /// 把群聊状态（成员 + 消息流）写入本地 JSON 存档。
    /// 每次消息变更后调用，保证关掉页签/重启后聊天记录还在。
    /// 使用 debounce 避免高频变更时的 clone 开销。
    pub fn save(&self) {
        // S2：只有队首持有者能落盘，避免两个实例互相全量覆盖。
        if !is_archive_writer(&self.archive_path, self.writer_index) {
            log::error!(
                target: "agent_group",
                "agent_group_save_skipped_not_writer group={} path={} waiter={}",
                self.group.name,
                self.archive_path.display(),
                self.writer_index,
            );
            return;
        }
        save_group_state_async(&self.group);
    }

    /// 延迟保存（debounce）：用于高频变更场景（如活跃群聊），
    /// 只在第一次变更时启动定时器，300ms 内多次调用只触发一次落盘。
    /// 投递一次后台落盘。
    ///
    /// S3：原先这里用 **thread_local 的 `LAST_SAVE_MS`** 做 300ms 时间节流，
    /// 窗口内直接 `return`、**没有 trailing 补写**，于是两个必然后果：
    /// 1. 一次突发里的**最后一次**改动若落在窗口内 → 永不上盘（用户看到的"改完没保存"）；
    ///    正常关页签有 `Drop` 兜底，但崩溃 / 强杀时那段改动就是丢了。
    /// 2. 节流位是**跨所有群共享**的单个时间戳 → 群 A 刚保存过，会连带压掉群 B 在窗口内的保存。
    ///
    /// 现在不再按时间丢弃任何投递：合并改由写线程按**存档路径 latest-wins**完成
    /// （见 [`coalesce_snapshots`]），同群连续 N 次改动自然只落最后一份，
    /// 既省掉重复写，又不可能丢写。方法名保留 `debounced` 以免改动 8 个调用点，
    /// 语义已变为「去重合并投递」。
    pub fn save_debounced(&self) {
        // 复用 `save()`，让 S2 的写所有权闸门只有一处判定；
        // 这里若直接投通道，闸门就会被绕过（8 个调用点全走这条路）。
        self.save();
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

    /// 追加一条系统提示到群时间线（协作停止/状态告知等非发言类消息）。
    /// 走 crate 的 `system_message`，参与 seq 分配与落盘，跟其它消息同一条流。
    pub fn push_system_message(&mut self, content: String) {
        if content.trim().is_empty() {
            return;
        }
        self.group
            .push_message(GroupMessage::system_message(content, now_ms()));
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

        // 角色定义：扁平模型不再用固定角色表。优先使用该成员（用户自建 agent）
        // 自己配置的 system_prompt；没有则给一条中性、不预设任何队友名的协作基线。
        let role_duty = match member {
            Some(m) => {
                let base = role_base_of(&m.name);
                let own = cute_agent_group::AgentStorage::load_all()
                    .into_iter()
                    .find(|a| a.name == base || a.name == m.name)
                    .map(|a| a.system_prompt)
                    .filter(|s| !s.trim().is_empty());
                own.unwrap_or_else(|| {
                    format!(
                        "你是群成员「{}」。按用户要求完成任务，能独立完成就独立完成；\
                         需要别的成员配合时直接在回复里 @ 他们的名字；\
                         有结论就说清做了什么、怎么验证，别只回「已完成」。",
                        m.name
                    )
                })
            }
            None => "成员".to_string(),
        };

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

    /// 成员的一句话职责摘要（成员列表里展示用）。扁平模型：不再有固定职责表，
    /// 直接用成员名（用户自建 agent 的名字本身就表达职责）。
    fn duty_brief(m: &cute_agent_group::GroupMember) -> String {
        m.name.clone()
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

    /// 成员的展示标题。扁平模型：成员全部由用户自由命名，标题即成员名，
    /// 不再有固定角色中文表。
    pub fn member_title(&self, member_id: &str) -> String {
        self.group
            .find_member_by_id(member_id)
            .map(|m| m.name.clone())
            .unwrap_or_default()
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

    /// 全员只读投影（`MemberRosterItem`）：侧栏 / mention 唯一数据源。
    /// 扁平模型：成员全部由用户自建、自由命名，按成员名排序，标题即名字，无固定角色表。
    pub fn roster_items(&self) -> Vec<MemberRosterItem> {
        let mut members: Vec<&cute_agent_group::GroupMember> =
            self.group.members.values().collect();
        members.sort_by(|a, b| a.name.cmp(&b.name));
        members
            .into_iter()
            .map(|m| MemberRosterItem::from_member(m, m.name.clone()))
            .collect()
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

        // 协调者别名：仅在群确有有效协调者时生效（扁平新建群 coordinator_id 为空 → 跳过，
        // 绝不把消息路由到空成员）。
        if mention == "pm" || mention == "协调者" || mention.eq_ignore_ascii_case("coordinator") {
            if let Some(c) = self.group.coordinator() {
                return Some(c.member_id.clone());
            }
            return None;
        }

        // 1) 精确实例名（带数字后缀，如 `alice-2`）：命中群里实际存在该名的成员。
        if role_base_of(mention) != mention {
            if let Some(m) = self.group.find_member_by_name(mention) {
                return Some(m.member_id.clone());
            }
            // 带后缀却是幽灵名（已 DESPAWN）→ None，绝不静默命中同 base 的其他副本。
            return None;
        }

        // 2) base 名（无数字后缀）：在同 base 的 live worker 里选「闲置最小编号」；
        //    全忙则回落「任意最小编号」保证用户 @ 必达（ADR §11.3）。扁平模型按真实
        //    成员名分组，不再有固定角色中文表。base 无副本时，选择即命中该唯一实例。
        if let Some(id) = self
            .select_idle_for_base(mention)
            .or_else(|| self.select_any_for_base(mention))
        {
            return Some(id);
        }

        // 3) 成员名精确匹配（覆盖协调者等非 worker 角色、或 base 分组漏掉的情况）。
        if let Some(m) = self.group.find_member_by_name(mention) {
            return Some(m.member_id.clone());
        }

        // 4) 对实际成员名做双向最长前缀模糊匹配（@alice 帮我看下 → alice）。
        let mut best: Option<(usize, String)> = None;
        for m in self.group.members.values() {
            let alias = m.name.as_str();
            let alias_len = alias.chars().count();
            if alias_len < 2 {
                continue;
            }
            let hit = mention.starts_with(alias) || alias.starts_with(mention);
            if hit && best.as_ref().map_or(true, |(l, _)| alias_len > *l) {
                best = Some((alias_len, m.member_id.clone()));
            }
        }
        best.map(|(_, id)| id)
    }

    /// 历史遗留 API：扁平模型不再维护固定角色 base 表，任意 mention 一律返回 None，
    /// 成员匹配全部走 `resolve_recipient` 的"实际成员名"路径。
    fn mention_to_role_base(&self, _mention: &str) -> Option<&'static str> {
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

    /// 所有可被 @ 的名字（消息里高亮 @ 标签用）。扁平模型：只列实际成员名，
    /// 不再追加固定角色中文标题或 pm/协调者 别名。按长度降序便于最长匹配。
    pub fn mention_aliases(&self) -> Vec<String> {
        let mut aliases: Vec<String> = self
            .group
            .members
            .values()
            .map(|m| m.name.clone())
            .collect();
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

    /// 把一个**已存在的用户自建 agent** 按 id 加入本群（活模型）。
    ///
    /// 与独立存档版 `add_member_to_group` 的区别：那个在「群未打开」时直接改存档；
    /// 本方法改的是当前打开的 `self.group`，落库由调用方 `save_debounced()` 完成，
    /// 避免活模型与存档分叉。按成员名去重；harness 取该 agent 的 model（空则 "claude"）。
    pub fn add_existing_agent(&mut self, agent_id: &str) -> Result<(), String> {
        let cfg = cute_agent_group::AgentStorage::load(agent_id)
            .ok_or_else(|| "要加入的 agent 不存在".to_string())?;
        // B1：去重优先按 agent_id（无 id 的历史成员才按名兜底）。
        if self.group.has_agent_member(&cfg.id, &cfg.name) {
            return Err("该成员已在群里".to_string());
        }
        let harness = if cfg.model.trim().is_empty() {
            "claude".to_string()
        } else {
            cfg.model.clone()
        };
        self.group
            .add_worker_bound(cfg.name, harness, Some(cfg.id.clone()), now_ms());
        Ok(())
    }

    /// 按成员名把成员移出本群（活模型）。协调者不可移出；成员不存在报错。
    /// 落库同样由调用方 `save_debounced()` 完成。
    pub fn remove_member_by_name(&mut self, member_name: &str) -> Result<(), String> {
        let member = self
            .group
            .find_member_by_name(member_name)
            .cloned()
            .ok_or_else(|| "该成员不在群里".to_string())?;
        self.group
            .remove_worker(&member.member_id, now_ms())
            .map_err(|e| format!("移出成员失败: {e}"))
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
        // 1) 扁平模型：成员名由用户自由命名，不再有"只能 ∈ 固定角色表"的限制（原 §11.2）。
        //    仅要求名字非空。
        if role_base.trim().is_empty() {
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
        // next_instance_name 有两类拒绝：①空 base / 保留名（coordinator/pm）→ UnknownRole；
        // ②同 role 副本触顶 → RoleCapReached。分别映射，禁止一律报触顶（诚实错误码）。
        let new_name = match next_instance_name(role_base, existing.iter().copied()) {
            Ok(name) => name,
            Err("role_replica_cap_reached") => return Err(SpawnError::RoleCapReached),
            Err(_) => return Err(SpawnError::UnknownRole),
        };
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
    /// role_base 为空（扁平模型已放开固定角色表，仅拒绝空名）。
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
    /// 断言失败。每个测试一个独立子目录。
    ///
    /// A0-1 之后**只有一处覆盖**：crate 的线程本地测试根。app 侧原先另设的
    /// `TEST_STATE_DIR` 已删除——它会让「写档的根」和「右栏扫列表的根」分叉。
    /// 线程本地而非进程级 env：并行测试互不踩，且 `set_var` 会破坏
    /// 「建群落库后按名读回」这类跨调用断言。
    fn isolated_state_dir(test_name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cute-agent-group-tests-{}/{test_name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // 唯一覆盖点：agents/、agent_groups/、conversations/ 全部落到该隔离目录，
        // 绝不写真实 ~/.cute-oss；写侧 groups_dir() 与读侧同源，天然一致。
        cute_agent_group::storage::set_test_data_dir(dir.clone());
        dir
    }

    /// A0-1 回归守卫：写侧存档路径与右栏列表扫描目录必须解析到**同一个根**。
    /// 历史上这里有两套互不相通的覆盖（app 的 TEST_STATE_DIR/env vs crate 的），
    /// 一旦设了覆盖，建出来的群在列表里永远看不见——本用例把「一根」钉死。
    #[test]
    fn write_side_and_scan_side_resolve_to_same_root() {
        let dir = isolated_state_dir("write_scan_same_root");
        create_group_archive("同一根校验", &[]).expect("建群应成功");

        // 写侧落到了隔离根下的 agent_groups/
        let expected = groups_dir().join("同一根校验.json");
        assert!(
            expected.exists(),
            "写侧存档应位于 groups_dir 下，实际期望 {expected:?}"
        );
        // 读侧（右栏扫描用的就是这个函数）必须与写侧同源
        assert_eq!(
            groups_dir(),
            dir.join("agent_groups"),
            "groups_dir 必须解析到当前覆盖根，而不是另一个默认根"
        );
        assert!(
            !cute_core::paths::data_dir()
                .join("agent_groups")
                .join("同一根校验.json")
                .exists(),
            "不得同时写进未覆盖的默认根（两根并存的特征）"
        );
    }

    /// 扁平模型测试基座：新建空群后，按给定成员名逐个建 worker（模拟「用户自建 agent」）。
    /// 取代旧「`new` 自动播种 8 人固定团队」的前置。副本路由用真实成员名（`qa`/`qa-2`），
    /// 不再有 `@测试工程师` 这类固定角色中文别名；`member_title` 即成员名本身。
    fn model_with_members(test_name: &str, members: &[&str]) -> AgentGroupModel {
        isolated_state_dir(test_name);
        let mut m = AgentGroupModel::new("dev-team".into());
        for name in members {
            m.group
                .add_worker((*name).to_string(), "claude".into(), 0);
        }
        m
    }

    #[test]
    fn new_group_has_no_default_members() {
        isolated_state_dir("new_group_has_no_default_members");
        let m = AgentGroupModel::new("dev-team".into());
        // 扁平模型：新建群不预置任何默认 agent（无 pm、无固定团队）。
        assert_eq!(m.group.members.len(), 0);
        assert!(m.group.coordinator().is_none());
        assert!(!m.group.coordinator_id.contains("pm"));
        // 也没有"已就位开发团队"这类系统消息预置。
        assert!(
            !m.group
                .messages
                .iter()
                .any(|msg| msg.content.contains("已就位开发团队")),
            "不应有固定团队系统消息"
        );
    }

    // ===== Stage C：建群「按群名为唯一键」落库 ↔ 运行期按名载入 打通 =====
    //
    // 隔离目录走 thread-local（`isolated_state_dir`→`TEST_STATE_DIR`），并行跑互不干扰，
    // 「建群落库 → 按名读回 → 删」这类跨调用断言不再被别的测试的 env 改写踩到。

    /// 建群落库后，运行期 `new(同群名)` 能从同一条 name-keyed 存档带出群（不再 id/name 分叉）。
    #[test]
    fn create_group_archive_roundtrips_by_name() {
        isolated_state_dir("create_group_archive_roundtrips_by_name");
        // 空成员建群（成员载入依赖真实 AgentStorage，另测；这里验证键/形状打通）。
        create_group_archive("我的项目群", &[]).expect("建群应成功");
        // 运行期按同一群名应能恢复出这个群（空、扁平、无协调者）。
        let m = AgentGroupModel::new("我的项目群".into());
        assert_eq!(m.group.name, "我的项目群");
        assert_eq!(m.group.members.len(), 0);
        assert!(m.group.coordinator().is_none());
    }

    /// 同名群不覆盖（返回 Err），空名被拒。
    #[test]
    fn create_group_archive_rejects_dup_and_empty_name() {
        isolated_state_dir("create_group_archive_rejects_dup_and_empty_name");
        create_group_archive("dup", &[]).unwrap();
        assert!(create_group_archive("dup", &[]).is_err(), "同名应拒绝，不静默覆盖");
        assert!(create_group_archive("   ", &[]).is_err(), "空名应拒绝");
    }

    /// 删除后按名重建为全新群（存档键随群名走，删干净）。
    #[test]
    fn delete_group_archive_removes_by_name() {
        isolated_state_dir("delete_group_archive_removes_by_name");
        create_group_archive("todelete", &[]).unwrap();
        assert!(AgentGroupModel::new("todelete".into()).group.members.is_empty());
        delete_group_archive("todelete").unwrap();
        // 删掉后可重新建同名（证明存档确实没了）。
        assert!(create_group_archive("todelete", &[]).is_ok());
    }

    /// A3 新契约：改名**只改展示名**，主键与存档文件都不动。
    /// 这条守的是被有意替换掉的旧行为——以前改名会迁文件，于是"活模型仍持旧名 +
    /// `Drop` 按名写回"让已改名/已删除的档复活；主键不可变后引用方无需同步（P0-2 根除）。
    #[test]
    fn rename_changes_display_name_only_key_and_file_stay() {
        isolated_state_dir("rename_display_only");
        create_group_archive("alpha", &[]).unwrap();
        let old_path = group_state_path("alpha");
        let new_path = group_state_path("beta");

        rename_group_archive("alpha", " 贝塔 ").expect("改名应成功");

        assert!(old_path.exists(), "主键文件必须原地保留（不得迁走）");
        assert!(!new_path.exists(), "不得因为改名产生第二个存档文件");
        let group = match load_group_state("alpha") {
            ArchiveLoad::Loaded(g) => g,
            _ => panic!("改名后按主键必须仍可加载"),
        };
        assert_eq!(group.name, "alpha", "主键不可变");
        assert_eq!(group.display_name, "贝塔", "新名应写入 display_name");
        assert_eq!(group.display_label(), "贝塔", "展示入口须返回 display_name");
    }

    /// A3 边界：空展示名 / 空主键 / 源群不存在 拒绝；**展示名允许重复**
    /// （唯一性属于主键，旧"目标名已存在"分支必须消失，否则撞名就没法改名）；同名 no-op。
    #[test]
    fn rename_rejects_bad_input_but_allows_duplicate_display_names() {
        isolated_state_dir("rename_boundaries");
        create_group_archive("src", &[]).unwrap();
        create_group_archive("taken", &[]).unwrap();

        assert!(rename_group_archive("src", "  ").is_err(), "空展示名应拒绝");
        assert!(rename_group_archive("", "x").is_err(), "空主键应拒绝");
        assert!(rename_group_archive("ghost", "x").is_err(), "源群不存在应拒绝");
        assert!(
            rename_group_archive("src", "taken").is_ok(),
            "展示名撞车不该阻止改名：唯一性属于主键不属于展示名"
        );
        assert!(group_state_path("taken").exists(), "不得因改名动到别人的档");
        assert!(
            rename_group_archive("src", "taken").is_ok(),
            "改成当前展示名应 no-op 成功"
        );
    }

    /// 旧档兼容回落（防"改名功能一上线，所有存量群名变空白"）：
    /// 存档里没有 `display_name` 字段时，展示必须回落到主键。
    #[test]
    fn legacy_archive_without_display_name_falls_back_to_key() {
        isolated_state_dir("legacy_no_display_name");
        create_group_archive("老群", &[]).unwrap();
        let path = group_state_path("老群");
        // 模拟历史版本写出的档：抹掉 display_name（旧版本根本没这个字段）。
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        v.as_object_mut().unwrap().remove("display_name");
        std::fs::write(&path, v.to_string()).unwrap();

        let group = match load_group_state("老群") {
            ArchiveLoad::Loaded(g) => g,
            _ => panic!("旧档应仍可解析"),
        };
        assert!(
            group.display_name.is_empty(),
            "旧档缺字段应被 serde(default) 填成空串，否则这条回落测试是假的"
        );
        assert_eq!(
            group.display_label(),
            "老群",
            "display_name 为空必须回落到主键，右栏/标题不得显示空白"
        );
    }

    /// #1 单人群入口：agent 不存在必须干净报错（不 panic、不建幽灵群）。
    #[test]
    fn ensure_agent_conversation_group_rejects_unknown_agent() {
        isolated_state_dir("ensure_agent_conversation_group_rejects_unknown_agent");
        assert!(ensure_agent_conversation_group("no-such-agent-id").is_err());
    }

    /// #3 成员增删存档守卫：群不存在 / 成员不在群里 均干净报错（不 panic）。
    #[test]
    fn member_ops_reject_missing_group_and_ghost_member() {
        isolated_state_dir("member_ops_reject_missing_group_and_ghost_member");
        // 群不存在
        assert!(add_member_to_group("ghost-group", "some-agent").is_err());
        assert!(remove_member_from_group("ghost-group", "x").is_err());
        // 群存在但为空：移一个不存在的成员应报错
        create_group_archive("empty-g", &[]).unwrap();
        assert!(remove_member_from_group("empty-g", "nobody").is_err());
    }

    /// 活模型：把已存在的用户 agent 加入「当前打开的群」（add_existing_agent），
    /// 以及把成员彻底移出（remove_member_by_name）——这两个是群协作视图成员增删的后端。
    #[test]
    fn live_model_add_remove_member() {
        isolated_state_dir("live_model_add_remove_member");
        let mut a1 = cute_agent_group::AgentConfig::new("前端".to_string());
        a1.model = "claude".to_string();
        cute_agent_group::AgentStorage::save(&a1).unwrap();
        let mut a2 = cute_agent_group::AgentConfig::new("后端".to_string());
        a2.model = "codex".to_string();
        cute_agent_group::AgentStorage::save(&a2).unwrap();

        // 空群（活模型，非存档）。
        let mut m = AgentGroupModel::new("dev-team".to_string());
        assert_eq!(m.group.members.len(), 0);

        // 加入已有 agent：成员名=agent.name，harness=agent.model。
        m.add_existing_agent(&a1.id).unwrap();
        m.add_existing_agent(&a2.id).unwrap();
        let names: Vec<String> = m.group.members.values().map(|x| x.name.clone()).collect();
        assert!(names.contains(&"前端".to_string()) && names.contains(&"后端".to_string()));
        let backend = m.group.find_member_by_name("后端").unwrap();
        assert_eq!(backend.harness_type, "codex", "harness 应取 agent.model");

        // 去重：同名再加入应报错；未知 agent 报错。
        assert!(m.add_existing_agent(&a1.id).is_err());
        assert!(m.add_existing_agent("ghost-id").is_err());

        // 移出成员（按名）。
        m.remove_member_by_name("前端").unwrap();
        assert!(m.group.find_member_by_name("前端").is_none());
        assert_eq!(m.group.members.len(), 1);
        assert!(m.remove_member_by_name("不存在").is_err());
    }

    /// #1 正向链路（此前只测过错误分支）：真 agent → `ensure_agent_conversation_group`
    /// 应造出一个「与 X 的会话」单成员群，且成员名=agent.name（点 agent 即基于该 agent 开会话）。
    #[test]
    fn ensure_agent_conversation_group_yields_group_containing_that_agent() {
        isolated_state_dir("ensure_agent_conversation_group_yields_group_containing_that_agent");
        // 建一个真实 agent 落库（隔离目录，不碰 ~/.cute-oss）
        let mut agent = cute_agent_group::AgentConfig::new("翻译官".to_string());
        agent.model = "claude".to_string();
        cute_agent_group::AgentStorage::save(&agent).unwrap();

        // 返回的是**存档主键**（内部键 `agent-conv-<uuid>`），不是人话显示名。
        // 显示名已拆出来走 `group_display_name`，这里断言两件事：
        //  1) 主键按 agent_id 派生，与重名/改名解耦（不会串号、不产生游离档）；
        //  2) 用户可见的"那个人话名字"由解析器给出，且等于 "与 翻译官 的会话"。
        let key = ensure_agent_conversation_group(&agent.id).expect("应能建单人群");
        assert_eq!(key, format!("agent-conv-{}", agent.id), "主键必须按 agent_id 派生");
        assert_eq!(group_display_name(&key), "与 翻译官 的会话", "展示名必须人话、且含 agent 名");

        // 存档应真实存在、可运行期读回、且恰含该 agent 一个成员
        let m = AgentGroupModel::new(key.clone());
        assert_eq!(m.group.members.len(), 1, "会话群应恰有 1 个成员");
        let names: Vec<String> = m.group.members.values().map(|x| x.name.clone()).collect();
        assert!(names.contains(&"翻译官".to_string()), "成员必须是该 agent：{names:?}");

        // 幂等：同 agent 再点一次应复用同一群、不重复建、成员仍为 1
        let again = ensure_agent_conversation_group(&agent.id).unwrap();
        assert_eq!(again, key);
        assert_eq!(AgentGroupModel::new(again).group.members.len(), 1);
    }

    /// #3 正向链路：add_member → 存档真的多一个成员；remove_member → 少回来（群成员增删持久化）。
    #[test]
    fn add_and_remove_member_persists() {
        isolated_state_dir("add_and_remove_member_persists");
        create_group_archive("开发组", &[]).unwrap();

        let mut a1 = cute_agent_group::AgentConfig::new("前端".to_string());
        a1.model = "claude".to_string();
        let mut a2 = cute_agent_group::AgentConfig::new("后端".to_string());
        a2.model = "claude".to_string();
        cute_agent_group::AgentStorage::save(&a1).unwrap();
        cute_agent_group::AgentStorage::save(&a2).unwrap();

        add_member_to_group("开发组", &a1.id).unwrap();
        add_member_to_group("开发组", &a2.id).unwrap();
        assert_eq!(AgentGroupModel::new("开发组".into()).group.members.len(), 2);

        // 重复加同一成员应被拒（去重）
        assert!(add_member_to_group("开发组", &a1.id).is_err());

        remove_member_from_group("开发组", "前端").unwrap();
        let after: Vec<String> = AgentGroupModel::new("开发组".into())
            .group
            .members
            .values()
            .map(|m| m.name.clone())
            .collect();
        assert_eq!(after, vec!["后端".to_string()], "移成员后应只剩后端：{after:?}");
    }

    // ===== 协作 relay 回归守卫（扁平无协调者：路由数据源绝不能漏出幽灵 ""） =====

    /// 空群：`ordered_member_ids()` 必须为空，不能返回 `[""]`（旧 bug 把空 coordinator_id
    /// 当默认收件人 → 派发到不存在的成员 ""，无任何 agent 应答）。
    #[test]
    fn ordered_member_ids_empty_group_has_no_phantom() {
        isolated_state_dir("ordered_member_ids_empty_group_has_no_phantom");
        let m = AgentGroupModel::new("dev-team".into());
        let ids = m.ordered_member_ids();
        assert!(ids.is_empty(), "空群收件人必须为空，实际 {ids:?}");
        assert!(!ids.contains(&String::new()), "绝不能含幽灵空串 id");
    }

    /// 有成员：`ordered_member_ids()` 恰为全部真实成员，无 coordinator/空串掺入。
    #[test]
    fn ordered_member_ids_are_all_real_members() {
        let m = model_with_members("ordered_member_ids_are_all_real_members", &["alice", "bob"]);
        let ids = m.ordered_member_ids();
        assert_eq!(ids.len(), 2, "两个成员应都作为收件人（无@广播全体数据源）");
        assert!(!ids.contains(&String::new()));
        for id in &ids {
            assert!(m.group.find_member_by_id(id).is_some(), "收件人必须是真实成员");
        }
    }

    /// 无 @ 数据源契约：`resolve_recipient("")` 必为 None（不得静默命中某成员）。
    #[test]
    fn resolve_recipient_empty_never_hits_phantom() {
        let m = model_with_members("resolve_recipient_empty_never_hits_phantom", &["alice"]);
        assert!(m.resolve_recipient("").is_none());
        assert!(m.resolve_recipient("   ").is_none());
    }

    #[test]
    fn member_title_maps_roles() {
        isolated_state_dir("member_title_maps_roles");
        let m = AgentGroupModel::new("dev-team".into());
        // 扁平模型：成员全部用户自建、自由命名，member_title 即成员名本身。
        // 新建群不含任何默认成员，标题回落为空串；新增成员后标题等于其名。
        assert_eq!(m.member_title("nonexistent"), "");
        let mut m = m;
        let alice_id = m.group.add_worker("alice".into(), "claude".into(), 0);
        assert_eq!(m.member_title(&alice_id), "alice");
    }

    #[test]
    fn prompt_includes_role_and_message() {
        isolated_state_dir("prompt_includes_role_and_message");
        let mut m = AgentGroupModel::new("dev-team".into());
        // 扁平模型：没有默认成员，先自建一个 agent 再验证提示词。
        let backend = m.group.add_worker("backend".into(), "claude".into(), 0);
        let prompt = m.build_agent_prompt(&backend, "实现一个登录接口");
        // 极简提示词契约：含成员名、群成员列表、用户最新消息、以该成员身份回复的收尾。
        assert!(prompt.contains("backend"), "提示词应包含成员名");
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
    /// 成员提示词极简契约（扁平模型）：含成员名、群成员、用户消息，
    /// 不再堆叠旧版硬约束话术。扁平新建群无协调者，改测普通成员。
    #[test]
    fn member_prompt_is_minimal() {
        let mut m = model_with_members("member_prompt_is_minimal", &["alice"]);
        let alice = m.group.find_member_by_name("alice").unwrap().member_id.clone();
        let prompt = m.build_agent_prompt(&alice, "做个登录页并测一下");
        assert!(prompt.contains("alice"), "提示词应含成员名");
        assert!(prompt.contains("群成员"), "提示词应列出群成员");
        assert!(prompt.contains("做个登录页并测一下"), "提示词应含用户消息");
        // 不应再出现旧的硬约束话术（重构后已删除）。
        assert!(!prompt.contains("你是团队大脑，不是传话筒"));
        assert!(!prompt.contains("禁止偷懒 @all"));
    }

    #[test]
    fn mention_routes_to_named_worker() {
        let mut m = model_with_members("mention_routes_to_named_worker", &["frontend"]);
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
    // 扁平模型：新建群无内置协调者，默认 recipient 为空。路由契约：
    //   - 无 @ 且未选中成员 → recipient 保持为空（绝不静默扇出全员）。
    //   - @all → 不解析成任何单个成员（resolve_recipient 返回 None，扇出归 view 层）。

    /// TC-01（扁平）：无 @ 且未选中成员时，last_recipient 为空，不扇出任何成员。
    #[test]
    fn no_mention_routes_to_none_not_broadcast() {
        let mut m = model_with_members("no_mention_routes_to_none_not_broadcast", &["alice", "bob"]);
        m.selected_recipient = String::new();
        m.input_buffer = "大家帮我看看这个登录需求".to_string();
        assert!(m.send_user_message());
        assert!(
            m.last_recipient.is_empty(),
            "无 @ 且未选中成员时 recipient 必须为空，禁止静默扇出全员"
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

    /// TC-03（ADR §6.4-1 前缀匹配）：@+长串 token（比真实成员名更长）仍能命中，
    /// 不能静默回退。覆盖 `@frontend帮我改` → frontend。扁平模型按真实成员名匹配，
    /// 不再有固定中文角色标题。
    #[test]
    fn resolve_recipient_long_token_prefix_match() {
        let mut m = model_with_members("resolve_recipient_long_token_prefix_match", &["frontend"]);
        let frontend = m
            .group
            .find_member_by_name("frontend")
            .unwrap()
            .member_id
            .clone();
        assert_eq!(
            m.resolve_recipient("frontend帮我改个按钮"),
            Some(frontend.clone()),
            "超长 token 应按成员名前缀最长匹配落到对应成员"
        );
        // 精确成员名同样命中
        assert_eq!(m.resolve_recipient("frontend"), Some(frontend));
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

    /// TC-03：消息里 @all 时，model 层无法解析到具体成员，回退到默认 recipient。
    /// 真正的扇出由 view 层根据 parse_mentions 含 "all" 自行处理。
    #[test]
    fn at_all_falls_back_to_default_recipient_in_model() {
        let mut m = model_with_members("at_all_falls_back_to_default_recipient_in_model", &["alice"]);
        let alice = m.group.find_member_by_name("alice").unwrap().member_id.clone();
        // 选中 alice 为默认收件人；@all 未解析到具体成员 → 回落到 selected_recipient，
        // 而不是广播给（不存在的）协调者。
        m.selected_recipient = alice.clone();
        m.input_buffer = "@all 每个人汇报进度".to_string();
        assert!(m.send_user_message());
        assert_eq!(
            m.last_recipient, alice,
            "@all 未解析到具体成员时回落默认 recipient；扇出由 view 层处理"
        );
    }

    // ---- §11：副本回落（skills_for_name 是纯 role_base_of 查表，app 接线钉住）----

    #[test]
    fn replica_skills_fall_back_to_role_base() {
        let mut m = model_with_members("replica_skills_fall_back_to_role_base", &["qa"]);
        // 手动加副本验证回落（spawn 入口另测）。
        m.add_worker("qa-2".into(), "claude".into());
        let qa2_id = m
            .group
            .find_member_by_name("qa-2")
            .unwrap()
            .member_id
            .clone();
        // 扁平模型：标题即成员名本身，不再有固定中文角色表。
        assert_eq!(m.member_title(&qa2_id), "qa-2");
        // 但技能提示仍按 role_base 归组，副本不得零技能。
        assert_eq!(skills_for_name("qa-2"), skills_for_name("qa"));
        assert!(!skills_for_name("qa-2").is_empty(), "副本不得零技能");

        m.add_worker("product-manager-2".into(), "claude".into());
        let pm2 = m
            .group
            .find_member_by_name("product-manager-2")
            .unwrap()
            .member_id
            .clone();
        assert_eq!(m.member_title(&pm2), "product-manager-2");
        // 提示词按成员名与群成员生成，绝不落到空壳 worker 标题。
        let prompt = m.build_agent_prompt(&pm2, "补一条验收");
        assert!(
            prompt.contains("product-manager-2"),
            "副本提示词必须含其成员名，不能空壳"
        );
        assert!(
            !prompt.contains("执行者（worker）"),
            "副本不得落到空壳 worker 标题"
        );
    }

    // ---- §11 同角色扩编：spawn/despawn/route（CP-SCALE-1~15）----
    // 扁平模型：先由用户自建基底成员（如 `qa`），SPAWN 再在其上扩副本（`qa-2`/`qa-3`）。
    // 空群直接 SPAWN 只会产出基底本身（next_instance_name(base, []) == base）。
    // 验收锚点：命名递增、角色上限、群上限、闲置路由、全忙不自动 SPAWN、
    // DESPAWN 拒绝（Working/在途）、触顶文案拆 role/group、session 按 member_id。

    /// CP-SCALE-1/2：已有基底 `qa`，SPAWN 从 -2 起递增。
    #[test]
    fn spawn_generates_next_instance_name() {
        let mut m = model_with_members("spawn_generates_next_instance_name", &["qa"]);
        assert_eq!(m.spawn_worker("qa").unwrap(), "qa-2");
        assert_eq!(m.spawn_worker("qa").unwrap(), "qa-3");
    }

    /// 空群直接 SPAWN：扁平模型下先落基底本身（自由命名，不必先有副本槽）。
    #[test]
    fn spawn_on_empty_group_creates_base_instance() {
        isolated_state_dir("spawn_on_empty_group_creates_base_instance");
        let mut m = AgentGroupModel::new("dev-team".into());
        assert_eq!(m.spawn_worker("qa").unwrap(), "qa");
        assert_eq!(m.spawn_worker("qa").unwrap(), "qa-2");
    }

    /// 边界点①：连点「新建副本」只弹一个实例——UI 入口 800ms 冷却窗内第二次静默拒绝
    /// （返回 None、不上时间线），原语 spawn_worker 不受影响（SPAWN: 消息路径合法连续扩编）。
    #[test]
    fn spawn_with_feedback_debounces_double_click() {
        let mut m = model_with_members("spawn_with_feedback_debounces_double_click", &["qa"]);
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

    /// CP-SCALE-3/6a：同 role 触顶（≤3 含基底）→ Err，文案拆 role。
    #[test]
    fn spawn_role_cap_returns_role_blocked_message() {
        let mut m = model_with_members("spawn_role_cap_returns_role_blocked_message", &["qa"]);
        m.spawn_worker("qa").unwrap(); // qa-2
        m.spawn_worker("qa").unwrap(); // qa-3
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

    /// CP-SCALE-6b：群总成员触顶（`MAX_GROUP_MEMBERS`）→ Err，文案拆 group。
    #[test]
    fn spawn_group_cap_returns_group_blocked_message() {
        let mut m = model_with_members("spawn_group_cap_returns_group_blocked_message", &["qa"]);
        // 逐 role 拉副本直到群满：先灌满 qa（基底 + 2 副本 = 3），再灌其他基底。
        m.spawn_worker("qa").unwrap(); // qa-2
        m.spawn_worker("qa").unwrap(); // qa-3
        let extras = ["devops", "design", "writer", "review", "ops", "test2"];
        'outer: for base in extras {
            m.spawn_worker(base).unwrap(); // 基底
            for _ in 0..2 {
                if m.group.members.len() >= MAX_GROUP_MEMBERS {
                    break 'outer;
                }
                let _ = m.spawn_worker(base);
            }
            if m.group.members.len() >= MAX_GROUP_MEMBERS {
                break 'outer;
            }
        }
        assert!(m.group.members.len() >= MAX_GROUP_MEMBERS, "群应已灌满");
        // 满员后再 spawn 任一 role → GroupCapReached。
        let err = m.spawn_worker("overflow").unwrap_err();
        assert_eq!(err, SpawnError::GroupCapReached);
        let msg = err.blocked_message("overflow");
        assert!(
            msg.contains("扩编触顶:group"),
            "触顶文案必须拆 group：{msg}"
        );
    }

    /// CP-SCALE-7：扩编不触碰 max_inflight（两套闸门独立）。
    /// 探针（plan v4 §9-1，非长期用例）：派工把成员置 Working 后，存档里到底是什么？
    /// 决定 S6 走「显式落盘」还是「只活在内存、UI 经活模型注册表读」。
    #[test]
    fn probe_working_status_persistence_reality() {
        isolated_state_dir("probe_working_status_persistence_reality");
        let persisted;
        {
            let mut m = AgentGroupModel::new("probe-team".into());
            let qa = m.group.add_worker("qa".into(), "claude".into(), 0);
            let task = m.open_task_for(&qa, "看一下登录模块".into());
            println!("PROBE open_task_for 返回: {task:?}");
            println!(
                "PROBE 派工后内存态: member={:?} task_count={}",
                m.group.members.values().map(|x| (&x.name, x.status.clone())).collect::<Vec<_>>(),
                m.group.active_tasks.len(),
            );
            m.save_debounced();
        } // Drop → save_group_state 同步落盘
        let g = match load_group_state("probe-team") {
            ArchiveLoad::Loaded(g) => g,
            _ => panic!("存档应存在且可解析"),
        };
        persisted = (
            g.members.values().map(|x| (x.name.clone(), x.status.clone())).collect::<Vec<_>>(),
            g.active_tasks.iter().map(|t| (t.worker_id.clone(), t.status.clone())).collect::<Vec<_>>(),
        );
        println!("PROBE 落盘后读回 member 状态: {:?}", persisted.0);
        println!("PROBE 落盘后读回 active_tasks: {:?}", persisted.1);
        assert!(
            persisted.0.iter().any(|(_, s)| *s == AgentStatus::Working),
            "PROBE 结论：Working 是否进档（失败=Working 不落盘，S6 必须走活模型投影）"
        );
    }

    /// S1 回归守卫①：坏档必须先被挪走备份，**不能**被一次普通的"打开→关闭"覆盖。
    /// 原实现在这里把"有档但解不开"和"没有档"都当 None → 建空群 → `Drop` 无条件写回，
    /// 用户数据不可逆消失。本用例走的是真实链路（`AgentGroupModel::new` + Drop）。
    #[test]
    fn corrupt_archive_is_backed_up_instead_of_overwritten() {
        isolated_state_dir("corrupt_archive_backed_up");
        let name = "坏档群";
        let path = group_state_path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // 真实生产可能遇到的坏档形态：半截 JSON（掉电/kill -9 时 tmp 未 rename 完成之类）。
        // 用 String 转字节：b"…" 字节串字面量不允许非 ASCII。
        let original = "{\"name\":\"坏档群\",\"members\":{\"a\":{\"member_id\"".to_string().into_bytes();
        std::fs::write(&path, &original).unwrap();

        // 走真实打开路径；离开作用域触发 Drop（以前就是这一步毁档）。
        drop(AgentGroupModel::new(name.into()));

        assert!(
            !is_quarantined(&path),
            "备份成功就不该把路径长期禁写"
        );
        let dir = path.parent().unwrap();
        let backups: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(&format!("{name}.json.corrupt-"))
            })
            .collect();
        assert_eq!(
            backups.len(),
            1,
            "坏档应被原样保留为恰好一份 .corrupt-<ts> 备份"
        );
        assert_eq!(
            std::fs::read(&backups[0].path()).unwrap(),
            original,
            "备份必须逐字节等于原档，否则等于换了个地方毁档"
        );
    }

    /// S1 回归守卫②：备份挪不动（权限/只读卷）时必须**禁止写回**，
    /// 而不是"先覆盖了再说"。这是闸门本身，与上一条互补。
    #[test]
    fn quarantined_archive_path_refuses_write() {
        isolated_state_dir("quarantined_refuses_write");
        let name = "禁写群";
        let path = group_state_path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = b"not-json-at-all".to_vec();
        std::fs::write(&path, &original).unwrap();

        mark_quarantined(&path);
        // 模拟任何一次落盘（建群/发消息/关 tab 都走这里）。
        // S5 之后写盘结果可见：这里必须断言"被拒绝"，而不是只看文件没变。
        let result = save_group_state(&AgentGroup::new(
            name.into(),
            "claude".into(),
            None,
            now_ms(),
        ));
        assert!(
            result.is_err(),
            "闸门必须让调用方拿得到失败，而不是静默 Ok：{result:?}"
        );

        assert!(path.exists(), "禁写不应删除原档");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            original,
            "被闸门拦住的写盘必须一个字节都不动"
        );
    }

    /// S4 回归守卫：一批待写快照必须按**存档路径**各自保留最新，绝不能"最后一个通吃"。
    /// 原实现 `while let Ok(newer) = try_recv { latest = newer }` 不分群：
    /// A 群快照被 B 群覆盖后，A 群这一批改动**永久不落盘**。
    #[test]
    fn coalesce_keeps_latest_snapshot_per_group() {
        let mk = |name: &str, marks: &[&str]| -> AgentGroup {
            let mut g = AgentGroup::new(name.to_string(), "claude".to_string(), None, 1);
            // 时间戳逐条 +10s，避开 push_broadcast 的 5s 同名去重闸口。
            for (i, m) in marks.iter().enumerate() {
                g.push_message(GroupMessage::user_message(
                    (*m).to_string(),
                    String::new(),
                    (1000 + i as u64 * 10_000) as u64,
                ));
            }
            g
        };

        // 路径一律经 `resolve_archive_path`（与生产入队同一函数），
        // 这样测的确实是"按路径分桶"，而不是按名字分桶的巧合。
        let pending = |g: AgentGroup| PendingArchiveWrite {
            path: resolve_archive_path(&g),
            group: g,
        };
        let batch = vec![
            pending(mk("A", &["a1"])),
            pending(mk("B", &["b1"])),
            pending(mk("A", &["a1", "a2"])),
            pending(mk("B", &["b1", "b2", "b3"])),
            pending(mk("A", &["a1", "a2", "a3", "a4"])),
        ];
        let merged = coalesce_snapshots(batch);

        assert_eq!(merged.len(), 2, "两群各自一条，不能塌成一条");
        // 按首次出现顺序：A 先 B 后
        let names: Vec<&str> = merged.iter().map(|(_, g)| g.name.as_str()).collect();
        assert_eq!(names, vec!["A", "B"], "落盘顺序应稳定（按首次出现），不随 HashMap 抖动");
        let a = merged.iter().find(|(_, g)| g.name == "A").unwrap();
        let b = merged.iter().find(|(_, g)| g.name == "B").unwrap();
        assert_eq!(a.1.messages.len(), 4, "A 必须保留最新那份（4 条），不是中间态");
        assert_eq!(b.1.messages.len(), 3, "B 必须保留最新那份（3 条）");
        assert_eq!(
            b.1.messages.last().unwrap().content,
            "b3",
            "latest-wins 取的是同群最后一份"
        );
    }

    /// S4 关键点：合并键是**路径**而不是群名。
    /// `a b` 与 `a_b` sanitize 后是同一个文件；若按群名分桶，两条都会写同一路径、互相覆盖，
    /// 等于把 sanitize 碰撞隐患从磁盘搬进内存再演一遍。这里要求它们**塌成一条**。
    #[test]
    fn coalesce_merges_names_that_share_one_archive_path() {
        let mk = |name: &str| -> AgentGroup {
            AgentGroup::new(name.to_string(), "claude".to_string(), None, 1)
        };
        let pending = |g: AgentGroup| PendingArchiveWrite {
            path: resolve_archive_path(&g),
            group: g,
        };
        let merged = coalesce_snapshots(vec![
            pending(mk("a b")),
            pending(mk("a_b")),
            pending(mk("a b")),
        ]);
        assert_eq!(
            merged.len(),
            1,
            "同一路径的多个群名必须合并为一次写盘；实得 {:?}",
            merged.iter().map(|(_, g)| g.name.clone()).collect::<Vec<_>>()
        );
        assert_eq!(merged[0].1.name, "a b", "同路径取批次里最后一个");
    }

    #[test]
    fn coalesce_of_single_snapshot_is_passthrough() {
        let g = AgentGroup::new("solo".to_string(), "claude".to_string(), None, 1);
        let path = resolve_archive_path(&g);
        let merged = coalesce_snapshots(vec![PendingArchiveWrite { path, group: g }]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].1.name, "solo");
    }

    /// S2 写所有权仲裁回归守卫（P0-3）：同一份存档被开成两个实例时，
    /// **只有队首能落盘**，重复实例的写入必须被拒——否则两边按同一路径全量覆盖，
    /// 互相抹掉对方的消息与成员（且恢复路径会绕过入口去重，所以必须有这层）。
    ///
    /// 断言看的是**磁盘上的最终字节**，不是内部计数：这是唯一能证明"没互写"的东西。
    #[test]
    fn duplicate_instance_cannot_overwrite_the_owner_archive() {
        isolated_state_dir("duplicate_instance_cannot_overwrite");
        let name = "dup-group";
        create_group_archive(name, &[]).unwrap();
        let path = group_state_path(name);

        // 同一份存档开两个实例：第二个应当拿不到写权。
        let mut first = AgentGroupModel::new(name.into());
        let mut second = AgentGroupModel::new(name.into());
        assert!(
            is_archive_writer(&path, first.writer_index),
            "先创建的实例应是持有者"
        );
        assert!(
            !is_archive_writer(&path, second.writer_index),
            "重复实例不应是持有者"
        );

        first
            .group
            .push_message(GroupMessage::user_message("持有者的消息".into(), String::new(), 5_000));
        second.group.push_message(GroupMessage::user_message(
            "重复实例的消息".into(),
            String::new(),
            6_000,
        ));

        // 先关重复实例：它的 Drop 不得刷盘。
        drop(second);
        let after_dup_drop = std::fs::read_to_string(&path).unwrap();
        assert!(
            !after_dup_drop.contains("重复实例的消息"),
            "非持有者的 Drop 不得把存档覆盖成自己的状态"
        );

        // 再关持有者：它的最后一次改动必须落地。
        drop(first);
        let after_owner_drop = std::fs::read_to_string(&path).unwrap();
        assert!(
            after_owner_drop.contains("持有者的消息"),
            "持有者关页签时同步刷盘是最后一道兜底，不能丢"
        );

        // 队列必须腾空，下一个打开的人重新拿到写权（不能永久冻结这个群）。
        assert_eq!(archive_writer_count_registered(&path), 0, "两个实例都销毁后不应有登记残留");
        let third = AgentGroupModel::new(name.into());
        assert!(
            is_archive_writer(&path, third.writer_index),
            "持有者释放后，新实例必须能写，否则这个群永久无法保存"
        );
    }

    /// 测试辅助：某路径上还有几个实例在排队。
    #[cfg(test)]
    fn archive_writer_count_registered(path: &std::path::Path) -> usize {
        let guard = match ARCHIVE_WRITERS.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.get(path).map(|q| q.len()).unwrap_or(0)
    }

    /// S2 编号唯一性回归守卫：写队列的实例编号**必须全局唯一、不得复用**。
    ///
    /// 曾用「该路径队列长度」当编号，出现这样的撞号：`[0]` → B 拿 1 → A 释放剩 `[1]`
    /// → C 再登记又算出 `len()==1` → B 与 C 同为 1 → `is_archive_writer` 对两者都返回真
    /// → **两个实例双双落盘互相覆盖**，正是这条仲裁要防的事。
    /// 现在编号来自全局原子计数，并顺带验证 FIFO 交接。
    #[test]
    fn writer_ids_are_unique_and_ownership_transfers_fifo() {
        isolated_state_dir("writer_ids_unique");
        let name = "handoff-group";
        create_group_archive(name, &[]).unwrap();
        let path = group_state_path(name);

        let a = AgentGroupModel::new(name.into());
        let b = AgentGroupModel::new(name.into());
        assert!(is_archive_writer(&path, a.writer_index), "A 先登记应为持有者");
        assert!(!is_archive_writer(&path, b.writer_index), "B 应排队");

        // A 释放 → 写权必须交给队列里的下一个（B），不能没人写。
        drop(a);
        assert!(
            is_archive_writer(&path, b.writer_index),
            "持有者释放后应 FIFO 交接给 B，否则这个群再没人能保存"
        );

        // C 再来登记：编号不得与 B 相同（旧实现会撞号）。
        let c = AgentGroupModel::new(name.into());
        assert_ne!(
            b.writer_index, c.writer_index,
            "实例编号必须唯一，否则两个实例会同时自认持有者"
        );
        assert!(
            is_archive_writer(&path, b.writer_index),
            "C 登记后 B 仍应是持有者"
        );
        assert!(!is_archive_writer(&path, c.writer_index), "C 应排在 B 之后");

        drop(c);
        assert!(is_archive_writer(&path, b.writer_index), "C 离开不应影响 B");
        drop(b);
        assert_eq!(archive_writer_count_registered(&path), 0, "全部销毁后不应残留登记");
    }

    /// 泄漏守卫（本轮实测抓到的真问题）：**异步保存必须落在调用线程的隔离目录里**，
    /// 绝不写进用户真实 `data_dir()`。
    ///
    /// 起因：隔离目录是 thread-local，而 S4 的后台写线程原本自己按群名反推路径 →
    /// 读不到隔离 → 把测试数据 `probe-team.json` 写进了 `~/.cute-oss/agent_groups/`。
    /// 现在路径在入队前于调用线程解析并随快照投递（`PendingArchiveWrite`）。
    ///
    /// 这条用例专门走异步通道（`save()` / `save_debounced()`），并等待写线程落盘后
    /// 同时断言：隔离目录里有、真实目录里没有。
    #[test]
    fn async_save_lands_in_isolated_dir_never_in_real_data_dir() {
        let dir = isolated_state_dir("async_save_isolation");
        let name = "isolation-probe-group";
        // 前置清理：同一隔离目录若残留上次运行的同名档，会让 create 直接报"已存在"，
        // 使本用例不可重复运行（本轮就被重复 #[test] 咬到过）。
        let _ = std::fs::remove_file(group_state_path(name));
        create_group_archive(name, &[]).unwrap();

        // 真实目录里的同名文件——如果异步保存越过隔离写到这里，本用例必须失败。
        let real_path = cute_core::paths::data_dir()
            .join("agent_groups")
            .join(format!("{name}.json"));
        assert!(
            !real_path.exists(),
            "前置条件被破坏：真实数据目录里已经有这个测试档"
        );

        let mut model = AgentGroupModel::new(name.into());
        let qa = model
            .group
            .add_worker("qa".to_string(), "claude".to_string(), now_ms());
        model.open_task_for(&qa, "隔离性探测".to_string());
        // 显式走异步通道（不是 Drop 的同步兜底）。
        model.save();

        // 后台线程落盘是异步的：必须等**内容**变成本次写入，而不是等文件存在——
        // 文件早在 `create_group_archive` 时就存在了，等存在会立刻为真并读到旧内容
        // （这是我第一版用例自己的同步缺陷，不是产品缺陷）。
        let isolated_path = group_state_path(name);
        let mut flushed = false;
        let mut content = String::new();
        for _ in 0..80 {
            content = std::fs::read_to_string(&isolated_path).unwrap_or_default();
            if content.contains("隔离性探测") {
                flushed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(
            flushed,
            "异步保存应在 4 秒内把本次内容落到隔离目录 {isolated_path:?}；实得内容：{content}"
        );

        // 关键断言：真实数据目录不得被测试写入。
        assert!(
            !real_path.exists(),
            "异步保存越过测试隔离写进了用户真实数据目录：{real_path:?}"
        );

        // 收尾：避免残留档影响后续用例。
        let _ = std::fs::remove_dir_all(&dir);
        drop(model);
    }

    #[test]
    fn spawn_does_not_modify_max_inflight() {
        let mut m = model_with_members("spawn_does_not_modify_max_inflight", &["qa"]);
        let before = m.max_inflight();
        m.spawn_worker("qa").unwrap();
        assert_eq!(
            m.max_inflight(),
            before,
            "扩编不得偷抬 max_inflight（§11.6）"
        );
    }

    /// CP-SCALE-4：用户 @ 全忙角色时 resolve 必达（编号最小忙实例）；
    /// 闲置选择仍返回 None 供容量判断。绝不因查询自动 SPAWN。
    #[test]
    fn resolve_recipient_all_busy_still_reaches_no_autospawn() {
        let mut m = model_with_members("resolve_recipient_all_busy_still_reaches_no_autospawn", &["qa"]);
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
            "用户 @qa 全忙时仍必达最小编号实例"
        );
        // 成员数不应因路由查询变化（没偷偷 spawn）。
        assert_eq!(m.group.members.len(), 1);
    }

    /// CP-SCALE-13：@base 名命中「同 base 闲置最小编号」副本。
    /// 扁平模型：不再有 `@测试工程师` 中文别名，只按真实成员名/base 路由。
    #[test]
    fn idle_replica_routing_picks_min_index() {
        let mut m = model_with_members("idle_replica_routing_picks_min_index", &["qa"]);
        let qa_id = m.group.find_member_by_name("qa").unwrap().member_id.clone();
        m.spawn_worker("qa").unwrap(); // qa-2
        let qa2_id = m
            .group
            .find_member_by_name("qa-2")
            .unwrap()
            .member_id
            .clone();
        // qa 忙、qa-2 闲置 → @qa 应命中闲置的 qa-2。
        m.set_member_status(&qa_id, AgentStatus::Working);
        let by_base = m.resolve_recipient("qa").unwrap();
        assert_eq!(by_base, qa2_id, "@qa 应选闲置最小编号");
        // 全闲时回落编号最小（基底 qa）。
        m.set_member_status(&qa_id, AgentStatus::Waiting);
        assert_eq!(m.resolve_recipient("qa"), Some(qa_id), "全闲选最小编号");
    }

    /// 幽灵中文名不再路由（扁平模型无固定角色表）。
    #[test]
    fn chinese_title_no_longer_routes() {
        let m = model_with_members("chinese_title_no_longer_routes", &["qa"]);
        assert!(
            m.resolve_recipient("测试工程师").is_none(),
            "扁平模型不再有 @测试工程师 中文别名路由"
        );
    }

    /// CP-SCALE-8：DESPAWN 后精确 @qa-2 失败（幽灵派工，回落由调用方处理）。
    #[test]
    fn despawn_then_precise_mention_returns_none() {
        let mut m = model_with_members("despawn_then_precise_mention_returns_none", &["qa"]);
        m.spawn_worker("qa").unwrap(); // qa-2
        let name = m.despawn_worker("qa-2").unwrap();
        assert_eq!(name, "qa-2");
        // qa-2 已摘表 → 精确 @ 返回 None（幽灵派工，禁止静默回落别的实例）。
        assert!(m.resolve_recipient("qa-2").is_none());
        // 只剩基底 qa。
        assert_eq!(m.group.members.len(), 1);
    }

    /// CP-SCALE-8：Working 中 DESPAWN 被拒。
    #[test]
    fn despawn_busy_worker_rejected() {
        let mut m = model_with_members("despawn_busy_worker_rejected", &["qa"]);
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
        let mut m = model_with_members("despawn_inflight_dispatch_rejected", &["qa"]);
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
        let mut m = model_with_members("concurrent_double_spawn_no_collision", &["qa"]);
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
        let mut m = model_with_members("spawn_creates_isolated_session_slot", &["qa"]);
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
        let mut m = model_with_members(
            "spawn_product_manager_keeps_base_with_hyphen",
            &["product-manager"],
        );
        let name = m.spawn_worker("product-manager").unwrap();
        assert_eq!(name, "product-manager-2");
        let pm2 = m.group.find_member_by_name("product-manager-2").unwrap();
        assert_eq!(role_base_of(&pm2.name), "product-manager");
        // 扁平模型：标题即成员名本身。
        assert_eq!(m.member_title(&pm2.member_id), "product-manager-2");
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
        let mut m = model_with_members("cp_scale_1_2_spawn_produces_incremental_names", &["qa"]);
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
        let mut m = model_with_members("cp_scale_3_role_cap_reached_blocks_fourth", &["qa"]);
        m.spawn_worker("qa").unwrap(); // qa-2
        m.spawn_worker("qa").unwrap(); // qa-3
        // 第 4 次触顶：基底 qa + qa-2 + qa-3 已满 3。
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
    /// `@qa` 命中 qa-2（非 Working 的最小编号）。扁平模型不再有 `@测试工程师` 中文别名。
    #[test]
    fn cp_scale_4_13_idle_routing_picks_non_working_min_index() {
        let mut m = model_with_members(
            "cp_scale_4_13_idle_routing_picks_non_working_min_index",
            &["qa"],
        );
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
        // 两个都闲时选最小编号（基底 qa）。
        m.set_member_status(&qa_id, AgentStatus::Waiting);
        assert_eq!(
            m.resolve_recipient("qa"),
            Some(qa_id),
            "全闲时选最小编号（基底）"
        );
    }

    /// CP-SCALE-4：全忙时 `select_idle_for_base` 返回 None（容量判断用，据此回 `[阻塞] 容量不足`）；
    /// 但用户主动 @ 走 `resolve_recipient`——必须必达，回落到编号最小的忙实例，绝不自动 SPAWN。
    #[test]
    fn cp_scale_4_all_busy_idle_none_but_user_mention_still_reaches() {
        let mut m = model_with_members(
            "cp_scale_4_all_busy_idle_none_but_user_mention_still_reaches",
            &["qa"],
        );
        m.spawn_worker("qa").unwrap(); // qa-2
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
            "闲置选择全忙必须 None，供容量决策 SPAWN"
        );
        assert_eq!(
            m.resolve_recipient("qa"),
            Some(qa_id),
            "用户 @qa 全忙时仍必达编号最小实例"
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
        let mut m = model_with_members("cp_scale_8_despawn_rejects_busy_and_inflight", &["qa"]);
        m.spawn_worker("qa").unwrap(); // qa-2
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
        let mut m = model_with_members("cp_scale_8_despawned_instance_not_resolvable", &["qa"]);
        m.spawn_worker("qa").unwrap(); // qa-2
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
        let mut m = model_with_members("cp_scale_11_15_session_isolated_by_member_id", &["qa"]);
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
        let mut m = model_with_members("cp_scale_11_despawn_clears_session_slot", &["qa"]);
        m.spawn_worker("qa").unwrap(); // qa-2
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
    /// 已有基底时 SPAWN 生成 `product-manager-2`，标题即成员名（扁平模型无固定角色中文表）。
    #[test]
    fn cp_scale_12_product_manager_hyphen_preserved() {
        isolated_state_dir("cp_scale_12_product_manager_hyphen_preserved");
        assert_eq!(role_base_of("product-manager"), "product-manager");
        assert_eq!(role_base_of("product-manager-2"), "product-manager");
        let mut m = model_with_members(
            "cp_scale_12_product_manager_hyphen_preserved",
            &["product-manager"],
        );
        assert_eq!(
            m.spawn_worker("product-manager").unwrap(),
            "product-manager-2"
        );
        // 副本 title 即成员名本身。
        let pm2_id = m
            .group
            .find_member_by_name("product-manager-2")
            .unwrap()
            .member_id
            .clone();
        assert_eq!(m.member_title(&pm2_id), "product-manager-2");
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

    /// CP-SCALE-10（扁平模型）：只拒绝保留基底 coordinator/pm 与空名；任意自由命名放行。
    #[test]
    fn cp_scale_10_spawn_rejects_reserved_but_allows_free_names() {
        isolated_state_dir("cp_scale_10_spawn_rejects_reserved_but_allows_free_names");
        let mut m = AgentGroupModel::new("dev-team".into());
        assert_eq!(
            m.spawn_worker("coordinator").unwrap_err(),
            SpawnError::UnknownRole
        );
        assert_eq!(m.spawn_worker("pm").unwrap_err(), SpawnError::UnknownRole);
        assert_eq!(m.spawn_worker("").unwrap_err(), SpawnError::UnknownRole);
        // 扁平自由命名：nonsense 是合法成员名，直接建基底。
        assert_eq!(m.spawn_worker("nonsense").unwrap(), "nonsense");
    }

    /// DESPAWN 协调者拒绝（§11.8：不克隆 coordinator，同理不回收）。
    /// 扁平模型无内置协调者，这里手动把一个成员设为 coordinator_id 再验证。
    #[test]
    fn despawn_rejects_coordinator() {
        let mut m = model_with_members("despawn_rejects_coordinator", &["lead"]);
        let lead_id = m.group.find_member_by_name("lead").unwrap().member_id.clone();
        m.group.coordinator_id = lead_id;
        assert_eq!(
            m.despawn_worker("lead").unwrap_err(),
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

    /// roster_items（扁平模型）：按成员名排序，同 base 副本紧随基底，DESPAWN 掉的不出现。
    #[test]
    fn roster_items_orders_by_name_then_index() {
        let mut m = model_with_members("roster_items_orders_by_name_then_index", &["qa"]);
        // 基底已在，SPAWN 出 qa-2 / qa-3。
        m.spawn_worker("qa").unwrap(); // qa-2
        m.spawn_worker("qa").unwrap(); // qa-3
        let items = m.roster_items();
        // 按名排序：qa → qa-2 → qa-3。
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["qa", "qa-2", "qa-3"], "roster 按成员名升序");
        // 副本 is_base=false，基底 is_base=true。
        let qa_base = items.iter().find(|i| i.name == "qa").unwrap();
        assert!(qa_base.is_base);
        assert_eq!(qa_base.role_base, "qa");
        let qa2 = items.iter().find(|i| i.name == "qa-2").unwrap();
        assert!(!qa2.is_base);
        assert_eq!(qa2.instance_index, 2);
        // 扁平模型：标题即成员名。
        assert_eq!(qa2.title, "qa-2");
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
        let mut m = model_with_members("roster_items_busy_derived_from_status", &["qa", "backend"]);
        let qa_id = m.group.find_member_by_name("qa").unwrap().member_id.clone();
        let backend_id = m
            .group
            .find_member_by_name("backend")
            .unwrap()
            .member_id
            .clone();
        // 显式设定两种状态，验证 busy 完全由 status 派生。
        m.set_member_status(&qa_id, AgentStatus::Working);
        m.set_member_status(&backend_id, AgentStatus::Waiting);
        let items = m.roster_items();
        let qa = items.iter().find(|i| i.name == "qa").unwrap();
        assert!(qa.busy, "Working → busy=true");
        let backend = items.iter().find(|i| i.name == "backend").unwrap();
        assert!(!backend.busy, "Waiting → busy=false");
    }

    /// B2：override 收口可空产物 Completed。
    #[test]
    fn close_task_with_handoff_override_completes() {
        let mut m = model_with_members("close_task_with_handoff_override_completes", &["backend"]);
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
        let mut m = model_with_members("chat_turn_task_completes_without_artifacts", &["backend"]);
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

    /// B1 回归（R-1 生产者存在性证明）：删 agent 必须级联清掉它在工作群里的成员，
    /// 不能留下「指向已删 agent 的幽灵成员」；同时删掉它专属的单聊档。
    ///
    /// 用权威写入器造数据：AgentStorage::save 落真 agent、create_group_archive + add_member_to_group
    /// 落真群成员（成员带 agent_id）、ensure_agent_conversation_group 落真单聊档。
    /// 然后走真实加载断言派生结果——不喂字面量给纯函数。
    #[test]
    fn purge_agent_removes_ghost_members_and_solo_archive() {
        isolated_state_dir("purge_agent_ghost");
        let mut a = cute_agent_group::AgentConfig::new("小译".to_string());
        a.model = "claude".to_string();
        cute_agent_group::AgentStorage::save(&a).unwrap();

        // 工作群 + 把该 agent 加为成员（add_member_to_group 会给成员打上 agent_id）。
        create_group_archive("翻译组", &[]).unwrap();
        add_member_to_group("翻译组", &a.id).unwrap();
        // 单聊档（A4 主键按 id 派生）。
        let conv_key = ensure_agent_conversation_group(&a.id).unwrap();
        let conv_path = groups_dir().join(format!("{conv_key}.json"));
        assert!(conv_path.exists(), "单聊档应已落盘");

        // 删除 agent → 级联清场。左栏真实调用序列：先删配置，再清存档，二者缺一不可。
        cute_agent_group::AgentStorage::delete(&a.id).unwrap();
        let changed = purge_agent_from_all_archives(&a.id);
        assert!(changed >= 2, "至少改了工作群 + 删了单聊档，实际 {changed}");

        // 工作群读回后不应再含该 agent 的成员（幽灵成员被摘除）。
        match load_group_state("翻译组") {
            ArchiveLoad::Loaded(g) => {
                assert!(
                    g.members.values().all(|m| m.agent_id.as_deref() != Some(&a.id)),
                    "工作群里不应残留被删 agent 的幽灵成员"
                );
                assert_eq!(g.members.len(), 0, "翻译组本只此一成员，删后应空");
            }
            other => panic!("翻译组存档应仍在且可读，实际 {other:?}"),
        }
        // 单聊档文件应被删除（不再是右栏过滤不掉、左栏找不到入口的游离档）。
        assert!(!conv_path.exists(), "单聊档应随 agent 删除而删除");
        // agent 本体文件也应已删。
        assert!(
            !cute_agent_group::storage::agents_dir().join(format!("{}.json", a.id)).exists(),
            "agent 配置档应已删除"
        );
    }

    /// B1 回归（R-1）：改 agent 名必须级联把各存档里它的成员名 / 单聊档展示名一并改掉。
    #[test]
    fn rename_agent_propagates_to_archives() {
        isolated_state_dir("rename_agent_propagate");
        let mut a = cute_agent_group::AgentConfig::new("旧名".to_string());
        a.model = "claude".to_string();
        cute_agent_group::AgentStorage::save(&a).unwrap();

        create_group_archive("协作组", &[]).unwrap();
        add_member_to_group("协作组", &a.id).unwrap();
        let conv_key = ensure_agent_conversation_group(&a.id).unwrap();

        let changed = rename_agent_everywhere(&a.id, "新名");
        assert!(changed >= 2, "应改了工作群成员名 + 单聊档标题，实际 {changed}");

        // 工作群里该成员应显示新名。
        match load_group_state("协作组") {
            ArchiveLoad::Loaded(g) => {
                let names: Vec<&str> = g
                    .members
                    .values()
                    .filter(|m| m.agent_id.as_deref() == Some(&a.id))
                    .map(|m| m.name.as_str())
                    .collect();
                assert_eq!(names, vec!["新名"], "群成员名应已级联改为新名");
            }
            other => panic!("协作组存档应可读，实际 {other:?}"),
        }
        // 单聊档标题（展示名）应跟着变。
        assert_eq!(
            group_display_name(&conv_key),
            "与 新名 的会话",
            "单聊档展示名应级联改为新名"
        );
    }

    /// N3 安全边界（默认拒绝）：新建群/旧档一律 `bypass_permissions=false`，
    /// 且 `resolve_group_bypass` 在无 env 覆盖时据此判定为关。
    /// （断言的是**持久字段**，不受运行环境是否设了 env 影响。）
    #[test]
    fn bypass_permissions_defaults_off_for_new_groups() {
        isolated_state_dir("bypass_default_off");
        assert!(!AGENT_GROUP_DEFAULT_BYPASS_PERMISSIONS, "N3：默认必须是关");
        create_group_archive("安全群", &[]).unwrap();

        let m = AgentGroupModel::new("安全群".into());
        assert!(
            !m.group.bypass_permissions,
            "新档持久字段必须默认关（安全边界默认拒绝）"
        );
        // 无 env 覆盖时，运行期判定应回落到持久字段 = 关。
        if std::env::var("AGENT_GROUP_BYPASS_PERMISSIONS").is_err() {
            assert_eq!(resolve_group_bypass(&m.group), (false, "default"));
        }
    }

    /// N3（显式开启要持久化）：用户在输入框打开 → 写持久字段 + 落盘，重启回读仍为开；
    /// 关闭同样持久化。走权威写入器 `save()` 落盘、`load_group_state` 真实读回（R-1）。
    #[test]
    fn bypass_toggle_persists_across_reload() {
        isolated_state_dir("bypass_persist");
        create_group_archive("免审批群", &[]).unwrap();

        let mut m = AgentGroupModel::new("免审批群".into());
        // 打开：应报告"持久字段变了"。
        assert!(
            m.set_group_bypass_permissions(true),
            "开→关/关→开的持久字段变化应被报告为 true"
        );
        assert!(m.group.bypass_permissions);
        // 同步权威写盘（save_group_state 正是后台线程最终调的那条；用 model.save() 会走
        // 异步通道、与紧随的读回竞速，测试里必须用同步入口确证已落盘）。
        save_group_state(&m.group).unwrap();

        // 真实读回：存档里的持久字段必须是开（不是只活在内存）。
        match load_group_state("免审批群") {
            ArchiveLoad::Loaded(g) => {
                assert!(g.bypass_permissions, "开启状态应已落盘，重启仍生效")
            }
            other => panic!("存档应可读回，实际 {other:?}"),
        }

        // 再次关闭并落盘。
        assert!(m.set_group_bypass_permissions(false));
        save_group_state(&m.group).unwrap();
        match load_group_state("免审批群") {
            ArchiveLoad::Loaded(g) => assert!(!g.bypass_permissions, "关闭也应持久化"),
            other => panic!("存档应可读回，实际 {other:?}"),
        }
    }

    /// F4（R-1）：群描述经权威写入器落盘、真实读回；set_description 报告变化与否正确。
    #[test]
    fn group_description_persists() {
        isolated_state_dir("group_desc_persist");
        create_group_archive("描述群", &[]).unwrap();

        let mut m = AgentGroupModel::new("描述群".into());
        assert_eq!(m.group_description(), "", "新群描述应默认空");
        assert!(m.set_description("负责登录模块".to_string()), "空→非空应有变化");
        save_group_state(&m.group).unwrap();
        match load_group_state("描述群") {
            ArchiveLoad::Loaded(g) => assert_eq!(g.description, "负责登录模块", "描述应落盘"),
            other => panic!("应可读回，实际 {other:?}"),
        }
        // 相同值不再标记为变化（幂等，避免无谓刷盘）。
        assert!(!m.set_description("负责登录模块".to_string()));
    }

    /// C1（R-1）：agent 高阶配置 tools/memory 经 `update_agent_advanced_config` 落真档、
    /// `read_agent_advanced_config` 真实读回；tools 去空/去重/保序。
    #[test]
    fn agent_advanced_config_roundtrips_through_storage() {
        isolated_state_dir("agent_adv_config");
        let mut a = cute_agent_group::AgentConfig::new("码工".to_string());
        a.model = "claude".to_string();
        cute_agent_group::AgentStorage::save(&a).unwrap();

        update_agent_advanced_config(
            &a.id,
            vec!["Read".into(), " Edit ".into(), "Read".into(), "".into(), "Bash".into()],
            true,
            42,
        )
        .unwrap();
        let (tools, mem_on, limit) = read_agent_advanced_config(&a.id).expect("应读回");
        // 去重(两个 Read→一个)、去空、保序、trim。
        assert_eq!(tools, vec!["Read".to_string(), "Edit".to_string(), "Bash".to_string()]);
        assert!(mem_on);
        assert_eq!(limit, 42);
        // 未知 agent 必须干净报错（R-3 由调用方可见化）。
        assert!(update_agent_advanced_config("no-such", vec![], false, 1).is_err());
    }

    /// C1：solo_conversation_agent_id —— 单聊会话(带 agent_id 的唯一成员)返回 Some；
    /// 工作群(多成员)返回 None（群里不在此设置条改单个 agent 配置）。
    #[test]
    fn solo_conversation_agent_id_only_for_solo() {
        isolated_state_dir("solo_id_detect");
        let mut a = cute_agent_group::AgentConfig::new("唯一".to_string());
        a.model = "claude".to_string();
        cute_agent_group::AgentStorage::save(&a).unwrap();

        // 单聊档：ensure_agent_conversation_group 建的是 kind=AgentConversation、1 名带 agent_id 成员。
        let conv_key = ensure_agent_conversation_group(&a.id).unwrap();
        let solo = AgentGroupModel::new(conv_key);
        assert_eq!(solo.solo_conversation_agent_id().as_deref(), Some(a.id.as_str()));

        // 工作群：两个成员 → None。
        let mut b = cute_agent_group::AgentConfig::new("另一个".to_string());
        b.model = "claude".to_string();
        cute_agent_group::AgentStorage::save(&b).unwrap();
        create_group_archive("多人群", &[a.id.clone()]).unwrap();
        add_member_to_group("多人群", &b.id).unwrap();
        let grp = AgentGroupModel::new("多人群".into());
        assert_eq!(grp.solo_conversation_agent_id(), None, "多成员工作群不该被判为单聊");
    }
}
