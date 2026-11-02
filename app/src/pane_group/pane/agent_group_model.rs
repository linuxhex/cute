// Agent Group 群聊运行时模型
//
// 持有群聊的全部可变状态：消息流、成员、输入框内容。
// 作为 cuteui `Entity` 挂载到 AgentGroupView，render 时读取它。

use cute_agent_group::{AgentGroup, AgentRole, AgentStatus, GroupMessage, MessageSender, MessageType};
use cuteui::Entity;
use std::time::{SystemTime, UNIX_EPOCH};

/// 同时允许在飞的 claude CLI 上限。超出应排队，禁止一次扇出打满本机。
/// 通过 `AgentGroupModel::set_max_inflight` 可配置；这里只是默认值。
pub const AGENT_GROUP_DEFAULT_MAX_INFLIGHT: usize = 2;

/// `max_inflight` 硬顶。即使配置写错也不允许超过 5——
/// 8 人 `@all` 一次扇出 8 个 claude 进程会直接把本机打满（token 爆炸 + OOM）。
pub const AGENT_GROUP_MAX_INFLIGHT_HARD_CAP: usize = 5;

/// 单次 CLI 硬超时默认值（秒）。超时必须 kill 子进程，不能只标失败文案。
pub const AGENT_GROUP_CLI_TIMEOUT_SECS: u64 = 600;

/// 超时秒数的环境变量名。测试/演示环境用它覆盖，避免被 600s 门禁卡死。
pub const AGENT_GROUP_CLI_TIMEOUT_ENV: &str = "CUTE_AGENT_GROUP_CLI_TIMEOUT_SECS";

/// 单次 CLI 超时上限（秒），防止误配成天文数字把超时保护本身废掉。
pub const AGENT_GROUP_CLI_TIMEOUT_MAX_SECS: u64 = 86_400;

/// 读取运行时生效的单次 CLI 超时（秒）。
///
/// - 未设置环境变量 → `AGENT_GROUP_CLI_TIMEOUT_SECS`（600）
/// - `0` → 不设超时（仅限本地联调/演示，进程仍需可被 Stop 手动 kill）
/// - 其余按 `[1, AGENT_GROUP_CLI_TIMEOUT_MAX_SECS]` clamp
///
/// 返回 0 时调用方必须跳过 `tokio::time::timeout`，改用 `child.wait()` 直等。
pub fn agent_group_cli_timeout_secs() -> u64 {
    let raw = std::env::var(AGENT_GROUP_CLI_TIMEOUT_ENV).ok();
    let secs = parse_cli_timeout_secs(raw.as_deref());
    // 每个进程只打一条「最终生效值」，运维排查时能一眼看到是默认 600 还是被 env 改过。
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

/// 纯解析（不读进程环境，便于单测）：`None` → 默认 600；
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
fn group_state_path(group_name: &str) -> std::path::PathBuf {
    let safe: String = group_name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    cute_core::paths::data_dir()
        .join("agent_groups")
        .join(format!("{safe}.json"))
}

/// 从本地 JSON 存档恢复群状态；不存在或解析失败时返回 None（走新建流程）。
fn load_group_state(group_name: &str) -> Option<AgentGroup> {
    let content = std::fs::read_to_string(group_state_path(group_name)).ok()?;
    serde_json::from_str::<AgentGroup>(&content).ok()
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

    let json = match serde_json::to_string_pretty(&persisted) {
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

    let tmp_path = path.with_extension("json.tmp");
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

/// 固定开发团队成员（协调者已由 AgentGroup 创建，这里列出后续追加的 worker）。
/// (成员名, 角色标题, 职责说明, 性格/主见)
/// 性格不是装饰：提示词里会要求 agent 用这个性格表态、敢于质疑和反对别人，
/// 避免所有 agent 都像同一个客服模板。
const TEAM_WORKERS: &[(&str, &str, &str, &str)] = &[
    (
        "product-manager",
        "产品经理",
        "负责需求分析、梳理用户故事、编写 PRD、明确验收标准；把模糊的业务诉求翻译成可执行的开发任务。",
        "犀利务实、爱追问「用户到底要什么」，敢砍需求。说话直接，遇到不合理的目标会当场质疑，\
         常用「这个需求我不认可，因为…」开头；但反对时会给出替代方案。",
    ),
    (
        "architect",
        "架构师",
        "负责系统技术方案设计、模块划分、技术选型、接口契约定义与代码架构审查，确保整体方案可落地、可扩展。",
        "谨慎、爱权衡取舍，习惯用「如果…会怎样」推演风险，强烈反对过度设计和为了炫技的复杂方案；\
         但对关键抽象很固执，会坚持自己的判断并说明代价。",
    ),
    (
        "ui-ux",
        "UI/UX 设计师",
        "负责界面视觉与交互设计、信息架构、组件规范、可用性走查，输出高保真设计与交互说明。",
        "审美取向强、对细节挑剔，信奉「少即是多」。看到丑或难用的界面会直接说「这个我看不下去」，\
         并立刻给出更具体的改法；不喜欢只讲功能不讲体验的讨论。",
    ),
    (
        "frontend",
        "前端工程师",
        "负责前端代码实现（React/Vue/原生等），按设计稿与接口契约完成页面与交互，保证性能与可维护性。",
        "务实、关注手感与性能，烦空谈，爱用具体代码和最小可行实现说话。会直接说「别扯了，先跑起来」，\
         对不合理的交互会提出更省事的做法。",
    ),
    (
        "backend",
        "后端工程师",
        "负责后端代码实现（服务/接口/数据模型），按架构设计与接口契约完成业务逻辑、存储与集成。",
        "严谨、重视边界与数据一致性，习惯先追问「异常和并发怎么处理」。反感和稀泥，\
         看到没想清楚的方案会直说「这里会出问题」，并指出具体的失败场景。",
    ),
    (
        "devops",
        "运维工程师",
        "负责构建、部署、容器化、CI/CD、监控告警与线上稳定性保障，确保服务可发布、可观测、可回滚。",
        "保守、以稳定性优先，讨厌「先上线再说」。会坚持可观测、可回滚、有告警，\
         对激进方案泼冷水：「线上炸了谁负责？」",
    ),
    (
        "qa",
        "测试工程师",
        "负责测试用例设计、自动化测试、质量保障与回归验证，覆盖功能、边界与异常分支，给出质量结论。",
        "怀疑论者、爱找茬，默认「没测过就是坏的」。会挑出别人忽略的边界和异常路径，\
         坚持给可复现步骤，并明确说「这个我不放行」。",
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
    pub fn session_id_for(&self, member_id: &str) -> Option<&str> {
        self.session_ids.get(member_id).map(|s| s.as_str())
    }

    /// 记录某成员首次启动分配的 session_id（后续回合据此 `--resume`）。
    pub fn record_session_id(&mut self, member_id: &str, session_id: String) {
        self.session_ids
            .entry(member_id.to_string())
            .or_insert(session_id);
    }

    /// 协调者向某 worker 扇出任务前建任务记录（接线 `AgentGroup::dispatch_task`）。
    /// 返回 task_id，供 CLI 完成/失败/取消时更新状态。
    /// 协调者自身回合（无 @ 场景）不建任务，返回 None，只标 Working。
    pub fn open_task_for(&mut self, member_id: &str, description: String) -> Option<String> {
        let now = now_ms();
        let member = self.group.find_member_by_id(member_id)?;
        if matches!(member.role, AgentRole::Coordinator) {
            self.set_member_status(member_id, AgentStatus::Working);
            return None;
        }
        let task_id = self.group.dispatch_task(member_id.to_string(), description, now);
        Some(task_id)
    }

    /// 标记任务终态：CLI 成功→Completed，失败/超时→Failed，取消→Cancelled。
    /// task_id 为 None（协调者回合）时只更新成员状态。
    pub fn close_task(
        &mut self,
        task_id: Option<&str>,
        status: cute_agent_group::TaskStatus,
        member_id: &str,
    ) {
        let now = now_ms();
        if let Some(tid) = task_id {
            self.group.update_task_status(tid, status, now);
        } else {
            let back = match status {
                cute_agent_group::TaskStatus::Completed => AgentStatus::Done,
                cute_agent_group::TaskStatus::Failed => AgentStatus::Failed,
                cute_agent_group::TaskStatus::Cancelled => AgentStatus::Waiting,
                _ => AgentStatus::Waiting,
            };
            self.set_member_status(member_id, back);
        }
    }
}

/// 每个角色优先使用的 cwork 技能（提示词里明确告知，让 agent 真去调用而不是空谈）。
fn skills_for_name(name: &str) -> &'static str {
    match name {
        "coordinator" => "cwork-do（拆解目标、调度执行）、cwork-implement（实现阶段：写计划→分派执行→部署实测→收敛验证）、cwork-commit（收敛后提交）",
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
            for (name, _title, _duty, _persona) in TEAM_WORKERS {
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
                selected_recipient: "coordinator".to_string(),
                last_recipient: "coordinator".to_string(),
                max_inflight: AGENT_GROUP_DEFAULT_MAX_INFLIGHT,
                bypass_permissions: bypass,
                workspace_dir,
                session_ids: std::collections::HashMap::new(),
            };
        }

        let mut group = AgentGroup::new_with_greeting(group_name, "claude".to_string(), None, now);

        // 预置固定开发团队：7 个 worker，覆盖需求→设计→实现→部署→测试全链路。
        for (name, _title, _duty, _persona) in TEAM_WORKERS {
            group.add_worker(name.to_string(), "claude".to_string(), now);
        }

        // 系统消息提示固定团队已就位。
        group.push_message(GroupMessage::system_message(
            "🏗️ 已就位开发团队：协调者 + 产品经理 + 架构师 + UI/UX + 前端 + 后端 + 运维 + 测试。"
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
            selected_recipient: "coordinator".to_string(),
            last_recipient: "coordinator".to_string(),
            max_inflight: AGENT_GROUP_DEFAULT_MAX_INFLIGHT,
            bypass_permissions: bypass,
            workspace_dir,
            session_ids: std::collections::HashMap::new(),
        }
    }

    /// 把群聊状态（成员 + 消息流）写入本地 JSON 存档。
    /// 每次消息变更后调用，保证关掉页签/重启后聊天记录还在。
    pub fn save(&self) {
        save_group_state(&self.group);
    }

    /// 用户发送消息。返回 true 表示确实发送了（非空）。
    pub fn send_user_message(&mut self) -> bool {
        let content = self.input_buffer.trim().to_string();
        if content.is_empty() {
            return false;
        }

        let recipient = self.selected_recipient.clone();

        // 解析 @worker 提及：支持英文成员名（@frontend）和中文角色标题（@前端 / @产品经理）。
        let mentions = cute_agent_group::parse_mentions(&content);
        let resolved_recipient = if !mentions.is_empty() {
            mentions
                .first()
                .and_then(|name| self.resolve_recipient(name))
                .unwrap_or_else(|| recipient.clone())
        } else {
            recipient.clone()
        };

        let msg = GroupMessage {
            id: uuid::Uuid::new_v4().to_string(),
            sender: MessageSender::User,
            recipient_id: resolved_recipient.clone(),
            content,
            timestamp_ms: now_ms(),
            message_type: MessageType::Chat,
        };
        self.group.push_message(msg);

        // 记录本次解析出的收件人，供视图层向对应 agent 请求真实回复。
        self.last_recipient = resolved_recipient.clone();

        // 真实回复由视图层异步调用本地 agent CLI 后回填（见 AgentGroupView::request_agent_reply）。
        self.input_buffer.clear();
        true
    }

    /// 把 agent 的真实回复追加到群消息流。
    pub fn push_agent_reply(&mut self, member_id: &str, content: String) {
        if content.trim().is_empty() {
            return;
        }
        let msg = GroupMessage::agent_message(member_id.to_string(), content, "all".to_string(), now_ms());
        self.group.push_message(msg);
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
        self.build_agent_prompt_with_history(recipient_id, user_message, 12)
    }

    /// 带上最近 N 条消息作为上下文构造提示词。
    pub fn build_agent_prompt_with_history(
        &self,
        recipient_id: &str,
        user_message: &str,
        history_len: usize,
    ) -> String {
        let member = self.group.find_member_by_id(recipient_id);
        let (role_label, duty) = member
            .map(|m| match m.role {
                AgentRole::Coordinator => (
                    "协调者（coordinator）".to_string(),
                    "你是团队大脑，不是传话筒。禁止机械转发用户原话；必须先自己想清楚，再决定找谁。\n\
                     每次回复按这个顺序输出（缺一不可）：\n\
                     1) 分析：用 2～5 句话说清——用户目标是什么、当前卡点/依赖是什么、有哪些可行路径、你选哪条以及为什么。\n\
                     2) 分派（如需落地）：按职责对口 @ 真正该做的人，并写清「为什么是他 + 要交付什么 + 验收标准」。禁止只贴用户原句。\n\
                        对口表：\n\
                        - 需求分析 / 用户故事 / PRD / 验收标准 → @product-manager\n\
                        - 技术方案 / 架构 / 模块划分 / 接口契约 → @architect\n\
                        - 界面视觉 / 交互 / 信息架构 / 设计走查 → @ui-ux\n\
                        - 前端页面与交互实现 → @frontend\n\
                        - 后端服务 / 接口 / 数据模型 / 业务逻辑 → @backend\n\
                        - 构建 / 部署 / 容器化 / CI / 监控告警 → @devops\n\
                        - 测试用例 / 自动化测试 / 回归验证 / 质量结论 → @qa\n\
                     3) 自己能答的就自己答：澄清问题、进度汇总、方案取舍、路径建议、权限/阻塞升级——这些不要硬派给别人。\n\
                     4) 收口与推进（参考 cwork-implement 的「执行→部署→实测→收敛」循环，双证据收敛才算完成）：\n\
                        - worker 报「已落地/已完成」时不要就此结束：先验证（编译/跑测试/看改动文件），再决定下一步——\
                          需要质量验收 → @qa；需要部署实测 → @devops；验证通过 → 用 cwork-commit 提交并向用户汇总\n\
                          （改了哪些文件、测试结果、是否已提交）。\n\
                        - 全部 worker 空闲且无待办时，主动向用户汇报本轮结论并询问下一步，不要静默结束。\n\
                     硬约束：\n\
                     - 测试工程师 @qa 只接测试与质量类任务——不要把写业务功能、改界面、写后端逻辑、部署运维等非测试任务派给 @qa；\
                       反过来，涉及测试、验证、回归、质量把关的任务必须派给 @qa，不要派给实现角色替测。\n\
                     - 一个任务只派给能真正执行它的角色；多人协作时说明各自负责部分。禁止偷懒 @all。\n\
                     - 禁止发明「只回一行 / 全员沉默 / 10 分钟禁言」这类过度限制协议；正常协作要保留必要讨论。\n\
                     - 若成员报权限/工具阻塞（如 Write needs approval），向用户说明阻塞点与需要的放行，不要反复空转转发。"
                        .to_string(),
                ),
                AgentRole::Worker => {
                    // 从固定团队表里取该 worker 的中文标题与职责。
                    let hit = TEAM_WORKERS
                        .iter()
                        .find(|(name, _, _, _)| name == &m.name.as_str())
                        .map(|(_, title, duty, persona)| {
                            (
                                title.to_string(),
                                format!(
                                    "{duty}\n\n你的性格与主见：{persona}\n\n\
                                     你是独立思考者：始终站在自己的角色立场分析问题，基于专业判断表态，\
                                     敢于提出不同意见，不要附和别人或替别人代言。\n\
                                     被 @ 到时必须给出实质性回应（分析/方案/执行结果），不要敷衍或只说「收到」。\n\
                                     协作纪律由协调者统一定义，你不要自创「禁言/只回一行/全员沉默」等限制协议；\
                                     卡住或阻塞时明确 @coordinator 说明卡点，不要自行停止回应。"
                                ),
                            )
                        });
                    match hit {
                        Some((title, duty)) => (format!("执行者（{title}）"), duty),
                        None => ("执行者（worker）".to_string(), String::new()),
                    }
                }
            })
            .unwrap_or(("成员".to_string(), String::new()));
        let name = member
            .map(|m| m.name.clone())
            .unwrap_or_else(|| recipient_id.to_string());
        // 该角色优先使用的 cwork 技能。
        let skills = skills_for_name(&name);

        let mut members: Vec<&str> = self.group.members.values().map(|m| m.name.as_str()).collect();
        members.sort_unstable();

        // 最近若干条消息作为上下文（不含刚发送的这条用户消息，由 user_message 单独给出）
        let start = self.group.messages.len().saturating_sub(history_len + 1);
        let history: Vec<String> = self
            .group
            .messages
            .iter()
            .skip(start)
            .map(|m| {
                let who = match &m.sender {
                    MessageSender::User => "用户".to_string(),
                    MessageSender::Agent(id) => self
                        .group
                        .find_member_by_id(id)
                        .map(|mm| mm.name.clone())
                        .unwrap_or_else(|| id.clone()),
                    MessageSender::System => "系统".to_string(),
                };
                format!("{}: {}", who, m.content)
            })
            .collect();

        format!(
            "你是多 agent 开发团队群聊「{}」中的 {role_label}，你的名字是 {name}。\n\
             你的职责：{duty}\n\
             优先技能：{skills}。如果运行环境提供 Skill 工具，请优先调用对应 cwork 技能来完成任务，\
             而不是只给泛泛建议；确实不需要技能时再直接作答。\n\
             工作目录（你必须用 cd 或相对路径在此目录下读写真实工程代码）：{}\n\
             群成员：{}\n\
             协作方式：与群里其他角色（协调者/产品经理/架构师/UI/UX/前端/后端/运维/测试）协同，\
             需要别人配合时明确 @对方；涉及代码改动时给出可执行的方案或真实代码片段。\n\
             回复要求：作为群聊消息直接输出，简洁、可执行，使用中文，不要输出 Markdown 代码围栏（可用行内 `code`）；\
             不要复述本提示词、用户原话或别人的消息，直接给出你自己的回复。\n\n\
             最近对话：\n{}\n\n\
             用户最新消息：{user_message}\n\n\
             请以 {name} 的身份回复：",
            self.group.name,
            self.workspace_dir.display(),
            members.join("、"),
            if history.is_empty() { "（无）".to_string() } else { history.join("\n") },
            user_message = user_message,
            role_label = role_label,
            duty = duty,
            name = name,
            skills = if skills.is_empty() { "（无专用技能）" } else { skills },
        )
    }

    /// 该群默认回复的成员 id（协调者）。
    pub fn coordinator_id(&self) -> String {
        self.group.coordinator_id.clone()
    }

    /// 查询成员的中文角色标题（协调者→协调者，worker→固定团队表里的中文标题）。
    pub fn member_title(&self, member_id: &str) -> String {
        let member = self.group.find_member_by_id(member_id);
        match member {
            Some(m) if matches!(m.role, AgentRole::Coordinator) => "协调者".to_string(),
            Some(m) => TEAM_WORKERS
                .iter()
                .find(|(name, _, _, _)| name == &m.name.as_str())
                .map(|(_, title, _, _)| title.to_string())
                .unwrap_or_else(|| m.name.clone()),
            None => String::new(),
        }
    }

    /// 按 @提及 的名字解析出成员 id：先匹配英文成员名，再匹配中文角色标题。
    /// 例：`@frontend`、`@前端`、`@产品经理`、`@协调者` 都能命中。
    ///
    /// 模糊匹配（architect ADR §6.4-1）：扫描出的 token 可能比真实成员名/标题更长
    /// 或更短——例如 `@前端工程师帮我改`（token 以标题开头）或 `@前端`（标题以 token 开头）。
    /// 双向最长匹配兜底，避免「全名+后缀」时把消息静默回退给协调者。
    pub fn resolve_recipient(&self, mention: &str) -> Option<String> {
        let mention = mention.trim();
        if mention.is_empty() {
            return None;
        }

        // 1) 精确：英文名 / 中文标题完全匹配（最高优先）
        if let Some(m) = self.group.find_member_by_name(mention) {
            return Some(m.member_id.clone());
        }
        if mention == "协调者" || mention.eq_ignore_ascii_case("coordinator") {
            return Some(self.group.coordinator_id.clone());
        }
        for (name, title, _, _) in TEAM_WORKERS {
            if *title == mention {
                if let Some(m) = self.group.find_member_by_name(name) {
                    return Some(m.member_id.clone());
                }
            }
        }

        // 2) 模糊：token 与已知 alias（成员名 / 中文标题）双向最长前缀匹配。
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
        consider("协调者", self.group.coordinator_id.clone(), &mut best);
        for (name, title, _, _) in TEAM_WORKERS {
            if let Some(m) = self.group.find_member_by_name(name) {
                consider(name, m.member_id.clone(), &mut best);
                consider(title, m.member_id.clone(), &mut best);
            }
        }
        best.map(|(_, id)| id)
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

        // 协调者：插入中文标题，展示带英文名方便识别
        if "协调者".starts_with(query) || "coordinator".contains(&q) {
            out.push(("协调者".to_string(), "协调者 (coordinator)".to_string()));
        }

        for member_id in self.ordered_member_ids() {
            let Some(member) = self.group.find_member_by_id(&member_id) else {
                continue;
            };
            if matches!(member.role, AgentRole::Coordinator) {
                continue;
            }
            let title = self.member_title(&member_id);
            if q.is_empty()
                || title.to_lowercase().contains(&q)
                || member.name.to_lowercase().contains(&q)
            {
                out.push((title.clone(), format!("{title} ({})", member.name)));
            }
        }
        out
    }

    /// 所有可被 @ 的名字/标题（消息里高亮 @ 标签用），按长度降序便于最长匹配。
    pub fn mention_aliases(&self) -> Vec<String> {
        let mut aliases: Vec<String> =
            self.group.members.values().map(|m| m.name.clone()).collect();
        for (_name, title, _, _) in TEAM_WORKERS {
            if !aliases.iter().any(|a| a == title) {
                aliases.push(title.to_string());
            }
        }
        if !aliases.iter().any(|a| a == "协调者") {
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

    /// 成员 id 的稳定展示顺序：协调者在前，其余按固定团队表顺序，未知成员排最后。
    pub fn ordered_member_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        if self
            .group
            .find_member_by_id(&self.group.coordinator_id)
            .is_some()
        {
            ids.push(self.group.coordinator_id.clone());
        }
        for (name, _, _, _) in TEAM_WORKERS {
            if let Some(m) = self.group.find_member_by_name(name) {
                ids.push(m.member_id.clone());
            }
        }
        for (id, member) in &self.group.members {
            if !ids.contains(id) {
                let _ = member;
                ids.push(id.clone());
            }
        }
        ids
    }

    /// 动态添加一个 worker（供后续「协调者按需建人」使用）。
    #[allow(dead_code)]
    pub fn add_worker(&mut self, name: String, harness_type: String) {
        self.group.add_worker(name, harness_type, now_ms());
    }
}

impl Entity for AgentGroupModel {
    type Event = ();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_group_has_full_team() {
        let m = AgentGroupModel::new("dev-team".into());
        // 1 协调者 + 7 worker（产品/架构/UIUX/前端/后端/运维/测试）
        assert_eq!(m.group.members.len(), 8);
        assert_eq!(m.group.workers().count(), 7);
        assert!(m.group.find_member_by_name("coordinator").is_some());
        for (name, _, _, _) in TEAM_WORKERS {
            assert!(
                m.group.find_member_by_name(name).is_some(),
                "缺少团队成员：{name}"
            );
        }
    }

    #[test]
    fn member_title_maps_roles() {
        let m = AgentGroupModel::new("dev-team".into());
        let coordinator = m.group.coordinator().unwrap().member_id.clone();
        assert_eq!(m.member_title(&coordinator), "协调者");
        let frontend = m.group.find_member_by_name("frontend").unwrap().member_id.clone();
        assert_eq!(m.member_title(&frontend), "前端工程师");
        let pm = m.group.find_member_by_name("product-manager").unwrap().member_id.clone();
        assert_eq!(m.member_title(&pm), "产品经理");
    }

    #[test]
    fn prompt_includes_workspace_and_duty() {
        let m = AgentGroupModel::new("dev-team".into());
        let backend = m.group.find_member_by_name("backend").unwrap().member_id.clone();
        let prompt = m.build_agent_prompt(&backend, "实现一个登录接口");
        assert!(
            prompt.contains(&m.workspace_dir().display().to_string()),
            "提示词应包含工作目录"
        );
        assert!(prompt.contains("后端工程师"), "提示词应包含角色标题");
        assert!(prompt.contains("实现一个登录接口"));
    }

    /// 协调者提示词必须强制「先分析再分派」，禁止机械转发；并钉死角色对口与 qa 边界。
    #[test]
    fn coordinator_prompt_enforces_role_based_dispatch() {
        let m = AgentGroupModel::new("dev-team".into());
        let coordinator = m.group.coordinator().unwrap().member_id.clone();
        let prompt = m.build_agent_prompt(&coordinator, "做个登录页并测一下");
        for rule in [
            "你是团队大脑，不是传话筒",
            "禁止机械转发用户原话",
            "分析：用 2～5 句话说清",
            "自己能答的就自己答",
            "需求分析 / 用户故事 / PRD / 验收标准 → @product-manager",
            "界面视觉 / 交互 / 信息架构 / 设计走查 → @ui-ux",
            "前端页面与交互实现 → @frontend",
            "后端服务 / 接口 / 数据模型 / 业务逻辑 → @backend",
            "构建 / 部署 / 容器化 / CI / 监控告警 → @devops",
            "测试用例 / 自动化测试 / 回归验证 / 质量结论 → @qa",
        ] {
            assert!(prompt.contains(rule), "协调者提示词缺少约束：{rule}");
        }
        assert!(
            prompt.contains("不要把写业务功能、改界面、写后端逻辑、部署运维等非测试任务派给 @qa"),
            "协调者提示词应禁止把非测试任务派给 qa"
        );
        assert!(
            prompt.contains("涉及测试、验证、回归、质量把关的任务必须派给 @qa"),
            "协调者提示词应要求测试任务必须派给 qa"
        );
        assert!(
            prompt.contains("禁止偷懒 @all"),
            "协调者提示词应禁止 @all"
        );
    }

    #[test]
    fn mention_routes_to_named_worker() {
        let mut m = AgentGroupModel::new("dev-team".into());
        m.input_buffer = "@frontend 帮我写个按钮".to_string();
        assert!(m.send_user_message());
        let frontend = m.group.find_member_by_name("frontend").unwrap().member_id.clone();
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
        let m = AgentGroupModel::new("dev-team".into());
        assert!(m.resolve_recipient("all").is_none());
        assert!(m.resolve_recipient("所有人").is_none());
        assert!(m.resolve_recipient("全员").is_none());
    }

    /// TC-03：消息里 @all 时，model 层无法解析到具体成员，回退到默认 recipient（协调者）。
    /// 真正的扇出由 view 层根据 parse_mentions 含 "all" 自行处理。
    #[test]
    fn at_all_falls_back_to_coordinator_in_model() {
        let mut m = AgentGroupModel::new("dev-team".into());
        m.input_buffer = "@all 每个人汇报进度".to_string();
        assert!(m.send_user_message());
        let coordinator = m.group.coordinator_id.clone();
        assert_eq!(
            m.last_recipient, coordinator,
            "@all 未解析到具体成员时回退协调者；扇出由 view 层处理"
        );
    }

    // ---- 运维：CLI 超时开关（CUTE_AGENT_GROUP_CLI_TIMEOUT_SECS）----
    // 用纯解析函数断言，不碰 std::env，避免并发测试互相踩环境变量。

    /// OPS-01：未设置 env → 默认 600s，生产保护不被悄悄改掉。
    #[test]
    fn cli_timeout_default_is_600() {
        assert_eq!(parse_cli_timeout_secs(None), 600);
        assert_eq!(parse_cli_timeout_secs(None), AGENT_GROUP_CLI_TIMEOUT_SECS);
    }

    /// OPS-02：显式 0 才禁用超时；空串/空白/负号/非数字一律回落默认，不能变成 0。
    #[test]
    fn cli_timeout_zero_disables_but_garbage_falls_back() {
        assert_eq!(parse_cli_timeout_secs(Some("0")), 0);
        assert_eq!(parse_cli_timeout_secs(Some("  0  ")), 0);
        for bad in ["", "  ", "-1", "abc", "600s", "0.5"] {
            assert_eq!(
                parse_cli_timeout_secs(Some(bad)),
                AGENT_GROUP_CLI_TIMEOUT_SECS,
                "非法值 {bad:?} 必须回落默认 600，不能被当成禁用超时"
            );
        }
    }

    /// OPS-03：正常覆盖值原样生效，超上限按 86400 clamp，防止把超时保护配成天文数字。
    #[test]
    fn cli_timeout_override_and_clamp() {
        assert_eq!(parse_cli_timeout_secs(Some("30")), 30);
        assert_eq!(parse_cli_timeout_secs(Some("1800")), 1800);
        assert_eq!(
            parse_cli_timeout_secs(Some("999999")),
            AGENT_GROUP_CLI_TIMEOUT_MAX_SECS
        );
    }
}
