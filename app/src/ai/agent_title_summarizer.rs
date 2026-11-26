//! 会话标题 AI 总结的**唯一出口**：外部 agent 扫描器（页签/侧栏标题）与
//! `blocklist/history_model`（归档会话标题）两处共用。
//!
//! 为什么解耦：两处原先各自硬编码 `claude` 二进制、各抄一份同样的提示词与
//! 输出解析。机器上只装了 qoder 而没装 claude 时总结恒失败（fail-open 保留
//! 原文截断标题），「页签名 = 会话名」直接退化成一大段 prompt。这里按
//! claude → qoder 顺序探测本机可用的 CLI，两种 argv 形态都在本机实测过，
//! stdout 就是标题本身：
//! - `claude -p "<prompt>" --output-format text`
//! - `qoder  -p "<prompt>" --output-format text`
//!
//! gemini / codex 的本机没装、非交互形态未验证，**不脑补接入**（记在
//! changes.md 的 [待验证] 里）。plan 里设想的「内置 AI 通道」第三级兜底同样
//! 未做：它需要 `harness_availability` + 鉴权 + 一次网络往返，而这两处调用点
//! 一个在阻塞 std 线程、一个在 tokio 任务里，接入成本远超本次范围。
//!
//! 提示词开头同时充当**自我识别哨兵**（[`is_summary_generated_text`]）：`-p`
//! 这次调用自己也会落一个会话文件（实测 `~/.claude/projects` 里 2950 个文件
//! 含该提示词原文），而该会话的首条用户消息就是提示词本身。不识别掉它，
//! 「活跃会话即总结」会形成 总结 → 落盘 → 再总结 的链式繁殖：每代都是新
//! session_id，`title_summary_attempted` 这类「每个会话只试一次」的标记挡不住。

use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[cfg(not(target_family = "wasm"))]
use crate::util::path::resolve_executable;
use command::r#async::Command as AsyncCommand;

/// 总结结果的上限字数（汉字/字符）。
const MAX_TITLE_CHARS: usize = 12;
/// 送入总结的素材长度上限（字符），避免超长 prompt。
const MAX_SOURCE_CHARS: usize = 200;
/// 子进程超时。超时杀掉并 fail-open，防止 LLM 卡死时调用线程 / tokio worker
/// 被永久占用、进程堆积。
const SUMMARY_TIMEOUT: Duration = Duration::from_secs(30);
/// 全进程同时运行的总结子进程上限（两条调用路径共用这一道闸，合计不超过它）。
const MAX_CONCURRENT_SUMMARIES: usize = 2;

/// 提示词里唯一、稳定的开头，同时用作自我识别哨兵。
const SUMMARY_SENTINEL: &str = "用不超过12个汉字总结下面这段会话主题";
/// 拼在哨兵后面的约束句，与两处旧实现的提示词逐字一致（改动会让历史总结会话
/// 的哨兵识别失效，慎改）。
const SUMMARY_INSTRUCTION_TAIL: &str = "，只输出标题本身，不要引号、不要标点、不要解释：";

/// 本机可用的总结后端。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SummarizeBackend {
    Claude,
    Qoder,
}

impl SummarizeBackend {
    fn binary(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Qoder => "qoder",
        }
    }

    /// 探测可用后端（PATH 查表，不起进程）。结果缓存：PATH 在进程生命周期内
    /// 不会变，而总结可能被高频调用。
    ///
    /// 后端候选列表在两个 target 上都构造，只有「可用性怎么判」分开实现——
    /// wasm 侧 [`backend_available`] 恒 false，等价于「无后端、整体降级」，
    /// 同时避免 variant 永不构造的 dead_code 警告（CI 对 wasm 跑 `-D warnings`）。
    pub(crate) fn detect() -> Option<Self> {
        static CACHED: OnceLock<Option<SummarizeBackend>> = OnceLock::new();
        *CACHED.get_or_init(|| {
            [Self::Claude, Self::Qoder]
                .into_iter()
                .find(|backend| backend_available(backend.binary()))
        })
    }
}

/// 该二进制在不在 PATH 上。
#[cfg(not(target_family = "wasm"))]
fn backend_available(binary: &str) -> bool {
    resolve_executable(binary).is_some()
}

/// 浏览器里没有本地 CLI 可探测。
#[cfg(target_family = "wasm")]
fn backend_available(_binary: &str) -> bool {
    false
}

/// 该文本是不是「总结调用自己产生的会话内容」。
///
/// 用于把总结产生的会话排除在总结之外，切断链式繁殖：这类会话的首条用户消息
/// 就是 [`SUMMARY_SENTINEL`] 开头的那句提示词。
pub(crate) fn is_summary_generated_text(text: &str) -> bool {
    text.contains(SUMMARY_SENTINEL)
}

fn build_prompt(source_text: &str) -> String {
    let clipped: String = source_text.chars().take(MAX_SOURCE_CHARS).collect();
    format!("{SUMMARY_SENTINEL}{SUMMARY_INSTRUCTION_TAIL}\n{clipped}")
}

/// 取 stdout 的首个非空行作为标题（模型偶尔会多输出一个换行）。
fn parse_title(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(MAX_TITLE_CHARS)
        .collect()
}

/// 全局并发闸：计数信号量。`try_acquire` 不阻塞，拿不到就跳过本轮（fail-open，
/// 保留原文截断标题）。没有这道闸时，活跃会话每次写盘都 spawn 一个总结进程，
/// LLM 一卡就进程堆积拖垮系统（历史上发生过）。
static SUMMARY_SEMAPHORE: AtomicUsize = AtomicUsize::new(0);

struct SummaryPermit;

impl SummaryPermit {
    fn try_acquire() -> Option<Self> {
        let mut current = SUMMARY_SEMAPHORE.load(Ordering::Relaxed);
        loop {
            if current >= MAX_CONCURRENT_SUMMARIES {
                return None;
            }
            match SUMMARY_SEMAPHORE.compare_exchange(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(Self),
                Err(actual) => current = actual,
            }
        }
    }

    /// 异步侧的等待获取：最多等 `SUMMARY_TIMEOUT`。归档标题那次性可能排进来
    /// 几十个会话，直接 fail-open 会让绝大多数会话总结不到；排队则总量仍受闸
    /// 控制。睡眠用 tokio 的，避免占住 worker 线程。
    async fn acquire_async() -> Option<Self> {
        let deadline = Instant::now() + SUMMARY_TIMEOUT;
        loop {
            if let Some(permit) = Self::try_acquire() {
                return Some(permit);
            }
            if Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

impl Drop for SummaryPermit {
    fn drop(&mut self) {
        SUMMARY_SEMAPHORE.fetch_sub(1, Ordering::AcqRel);
    }
}

/// 阻塞版总结：给跑在普通 std 线程里的外部 agent 扫描器用。
/// 成功返回 ≤12 字标题；无后端 / 拿不到闸 / 超时 / 进程失败 / 空输出都返回
/// `Err`，调用方 fail-open 保留原标题。
pub(crate) fn summarize_blocking(source_text: &str) -> anyhow::Result<String> {
    let Some(backend) = SummarizeBackend::detect() else {
        anyhow::bail!("no local summary backend (claude/qoder) available");
    };
    let Some(_permit) = SummaryPermit::try_acquire() else {
        anyhow::bail!("too many concurrent title summaries; skipping");
    };

    let prompt = build_prompt(source_text);
    let bin = backend.binary();
    let mut child = std::process::Command::new(bin)
        .arg("-p")
        .arg(&prompt)
        .arg("--output-format")
        .arg("text")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow::anyhow!("spawning {bin} -p: {e}"))?;

    // 超时保护：用 try_wait 轮询，到点杀进程，避免调用线程被永久阻塞。
    let deadline = Instant::now() + SUMMARY_TIMEOUT;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    anyhow::bail!("{bin} -p timed out after {SUMMARY_TIMEOUT:?}");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    if !status.success() {
        use std::io::Read;
        let mut stderr = String::new();
        if let Some(mut err) = child.stderr.take() {
            let _ = err.read_to_string(&mut stderr);
        }
        anyhow::bail!("{bin} -p exited {}: {stderr}", status);
    }
    use std::io::Read;
    let mut stdout = String::new();
    if let Some(mut out) = child.stdout.take() {
        out.read_to_string(&mut stdout)?;
    }
    let title = parse_title(&stdout);
    if title.is_empty() {
        anyhow::bail!("{bin} -p returned an empty title");
    }
    Ok(title)
}

/// 异步版总结：给 `history_model` 的归档标题（tokio 任务）用。
/// `Ok(None)` 表示「这次不总结，保留原标题」的优雅降级（无后端 / 等不到闸 /
/// 输出为空）；`Err` 是真实失败（起进程失败、进程非 0 退出），调用方同样
/// fail-open，只是日志级别不同。
pub(crate) async fn summarize(source_text: &str) -> anyhow::Result<Option<String>> {
    let Some(backend) = SummarizeBackend::detect() else {
        return Ok(None);
    };
    let Some(_permit) = SummaryPermit::acquire_async().await else {
        return Ok(None);
    };

    let prompt = build_prompt(source_text);
    let bin = backend.binary();
    let output = match tokio::time::timeout(
        SUMMARY_TIMEOUT,
        AsyncCommand::new(bin)
            .arg("-p")
            .arg(&prompt)
            .arg("--output-format")
            .arg("text")
            .kill_on_drop(true)
            .output(),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(e)) => anyhow::bail!("spawning {bin} -p: {e}"),
        // 超时：kill_on_drop 在 output() future 被 drop 时杀掉子进程
        Err(_) => anyhow::bail!("{bin} -p timed out after {SUMMARY_TIMEOUT:?}"),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("{bin} -p exited {}: {stderr}", output.status);
    }
    let title = parse_title(&String::from_utf8_lossy(&output.stdout));
    Ok((!title.is_empty()).then_some(title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_prompt_is_recognisable_as_self_generated() {
        // 总结调用落盘后，该会话的首条用户消息 = 提示词本身 → 必须被识别并跳过
        let prompt = build_prompt("修复登录页面在 Safari 下验证码刷新后仍然提示密码错误");
        assert!(is_summary_generated_text(&prompt));
        // 尾部截断（truncate_title 取 60 字符）后仍带哨兵
        let head: String = prompt.chars().take(60).collect();
        assert!(is_summary_generated_text(&head));
        assert!(!is_summary_generated_text("修复 Safari 登录验证码问题"));
    }

    #[test]
    fn title_parsed_from_first_non_empty_line_and_clipped() {
        assert_eq!(
            parse_title("\n  登录验证码问题  \n解释文字"),
            "登录验证码问题"
        );
        let long = "一二三四五六七八九十甲乙丙丁";
        assert_eq!(parse_title(long).chars().count(), MAX_TITLE_CHARS);
    }

    #[test]
    fn prompt_clips_source_to_the_same_limit_as_before() {
        let source = "字".repeat(MAX_SOURCE_CHARS + 50);
        let prompt = build_prompt(&source);
        assert_eq!(
            prompt.chars().count(),
            SUMMARY_SENTINEL.chars().count()
                + SUMMARY_INSTRUCTION_TAIL.chars().count()
                + 1
                + MAX_SOURCE_CHARS
        );
    }
}
