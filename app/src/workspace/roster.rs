//! 工作区名册的**单一权威状态源**（A1）。
//!
//! ## 为什么要有这个模块
//! 审计（`state-audit.md`）确认：左栏 agent、右栏群此前各自
//! `fs::read_dir` + `serde_json::Value` 裸解析 + **文件 mtime** 排序，
//! 而真权威在 `AgentStorage::load_all()`（类型化、带 `updated_at`）
//! 与群档 `AgentGroup`（`active_tasks` / `members` / `display_name` / `kind` / `revision`）里
//! —— 于是出现一批"UI 有渲染、背后是死数据"的假状态：
//! - 群状态恒为"已暂停"（读的是 `agent_groups/{stem}/tasks/`，全仓**零生产者**）；
//! - 成员数与成员头像各解析一遍且一份截断到 4（"7 成员"配 4 张头像）；
//! - 头像色左栏按文件名哈希、右栏按 agent 名查权威字段 → 同一个 agent 两种颜色；
//! - 旧档归一化 `normalize_legacy` 只在生产加载路径生效，侧栏绕过 → 同一份档两套解读。
//!
//! ## 本模块的三条硬约束
//! 1. **唯一枚举**：目录扫描只在这里做一次（枚举本身必须留 `read_dir`——
//!    没有索引表，SQLite 只记 pane→群名，不能当群列表）。
//! 2. **唯一解析**：一律走 `AgentGroup::from_archive_json`（含旧档归一化），
//!    禁止裸 `serde_json::from_str`（`crates/cute_agent_group/src/lib.rs` 注释明令）。
//! 3. **唯一派生**：状态/颜色/计数/排序/展示名都只在本模块算一次，视图只渲染。
//!
//! 解析失败的档**不静默跳过**：计数进 [`Roster::corrupt_archives`]，由 UI 呈现（A0-3 / R-3）。

use std::collections::HashMap;
use std::path::PathBuf;

use pathfinder_color::ColorU;

use crate::pane_group::pane::agent_group_model::groups_dir;

/// 后端**可用性**轴（F2a）。
///
/// 刻意与 crate 里**已落盘**的运行态枚举 `cute_agent_group::AgentStatus`
/// （Working/Blocked/Waiting/Done/Spawning/Retiring/Failed）分开，而不是"合一"：
/// 后者是持久化字段，加变体等于改存档格式 + 重写全仓 145 处 match；
/// 而"后端装没装/登录没登录"是**本机环境事实**，与"这个成员此刻在不在干活"
/// 本来就是两个轴，混在一个枚举里正是此前 `Online/Working` 永不可达的根因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentAvailability {
    /// 后端已安装且已登录 —— 可直接开工。
    Ready,
    /// 后端已安装但明确检测到未登录 —— 需要用户先登录。
    NeedsAuth,
    /// 后端未安装 —— 点它只会失败，必须给出安装入口。
    Missing,
    /// agent 没有绑定后端 id（历史档 / 未走创建弹框） —— 无法判定。
    Unknown,
}

impl AgentAvailability {
    /// 纯函数映射：**已安装但没登录**绝不能被当成可用。
    /// 抽出来是为了不依赖本机到底装了哪些 CLI，测试可确定性覆盖全部分支。
    pub fn from_backend(installed: bool, signed_in: Option<bool>) -> Self {
        if !installed {
            Self::Missing
        } else if signed_in == Some(false) {
            Self::NeedsAuth
        } else {
            // 登录态探测不到（`None`）时按可用处理：各家 `--version`/凭证检查口径不一，
            // 探测失败不等于没登录，误判成"需登录"会把能用的 agent 挡在门外。
            Self::Ready
        }
    }

    // 措辞（label）不在本模块：渲染文案归视图所有，此前两处各写一份必然漂移。
}

/// 运行态轴（F2b）：来自**活模型**，不在存档里。
///
/// 审计实测：`set_member_status` 只改内存、加载时又把 Working 重置成 Waiting，
/// 所以"正在干活"**不可能**从档里读到 —— 必须问活模型，读档永远只会得到"没在跑"。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeState {
    /// 没有打开中的实例（重启后 / 关页签后一律如此，是**正确语义**不是缺陷）。
    Inactive,
    /// 活模型里有成员在跑。
    Running,
    /// 活模型里有成员被挡住 / 等确认。
    Waiting,
}

/// 一个 agent 的名册条目（全部字段来自权威源，无一处现扫哈希）。
#[derive(Clone, Debug)]
pub struct RosterAgent {
    /// 存档主键 = `AgentConfig.id`（UUID）。
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// 权威头像色（`AgentConfig.avatar_color`）。此前左栏按文件名哈希，
    /// 与右栏按名查权威色不一致 → 同一个 agent 两处两种颜色。
    pub avatar_color: ColorU,
    /// 绑定的后端 id（`AgentConfig.model`）。空串表示未绑定。
    pub backend_id: String,
    pub availability: AgentAvailability,
    pub runtime: RuntimeState,
    /// 权威时间（`AgentConfig.updated_at`），不再用文件 mtime
    /// （mtime 会被备份 / git checkout / 同步盘随意改动而失真）。
    pub updated_at: i64,
}

/// 群内一个成员（只解析一次，数量与头像共用同一份，杜绝"7 成员配 4 头像"）。
#[derive(Clone, Debug)]
pub struct RosterMember {
    pub name: String,
    /// 头像色：按成员名回查 `AgentConfig`；查不到才用稳定哈希兜底。
    /// 注：待 B1 给 `GroupMember` 加 `agent_id` 后，这里改按 id 查，
    /// 否则 agent 改名即查色失败。
    pub color: ColorU,
    /// 该成员所绑后端 id（同样回查 `AgentConfig.model`；空=查不到，即幽灵成员/外部成员）。
    /// 群 2×2 头像用它显示品牌 logo（条目 4）。同上，B1 后改按 agent_id 查。
    pub backend_id: String,
}

/// 群状态（由群档内**真实任务**聚合，替换此前恒 `Paused` 的空转实现）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupStatus2 {
    /// 有成员在跑（活模型）。
    Running,
    /// 有任务待办或进行中。
    Active,
    /// 有任务失败/取消 —— 需要人看一眼。
    Trouble,
    /// 全部任务完成。
    Completed,
    /// 没有任务，或重启后任务已被归一化为取消。
    Idle,
}

impl GroupStatus2 {
    /// 纯聚合函数（F1）。入参是群档里真实存在的 `active_tasks` 状态集合 + 活模型运行态。
    ///
    /// 口径（越靠前优先级越高，"最该被看见"的先显示）：
    /// - 运行态 Running → Running
    /// - 有 Failed/Cancelled → Trouble
    /// - 有 InProgress/Pending → Active
    /// - 全 Completed → Completed
    /// - 无任务 → Idle
    ///
    /// 为什么必须有 `Trouble`：加载时残留 `InProgress` 会被一律改 `Cancelled`
    /// （`agent_group_model.rs` 的恢复逻辑，进程已不在不能假装还在跑）。
    /// 若把 Cancelled 当成"没事"，用户就永远看不到"上次有活儿被打断"。
    pub fn derive(
        task_statuses: &[cute_agent_group::TaskStatus],
        runtime: RuntimeState,
    ) -> Self {
        use cute_agent_group::TaskStatus as T;
        if runtime == RuntimeState::Running {
            return Self::Running;
        }
        if task_statuses.iter().any(|s| matches!(s, T::Failed | T::Cancelled)) {
            return Self::Trouble;
        }
        if task_statuses
            .iter()
            .any(|s| matches!(s, T::InProgress | T::Pending))
        {
            return Self::Active;
        }
        if !task_statuses.is_empty()
            && task_statuses.iter().all(|s| matches!(s, T::Completed))
        {
            return Self::Completed;
        }
        Self::Idle
    }

    // 措辞（label）不在本模块：渲染文案归视图所有，此前两处各写一份必然漂移。
}

/// 一个工作群的名册条目。
#[derive(Clone, Debug)]
pub struct RosterGroup {
    /// 存档主键（A3：不可变，等于文件名 stem）。**寻址只用它。**
    pub key: String,
    /// 展示名：`display_name` 非空用它，否则回落主键（旧档）。单点实现。
    pub display: String,
    pub description: Option<String>,
    pub members: Vec<RosterMember>,
    /// 群单头像兜底色（0/1 成员时使用）。
    ///
    /// 诚实声明：`AgentGroup` **没有**颜色字段，所以这里只能是按主键的稳定哈希 ——
    /// 不是"用户选了色但没落库"那种假象。要让它变成真可编辑属性，需要先给存档加字段
    /// （与 F4 的 `description` 同一批），届时本字段改读权威值，视图不许自己哈希。
    pub avatar_color: ColorU,
    pub status: GroupStatus2,
    /// 群档内真实任务总数 / 已完成数（此前恒 0，因为读的是没人写的目录）。
    pub task_total: usize,
    pub task_done: usize,
    /// 权威时间（`AgentGroup.updated_at`）。
    pub updated_at: u64,
    /// 是否单 agent 会话档（右栏群列表要排除，左栏按 agent 承载）。
    pub is_solo_conversation: bool,
}

/// 名册快照 + 读侧健康度。
#[derive(Clone, Debug, Default)]
pub struct Roster {
    pub agents: Vec<RosterAgent>,
    /// 只含工作群；单聊档在 [`Self::conversations`]。
    pub groups: Vec<RosterGroup>,
    /// 单 agent 会话档（同样来自权威解析，供"点 agent → 回到它的会话"查询）。
    pub conversations: Vec<RosterGroup>,
    /// 解析失败的档数量（A0-3）：不静默跳过，UI 必须能看见。
    pub corrupt_archives: usize,
}

impl Roster {
    /// 本机后端可用性表：id → 登录态。`detect_local_agents` 只返回**已安装**的后端，
    /// 未出现在表里即视为未安装。
    ///
    /// 单独成函数是为了让集成测试能注入假可用性表：真探测会跑子进程，
    /// 结果随本机装了哪些 CLI 而变，测试不可重复（R-1 要求确定性）。
    pub fn detect_availability() -> HashMap<String, Option<bool>> {
        cute_agent_group::detect_local_agents()
            .into_iter()
            .map(|d| (d.id, d.signed_in))
            .collect()
    }

    /// 视图层的默认入口：可用性现探，运行态留空（A2 合并活模型时再覆盖）。
    pub fn load() -> Self {
        Self::build(Self::detect_availability(), HashMap::new())
    }

    /// 从权威源重建整份名册。视图层**只调用它**，不再自己扫盘解析。
    ///
    /// 不接 `AppContext`：本函数只做 IO + 派生，注入两张表就够，
    /// 这样集成测试可以完全脱离 UI 框架跑真档（此前留了个用不上的 ctx 参数，
    /// 等于给自己制造"必须有 App 才能测"的假障碍）。
    pub fn build(
        availability: HashMap<String, Option<bool>>,
        runtime_overrides: HashMap<String, RuntimeState>,
    ) -> Self {
        // ---- agents：走类型化 load_all（含 avatar_color / updated_at / model），不再裸读 JSON ----
        let mut agents: Vec<RosterAgent> = cute_agent_group::AgentStorage::load_all()
            .into_iter()
            .map(|cfg| {
                let color = color_from_bytes(&cfg.avatar_color);
                let installed = availability.contains_key(&cfg.model);
                let signed_in = availability.get(&cfg.model).copied().flatten();
                let availability_axis = if cfg.model.trim().is_empty() {
                    // 没绑后端：不能谎报"后端未安装"，那是另一回事（需要用户去选）。
                    AgentAvailability::Unknown
                } else {
                    AgentAvailability::from_backend(installed, signed_in)
                };
                RosterAgent {
                    id: cfg.id.clone(),
                    name: cfg.name.clone(),
                    description: cfg.description.clone(),
                    avatar_color: color,
                    backend_id: cfg.model.clone(),
                    availability: availability_axis,
                    // 运行态需活模型（A2 之后由 roster 合并注册表填入），名册层先给无实例语义。
                    runtime: RuntimeState::Inactive,
                    updated_at: cfg.updated_at,
                }
            })
            .collect();

        // 成员身份查表：C5 落地后按 agent **id** 为权威键解析「色 + 后端」，
        // 名表 (`identity_by_name`) 只作旧档里"成员没有 agent_id"时的窄兜底。
        // 为什么必须以 id 为准：按名查会在两种情况下错——(1) agent 改名后，群里成员名
        // 与 config 名不再一致 → 头像色/后端全部查不到、退化成哈希色（正是审计里改名断链）；
        // (2) 两个重名 agent 串色。B1 给成员打了 agent_id，这里才谈得上按 id 解析。
        // 仍保留同一份表口径：member_count / member_avatars / 色 / 后端都来自这一次解析，
        // 杜绝审计 R4 的"7 成员配 4 头像"分叉。
        let identity_by_id: HashMap<String, (ColorU, String)> = agents
            .iter()
            .map(|a| (a.id.clone(), (a.avatar_color, a.backend_id.clone())))
            .collect();
        // 名 → 身份，仅用于"成员无 agent_id"的历史档；同名冲突取后者（load_all 已按 updated_at 排序）。
        let identity_by_name: HashMap<String, (ColorU, String)> = agents
            .iter()
            .map(|a| (a.name.clone(), (a.avatar_color, a.backend_id.clone())))
            .collect();

        // 活模型运行态由入参 `runtime_overrides` 提供（A2 合并注册表时传入）。
        let (mut groups, mut conversations, corrupt_archives) =
            load_groups(&identity_by_id, &identity_by_name, &runtime_overrides);

        // 排序统一用权威时间，不再用 mtime。
        agents.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        groups.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        conversations.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

        Roster {
            agents,
            groups,
            conversations,
            corrupt_archives,
        }
    }
}

/// 枚举并类型化解析所有群档；按 `kind` 分流工作群 / 单聊档。
fn load_groups(
    identity_by_id: &HashMap<String, (ColorU, String)>,
    identity_by_name: &HashMap<String, (ColorU, String)>,
    runtime_overrides: &HashMap<String, RuntimeState>,
) -> (Vec<RosterGroup>, Vec<RosterGroup>, usize) {
    let mut groups = Vec::new();
    let mut conversations = Vec::new();
    let mut corrupt = 0usize;

    let dir = groups_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return (groups, conversations, corrupt);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // S1 的坏档备份必须排除在外：它们是真实用户字节，被当群档解析只会变成第 N 份假状态。
        if is_backup_file(&path) {
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            corrupt += 1;
            log::error!(
                target: "agent_group",
                "roster_archive_unreadable path={}",
                path.display()
            );
            continue;
        };
        // 唯一解析入口：旧档归一化只在这里生效，视图不许再各解一遍。
        let Some(group) = cute_agent_group::AgentGroup::from_archive_json(&content) else {
            corrupt += 1;
            log::error!(
                target: "agent_group",
                "roster_archive_parse_failed path={} len={}",
                path.display(),
                content.len()
            );
            continue;
        };

        // 成员只解析一次：数量、头像色、后端 id 全部来自同一次查表（避免 R4 那类口径分叉）。
        let members: Vec<RosterMember> = group
            .members
            .values()
            .map(|m| {
                // C5：身份解析以 **agent_id 为权威键**（改名/重名都不再断链或串色）；
                // 只有历史成员（无 agent_id）才退到按名兜底。都查不到 = 幽灵/外部成员：
                // 色走稳定哈希、后端留空（调用方据此回退首字母，不假装知道它是哪家 CLI）。
                let identity = m
                    .agent_id
                    .as_deref()
                    .and_then(|id| identity_by_id.get(id))
                    .or_else(|| identity_by_name.get(&m.name))
                    .cloned();
                let (color, backend_id) =
                    identity.unwrap_or_else(|| (color_from_string(&m.name), String::new()));
                RosterMember {
                    name: m.name.clone(),
                    color,
                    backend_id,
                }
            })
            .collect();

        let task_statuses: Vec<cute_agent_group::TaskStatus> =
            group.active_tasks.iter().map(|t| t.status.clone()).collect();
        let task_total = task_statuses.len();
        let task_done = task_statuses
            .iter()
            .filter(|s| matches!(s, cute_agent_group::TaskStatus::Completed))
            .count();

        let key = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(group.name.as_str())
            .to_string();
        let runtime = runtime_overrides
            .get(&key)
            .copied()
            .unwrap_or(RuntimeState::Inactive);

        // 单聊档判定：**权威 kind 优先**；只有旧档（`kind` 字段缺失被 serde 填成 Workgroup）
        // 才退到窄兜底——恰好 1 名成员且群名符合程序生成的 `与 {x} 的会话` 格式。
        // 不加这层兜底的话，升级前用旧版本建过的单聊会**重新冒回右栏工作群列表**。
        let is_solo = group.kind == cute_agent_group::GroupKind::AgentConversation
            || (group.kind == cute_agent_group::GroupKind::Workgroup
                && group.members.len() == 1
                && group.name.starts_with("与 ")
                && group.name.ends_with(" 的会话"));

        // 群色哈希必须在 `key` 被 move 进结构体之前算（字面量按书写顺序求值）。
        let group_avatar_color = color_from_string(&key);

        let roster = RosterGroup {
            key,
            // 展示名单点回落：旧档 display_name 为空 → 主键（否则会显示空白）。
            display: group.display_label(),
            // F4：群描述读权威存档字段（空串视作"未填"→ None，与 Option 语义一致，
            // 视图不许再猜）。O13 的恒 None 兜底就此退役。
            description: if group.description.trim().is_empty() {
                None
            } else {
                Some(group.description.clone())
            },
            members,
            // 群色暂只能哈希主键（无权威字段，见结构体注释）。
            avatar_color: group_avatar_color,
            status: GroupStatus2::derive(&task_statuses, runtime),
            task_total,
            task_done,
            updated_at: group.updated_at,
            is_solo_conversation: is_solo,
        };
        if roster.is_solo_conversation {
            conversations.push(roster);
        } else {
            groups.push(roster);
        }
    }
    (groups, conversations, corrupt)
}

/// 落盘的 `[u8;4]` → `ColorU`。alpha 为 0 视为脏数据，按不透明处理
/// （历史上没有写入口，默认值才是主路径）。
fn color_from_bytes(bytes: &[u8; 4]) -> ColorU {
    let alpha = if bytes[3] == 0 { 255 } else { bytes[3] };
    ColorU {
        r: bytes[0],
        g: bytes[1],
        b: bytes[2],
        a: alpha,
    }
}

/// 稳定哈希兜底色：**只**用于查不到 `AgentConfig` 的成员（幽灵成员 / 外部成员）。
/// 有权威色时必须用权威色 —— 两处各算一套正是"同名不同色"的根因。
fn color_from_string(s: &str) -> ColorU {
    const PALETTE: [(u8, u8, u8); 8] = [
        (99, 102, 241), // indigo
        (236, 72, 153), // pink
        (34, 197, 94),  // green
        (251, 146, 60), // orange
        (59, 130, 246), // blue
        (168, 85, 247), // purple
        (20, 184, 166), // teal
        (244, 63, 94),  // rose
    ];
    let hash = s.bytes().fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
    let (r, g, b) = PALETTE[(hash as usize) % PALETTE.len()];
    ColorU { r, g, b, a: 255 }
}

/// 供视图把名册展示名安全取出（永不空白）。
pub fn display_or_fallback(display: &str, key: &str) -> String {
    let trimmed = display.trim();
    if trimmed.is_empty() {
        key.to_string()
    } else {
        trimmed.to_string()
    }
}

/// 备份/派生文件的判定：`.json.corrupt-<ts>` 不应被当成群档。
pub fn is_backup_file(path: &PathBuf) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.contains(".corrupt-"))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- 可用性轴：全分支确定性覆盖，不依赖本机装了哪些 CLI ----
    #[test]
    fn availability_never_treats_installed_but_signed_out_as_ready() {
        assert_eq!(
            AgentAvailability::from_backend(false, None),
            AgentAvailability::Missing
        );
        assert_eq!(
            AgentAvailability::from_backend(false, Some(true)),
            AgentAvailability::Missing,
            "未装就未装，登录态不该把它翻成可用"
        );
        assert_eq!(
            AgentAvailability::from_backend(true, Some(false)),
            AgentAvailability::NeedsAuth
        );
        assert_eq!(
            AgentAvailability::from_backend(true, Some(true)),
            AgentAvailability::Ready
        );
        // 探测不到登录态 → 按可用（各家凭证检查口径不一，误报"需登录"会挡死能用的 agent）
        assert_eq!(
            AgentAvailability::from_backend(true, None),
            AgentAvailability::Ready
        );
    }

    // ---- 群状态：口径必须区分"有活儿/有麻烦/全干完/没活儿" ----
    use cute_agent_group::TaskStatus as T;

    #[test]
    fn group_status_distinguishes_pending_running_and_trouble() {
        assert_eq!(
            GroupStatus2::derive(&[], RuntimeState::Inactive),
            GroupStatus2::Idle,
            "无任务 = 空闲，不是'已暂停'那种假状态"
        );
        assert_eq!(
            GroupStatus2::derive(&[T::Pending], RuntimeState::Inactive),
            GroupStatus2::Active
        );
        assert_eq!(
            GroupStatus2::derive(&[T::InProgress, T::Completed], RuntimeState::Inactive),
            GroupStatus2::Active
        );
        assert_eq!(
            GroupStatus2::derive(&[T::Completed, T::Completed], RuntimeState::Inactive),
            GroupStatus2::Completed
        );
        // 运行态优先于一切（活模型说了算）
        assert_eq!(
            GroupStatus2::derive(&[T::Completed], RuntimeState::Running),
            GroupStatus2::Running
        );
        // Failed/Cancelled 必须显性化：重启时 InProgress 会被归一化成 Cancelled，
        // 若当成"没事"，用户永远看不到"上次有活儿被打断"。
        assert_eq!(
            GroupStatus2::derive(&[T::Cancelled, T::Completed], RuntimeState::Inactive),
            GroupStatus2::Trouble
        );
        assert_eq!(
            GroupStatus2::derive(&[T::Failed, T::InProgress], RuntimeState::Inactive),
            GroupStatus2::Trouble,
            "有失败比有在跑更需要被看到"
        );
    }

    #[test]
    fn display_fallback_never_yields_blank() {
        assert_eq!(display_or_fallback("", "grp"), "grp");
        assert_eq!(display_or_fallback("   ", "grp"), "grp");
        assert_eq!(display_or_fallback("开发组", "grp"), "开发组");
    }

    #[test]
    fn backup_files_are_not_treated_as_archives() {
        assert!(is_backup_file(&PathBuf::from("开发组.json.corrupt-1700")));
        assert!(!is_backup_file(&PathBuf::from("开发组.json")));
    }

    #[test]
    fn palette_fallback_is_stable_and_opaque() {
        let a = color_from_string("ghost-member");
        let b = color_from_string("ghost-member");
        assert_eq!((a.r, a.g, a.b, a.a), (b.r, b.g, b.b, b.a), "同名必须同色，否则头像会跳");
        assert_eq!(a.a, 255, "兜底色不得带透明");
    }

    #[test]
    fn authoritative_color_alpha_zero_is_rendered_opaque() {
        // 历史上没有写入口，默认值可能带 0 alpha → 直接渲会变成隐形头像。
        let c = color_from_bytes(&[1, 2, 3, 0]);
        assert_eq!(c.a, 255);
        assert_eq!((c.r, c.g, c.b), (1, 2, 3));
    }

    // ================= R-1 集成：真档 → 真派生（不再只测纯函数） =================
    //
    // 这一组是本轮方法论的落地点：上一版 `group_status_from_tasks` 单测全绿却空转，
    // 因为断言的是"纯函数对字面量输入的输出"，而**没人验证输入的数据源有生产者**。
    // 下面全部用权威写入器（`AgentStorage::save` / `create_group_archive` /
    // `open_task_for` + 模型 Drop 刷盘）造出真存档，再走 `Roster::build` 读回来断言。

    fn isolated_data_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cute-roster-tests-{}/{tag}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // 名册读写与群存档共用 crate 的单一根（A0-1），设这一处即可整体隔离。
        cute_agent_group::storage::set_test_data_dir(dir.clone());
        dir
    }

    fn save_agent(name: &str, backend: &str, color: [u8; 4]) -> String {
        let mut cfg = cute_agent_group::AgentConfig::new(name.to_string());
        cfg.model = backend.to_string();
        cfg.avatar_color = color;
        cute_agent_group::AgentStorage::save(&cfg).unwrap();
        cfg.id.clone()
    }

    /// 假可用性表：不跑真实 `detect_local_agents`（它会起子进程，结果随本机装的 CLI 变，
    /// 那样测试不可重复）。键是 `AgentConfig.model` 里存的 harness id。
    fn avail(entries: &[(&str, Option<bool>)]) -> HashMap<String, Option<bool>> {
        entries
            .iter()
            .map(|(id, signed)| (id.to_string(), *signed))
            .collect()
    }

    #[test]
    fn roster_reads_authoritative_agent_fields_not_derived_shadows() {
        isolated_data_dir("agent_authoritative");
        let a1 = save_agent("翻译官", "claude", [10, 200, 30, 255]);
        let _a2 = save_agent("无后端", "", [1, 2, 3, 255]);

        let roster = Roster::build(avail(&[("claude", Some(true))]), HashMap::new());
        assert_eq!(roster.agents.len(), 2);

        let translator = roster
            .agents
            .iter()
            .find(|a| a.name == "翻译官")
            .expect("应读到真档里的 agent");
        // 头像色必须是落盘的权威值，不是文件名哈希（此前左栏自己哈希 → 两处不同色）。
        assert_eq!(
            (
                translator.avatar_color.r,
                translator.avatar_color.g,
                translator.avatar_color.b
            ),
            (10, 200, 30),
            "头像色必须来自 AgentConfig.avatar_color 本身"
        );
        assert_eq!(translator.availability, AgentAvailability::Ready);
        assert!(!translator.id.is_empty(), "主键应是 AgentConfig.id（{a1}）");

        // 没绑后端 ≠ 后端未安装：两个语义必须分开，否则提示会误导用户去装本来装好的东西。
        let no_backend = roster.agents.iter().find(|a| a.name == "无后端").unwrap();
        assert_eq!(no_backend.availability, AgentAvailability::Unknown);
    }

    #[test]
    fn roster_group_status_reflects_real_tasks_not_constant() {
        // 这条直接打脸上一版的空转：状态必须随真实任务变化，而不是恒返回同一个值。
        isolated_data_dir("group_status_real_tasks");
        let a1 = save_agent("开发", "claude", [9, 9, 9, 255]);
        crate::pane_group::pane::agent_group_model::create_group_archive("开发组", &[a1.clone()])
            .unwrap();

        let empty = Roster::build(avail(&[("claude", Some(true))]), HashMap::new());
        let g = empty.groups.iter().find(|g| g.key == "开发组").unwrap();
        assert_eq!(g.members.len(), 1, "成员来自群档，不是二次扫盘");
        assert_eq!(g.task_total, 0);
        assert_eq!(g.status, GroupStatus2::Idle, "没任务时是空闲（不是假'已暂停'）");

        // 用权威路径派一个真任务：模型 open_task_for 会 push active_tasks，
        // Drop 时同步刷盘 —— 这就是"生产者存在"的实证。
        {
            let mut model = crate::pane_group::pane::agent_group_model::AgentGroupModel::new(
                "开发组".into(),
            );
            let member_id = model
                .group
                .find_member_by_name("开发")
                .expect("建群应已写入真成员")
                .member_id
                .clone();
            let task_id = model
                .open_task_for(&member_id, "看一下登录模块".to_string())
                .expect("派工应成功");
            assert!(!task_id.is_empty());
        } // Drop → 同步落盘

        let after = Roster::build(avail(&[("claude", Some(true))]), HashMap::new());
        let g2 = after.groups.iter().find(|g| g.key == "开发组").unwrap();
        assert_eq!(g2.task_total, 1, "真任务必须被名册读到（上一版这里恒 0）");
        assert_ne!(
            g2.status,
            GroupStatus2::Idle,
            "有任务后状态必须改变，否则仍是空转实现"
        );
    }

    #[test]
    fn roster_separates_solo_conversation_from_workgroups() {
        // 右栏污染（P1/R8）的正解：按权威 `kind` 分流，不再靠群名格式猜。
        isolated_data_dir("solo_conversation_split");
        let a1 = save_agent("翻译官", "claude", [5, 5, 5, 255]);
        crate::pane_group::pane::agent_group_model::create_group_archive("正式群", &[a1.clone()])
            .unwrap();
        crate::pane_group::pane::agent_group_model::ensure_agent_conversation_group(&a1).unwrap();

        let roster = Roster::build(avail(&[("claude", Some(true))]), HashMap::new());
        assert_eq!(
            roster.groups.iter().map(|g| g.key.as_str()).collect::<Vec<_>>(),
            vec!["正式群"],
            "单聊档绝不能再出现在工作群列表里"
        );
        assert_eq!(roster.conversations.len(), 1, "单聊档应被单独收着而不是丢弃");
        assert!(roster.conversations[0].is_solo_conversation);
    }

    #[test]
    fn roster_reports_corrupt_archives_instead_of_silently_skipping() {
        // A0-3：读侧不许再把坏档当"没有这个群"静略过（那是假"群消失了"）。
        isolated_data_dir("corrupt_reported");
        let a1 = save_agent("好群主", "claude", [7, 7, 7, 255]);
        crate::pane_group::pane::agent_group_model::create_group_archive("好群", &[a1]).unwrap();
        let bad = groups_dir().join("坏群.json");
        std::fs::write(&bad, "{\"name\":\"坏群\",\"members\":{").unwrap();

        let roster = Roster::build(avail(&[("claude", Some(true))]), HashMap::new());
        assert_eq!(roster.corrupt_archives, 1, "坏档必须被计数上报");
        assert_eq!(roster.groups.len(), 1, "坏档不该变成一个空群混进列表");
        assert!(roster.groups.iter().all(|g| g.key != "坏群"));
    }

    /// C5（R-1）：群成员头像色/后端必须按 **agent_id** 解析，改名不断链。
    /// 做法是真建群（成员带 agent_id + 建档时的旧名），再把 config 改名+改色（不碰群档），
    /// 断言名册里的成员色跟着 config 走 —— 若仍按名查，旧名已不在表中会退化成哈希色（挂）。
    #[test]
    fn member_identity_resolves_by_agent_id_surviving_rename() {
        isolated_data_dir("member_identity_by_id");
        // 建档时名为「旧名」、色绿。
        let mut cfg = cute_agent_group::AgentConfig::new("旧名".to_string());
        cfg.model = "claude".to_string();
        cfg.avatar_color = [0, 200, 0, 255];
        cute_agent_group::AgentStorage::save(&cfg).unwrap();
        let id = cfg.id.clone();
        crate::pane_group::pane::agent_group_model::create_group_archive("协作群", &[id.clone()])
            .unwrap();

        // 基线：按 id 解析，成员应是绿色。
        let before = Roster::build(avail(&[("claude", Some(true))]), HashMap::new());
        let g = before.groups.iter().find(|g| g.key == "协作群").unwrap();
        let m = g.members.iter().find(|m| m.name == "旧名").unwrap();
        assert_eq!((m.color.r, m.color.g, m.color.b), (0, 200, 0), "初始按 id 解析应为绿");
        assert_eq!(m.backend_id, "claude", "后端也应随 id 解析出来");

        // 改名 + 改色（蓝），**不动群档**（模拟"没跑改名级联"的历史/漂移档）。
        let mut cfg2 = cfg.clone();
        cfg2.name = "新名".to_string();
        cfg2.avatar_color = [0, 0, 255, 255];
        cute_agent_group::AgentStorage::save(&cfg2).unwrap();

        let after = Roster::build(avail(&[("claude", Some(true))]), HashMap::new());
        let g = after.groups.iter().find(|g| g.key == "协作群").unwrap();
        // 群档里成员名仍是「旧名」，但 agent_id 命中改名后的 config → 色应更新为蓝。
        let m = g.members.iter().find(|m| m.name == "旧名").expect("成员名仍是建档时的旧名");
        assert_eq!(
            (m.color.r, m.color.g, m.color.b),
            (0, 0, 255),
            "成员色必须按 agent_id 跟随 config 改名改色（按名查会退化成哈希色）"
        );
        assert_eq!(m.backend_id, "claude", "后端同样按 id 命中");
    }

    /// 旧档兜底：升级前写的单聊档没有 `kind` 字段（serde 填成 Workgroup），
    /// 必须仍被认成单聊、不回流到右栏工作群列表。
    #[test]
    fn legacy_solo_archive_without_kind_is_still_excluded() {
        isolated_data_dir("legacy_solo_without_kind");
        let a1 = save_agent("翻译官", "claude", [4, 4, 4, 255]);
        // 模拟旧版本产物：按旧命名写档，然后把 kind 字段从 JSON 里抹掉。
        let legacy_name = format!("与 {} 的会话", "翻译官");
        crate::pane_group::pane::agent_group_model::create_group_archive(
            &legacy_name,
            &[a1.clone()],
        )
        .unwrap();
        let path =
            crate::pane_group::pane::agent_group_model::group_state_path(&legacy_name);
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        v.as_object_mut().unwrap().remove("kind");
        std::fs::write(&path, v.to_string()).unwrap();

        let roster = Roster::build(avail(&[("claude", Some(true))]), HashMap::new());
        assert!(
            roster.groups.is_empty(),
            "无 kind 的旧单聊档不该回到工作群列表，实得 {:?}",
            roster.groups.iter().map(|g| g.key.clone()).collect::<Vec<_>>()
        );
        assert_eq!(roster.conversations.len(), 1, "仍应被单独收着而不是丢弃");
    }

    #[test]
    fn runtime_override_wins_over_archive_tasks() {
        // 运行态与存档任务分属两轴：有活模型在跑时必须显示"进行中"
        // （存档里读不到 Working —— 加载会把 Working 重置成 Waiting，实测确认）。
        isolated_data_dir("runtime_override");
        let a1 = save_agent("成员甲", "claude", [3, 3, 3, 255]);
        crate::pane_group::pane::agent_group_model::create_group_archive("覆盖组", &[a1]).unwrap();

        let mut overrides = HashMap::new();
        overrides.insert("覆盖组".to_string(), RuntimeState::Running);
        let roster = Roster::build(avail(&[("claude", Some(true))]), overrides);
        let g = roster.groups.iter().find(|g| g.key == "覆盖组").unwrap();
        assert_eq!(g.status, GroupStatus2::Running);
    }
}
