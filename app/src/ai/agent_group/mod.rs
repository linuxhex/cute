//! 「工作群」能力在 app 侧的接入点：角色定义的装载与注入方式判定。
//!
//! 这里刻意只做两件**没有 UI 也能成立**的事：
//!
//! 1. **装载角色**：角色来自 `data_dir()/agent_group/roles/*.md`（载体与解析在
//!    `panel_agent_group::roles_file`，契约校验在 `panel_agent_group::contract`）。
//!    文件形态就是生产者——不用先做角色管理 UI，也就不会出现「UI 上有字段但没人能写」
//!    那类空转（本仓最贵的一次方法论错误就是这么来的）。
//! 2. **判定注入方式**：同一个 persona 在不同 harness 上的可达性差别很大，判定必须
//!    单点（见 [`persona`]），两条起会话的路径都消费同一个结论，不在各处各写一遍。
//!
//! 注意 `data_dir()` 在 macOS 上可能给出**相对路径**（`panel_core/src/paths.rs:103-104`
//! 自己有 TODO 承认这点），所以这里返回的路径一律先 canonicalize 再用；头像之类要喂给
//! 渲染层的更是要规范成绝对路径，否则同一个角色在两次启动里解析到不同位置。

pub(crate) mod bindings;
pub(crate) mod persona;

use std::path::{Path, PathBuf};

use panel_agent_group::{Role, Task, TaskId, TaskStatus};

/// 角色定义目录：`<data_dir>/agent_group/roles`。
pub(crate) fn roles_dir() -> PathBuf {
    let dir = panel_core::paths::data_dir()
        .join("agent_group")
        .join("roles");
    // 相对路径在这里就钉死成绝对路径；拿不到（目录还不存在且父链不可解析）时原样返回，
    // 由装载函数按「目录不存在 = 空结果」处理。
    dunce::canonicalize(&dir).unwrap_or(dir)
}

/// 群定义目录：`<data_dir>/agent_group/groups`。
pub(crate) fn groups_dir() -> PathBuf {
    let dir = panel_core::paths::data_dir()
        .join("agent_group")
        .join("groups");
    dunce::canonicalize(&dir).unwrap_or(dir)
}

/// 任务板目录：`<data_dir>/agent_group/tasks`（U6 文件式载体，口径同群档）。
pub(crate) fn tasks_dir() -> PathBuf {
    let dir = panel_core::paths::data_dir()
        .join("agent_group")
        .join("tasks");
    dunce::canonicalize(&dir).unwrap_or(dir)
}

/// 一次按名字查群的结果。三种都要能给出**可读的下一步**，不许只回 `None`。
pub(crate) enum GroupLookup {
    Found(panel_agent_group::Group),
    /// 名字不在名单里——附带现有可选名字，用户能立刻看出是拼错了还是没建过。
    NotFound {
        available: Vec<String>,
    },
    /// 目录里有文件被拒（frontmatter 写坏了）。这时**不能**当成「没有群」，
    /// 否则用户的群管理入口会静默落到「空列表」那条路上。
    Broken {
        reasons: Vec<String>,
    },
}

/// 按 `name` 精确查群。
pub(crate) fn lookup_group(name: &str) -> GroupLookup {
    let outcome = panel_agent_group::groups_file::load_groups_dir(&groups_dir());
    if let Some(group) = outcome.groups.iter().find(|g| g.display_name == name) {
        return GroupLookup::Found(group.clone());
    }
    if !outcome.errors.is_empty() {
        return GroupLookup::Broken {
            reasons: outcome
                .errors
                .iter()
                .map(|error| error.reason.clone())
                .collect(),
        };
    }
    let mut available: Vec<String> = outcome
        .groups
        .iter()
        .map(|group| group.display_name.clone())
        .collect();
    available.sort();
    GroupLookup::NotFound { available }
}

/// 一次按名字查角色的结果。三种都要能给出**可读的下一步**，不许只回 `None`。
pub(crate) enum RoleLookup {
    Found(Role),
    /// 名字不在名单里——附带现有可选名字，用户能立刻看出是拼错了还是没建过。
    /// 不单独存「请求的名字」：调用方本来就握着它，多一份只会产生没人读的死字段。
    NotFound {
        available: Vec<String>,
    },
    /// 目录里有文件被拒（frontmatter 写坏了）。这时**不能**当成「没有角色」，
    /// 否则用户的 `--role 审查` 会静默落到「没有 persona」那条路上。
    Broken {
        reasons: Vec<String>,
    },
}

/// 按 `name` 精确查角色。
pub(crate) fn lookup_role(name: &str) -> RoleLookup {
    let outcome = panel_agent_group::roles_file::load_roles_dir(&roles_dir());
    if let Some(role) = outcome.roles.iter().find(|role| role.name == name) {
        return RoleLookup::Found(role.clone());
    }
    if !outcome.errors.is_empty() {
        return RoleLookup::Broken {
            reasons: outcome
                .errors
                .iter()
                .map(|error| error.to_string())
                .collect(),
        };
    }
    let mut available: Vec<String> = outcome.roles.iter().map(|role| role.name.clone()).collect();
    available.sort();
    RoleLookup::NotFound { available }
}

// ---------------------------------------------------------------------------
// 派工写路径（U7）：运行时是任务档的**生产者**，载体仍是唯一真相。
// ---------------------------------------------------------------------------

/// 派工写路径的统一出口。`Rejection` 把「哪一步没过」说清楚——调用方拿到的是
/// 可读原因，不是一个静默失败（口径同 R-3：坏要可见）。
pub(crate) enum DispatchError {
    /// 任务 id 在载体目录里对不上任何可解析的档。
    UnknownTask,
    /// 整表重读或回读校验被拒（逐档原因在里面）。
    Carrier(String),
}

impl std::fmt::Display for DispatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownTask => write!(f, "任务不存在于任务板载体"),
            Self::Carrier(reason) => write!(f, "{reason}"),
        }
    }
}

/// 新建任务并落盘（status 由调用方显式给——状态不从依赖边反推）。
pub(crate) fn dispatch_create(task: &Task) -> Result<PathBuf, DispatchError> {
    panel_agent_group::tasks_file::write_task_file(&tasks_dir(), task)
        .map_err(|e| DispatchError::Carrier(e.reason))
}

/// 删任务档：只认 frontmatter `id`（文件名 `<slug>--<id8>` 不是主键），
/// 同名多档全部删除；返回删掉的档数。悬空依赖边不用这里管——
/// 加载侧 [`panel_agent_group::tasks_file::reconcile_edges`] 整表兜底。
pub(crate) fn dispatch_delete(task_id: &TaskId) -> Result<usize, DispatchError> {
    let dir = tasks_dir();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(DispatchError::UnknownTask);
        }
        Err(e) => {
            return Err(DispatchError::Carrier(format!("读任务目录失败：{e}")));
        }
    };
    let mut removed = 0usize;
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue; // 不可读档由加载侧计错，这里不冒充它的 id
        };
        let Ok(task) = panel_agent_group::tasks_file::parse_task_file(&path, &text) else {
            continue;
        };
        if task.id == *task_id {
            match std::fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(e) => {
                    return Err(DispatchError::Carrier(format!(
                        "删除任务档失败 {}：{e}",
                        path.display()
                    )));
                }
            }
        }
    }
    if removed == 0 {
        return Err(DispatchError::UnknownTask);
    }
    Ok(removed)
}

/// 改状态：读档 → `set_status`（仅变化时 bump `updated_at`）→ 原子重写 → 整表回读自证。
/// 回读不符即报 `Carrier`，绝不静默半写。
pub(crate) fn dispatch_set_status(
    task_id: &TaskId,
    status: TaskStatus,
) -> Result<(), DispatchError> {
    let dir = tasks_dir();
    let path = find_task_path(&dir, task_id).ok_or(DispatchError::UnknownTask)?;
    let text = std::fs::read_to_string(&path)
        .map_err(|e| DispatchError::Carrier(format!("读取失败：{e}")))?;
    let mut task = panel_agent_group::tasks_file::parse_task_file(&path, &text)
        .map_err(|e| DispatchError::Carrier(e.reason))?;
    task.set_status(status);
    panel_agent_group::tasks_file::write_task_file(&dir, &task)
        .map_err(|e| DispatchError::Carrier(e.reason))?;
    // 写后自证：新档必须能按同一 id 解析回来且状态一致。
    let written = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| panel_agent_group::tasks_file::parse_task_file(&path, &t).ok());
    match written {
        Some(t) if t.status == status && t.id == task.id => Ok(()),
        Some(_) => Err(DispatchError::Carrier("回读状态与写入不一致".to_owned())),
        None => Err(DispatchError::Carrier("回读任务档解析失败".to_owned())),
    }
}

fn find_task_path(dir: &Path, task_id: &TaskId) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(task) = panel_agent_group::tasks_file::parse_task_file(&path, &text) {
            if task.id == *task_id {
                return Some(path);
            }
        }
    }
    None
}

/// U12：写一条依赖边（`blocked` 被 `blocker` 挡住）。契约纪律「变更后整表重读」的落点：
/// 先整表加载 → board.add_dependency 双向边（幂等、自环/未知拒）→ **两端任务档都重写**
/// （单边只改一面就是增量替换必漏另一条的老坑）→ 按 id 回读两面自证。
pub(crate) fn dispatch_add_dependency(
    blocked: &TaskId,
    blocker: &TaskId,
) -> Result<(), DispatchError> {
    let dir = tasks_dir();
    let outcome = panel_agent_group::tasks_file::load_tasks_dir(&dir);
    let mut board = outcome.board;
    board
        .add_dependency(blocked, blocker)
        .map_err(|e| DispatchError::Carrier(e.to_string()))?;
    for id in [blocked, blocker] {
        let task = board
            .get(id)
            .ok_or_else(|| DispatchError::Carrier(format!("回读缺任务 {id}")))?
            .clone();
        panel_agent_group::tasks_file::write_task_file(&dir, &task)
            .map_err(|e| DispatchError::Carrier(e.reason))?;
    }
    // 写后整表重读自证：边必须从载体里重新长出来，不靠内存态冒充。
    let after = panel_agent_group::tasks_file::load_tasks_dir(&dir).board;
    let ok = after
        .get(blocked)
        .is_some_and(|t| t.blocked_by.contains(blocker))
        && after
            .get(blocker)
            .is_some_and(|t| t.blocks.contains(blocked));
    if ok {
        Ok(())
    } else {
        Err(DispatchError::Carrier("回读依赖边与写入不一致".to_owned()))
    }
}

/// U12：删一条依赖边，同样两面一起重写 + 整表回读自证。
pub(crate) fn dispatch_remove_dependency(
    blocked: &TaskId,
    blocker: &TaskId,
) -> Result<(), DispatchError> {
    let dir = tasks_dir();
    let outcome = panel_agent_group::tasks_file::load_tasks_dir(&dir);
    let mut board = outcome.board;
    board.remove_dependency(blocked, blocker);
    for id in [blocked, blocker] {
        let Some(task) = board.get(id).cloned() else {
            continue;
        };
        panel_agent_group::tasks_file::write_task_file(&dir, &task)
            .map_err(|e| DispatchError::Carrier(e.reason))?;
    }
    let after = panel_agent_group::tasks_file::load_tasks_dir(&dir).board;
    let gone = after
        .get(blocked)
        .is_none_or(|t| !t.blocked_by.contains(blocker))
        && after
            .get(blocker)
            .is_none_or(|t| !t.blocks.contains(blocked));
    if gone {
        Ok(())
    } else {
        Err(DispatchError::Carrier("回读仍残留依赖边".to_owned()))
    }
}

// ---------------------------------------------------------------------------
// U8：会话事件 → 任务档（派工链的**真生产者**，不是测试面）
// ---------------------------------------------------------------------------

/// 处理一次 CLI 会话状态变化。`from` = 只动处于该状态的任务（缺省 pending）：
/// InProgress→进行中认 pending，Success→已完成认**进行中**——同一 agent 多工并行时，
/// 「跑完」收口的是它正在干的那件，不是最早派出去的那件（首版恒认 pending，
/// S15d 实测 w2 空即此坑）。认领键与 U4a/坐下链同法：assignee 的 agent 段与会话裸键一致才动。
/// **无匹配即零写入**（R-1：没有上游声明的事实不进载体）；返回动作列表 = 确实写动了载体，
/// 调用方据此失效缓存 + log。
pub(crate) fn handle_session_event(
    agent_key: &str,
    status: panel_agent_group::TaskStatus,
    from: Option<panel_agent_group::TaskStatus>,
) -> Vec<String> {
    let dir = tasks_dir();
    let outcome = panel_agent_group::tasks_file::load_tasks_dir(&dir);
    let wanted = from.unwrap_or(panel_agent_group::TaskStatus::Pending);
    let mut actions = Vec::new();
    for task in outcome.board.tasks.values() {
        if task.status != wanted {
            continue;
        }
        let Some(assignee) = task.assignee.as_ref() else {
            continue;
        };
        // assignee 形态 "agent" 或 "agent::角色"；带 :: 时按段比对，宁可漏更新不可错改别人的工。
        let owner = assignee.as_str().split("::").next().unwrap_or("");
        if owner != agent_key {
            continue;
        }
        let mut next = task.clone();
        next.set_status(status);
        match panel_agent_group::tasks_file::write_task_file(&dir, &next) {
            Ok(_) => actions.push(format!("{} -> {:?}", task.id.as_str(), status)),
            Err(e) => {
                log::warn!("派工状态落盘失败 {}：{}", task.id.as_str(), e.reason);
            }
        }
    }
    actions
}
