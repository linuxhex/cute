/// 扫描外部 agent（claude、qoder 等）的会话历史，提取会话信息供 UI 展示。
///
/// 性能关键设计：
/// - 扫描在**子线程**执行，避免在主线程（UI 线程）阻塞
/// - 单次扫描后结果缓存在内存，UI 菜单只查缓存（O(1)）
/// - 标题只读取文件**前 8KB**（第一条 user 消息通常在文件开头），绝不读完整 26MB 文件
/// - 目录名已编码路径（`-Users-caomunian-Study-cute` → `/Users/caomunian/Study/cute`），
///   cwd 仅作补充，不强依赖全文解析
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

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

/// 已知的外部 agent 数据源
struct AgentSource {
    name: &'static str,
    projects_dir: PathBuf,
}

/// 全局缓存：扫描一次后保存，UI 只查这里
pub struct ExternalAgentCache {
    /// 按目录分组的所有会话
    by_dir: Arc<Mutex<HashMap<PathBuf, Vec<ExternalAgentSession>>>>,
    /// 是否已完成首次扫描
    scanned: Arc<Mutex<bool>>,
}

impl ExternalAgentCache {
    pub fn new() -> Self {
        Self {
            by_dir: Arc::new(Mutex::new(HashMap::new())),
            scanned: Arc::new(Mutex::new(false)),
        }
    }

    /// 在子线程中执行完整扫描（只调用一次）
    pub fn scan_in_background(&self) {
        let cache = self.by_dir.clone();
        let scanned_flag = self.scanned.clone();
        std::thread::spawn(move || {
            let scanner = ExternalAgentScanner::new();
            let result = scanner.scan_all();
            *cache.lock().unwrap() = result;
            *scanned_flag.lock().unwrap() = true;
        });
    }

    /// 从缓存中查询指定目录的会话（非阻塞，O(1) 查表）
    pub fn sessions_for_directory(&self, dir: &Path) -> Vec<ExternalAgentSession> {
        let guard = self.by_dir.lock().unwrap();
        let result = guard.get(dir).cloned().unwrap_or_default();
        log::info!(
            "[external_agent] 查询目录 {:?} → 命中 {} 条会话 (缓存目录总数={})",
            dir,
            result.len(),
            guard.len()
        );
        result
    }

    pub fn is_scanned(&self) -> bool {
        *self.scanned.lock().unwrap()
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
    /// 若尚未扫描，则启动后台扫描（幂等）
    pub fn ensure_scan_started(&self) {
        let mut scanned = self.scanned.lock().unwrap();
        if !*scanned {
            *scanned = true; // 先置位，防止重复启动
            self.scan_in_background_inner();
        }
    }

    fn scan_in_background_inner(&self) {
        // scanned 已置位，这里直接启动线程
        let cache = self.by_dir.clone();
        std::thread::spawn(move || {
            log::info!("[external_agent] 后台扫描线程启动");
            let scanner = ExternalAgentScanner::new();
            let result = scanner.scan_all();
            let total = result.values().map(|v| v.len()).sum::<usize>();
            log::info!("[external_agent] 扫描完成，目录数={} 总会话数={}", result.len(), total);
            *cache.lock().unwrap() = result;
        });
    }
}

pub struct ExternalAgentScanner {
    sources: Vec<AgentSource>,
}

impl ExternalAgentScanner {
    pub fn new() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let mut sources = Vec::new();

        // 添加新的 agent 只需在这里加一行
        for agent_name in &["claude", "qoder"] {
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
        let now = SystemTime::now();
        // 排除最近 1 分钟内修改的会话（可能是当前正在运行的）
        let one_minute_ago = now
            .checked_sub(std::time::Duration::from_secs(60))
            .unwrap_or(now);

        for source in &self.sources {
            for session in self.scan_source(source) {
                // 排除最近 1 分钟内修改的会话
                if session.last_modified > one_minute_ago {
                    continue;
                }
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
}

/// 解析目录名编码：-Users-caomunian-Study-cute → /Users/caomunian/Study/cute
fn decode_dir_name(name: &str) -> PathBuf {
    if name == "-" {
        return PathBuf::from("/");
    }
    let path_str = if name.starts_with('-') {
        // 第一个 - 代表 /，后面的 - 代表 /
        let without_first = &name[1..];
        format!("/{}", without_first.replace('-', "/"))
    } else {
        name.replace('-', "/")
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
    #[allow(dead_code)]
    role: Option<String>,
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
        serde_json::Value::String(s) => s.clone(),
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
