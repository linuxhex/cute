//! 落盘层：固定文件名 + uuid 主键的 JSON 档，带坏档三态与写所有权仲裁。
//!
//! 四条死规矩，都是拿事故换来的：
//!
//! 1. **坏档不许被当成不存在**。`NotFound` / `Loaded` / `Corrupt` 是三件事：
//!    解析失败时先备份原档，再把该档标记为隔离并**拒绝覆盖写**，
//!    必须显式 [`Store::resolve_quarantine`]（用户确认过）才恢复写权限。
//!    当年「坏档 → 建空群 → Drop 无条件写回」就是不可逆毁档。
//! 2. **原子写**：先写 `.tmp-*` 再 rename，不留半截文件。空文件判 `Corrupt`
//!    而不是 `NotFound`——我们这边不可能原子地写出空档，出现就说明出事了。
//! 3. **文件名与主键无关**。档名固定（`roles.json` / `groups.json` / `seats.json` /
//!    `tasks.json`），条目按 uuid 主键存 map，所以 `sanitize("a b") == sanitize("a_b")`
//!    那一整类碰撞在本层结构上不存在，不是靠正则挡的。
//! 4. **写所有权按路径仲裁**：同进程内一个档只允许一个 [`Store`] 实例持有。
//!    （跨进程要靠锁文件，本层没做——见 plan.md §6 风险，别把它当成多开保护。）
//!
//! 权限位只在 unix 生效（目录 0700 / 文件 0600），非 unix 目标跳过。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::contract::now_millis;
use crate::error::StorageError;

/// 协作数据不许落在这些 agent 的配置目录里（否则等于往别的 agent 的家目录写档）。
const RESERVED_AGENT_CONFIG_DIRS: [&str; 3] = [".claude", ".qoder", ".cwork"];

/// 校验相对路径：不许绝对、不许 `..`、不许空段、不许反斜杠（跨平台歧义一律拒）。
/// 档名与头像 sidecar 名共用这一份判据。
fn check_relative(rel: &str) -> Result<(), StorageError> {
    let illegal = rel.is_empty()
        || rel.starts_with('/')
        || rel.contains('\\')
        || rel
            .split('/')
            .any(|s| s == ".." || s == "." || s.is_empty());
    if illegal {
        return Err(StorageError::IllegalFilename {
            name: rel.to_owned(),
        });
    }
    Ok(())
}

/// 协作数据的落点（上层传 `cute_core::paths::data_dir()` 的子目录即可）。
#[derive(Clone, Debug)]
pub struct ArchiveRoot {
    dir: PathBuf,
}

impl ArchiveRoot {
    /// 建立（或复用）协作数据目录。越界落点直接代码级拒绝，不靠调用方自觉。
    pub fn new(dir: impl AsRef<Path>) -> Result<Self, StorageError> {
        let dir = dir.as_ref().to_path_buf();
        let guard = dir.iter().any(|seg| {
            let name = seg.to_string_lossy();
            RESERVED_AGENT_CONFIG_DIRS
                .iter()
                .any(|reserved| *reserved == name.as_ref())
        });
        if guard {
            return Err(StorageError::InsideAgentConfig {
                path: dir.display().to_string(),
            });
        }
        fs::create_dir_all(&dir).map_err(|e| StorageError::Io {
            context: format!("创建协作数据目录 {}", dir.display()),
            reason: e.to_string(),
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
        Ok(Self { dir })
    }

    /// 目录本身。
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 相对路径拼成绝对路径；非法相对名直接拒绝。
    pub fn path(&self, rel: &str) -> Result<PathBuf, StorageError> {
        check_relative(rel)?;
        Ok(self.dir.join(rel))
    }

    /// 原子写的临时档名（同目录，保证 rename 不跨设备）。
    fn tmp_path(&self, rel: &str) -> PathBuf {
        self.dir.join(format!(
            ".tmp-{}-{}",
            rel.replace('/', "_"),
            std::process::id()
        ))
    }

    /// 坏档备份名：`<stem>.corrupt-<毫秒时间戳><扩展名>`。
    fn corrupt_path(&self, rel: &str) -> PathBuf {
        let stamp = now_millis();
        match rel.rsplit_once('.') {
            Some((stem, ext)) => self.dir.join(format!("{stem}.corrupt-{stamp}.{ext}")),
            None => self.dir.join(format!("{rel}.corrupt-{stamp}")),
        }
    }
}

/// 读档的三态。
#[derive(Clone, Debug)]
pub enum Load<T> {
    /// 档还没出现过——首次运行是正常态，不是错误。
    NotFound,
    /// 读到了合法内容。
    Loaded(T),
    /// 档存在但解析失败：已备份，**未写回**。
    Corrupt {
        /// 原档的备份位置，可直接拿给用户看。
        backup: PathBuf,
        /// 解析失败的具体原因（serde 的原文）。
        reason: String,
    },
}

impl<T> Load<T> {
    /// 拿到值；`NotFound` / `Corrupt` 都返回 `None`，由调用方决定回落默认值还是提示用户。
    pub fn into_value(self) -> Option<T> {
        match self {
            Load::Loaded(value) => Some(value),
            Load::NotFound | Load::Corrupt { .. } => None,
        }
    }

    /// 是否为「存在但坏了」——UI 需要据此显示可见提示，不许静默起空档。
    pub fn is_corrupt(&self) -> bool {
        matches!(self, Load::Corrupt { .. })
    }

    /// 备份位置（仅 `Corrupt` 有）。
    pub fn backup(&self) -> Option<&Path> {
        match self {
            Load::Corrupt { backup, .. } => Some(backup),
            Load::NotFound | Load::Loaded(_) => None,
        }
    }
}

static CLAIMS: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();

fn claims() -> &'static Mutex<Vec<PathBuf>> {
    CLAIMS.get_or_init(|| Mutex::new(Vec::new()))
}

/// 按路径的写所有权凭据，Drop 即释放。
#[derive(Debug)]
struct PathClaim {
    path: PathBuf,
}

impl Drop for PathClaim {
    fn drop(&mut self) {
        if let Ok(mut held) = claims().lock() {
            held.retain(|p| p != &self.path);
        }
    }
}

fn claim(path: &Path) -> Result<PathClaim, StorageError> {
    let mut held = claims().lock().map_err(|_| StorageError::Io {
        context: "登记写所有权".to_owned(),
        reason: "锁被毒化".to_owned(),
    })?;
    if held.iter().any(|p| p == path) {
        return Err(StorageError::Busy {
            path: path.display().to_string(),
        });
    }
    held.push(path.to_path_buf());
    Ok(PathClaim {
        path: path.to_path_buf(),
    })
}

/// 一份 JSON 档的读写句柄，带坏档隔离态。
#[derive(Debug)]
pub struct Store<T> {
    root: ArchiveRoot,
    rel: String,
    quarantined: Option<PathBuf>,
    /// 写所有权凭据：同进程内第二个实例想开同一个档会被拒。
    _claim: PathClaim,
    _marker: std::marker::PhantomData<T>,
}

impl<T: Serialize + DeserializeOwned> Store<T> {
    /// 打开并读一次。**不会因为档坏就把它重建掉**，而是带着 `Corrupt` 返回，
    /// 让调用方决定怎么提示用户（R-3：静默失败零容忍）。
    pub fn open(root: ArchiveRoot, rel: &str) -> Result<(Self, Load<T>), StorageError> {
        let path = root.path(rel)?;
        let _claim = claim(&path)?;
        let load = read_at::<T>(&root, rel)?;
        let quarantined = match &load {
            Load::Corrupt { backup, .. } => Some(backup.clone()),
            Load::NotFound | Load::Loaded(_) => None,
        };
        Ok((
            Self {
                root,
                rel: rel.to_owned(),
                quarantined,
                _claim,
                _marker: std::marker::PhantomData,
            },
            load,
        ))
    }

    /// 档路径。
    pub fn path(&self) -> PathBuf {
        self.root
            .path(&self.rel)
            .unwrap_or_else(|_| self.root.dir().to_path_buf())
    }

    /// 是否处于隔离态。
    pub fn is_quarantined(&self) -> bool {
        self.quarantined.is_some()
    }

    /// 隔离时的备份位置。
    pub fn quarantine_backup(&self) -> Option<&Path> {
        self.quarantined.as_deref()
    }

    /// 用户确认「就要丢弃坏档」后调用；返回被丢弃的备份路径。
    /// 没在隔离态就是空操作，不会假装解除了什么。
    pub fn resolve_quarantine(&mut self) -> Option<PathBuf> {
        self.quarantined.take()
    }

    /// 覆盖写。**隔离态下拒绝**，除非先 [`resolve_quarantine`](Self::resolve_quarantine)。
    pub fn save(&mut self, value: &T) -> Result<(), StorageError> {
        if let Some(backup) = &self.quarantined {
            return Err(StorageError::Quarantined {
                backup: backup.display().to_string(),
            });
        }
        write_atomic(&self.root, &self.rel, value)
    }

    /// 重读（任务那种「一条边改两条任务」的场景，改完必须整表重读，
    /// 增量替换必漏另一条）。重读到坏档会重新进入隔离态。
    pub fn reload(&mut self) -> Result<Load<T>, StorageError> {
        let load = read_at::<T>(&self.root, &self.rel)?;
        self.quarantined = match &load {
            Load::Corrupt { backup, .. } => Some(backup.clone()),
            Load::NotFound | Load::Loaded(_) => None,
        };
        Ok(load)
    }
}

/// 读一份 JSON，区分三态；解析失败时**先备份再返回 Corrupt**。
fn read_at<T: DeserializeOwned>(root: &ArchiveRoot, rel: &str) -> Result<Load<T>, StorageError> {
    let path = root.path(rel)?;
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Load::NotFound),
        Err(e) => {
            return Err(StorageError::Io {
                context: format!("读取 {}", path.display()),
                reason: e.to_string(),
            });
        }
    };
    if text.trim().is_empty() {
        // 空文件不可能是我们原子写的产物，判坏档并备份，等用户表态。
        let backup = corrupt_backup(root, &path, rel)?;
        return Ok(Load::Corrupt {
            backup,
            reason: "文件为空（原子写不会产出空档，说明写入过程被打断过）".to_owned(),
        });
    }
    match serde_json::from_str::<T>(&text) {
        Ok(value) => Ok(Load::Loaded(value)),
        Err(e) => {
            let backup = corrupt_backup(root, &path, rel)?;
            Ok(Load::Corrupt {
                backup,
                reason: e.to_string(),
            })
        }
    }
}

fn corrupt_backup(root: &ArchiveRoot, path: &Path, rel: &str) -> Result<PathBuf, StorageError> {
    let backup = root.corrupt_path(rel);
    fs::copy(path, &backup).map_err(|e| StorageError::Io {
        context: format!("备份坏档 {} → {}", path.display(), backup.display()),
        reason: e.to_string(),
    })?;
    Ok(backup)
}

/// 原子写：写临时档 → 设权限 → rename。失败不留半截临时档。
fn write_atomic<T: Serialize>(
    root: &ArchiveRoot,
    rel: &str,
    value: &T,
) -> Result<(), StorageError> {
    let path = root.path(rel)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| StorageError::Io {
            context: format!("创建目录 {}", parent.display()),
            reason: e.to_string(),
        })?;
    }
    let tmp = root.tmp_path(rel);
    let text = serde_json::to_string_pretty(value).map_err(|e| StorageError::Io {
        context: format!("序列化 {}", path.display()),
        reason: e.to_string(),
    })?;
    fs::write(&tmp, text).map_err(|e| StorageError::Io {
        context: format!("写临时档 {}", tmp.display()),
        reason: e.to_string(),
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        StorageError::Io {
            context: format!("落盘 {} → {}", tmp.display(), path.display()),
            reason: e.to_string(),
        }
    })
}

/// 写头像 sidecar（PNG 字节），返回相对路径指针，可直接存进 `Role.avatar` /
/// `Group.avatar`。字节校验走 [`crate::contract::validate_avatar_bytes`]，不在这里另判一套。
pub fn write_avatar(root: &ArchiveRoot, rel: &str, bytes: &[u8]) -> Result<String, StorageError> {
    crate::contract::validate_avatar_bytes(bytes).map_err(|e| StorageError::Io {
        context: format!("校验头像 {rel}"),
        reason: e.to_string(),
    })?;
    let path = root.path(rel)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| StorageError::Io {
            context: format!("创建头像目录 {}", parent.display()),
            reason: e.to_string(),
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let tmp = root.tmp_path(rel);
    fs::write(&tmp, bytes).map_err(|e| StorageError::Io {
        context: format!("写头像临时档 {}", tmp.display()),
        reason: e.to_string(),
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        StorageError::Io {
            context: format!("落盘头像 {}", path.display()),
            reason: e.to_string(),
        }
    })?;
    Ok(rel.to_owned())
}
