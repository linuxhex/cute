/// 扫描外部 agent（claude、qoder 等）的会话历史，提取会话信息供 UI 展示。
///
/// 性能关键设计：
/// - 首次扫描在**子线程**执行，避免在主线程（UI 线程）阻塞
/// - 结果缓存在内存，UI 菜单只查缓存（O(1)）
/// - **文件监听增量更新**：用 notify 监听 ~/.claude/projects 与 ~/.qoder/projects，
///   有新 JSONL 写入就只解析那一个文件更新缓存（秒级、只读 8KB head），不重扫全部
/// - 标题只读取文件**前 8KB**（第一条 user 消息通常在文件开头），绝不读完整 26MB 文件
/// - 目录名已编码路径（`-Users-caomunian-Study-panel` → `/Users/caomunian/Study/panel`），
///   cwd 仅作补充，不强依赖全文解析
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::SystemTime;

use anyhow::{Context, Result};

use notify_debouncer_full::notify::{self, RecursiveMode, Watcher};
use serde::Deserialize;

use crate::ai::agent_title_summarizer::{is_summary_generated_text, summarize_blocking};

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
    /// 当前标题是不是 AI 总结出来的短标题。
    ///
    /// 缺了它就分不清「已总结」与「原文截断且从未总结」——两者都是
    /// `title_needs_summary == false`。实测因此断了两条链：
    /// ① 正常会话（首条用户消息就在 head 里）永远不会进总结队列，页签
    ///    只能一直显示 60 字原文；② watcher 每次重解析都用原文把已总结
    ///    的短标题冲掉，总结成果留不住。
    pub title_is_summary: bool,
    /// 是否已经为该会话尝试过一次 AI 总结（含失败）。总结只做一次，
    /// 失败不随后续写盘反复重试——活跃会话每轮对话都会写 JSONL。
    pub title_summary_attempted: bool,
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
const KNOWN_AGENT_NAMES: &[&str] = &[
    "claude", "qoder", "gemini", "codex", "amp", "opencode", "openbot",
];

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
    /// **页签只认这份索引**，所以任何改了 `by_dir` 里 title 的地方都必须
    /// 经 [`ExternalAgentCache::set_title_index_entry`] 同步过来（全量扫描
    /// 结束时整表重建，watcher 增量与总结回写单条更新）。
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

/// 送 AI 总结的原文长度下限（字符）。短 prompt 本身已是好标题，总结反而
/// 可能劣化（把「修 login bug」总结成「登录问题」），还白花一次进程开销。
const MIN_SUMMARY_SOURCE_CHARS: usize = 8;

/// watcher 事件防抖窗口：同一 JSONL 文件在此时长内的重复写入事件合并为一次，
/// 避免活跃会话高频写盘触发的 FSEvents 事件风暴（每事件都 parse_file + 可能
/// spawn 线程）把系统拖垮。
const WATCHER_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(200);

impl ExternalAgentCache {
    pub fn new() -> Self {
        // 一次性加载本机 override；后续每帧查标题不再触碰磁盘。
        let _ = manual_title_store();
        Self {
            by_dir: Arc::new(Mutex::new(HashMap::new())),
            title_by_session_id: Arc::new(Mutex::new(HashMap::new())),
            last_scan_complete: Arc::new(Mutex::new(None)),
            scanning: Arc::new(Mutex::new(false)),
        }
    }

    /// 按精确 session ID 设置手动标题；不猜目录，也不修改外部 CLI transcript。
    ///
    /// 手动标题可反复修改，优先于所有自动标题，成功返回前已原子持久化。
    /// 不要求扫描已经命中：已知的 CLI session ID 可以在首次落盘前改名。
    /// ID 不做 trim/模糊匹配；标题 trim 后不能为空（空串不是清除 override）。
    /// 与现有标题索引一样，ID 的命名空间跨 agent，不支持按目录/agent 猜测。
    /// 本方法包含磁盘 I/O，应由入口在后台线程调用，不能在 paint 中调用。
    pub fn rename_session(&self, session_id: &str, title: &str) -> Result<()> {
        anyhow::ensure!(
            !session_id.trim().is_empty(),
            "External session ID is empty"
        );
        let title = title.trim();
        anyhow::ensure!(!title.is_empty(), "External session title is empty");

        // 串行化整个读-改-落盘-发布事务，防止连续/并发改名丢失更新。
        // 磁盘 I/O 不持有读侧 RwLock、by_dir 或 title index 锁。
        static WRITE_LOCK: Mutex<()> = Mutex::new(());
        let _writer = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = manual_title_store().map_err(|e| anyhow::anyhow!(e))?;
        let mut overrides = store.read().unwrap_or_else(|e| e.into_inner()).clone();
        overrides.insert(session_id.to_string(), title.to_string());
        persist_manual_titles(&overrides)?;
        let previous = {
            let mut titles = store.write().unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut *titles, overrides)
        };
        drop(previous);

        // 所有目录中的同 ID 副本都同步；读侧还会覆盖，以抵御正在完成的重扫。
        {
            let mut cache = self.by_dir.lock().unwrap_or_else(|e| e.into_inner());
            for session in cache.values_mut().flatten() {
                if session.session_id == session_id {
                    apply_manual_title(session);
                }
            }
        }
        Self::set_title_index_entry(&self.title_by_session_id, session_id, title);
        STICKY_TITLE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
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
        let mut result = guard.get(dir).cloned().unwrap_or_default();
        log::info!(
            "[external_agent] 查询 {:?} → 命中 {} 条 (缓存 key 数={}, 该 key 精确匹配={})",
            dir,
            result.len(),
            guard.len(),
            guard.contains_key(dir)
        );
        drop(guard);
        for session in &mut result {
            apply_manual_title(session);
        }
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
        let sessions = guard.get(dir).cloned().unwrap_or_default();
        drop(guard);
        sessions
            .into_iter()
            .map(|mut session| {
                apply_manual_title(&mut session);
                session
            })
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
    ///
    /// 先读 [`STICKY_SESSION_TITLE`]（已定名的稳定真源），再读二级索引：
    /// 索引每 30s 全量重扫时整表重建、且渲染路径 try_lock 会失败，直接以它
    /// 为准会让页签在「已经定过名」之后又退回每轮原始 prompt，看起来就是
    /// 「会话名提炼出来还在变」。
    pub fn session_title_by_id(&self, session_id: &str) -> Option<String> {
        self.session_title_state_by_id(session_id)
            .map(|(title, _)| title)
    }

    /// 同 [`Self::session_title_by_id`]，额外给出这条标题是否已经最终定名
    /// （true=AI 提炼名或手动 override，false=尚未提炼的过渡名）。分级由写入侧
    /// [`record_sticky_session_title`] / [`apply_summarized_title`] 执行：过渡名只
    /// 允许被提炼名升级一次，之后不再改动；读侧拿到名字即可直接用作页签标题，
    /// 不必再降级到每轮原始 prompt 或目录名。
    pub fn session_title_state_by_id(&self, session_id: &str) -> Option<(String, bool)> {
        if let Some(state) = sticky_session_state_for(session_id) {
            return Some(state);
        }
        match self.title_by_session_id.try_lock() {
            Ok(guard) => guard
                .get(session_id)
                .cloned()
                .filter(|t| !t.trim().is_empty())
                // 只有真源里登记过的才算提炼名；索引单独命中说明还没定名。
                .map(|title| (title, false)),
            // 渲染路径调用：锁被后台线程持有时跳过本帧，避免阻塞 UI。
            Err(std::sync::TryLockError::WouldBlock) => None,
            Err(std::sync::TryLockError::Poisoned(e)) => e
                .into_inner()
                .get(session_id)
                .cloned()
                .filter(|t: &String| !t.trim().is_empty())
                .map(|title| (title, false)),
        }
    }

    /// 增量更新索引单条（watcher 增量写回、总结回写后调用，避免整表重建）。
    /// 索引与 `by_dir` 的同步点全部收敛到这里，别再开第二份写法。
    fn set_title_index_entry(
        title_index: &Arc<Mutex<HashMap<String, String>>>,
        session_id: &str,
        title: &str,
    ) {
        let mut guard = match title_index.try_lock() {
            Ok(g) => g,
            // 索引锁只在渲染路径被瞬时读取，忙了就等下次写回，绝不在这里阻塞
            Err(std::sync::TryLockError::WouldBlock) => return,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        };
        if let Some(manual) = manual_session_title_for(session_id) {
            guard.insert(session_id.to_string(), manual);
        } else if title.trim().is_empty() {
            guard.remove(session_id);
        } else {
            guard.insert(session_id.to_string(), title.to_string());
        }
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

/// 会话名的稳定真源：session_id → (已确定的会话名, 这条名字是不是 AI 提炼名)。
///
/// 为什么不能只靠 `title_by_session_id` 那份索引：
/// - 索引每 30s 全量重扫时整表重建，内容跟着磁盘重新解析的结果走；
/// - [`ExternalAgentCache::session_title_by_id`] 在渲染路径 try_lock，锁忙直接
///   返回 None。
/// 两条都会让页签在「会话名已经定过」之后又退回下一级兜底（每轮原始 prompt、
/// 目录名），表现就是「名字抽象提炼出来还会再变」。这里只增不替：真实标题写进
/// 来就锁住，AI 提炼名到位时升级替换一次，之后不再改动。
///
/// 做成进程级单例（与 [`global_cache`] 同一模式）：watcher 增量、30s 全量重扫、
/// AI 总结回写三条写路径都只持有 `by_dir` / `title_index` 两个 Arc 克隆，收敛到
/// 一处就不用改一圈函数签名。条目量级与索引相同（每个已定名的会话一条）。
static STICKY_SESSION_TITLE: std::sync::OnceLock<Mutex<HashMap<String, (String, bool)>>> =
    std::sync::OnceLock::new();

/// 会话名真源的变更代数：每次真源里某个会话名被写入/升级就 +1。
/// 真源由后台扫描/总结线程写入，不产生任何 UI 事件——页签只有碰巧重绘时才会换名，
/// 看起来就是「会话名已经出来了，页签半天不改」。UI 侧（岛控制器的低频轮询）比对
/// 这个代数，变了就全量重绘，让页签与岛及时换成对应的会话名。
static STICKY_TITLE_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 当前会话名真源代数，见 [`STICKY_TITLE_GENERATION`]。
pub fn sticky_title_generation() -> u64 {
    STICKY_TITLE_GENERATION.load(std::sync::atomic::Ordering::Relaxed)
}

/// 本机手动标题真源，与自动 sticky 标题分开，自动路径永远不能写入。
/// 读锁只保护内存查表；加载/原子落盘不持有此锁。
static MANUAL_SESSION_TITLES: std::sync::OnceLock<
    std::result::Result<RwLock<HashMap<String, String>>, String>,
> = std::sync::OnceLock::new();

fn manual_titles_path() -> Result<PathBuf> {
    let dir = panel_core::paths::secure_state_dir()
        .unwrap_or_else(panel_core::paths::state_dir);
    anyhow::ensure!(!dir.as_os_str().is_empty(), "Panel state directory is unavailable");
    Ok(dir.join("external_cli_session_title_overrides.json"))
}

fn manual_title_store(
) -> std::result::Result<&'static RwLock<HashMap<String, String>>, &'static str> {
    MANUAL_SESSION_TITLES
        .get_or_init(|| {
            let load = || -> Result<HashMap<String, String>> {
                let path = manual_titles_path()?;
                let bytes = match fs::read(&path) {
                    Ok(bytes) => bytes,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
                    Err(e) => {
                        return Err(e).with_context(|| format!("Failed to read {}", path.display()))
                    }
                };
                let mut titles: HashMap<String, String> = serde_json::from_slice(&bytes)
                    .with_context(|| format!("Failed to parse {}", path.display()))?;
                titles.retain(|id, title| !id.trim().is_empty() && !title.trim().is_empty());
                Ok(titles)
            };
            match load() {
                Ok(titles) => Ok(RwLock::new(titles)),
                Err(e) => {
                    // 不把损坏/不可读文件当空表：否则下次改名会丢掉所有旧 override。
                    let error = format!("{e:#}");
                    log::warn!("[external_agent] Failed to load manual titles: {error}");
                    Err(error)
                }
            }
        })
        .as_ref()
        .map_err(|e| e.as_str())
}

fn manual_session_title_for(session_id: &str) -> Option<String> {
    let store = manual_title_store().ok()?;
    // 改名发布只做整表指针替换；短读锁不涉及 I/O，不因 try_lock 忙而降级为自动名。
    let titles = store.read().unwrap_or_else(|e| e.into_inner());
    titles.get(session_id).cloned()
}

fn apply_manual_title(session: &mut ExternalAgentSession) {
    if let Some(title) = manual_session_title_for(&session.session_id) {
        session.title = title;
        session.title_needs_summary = false;
        session.title_summary_attempted = true;
        session.title_retry_count = 0;
        // 兼容既有最终名标记；这里不是声称来源为 AI，而是禁止再次自动升级。
        session.title_is_summary = true;
    }
}

fn persist_manual_titles(titles: &HashMap<String, String>) -> Result<()> {
    let path = manual_titles_path()?;
    let parent = path
        .parent()
        .context("External title store has no parent directory")?;
    fs::create_dir_all(parent).with_context(|| format!("Failed to create {}", parent.display()))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .context("Failed to create external title store temporary file")?;
    serde_json::to_writer_pretty(&mut temp, titles)
        .context("Failed to serialize external session titles")?;
    temp.flush()
        .context("Failed to flush external session titles")?;
    temp.as_file()
        .sync_all()
        .context("Failed to sync external session titles")?;
    temp.persist(&path)
        .map_err(|e| e.error)
        .with_context(|| format!("Failed to persist {}", path.display()))?;
    Ok(())
}

fn sticky_session_store() -> &'static Mutex<HashMap<String, (String, bool)>> {
    STICKY_SESSION_TITLE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 记录「已经定下来的会话名」。空标题与 session_id 兜底名都不记录——那还不算
/// 定过名，等捞到真实标题再锁。已锁定为 AI 提炼名的不再被原文截断标题覆盖
/// （会话名一旦提炼出来就固定，这是本次缺陷的要求）；未锁定时允许更新，
/// 覆盖「原文截断 → AI 提炼名」这唯一一次升级。
fn record_sticky_session_title(session_id: &str, title: &str, is_summary: bool) {
    if manual_session_title_for(session_id).is_some() {
        return;
    }
    if session_id.trim().is_empty() || title.trim().is_empty() {
        return;
    }
    if title_is_fallback(title, session_id) {
        return;
    }
    let mut guard = match sticky_session_store().lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    if let Some((stuck, stuck_is_summary)) = guard.get(session_id) {
        if *stuck_is_summary {
            return;
        }
        if stuck == title && *stuck_is_summary == is_summary {
            return;
        }
    }
    guard.insert(session_id.to_string(), (title.to_string(), is_summary));
    STICKY_TITLE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// 读取已锁定的会话名及其形态（是否 AI 提炼名）。见 [`STICKY_SESSION_TITLE`]。
fn sticky_session_state_for(session_id: &str) -> Option<(String, bool)> {
    if let Some(title) = manual_session_title_for(session_id) {
        return Some((title, true));
    }
    let guard = match sticky_session_store().try_lock() {
        Ok(g) => g,
        // 渲染路径调用：忙就跳过本帧，下一帧重试，绝不阻塞 UI。
        Err(std::sync::TryLockError::WouldBlock) => return None,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
    };
    guard
        .get(session_id)
        .filter(|(title, _)| !title.trim().is_empty())
        .cloned()
}

impl ExternalAgentCache {
    /// 若从未扫描过，立即启动后台扫描；若距上次扫描完成超过 RESCAN_INTERVAL，
    /// 也重新扫描（增量刷新，让用户新开的会话能出现在 sidecar 里）。
    /// 已有扫描线程在跑时不重复 spawn。
    /// 驱动验收（gui_drive）用：把「上次扫描完成」时间戳清空，使下一次
    /// `ensure_scan_started()` 必定重新起一轮全量扫描；`scanning` 标志**不动**，
    /// 所以不会与正在跑的扫描线程并发写缓存。headless 驱动先种合成会话档、
    /// 再调本方法触发重扫，才能在同一个进程里看到索引命中。
    /// 返回是否真的清空了时间戳（原本就是 None 时返回 false）。
    #[doc(hidden)]
    pub fn invalidate_last_scan_for_probe(&self) -> bool {
        let mut last_complete = match self.last_scan_complete.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        let had = last_complete.take().is_some();
        drop(last_complete);
        self.ensure_scan_started();
        had
    }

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
            // 重新解析回原文截断，若直接整体覆盖缓存，一是已总结的短标题
            // 被长原文冲掉，二是每轮重扫都会再触发一次 claude -p 总结，
            // 进程堆积拖垮系统。写回前先收集旧缓存里已产出的标题状态
            // （是否总结过 / 是否已尝试过），合并保留。
            //
            // 保留判据与 watcher 增量合并统一为「缓存里已有真实（非 session_id
            // 兜底）标题即锁定」：此前这里额外要求 `!needs_summary && retry==0`，
            // 于是「尾部原文截断且还没总结」的会话不在保留之列，每次 30s 重扫
            // 都会拿重新解析出的尾部消息覆盖标题——页签名会随最后一句话反复变，
            // 正是用户报的「会话名定了还改」。needs_summary 改为原样继承，
            // 只决定「还允不允许再提炼一次」。
            let preserved: std::collections::HashMap<(String, String), (String, bool, bool, bool)> = {
                let guard = match cache.lock() {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
                guard
                    .values()
                    .flatten()
                    .filter(|s| !title_is_fallback(&s.title, &s.session_id))
                    .map(|s| {
                        (
                            (s.session_id.clone(), s.agent_type.clone()),
                            (
                                s.title.clone(),
                                s.title_is_summary,
                                s.title_summary_attempted,
                                s.title_needs_summary,
                            ),
                        )
                    })
                    .collect()
            };
            let mut result = result;
            for sessions in result.values_mut() {
                for session in sessions.iter_mut() {
                    if let Some((title, is_summary, attempted, needs_summary)) =
                        preserved.get(&(session.session_id.clone(), session.agent_type.clone()))
                    {
                        session.title = title.clone();
                        session.title_needs_summary = *needs_summary;
                        // 已有真实标题，不再需要「捞兜底名」的重试。
                        session.title_retry_count = 0;
                        session.title_is_summary = *is_summary;
                        session.title_summary_attempted = *attempted;
                    }
                    apply_manual_title(session);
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
                let mut by_dir = match cache.lock() {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
                let mut index: HashMap<String, String> = HashMap::new();
                for session in by_dir.values_mut().flatten() {
                    apply_manual_title(session);
                    if !session.title.trim().is_empty() {
                        index
                            .entry(session.session_id.clone())
                            .or_insert_with(|| session.title.clone());
                    }
                    // 索引是每轮重扫重建的易失表，稳定真源要另存一份：
                    // 已定名的会话写进 sticky，之后的降级/缺项都不会让页签改名。
                    record_sticky_session_title(
                        &session.session_id,
                        &session.title,
                        session.title_is_summary,
                    );
                }
                drop(by_dir);
                match title_index.lock() {
                    Ok(mut g) => *g = index,
                    Err(e) => *e.into_inner() = index,
                }
            }
            // 对「标题取自尾部最新用户消息」的会话做 AI 总结，把长对话
            // 原文截断压成 ≤12 字标题（fail-open，失败保留原文截断）。
            // 只挑还没尝试过总结的：needs_summary 现在会随重扫原样继承，
            // 少了这道闸，总结失败的会话每 30s 就会被重新投一次 claude -p。
            let pending: Vec<(String, String, String)> = match cache.lock() {
                Ok(g) => g
                    .values()
                    .flatten()
                    .filter(|s| s.title_needs_summary && !s.title_summary_attempted)
                    .map(|s| (s.session_id.clone(), s.agent_type.clone(), s.title.clone()))
                    .collect(),
                Err(e) => e
                    .into_inner()
                    .values()
                    .flatten()
                    .filter(|s| s.title_needs_summary && !s.title_summary_attempted)
                    .map(|s| (s.session_id.clone(), s.agent_type.clone(), s.title.clone()))
                    .collect(),
            };
            // 按 (session_id, agent_type) 去重（同一会话出现在多个目录）
            let mut seen = std::collections::HashSet::new();
            let pending: Vec<_> = pending
                .into_iter()
                .filter(|(id, agent, _)| seen.insert((id.clone(), agent.clone())))
                .collect();
            // 每轮硬上限在 summarize_pending_titles 内部统一截断（此处不再分支）。
            if !pending.is_empty() {
                log::info!("[external_agent] {} 个会话标题待 AI 总结", pending.len());
                summarize_pending_titles(&cache, &title_index, pending);
            }
            // 标题仍是 fallback 的会话（刚落盘、还没有真实用户消息），
            // 起一个延迟重捞线程：每 TITLE_RETRY_INTERVAL 重读文件尾部，
            // 捞到用户消息后更新标题并交给 AI 总结。
            spawn_title_retry_thread(cache.clone(), title_index.clone());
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
                        log::debug!(
                            "[external_agent] cache lock busy, skipping update for {file_path:?}"
                        );
                        continue;
                    }
                    Err(std::sync::TryLockError::Poisoned(e)) => {
                        log::warn!("[external_agent] cache lock poisoned, recovering");
                        e.into_inner()
                    }
                };
                // 缓存里该会话此前的标题状态：决定「保留总结名」还是「这次要不要总结」。
                let existing = guard.values().flatten().find_map(|s| {
                    (s.session_id == session.session_id && s.agent_type == session.agent_type).then(
                        || {
                            (
                                s.title.clone(),
                                s.title_is_summary,
                                s.title_summary_attempted,
                            )
                        },
                    )
                });
                let mut session = session;
                // 「已定名」的两个来源：稳定真源（跨重扫/恢复都在），以及缓存里
                // 该会话的上一次状态。任一给出真实（非 session_id 兜底）标题，本次
                // 重解析结果就只用于升级、不用于改名——历史会话被 `claude -r` 恢复、
                // 或缓存条目被重扫挪走时，都不能因为「本地没记录」而重新起一次名。
                let stuck = sticky_session_state_for(&session.session_id);
                let stuck_is_summary = stuck.as_ref().is_some_and(|(_, s)| *s);
                let prev_is_summary =
                    stuck_is_summary || existing.as_ref().is_some_and(|(_, summary, _)| *summary);
                // 只见过真源、没见过缓存状态时：提炼名必然尝试过，原文名则还没。
                let prev_attempted = existing
                    .as_ref()
                    .map(|(_, _, attempted)| *attempted)
                    .unwrap_or(stuck_is_summary);
                let established = stuck.map(|(title, _)| title).or_else(|| {
                    existing.as_ref().and_then(|(title, _, _)| {
                        (!title_is_fallback(title, &session.session_id)).then(|| title.clone())
                    })
                });
                if let Some(prev_title) = established {
                    session.title = prev_title;
                    session.title_is_summary = prev_is_summary;
                    // 名字已经定了，不再需要「兜底名重捞」。
                    session.title_retry_count = 0;
                    // 尾部原文截断且从未尝试过提炼时，保留一次升级机会。
                    session.title_needs_summary =
                        !prev_attempted && session.title_needs_summary && !prev_is_summary;
                    session.title_summary_attempted = prev_attempted;
                } else if let Some((_, _, prev_attempted)) = existing {
                    // 每个会话只尝试一次总结：失败也不随后续写盘反复重试，
                    // 否则活跃会话每写一行 JSONL 就 spawn 一个 claude -p，
                    // 进程堆积会拖垮系统（表现为运行一段时间后卡死）。
                    session.title_summary_attempted = prev_attempted;
                }
                // 总结触发点只放在 watcher：它只在「会话真在被写入」时收到事件，
                // 天然限定为活跃会话。全量扫描不触发，避免把历史会话（本机 7 天内
                // 就有 1506 个）灌进总结队列。
                session.title_needs_summary =
                    session.title_needs_summary || should_summarize_now(&session);
                if session.title_needs_summary {
                    // 先落「已尝试」，避免总结期间后续写盘再次触发
                    session.title_summary_attempted = true;
                }
                apply_manual_title(&mut session);
                for dir in &session.directories {
                    let sessions = guard.entry(dir.clone()).or_default();
                    // 删掉同 id+agent 的旧条目，再插入新条目
                    sessions.retain(|s| {
                        !(s.session_id == session.session_id && s.agent_type == session.agent_type)
                    });
                    sessions.push(session.clone());
                    sessions.sort_by(|a, b| b.last_modified.cmp(&a.last_modified));
                }
                drop(guard);
                // 更新二级索引（单条增量更新）- 在释放 by_dir 锁后执行
                ExternalAgentCache::set_title_index_entry(
                    &title_index,
                    &session.session_id,
                    &session.title,
                );
                // 同步稳定真源：这一步之后该会话的页签名就定了，之后即使
                // 索引缺项/锁忙/重扫重新解析，页签也读回这个名字。
                record_sticky_session_title(
                    &session.session_id,
                    &session.title,
                    session.title_is_summary,
                );
                // 标题仍是尾部原文截断时，AI 总结成短标题（fail-open）。
                // 放子线程跑：总结子进程最长 30s，同步跑会阻塞 watcher 事件循环，
                // 导致 JSONL 事件堆积。并发闸（agent_title_summarizer 内部）
                // 保证不会进程堆积。
                if session.title_needs_summary {
                    let cache_clone = cache.clone();
                    let index_clone = title_index.clone();
                    let pending = vec![(
                        session.session_id.clone(),
                        session.agent_type.clone(),
                        session.title.clone(),
                    )];
                    std::thread::spawn(move || {
                        summarize_pending_titles(&cache_clone, &index_clone, pending);
                    });
                }
                // 标题仍是 fallback 的会话：文件刚有新写入（用户发起了新
                // 对话），立即重读尾部捞标题——这是「等一会再捞」的最快
                // 路径，不用等重捞线程的下一个周期。两种情况不走这条路：
                // - 已总结过：尾部原文会把总结出的短标题冲掉；
                // - 真源里已有定过的名字：原文会把会话名换回长句子（本次缺陷）。
                if session.title_retry_count > 0
                    && !session.title_is_summary
                    && sticky_session_state_for(&session.session_id).is_none()
                {
                    if let Some(text) = latest_user_message_in_tail(&session.jsonl_path) {
                        let title = truncate_title(&text, 60);
                        let session_id = session.session_id.clone();
                        let agent_type = session.agent_type.clone();
                        let cache_clone = cache.clone();
                        let index_clone = title_index.clone();
                        // 先把尾部原文写进缓存（立刻有可读标题），再交总结线程升级。
                        {
                            let mut guard = match cache.lock() {
                                Ok(g) => g,
                                Err(e) => e.into_inner(),
                            };
                            for dir_sessions in guard.values_mut() {
                                for s in dir_sessions.iter_mut() {
                                    if s.session_id == session_id && s.agent_type == agent_type {
                                        s.title = title.clone();
                                        s.title_retry_count = 0;
                                        s.title_needs_summary = true;
                                        s.title_summary_attempted = true;
                                        apply_manual_title(s);
                                    }
                                }
                            }
                        }
                        ExternalAgentCache::set_title_index_entry(
                            &index_clone,
                            &session_id,
                            &title,
                        );
                        // 尾部原文只是过渡态：登记为未提炼的真名，等 AI 提炼名升级。
                        record_sticky_session_title(&session_id, &title, false);
                        log::info!("[external_agent] watcher 标题重捞成功: {session_id} → {title}");
                        // 总结放子线程：claude -p 可能要几秒到几十秒，同步跑会
                        // 阻塞 watcher 线程，导致后续 JSONL 事件堆积。
                        std::thread::spawn(move || {
                            summarize_pending_titles(
                                &cache_clone,
                                &index_clone,
                                vec![(
                                    session_id,
                                    agent_type,
                                    text.chars().take(200).collect::<String>(),
                                )],
                            );
                        });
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
            });

        let mut by_dir: HashMap<PathBuf, Vec<ExternalAgentSession>> = HashMap::new();
        for source_map in per_source {
            for (dir, sessions) in source_map {
                by_dir.entry(dir).or_default().extend(sessions);
            }
        }

        // 每个目录下按最后修改时间倒序，去重
        for sessions in by_dir.values_mut() {
            for session in sessions.iter_mut() {
                apply_manual_title(session);
            }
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
                    title_is_summary: false,
                    title_summary_attempted: false,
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

        let mut session = ExternalAgentSession {
            session_id,
            agent_type,
            title,
            title_needs_summary,
            // 是否总结过/是否已尝试过，由调用方（watcher）按缓存里的旧值判定
            title_is_summary: false,
            title_summary_attempted: false,
            title_retry_count,
            jsonl_path: file_path.to_path_buf(),
            directories,
            last_modified,
        };
        apply_manual_title(&mut session);
        Some(session)
    }
}

/// 解析目录名编码：-Users-caomunian-Study-panel → /Users/caomunian/Study/panel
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
    use std::io::{BufRead, BufReader};

    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return (fallback_title(path), vec![fallback_dir.to_path_buf()]),
    };

    // OMJF-00000：改为**找到首条用户消息即停**的流式读取，并把上限从固定 8KB 提到 64KB。
    //
    // 真实理由（实测，别误读成标题缺陷的修复）：
    // - 成本：原先每次扫一个会话档都无脑读满 8KB；早停后读到首条用户消息即退出。
    //   单项目目录下有数千个档、且每 30s 全量重扫，读盘量必须按早停算。
    //   注意不能反过来简单放大固定窗口——那会把每轮重扫读盘量抬到数百 MB，
    //   正是当年总结队列拖死后台的同型坑。
    // - 上限：留出余量，防未来 CLI 在首条用户消息前塞更多元记录
    //   （`mode`/`permission-mode`/`api-request-route`/`file-history-snapshot`）。
    //
    // 已排除的假设（留档免得重复误判）：曾怀疑「8KB 窗口太小导致新会话漏掉首条
    // 用户消息 → 落 fallback → 页签显示目录名」。对近 2 天 133 个真实会话档实测：
    // 首条用户消息落在 8KB 之外的有 **0 个**，该假设不成立。页签显示目录名的真因是
    // CLI 插件未安装（`~/.claude/settings.json` 的 hooks 为空）导致 pane 拿不到
    // session_id，`preferred_tab_title` 因此根本不会去查这张已有好标题的索引。
    const HEAD_SCAN_LIMIT: u64 = 64 * 1024;

    let mut reader = BufReader::new(file);
    let mut title: Option<String> = None;
    let mut cwd_set: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut scanned_bytes: u64 = 0;

    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break, // EOF
            Ok(n) => scanned_bytes += n as u64,
            Err(_) => break,
        }
        if scanned_bytes > HEAD_SCAN_LIMIT {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }

        let parsed: JsonlLine = match serde_json::from_str(line.trim()) {
            Ok(p) => p,
            // 超长行被截断在字节中点时 JSON 解析会失败，这里不把它当数据丢掉，
            // 只是本轮读不到；继续读下一整行即可。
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
        if title.is_none() && parsed.line_type.as_deref() == Some("user") {
            if let Some(ref msg) = parsed.message {
                if let Some(ref content) = msg.content {
                    let text = extract_text(content);
                    if !text.is_empty() {
                        title = Some(truncate_title(&text, 60));
                        // 首条用户消息一般就带 cwd；取到即可早停。
                        break;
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

/// 总结结果的**单点回写**：同时更新 `by_dir` 与页签真正读取的
/// `title_by_session_id` 索引。
///
/// 为什么必须一处写、两处落：页签走 [`ExternalAgentCache::session_title_by_id`]
/// （O(1) 查索引），而索引此前只在全量扫描结束时整表重建。三处总结回写
/// 只写 `by_dir`，实测结果是 AI 总结出的短标题要等下一次全量扫描才可能
/// 出现在页签上——冷启动后全量扫描只跑一次，等于永远看不到。
///
/// 加锁顺序固定为 `cache` → `index`，且拿索引锁前先释放缓存锁（与
/// watcher、扫描线程现有顺序一致，避免反向持锁）。
fn apply_summarized_title(
    cache: &Arc<Mutex<HashMap<PathBuf, Vec<ExternalAgentSession>>>>,
    title_index: &Arc<Mutex<HashMap<String, String>>>,
    session_id: &str,
    agent_type: &str,
    title: &str,
) {
    // 会话名已经提炼定过就不再改（第二次总结、或并发到达的总结结果都可能把
    // 已显示的名字换掉，用户看到的就是「提炼后还在变」）。
    if sticky_session_state_for(session_id).is_some_and(|(_, is_summary)| is_summary) {
        return;
    }
    {
        let mut guard = match cache.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        // 真正写回时再次判定，且在 sticky 锁内完成“只升级一次”。
        // 前面的 try_lock 检查只是快路径，不能用它判断并发总结的胜者。
        let mut sticky = sticky_session_store()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if manual_session_title_for(session_id).is_some()
            || sticky.get(session_id).is_some_and(|(_, summary)| *summary)
            || title.trim().is_empty()
            || title_is_fallback(title, session_id)
        {
            return;
        }
        sticky.insert(session_id.to_string(), (title.to_string(), true));
        STICKY_TITLE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        drop(sticky);
        for dir_sessions in guard.values_mut() {
            for session in dir_sessions.iter_mut() {
                if session.session_id == session_id && session.agent_type == agent_type {
                    session.title = title.to_string();
                    session.title_needs_summary = false;
                    session.title_is_summary = true;
                    session.title_summary_attempted = true;
                    apply_manual_title(session);
                }
            }
        }
    }
    ExternalAgentCache::set_title_index_entry(title_index, session_id, title);
}

/// 该会话是否值得现在花一次 AI 总结：还没总结过、没尝试过、标题是真用户
/// 文本（不是 session_id 兜底名）、够长，且**不是总结调用自己产生的会话**。
/// 只在 watcher（会话真在被写入）路径调用，全量扫描不触发，避免把
/// 上千个历史会话灌进总结队列（这是当年「进程堆积拖垮系统」的形状）。
fn should_summarize_now(session: &ExternalAgentSession) -> bool {
    !session.title_is_summary
        && !session.title_summary_attempted
        && !title_is_fallback(&session.title, &session.session_id)
        // 总结用的 `claude -p`/`qoder -p` 自己也会落一个会话文件，其首条用户
        // 消息就是提示词原文。不排除它，总结会 落盘 → 再总结 地链式繁殖，
        // 每代都是新 session_id，attempted 标记挡不住。
        && !is_summary_generated_text(&session.title)
        && session.title.chars().count() > MIN_SUMMARY_SOURCE_CHARS
}

/// 对 `title_needs_summary` 的会话做 AI 总结：把「最新一条用户消息原文」
/// 压成 ≤12 字标题后写回缓存。总结出口统一走
/// [`crate::ai::agent_title_summarizer`]（与归档标题同一套后端探测/并发闸/
/// 超时），fail-open——总结失败保留原文截断标题。
/// 在扫描线程里逐个串行调用，避免并发起一堆总结进程。
/// 防御性每轮上限：超出 MAX_SUMMARY_PER_ROUND 的部分直接跳过（调用方通常
/// 已截断，这里兜底防止任何路径灌入过量总结请求）。
fn summarize_pending_titles(
    cache: &Arc<Mutex<HashMap<PathBuf, Vec<ExternalAgentSession>>>>,
    title_index: &Arc<Mutex<HashMap<String, String>>>,
    sessions: Vec<(String, String, String)>, // (session_id, agent_type, source_text)
) {
    // 兜底截断：无论哪个调用方，单轮总结不超过每轮上限，避免队列膨胀拖垮系统。
    let sessions: Vec<_> = sessions.into_iter().take(MAX_SUMMARY_PER_ROUND).collect();
    for (session_id, agent_type, source_text) in sessions {
        if sticky_session_state_for(&session_id).is_some_and(|(_, finalized)| finalized) {
            continue;
        }
        // 先落「已尝试」再总结：needs_summary 现在会跟着重扫原样保留，少了这道
        // 闸，总结失败/超时的会话每 30s 都会被重新投一次 claude -p（当年进程
        // 堆积拖垮系统的形状）。与 watcher 里的「先落已尝试」保持同一约定。
        {
            let mut guard = match cache.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
            for dir_sessions in guard.values_mut() {
                for session in dir_sessions.iter_mut() {
                    if session.session_id == session_id && session.agent_type == agent_type {
                        session.title_summary_attempted = true;
                    }
                }
            }
        }
        // 总结用的 `-p` 调用自己也会落盘成一个会话，其首条用户消息就是提示词
        // 原文。在这一**唯一入口**上统一挡住，任何触发路径（watcher 主块 /
        // watcher 尾部重捞 / 重捞线程）都不会形成「总结 → 落盘 → 再总结」的
        // 链式繁殖。
        if is_summary_generated_text(&source_text) {
            continue;
        }
        let Ok(title) = summarize_blocking(&source_text) else {
            continue;
        };
        apply_summarized_title(cache, title_index, &session_id, &agent_type, &title);
    }
}

/// 标题重捞线程：对「标题仍是 fallback」的会话，每隔 TITLE_RETRY_INTERVAL
/// 重读一次 JSONL 尾部找最新用户消息。捞到后更新标题并触发 AI 总结；
/// 超过 TITLE_RETRY_MAX 次仍捞不到则放弃（fail-open，保留 fallback 标题）。
/// 用 OnceLock 保证全进程只有一个重捞线程在跑。
fn spawn_title_retry_thread(
    cache: Arc<Mutex<HashMap<PathBuf, Vec<ExternalAgentSession>>>>,
    title_index: Arc<Mutex<HashMap<String, String>>>,
) {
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
                    // 会话名已经定过就不再重捞：这一步的产出是「尾部原文截断」，
                    // 直接写进缓存等于把已锁定的会话名换成最新一句话（本次缺陷）。
                    if sticky_session_state_for(&session.session_id).is_some() {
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
                                session.title_summary_attempted = true;
                                apply_manual_title(session);
                            }
                        }
                    }
                    ExternalAgentCache::set_title_index_entry(&title_index, &session_id, &title);
                }
                // 过渡态真名入真源（未提炼），之后不再被后续写盘/重扫改名，
                // 只等 AI 提炼名来升级一次。
                record_sticky_session_title(&session_id, &title, false);
                log::info!("[external_agent] 标题重捞成功: {session_id} → {title}");
                // 总结统一走 summarize_pending_titles：同一套并发闸/超时，
                // 且回写经 apply_summarized_title 同时落 by_dir 与页签索引。
                summarize_pending_titles(
                    &cache,
                    &title_index,
                    vec![(
                        session_id.clone(),
                        agent_type.clone(),
                        text.chars().take(200).collect::<String>(),
                    )],
                );
                let _ = scanner; // scanner 保留备用（未来增量 parse_file 重捞可用）
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_dir_name() {
        assert_eq!(
            decode_dir_name("-Users-caomunian-Study-panel"),
            PathBuf::from("/Users/caomunian/Study/panel")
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

    /// T2.3 回归：codex 没有可扫的数据源（本机实测 `~/.codex` 下没有
    /// `projects/`，只有 sqlite 状态文件），扫描器拿不到它的会话，索引里就
    /// 必须查不出标题——页签因此回落到下一级（启动命令 → 目录名）。
    /// 钉住两件事：① 没有数据源时不得凭空造出标题；② 空标题绝不被索引
    /// 放出去（写端 remove、读端 filter），否则会渲染出空白页签。
    #[test]
    fn agent_without_scan_source_yields_no_tab_title() {
        let cache = ExternalAgentCache::new();
        assert!(cache
            .session_title_by_id("0196c0b7-0000-0000-0000-codex-session")
            .is_none());
        assert!(cache
            .sessions_for_directory(Path::new("/no/such/dir"))
            .is_empty());

        let index = cache.title_by_session_id.clone();
        ExternalAgentCache::set_title_index_entry(&index, "s1", "登录验证码问题");
        assert_eq!(
            cache.session_title_by_id("s1").as_deref(),
            Some("登录验证码问题")
        );

        ExternalAgentCache::set_title_index_entry(&index, "s1", "   ");
        assert!(cache.session_title_by_id("s1").is_none());
    }
}
