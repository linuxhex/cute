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
    /// 标题取自「文件尾部最新一条用户消息」而非首条消息。
    /// 这种标题是长对话原文截断，适合再交给 AI 总结成短标题。
    pub title_needs_summary: bool,
    /// 标题仍是 fallback（session_id）时的重捞计数。会话刚落盘时可能
    /// 还没有真实用户消息，等一会（用户发起新对话落盘后）再重读尾部。
    pub title_retry_count: usize,
    /// 会话 JSONL 文件路径：标题重捞时按路径重读文件。
    pub jsonl_path: PathBuf,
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
    /// session_id → 标题 的二级索引。渲染路径每帧每 tab 都会按
    /// session_id 反查标题（session_title_by_id），没有索引的话每次
    /// 都要线性扫全部会话——100 个 agent tab 时是每帧 100 次 O(N) 扫描。
    /// 与 by_dir 一起在写回时同步重建。
    title_by_session_id: Arc<Mutex<HashMap<String, String>>>,
    /// 上次扫描完成时间（用于增量刷新判断）。None = 从未扫描过。
    last_scan_complete: Arc<Mutex<Option<SystemTime>>>,
    /// 是否有扫描线程正在运行（避免并发重复扫描）
    scanning: Arc<Mutex<bool>>,
}

/// 每个会话最多重捞次数（事件驱动重捞的上限：超过后不再跟随写入事件
/// 重读尾部，fail-open 保留 fallback 标题）。
const TITLE_RETRY_MAX: usize = 10;

/// `claude -p` 标题总结的超时。超时杀进程 fail-open（保留原文截断标题），
/// 防止 LLM 卡死时调用线程被永久阻塞、进程堆积。
const CLAUDE_SUMMARY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// 每个项目目录最多解析的会话数（按 last_modified 倒序取前 N）。
/// 与 history_model 的 MAX_HISTORICAL_CONVERSATIONS 对齐：历史索引本来就
/// 只滚动保留 100 条，扫描层没有上限的话每 30s 全量重扫会把磁盘上几千个
/// 历史会话文件各读一遍 head 8KB + tail 64KB，多开 agent 时 IO 风暴卡死 UI。
/// 只取 metadata 排序、不读文件内容，新会话 mtime 更新自然挤掉旧的（滚动更新）。
const MAX_SESSIONS_PER_PROJECT_DIR: usize = 100;

/// 进程级解析缓存：jsonl 路径 → (上次解析时的 mtime, 解析结果)。
/// mtime 未变的会话直接复用上次解析结果，不重读 head/tail——30s 全量重扫
/// 时只有正在被 agent 写入的活跃会话才做真实文件 IO，历史会话零开销。
static PARSE_CACHE: std::sync::OnceLock<
    std::sync::Mutex<HashMap<PathBuf, (SystemTime, ExternalAgentSession)>>,
> = std::sync::OnceLock::new();

fn parse_cache() -> &'static std::sync::Mutex<HashMap<PathBuf, (SystemTime, ExternalAgentSession)>>
{
    PARSE_CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// 全进程并发的 `claude -p` 标题总结上限。watcher 每次会话写入都会 spawn
/// 总结线程，没有闸的话高频写入 + LLM 卡顿时会进程堆积拖垮系统。
const MAX_CONCURRENT_CLAUDE_SUMMARIES: usize = 2;

/// 全局并发闸：同时最多 MAX_CONCURRENT_CLAUDE_SUMMARIES 个 claude 总结进程。
/// 用计数信号量实现（acquire 不阻塞，拿不到就跳过本轮，fail-open）。
static CLAUDE_SUMMARY_SEMAPHORE: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// 非阻塞信号量 permit：drop 时自动释放。
struct ClaudeSummaryPermit;

impl ClaudeSummaryPermit {
    fn acquire() -> Option<Self> {
        let current = CLAUDE_SUMMARY_SEMAPHORE.load(std::sync::atomic::Ordering::Relaxed);
        (current < MAX_CONCURRENT_CLAUDE_SUMMARIES)
            .then(|| {
                CLAUDE_SUMMARY_SEMAPHORE.compare_exchange(
                    current,
                    current + 1,
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Relaxed,
                )
            })
            .and_then(|r| r.ok())
            .map(|_| ClaudeSummaryPermit)
    }
}

impl Drop for ClaudeSummaryPermit {
    fn drop(&mut self) {
        CLAUDE_SUMMARY_SEMAPHORE.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

impl ExternalAgentCache {
    pub fn new() -> Self {
        Self {
            by_dir: Arc::new(Mutex::new(HashMap::new())),
            title_by_session_id: Arc::new(Mutex::new(HashMap::new())),
            last_scan_complete: Arc::new(Mutex::new(None)),
            scanning: Arc::new(Mutex::new(false)),
        }
    }

    /// 从缓存中查询指定目录的会话（非阻塞，O(1) 查表）。
    ///
    /// 容错处理：若后台扫描线程 panic 导致锁毒化，这里取毒锁时拿回内部数据
    /// （最后一次写回的缓存），而不是让 UI 线程跟着 panic。
    pub fn sessions_for_directory(&self, dir: &Path) -> Vec<ExternalAgentSession> {
        let guard = match self.by_dir.try_lock() {
            Ok(g) => g,
            // 锁被后台线程（watcher/扫描/总结写回）短暂持有时直接返回空：
            // 本方法在渲染路径调用，阻塞等锁会卡 UI——下一帧会重试。
            Err(std::sync::TryLockError::WouldBlock) => return Vec::new(),
            // 锁毒化（后台线程 panic），取回内部数据
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        };
        let result = guard.get(dir).cloned().unwrap_or_default();
        // 渲染路径每帧调用，移除日志避免开销
        result
    }

    /// 查询指定目录下最新的外部 agent 会话（按 last_modified 降序取第一个）。
    /// 用于页签标题：裸 `claude` 启动的新会话没有 session_id 可反查，
    /// 用「该目录下最近更新的会话」近似匹配当前终端正在跑的会话。
    /// `agent_type` 可选过滤（如只看 claude 的会话）。
    #[allow(dead_code)]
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
        let guard = match self.by_dir.try_lock() {
            Ok(g) => g,
            // 渲染路径调用：锁被后台线程持有时跳过本帧，避免阻塞 UI。
            Err(std::sync::TryLockError::WouldBlock) => return None,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        };
        guard
            .get(dir)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|session| agent_type.map(|t| session.agent_type == t).unwrap_or(true))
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
        // 走 session_id 二级索引，O(1)——渲染路径每帧每 tab 调用，
        // 线性扫全部会话在 100 agent 场景下是每帧 100 次 O(N)。
        let guard = match self.title_by_session_id.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::WouldBlock) => return None,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        };
        guard
            .get(session_id)
            .cloned()
            .filter(|t| !t.trim().is_empty())
    }

    /// 增量更新索引单条（watcher 增量写回后调用，避免整表重建）。
    fn update_title_index_entry(&self, session_id: &str, title: &str) {
        let mut guard = match self.title_by_session_id.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::WouldBlock) => return,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        };
        if title.trim().is_empty() {
            guard.remove(session_id);
        } else {
            guard.insert(session_id.to_string(), title.to_string());
        }
    }

    /// 重建 session_id → 标题 二级索引（by_dir 变更后调用）。
    /// 同一 session_id 出现在多个目录时取任意一个非空标题即可。
    fn rebuild_title_index(&self) {
        let by_dir = match self.by_dir.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::WouldBlock) => return,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        };
        let mut index: HashMap<String, String> = HashMap::new();
        for session in by_dir.values().flatten() {
            if !session.title.trim().is_empty() {
                index
                    .entry(session.session_id.clone())
                    .or_insert_with(|| session.title.clone());
            }
        }
        drop(by_dir);
        match self.title_by_session_id.lock() {
            Ok(mut g) => *g = index,
            Err(e) => *e.into_inner() = index,
        }
    }

    /// 触发指定会话的标题 AI 总结升级（异步、幂等、fail-open）。
    /// 页签标题解析发现该会话标题是「用户消息原文截断」
    /// （title_needs_summary）时调用：后台用 `claude -p` 把原文压成
    /// ≤12 字标题回写缓存，下次渲染自然拿到短标题。已在总结中或
    /// 已总结过的会话直接跳过。
    ///
    /// 总结任务跑在 background executor（线程池）上——此前每次都裸起
    /// OS 线程，多页签多会话时线程堆积。executor 由调用方传入（渲染
    /// 路径拿得到 AppContext）。
    pub fn request_title_summary(
        &self,
        executor: std::sync::Arc<cuteui::r#async::executor::Background>,
        session_id: &str,
    ) {
        // 收集与标记在一次加锁内完成，避免渲染路径高帧率下两帧并发
        // 调用各自收集到一份 pending（竞态导致重复总结）。
        // try_lock：本方法在渲染路径调用，锁被后台线程持有时直接跳过
        // （下一帧重试），阻塞等锁会卡 UI。
        let pending: Vec<(String, String, String)> = {
            let mut guard = match self.by_dir.try_lock() {
                Ok(g) => g,
                Err(std::sync::TryLockError::WouldBlock) => return,
                Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            };
            let mut pending: Vec<(String, String, String)> = guard
                .values()
                .flatten()
                .filter(|s| s.session_id == session_id && s.title_needs_summary)
                .map(|s| (s.session_id.clone(), s.agent_type.clone(), s.title.clone()))
                .collect();
            // 按 (session_id, agent_type) 去重（同一会话出现在多个目录）
            let mut seen = std::collections::HashSet::new();
            pending.retain(|(id, agent, _)| seen.insert((id.clone(), agent.clone())));
            if !pending.is_empty() {
                // 标记为「不再需要总结」，后续帧直接跳过
                for dir_sessions in guard.values_mut() {
                    for session in dir_sessions.iter_mut() {
                        if session.session_id == session_id {
                            session.title_needs_summary = false;
                        }
                    }
                }
            }
            pending
        };
        if pending.is_empty() {
            return;
        }
        let cache = self.by_dir.clone();
        executor
            .spawn(async move {
                // claude -p 是阻塞子进程调用，放 spawn_blocking 池
                let cache = cache.clone();
                tokio::task::spawn_blocking(move || {
                    summarize_pending_titles(&cache, pending);
                })
                .await
                .ok();
            })
            .detach();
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
    /// 若从未扫描过，立即启动一次后台全量扫描；之后不再周期重扫——
    /// 新会话/新写入完全由文件监听（start_file_watcher）增量更新。
    /// 旧实现每 30s 全量重扫所有历史会话文件，多 agent 时 IO 风暴卡死 UI。
    ///
    /// 扫描任务跑在 background executor（线程池）上，executor 由调用方
    /// 传入（调用点都在渲染/事件路径，拿得到 AppContext）。
    pub fn ensure_scan_started(
        &self,
        executor: std::sync::Arc<cuteui::r#async::executor::Background>,
    ) {
        let last_complete = match self.last_scan_complete.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        // 只做首次扫描，之后永久跳过（增量更新交给 watcher）
        let need_scan = last_complete.is_none();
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
        self.scan_in_background_inner(executor);
    }

    fn scan_in_background_inner(
        &self,
        executor: std::sync::Arc<cuteui::r#async::executor::Background>,
    ) {
        let cache = self.by_dir.clone();
        let last_complete = self.last_scan_complete.clone();
        let scanning = self.scanning.clone();
        // 扫描是阻塞 IO（read_dir + 文件 head/tail），放 spawn_blocking 池。
        // 一次扫描只占一个池线程；scan_all 内部的 per-source 并行仍用
        // std::thread::scope（短生命周期、随扫描结束回收，不堆积）。
        let outer_executor = executor.clone();
        executor
            .spawn(async move {
                let cache = cache.clone();
                let last_complete = last_complete.clone();
                let scanning = scanning.clone();
                let executor = outer_executor.clone();
                tokio::task::spawn_blocking(move || {
                    scan_and_write_back(cache, last_complete, scanning, executor);
                })
                .await
                .ok();
            })
            .detach();
    }
}

/// 一次全量扫描的完整流程（原 scan_in_background_inner 线程体）。
/// 在 background executor 的 spawn_blocking 线程上执行。
fn scan_and_write_back(
    cache: Arc<Mutex<HashMap<PathBuf, Vec<ExternalAgentSession>>>>,
    last_complete: Arc<Mutex<Option<SystemTime>>>,
    scanning: Arc<Mutex<bool>>,
    executor: std::sync::Arc<cuteui::r#async::executor::Background>,
) {
    log::debug!("[external_agent] 后台扫描线程启动");
    let scanner = ExternalAgentScanner::new();
    let result = scanner.scan_all();
    let total = result.values().map(|v| v.len()).sum::<usize>();
    log::info!(
        "[external_agent] 扫描完成: {} 目录, {} 会话",
        result.len(),
        total
    );
    // 容错写回：锁毒化也能更新缓存。
    // 防泄漏：全量重扫每 30s 一次，scan_all 会把已总结标题的会话
    // 重新解析回「待总结」状态（title_needs_summary=true），若直接
    // 整体覆盖缓存，已总结的会话每轮重扫都会再触发一次 claude -p
    // 总结，进程堆积拖垮系统。写回前先收集旧缓存里已总结完成的
    // (session_id, agent_type) → title，合并保留。
    let summarized: std::collections::HashMap<(String, String), String> = {
        let guard = match cache.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        guard
            .values()
            .flatten()
            .filter(|s| !s.title_needs_summary && s.title_retry_count == 0)
            .map(|s| {
                (
                    (s.session_id.clone(), s.agent_type.clone()),
                    s.title.clone(),
                )
            })
            .collect()
    };
    let mut result = result;
    for sessions in result.values_mut() {
        for session in sessions.iter_mut() {
            if let Some(title) =
                summarized.get(&(session.session_id.clone(), session.agent_type.clone()))
            {
                session.title = title.clone();
                session.title_needs_summary = false;
                session.title_retry_count = 0;
            }
        }
    }
    match cache.lock() {
        Ok(mut g) => {
            *g = result;
        }
        Err(e) => *e.into_inner() = result,
    }
    // 重建 session_id → 标题 二级索引（渲染路径 O(1) 反查用）
    global_cache().rebuild_title_index();
    // 对「标题取自尾部最新用户消息」的会话做 AI 总结，把长对话
    // 原文截断压成 ≤12 字标题（fail-open，失败保留原文截断）。
    let pending: Vec<(String, String, String)> = match cache.lock() {
        Ok(g) => g
            .values()
            .flatten()
            .filter(|s| s.title_needs_summary)
            .map(|s| (s.session_id.clone(), s.agent_type.clone(), s.title.clone()))
            .collect(),
        Err(e) => e
            .into_inner()
            .values()
            .flatten()
            .filter(|s| s.title_needs_summary)
            .map(|s| (s.session_id.clone(), s.agent_type.clone(), s.title.clone()))
            .collect(),
    };
    // 按 (session_id, agent_type) 去重（同一会话出现在多个目录）
    let mut seen = std::collections::HashSet::new();
    let pending: Vec<_> = pending
        .into_iter()
        .filter(|(id, agent, _)| seen.insert((id.clone(), agent.clone())))
        .collect();
    if !pending.is_empty() {
        log::debug!("[external_agent] {} 个会话标题待 AI 总结", pending.len());
        summarize_pending_titles(&cache, pending);
    }
    // 标题仍是 fallback 的会话（刚落盘、还没有真实用户消息）不再起
    // 轮询线程重捞——事件驱动：该会话下一次 JSONL 写入事件会触发
    // watcher 的 retry>0 分支立即重读尾部（见 start_file_watcher）。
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
    start_file_watcher(cache, executor);
}

/// 启动文件监听线程，监听所有 agent 的 projects 目录。
/// 收到 JSONL 变化事件后只解析那一个文件，增量更新缓存。
/// 用 std::sync::OnceLock 保证只启动一次。
fn start_file_watcher(
    cache: Arc<Mutex<HashMap<PathBuf, Vec<ExternalAgentSession>>>>,
    executor: std::sync::Arc<cuteui::r#async::executor::Background>,
) {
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
            // 事件合并（debounce）：活跃会话每写一行 JSONL 都会产生事件，
            // 多 agent 高频输出时逐条解析（head 8KB + tail 64KB）会让
            // watcher 线程跟不上、事件堆积。攒 500ms 批量处理，同一文件
            // 只解析一次，标题更新最多延迟 500ms，用户无感。
            const WATCHER_DEBOUNCE: std::time::Duration =
                std::time::Duration::from_millis(500);
            let mut pending_files: std::collections::HashSet<PathBuf> =
                std::collections::HashSet::new();
            let mut last_flush = std::time::Instant::now();
            loop {
                // 阻塞等下一条事件；批量窗口内到达的事件继续攒
                let file_path = match rx.recv_timeout(WATCHER_DEBOUNCE) {
                    Ok(p) => p,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => PathBuf::new(),
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                };
                if !file_path.as_os_str().is_empty() {
                    pending_files.insert(file_path);
                    // 窗口内继续非阻塞收，攒满一批
                    while let Ok(p) = rx.try_recv() {
                        pending_files.insert(p);
                    }
                    if last_flush.elapsed() < WATCHER_DEBOUNCE {
                        continue;
                    }
                }
                if pending_files.is_empty() {
                    last_flush = std::time::Instant::now();
                    continue;
                }
                last_flush = std::time::Instant::now();
                let batch: Vec<PathBuf> = pending_files.drain().collect();
                for file_path in batch {
                    // 增量解析单个文件
                    let Some(session) = scanner.parse_file(&file_path) else {
                        continue;
                    };
                    // 容错更新缓存
                    let mut guard = match cache.lock() {
                        Ok(g) => g,
                        Err(e) => e.into_inner(),
                    };
                    // 防泄漏：文件监听对活跃会话每次写入都会重新解析。若
                    // 缓存里该会话已总结过标题（title_needs_summary=false 且
                    // retry=0 且已有非 fallback 标题），保留已总结状态，
                    // 否则活跃会话每写一行 JSONL 就触发一次 claude -p 总结，
                    // 进程堆积会拖垮系统（表现为运行一段时间后卡死）。
                    let existing_state = guard.values().flatten().find_map(|s| {
                        if s.session_id == session.session_id
                            && s.agent_type == session.agent_type
                        {
                            Some((s.title_needs_summary, s.title_retry_count))
                        } else {
                            None
                        }
                    });
                    let mut session = session;
                    if let Some((false, 0)) = existing_state {
                        // 已总结完成：不再标记需要总结
                        session.title_needs_summary = false;
                        session.title_retry_count = 0;
                    }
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
                    drop(guard);
                    // watcher 更新后同步 session_id 索引（标题可能已变化）
                    global_cache().update_title_index_entry(&session.session_id, &session.title);
                    // 新会话标题取自尾部原文截断时，AI 总结成短标题（fail-open）。
                    // 放子线程跑：summarize_pending_titles 里 claude -p 最长 30s，
                    // 同步跑会阻塞 watcher 事件循环，导致 JSONL 事件堆积。
                    // 并发闸（ClaudeSummaryPermit）保证不会进程堆积。
                    if session.title_needs_summary {
                        let cache_clone = cache.clone();
                        let pending = vec![(
                            session.session_id.clone(),
                            session.agent_type.clone(),
                            session.title.clone(),
                        )];
                        // 跑在 background executor 的 spawn_blocking 池上：
                        // claude -p 是阻塞子进程调用，此前每次裸起 OS 线程，
                        // 高频写入时线程堆积。
                        executor.spawn(async move {
                            tokio::task::spawn_blocking(move || {
                                summarize_pending_titles(&cache_clone, pending);
                            })
                            .await
                            .ok();
                        }).detach();
                    }
                    // 标题仍是 fallback 的会话：文件刚有新写入（用户发起了新
                    // 对话），立即重读尾部捞标题——事件驱动的重捞路径（旧的
                    // 30s 轮询线程已删除，完全靠这里的写入事件触发）。
                    // AI 总结放子线程跑：claude -p 可能要几秒到几十秒，同步
                    // 跑会阻塞 watcher 线程，导致后续 JSONL 事件堆积。
                    if session.title_retry_count > 0 && session.title_retry_count < TITLE_RETRY_MAX
                    {
                        if let Some(text) = latest_user_message_in_tail(&session.jsonl_path) {
                            let title = truncate_title(&text, 60);
                            let session_id = session.session_id.clone();
                            let agent_type = session.agent_type.clone();
                            let cache_clone = cache.clone();
                            // 先标记 retry=0 防止后续写入重复触发
                            {
                                let mut guard = match cache.lock() {
                                    Ok(g) => g,
                                    Err(e) => e.into_inner(),
                                };
                                for dir_sessions in guard.values_mut() {
                                    for s in dir_sessions.iter_mut() {
                                        if s.session_id == session.session_id
                                            && s.agent_type == session.agent_type
                                        {
                                            s.title = title.clone();
                                            s.title_retry_count = 0;
                                        }
                                    }
                                }
                                global_cache()
                                    .update_title_index_entry(&session.session_id, &title);
                            }
                            // 同上：跑 spawn_blocking 池，不裸起线程
                            executor.spawn(async move {
                                tokio::task::spawn_blocking(move || {
                                    let summarized = summarize_title_via_claude(
                                        &text.chars().take(200).collect::<String>(),
                                    )
                                    .unwrap_or_else(|e| {
                                        log::debug!(
                                            "[external_agent] watcher 标题 AI 总结失败: {e:#}"
                                        );
                                        title.clone()
                                    });
                                    let final_title = if summarized.is_empty() {
                                        title
                                    } else {
                                        summarized
                                    };
                                    let mut guard = match cache_clone.lock() {
                                        Ok(g) => g,
                                        Err(e) => e.into_inner(),
                                    };
                                    for dir_sessions in guard.values_mut() {
                                        for s in dir_sessions.iter_mut() {
                                            if s.session_id == session_id
                                                && s.agent_type == agent_type
                                            {
                                                s.title = final_title.clone();
                                                s.title_needs_summary = false;
                                            }
                                        }
                                    }
                                    global_cache()
                                        .update_title_index_entry(&session_id, &final_title);
                                    log::debug!(
                                        "[external_agent] watcher 标题重捞成功: {session_id} → {final_title}"
                                    );
                                })
                                .await
                                .ok();
                            }).detach();
                        }
                    }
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
    /// 在子线程调用，可安全读取全部文件。
    /// 按 source 并行扫描（每个 agent 一个线程）——会话文件多时全量
    /// 重扫可能要数秒，串行会拉长「新会话出现在标题里」的延迟。
    pub fn scan_all(&self) -> HashMap<PathBuf, Vec<ExternalAgentSession>> {
        let per_source: Vec<HashMap<PathBuf, Vec<ExternalAgentSession>>> =
            std::thread::scope(|scope| {
                self.sources
                    .iter()
                    .map(|source| {
                        scope.spawn(move || {
                            let mut by_dir: HashMap<PathBuf, Vec<ExternalAgentSession>> =
                                HashMap::new();
                            for session in self.scan_source(source) {
                                // 逐会话日志降为 debug：几千个历史会话时
                                // INFO 一秒刷几千行本身就是卡顿来源之一。
                                log::debug!(
                                    "[external_agent] scan_all session: id={} agent={} dirs={:?}",
                                    session.session_id,
                                    session.agent_type,
                                    session.directories
                                );
                                for dir in &session.directories {
                                    by_dir.entry(dir.clone()).or_default().push(session.clone());
                                }
                            }
                            by_dir
                        })
                    })
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|handle| handle.join().unwrap_or_default())
                    .collect()
            });

        let mut by_dir: HashMap<PathBuf, Vec<ExternalAgentSession>> = HashMap::new();
        for source_map in per_source {
            for (dir, sessions) in source_map {
                by_dir.entry(dir).or_default().extend(sessions);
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

            // 第一遍只拿 metadata（文件名 + mtime），排序后只解析每个项目目录
            // 最近修改的 MAX_SESSIONS_PER_PROJECT_DIR 个会话——历史会话只参与
            // 排序、不读文件内容，避免几千个旧会话每轮重扫各读一遍 head/tail。
            let mut candidates: Vec<(PathBuf, SystemTime)> = Vec::new();
            for jsonl_entry in jsonl_entries.flatten() {
                let jsonl_path = jsonl_entry.path();
                if jsonl_path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                    continue;
                }
                let last_modified = jsonl_entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                candidates.push((jsonl_path, last_modified));
            }
            // mtime 倒序：新会话（含正在活跃写入的）排前面，滚动挤掉旧会话
            candidates.sort_by(|a, b| b.1.cmp(&a.1));
            candidates.truncate(MAX_SESSIONS_PER_PROJECT_DIR);

            for (jsonl_path, last_modified) in candidates {
                let session_id = jsonl_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();

                if session_id.is_empty() {
                    continue;
                }

                // mtime 增量跳过：文件没变直接复用上次解析结果（含标题），
                // 不重读 head 8KB / tail 64KB。30s 全量重扫时只有活跃会话
                // （正在被 agent 写入、mtime 变化）才做真实 IO。
                let reused = {
                    match parse_cache().lock() {
                        Ok(g) => g
                            .get(&jsonl_path)
                            .filter(|(cached_mtime, _)| *cached_mtime == last_modified)
                            .map(|(_, s)| s.clone()),
                        Err(e) => e
                            .into_inner()
                            .get(&jsonl_path)
                            .filter(|(cached_mtime, _)| *cached_mtime == last_modified)
                            .map(|(_, s)| s.clone()),
                    }
                };
                if let Some(mut session) = reused {
                    // last_modified 用本次 metadata 的值，保持排序新鲜
                    session.last_modified = last_modified;
                    sessions.push(session);
                    continue;
                }

                let (title, directories) = parse_jsonl_session_head(&jsonl_path, &decoded_dir);
                // head 里找不到用户消息（首条是斜杠命令/系统注入消息等）时，
                // 读文件尾部找最新一条用户消息做标题，避免退化成 session_id。
                // 尾部也捞不到（会话刚落盘、还没真实对话）→ 标记待重捞。
                let (title, title_needs_summary, title_retry_count) =
                    if title_is_fallback(&title, &session_id) {
                        match latest_user_message_in_tail(&jsonl_path) {
                            Some(text) => (truncate_title(&text, 60), true, 0),
                            None => (title, false, 1),
                        }
                    } else {
                        (title, false, 0)
                    };

                let session = ExternalAgentSession {
                    session_id,
                    agent_type: source.name.to_string(),
                    title,
                    title_needs_summary,
                    title_retry_count,
                    jsonl_path: jsonl_path.clone(),
                    directories,
                    last_modified,
                };
                // 写回 mtime 解析缓存，供下轮 30s 重扫增量跳过
                match parse_cache().lock() {
                    Ok(mut g) => g.insert(jsonl_path, (last_modified, session.clone())),
                    Err(e) => e
                        .into_inner()
                        .insert(jsonl_path, (last_modified, session.clone())),
                };
                sessions.push(session);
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
        let (title, title_needs_summary, title_retry_count) =
            if title_is_fallback(&title, &session_id) {
                match latest_user_message_in_tail(file_path) {
                    Some(text) => (truncate_title(&text, 60), true, 0),
                    None => (title, false, 1),
                }
            } else {
                (title, false, 0)
            };

        let session = ExternalAgentSession {
            session_id,
            agent_type,
            title,
            title_needs_summary,
            title_retry_count,
            jsonl_path: file_path.to_path_buf(),
            directories,
            last_modified,
        };
        // watcher 增量解析同样写回 mtime 缓存：watcher 更新过的会话，
        // 下轮 30s 重扫 mtime 一致直接复用，不再重读文件
        match parse_cache().lock() {
            Ok(mut g) => g.insert(file_path.to_path_buf(), (last_modified, session.clone())),
            Err(e) => e
                .into_inner()
                .insert(file_path.to_path_buf(), (last_modified, session.clone())),
        };
        
        // 定期清理过期缓存条目（文件不存在或超过24小时未访问）
        cleanup_parse_cache();
        
        Some(session)
    }
}

/// 清理过期的 parse_cache 条目，避免内存泄漏
fn cleanup_parse_cache() {
    use std::time::Duration;
    
    let mut cache = match parse_cache().lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    
    let now = SystemTime::now();
    let before = cache.len();
    cache.retain(|path, (mtime, _)| {
        // 文件不存在或修改时间超过24小时则删除
        path.exists() && mtime.elapsed().unwrap_or(Duration::MAX) < Duration::from_secs(86400)
    });
    let after = cache.len();
    if before != after {
        log::debug!(
            "[external_agent] 清理 {} 个过期缓存条目，剩余 {}",
            before - after,
            after
        );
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

/// 判断标题是否是 fallback（= session_id 文件名）：head 8KB 内没找到
/// 可用的用户消息时，标题会退化成 session_id，此时应尝试尾部兜底。
fn title_is_fallback(title: &str, session_id: &str) -> bool {
    title == session_id || title == "Unknown"
}

/// 读取文件**尾部 64KB**，找最新一条（最后一条）真实用户消息文本。
/// 用于 head 8KB 内没有用户消息的会话（首条是斜杠命令/系统注入消息）：
/// 此时用最新一条用户消息做标题，比 session_id 有意义得多。
fn latest_user_message_in_tail(path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    const TAIL: u64 = 64 * 1024;
    let start = len.saturating_sub(TAIL);
    file.seek(SeekFrom::Start(start)).ok()?;

    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return None;
    }
    let text = String::from_utf8_lossy(&buf);

    // 从尾部往前找第一条可解析、且 content 是真实用户文本的 user 行。
    // 注意尾部可能从一行中间开始，跳过第一行残缺数据。
    let lines: Vec<&str> = text.lines().collect();
    let start_idx = if start > 0 && !lines.is_empty() { 1 } else { 0 };
    for line in lines[start_idx..].iter().rev() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<JsonlLine>(line) else {
            continue;
        };
        if parsed.line_type.as_deref() != Some("user") {
            continue;
        }
        if let Some(ref msg) = parsed.message {
            if let Some(ref content) = msg.content {
                let text = extract_text(content);
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

/// 对 `title_needs_summary` 的会话做 AI 总结：把「最新一条用户消息原文」
/// 压成 ≤12 字标题后写回缓存。用 `claude -p`（与 history_model 的归档
/// 标题总结同款），fail-open——总结失败保留原文截断标题。
/// 在扫描线程里逐个串行调用，避免并发起一堆 claude 进程。
fn summarize_pending_titles(
    cache: &Arc<Mutex<HashMap<PathBuf, Vec<ExternalAgentSession>>>>,
    sessions: Vec<(String, String, String)>, // (session_id, agent_type, source_text)
) {
    for (session_id, agent_type, source_text) in sessions {
        let clipped: String = source_text.chars().take(200).collect();
        let Ok(title) = summarize_title_via_claude(&clipped) else {
            continue;
        };
        if title.is_empty() {
            continue;
        }
        let mut guard = match cache.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        for dir_sessions in guard.values_mut() {
            for session in dir_sessions.iter_mut() {
                if session.session_id == session_id && session.agent_type == agent_type {
                    session.title = title.clone();
                    session.title_needs_summary = false;
                }
            }
        }
        // AI 总结完成后同步 session_id 索引，渲染路径立即拿到短标题
        global_cache().update_title_index_entry(&session_id, &title);
    }
}

/// 用本地 `claude -p` 把素材压成 ≤12 字中文标题。失败返回 Err，调用方 fail-open。
fn summarize_title_via_claude(source_text: &str) -> anyhow::Result<String> {
    let prompt = format!(
        "用不超过12个汉字总结下面这段会话主题，只输出标题本身，不要引号、不要标点、不要解释：\n{source_text}"
    );
    // 并发闸：全进程同时最多 MAX_CONCURRENT_CLAUDE_SUMMARIES 个 claude 总结
    // 进程。活跃会话高频写 JSONL 时 watcher 会为每次写入 spawn 一个总结线程，
    // 没有闸的话 LLM 一卡就会进程堆积拖垮系统（历史上发生过）。
    // 拿不到 permit 直接跳过（fail-open，保留原文截断标题）。
    let Some(_permit) = ClaudeSummaryPermit::acquire() else {
        anyhow::bail!("too many concurrent claude summary processes; skipping");
    };
    let mut child = std::process::Command::new("claude")
        .arg("-p")
        .arg(&prompt)
        .arg("--output-format")
        .arg("text")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    // 超时保护：claude -p 卡死（网络问题、LLM 无响应）时杀掉进程 fail-open，
    // 否则调用线程会被永久阻塞，进而堆积。用 try_wait 轮询实现。
    let deadline = std::time::Instant::now() + CLAUDE_SUMMARY_TIMEOUT;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    anyhow::bail!("claude -p timed out after {:?}", CLAUDE_SUMMARY_TIMEOUT);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    };
    if !status.success() {
        use std::io::Read;
        let mut stderr = String::new();
        if let Some(mut err) = child.stderr.take() {
            let _ = err.read_to_string(&mut stderr);
        }
        anyhow::bail!("claude -p exited {}: {stderr}", status);
    }
    use std::io::Read;
    let mut stdout = String::new();
    if let Some(mut out) = child.stdout.take() {
        out.read_to_string(&mut stdout)?;
    }
    let raw = stdout;
    let title: String = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(12)
        .collect();
    Ok(title)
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
        // max_len=10：前 9 字 + "..."（省略号占一个名额）
        assert_eq!(
            truncate_title("这是一个很长很长的中文标题需要被截断处理", 10),
            "这是一个很长很长的..."
        );
    }

    /// 构造一个假的 agent projects 目录：<root>/<agent>/projects/<encoded_dir>/<id>.jsonl
    fn make_fake_projects_dir(
        root: &std::path::Path,
        agent: &str,
        encoded_dir: &str,
        session_id: &str,
        content: &str,
    ) -> PathBuf {
        let dir = root.join(agent).join("projects").join(encoded_dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{session_id}.jsonl"));
        std::fs::write(&path, content).unwrap();
        path
    }

    fn test_scanner_with_root(root: &std::path::Path) -> ExternalAgentScanner {
        ExternalAgentScanner {
            sources: vec![AgentSource {
                name: "claude",
                projects_dir: root.join("claude").join("projects"),
            }],
        }
    }

    /// 回归：每个项目目录只解析最近修改的 MAX_SESSIONS_PER_PROJECT_DIR 个
    /// 会话（滚动上限）——超过上限的旧会话不进结果，防止历史会话无限放大
    /// 扫描 IO（多 agent 卡死的根因之一）。
    #[test]
    fn test_scan_source_respects_rolling_limit() {
        let root = std::env::temp_dir().join(format!("cute-scanner-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        // 造 MAX+5 个会话，mtime 递增（越靠后越新）
        for i in 0..(MAX_SESSIONS_PER_PROJECT_DIR + 5) {
            let id = format!("session-{i:04}");
            make_fake_projects_dir(
                &root,
                "claude",
                "-Users-test-project",
                &id,
                &format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"msg {i}\"}},\"cwd\":\"/Users/test/project\"}}\n"),
            );
            // 显式拉开 mtime，保证排序稳定
            let path = root
                .join("claude/projects/-Users-test-project")
                .join(format!("{id}.jsonl"));
            let time =
                std::time::SystemTime::now() - std::time::Duration::from_secs(10000 - i as u64);
            let f = std::fs::File::options().append(true).open(&path).unwrap();
            f.set_modified(time).unwrap();
        }

        let scanner = test_scanner_with_root(&root);
        let source = &scanner.sources[0];
        let sessions = scanner.scan_source(source);
        assert_eq!(
            sessions.len(),
            MAX_SESSIONS_PER_PROJECT_DIR,
            "超出滚动上限的历史会话不应被解析"
        );
        // 最新的在前 100 个里，最旧的 5 个被滚动挤掉
        let ids: Vec<&str> = sessions.iter().map(|s| s.session_id.as_str()).collect();
        assert!(
            !ids.contains(&"session-0000".to_string().as_str())
                || MAX_SESSIONS_PER_PROJECT_DIR >= 105
        );
        assert!(ids.contains(&"session-0104"));

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 回归：mtime 未变的会话第二次扫描直接复用解析缓存（不重读文件）。
    /// 验证方式：篡改缓存里的标题后重扫，标题保持篡改值（说明没重新解析）。
    #[test]
    fn test_scan_source_reuses_unchanged_mtime() {
        let root = std::env::temp_dir().join(format!("cute-scanner-mtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        make_fake_projects_dir(
            &root,
            "claude",
            "-Users-test-project",
            "sess-a",
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"original\"},\"cwd\":\"/Users/test/project\"}\n",
        );

        let scanner = test_scanner_with_root(&root);
        let source = &scanner.sources[0];

        // 第一次扫描：真实解析
        let sessions = scanner.scan_source(source);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title, "original");

        // 篡改解析缓存标题（模拟「未重读文件」的观测点）
        {
            let mut cache = parse_cache().lock().unwrap();
            let (path, (mtime, mut session)) = cache
                .iter()
                .next()
                .map(|(k, v)| (k.clone(), v.clone()))
                .unwrap();
            session.title = "TAMPERED".to_string();
            cache.insert(path, (mtime, session));
        }

        // 第二次扫描：mtime 未变 → 复用缓存（标题保持 TAMPERED）
        let sessions2 = scanner.scan_source(source);
        assert_eq!(sessions2.len(), 1);
        assert_eq!(
            sessions2[0].title, "TAMPERED",
            "mtime 未变的会话应复用解析缓存，不重读文件"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 回归：session_id → 标题 二级索引——update_title_index_entry 后
    /// session_title_by_id 应 O(1) 命中；空标题应移除索引项。
    #[test]
    fn test_title_index_roundtrip() {
        let cache = ExternalAgentCache::new();
        assert!(cache.session_title_by_id("no-such-id").is_none());

        cache.update_title_index_entry("sess-1", "修复登录bug");
        assert_eq!(
            cache.session_title_by_id("sess-1").as_deref(),
            Some("修复登录bug")
        );

        // 空标题：移除索引项（fallback 标题不应被索引命中）
        cache.update_title_index_entry("sess-1", "  ");
        assert!(cache.session_title_by_id("sess-1").is_none());
    }
}
