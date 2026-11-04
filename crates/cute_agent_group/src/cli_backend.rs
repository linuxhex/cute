//! 多 CLI 后端抽象：支持 claude / codex / trae 等不同 agent CLI。
//!
//! 每个 agent 成员按 `harness_type` 选后端，dispatch 时构造对应 CLI 的参数。
//! 会话记录按成员隔离，天然支持混合后端（群里同时有 claude 和 codex 成员）。

/// CLI 后端抽象：不同 agent CLI 的参数构造。
pub trait CliBackend: Send + Sync {
    /// 可执行文件名（"claude" / "codex" / "trae"）。
    fn binary(&self) -> &str;

    /// 构造非交互 one-shot 命令的参数。
    /// `prompt` 是完整提示词，`bypass` 是是否放行权限。
    fn build_args(&self, prompt: &str, bypass: bool) -> Vec<String>;
}

/// Claude Code CLI。
pub struct ClaudeBackend;
impl CliBackend for ClaudeBackend {
    fn binary(&self) -> &str {
        "claude"
    }
    fn build_args(&self, prompt: &str, bypass: bool) -> Vec<String> {
        let mut args = vec!["-p".to_string()];
        if bypass {
            // bypassPermissions：群里的 agent 需要真正调技能（读写文件/跑命令），
            // 非交互模式无法回答权限弹窗，联调时显式放行。
            args.push("--permission-mode".to_string());
            args.push("bypassPermissions".to_string());
        }
        args.push(prompt.to_string());
        args
    }
}

/// Codex CLI（OpenAI codex）。
/// 非交互 quiet 模式：--quiet 抑制多余输出，prompt 作为最后一个位置参数。
pub struct CodexBackend;
impl CliBackend for CodexBackend {
    fn binary(&self) -> &str {
        "codex"
    }
    fn build_args(&self, prompt: &str, _bypass: bool) -> Vec<String> {
        // codex 的 bypass 走环境变量/配置文件，不在命令行参数里。
        vec!["--quiet".to_string(), prompt.to_string()]
    }
}

/// Trae CLI。
pub struct TraeBackend;
impl CliBackend for TraeBackend {
    fn binary(&self) -> &str {
        "trae"
    }
    fn build_args(&self, prompt: &str, _bypass: bool) -> Vec<String> {
        vec!["-p".to_string(), prompt.to_string()]
    }
}

/// 按成员的 harness_type 选后端。
/// 未知类型默认回落 claude（最通用）。
pub fn backend_for(harness_type: &str) -> Box<dyn CliBackend> {
    match harness_type {
        "codex" => Box::new(CodexBackend),
        "trae" => Box::new(TraeBackend),
        _ => Box::new(ClaudeBackend),
    }
}
