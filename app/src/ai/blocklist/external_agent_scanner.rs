/// 扫描外部 agent（claude、qoder 等）的会话历史，提取会话信息供 UI 展示。
///
/// 性能关键设计：
/// - 首次扫描在**子线程**执行，避免在主线程（UI 线程）阻塞
/// - 结果缓存在内存，UI 菜单只查缓存（O(1)）
/// - **文件监听增量更新**：用 notify 监听 ~/.claude/projects 与 ~/.qoder/projects，
///   有新 JSONL 写入就只解析那一个文件更新缓存（秒级、只读 8KB head），不重扫全部
/// - 标题只读取文件**前 8KB**（第一条 user 消息通常在文件开头），绝不读完整 26MB 文件
/// - 目录名已编码路径（`-Users-caomunian-Study-cute` → `/Users/caomunian/Study/cute`），
///   cwd 仅作补充，不强依赖全文解析
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use notify_debouncer_full::notify::{self, RecursiveMode, Watcher};
use serde::Deserialize;

/// 一个外部 agent 会话的摘要信息
#[derive(Debug, Clone)]
pub struct ExternalAgentSession {
    /// 会话唯一 ID（JSONL 文件名去掉扩展名）
    pub session_id: String,
    /// agent 类型："claude"、"qoder" 等
    pub agent_type: String,
    /// 会话标题（第一条用户消息的前 N 个字符，或文件名）
    pub title: String,
    /// 会话使用过的所有工作目录（去重）
    pub directories: Vec<PathBuf>,
    /// 会话最后修改时间
    pub last_modified: SystemTime,
}

/// 所有已知的外部 agent。会话 JSONL 存放在 ~/.<name>/projects/<编码目录>/ 下。
/// 添加新 agent 只需在此追加（目录布局相同的 agent）。
const KNOWN_AGENT_NAMES: &[&str] = &["claude", "qoder", "gemini", "codex", "amp", "opencode"];

/// 已知的外部 agent 数据源
struct AgentSource {
    name: &'static str,
    projects_dir: PathBuf,
}

/// 全局缓存：扫描后保存，UI 只查这里
pub struct ExternalAgentCache {
    /// 按目录分组的所有会话
    by_dir: Arc<Mutex<HashMap<PathBuf, Vec<ExternalAgentSession>>>>,
    /// 上次扫描完成时间（用于增量刷新判断）。None = 从未扫描过。
    last_scan_complete: Arc<Mutex<Option<SystemTime>>>,
    /// 是否有扫描线程正在运行（避免并发重复扫描）
    scanning: Arc<Mutex<bool>>,
}

/// 增量刷新间隔：距上次扫描超过此时长，菜单打开时触发重新扫描。
/// 30 秒——会话结束后重新打开菜单即可看到新会话。
const RESCAN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

impl ExternalAgentCache {
    pub fn new() -> Self {
        Self {
            by_dir: Arc::new(Mutex::new(HashMap::new())),
            last_scan_complete: Arc::new(Mutex::new(None)),
            scanning: Arc::new(Mutex::new(false)),
        }
    }

    /// 从缓存中查询指定目录的会话（非阻塞，O(1) 查表）。
    ///
    /// 容错处理：若后台扫描线程 panic 导致锁毒化，这里取毒锁时拿回内部数据
    /// （最后一次写回的缓存），而不是让 UI 线程跟着 panic。
    pub fn sessions_for_directory(&self, dir: &Path) -> Vec<ExternalAgentSession> {
        let mut guard = match self.by_dir.lock() {
            Ok(g) => g,
            // 锁毒化（后台线程 panic），取回内部数据
            Err(e) => e.into_inner(),
        };
        let result = guard.get(dir).cloned().unwrap_or_default();
        log::info!(
            "[external_agent] 查询 {:?} → 命中 {} 条 (缓存 key 数={}, 该 key 精确匹配={})",
            dir,
            result.len(),
            guard.len(),
            guard.contains_key(dir)
        );
        result
    }

    /// 查询指定目录下最新的外部 agent 会话（按 last_modified 降序取第一个）。
    /// 用于页签标题：裸 `claude` 启动的新会话没有 session_id 可反查，
    /// 用「该目录下最近更新的会话」近似匹配当前终端正在跑的会话。
    /// `agent_type` 可选过滤（如只看 claude 的会话）。
    pub fn latest_session_in_directory(
        &self,
        dir: &Path,
        agent_type: Option<&str>,
    ) -> Option<ExternalAgentSession> {
        self.latest_session_in_directory_since(dir, agent_type, None)
    }

    /// 同 [`Self::latest_session_in_directory`]，但只考虑 `last_modified`
    /// 晚于 `since` 的会话。用于裸启动的新 agent 会话：会话被检测到之后
    /// 第一次对话落盘产生的 JSONL 才属于当前会话，之前的旧会话全部排除。
    pub fn latest_session_in_directory_since(
        &self,
        dir: &Path,
        agent_type: Option<&str>,
        since: Option<std::time::SystemTime>,
    ) -> Option<ExternalAgentSession> {
        let mut guard = match self.by_dir.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        guard
            .get(dir)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|session| {
                agent_type
                    .map(|t| session.agent_type == t)
                    .unwrap_or(true)
            })
            .filter(|session| match since {
                Some(since) => session.last_modified > since,
                None => true,
            })
            .max_by_key(|session| session.last_modified)
    }

    /// 按会话 ID 查询外部 agent 会话标题（跨所有目录）。
    /// 用于页签标题：`claude -r <session_id>` 恢复的会话在 CLI 空闲时
    /// 拿不到插件事件，从扫描缓存反查会话名。
    pub fn session_title_by_id(&self, session_id: &str) -> Option<String> {
        let mut guard = match self.by_dir.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        guard
            .values()
            .flatten()
            .find(|session| session.session_id == session_id)
            .map(|session| session.title.clone())
            .filter(|title| !title.trim().is_empty())
    }
}

/// 全局缓存实例（进程级单例）
///
/// 用法：
/// - 菜单打开时调用 [`global_cache().ensure_scan_started()`] 触发后台扫描
/// - 查询用 [`global_cache().sessions_for_directory(dir)`]，只读缓存不碰磁盘
pub fn global_cache() -> &'static ExternalAgentCache {
    static CACHE: std::sync::OnceLock<ExternalAgentCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(ExternalAgentCache::new)
}

impl ExternalAgentCache {
    /// 若从未扫描过，立即启动后台扫描；若距上次扫描完成超过 RESCAN_INTERVAL，
    /// 也重新扫描（增量刷新，让用户新开的会话能出现在 sidecar 里）。
    /// 已有扫描线程在跑时不重复 spawn。
    pub fn ensure_scan_started(&self) {
        let mut last_complete = match self.last_scan_complete.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        let need_scan = match *last_complete {
            None => true,
            Some(t) => SystemTime::now()
                .duration_since(t)
                .map(|d| d > RESCAN_INTERVAL)
                .unwrap_or(true),
        };
        if !need_scan {
            return;
        }
        // 检查是否有扫描线程在跑
        let mut scanning = match self.scanning.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        if *scanning {
            return;
        }
        *scanning = true;
        drop(last_complete);
        drop(scanning);
        self.scan_in_background_inner();
    }

    fn scan_in_background_inner(&self) {
        let cache = self.by_dir.clone();
        let last_complete = self.last_scan_complete.clone();
        let scanning = self.scanning.clone();
        std::thread::spawn(move || {
            log::info!("[external_agent] 后台扫描线程启动");
            let scanner = ExternalAgentScanner::new();
            let result = scanner.scan_all();
            let total = result.values().map(|v| v.len()).sum::<usize>();
            log::info!("[external_agent] 扫描完成，目录数={} 总会话数={}", result.len(), total);
            // 容错写回：锁毒化也能更新缓存
            match cache.lock() {
                Ok(mut g) => {
                    log::info!(
                        "[external_agent] 写回缓存，key 数={}，含 code-projects={}，前5个 key={:?}",
                        result.len(),
                        result.keys().any(|k| k.to_string_lossy().contains("code-projects")),
                        result.keys().take(5).collect::<Vec<_>>()
                    );
                    *g = result;
                }
                Err(e) => *e.into_inner() = result,
            }
            // 标记扫描完成时间，释放 scanning 标记
            let now = SystemTime::now();
            match last_complete.lock() {
                Ok(mut g) => *g = Some(now),
                Err(e) => *e.into_inner() = Some(now),
            }
            match scanning.lock() {
                Ok(mut g) => *g = false,
                Err(e) => *e.into_inner() = false,
            }
            // 扫描完成后启动文件监听（只启一次），新会话写入即时增量更新
            start_file_watcher(cache);
        });
    }
}

/// 启动文件监听线程，监听所有 agent 的 projects 目录。
/// 收到 JSONL 变化事件后只解析那一个文件，增量更新缓存。
/// 用 std::sync::OnceLock 保证只启动一次。
fn start_file_watcher(cache: Arc<Mutex<HashMap<PathBuf, Vec<ExternalAgentSession>>>>) {
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if STARTED.set(()).is_err() {
        return; // 已经启动过
    }

    std::thread::Builder::new()
        .name("external-agent-fs-watcher".into())
        .spawn(move || {
            let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
            let mut watch_roots = Vec::new();
            for agent_name in KNOWN_AGENT_NAMES {
                let projects_dir = home.join(format!(".{}/projects", agent_name));
                if projects_dir.is_dir() {
                    watch_roots.push(projects_dir);
                }
            }
            if watch_roots.is_empty() {
                return;
            }

            // 用 notify::RecommendedWatcher + channel，回调里只收集路径。
            // 通过 Watcher trait 的 new 构造（跨平台：macOS=FsEventWatcher 等）。
            let (tx, rx) = std::sync::mpsc::channel();
            let mut watcher: notify::RecommendedWatcher = match Watcher::new(
                move |res: notify::Result<notify::Event>| {
                    if let Ok(ev) = res {
                        for p in &ev.paths {
                            if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                                let _ = tx.send(p.clone());
                            }
                        }
                    }
                },
                notify::Config::default(),
            ) {
                Ok(w) => w,
                Err(e) => {
                    log::warn!("[external_agent] 启动文件监听失败: {e:?}");
                    return;
                }
            };

            for root in &watch_roots {
                if let Err(e) = watcher.watch(root, RecursiveMode::Recursive) {
                    log::warn!("[external_agent] 监听 {root:?} 失败: {e:?}");
                }
            }
            log::info!(
                "[external_agent] 文件监听已启动，监听 {} 个根目录",
                watch_roots.len()
            );

            // 保持 watcher 不被 drop：事件循环里持有它
            let scanner = ExternalAgentScanner::new();
            for file_path in rx {
                // 增量解析单个文件
                let Some(session) = scanner.parse_file(&file_path) else {
                    continue;
                };
                // 容错更新缓存
                let mut guard = match cache.lock() {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
                for dir in &session.directories {
                    let sessions = guard.entry(dir.clone()).or_default();
                    // 删掉同 id+agent 的旧条目，再插入新条目
                    sessions.retain(|s| {
                        !(s.session_id == session.session_id
                            && s.agent_type == session.agent_type)
                    });
                    sessions.push(session.clone());
                    sessions.sort_by(|a, b| b.last_modified.cmp(&a.last_modified));
                }
            }
            log::info!("[external_agent] 文件监听线程退出");
        })
        .ok();
}

pub struct ExternalAgentScanner {
    sources: Vec<AgentSource>,
}

impl ExternalAgentScanner {
    pub fn new() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let mut sources = Vec::new();

        // 添加新的 agent 只需在 KNOWN_AGENT_NAMES 加一项
        for agent_name in KNOWN_AGENT_NAMES {
            let projects_dir = home.join(format!(".{}/projects", agent_name));
            if projects_dir.is_dir() {
                sources.push(AgentSource {
                    name: agent_name,
                    projects_dir,
                });
            }
        }

        Self { sources }
    }

    /// 扫描所有已知 agent 的会话，返回按目录分组的会话列表
    /// 在子线程调用，可安全读取全部文件
    pub fn scan_all(&self) -> HashMap<PathBuf, Vec<ExternalAgentSession>> {
        let mut by_dir: HashMap<PathBuf, Vec<ExternalAgentSession>> = HashMap::new();

        for source in &self.sources {
            for session in self.scan_source(source) {
                log::info!(
                    "[external_agent] scan_all session: id={} agent={} dirs={:?}",
                    session.session_id, session.agent_type, session.directories
                );
                for dir in &session.directories {
                    by_dir.entry(dir.clone()).or_default().push(session.clone());
                }
            }
        }

        // 每个目录下按最后修改时间倒序，去重
        for sessions in by_dir.values_mut() {
            sessions.sort_by(|a, b| b.last_modified.cmp(&a.last_modified));
            sessions.dedup_by(|a, b| a.session_id == b.session_id && a.agent_type == b.agent_type);
        }

        by_dir
    }

    fn scan_source(&self, source: &AgentSource) -> Vec<ExternalAgentSession> {
        let mut sessions = Vec::new();

        let entries = match fs::read_dir(&source.projects_dir) {
            Ok(e) => e,
            Err(_) => return sessions,
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }

            let dir_name = match entry.file_name().into_string() {
                Ok(n) => n,
                Err(_) => continue,
            };
            let decoded_dir = decode_dir_name(&dir_name);

            let jsonl_entries = match fs::read_dir(&path) {
                Ok(e) => e,
                Err(_) => continue,
            };

            for jsonl_entry in jsonl_entries.flatten() {
                let jsonl_path = jsonl_entry.path();
                if jsonl_path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                    continue;
                }

                let session_id = jsonl_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();

                if session_id.is_empty() {
                    continue;
                }

                let last_modified = jsonl_entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);

                let (title, directories) = parse_jsonl_session_head(&jsonl_path, &decoded_dir);

                sessions.push(ExternalAgentSession {
                    session_id,
                    agent_type: source.name.to_string(),
                    title,
                    directories,
                    last_modified,
                });
            }
        }

        sessions
    }

    /// 增量解析单个 JSONL 文件，返回其会话信息。
    /// 用于文件监听回调：收到文件变更事件后只解析那一个文件，不重扫全部。
    /// 路径形如 ~/.claude/projects/-Users-.../<uuid>.jsonl，
    /// 从中反推 agent_type 与解码后的目录。
    pub fn parse_file(&self, file_path: &Path) -> Option<ExternalAgentSession> {
        // 验证是 .jsonl 文件
        if file_path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            return None;
        }

        // 反推 agent_type：路径里应该含 ".<agent>/projects"
        let agent_type = self.sources.iter().find_map(|s| {
            // s.projects_dir 形如 ~/.claude/projects
            let projects_dir_str = s.projects_dir.to_string_lossy();
            let file_str = file_path.to_string_lossy();
            // 用标准化比较（忽略末尾斜杠差异）
            let norm = |p: &str| p.trim_end_matches('/').to_string();
            if norm(&file_str).starts_with(&norm(&projects_dir_str)) {
                Some(s.name.to_string())
            } else {
                None
            }
        })?;

        // 反推 decoded_dir：文件父目录名就是编码后的目录名
        let parent_dir = file_path.parent()?;
        let dir_name = parent_dir.file_name()?.to_str()?;
        let decoded_dir = decode_dir_name(dir_name);

        let session_id = file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if session_id.is_empty() {
            return None;
        }

        let last_modified = fs::metadata(file_path)
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);

        let (title, directories) = parse_jsonl_session_head(file_path, &decoded_dir);

        Some(ExternalAgentSession {
            session_id,
            agent_type,
            title,
            directories,
            last_modified,
        })
    }
}

/// 解析目录名编码：-Users-caomunian-Study-cute → /Users/caomunian/Study/cute
fn decode_dir_name(name: &str) -> PathBuf {
    if name == "-" {
        return PathBuf::from("/");
    }
    // 用 strip_prefix 避免裸字节切片（&name[1..]）在非 ASCII 首字符时 panic
    let path_str = match name.strip_prefix('-') {
        Some(rest) => format!("/{}", rest.replace('-', "/")),
        None => name.replace('-', "/"),
    };
    PathBuf::from(path_str)
}

/// JSONL 行结构（只取需要的字段）
/// 实际格式：{"type":"user","message":{"role":"user","content":"..."},"cwd":"/path",...}
#[derive(Deserialize, Debug)]
struct JsonlLine {
    #[serde(rename = "type")]
    line_type: Option<String>,
    message: Option<JsonlMessage>,
    cwd: Option<String>,
}

#[derive(Deserialize, Debug)]
struct JsonlMessage {
    content: Option<serde_json::Value>,
}

/// 只读取文件**前 8KB** 提取标题和 cwd，避免读完整大文件（可能 26MB）
fn parse_jsonl_session_head(path: &Path, fallback_dir: &Path) -> (String, Vec<PathBuf>) {
    use std::io::Read;

    let mut file = match fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return (fallback_title(path), vec![fallback_dir.to_path_buf()]),
    };

    // 只读前 8KB
    let mut head = [0u8; 8192];
    let n = match file.read(&mut head) {
        Ok(n) => n,
        Err(_) => return (fallback_title(path), vec![fallback_dir.to_path_buf()]),
    };

    let text = String::from_utf8_lossy(&head[..n]);
    let mut title = None;
    let mut cwd_set: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();

    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }

        let parsed: JsonlLine = match serde_json::from_str(line) {
            Ok(p) => p,
            Err(_) => continue,
        };

        // 提取 cwd（顶层字段）
        if let Some(ref cwd) = parsed.cwd {
            let p = PathBuf::from(cwd);
            if p.is_absolute() {
                cwd_set.insert(p);
            }
        }

        // 提取标题：顶层 type=="user" 的行的 message.content 的前 60 字符
        if title.is_none() {
            if parsed.line_type.as_deref() == Some("user") {
                if let Some(ref msg) = parsed.message {
                    if let Some(ref content) = msg.content {
                        let text = extract_text(content);
                        if !text.is_empty() {
                            title = Some(truncate_title(&text, 60));
                        }
                    }
                }
            }
        }
    }

    let title = title.unwrap_or_else(|| fallback_title(path));
    let mut directories: Vec<PathBuf> = cwd_set.into_iter().collect();
    directories.sort();

    if directories.is_empty() {
        directories.push(fallback_dir.to_path_buf());
    }

    (title, directories)
}

fn extract_text(content: &serde_json::Value) -> String {
    match content {
        serde_json::Value::String(s) => {
            // 跳过系统注入的前缀消息（如 <local-command-caveat>、<system-reminder>），
            // 这些不是用户真正的提问，用作标题会误导。
            let trimmed = s.trim_start();
            if trimmed.starts_with('<') && trimmed.contains('>') {
                return String::new();
            }
            s.clone()
        }
        serde_json::Value::Array(arr) => {
            let mut text = String::new();
            for item in arr {
                if let Some(obj) = item.as_object() {
                    if let Some(serde_json::Value::String(t)) = obj.get("text") {
                        if !text.is_empty() {
                            text.push(' ');
                        }
                        text.push_str(t);
                    }
                }
            }
            text
        }
        _ => String::new(),
    }
}

fn truncate_title(text: &str, max_len: usize) -> String {
    // 取第一行，去除换行
    let text = text.lines().next().unwrap_or("").trim();
    // 按字符（而非字节）截断，避免在多字节字符（如中文）中间切片导致 panic
    if text.chars().count() <= max_len {
        text.to_string()
    } else {
        let truncated: String = text.chars().take(max_len.saturating_sub(1)).collect();
        format!("{}...", truncated)
    }
}

fn fallback_title(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_dir_name() {
        assert_eq!(
            decode_dir_name("-Users-caomunian-Study-cute"),
            PathBuf::from("/Users/caomunian/Study/cute")
        );
        assert_eq!(decode_dir_name("-"), PathBuf::from("/"));
        assert_eq!(
            decode_dir_name("-Users-caomunian"),
            PathBuf::from("/Users/caomunian")
        );
    }

    #[test]
    fn test_truncate_title() {
        assert_eq!(truncate_title("hello world", 20), "hello world");
        assert_eq!(
            truncate_title("hello world this is a long text", 15),
            "hello world th..."
        );
        assert_eq!(truncate_title("line1\nline2\nline3", 20), "line1");
        // 多字节字符不得 panic，且按字符数截断
        assert_eq!(
            truncate_title("这是一个很长很长的中文标题需要被截断处理", 10),
            "这是一个很长很长的中..."
        );
    }
}
