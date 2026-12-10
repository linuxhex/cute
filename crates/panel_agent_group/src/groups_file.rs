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
//! ## 重复档与同目录冲突（2026-12-10 补，实盘驱动）
//!
//! 实盘 `~/.panel-oss/agent_group/groups` 是 4 个档 = 2 个群：每个群都同时存在
//! 裸名旧档 `前端小组.md` 与新口径档 `前端小组--a1b2c3d4.md`，两条主键相同。
//! 原样读回就是 4 个群，`group_for` 对共用成员判 `GroupMatch::Ambiguous` →
//! 该目录上的接力/派工**全部**被拒，而界面只写着「群 4 个」。所以：
//! - `load_groups_dir` 把同一个逻辑群收拢成一条（判据：主键相同，或群名 + 归一后 cwd 相同），
//!   留下载体口径正确的那条，被弃的那条逐条点名（见 `GroupsLoadOutcome::duplicates`）；
//! - 主键不同的那种收拢**另外计数**（`distinct_ids_conflict`）——那是两个群被登记成一个，
//!   不是同一份档写重了，不能混在"已修好"里；
//! - 不同名但占同一个归一后目录的两群 → `conflicts` 点名（两个群名 + 目录 + 共用成员），
//!   **两条档都保留**，取舍是用户的事；
//! - `write_group_file` 拒绝用同一个档名盖掉**另一个主键**的群（id8 只取前 8 字，
//!   实盘两个群的前 8 字都是 `a1b2c3d4`，不拦就是一次静默删群）。
//!
//! 群档是独立实体、成员手填（用户 2026-11-23 拍板），不派生自「父会话的子代理树」——
//! 后者是树、前者是平级协作体，混用就是第二份真相。

use std::path::{Path, PathBuf};

use crate::contract::{AgentId, GROUP_CWD_MAX, GROUP_NAME_MAX, Group, canonical_cwd};

/// frontmatter 允许的键。未知键报错，不静默忽略。
pub const SUPPORTED_KEYS: &[&str] = &["id", "name", "cwd", "members"];

/// 单档解析失败，原样回传调用方显示。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupFileError {
    pub path: PathBuf,
    /// 可直接展示给用户的原因。
    pub reason: String,
}

/// 「一个目录上挂了两个群」的一对一记录。
///
/// 为什么单列一个字段而不是塞进 `errors`：`errors` 的条数就是「拒绝 N 个」那个 N，
/// 而这类冲突里**两个群都是合法档、都没被丢**——把它记成拒绝会让计数说谎，
/// 记成无则用户永远看不到「为什么发言总被判不知道该交给谁」。
/// 判据与 `contract::group_for` 一致：cwd 一律按归一后比（APFS 大小写不敏感，
/// `/Study/Panel` 与 `/study/panel` 就是同一个目录），成员是否重叠只影响后果的说明。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupConflict {
    /// 先出现的档（按档名序，只为稳定输出，不代表对错）。
    pub a_file: String,
    pub a_name: String,
    pub b_file: String,
    pub b_name: String,
    /// 归一后的冲突目录。
    pub cwd: String,
    /// 两个群里同时挂着的成员（交集）。非空即意味着这些 agent 在该目录上的归属判成
    /// `GroupMatch::Ambiguous`，接力/派工会被拒。
    pub shared_members: Vec<String>,
    /// 可直接展示给用户的一句话（必须含两个群名与那个目录）。
    pub reason: String,
}

/// 一次目录加载的结果。拒绝原因逐条带、**计数必须报出来**（R-3）。
#[derive(Clone, Debug, Default)]
pub struct GroupsLoadOutcome {
    pub groups: Vec<Group>,
    /// 与 `groups` 同序的实际档名（读到的那个文件，不是写盘后会变成的名字）。
    pub files: Vec<String>,
    pub errors: Vec<GroupFileError>,
    /// 同目录多群的冲突对（两条档都仍在 `groups` 里，不丢数据）。
    pub conflicts: Vec<GroupConflict>,
    /// 「同一个逻辑群有两条档」被收拢的次数（同主键重复，或同名同目录但主键不同）。
    /// 不另立一档是因为它既不是解析失败也不该被当成正常：实盘 4 个档 = 2 个逻辑群，
    /// 不报数就会让 `GroupMatch::Ambiguous` 在用户毫不知情的情况下把接力整条卡死。
    pub duplicates: usize,
    /// 上面那些重复里，**主键不同**的那部分条数。
    /// 必须和 `duplicates` 分开报：同主键的重复是同一个群写重了（收拢无损），
    /// 不同主键的是两个各自有历史的群被登记成同一个群（收拢会让其中一份成员/历史不再被读到）。
    /// 把后者悄悄算进「已修好」就是替用户做他没有授权的数据取舍（R-3）。
    pub distinct_ids_conflict: usize,
}

impl GroupsLoadOutcome {
    pub fn summary(&self) -> String {
        let mut out = format!(
            "加载群 {} 个，拒绝 {} 个",
            self.groups.len(),
            self.errors.len()
        );
        if self.duplicates > 0 {
            out.push_str(&format!(
                "，其中 {} 条是同一个逻辑群的重复档（已按载体口径留下一条）",
                self.duplicates
            ));
        }
        if self.distinct_ids_conflict > 0 {
            out.push_str(&format!(
                "；{} 条是**主键不同**的同名同目录群——那是两个群被登记成同一个，\
                 不是同一份档写重了，请按逐条原因自己取舍",
                self.distinct_ids_conflict
            ));
        }
        if !self.conflicts.is_empty() {
            out.push_str(&format!(
                "；{} 对群共用同一个归一后目录（一群一目录未成立，共用的成员在该目录上会被判歧义而接不到接力）",
                self.conflicts.len()
            ));
        }
        out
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
    // **不许盖掉别人的档**：档名的 id 段只取主键前 8 字（人读 + 避同名），所以
    // 「不同主键、同前 8 字、同群名」的两个群会算出同一个文件名——实盘就有这个形状：
    // `a1b2c3d4e5f6470890abcdef12345601` 与 `…5602` 的前 8 字都是 `a1b2c3d4`。
    // 不拦的话第二次写盘会静默把第一个群抹掉（改名/编辑一次就丢一个群）。
    // 这里宁可不写，也要把冲突点名回去。
    if let Ok(existing_text) = std::fs::read_to_string(&path)
        && let Ok(existing) = parse_group_file(&path, &existing_text)
        && existing.id != group.id
    {
        return Err(GroupFileError {
            path,
            reason: format!(
                "档名 {filename} 已被群 {:?}（主键 {}）占用，本群主键 {}：\
                     两个不同主键的群不能共用一条档，请改掉其中一个的群名",
                existing.display_name,
                existing.id.as_str(),
                group.id.as_str()
            ),
        });
    }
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
    // 已收拢的档：`档名 + 群 + 载体比较键`。留哪条由 `carrier_key` 定，不由 read_dir 顺序定。
    let mut seen: Vec<(String, Group, CarrierKey)> = Vec::new();
    for path in paths {
        match std::fs::read_to_string(&path) {
            Ok(text) => match parse_group_file(&path, &text) {
                Ok(group) => {
                    let stem = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let mine = carrier_key(&path, &stem, &group);
                    // 同一个逻辑群留一条：主键相同（旧裸名档与新口径档并存）或
                    // 群名 + 归一后 cwd 相同（主键不同 = 两份真相指向同一个群）都算重复。
                    // 不收拢的代价是可见的：`group_for` 会命中两条同名候选，返回
                    // `GroupMatch::Ambiguous`，于是该群所有接力/派工当场停摆——
                    // 而界面上只写着「群 4 个」，没人知道那 4 个其实是 2 个。
                    let clash = seen.iter().position(|(_, g, _)| {
                        g.id == group.id
                            || (g.display_name == group.display_name
                                && canonical_cwd(&g.cwd) == canonical_cwd(&group.cwd))
                    });
                    match clash {
                        Some(index) => {
                            outcome.duplicates += 1;
                            let (kept_name, kept, kept_key) = &seen[index];
                            let conflict_kind = if kept.id == group.id {
                                "主键相同"
                            } else {
                                // 主键不同的两条：这是**两个**被登记成同一个群的群，
                                // 收拢只是为了让归属判据可用，绝不等于它们是一个东西。
                                outcome.distinct_ids_conflict += 1;
                                "群名与目录相同但主键不同"
                            };
                            // 载体口径正确的那条留下：`<slug>--<id8>.md` 优先于裸名旧档。
                            if mine < *kept_key {
                                outcome.errors.push(GroupFileError {
                                    path: path.clone(),
                                    reason: format!(
                                        "档 {kept_name}（群 {:?}，{conflict_kind}）与本档重复，\
                                         已改用本档，请删除 {kept_name}",
                                        kept.display_name
                                    ),
                                });
                                seen[index] = (stem, group, mine);
                            } else {
                                outcome.errors.push(GroupFileError {
                                    path: path.clone(),
                                    reason: format!(
                                        "与档 {kept_name}（群 {:?}，{conflict_kind}）重复：\
                                         这里只留一条档，请删除本档（两条并存会让该目录上的\
                                         接力判成歧义而整条卡死）",
                                        kept.display_name
                                    ),
                                });
                            }
                        }
                        None => seen.push((stem, group, mine)),
                    }
                }
                Err(error) => outcome.errors.push(error),
            },
            Err(e) => outcome.errors.push(GroupFileError {
                path,
                reason: format!("读取文件失败：{e}"),
            }),
        }
    }
    // 与 `groups` 同序的**实际档名**：留下的可能是旧裸名档（该目录没有新口径 twin），
    // 此时 `group_filename` 算出来的名字磁盘上并不存在，报成现状会把人引去删错文件。
    let (files, groups): (Vec<String>, Vec<Group>) = seen
        .into_iter()
        .map(|(stem, group, _)| (stem, group))
        .unzip();
    outcome.files = files;
    outcome.groups = groups;
    outcome.conflicts = cwd_conflicts(&outcome.groups);
    outcome
}

/// 扫「同一个归一后目录上挂了 ≥2 个群」。两两条一档出一对（不重复、不自比）。
///
/// 为什么必须在**加载**时算：判据 `group_for` 是按 (agent, cwd) 找群的，同目录两群时它对
/// 共用成员返回 `GroupMatch::Ambiguous`——接力、派工、@ 全部被拒（`tasks_file/dispatch.rs:291-293`
/// 直接 `HandoffRejected::Ambiguous`）。实盘就是这个形状：`/Users/.../Study/Panel` 与
/// `/Users/.../Study/panel` 归一后同一个目录，两个群、成员 `qoder` 重叠，
/// 而界面上只写着「群 2 个」，没人看得出接力为什么永远不通（R-3）。
///
/// 这里**不丢任何档**：两群各自的线程与成员都在，只是把冲突点名出来。
/// 取舍是用户的事（改群名、换目录、或删掉一个群），不是读路径替他做的决定。
fn cwd_conflicts(groups: &[Group]) -> Vec<GroupConflict> {
    let mut out = Vec::new();
    for i in 0..groups.len() {
        for j in (i + 1)..groups.len() {
            let a = &groups[i];
            let b = &groups[j];
            let ca = canonical_cwd(&a.cwd);
            let cb = canonical_cwd(&b.cwd);
            if ca.is_empty() || ca != cb {
                continue;
            }
            let shared: Vec<String> = a
                .members
                .iter()
                .map(|m| m.agent_id.as_str().to_owned())
                .filter(|id| b.members.iter().any(|n| n.agent_id.as_str() == id))
                .collect();
            let a_file = group_filename(&a.display_name, a.id.as_str());
            let b_file = group_filename(&b.display_name, b.id.as_str());
            let reason = if shared.is_empty() {
                format!(
                    "群 {:?}（档 {a_file}）与群 {:?}（档 {b_file}）登记在同一个目录 {ca}：\
                     一群一目录不成立。当前两群成员不重叠，接力还能按成员判归属，\
                     但任一成员加进两边就会立刻判成歧义。",
                    a.display_name, b.display_name
                )
            } else {
                format!(
                    "群 {:?}（档 {a_file}）与群 {:?}（档 {b_file}）登记在同一个目录 {ca}，\
                     且共用成员 {shared:?}：这些成员在该目录上无法判定属于哪个群，\
                     接力/派工会被判歧义而拒。请把两个群分开目录，或删掉多余的那个。",
                    a.display_name, b.display_name
                )
            };
            out.push(GroupConflict {
                a_file,
                a_name: a.display_name.clone(),
                b_file,
                b_name: b.display_name.clone(),
                cwd: ca,
                shared_members: shared,
                reason,
            });
        }
    }
    out
}

/// 重复档之间决定去留的比较键：**越小越该留下**。与 `roles_file::CarrierKey` 同设计。
///
/// 1. `rank`（见 [`carrier_rank`]）——档名能否被本仓写路径原样重算（裸名旧档不能）。
/// 2. `newer_first`——`rank` 相同时的第二级判据。不取时间戳会怎样：群改名会写新档，
///    旧档只有在上层删除成功时才消失；删除一旦失败，两条同主键档都是 `rank = 0`，
///    按文件名序留者很可能留下**旧群名**那条，用户改完名重启就发现白改了。
///    拿不到 mtime 的档退到 `UNIX_EPOCH`：判不出就输给有证据的那条，别靠随机赢。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct CarrierKey {
    rank: u8,
    newer_first: std::cmp::Reverse<std::time::SystemTime>,
}

/// 档名的载体口径等级：0 = 文件名正是 [`group_filename`] 会算出来的那个（改名/删除找得回来），
/// 1 = 名字对不上（旧裸名档，或别的进程手写的档）。
///
/// 只用来决定「重复档留哪条」，**不参与身份判定**（身份一律是 frontmatter 的 `id`）。
fn carrier_rank(filename: &str, group: &Group) -> u8 {
    if filename == group_filename(&group.display_name, group.id.as_str()) {
        0
    } else {
        1
    }
}

fn carrier_key(path: &Path, filename: &str, group: &Group) -> CarrierKey {
    let mtime = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(std::time::UNIX_EPOCH);
    CarrierKey {
        rank: carrier_rank(filename, group),
        newer_first: std::cmp::Reverse(mtime),
    }
}
