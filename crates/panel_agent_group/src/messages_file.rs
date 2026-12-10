//! 群消息的**文件式载体**：`threads/<thread_id>.jsonl`，一行一条 JSON 记录。
//!
//! ## 为什么是「一个线程一个 jsonl」而不是「一条消息一个 md」
//!
//! 1. **对齐来源工程的落盘口径**。panel-bk 的转录就是 JSONL：
//!    `session/store.ts:161` `SESSION_FILE_RE = /^[A-Za-z0-9][A-Za-z0-9_-]{0,127}\.jsonl$/`、
//!    `:231` `${root}/${sessionId}.jsonl`、`:356` 审计行 `${existing}${JSON.stringify(record)}\n`
//!    整档重写式追加，目录 `0700`、文件 `0600`（`:205-213`）。
//!    群消息是**只增不改的转录**，不是「一行一键」的 frontmatter——
//!    照 roles/groups/tasks 那种 `<slug>--<id8>.md` 每消息一档，等于把顺序交给文件名、
//!    把一次群聊摊成几千次 `readdir`，且顺序还得靠 `paths.sort()` 兜。
//! 2. **档名只从主键来，绝不从名字来**。`lib.rs` 死规矩第 2 条禁的就是「名字 → 文件名」：
//!    群改名后若历史还挂在旧名上，就是「删后重建同名继承别人的聊天历史」那个事故的形状。
//!    这里档名 = `thread_id`（= 群主键，见 [`Group::thread_id`]），**改名不换档、换名不孤史**。
//!
//! ## 三条载体纪律
//!
//! - **原子性**：追加走 `OpenOptions::append` + 一次 `write_all`(整行含 `\n`) + `sync_all`。
//!   追加不可能「半条替换整条」，最坏是尾行被截断——尾行截断在读取时**判坏并整档备份**，
//!   然后**拒绝继续追加**（不覆盖、不清空），直到那一行被修掉。备份名沿用
//!   [`crate::storage`] 的 `.corrupt-<毫秒时间戳>` 口径（`storage.rs:103-109`）。
//! - **未知键容忍、缺字段判坏**：这里与 `roles_file`/`groups_file` 有意不同——
//!   frontmatter 是「一行一键」，未知键说明生产者写错了字段名，必须报错；
//!   JSON 是结构化容器，未知键只是**未来版本多写了一个字段**，
//!   若因此判坏就会把整条线程锁死（追加被拒），代价大于收益。
//!   缺必填字段仍然是坏行（半条记录不能当一条消息用）。
//! - **不静默截断历史**：条数达到 [`THREAD_MESSAGE_CAP`] 时是**拒绝写入并报可见原因**，
//!   不是环形丢弃（来源工程的 ring buffer 只用于「原始报文缓冲」那种调试附件
//!   `session/store.ts:370-377`，不用于对话正文）。收缩策略（归档/滚动）是产品裁定，
//!   见交付报告「留给第二批的问题」。
//!
//! ## 落点
//!
//! 本模块只接 `dir: &Path`，不认识 `data_dir()`。约定的落点是
//! `<data_dir>/agent_group/threads/`，与 `roles/`、`groups/`、`tasks/` 平级
//! （app 侧的 `threads_dir()` 属第二批，与 UI 消费同批接）。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::contract::{Group, GroupMessage, THREAD_MESSAGE_CAP, now_millis};

/// 一条坏记录：`line` 是文件里的 1-based 行号，便于用户直接去改那一行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageFileError {
    pub path: PathBuf,
    pub line: usize,
    pub reason: String,
}

/// 一次线程读取的结果。`messages` 保持**文件序**（追加序就是时间序，不再排序）。
#[derive(Clone, Debug, Default)]
pub struct ThreadLoadOutcome {
    pub messages: Vec<GroupMessage>,
    /// 逐条坏行，带行号——「三条里有一条没读回来」必须是可见的（R-3）。
    pub errors: Vec<MessageFileError>,
    /// 坏行触发整档备份的位置；`Some` 即该线程处于**拒绝追加**态。
    pub backup: Option<PathBuf>,
}

impl ThreadLoadOutcome {
    /// 一句话结论，供 UI 与日志直接引用。
    pub fn summary(&self) -> String {
        format!(
            "加载群消息 {} 条，拒绝 {} 条",
            self.messages.len(),
            self.errors.len()
        )
    }

    /// 是否因为坏行被判坏（等价于「有备份、拒绝追加」）。
    pub fn is_corrupt(&self) -> bool {
        self.backup.is_some()
    }
}

/// 线程档名：`<thread_id>.jsonl`。**只有主键参与**，群名/群目录都不参与。
pub fn thread_filename(thread_id: &str) -> String {
    format!("{thread_id}.jsonl")
}

/// 档名安全字符集：首字符字母数字，其后允许 `A-Za-z0-9_-`，总长 ≤ 128。
///
/// 口径来自来源工程 `store.ts:170` 的 `ID_RE = /^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/`，
/// 长度上限放宽到本仓 [`crate::contract::ID_MAX`]（群 id 本身允许 128 字）。
/// **这条闸只管档名安全**，不管身份合法性——身份仍由 `GroupId` 自己管。
/// 它挡的是 `/`、`\`、`..`、空段这类会把消息写到目录外的取值。
pub fn is_thread_name_safe(thread_id: &str) -> bool {
    let mut chars = thread_id.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    thread_id.len() <= crate::contract::ID_MAX
        && thread_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 线程档路径。档名不合法时给出**可展示的中文原因**，不返回一个能逃出目录的 PathBuf。
pub fn thread_path(dir: &Path, group: &Group) -> Result<PathBuf, MessageFileError> {
    let thread_id = group.thread_id().as_str();
    let fail = |reason: String| MessageFileError {
        path: dir.join(thread_id),
        line: 0,
        reason,
    };
    if !is_thread_name_safe(thread_id) {
        return Err(fail(format!(
            "群主键不能当线程档名（首字符须为字母数字，只允许字母数字与 `_` `-`，\
             长度 ≤ {}）：{thread_id:?}",
            crate::contract::ID_MAX
        )));
    }
    Ok(dir.join(thread_filename(thread_id)))
}

/// 把一条消息渲染成 JSONL 的**一行**（不含换行）。
///
/// 正文里的换行由 JSON 转义成 `\n`，所以「多行正文」不会产出跨行记录——
/// 这正是选 JSONL 而不选 frontmatter 的第二个理由。
pub fn render_message_line(message: &GroupMessage) -> Result<String, MessageFileError> {
    serde_json::to_string(message).map_err(|e| MessageFileError {
        path: PathBuf::new(),
        line: 0,
        reason: format!("序列化群消息失败：{e}"),
    })
}

/// 解析一行。`want_thread` 非空时校验记录里的线程归属与档名一致：
/// 一条挂着别家 `thread_id` 的记录混进这个线程，读回来就是「别的群说过这话」。
pub fn parse_message_line(
    path: &Path,
    line: usize,
    text: &str,
    want_thread: Option<&str>,
) -> Result<GroupMessage, MessageFileError> {
    let fail = |reason: String| MessageFileError {
        path: path.to_path_buf(),
        line,
        reason,
    };
    let message: GroupMessage =
        serde_json::from_str(text).map_err(|e| fail(format!("该行不是合法的群消息记录：{e}")))?;
    if let Some(want) = want_thread
        && message.thread_id.as_str() != want
    {
        return Err(fail(format!(
            "该行的 thread_id {:?} 与档名所属线程 {want:?} 不一致（跨线程串档）",
            message.thread_id
        )));
    }
    Ok(message)
}

/// 读一条线程。档不存在 = 空结果（群里还没说过话是正常态，不是错误）。
///
/// 空文件**不判坏**（与 `storage.rs` 的 JSON 单档有意不同）：JSONL 是追加日志，
/// `0 条消息` 是合法状态；而 `Store` 那边空 JSON 不可能是原子写的产物，才判坏。
/// 只要出现「非空但解析不了」的行就判坏：先整档备份，再带着已解析的前缀返回，
/// 让 UI 仍能看到坏行之前的历史（不扩大拒绝面），同时 [`ThreadLoadOutcome::is_corrupt`]
/// 让写侧必须停下来。
pub fn load_thread(dir: &Path, group: &Group) -> ThreadLoadOutcome {
    let mut outcome = ThreadLoadOutcome::default();
    let path = match thread_path(dir, group) {
        Ok(path) => path,
        Err(error) => {
            outcome.errors.push(error);
            return outcome;
        }
    };
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return outcome,
        Err(e) => {
            outcome.errors.push(MessageFileError {
                path,
                line: 0,
                reason: format!("读取线程档失败：{e}"),
            });
            return outcome;
        }
    };
    let want = group.thread_id().as_str().to_owned();
    let mut bad = 0usize;
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        if raw.trim().is_empty() {
            continue;
        }
        match parse_message_line(&path, line, raw, Some(&want)) {
            Ok(message) => outcome.messages.push(message),
            Err(error) => {
                bad += 1;
                outcome.errors.push(error);
            }
        }
    }
    if bad > 0 {
        outcome.backup = corrupt_backup(&path);
    }
    outcome
}

/// 坏档备份：`<stem>.corrupt-<毫秒时间戳>.jsonl`，**copy 而不是 move**
/// （口径同 `storage.rs:299 corrupt_backup`：原档留在原地，读侧还能看见前缀历史）。
/// 备份自身失败不升级成硬错——调用方会被告知「备份失败，原档留在原地」。
fn corrupt_backup(path: &Path) -> Option<PathBuf> {
    let stamp = now_millis();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let backup = match name.strip_suffix(".jsonl") {
        Some(stem) => path.with_file_name(format!("{stem}.corrupt-{stamp}.jsonl")),
        None => path.with_file_name(format!("{name}.corrupt-{stamp}")),
    };
    fs::copy(path, &backup).ok().map(|_| backup)
}

/// 追加一条消息。返回落盘路径。
///
/// 四条拒绝路径，都带可展示原因（R-3）：
/// 1. 档名不合法（线程主键不能当档名）；
/// 2. 档里有坏行 → **先备份再拒写**，绝不把新行接到半条记录后面（那会把可修的坏行
///    变成永远修不回来的粘连记录）；
/// 3. 条数已达 [`THREAD_MESSAGE_CAP`] → 拒写，不丢历史；
/// 4. IO 失败 → 原样带出。
pub fn append_message(
    dir: &Path,
    group: &Group,
    message: &GroupMessage,
) -> Result<PathBuf, MessageFileError> {
    let path = thread_path(dir, group)?;
    let fail = |reason: String| MessageFileError {
        path: path.clone(),
        line: 0,
        reason,
    };
    if message.thread_id != *group.thread_id() {
        return Err(fail(format!(
            "消息归属的线程 {:?} 与目标群 {:?} 不一致",
            message.thread_id, group.id
        )));
    }
    if let Err(e) = fs::create_dir_all(dir) {
        return Err(fail(format!("创建线程目录失败：{e}")));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    let existing = match fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(fail(format!("读取既有线程档失败：{e}"))),
    };
    let want = group.thread_id().as_str().to_owned();
    let mut lines = 0usize;
    if let Some(text) = &existing {
        for (index, raw) in text.lines().enumerate() {
            let line = index + 1;
            if raw.trim().is_empty() {
                continue;
            }
            lines += 1;
            if let Err(error) = parse_message_line(&path, line, raw, Some(&want)) {
                let backup = corrupt_backup(&path);
                let note = match &backup {
                    Some(backup) => format!("已整档备份到 {}", backup.display()),
                    None => "备份失败、原档留在原地".to_owned(),
                };
                return Err(MessageFileError {
                    path: path.clone(),
                    line: error.line,
                    reason: format!(
                        "线程档第 {} 行坏了，拒绝追加以免粘连（{note}）：{}",
                        error.line, error.reason
                    ),
                });
            }
        }
    }
    if lines >= THREAD_MESSAGE_CAP {
        return Err(fail(format!(
            "该群线程已有 {lines} 条消息，达到上限 {THREAD_MESSAGE_CAP}；\
             拒绝追加（不静默丢历史），需要先由用户裁定收缩策略"
        )));
    }
    let rendered = render_message_line(message)?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| fail(format!("打开线程档失败：{e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    // 整行一次写出（含结尾换行）：中途断电最坏是尾行缺失，尾行缺失由读侧判坏 + 备份接住。
    file.write_all(rendered.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all())
        .map_err(|e| fail(format!("追加群消息失败：{e}")))?;
    Ok(path)
}

/// 扫线程目录，给出每个线程的条数与坏行计数——左栏「群里有 N 条」这类展示用它，
/// 别自己去 `readdir` 拼（档名解析口径必须单点）。
pub fn list_threads(dir: &Path, groups: &[Group]) -> Vec<(String, ThreadLoadOutcome)> {
    groups
        .iter()
        .map(|group| {
            let id = group.thread_id().to_string();
            (id, load_thread(dir, group))
        })
        .collect()
}

/// 供上层把错误原样转成可展示文本。
impl std::fmt::Display for MessageFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line > 0 {
            write!(
                f,
                "{}：第 {} 行：{}",
                self.path.display(),
                self.line,
                self.reason
            )
        } else {
            write!(f, "{}：{}", self.path.display(), self.reason)
        }
    }
}
