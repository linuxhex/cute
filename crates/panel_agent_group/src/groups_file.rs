//! 工作群的**文件式载体**：`groups/<slug>--<id8>.md`，全部信息在 frontmatter。
//!
//! 形状照 [`crate::roles_file`]（已验证的先例）：文件形态让「群有真生产者」不需要先做 UI——
//! 用户或 agent 写一个 `.md` 就是生产。
//!
//! ## 两条照抄 roles_file 的死规矩
//!
//! 1. **文件名不是主键**。<slug>--<id8> 段避开 `sanitize` 碰撞（`a b`/`a_b`/`a.b`
//!    会共用一个档），`id` 由 frontmatter 的 `id` 字段给出（**写全量，见
//!    `render_group_file`**），文件名里的 `id8` 只是它的前 8 字，
//!    **绝不**从 slug 反推身份、也不从文件名段反推主键。
//!    `roles_file.rs` 与此同口径（2026-12-10 修：此前角色档把 id 截成 8 字写盘，
//!    两个载体互斥，一次编辑即断链）。
//! 2. **未知 frontmatter 键一律报错、坏档逐条带原因、加载结果报拒绝计数**——
//!    静默跳过坏档就是「三个群里有一个没加载」那类事故（R-3）。
//!
//! ## 成员身份的诚实边界
//!
//! `members` 是 agentId 字符串（panel 契约也是 1–64 的字符串，非 uuid）。
//! 本仓运行时唯一的 agent 身份货币是**服务端会话 token**（见 `send_message` 的
//! `conversation_id_for_agent_id`）；所以这里只校验「非空、长度合法、同一群内不重复」，
//! **不假装**能验证一个我们根本不存在的 agent 身份体系。填什么由生产者（人/未来的 UI）
//! 负责；走不通的 token 由 `send_message` 报可见错误，不在加载期假判断。
//!
//! 群档是独立实体、成员手填（用户 2026-11-23 拍板），不派生自「父会话的子代理树」——
//! 后者是树、前者是平级协作体，混用就是第二份真相。

use std::path::{Path, PathBuf};

use crate::contract::{AgentId, GROUP_CWD_MAX, GROUP_NAME_MAX, Group};

/// frontmatter 允许的键。未知键报错，不静默忽略。
pub const SUPPORTED_KEYS: &[&str] = &["id", "name", "cwd", "members"];

/// 单档解析失败，原样回传调用方显示。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupFileError {
    pub path: PathBuf,
    /// 可直接展示给用户的原因。
    pub reason: String,
}

/// 一次目录加载的结果。拒绝原因逐条带、**计数必须报出来**（R-3）。
#[derive(Clone, Debug, Default)]
pub struct GroupsLoadOutcome {
    pub groups: Vec<Group>,
    pub errors: Vec<GroupFileError>,
}

impl GroupsLoadOutcome {
    pub fn summary(&self) -> String {
        format!(
            "加载群 {} 个，拒绝 {} 个",
            self.groups.len(),
            self.errors.len()
        )
    }
}

/// 新群文件名：`<slug>--<id8>.md`，id8 是 group id 前 8 位（只用于文件名去重，
/// 主键仍从 frontmatter 的 `id` 读，不从文件名反推）。
pub fn group_filename(name: &str, group_id: &str) -> String {
    format!(
        "{}--{}.md",
        slugify(name),
        group_id.chars().take(8).collect::<String>()
    )
}

/// 只用于文件名的 slug。**不参与任何身份判定**。
pub fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_alphanumeric() {
            // 中文角色/群名不该被塌成一个 '-'。
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "group".to_owned()
    } else {
        trimmed
    }
}

/// 解析单个群文件。未知键、缺字段、成员重复/超长都报明确原因。
pub fn parse_group_file(path: &Path, text: &str) -> Result<Group, GroupFileError> {
    let fail = |reason: String| GroupFileError {
        path: path.to_path_buf(),
        reason,
    };
    let trimmed = text.trim();
    if !trimmed.starts_with("---\n") && !trimmed.starts_with("---\r\n") {
        return Err(fail(
            "缺少 frontmatter：群文件要以单独一行的 `---` 开头".to_owned(),
        ));
    }
    let rest = &trimmed[4..];
    let Some(end) = rest.find("\n---") else {
        return Err(fail(
            "frontmatter 没有闭合：缺少单独一行的 `---`".to_owned(),
        ));
    };
    let frontmatter = &rest[..end];

    let mut id: Option<String> = None;
    let mut name: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut members: Vec<String> = Vec::new();
    for raw in frontmatter.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            return Err(fail(format!("frontmatter 行不是 `键: 值` 形式：{line}")));
        };
        let key = key.trim();
        let value = value.trim().trim_matches('"').trim_matches('\'').to_owned();
        match key {
            "id" => id = Some(value),
            "name" => name = Some(value),
            "cwd" => cwd = Some(value),
            "members" => {
                // 逗号分隔；空串 = 空成员列表（新建群还没加人）。
                members = value
                    .split(',')
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            other => {
                return Err(fail(format!(
                    "未知 frontmatter 键 `{other}`；支持的键只有 {}",
                    SUPPORTED_KEYS.join(", ")
                )));
            }
        }
    }

    let group_id = id
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| fail("frontmatter 里必须有非空 id（群主键）".to_owned()))?;
    let name = name
        .filter(|v| !v.trim().is_empty() && v.chars().count() <= GROUP_NAME_MAX)
        .ok_or_else(|| fail(format!("群名必须非空且不超过 {GROUP_NAME_MAX} 字")))?;
    let cwd = cwd
        .filter(|v| !v.trim().is_empty() && v.chars().count() <= GROUP_CWD_MAX)
        .ok_or_else(|| fail(format!("群目录必须非空且不超过 {GROUP_CWD_MAX} 字")))?;

    // 先按契约校验 id 形状，再拿它建 Group（Group::new 会生成新 id，我们要保留文件里的 id）。
    let parsed_id =
        crate::contract::GroupId::build(group_id).map_err(|e| fail(format!("群 id 非法：{e}")))?;
    let mut group = Group::new(&name, &cwd).map_err(|e| fail(e.to_string()))?;
    group.id = parsed_id;
    for member in members {
        let agent_id = AgentId::build(member).map_err(|e| fail(format!("成员 id 非法：{e}")))?;
        match group.add_member(agent_id) {
            Ok(_) => {}
            Err(e) => return Err(fail(format!("加群成员失败：{e}"))),
        }
    }
    Ok(group)
}

/// 值里出现换行会破坏「一行一键」的 frontmatter；成员 id 里出现逗号会和
/// `members` 的逗号分隔撞车。这两种都在**写侧**拒绝——格式表达不了的东西
/// 不该写下去赌读侧报错（那是把静默损坏推迟成一次坏档，仍违反 R-3）。
pub fn reject_unencodable(kind: &str, value: &str) -> Option<String> {
    if value.contains('\n') || value.contains('\r') {
        return Some(format!(
            "{kind} 含换行，frontmatter 一行一键表达不了：{value:?}"
        ));
    }
    None
}

/// 把群渲染成 `.md` 文本（frontmatter，无正文）。形状严格对齐 [`SUPPORTED_KEYS`]，
/// 保证 [`parse_group_file`] 能无损读回。
///
/// **往返不保 `created_at`/`updated_at`**：时间戳不进文件格式，加载时由 `Group::new`
/// 重新盖戳——这是刻意的（档是明文、要可 diff，时间戳每次扫都变会让档无意义地抖动）。
pub fn render_group_file(group: &Group) -> Result<String, GroupFileError> {
    let fail = |reason: String| GroupFileError {
        path: PathBuf::new(),
        reason,
    };
    if let Some(r) = reject_unencodable("群名", &group.display_name) {
        return Err(fail(r));
    }
    if let Some(r) = reject_unencodable("群目录", &group.cwd) {
        return Err(fail(r));
    }
    let mut members: Vec<String> = Vec::with_capacity(group.members.len());
    for m in &group.members {
        let id = m.agent_id.as_str();
        if let Some(r) = reject_unencodable("成员 id", id) {
            return Err(fail(r));
        }
        if id.contains(',') {
            return Err(fail(format!(
                "成员 id 含逗号，会和 members 的逗号分隔撞车：{id:?}"
            )));
        }
        members.push(id.to_owned());
    }
    Ok(format!(
        "---\nid: {}\nname: {}\ncwd: {}\nmembers: {}\n---\n",
        group.id.as_str(),
        group.display_name,
        group.cwd,
        members.join(", "),
    ))
}

/// 原子写群文件到 `<dir>/<slug>--<id8>.md`，返回落盘路径。
/// 口径照 `storage::write_atomic`：先写同目录临时档、`0600`、再 rename；失败清临时档。
/// 目录不存在先建（首次运行是正常态）。**不**走 `Store`/`ArchiveRoot`——那是 JSON 档系统，
/// 群是文件式载体，与 `roles_file` 同源。
pub fn write_group_file(dir: &Path, group: &Group) -> Result<PathBuf, GroupFileError> {
    let fail = |reason: String, path: PathBuf| GroupFileError { path, reason };
    let text = render_group_file(group).map_err(|e| fail(e.reason, dir.to_path_buf()))?;
    let filename = group_filename(&group.display_name, group.id.as_str());
    let path = dir.join(&filename);
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Err(fail(format!("创建群目录失败：{e}"), dir.to_path_buf()));
    }
    let tmp = path.with_extension("md.tmp");
    if let Err(e) = std::fs::write(&tmp, &text) {
        return Err(fail(format!("写临时档失败：{e}"), tmp));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(fail(format!("落盘失败：{e}"), path));
    }
    Ok(path)
}

/// 扫目录下所有 `*.md` 群文件。目录不存在 = 空结果（首次运行是正常态），
/// 其他 IO 失败与逐档失败都带原因进 `errors`，**绝不静默跳过**（R-3）。
pub fn load_groups_dir(dir: &Path) -> GroupsLoadOutcome {
    let mut outcome = GroupsLoadOutcome::default();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return outcome,
        Err(e) => {
            outcome.errors.push(GroupFileError {
                path: dir.to_path_buf(),
                reason: format!("读取目录失败：{e}"),
            });
            return outcome;
        }
    };
    // read_dir 顺序不保证；先排序，保证「档序 = 文件名序」可复现。
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("md"))
        .collect();
    paths.sort();
    for path in paths {
        match std::fs::read_to_string(&path) {
            Ok(text) => match parse_group_file(&path, &text) {
                Ok(group) => outcome.groups.push(group),
                Err(error) => outcome.errors.push(error),
            },
            Err(e) => outcome.errors.push(GroupFileError {
                path,
                reason: format!("读取文件失败：{e}"),
            }),
        }
    }
    outcome
}
