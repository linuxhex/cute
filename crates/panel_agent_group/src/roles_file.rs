//! 角色定义的**文件式载体**：`roles/<slug>--<id8>.md`，frontmatter 存元数据、正文存人设。
//!
//! 为什么走文件：本仓已有同样的先例（skills 的 `SKILL.md`：frontmatter 放 `name`/`description`，
//! 正文就是注入给模型的那段），照它的形状做，不另发明一套；且文件形态让「角色有真生产者」
//! 这件事不需要先做 UI——用户或 agent 写一个 `.md` 就是生产。
//!
//! ## 两处必须记住的坑
//!
//! 1. **名字→文件名的映射在这里，主键不在这里。** 文件名是 `<slug>--<id8>.md`，
//!    `id8` 是创建时生成的一段 uuid；加载时**绝不**从文件名反推 id。
//!    旧事故的形状是 `sanitize("a b") == sanitize("a_b")`，两个群共用一个档，
//!    删后重建同名直接继承别人的历史。加了 `--<id8>` 段就不是同名同档，
//!    而 uuid 才是主键（见 `storage.rs` 头注释第 3 条）。
//! 2. **未知 frontmatter 键一律报错，不静默忽略**（照 `agent_sdk/config_file.rs:96` 的既有口径）。
//!    静默忽略的代价是用户写了 `person:` 少一个 a，结果角色带着空人设跑起来。
//!
//! 任何解析失败都以 [`RoleFileError`] 原样返回给调用方，由上层显示——
//! 本模块不 `println`、不吞错、也不"跳过坏文件继续"以外的自作主张。

use std::path::{Path, PathBuf};

use crate::contract::{NewRole, ROLE_COLORS, Role, RoleColor};

/// frontmatter 允许的键（唯一名单）。不在名单里的键 = 报错。
pub const SUPPORTED_KEYS: &[&str] = &["id", "name", "description", "model", "color", "magpie_route", "session_name"];

/// 单个文件的解析/校验失败。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleFileError {
    /// 出错的文件（原样回传，便于 UI 指认「哪个文件没加载」）。
    pub path: PathBuf,
    /// 可直接展示给用户的原因。
    pub reason: String,
}

/// 一次目录加载的结果。
#[derive(Clone, Debug, Default)]
pub struct RolesLoadOutcome {
    /// 成功加载的角色，按文件名顺序。
    pub roles: Vec<Role>,
    /// 被拒绝的文件，逐条带原因——**计数也必须报出来**，
    /// 否则「三个文件里有一个没加载」就是静默失败。
    pub errors: Vec<RoleFileError>,
}

impl RolesLoadOutcome {
    /// 一句话结论，供 UI 与日志直接引用（R-3：降级必须可见）。
    pub fn summary(&self) -> String {
        format!(
            "加载角色 {} 个，拒绝 {} 个",
            self.roles.len(),
            self.errors.len()
        )
    }
}

/// 角色文件的元数据（frontmatter 解析出来的原始值，未经契约校验）。
#[derive(Clone, Debug, Default)]
struct Frontmatter {
    id: Option<String>,
    name: Option<String>,
    description: Option<String>,
    model: Option<String>,
    color: Option<String>,
    magpie_route: Option<String>,
    session_name: Option<String>,
}

/// 新建角色时用的文件名：**必须带 `--<id8>` 段**，别只拼 slug。
pub fn role_filename(name: &str, role_id: &str) -> String {
    format!("{}--{}.md", slugify(name), short_id(role_id))
}

/// 只用于文件名的 slug：小写、非字母数字归一为 `-`。
/// **不参与任何身份判定**，身份一律走 `Role::id`。
pub fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_alphanumeric() {
            // 中日韩等"是字母但不是 ascii"的，原样保留：中文角色名不该被塌成一个 '-'。
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "role".to_owned()
    } else {
        trimmed
    }
}

fn short_id(role_id: &str) -> String {
    role_id.chars().take(8).collect()
}

/// 解析单个角色文件的文本。`path` 只用于把错误指回具体文件。
pub fn parse_role_file(path: &Path, text: &str) -> Result<Role, RoleFileError> {
    let fail = |reason: String| RoleFileError {
        path: path.to_path_buf(),
        reason,
    };

    let (frontmatter_text, body) = split_frontmatter(text).ok_or_else(|| {
        fail(
            "缺少 frontmatter：角色文件要以单独一行的 `---` 开头，元数据写在中间，正文是人设"
                .to_owned(),
        )
    })?;

    let mut fm = Frontmatter::default();
    for raw in frontmatter_text.lines() {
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
            "id" => fm.id = Some(value),
            "name" => fm.name = Some(value),
            "description" => fm.description = Some(value),
            "model" => fm.model = if value.is_empty() { None } else { Some(value) },
            "color" => fm.color = Some(value),
            "magpie_route" => fm.magpie_route = if value.is_empty() { None } else { Some(value) },
            "session_name" => fm.session_name = if value.is_empty() { None } else { Some(value) },
            other => {
                return Err(fail(format!(
                    "未知 frontmatter 键 `{other}`；支持的键只有 {}",
                    SUPPORTED_KEYS.join(", ")
                )));
            }
        }
    }

    let name = fm
        .name
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| fail("frontmatter 里必须有非空的 name".to_owned()))?;

    // 人设正文取文件正文；正文为空就是「带空人设跑起来」那类事故，直接拒。
    let persona = body.trim().to_owned();
    if persona.is_empty() {
        return Err(fail(
            "正文为空：正文就是要注入给模型的人设，不能只写元数据".to_owned(),
        ));
    }

    let color = match fm.color.as_deref() {
        None => crate::contract::color_for_identity(&name, None),
        Some(want) => ROLE_COLORS
            .iter()
            .copied()
            .find(|c| format!("{c:?}").eq_ignore_ascii_case(want))
            .ok_or_else(|| {
                fail(format!(
                    "色名 `{want}` 不在色板名单里；可选：{}",
                    ROLE_COLORS
                        .iter()
                        .map(|c| format!("{c:?}").to_lowercase())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })?,
    };

    let mut role = Role::create(NewRole {
        name,
        // description 给人看，缺省就用正文第一行，别让选单出现空白条目。
        description: fm
            .description
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| first_line(&persona)),
        persona,
        model: fm.model,
        color,
        magpie_route: fm.magpie_route,
        builtin: true,
    })
    .map_err(|e| fail(e.to_string()))?;
    // 载体主键：frontmatter 的完整 id 优先（与群档同口径，parse→render 往返保真）；
    // 缺省沿用 create 生成的新 uuid（历史档兼容）。非法 id 直接拒档，不静默换身份。
    if let Some(raw) = fm.id.filter(|v| !v.trim().is_empty()) {
        let parsed =
            crate::contract::RoleId::build(raw).map_err(|e| fail(format!("角色 id 非法：{e}")))?;
        role.id = parsed;
    }
    // session_name 从 frontmatter 加载（用户手动修改会话名后持久化到此字段）。
    role.session_name = fm.session_name.filter(|v| !v.trim().is_empty());
    Ok(role)
}

/// 读一个目录下的 `*.md`。目录不存在 = 空结果而不是错误（首次运行是正常态）。
pub fn load_roles_dir(dir: &Path) -> RolesLoadOutcome {
    let mut outcome = RolesLoadOutcome::default();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return outcome,
        Err(e) => {
            outcome.errors.push(RoleFileError {
                path: dir.to_path_buf(),
                reason: format!("读取目录失败：{e}"),
            });
            return outcome;
        }
    };

    // read_dir 顺序不保证，先排序再读，保证「档序 = 文件名序」可复现。
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("md"))
        .collect();
    paths.sort();

    for path in paths {
        match std::fs::read_to_string(&path) {
            Ok(text) => match parse_role_file(&path, &text) {
                Ok(role) => outcome.roles.push(role),
                Err(error) => outcome.errors.push(error),
            },
            Err(e) => outcome.errors.push(RoleFileError {
                path,
                reason: format!("读取文件失败：{e}"),
            }),
        }
    }
    outcome
}

/// 把角色渲染成 `.md` 文本（frontmatter + 正文人设）。与 `parse_role_file` 往返一致。
/// 字段含会撞坏 frontmatter 的换行一律拒（R-3：宁可报错也不写出解析不回来的档）。
pub fn render_role_file(role: &Role) -> Result<String, RoleFileError> {
    let fail = |reason: String| RoleFileError {
        path: PathBuf::new(),
        reason,
    };
    if role.name.lines().count() > 1 || role.name.contains(':') {
        return Err(fail(format!("角色名不能含换行或冒号：{:?}", role.name)));
    }
    if role.description.lines().count() > 1 || role.description.contains(':') {
        return Err(fail(format!(
            "描述不能含换行或冒号（会撞坏 frontmatter）：{:?}",
            role.description
        )));
    }
    if let Some(model) = &role.model
        && (model.lines().count() > 1 || model.contains(':'))
    {
        return Err(fail(format!("模型名不能含换行或冒号：{model:?}")));
    }
    if let Some(session_name) = &role.session_name
        && (session_name.lines().count() > 1 || session_name.contains(':'))
    {
        return Err(fail(format!(
            "会话名称不能含换行或冒号（会撞坏 frontmatter）：{:?}",
            session_name
        )));
    }
    // 正文人设允许多行，但必须非空（契约已保证 create 时非空，这里再兜一层）。
    if role.persona.trim().is_empty() {
        return Err(fail("正文人设为空，拒绝落盘".to_owned()));
    }
    let mut out = String::new();
    out.push_str("---\n");
    // 渲染前归一：frontmatter 的 id 段与文件名 `--{id8}` 段必须同源（存完整 uuid
    // 会让读回的 id 与文件名段对不上，跨载体寻址就断了）。
    out.push_str(&format!("id: {}\n", short_id(role.id.as_str())));
    out.push_str(&format!("name: {}\n", role.name));
    out.push_str(&format!("description: {}\n", role.description));
    if let Some(model) = &role.model {
        out.push_str(&format!("model: {model}\n"));
    }
    out.push_str(&format!("color: {:?}\n", role.color));
    if let Some(session_name) = &role.session_name {
        out.push_str(&format!("session_name: {session_name}\n"));
    }
    out.push_str("---\n");
    out.push_str(&role.persona);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// 原子写角色文件到 `<dir>/<slug>--<id8>.md`，返回落盘路径。
/// 口径照 `write_group_file`：同目录临时档、`0600`、rename；失败清临时档。
pub fn write_role_file(dir: &Path, role: &Role) -> Result<PathBuf, RoleFileError> {
    let fail = |reason: String, path: PathBuf| RoleFileError { path, reason };
    let text = render_role_file(role).map_err(|e| fail(e.reason, dir.to_path_buf()))?;
    let filename = role_filename(&role.name, role.id.as_str());
    let path = dir.join(&filename);
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Err(fail(format!("创建角色目录失败：{e}"), dir.to_path_buf()));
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

/// 切出 `(frontmatter, 正文)`；没有合法分隔对时返回 `None`。
fn split_frontmatter(text: &str) -> Option<(String, String)> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return None;
    }
    let mut fm = Vec::new();
    let mut body_started = false;
    let mut body = Vec::new();
    for line in lines {
        if !body_started {
            if line.trim() == "---" {
                body_started = true;
            } else {
                fm.push(line.to_owned());
            }
        } else {
            body.push(line.to_owned());
        }
    }
    if body_started {
        Some((fm.join("\n"), body.join("\n")))
    } else {
        None
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect()
}

/// 供上层把错误原样转成可展示文本。
impl std::fmt::Display for RoleFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}：{}", self.path.display(), self.reason)
    }
}

/// 角色色板名单的对外可见形态（UI 选色控件与文件校验共用同一份，别各写一份字面量）。
pub fn palette_names() -> Vec<&'static str> {
    // 名字由 RoleColor 的 Debug 形态派生，保证「名单」与「枚举」永远同源。
    // 顺序即 `ROLE_COLORS` 顺序，是契约的一部分。
    ROLE_COLORS
        .iter()
        .map(|c| match c {
            RoleColor::Red => "red",
            RoleColor::Orange => "orange",
            RoleColor::Yellow => "yellow",
            RoleColor::Green => "green",
            RoleColor::Blue => "blue",
            RoleColor::Purple => "purple",
            RoleColor::Pink => "pink",
            RoleColor::Cyan => "cyan",
        })
        .collect()
}
