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
const KNOWN_AGENT_NAMES: &[&str] = &["claude", "qoder", "gemini", "codex", "amp", "opencode", "openbot"];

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

/// 增量刷新间隔：距上次扫描超过此时长，菜单打开时触发重新扫描。
/// 30 秒——会话结束后重新打开菜单即可看到新会话。
const RESCAN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

/// 「捞不到标题」的延迟重捞间隔：会话刚落盘时可能还没有真实用户消息
/// （首条是斜杠命令/系统注入消息，尾部也还没有新对话），先以 fallback
/// 标题入缓存，之后每隔这段时间重读一次文件尾部，直到捞到为止。
const TITLE_RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);
/// 每个会话最多重捞次数（约 30s × 10 = 5 分钟内的新会话都会持续跟进）。
const TITLE_RETRY_MAX: usize = 10;

/// `claude -p` 标题总结的超时。超时杀进程 fail-open（保留原文截断标题），
/// 防止 LLM 卡死时调用线程被永久阻塞、进程堆积。
const CLAUDE_SUMMARY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// 全进程并发的 `claude -p` 标题总结上限。watcher 每次会话写入都会 spawn
/// 总结线程，没有闸的话高频写入 + LLM 卡顿时会进程堆积拖垮系统。
const MAX_CONCURRENT_CLAUDE_SUMMARIES: usize = 2;

/// 每轮标题总结的硬上限。扫描/重扫/watcher 触发的待总结会话超过这个数时
/// 直接跳过（fail-open，保留原文截断标题）。这是根治「运行一段时间后逐渐
/// 卡死」的关键：否则 4425 个历史会话里大量 head/tail 捞不到真实用户消息
/// 的陈旧会话会在每次 30s 重扫时被反复标记待总结，队列无限膨胀，后台
/// 持续 spawn claude -p 把 CPU/spawn 速率吃满直至冻结。
const MAX_SUMMARY_PER_ROUND: usize = 20;

/// 陈旧会话阈值：会话最后修改时间超过此值时视为「已结束的历史会话」，
/// 不再参与标题 AI 总结（直接用 fallback 标题）。避免每轮重扫把成千上万个
/// 旧会话反复灌入待总结池，是渐进卡死的另一泄漏源。
const STALE_SESSION_AGE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// watcher 事件防抖窗口：同一 JSONL 文件在此时长内的重复写入事件合并为一次，
/// 避免活跃会话高频写盘触发的 FSEvents 事件风暴（每事件都 parse_file + 可能
/// spawn 线程）把系统拖垮。
const WATCHER_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(200);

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
        let mut guard = match self.by_dir.try_lock() {
            Ok(g) => g,
            // 锁被后台线程（watcher/扫描/总结写回）短暂持有时直接返回空：
            // 本方法在渲染路径调用，阻塞等锁会卡 UI——下一帧会重试。
            Err(std::sync::TryLockError::WouldBlock) => return Vec::new(),
            // 锁毒化（后台线程 panic），取回内部数据
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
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
        let mut guard = match self.by_dir.try_lock() {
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
    /// O(1) 查二级索引，不线性扫全部会话。
    pub fn session_title_by_id(&self, session_id: &str) -> Option<String> {
        let guard = match self.title_by_session_id.try_lock() {
            Ok(g) => g,
            // 渲染路径调用：锁被后台线程持有时跳过本帧，避免阻塞 UI。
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

    /// 重建 Session_id → 标题 二级索引（by_dir 变更后调用）。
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
    pub fn request_title_summary(&self, session_id: &str) {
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
        std::thread::spawn(move || {
            summarize_pending_titles(&cache, pending);
        });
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
        let title_index = self.title_by_session_id.clone();
        let last_complete = self.last_scan_complete.clone();
        let scanning = self.scanning.clone();
        std::thread::spawn(move || {
            log::info!("[external_agent] 后台扫描线程启动");
            let scanner = ExternalAgentScanner::new();
            let result = scanner.scan_all();
            let total = result.values().map(|v| v.len()).sum::<usize>();
            log::info!(
                "[external_agent] 扫描完成，目录数={} 总会话数={}",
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
                    log::info!(
                        "[external_agent] 写回缓存，key 数={}，含 code-projects={}，前5个 key={:?}",
                        result.len(),
                        result
                            .keys()
                            .any(|k| k.to_string_lossy().contains("code-projects")),
                        result.keys().take(5).collect::<Vec<_>>()
                    );
                    *g = result;
                }
                Err(e) => *e.into_inner() = result,
            }
            // 重建二级索引（在 by_dir 锁释放后执行）
            {
                let by_dir = match cache.lock() {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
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
                match title_index.lock() {
                    Ok(mut g) => *g = index,
                    Err(e) => *e.into_inner() = index,
                }
            }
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
            // 每轮硬上限：超出部分直接跳过（fail-open），防止待总结队列无限膨胀。
            if pending.len() > MAX_SUMMARY_PER_ROUND {
                log::warn!(
                    "[external_agent] 待总结会话 {} 个超过每轮上限 {}，超额部分跳过（保留 fallback 标题）",
                    pending.len(),
                    MAX_SUMMARY_PER_ROUND
                );
                summarize_pending_titles(&cache, pending.into_iter().take(MAX_SUMMARY_PER_ROUND).collect());
            } else if !pending.is_empty() {
                log::info!("[external_agent] {} 个会话标题待 AI 总结", pending.len());
                summarize_pending_titles(&cache, pending);
            }
            // 标题仍是 fallback 的会话（刚落盘、还没有真实用户消息），
            // 起一个延迟重捞线程：每 TITLE_RETRY_INTERVAL 重读文件尾部，
            // 捞到用户消息后更新标题并交给 AI 总结。
            spawn_title_retry_thread(cache.clone());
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
            start_file_watcher(cache, title_index);
        });
    }
}

/// 启动文件监听线程，监听所有 agent 的 projects 目录。
/// 收到 JSONL 变化事件后只解析那一个文件，增量更新缓存。
/// 用 std::sync::OnceLock 保证只启动一次。
fn start_file_watcher(
    cache: Arc<Mutex<HashMap<PathBuf, Vec<ExternalAgentSession>>>>,
    title_index: Arc<Mutex<HashMap<String, String>>>,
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
            // 事件防抖：同一文件在 WATCHER_DEBOUNCE 窗口内的重复写入事件合并为
            // 一次，避免活跃会话高频写 JSONL 触发的 FSEvents 风暴（每事件都
            // parse_file + 可能 spawn 线程）把系统拖垮。
            let mut last_event: std::collections::HashMap<std::path::PathBuf, std::time::Instant> =
                std::collections::HashMap::new();
            for file_path in rx {
                let now = std::time::Instant::now();
                if let Some(last) = last_event.get(&file_path) {
                    if now.saturating_duration_since(*last) < WATCHER_DEBOUNCE {
                        continue; // 窗口内重复事件，跳过
                    }
                }
                last_event.insert(file_path.clone(), now);
                // 清理过期条目，防止 map 无限增长
                if last_event.len() > 4096 {
                    last_event.retain(|_, t| now.saturating_duration_since(*t) < WATCHER_DEBOUNCE);
                }
                // 增量解析单个文件
                let Some(session) = scanner.parse_file(&file_path) else {
                    continue;
                };
                // 容错更新缓存 - 使用 try_lock 避免阻塞 watcher 线程
                // 如果拿不到锁，跳过本次更新（下一帧重试）
                let mut guard = match cache.try_lock() {
                    Ok(g) => g,
                    Err(std::sync::TryLockError::WouldBlock) => {
                        log::debug!("[external_agent] cache lock busy, skipping update for {file_path:?}");
                        continue;
                    }
                    Err(std::sync::TryLockError::Poisoned(e)) => {
                        log::warn!("[external_agent] cache lock poisoned, recovering");
                        e.into_inner()
                    }
                };
                // 防泄漏：文件监听对活跃会话每次写入都会重新解析。若
                // 缓存里该会话已总结过标题（title_needs_summary=false 且
                // retry=0 且已有非 fallback 标题），保留已总结状态，
                // 否则活跃会话每写一行 JSONL 就触发一次 claude -p 总结，
                // 进程堆积会拖垮系统（表现为运行一段时间后卡死）。
                let existing_state = guard.values().flatten().find_map(|s| {
                    if s.session_id == session.session_id && s.agent_type == session.agent_type {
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
                // 更新二级索引（单条增量更新）- 在释放 by_dir 锁后执行
                if !session.title.trim().is_empty() {
                    match title_index.try_lock() {
                        Ok(mut idx) => {
                            idx.insert(session.session_id.clone(), session.title.clone());
                        }
                        Err(std::sync::TryLockError::WouldBlock) => {
                            // 索引锁忙，跳过本次更新（下次写入时会重试）
                        }
                        Err(std::sync::TryLockError::Poisoned(e)) => {
                            let mut idx = e.into_inner();
                            idx.insert(session.session_id.clone(), session.title.clone());
                        }
                    }
                }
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
                    std::thread::spawn(move || {
                        summarize_pending_titles(&cache_clone, pending);
                    });
                }
                // 标题仍是 fallback 的会话：文件刚有新写入（用户发起了新
                // 对话），立即重读尾部捞标题——这是「等一会再捞」的最快
                // 路径，不用等重捞线程的下一个周期。
                // AI 总结放子线程跑：claude -p 可能要几秒到几十秒，同步
                // 跑会阻塞 watcher 线程，导致后续 JSONL 事件堆积。
                if session.title_retry_count > 0 {
                    if let Some(text) = latest_user_message_in_tail(&session.jsonl_path) {
                        let title = truncate_title(&text, 60);
                        let session_id = session.session_id.clone();
                        let agent_type = session.agent_type.clone();
                        let cache_clone = cache.clone();
                        // 先标记 retry=0 防止后续写入重复触发 - 使用 try_lock
                        let lock_acquired = match cache.try_lock() {
                            Ok(mut guard) => {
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
                                true
                            }
                            Err(std::sync::TryLockError::WouldBlock) => {
                                log::debug!("[external_agent] cache lock busy during title update, will retry");
                                false
                            }
                            Err(std::sync::TryLockError::Poisoned(e)) => {
                                log::warn!("[external_agent] cache lock poisoned during title update");
                                let mut guard = e.into_inner();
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
                                true
                            }
                        };

                        // 只有在成功获取锁时才启动总结线程
                        if lock_acquired {
                            std::thread::spawn(move || {
                                let summarized = summarize_title_via_claude(
                                    &text.chars().take(200).collect::<String>(),
                                )
                                .unwrap_or_else(|e| {
                                    log::debug!("[external_agent] watcher 标题 AI 总结失败: {e:#}");
                                    title.clone()
                                });
                                let final_title = if summarized.is_empty() {
                                    title
                                } else {
                                    summarized
                                };
                                // 使用 try_lock + 重试机制
                                let mut attempts = 0;
                                let max_attempts = 10;
                                loop {
                                    match cache_clone.try_lock() {
                                        Ok(mut guard) => {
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
                                            break;
                                        }
                                        Err(std::sync::TryLockError::WouldBlock) => {
                                            attempts += 1;
                                            if attempts >= max_attempts {
                                                log::warn!(
                                                    "[external_agent] failed to to update title after {max_attempts} attempts"
                                                );
                                                break;
                                            }
                                            std::thread::sleep(std::time::Duration::from_millis(10));
                                        }
                                        Err(std::sync::TryLockError::Poisoned(e)) => {
                                            log::warn!("[external_agent] cache lock poisoned in summary thread");
                                            let mut guard = e.into_inner();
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
                                            break;
                                        }
                                    }
                                }
                                log::info!(
                                    "[external_agent] watcher 标题重捞成功: {session_id} → {final_title}"
                                );
                            });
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
        let per_source: Vec<HashMap<PathBuf, Vec<ExternalAgentSession>>> = std::thread::scope(
            |scope| {
                self.sources
                    .iter()
                    .map(|source| {
                        scope.spawn(move || {
                            let mut by_dir: HashMap<PathBuf, Vec<ExternalAgentSession>> =
                                HashMap::new();
                            for session in self.scan_source(source) {
                                log::info!(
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
            },
        );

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

                // 陈旧历史会话：最后修改超过 STALE_SESSION_AGE（默认 7 天）的会话
                // 视为已结束，直接用 fallback 标题，**不参与标题 AI 总结**。否则每次
                // 30s 全量重扫都会把成千上万个旧会话重新灌入待总结池，队列无限
                // 膨胀导致后台持续 spawn claude -p，运行一段时间后被拖死。
                let is_stale = SystemTime::now()
                    .duration_since(last_modified)
                    .map(|d| d > STALE_SESSION_AGE)
                    .unwrap_or(true);

                let (title, directories) = parse_jsonl_session_head(&jsonl_path, &decoded_dir);
                // head 里找不到用户消息（首条是斜杠命令/系统注入消息等）时，
                // 读文件尾部找最新一条用户消息做标题，避免退化成 session_id。
                // 尾部也捞不到（会话刚落盘、还没真实对话）→ 标记待重捞。
                // 陈旧会话直接 fallback，不标 needs_summary / 不进重捞队列。
                let (title, title_needs_summary, title_retry_count) = if is_stale {
                    (title, false, 0)
                } else if title_is_fallback(&title, &session_id) {
                    match latest_user_message_in_tail(&jsonl_path) {
                        Some(text) => (truncate_title(&text, 60), true, 0),
                        None => (title, false, 1),
                    }
                } else {
                    (title, false, 0)
                };

                sessions.push(ExternalAgentSession {
                    session_id,
                    agent_type: source.name.to_string(),
                    title,
                    title_needs_summary,
                    title_retry_count,
                    jsonl_path: jsonl_path.clone(),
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
        let (title, title_needs_summary, title_retry_count) =
            if title_is_fallback(&title, &session_id) {
                match latest_user_message_in_tail(file_path) {
                    Some(text) => (truncate_title(&text, 60), true, 0),
                    None => (title, false, 1),
                }
            } else {
                (title, false, 0)
            };

        Some(ExternalAgentSession {
            session_id,
            agent_type,
            title,
            title_needs_summary,
            title_retry_count,
            jsonl_path: file_path.to_path_buf(),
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
/// 防御性每轮上限：超出 MAX_SUMMARY_PER_ROUND 的部分直接跳过（调用方通常
/// 已截断，这里兜底防止任何路径灌入过量总结请求）。
fn summarize_pending_titles(
    cache: &Arc<Mutex<HashMap<PathBuf, Vec<ExternalAgentSession>>>>,
    sessions: Vec<(String, String, String)>, // (session_id, agent_type, source_text)
) {
    // 兜底截断：无论哪个调用方，单轮总结不超过每轮上限，避免队列膨胀拖垮系统。
    let sessions: Vec<_> = sessions
        .into_iter()
        .take(MAX_SUMMARY_PER_ROUND)
        .collect();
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
    }
}

/// 标题重捞线程：对「标题仍是 fallback」的会话，每隔 TITLE_RETRY_INTERVAL
/// 重读一次 JSONL 尾部找最新用户消息。捞到后更新标题并触发 AI 总结；
/// 超过 TITLE_RETRY_MAX 次仍捞不到则放弃（fail-open，保留 fallback 标题）。
/// 用 OnceLock 保证全进程只有一个重捞线程在跑。
fn spawn_title_retry_thread(cache: Arc<Mutex<HashMap<PathBuf, Vec<ExternalAgentSession>>>>) {
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if STARTED.set(()).is_err() {
        return; // 已经在跑
    }

    std::thread::Builder::new()
        .name("external-agent-title-retry".into())
        .spawn(move || loop {
            std::thread::sleep(TITLE_RETRY_INTERVAL);
            // 收集本轮需要重捞的会话（id + agent + 路径 + 已重试次数）
            let mut to_retry: Vec<(String, String, PathBuf, usize)> = Vec::new();
            {
                let guard = match cache.lock() {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
                let mut seen = std::collections::HashSet::new();
                for session in guard.values().flatten() {
                    if session.title_retry_count == 0
                        || session.title_retry_count >= TITLE_RETRY_MAX
                    {
                        continue;
                    }
                    if !seen.insert((session.session_id.clone(), session.agent_type.clone())) {
                        continue;
                    }
                    to_retry.push((
                        session.session_id.clone(),
                        session.agent_type.clone(),
                        session.jsonl_path.clone(),
                        session.title_retry_count,
                    ));
                }
            }
            if to_retry.is_empty() {
                continue;
            }
            let scanner = ExternalAgentScanner::new();
            for (session_id, agent_type, path, retry_count) in to_retry {
                let Some(text) = latest_user_message_in_tail(&path) else {
                    // 还是捞不到：计数 +1，下一轮再试（直到上限）
                    let mut guard = match cache.lock() {
                        Ok(g) => g,
                        Err(e) => e.into_inner(),
                    };
                    for dir_sessions in guard.values_mut() {
                        for session in dir_sessions.iter_mut() {
                            if session.session_id == session_id && session.agent_type == agent_type
                            {
                                session.title_retry_count = retry_count + 1;
                            }
                        }
                    }
                    continue;
                };
                // 捞到了：先写原文截断标题（立刻可用），再 AI 总结升级。
                // 标记 retry=0 防止 watcher/重捞重复触发；总结完成后再覆盖。
                let title = truncate_title(&text, 60);
                {
                    let mut guard = match cache.lock() {
                        Ok(g) => g,
                        Err(e) => e.into_inner(),
                    };
                    for dir_sessions in guard.values_mut() {
                        for session in dir_sessions.iter_mut() {
                            if session.session_id == session_id && session.agent_type == agent_type
                            {
                                session.title = title.clone();
                                session.title_retry_count = 0;
                            }
                        }
                    }
                }
                log::info!("[external_agent] 标题重捞成功: {session_id} → {title}");
                let summarized =
                    summarize_title_via_claude(&text.chars().take(200).collect::<String>())
                        .unwrap_or_else(|e| {
                            log::debug!("[external_agent] 标题重捞后 AI 总结失败: {e:#}");
                            title.clone()
                        });
                if !summarized.is_empty() && summarized != title {
                    let mut guard = match cache.lock() {
                        Ok(g) => g,
                        Err(e) => e.into_inner(),
                    };
                    for dir_sessions in guard.values_mut() {
                        for session in dir_sessions.iter_mut() {
                            if session.session_id == session_id && session.agent_type == agent_type
                            {
                                session.title = summarized.clone();
                                session.title_needs_summary = false;
                            }
                        }
                    }
                }
                let _ = scanner; // scanner 保留备用（未来增量 parse_file 重捞可用）
            }
        })
        .ok();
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
                    anyhow::bail!(
                        "claude -p timed out after {:?}",
                        CLAUDE_SUMMARY_TIMEOUT
                    );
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
        assert_eq!(
            truncate_title("这是一个很长很长的中文标题需要被截断处理", 10),
            "这是一个很长很长的中..."
        );
    }
}
