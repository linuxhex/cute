//! 任务板的**文件式载体**：`tasks/<slug>--<id8>.md`，全部信息在 frontmatter。
//!
//! 形状照 [`crate::groups_file`]（已验证的先例）：文件形态让「任务有真生产者」
//! 不需要先做 UI——用户或 agent 写一个 `.md` 就是派工。没有载体的契约字段就是
//! `SeatBoard` 死层形状（本仓教训），所以任务落盘与 [`load_tasks_dir`] 成对出现。
//!
//! ## 与群档同源的死规矩
//!
//! 1. **文件名不是主键**：`<slug>--<id8>` 只为人读与去重，`id` 从 frontmatter 读，
//!    绝不从 slug 反推。
//! 2. **未知键一律报错、坏档逐条带原因、加载结果报拒绝计数**（R-3）。
//! 3. **依赖边单值化**：frontmatter 的 `blocks` / `blocked_by` 各只有一个任务 id
//!    （panel store.ts 的 `linkTask(taskId, dependsOn)` 一次也只建一条边）。要表达
//!    多前置就写多个下游档。**不自动解挡**：上游 completed 不把下游 blocked 弹回
//!    pending——status 只认显式写入（恒显 Paused 那类 bug 的形状就是从边反推状态）。
//!
//! `session_id` 仅在绑定后写入。旧版读取器会以未知键拒绝带此键的整份任务档；
//! 先升级所有读取器，再启用绑定写入。
//!
//! 时间戳不进文件格式（同群档：明文可 diff，避免每次扫描抖动）。

pub mod dispatch;

use std::path::{Path, PathBuf};
use std::{fs, io::Write};

use crate::contract::{
    AgentId, GroupId, TASK_DETAIL_MAX, TASK_TITLE_MAX, Task, TaskBoard, TaskId, TaskStatus,
};
use crate::groups_file::{reject_unencodable, slugify};

/// frontmatter 允许的键。未知键报错，不静默忽略。
pub const SUPPORTED_KEYS: &[&str] = &[
    "id",
    "group",
    "title",
    "detail",
    "assignee",
    "session_id",
    "status",
    "blocks",
    "blocked_by",
];

/// 单档解析失败，原样回传调用方显示。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskFileError {
    pub path: PathBuf,
    /// 可直接展示给用户的原因。
    pub reason: String,
}

/// 一次目录加载的结果。拒绝原因逐条带、**计数必须报出来**（R-3）。
#[derive(Clone, Debug, Default)]
pub struct TasksLoadOutcome {
    pub board: TaskBoard,
    pub errors: Vec<TaskFileError>,
}

impl TasksLoadOutcome {
    pub fn summary(&self) -> String {
        format!(
            "加载任务 {} 个，拒绝 {} 个",
            self.board.tasks.len(),
            self.errors.len()
        )
    }
}

/// 新任务文件名：`<slug>--<id8>.md`（口径同 [`crate::groups_file::group_filename`]）。
pub fn task_filename(title: &str, task_id: &str) -> String {
    format!(
        "{}--{}.md",
        slug_title(title),
        task_id.chars().take(8).collect::<String>()
    )
}

/// 标题的 slug；空塌成 `task`（群档的空塌成 `group`，这里不能共用兜底词）。
fn slug_title(title: &str) -> String {
    let slug = slugify(title);
    if slug == "group" {
        "task".to_owned()
    } else {
        slug
    }
}

/// status 的线名（与 panel `TASK_STATUSES` 同字面量，serde 已是 snake_case）。
fn status_name(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Pending => "pending",
        TaskStatus::InProgress => "in_progress",
        TaskStatus::Completed => "completed",
        TaskStatus::Blocked => "blocked",
    }
}

fn parse_status(value: &str) -> Option<TaskStatus> {
    match value {
        "pending" => Some(TaskStatus::Pending),
        "in_progress" => Some(TaskStatus::InProgress),
        "completed" => Some(TaskStatus::Completed),
        "blocked" => Some(TaskStatus::Blocked),
        _ => None,
    }
}

/// 把任务渲染成 `.md` 文本（frontmatter，无正文）。空字段整行省略——
/// 读侧缺键即默认值，往返无损。
pub fn render_task_file(task: &Task) -> Result<String, TaskFileError> {
    let fail = |reason: String| TaskFileError {
        path: PathBuf::new(),
        reason,
    };
    if let Some(r) = reject_unencodable("任务标题", &task.title) {
        return Err(fail(r));
    }
    // detail 是多行自由文本：用块标量 `detail: |-` 承载，读出时剥掉每行两格缩进。
    // 控制字符（除换行）仍会破坏行结构，写侧拒绝。
    for ch in task.detail.chars() {
        if (ch.is_control() && ch != '\n') || ch == '\r' {
            return Err(fail(format!(
                "任务详情含换行以外的控制字符，frontmatter 表达不了：{:?}",
                task.title
            )));
        }
    }
    if task.blocks.len() > 1 {
        return Err(fail(
            "载体单值约定：blocks 只能写一个任务 id，多下游请分档".to_owned(),
        ));
    }
    if task.blocked_by.len() > 1 {
        return Err(fail(
            "载体单值约定：blocked_by 只能写一个任务 id，多前置请分档".to_owned(),
        ));
    }
    let mut out = String::from("---\n");
    out.push_str(&format!("id: {}\n", task.id.as_str()));
    if let Some(group_id) = &task.group_id {
        out.push_str(&format!("group: {}\n", group_id.as_str()));
    }
    out.push_str(&format!("title: {}\n", task.title));
    if !task.detail.is_empty() {
        out.push_str("detail: |-\n");
        for line in task.detail.split('\n') {
            out.push_str(&format!("  {line}\n"));
        }
    }
    if let Some(assignee) = &task.assignee {
        out.push_str(&format!("assignee: {}\n", assignee.as_str()));
    }
    if let Some(session_id) = &task.session_id {
        validate_session_id(session_id).map_err(|reason| fail(reason.to_owned()))?;
        out.push_str(&format!("session_id: {session_id}\n"));
    }
    out.push_str(&format!("status: {}\n", status_name(task.status)));
    if let Some(blocker) = task.blocked_by.first() {
        out.push_str(&format!("blocked_by: {}\n", blocker.as_str()));
    }
    if let Some(downstream) = task.blocks.first() {
        out.push_str(&format!("blocks: {}\n", downstream.as_str()));
    }
    out.push_str("---\n");
    Ok(out)
}

// 会话标识保持不透明，只限制现有单行标量语法无法原样读回的值。
fn validate_session_id(value: &str) -> Result<(), &'static str> {
    if value.is_empty()
        || value.trim() != value
        || value.chars().any(char::is_control)
        || value.starts_with(['\'', '"'])
        || value.ends_with(['\'', '"'])
        || matches!(value, "|" | "|-")
    {
        return Err("session_id 必须是可原样读回的非空单行标识");
    }
    Ok(())
}

/// 解析单个任务文件。未知键、缺 id/title、非法 status、超长字段都报明确原因。
///
/// **依赖悬空不在加载期拒**：`blocked_by` 指向不存在的任务是数据问题，由
/// [`TaskBoard::open_blockers`] 只数存在且未完成者来兜底；加载期硬拒会让一檔笔误
/// 拖红整表计数（R-3 要求的是可见，不是扩大拒绝面）。
pub fn parse_task_file(path: &Path, text: &str) -> Result<Task, TaskFileError> {
    let fail = |reason: String| TaskFileError {
        path: path.to_path_buf(),
        reason,
    };
    let trimmed = text.trim();
    if !trimmed.starts_with("---\n") && !trimmed.starts_with("---\r\n") {
        return Err(fail(
            "缺少 frontmatter：任务文件要以单独一行的 `---` 开头".to_owned(),
        ));
    }
    let rest = &trimmed[4..];
    let Some(end) = rest.find("\n---") else {
        return Err(fail(
            "frontmatter 没有闭合：缺少单独一行的 `---`".to_owned(),
        ));
    };
    let frontmatter = &rest[..end];

    // 逐行收集；detail 支持块标量 `|-`（后续更深缩进行归它）。
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut lines = frontmatter.lines().peekable();
    while let Some(raw) = lines.next() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        // 键只认顶格行（与写侧同口径）；缩进键是坏档。
        if line.starts_with(' ') || line.starts_with('\t') {
            return Err(fail(format!("frontmatter 键必须顶格（一行一键）：{line}")));
        }
        let Some((key, value)) = line.split_once(':') else {
            return Err(fail(format!("frontmatter 行不是 `键: 值` 形式：{line}")));
        };
        let key = key.trim().to_owned();
        let value = value.trim();
        if value == "|-" || value == "|" {
            if key == "session_id" {
                return Err(fail("session_id 不支持块标量".to_owned()));
            }
            let mut body: Vec<String> = Vec::new();
            while let Some(cont) = lines.peek() {
                let cont = cont.trim_end_matches('\r');
                // 顶格（非空白开头）= 下一个键，块结束，peek 不消费。
                if !cont.chars().next().is_some_and(char::is_whitespace) {
                    break;
                }
                // 写侧给详情每行补两格；正文自己的缩进也要往返保留。
                let dedented = if key == "detail" {
                    cont.strip_prefix("  ").unwrap_or_else(|| cont.trim_start())
                } else {
                    cont.trim_start()
                };
                body.push(dedented.to_owned());
                lines.next();
            }
            fields.push((key, body.join("\n")));
            continue;
        }
        let value = value.trim_matches('"').trim_matches('\'').to_owned();
        fields.push((key, value));
    }

    let mut id: Option<String> = None;
    let mut group: Option<String> = None;
    let mut title: Option<String> = None;
    let mut detail = String::new();
    let mut assignee: Option<String> = None;
    let mut session_id = None;
    let mut status = TaskStatus::Pending;
    let mut blocks: Option<String> = None;
    let mut blocked_by: Option<String> = None;
    for (key, value) in fields {
        match key.as_str() {
            "id" => id = Some(value),
            "group" => group = Some(value),
            "title" => title = Some(value),
            "detail" => detail = value,
            "assignee" => assignee = Some(value),
            "session_id" => {
                validate_session_id(&value).map_err(|reason| fail(reason.to_owned()))?;
                if session_id.replace(value).is_some() {
                    return Err(fail("重复的 session_id".to_owned()));
                }
            }
            "status" => {
                status = parse_status(&value).ok_or_else(|| {
                    fail(format!("非法 status `{value}`；支持 {TASK_STATUS_NAMES}"))
                })?
            }
            "blocks" => blocks = Some(value),
            "blocked_by" => blocked_by = Some(value),
            other => {
                return Err(fail(format!(
                    "未知 frontmatter 键 `{other}`；支持的键只有 {}",
                    SUPPORTED_KEYS.join(", ")
                )));
            }
        }
    }

    let task_id = id
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| fail("frontmatter 里必须有非空 id（任务主键）".to_owned()))?;
    let title = title
        .filter(|v| !v.trim().is_empty() && v.chars().count() <= TASK_TITLE_MAX)
        .ok_or_else(|| fail(format!("任务标题必须非空且不超过 {TASK_TITLE_MAX} 字")))?;
    if detail.chars().count() > TASK_DETAIL_MAX {
        return Err(fail(format!(
            "任务详情超过 {TASK_DETAIL_MAX} 字：{}",
            detail.chars().count()
        )));
    }

    let parsed_id = TaskId::build(task_id).map_err(|e| fail(format!("任务 id 非法：{e}")))?;
    let group_id = match group.filter(|v| !v.trim().is_empty()) {
        Some(v) => Some(GroupId::build(v).map_err(|e| fail(format!("群 id 非法：{e}")))?),
        None => None,
    };
    let mut task = Task::new(&title, &detail, group_id).map_err(|e| fail(e.to_string()))?;
    task.id = parsed_id;
    task.status = status;
    task.session_id = session_id;
    if let Some(a) = assignee.filter(|v| !v.trim().is_empty()) {
        task.assignee =
            Some(AgentId::build(a).map_err(|e| fail(format!("派工对象 id 非法：{e}")))?);
    }
    if let Some(b) = blocked_by.filter(|v| !v.trim().is_empty()) {
        task.blocked_by =
            vec![TaskId::build(b).map_err(|e| fail(format!("前置任务 id 非法：{e}")))?];
    }
    if let Some(b) = blocks.filter(|v| !v.trim().is_empty()) {
        task.blocks = vec![TaskId::build(b).map_err(|e| fail(format!("下游任务 id 非法：{e}")))?];
    }
    Ok(task)
}

/// status 线名的展示串（报错文案用）。
const TASK_STATUS_NAMES: &str = "pending, in_progress, completed, blocked";

/// 原子写任务文件到 `<dir>/<slug>--<id8>.md`，返回落盘路径。
/// 口径照 [`crate::groups_file::write_group_file`]：临时档 + `0600` + rename。
pub fn write_task_file(dir: &Path, task: &Task) -> Result<PathBuf, TaskFileError> {
    fs::create_dir_all(dir).map_err(|e| TaskFileError {
        path: dir.into(),
        reason: e.to_string(),
    })?;
    let _lock = lock_writers(dir)?;
    let (path, text) = prepare_ordinary(dir, task)?;
    replace_task(&path, &text)?;
    Ok(path)
}

/// Apply an edge change to both task files under one lock. The board is re-read after the
/// lock is held, so a concurrent offer or status change cannot be overwritten by a stale view.
pub fn write_dependency_edge(
    dir: &Path,
    blocked: &TaskId,
    blocker: &TaskId,
    add: bool,
) -> Result<(), TaskFileError> {
    let _lock = lock_writers(dir)?;
    let outcome = load_tasks_dir(dir);
    let mut board = outcome.board;
    if add {
        board
            .add_dependency(blocked, blocker)
            .map_err(|e| TaskFileError {
                path: dir.into(),
                reason: e.to_string(),
            })?;
    } else {
        board.remove_dependency(blocked, blocker);
    }
    if let Some(cycle) = find_cycle(&board) {
        return Err(TaskFileError {
            path: dir.into(),
            reason: format!("依赖成环：{}", cycle.join(" → ")),
        });
    }
    let tasks = [blocked, blocker]
        .into_iter()
        .filter_map(|id| board.get(id))
        .collect::<Vec<_>>();
    let writes = tasks
        .into_iter()
        .map(|task| prepare_dependency_update(dir, task))
        .collect::<Result<Vec<_>, _>>()?;
    for (path, text) in writes {
        replace_task(&path, &text)?;
    }
    Ok(())
}

fn prepare_dependency_update(dir: &Path, task: &Task) -> Result<(PathBuf, String), TaskFileError> {
    let path = dir.join(task_filename(&task.title, task.id.as_str()));
    let bytes = fs::read_to_string(&path).map_err(|e| TaskFileError {
        path: path.clone(),
        reason: e.to_string(),
    })?;
    if !dispatch::marked(&bytes) {
        return prepare_ordinary(dir, task);
    }
    reject_alias(dir, &path, &task.id)?;
    let updated = dispatch::update_retired_dependencies(&path, task)?;
    Ok((path, updated))
}

fn reject_alias(dir: &Path, path: &Path, id: &TaskId) -> Result<(), TaskFileError> {
    let fail = |e: std::io::Error| TaskFileError {
        path: dir.into(),
        reason: e.to_string(),
    };
    for entry in fs::read_dir(dir).map_err(fail)? {
        let other = entry.map_err(fail)?.path();
        if other == path || other.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let bytes = fs::read_to_string(&other).map_err(fail)?;
        if parse_task_file(&other, &bytes).is_ok_and(|t| &t.id == id) {
            return Err(TaskFileError {
                path: other,
                reason: "同一任务 ID 对应多个路径，请复核".into(),
            });
        }
    }
    Ok(())
}

fn prepare_ordinary(dir: &Path, task: &Task) -> Result<(PathBuf, String), TaskFileError> {
    let path = dir.join(task_filename(&task.title, task.id.as_str()));
    reject_alias(dir, &path, &task.id)?;
    match fs::read_to_string(&path) {
        Ok(existing) => {
            let previous = parse_task_file(&path, &existing)?;
            if dispatch::marked(&existing)
                || previous.id != task.id
                || (previous.session_id.is_some() && previous.session_id != task.session_id)
            {
                return Err(TaskFileError {
                    path,
                    reason: "ordinary write would replace a task or its ownership".into(),
                });
            }
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(TaskFileError {
                path,
                reason: e.to_string(),
            });
        }
        _ => {}
    }
    Ok((path, render_task_file(task)?))
}

/// Delete a selected ordinary task under the same lock used to establish attribution.
pub fn delete_unbound(path: &Path, id: &TaskId) -> Result<(), TaskFileError> {
    let fail = |reason: String| TaskFileError {
        path: path.into(),
        reason,
    };
    let _lock = lock_writers(path.parent().ok_or_else(|| fail("任务缺少目录".into()))?)?;
    let current = dispatch::read(path)?;
    if &current.task.id != id || current.attribution.is_some() || current.task.session_id.is_some()
    {
        return Err(fail("任务身份已更改或带有派工归属，无法删除".into()));
    }
    fs::remove_file(path).map_err(|e| fail(e.to_string()))
}

fn lock_writers(dir: &Path) -> Result<fs::File, TaskFileError> {
    let path = dir.join(".task-writers.lock");
    let fail = |e: std::io::Error| TaskFileError {
        path: path.clone(),
        reason: e.to_string(),
    };
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(fail)?;
    file.lock().map_err(fail)?;
    Ok(file)
}

fn replace_task(path: &Path, text: &str) -> Result<(), TaskFileError> {
    let fail = |e: std::io::Error| TaskFileError {
        path: path.to_owned(),
        reason: e.to_string(),
    };
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp).map_err(fail)?;
    let result = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(fail)
}

/// 扫目录下所有 `*.md` 任务文件，装进 [`TaskBoard`]（依赖边的双向补齐由
/// [`reconcile_edges`] 负责）。目录不存在 = 空结果（首次运行是正常态），
/// 其他 IO 失败与逐档失败都带原因进 `errors`，**绝不静默跳过**（R-3）。
pub fn load_tasks_dir(dir: &Path) -> TasksLoadOutcome {
    let mut outcome = TasksLoadOutcome::default();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return outcome,
        Err(e) => {
            outcome.errors.push(TaskFileError {
                path: dir.to_path_buf(),
                reason: format!("读任务目录失败：{e}"),
            });
            return outcome;
        }
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "md"))
        .collect();
    paths.sort();
    for path in paths {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) => {
                outcome.errors.push(TaskFileError {
                    path,
                    reason: format!("读取失败：{e}"),
                });
                continue;
            }
        };
        match parse_task_file(&path, &text) {
            Ok(task) => outcome.board.insert(task),
            Err(err) => outcome.errors.push(err),
        }
    }
    reconcile_edges(&mut outcome.board, &mut outcome.errors);
    outcome
}

/// 整表重读后补双向边：单值约定下 `a.md` 写 `blocks: b`、`b.md` 漏写 `blocked_by`
/// 是手填常态，这里按「变更后整表重读」的口径把另一面补齐（增量替换必漏另一边，
/// 正是契约注释里的实测坑）。补完再查一次环：手填 `a→b→a` 时两边各自合法，
/// 单档校验看不见，只有整表能判。
pub fn reconcile_edges(board: &mut TaskBoard, errors: &mut Vec<TaskFileError>) {
    let pairs: Vec<(TaskId, TaskId)> = board
        .tasks
        .values()
        .flat_map(|t| t.blocks.iter().map(move |b| (t.id.clone(), b.clone())))
        .chain(
            board
                .tasks
                .values()
                .flat_map(|t| t.blocked_by.iter().map(move |b| (b.clone(), t.id.clone()))),
        )
        .collect();
    for (blocker, downstream) in pairs {
        if !board.tasks.contains_key(&blocker) || !board.tasks.contains_key(&downstream) {
            continue;
        }
        if let Err(e) = board.add_dependency(&downstream, &blocker) {
            errors.push(TaskFileError {
                path: PathBuf::new(),
                reason: format!("依赖边 {blocker:?} → {downstream:?} 无效：{e}"),
            });
        }
    }
    if let Some(cycle) = find_cycle(board) {
        errors.push(TaskFileError {
            path: PathBuf::new(),
            reason: format!("依赖成环：{}", cycle.join(" → ")),
        });
    }
}

/// 沿 blocked_by 找一条环（DFS，三色标记）。返回环上任务 id 链（首尾重复）。
fn find_cycle(board: &TaskBoard) -> Option<Vec<String>> {
    #[derive(Clone, Copy)]
    enum Mark {
        Idle,
        OnStack,
        Done,
    }
    let mut marks: std::collections::BTreeMap<&TaskId, Mark> =
        board.tasks.keys().map(|id| (id, Mark::Idle)).collect();
    let mut stack: Vec<&TaskId> = Vec::new();

    fn walk<'a>(
        board: &'a TaskBoard,
        marks: &mut std::collections::BTreeMap<&'a TaskId, Mark>,
        stack: &mut Vec<&'a TaskId>,
        id: &'a TaskId,
    ) -> Option<Vec<String>> {
        match marks.get(id).copied()? {
            Mark::OnStack => {
                let start = stack.iter().position(|s| *s == id)?;
                let mut chain: Vec<String> = stack[start..].iter().map(|t| t.to_string()).collect();
                chain.push(id.to_string());
                return Some(chain);
            }
            Mark::Done => return None,
            Mark::Idle => {}
        }
        marks.insert(id, Mark::OnStack);
        stack.push(id);
        let task = board.tasks.get(id)?;
        for next in &task.blocked_by {
            if let Some(chain) = walk(board, marks, stack, next) {
                return Some(chain);
            }
        }
        stack.pop();
        marks.insert(id, Mark::Done);
        None
    }

    let ids: Vec<&TaskId> = board.tasks.keys().collect();
    for id in ids {
        if matches!(marks.get(id), Some(Mark::Idle))
            && let Some(chain) = walk(board, &mut marks, &mut stack, id)
        {
            return Some(chain);
        }
    }
    None
}
