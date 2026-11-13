//! 多 CLI 后端抽象：支持 claude / codex / trae 等不同 agent CLI。
//!
//! 每个 agent 成员按 `harness_type` 选后端，dispatch 时构造对应 CLI 的参数。
//! 会话记录按成员隔离，天然支持混合后端（群里同时有 claude 和 codex 成员）。

/// CLI 后端抽象：不同 agent CLI 的参数构造。
/// 会话续接参数。
///
/// `resume=false`：以 `id` 新建会话（claude `--session-id`）；
/// `resume=true`：续接已有会话（claude `--resume`）。
///
/// 每回合新起进程、但复用同一个会话，可以省掉 agent CLI 的冷启动
/// （实测 one-shot 冷启动 7~13s），同时保持上下文连续。
#[derive(Clone, Copy, Debug)]
pub struct SessionSpec<'a> {
    pub id: &'a str,
    pub resume: bool,
}

pub trait CliBackend: Send + Sync {
    /// 可执行文件名（"claude" / "codex" / "trae"）。
    fn binary(&self) -> &str;

    /// 构造非交互 one-shot 命令的参数。
    /// `prompt` 是完整提示词，`bypass` 是是否放行权限。
    fn build_args(&self, prompt: &str, bypass: bool) -> Vec<String>;

    /// 带会话续接的 one-shot 参数。
    ///
    /// 默认实现忽略会话（codex/trae 等后端暂无稳定会话协议），
    /// 由支持的后端覆写。
    fn build_args_with_session(
        &self,
        prompt: &str,
        bypass: bool,
        session: Option<SessionSpec<'_>>,
    ) -> Vec<String> {
        let _ = session;
        self.build_args(prompt, bypass)
    }

    /// 是否支持详细执行过程跟踪（stream-json 输出）。
    /// 返回 true 时，调用方应使用 `build_args_detailed` 并解析流式 JSON。
    fn supports_detailed_execution(&self) -> bool {
        false
    }

    /// 构造带详细执行跟踪的参数（stream-json 输出）。
    /// 默认实现回落普通参数。
    fn build_args_detailed(&self, prompt: &str, bypass: bool) -> Vec<String> {
        self.build_args(prompt, bypass)
    }

    /// 构造带会话续接和详细执行跟踪的参数。
    fn build_args_with_session_detailed(
        &self,
        prompt: &str,
        bypass: bool,
        session: Option<SessionSpec<'_>>,
    ) -> Vec<String> {
        self.build_args_with_session(prompt, bypass, session)
    }

    /// 是否为远端后端（HTTP 而非本地 CLI）。
    fn is_remote(&self) -> bool {
        false
    }

    /// 远端 endpoint URL（仅 is_remote() == true 时有效）。
    fn endpoint_url(&self) -> Option<&str> {
        None
    }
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

    fn build_args_with_session(
        &self,
        prompt: &str,
        bypass: bool,
        session: Option<SessionSpec<'_>>,
    ) -> Vec<String> {
        let mut args = vec!["-p".to_string()];
        if bypass {
            args.push("--permission-mode".to_string());
            args.push("bypassPermissions".to_string());
        }
        if let Some(spec) = session {
            // --session-id 必须是合法 UUID；--resume 接受会话 id。
            args.push(if spec.resume { "--resume" } else { "--session-id" }.to_string());
            args.push(spec.id.to_string());
        }
        args.push(prompt.to_string());
        args
    }

    fn supports_detailed_execution(&self) -> bool {
        true
    }

    fn build_args_detailed(&self, prompt: &str, bypass: bool) -> Vec<String> {
        let mut args = vec!["-p".to_string()];
        // 使用 stream-json 输出格式以获取详细执行步骤
        args.push("--output-format".to_string());
        args.push("stream-json".to_string());
        if bypass {
            args.push("--permission-mode".to_string());
            args.push("bypassPermissions".to_string());
        }
        args.push(prompt.to_string());
        args
    }

    fn build_args_with_session_detailed(
        &self,
        prompt: &str,
        bypass: bool,
        session: Option<SessionSpec<'_>>,
    ) -> Vec<String> {
        let mut args = vec!["-p".to_string()];
        args.push("--output-format".to_string());
        args.push("stream-json".to_string());
        if bypass {
            args.push("--permission-mode".to_string());
            args.push("bypassPermissions".to_string());
        }
        if let Some(spec) = session {
            args.push(if spec.resume { "--resume" } else { "--session-id" }.to_string());
            args.push(spec.id.to_string());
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

/// OpenBot backend。
///
/// OpenBot 没有独立二进制，agent 进程通过 Claude Code SDK 启动
/// （`CLAUDE_AGENT_SDK_CLIENT_APP=openbot` / `CLAUDE_CODE_ENTRYPOINT=openbot`），
/// 因此这里复用 `claude` 可执行文件，但在 spawn 时注入 OpenBot 的 SDK 标识，
/// 让 cute 的多 Agent 面板能把这类会话识别为 OpenBot 来源。
///
/// 注意：本 trait 只负责构造参数，env 注入在调用方 `run_agent_cli` 的
/// `Command` 构造处按 `harness_type == "openbot"` 统一设置。
pub struct OpenBotBackend;
impl CliBackend for OpenBotBackend {
    fn binary(&self) -> &str {
        "claude"
    }
    fn build_args(&self, prompt: &str, bypass: bool) -> Vec<String> {
        // 与 Claude 完全相同的 one-shot 参数；OpenBot 的差异仅在 SDK 标识（env）。
        let mut args = vec!["-p".to_string()];
        if bypass {
            args.push("--permission-mode".to_string());
            args.push("bypassPermissions".to_string());
        }
        args.push(prompt.to_string());
        args
    }

    fn supports_detailed_execution(&self) -> bool {
        true
    }

    fn build_args_detailed(&self, prompt: &str, bypass: bool) -> Vec<String> {
        let mut args = vec!["-p".to_string()];
        args.push("--output-format".to_string());
        args.push("stream-json".to_string());
        if bypass {
            args.push("--permission-mode".to_string());
            args.push("bypassPermissions".to_string());
        }
        args.push(prompt.to_string());
        args
    }

    fn build_args_with_session_detailed(
        &self,
        prompt: &str,
        bypass: bool,
        session: Option<SessionSpec<'_>>,
    ) -> Vec<String> {
        let mut args = vec!["-p".to_string()];
        args.push("--output-format".to_string());
        args.push("stream-json".to_string());
        if bypass {
            args.push("--permission-mode".to_string());
            args.push("bypassPermissions".to_string());
        }
        if let Some(spec) = session {
            args.push(if spec.resume { "--resume" } else { "--session-id" }.to_string());
            args.push(spec.id.to_string());
        }
        args.push(prompt.to_string());
        args
    }
}

/// 远端 agent 后端（通过 HTTP endpoint 通信）。
///
/// 当成员配置了 `endpoint_url` 时使用此后端。
/// 不 spawn 本地进程，而是向远端发送 HTTP 请求。
///
/// API 约定（POST `{endpoint_url}/chat`）：
/// - 请求体：`{ "prompt": "...", "context": [...] }`
/// - 响应体：`{ "text": "...", "steps": [...] }`
pub struct RemoteBackend {
    pub endpoint_url: String,
}

impl RemoteBackend {
    pub fn new(endpoint_url: String) -> Self {
        Self { endpoint_url }
    }

    /// 向远端 agent 发送请求并获取响应。
    pub async fn send_request(
        &self,
        prompt: &str,
        _context: &[serde_json::Value],
    ) -> Result<RemoteAgentResponse, RemoteAgentError> {
        let client = reqwest::Client::new();
        let url = format!("{}/chat", self.endpoint_url.trim_end_matches('/'));

        let request_body = serde_json::json!({
            "prompt": prompt,
            "context": _context,
        });

        let response = client
            .post(&url)
            .json(&request_body)
            .send()
            .await
            .map_err(|e| RemoteAgentError::NetworkError(e.to_string()))?;

        if !response.status().is_success() {
            return Err(RemoteAgentError::HttpError(response.status().as_u16()));
        }

        let resp_body: RemoteAgentResponse = response
            .json()
            .await
            .map_err(|e| RemoteAgentError::ParseError(e.to_string()))?;

        Ok(resp_body)
    }
}

/// 远端 agent 响应。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RemoteAgentResponse {
    /// agent 回复文本。
    pub text: String,
    /// 执行步骤（可选，用于详细展示）。
    #[serde(default)]
    pub steps: Vec<RemoteAgentStep>,
}

/// 远端 agent 执行步骤。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RemoteAgentStep {
    /// 步骤类型（"thinking" / "tool_use" / "tool_result" / "text" / "error"）。
    #[serde(rename = "type")]
    pub step_type: String,
    /// 步骤内容。
    pub content: String,
    /// 工具名称（仅 tool_use/tool_result 时）。
    #[serde(default)]
    pub tool_name: Option<String>,
    /// 耗时（毫秒）。
    #[serde(default)]
    pub duration_ms: Option<u64>,
}

/// 远端 agent 错误。
#[derive(Debug, thiserror::Error)]
pub enum RemoteAgentError {
    #[error("网络错误: {0}")]
    NetworkError(String),
    #[error("HTTP 错误: {0}")]
    HttpError(u16),
    #[error("解析错误: {0}")]
    ParseError(String),
}

// CliBackend trait 实现（远端后端不实际使用 CLI，但为了兼容 trait 提供空实现）
impl CliBackend for RemoteBackend {
    fn binary(&self) -> &str {
        "remote"
    }

    fn build_args(&self, _prompt: &str, _bypass: bool) -> Vec<String> {
        Vec::new()
    }

    fn is_remote(&self) -> bool {
        true
    }

    fn endpoint_url(&self) -> Option<&str> {
        Some(&self.endpoint_url)
    }
}

/// 按成员的 harness_type 选后端。
/// 未知类型默认回落 claude（最通用）。
pub fn backend_for(harness_type: &str) -> Box<dyn CliBackend> {
    match harness_type {
        "codex" => Box::new(CodexBackend),
        "trae" => Box::new(TraeBackend),
        "openbot" => Box::new(OpenBotBackend),
        _ => Box::new(ClaudeBackend),
    }
}

/// 按成员的 harness_type 和 endpoint_url 选后端。
/// 如果提供了 endpoint_url，返回远端后端；否则回落本地 CLI 后端。
pub fn backend_for_with_endpoint(
    harness_type: &str,
    endpoint_url: Option<&str>,
) -> Box<dyn CliBackend> {
    if let Some(url) = endpoint_url {
        if !url.is_empty() {
            return Box::new(RemoteBackend::new(url.to_string()));
        }
    }
    backend_for(harness_type)
}

#[cfg(test)]
mod session_args_tests {
    use super::*;

    #[test]
    fn claude_new_session_uses_session_id() {
        let backend = ClaudeBackend;
        let args = backend.build_args_with_session(
            "hi",
            false,
            Some(SessionSpec { id: "abc", resume: false }),
        );
        assert!(args.iter().any(|a| a == "--session-id"));
        assert!(args.iter().any(|a| a == "abc"));
        assert!(!args.iter().any(|a| a == "--resume"));
        assert_eq!(args.last().map(String::as_str), Some("hi"), "prompt 仍是最后一个参数");
    }

    #[test]
    fn claude_resume_uses_resume_flag() {
        let backend = ClaudeBackend;
        let args = backend.build_args_with_session(
            "hi",
            true,
            Some(SessionSpec { id: "abc", resume: true }),
        );
        assert!(args.iter().any(|a| a == "--resume"));
        assert!(!args.iter().any(|a| a == "--session-id"));
        // bypass 仍保留
        assert!(args.iter().any(|a| a == "bypassPermissions"));
    }

    #[test]
    fn backends_without_session_support_ignore_it() {
        let args = CodexBackend.build_args_with_session(
            "hi",
            false,
            Some(SessionSpec { id: "abc", resume: true }),
        );
        assert_eq!(args, vec!["--quiet".to_string(), "hi".to_string()]);
    }
}
