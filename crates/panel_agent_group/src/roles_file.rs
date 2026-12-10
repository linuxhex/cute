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
//! ## id 的口径（2026-12-10 修）
//!
//! **写全量，读全量**：`id:` 段与群档（`groups_file.rs:211`）、与来源工程
//! （`groupFile.ts:120` 写 `group.id` 全量）同口径。此前这里写的是
//! `short_id(role.id)`（8 字），而读侧原样采纳 → 一个 32 字 uuid 经一次 UI 编辑落盘
//! 再读回就只剩 8 字，跨载体寻址（`{agent}::{role}` 身份键、bindings 表）当场断。
//! 文件名继续只取 `id8` 段（人读 + 避撞名），所以「档名 id8 段」= 「frontmatter id 的前 8 字」
//! 是同源的，两边不再互斥。
//!
//! **存量档的兼容读法**（三条都必须是活的读路径，见 `caps_check` 第 7 段）：
//! - 无 `id:` 键（实盘 `~/.panel-oss/agent_group/roles` 7 个档全是这种，2026-12-10 实测）：
//!   沿用 `Role::create` 生成的新 uuid 并**在下次写盘时补齐**（写路径见
//!   `caps_check --repair`，或用户在界面里编辑保存一次）；
//!   代价是老档在补齐前每次扫描换 id，所以 `summary()` 会把这类档计入「无主键」报出来。
//! - `id:` 是旧版截断的 8 字（`is_legacy_truncated_id`）：**照原样采纳**——它已经是该档
//!   唯一可寻址的身份，换成新 uuid 会让既有 bindings 指向别的东西。计入 `summary()` 的
//!   「旧版截断 id」，且后续写盘不再截断（id 从此稳定在 8 字，不再每轮变短）。
//! - 完整 uuid：无损往返（写→读→写 id 恒等）。
//!
//! **一个角色只留一条档**（`load_roles_dir` 的收拢，见 `CarrierKey`）：主键相同、或角色名相同
//! 的两条档只算一个角色，留下的那条按「载体口径 → 最后写盘时间」决定，被弃的那条以
//! [`RoleFileError`] 逐条点名（`errors` 里的 `path` 就是该删的档名）。
//! 名字必须一起比：老裸名档没有 `id:`、每次扫描现生成主键，只比主键就永远收不掉它，
//! 于是名单里出现两个同名角色，而 `bindings` 是按名字找角色的——同名两条 = 一个指向真身份、
//! 一个指向本次刚编出来的 uuid。
//!
//! 任何解析失败都以 [`RoleFileError`] 原样返回给调用方，由上层显示——
//! 本模块不 `println`、不吞错、也不"跳过坏文件继续"以外的自作主张。

use std::path::{Path, PathBuf};

use crate::contract::{NewRole, ROLE_COLORS, Role, RoleColor};

/// frontmatter 允许的键（唯一名单）。不在名单里的键 = 报错。
pub const SUPPORTED_KEYS: &[&str] = &[
    "id",
    "name",
    "description",
    "model",
    "color",
    "magpie_route",
    "session_name",
];

/// 文件名里 `--<idN>` 段的长度。**只用于文件名**，与 `groups_file::group_filename`
/// 的 8 字同口径；frontmatter 的 `id:` 段写的是**全量**，两者是「前 8 字」的关系。
pub const ID_SHORT: usize = 8;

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
    /// 与 `roles` 同序的**实际档名**（读到的那个文件）。
    ///
    /// 为什么必须有它：没有 `id:` 的老档本次现生成主键，`role_filename(name, id)` 算出来的是
    /// 「下次写盘会落成的名字」，磁盘上并不存在那个文件。体检工具拿它当现状报，
    /// 用户就会去删一个根本不存在的档（R-3：报出来的东西必须可对号）。
    pub files: Vec<String>,
    /// 档里**没写 `id:` 键**、本次由 `Role::create` 现生成 uuid 的条数。
    /// 这类档在下次写盘前每次扫描都会换主键（实盘 7 个老档正是这种，见模块头注释），
    /// 报出来是为了让「先补主键再改别的」这件事可见（R-3）。
    pub id_absent: usize,
    /// 档里写的是**旧版截断的 8 字 id** 的条数（照原样采纳，见模块头注释）。
    pub id_truncated: usize,
    /// 「同一个逻辑角色有两条档」被收拢的次数（同主键，或同名不同主键）。
    /// 必须报数：静默留两条会让名单里出现两个同名角色，而按名字找角色的那条链
    /// 只会命中先出现的那个（R-3：降级要可见，且不能靠档序赌）。
    pub duplicates: usize,
}

/// 旧版 `render_role_file` 把 id 截成 8 字再落盘，读回侧原样采纳 → 主键被腰斩。
/// 这个判据**只用来计数与报错**，不用来改身份：截断值是这些档唯一可寻址的身份，
/// 擅自换成新 uuid 会让既有 bindings 指向别的东西。
pub fn is_legacy_truncated_id(id: &str) -> bool {
    id.chars().count() == ID_SHORT && id.chars().all(|c| c.is_ascii_hexdigit())
}

impl RolesLoadOutcome {
    /// 一句话结论，供 UI 与日志直接引用（R-3：降级必须可见）。
    ///
    /// 后半句只在真有降级时出现——「加载了 3 个」和「加载了 3 个，其中 2 个没有主键」
    /// 对用户的下一步完全不同，但全绿时不该制造噪声。
    pub fn summary(&self) -> String {
        let mut out = format!(
            "加载角色 {} 个，拒绝 {} 个",
            self.roles.len(),
            self.errors.len()
        );
        if self.id_absent > 0 || self.id_truncated > 0 {
            out.push_str(&format!(
                "，其中 {} 个档没有 id 键（本次现生成主键，编辑保存后即补齐）、{} 个沿用旧版截断的 8 字 id",
                self.id_absent, self.id_truncated
            ));
        }
        if self.duplicates > 0 {
            out.push_str(&format!(
                "，{} 条是同一个角色的重复档（已留可寻址的那条，多余的按逐条原因点名）",
                self.duplicates
            ));
        }
        out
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

/// 文件名里的 id 段（**只用于文件名**，frontmatter 写全量）。
fn short_id(role_id: &str) -> String {
    role_id.chars().take(ID_SHORT).collect()
}

/// frontmatter 里 `id:` 键的原始值：`None` = 没写这个键（老档），
/// 空串 = 写了但值为空（`parse_role_file` 按「没写」处理）。
/// 与 [`parse_role_file`] 共用同一份 `split_frontmatter`，不另立解析规则。
///
/// 对外可见是因为回填工具必须区分「这条档没有身份」与「这条档有另一个身份」：
/// 前者可以安全地被新档取代并删除，后者是两个角色，谁也不许替用户删。
pub fn raw_frontmatter_id(text: &str) -> Option<String> {
    let (frontmatter, _) = split_frontmatter(text)?;
    for raw in frontmatter.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.trim() == "id" {
            let value = value.trim().trim_matches('"').trim_matches('\'');
            return Some(value.to_owned());
        }
    }
    None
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
    } // session_name 从 frontmatter 加载（用户手动修改会话名后持久化到此字段）。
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

    // 已收拢的档：`档名 + 角色 + 载体比较键`。留哪条由 `carrier_key` 定，不由 read_dir 顺序定。
    let mut seen: Vec<(String, Role, CarrierKey)> = Vec::new();

    for path in paths {
        match std::fs::read_to_string(&path) {
            Ok(text) => match parse_role_file(&path, &text) {
                Ok(role) => {
                    // 主键来源分类（只为让降级可见，不改变采纳到的 id）。
                    let explicit_id = raw_frontmatter_id(&text)
                        .filter(|v| !v.trim().is_empty())
                        .is_some();
                    if !explicit_id {
                        outcome.id_absent += 1;
                    } else if is_legacy_truncated_id(role.id.as_str()) {
                        outcome.id_truncated += 1;
                    }
                    let stem = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let mine = carrier_key(&path, &stem, &role, explicit_id);
                    // 同一个逻辑角色只留一条档：主键相同，或**角色名相同**都算重复。
                    // 名字必须一起比，否则修不掉实盘那件事：老裸名档没有 `id:`，
                    // 每次扫描现生成 uuid → 它和新口径档永不同主键 → 名单里同一个角色出现两次，
                    // 而 bindings 是按 `name` 找角色的（`app/src/ai/agent_group/bindings.rs`），
                    // 于是同一个名字指向两个不同主键。
                    let clash = seen.iter().position(|(_, seen_role, _)| {
                        seen_role.id == role.id || seen_role.name == role.name
                    });
                    match clash {
                        Some(index) => {
                            outcome.duplicates += 1;
                            let (kept_name, kept, kept_key) = &seen[index];
                            let kind = if kept.id == role.id {
                                "主键相同"
                            } else {
                                "角色名相同但主键不同"
                            };
                            // 带 `id:` 的档优先——它是唯一可跨载体寻址的那条（bindings、
                            // 稳定落色都靠它），裸名老档每次扫都会换主键，留下它等于留下抖动。
                            if mine < *kept_key {
                                outcome.errors.push(RoleFileError {
                                    path: path.clone(),
                                    reason: format!(
                                        "档 {kept_name}（角色 {:?}，{kind}）与本档重复：\
                                         同一个角色不能有两条档，已改用本档，请删除 {kept_name}",
                                        kept.name
                                    ),
                                });
                                seen[index] = (stem, role, mine);
                            } else {
                                outcome.errors.push(RoleFileError {
                                    path: path.clone(),
                                    reason: format!(
                                        "与档 {kept_name} 重复（角色 {:?}，{kind}）：\
                                         同一个角色不能有两条档，请删除本档",
                                        kept.name
                                    ),
                                });
                            }
                        }
                        None => seen.push((stem, role, mine)),
                    }
                }
                Err(error) => outcome.errors.push(error),
            },
            Err(e) => outcome.errors.push(RoleFileError {
                path,
                reason: format!("读取文件失败：{e}"),
            }),
        }
    }
    // 一次拆分同时得到「角色」与「同序档名」，避免两处各自遍历 `seen` 时顺序走偏。
    let (files, roles): (Vec<String>, Vec<Role>) =
        seen.into_iter().map(|(stem, role, _)| (stem, role)).unzip();
    outcome.files = files;
    outcome.roles = roles;
    outcome
}

/// 重复档之间决定去留的比较键：**越小越该留下**。
///
/// 两级判据都是拿事故换来的：
/// 1. `rank`（见 [`carrier_rank`]）——档名能否被本仓写路径原样重算。
/// 2. `newer_first`——`rank` 相同时的第二级。不取时间戳会怎样：角色改名会写新档，
///    旧档只有在上层删除成功时才消失；删除一旦失败（只读卷、权限、写盘中途崩溃），
///    两条同主键档都是 `rank = 0`，此时若按文件名序留者，留下的很可能是**旧名字**那条——
///    用户改完名、重启，角色又变回旧名：一次成功的写盘被读路径否决了。
///    取 mtime 不是猜语义，而是「最后一次写的那条更接近用户意图」这个事实。
///    拿不到 mtime 的档退到 `UNIX_EPOCH`（判不出就输给有证据的那条，别靠随机赢）。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct CarrierKey {
    rank: u8,
    newer_first: std::cmp::Reverse<std::time::SystemTime>,
}

/// 档名的载体口径等级，只决定重复档去留，**不参与身份判定**（身份一律是 frontmatter 的 `id`）：
/// 0 = frontmatter 写了 `id:` 且档名可被 [`role_filename`] 原样重算（改名/删除都找得回来）；
/// 1 = 写了 `id:` 但档名是手写的（名字对不上主键，写路径找不到回来）；
/// 2 = 没写 `id:`（每次扫描现生成主键，跨载体寻址对它不成立）。
fn carrier_rank(filename: &str, role: &Role, explicit_id: bool) -> u8 {
    match (
        explicit_id,
        filename == role_filename(&role.name, role.id.as_str()),
    ) {
        (true, true) => 0,
        (true, false) => 1,
        (false, _) => 2,
    }
}

fn carrier_key(path: &Path, filename: &str, role: &Role, explicit_id: bool) -> CarrierKey {
    let mtime = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(std::time::UNIX_EPOCH);
    CarrierKey {
        rank: carrier_rank(filename, role, explicit_id),
        newer_first: std::cmp::Reverse(mtime),
    }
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
    if let Some(route) = &role.magpie_route
        && (route.lines().count() > 1 || route.contains(':'))
    {
        return Err(fail(format!(
            "路由键不能含换行或冒号（会撞坏 frontmatter）：{route:?}"
        )));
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
    // **写全量 id**（对齐群档 `groups_file.rs:211` 与来源工程 `groupFile.ts:120`）。
    // 此前这里写 `short_id(role.id)`：读侧原样采纳 → 32 字 uuid 一次编辑就断链，
    // 且与群档口径互斥（群档全量、角色档截断）。文件名仍取 id8 段（人读 + 避撞名），
    // 由 `role_filename` 现算，不依赖这里的输出。
    out.push_str(&format!("id: {}\n", role.id.as_str()));
    out.push_str(&format!("name: {}\n", role.name));
    out.push_str(&format!("description: {}\n", role.description));
    if let Some(model) = &role.model {
        out.push_str(&format!("model: {model}\n"));
    }
    out.push_str(&format!("color: {:?}\n", role.color));
    // **magpie_route 必须回写**：读侧解析它、`Role` 带着它，此前写侧漏掉这一行——
    // 于是「读到一个字段」在这条链上是假的：用户编辑保存一次（或体检工具回填一次）
    // 路由键就没了，且下一次加载看不出曾经存在过。往返不守恒比没有这个字段更坏。
    if let Some(route) = &role.magpie_route {
        out.push_str(&format!("magpie_route: {route}\n"));
    }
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
    // **不许盖掉别人的档**：档名的 id 段只取主键前 8 字（`ID_SHORT`），所以「不同主键、
    // 前 8 字相同、同名」的两个角色会算出同一个文件名（群侧同口径的实盘形状：
    // `a1b2…5601` 与 `a1b2…5602` 前 8 字都是 `a1b2c3d4`）。不拦就是编辑一次保存
    // 静默抹掉另一个角色，而角色名是 bindings 的查找键——被抹掉那个角色还会让
    // 已登记的会话指向一个不存在的身份。
    if let Ok(existing_text) = std::fs::read_to_string(&path)
        && let Ok(existing) = parse_role_file(&path, &existing_text)
        && existing.id != role.id
    {
        return Err(RoleFileError {
            path,
            reason: format!(
                "档名 {filename} 已被角色 {:?}（主键 {}）占用，本角色主键 {}：\
                     两个不同主键的角色不能共用一条档，请改掉其中一个的角色名",
                existing.name,
                existing.id.as_str(),
                role.id.as_str()
            ),
        });
    }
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
