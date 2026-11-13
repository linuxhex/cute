//! 本地 agent 探测：扫描系统安装的 agent CLI。
//!
//! 参考 Codync 的 harness catalog 实现：
//! 1. 检查常见 agent 二进制是否在 PATH 中
//! 2. 检查常见安装路径（Homebrew, ~/.local/bin, nvm, asdf 等）
//! 3. 返回可用 agent 列表，供 UI 选择

use std::path::PathBuf;

/// 本地探测到的 agent 信息。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DetectedAgent {
    /// agent 标识（"claude" / "codex" / "cursor" 等）。
    pub id: String,
    /// 展示名称（"Claude Code" / "Codex" 等）。
    pub display_name: String,
    /// 二进制路径。
    pub binary_path: PathBuf,
    /// 版本号（如果能探测到）。
    pub version: Option<String>,
    /// 是否已登录（如果能检测到）。
    pub signed_in: Option<bool>,
}

/// 全量 agent 目录条目：无论本机是否安装都会出现，供 UI 展示
/// 「已装→可选 / 未装→可一键下载」。
#[derive(Debug, Clone)]
pub struct AgentCatalogEntry {
    pub id: String,
    pub display_name: String,
    /// 期望的二进制名（探测用）。
    pub binary: String,
    /// 官方安装命令；空串表示暂无一键安装方式。
    pub install_cmd: String,
    /// 本机是否已探测到该 agent。
    pub installed: bool,
    pub version: Option<String>,
}

/// 返回全量已知 agent 目录，并标注每个是否本机已安装。
///
/// 需求：主流 agent 支持本地探索；未安装的也能列出并给出安装命令（"没有则支持下载"）。
pub fn agent_catalog() -> Vec<AgentCatalogEntry> {
    let installed_ids: std::collections::HashMap<String, Option<String>> = detect_local_agents()
        .into_iter()
        .map(|a| (a.id, a.version))
        .collect();

    KNOWN_AGENTS
        .iter()
        .map(|(id, display_name, binary, install_cmd)| {
            let (installed, version) = match installed_ids.get(*id) {
                Some(v) => (true, v.clone()),
                None => (false, None),
            };
            AgentCatalogEntry {
                id: id.to_string(),
                display_name: display_name.to_string(),
                binary: binary.to_string(),
                install_cmd: install_cmd.to_string(),
                installed,
                version,
            }
        })
        .collect()
}

/// 一键安装指定 agent：执行其官方安装命令（`sh -c`）。
///
/// 仅在用户显式点击时调用；`install_cmd` 为空则返回错误（无可用的官方安装方式）。
/// 返回安装命令的 stdout+stderr 供 UI 展示结果。
pub fn install_agent(id: &str) -> Result<String, String> {
    let entry = agent_catalog()
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| format!("未知的 agent: {id}"))?;
    if entry.install_cmd.trim().is_empty() {
        return Err(format!("{} 暂无一键安装命令，请手动安装", entry.display_name));
    }

    let output = std::process::Command::new("sh")
        .arg("-c")
        .arg(&entry.install_cmd)
        .output()
        .map_err(|e| format!("执行安装命令失败: {e}"))?;

    let mut log = String::new();
    log.push_str(&String::from_utf8_lossy(&output.stdout));
    log.push_str(&String::from_utf8_lossy(&output.stderr));
    if output.status.success() {
        Ok(log)
    } else {
        Err(format!("安装命令返回非零退出码: {log}"))
    }
}

/// 已知 agent 列表（参考 Codync catalog）。
/// 格式：(id, 展示名, 二进制名, 安装命令)
const KNOWN_AGENTS: &[(&str, &str, &str, &str)] = &[
    // 第一梯队：主流 coding agents
    ("claude", "Claude Code", "claude", "curl -fsSL https://claude.ai/install.sh | bash"),
    ("codex", "Codex", "codex", "curl -fsSL https://chatgpt.com/codex/install.sh | sh"),
    ("cursor", "Cursor", "cursor-agent", "curl https://cursor.com/install -fsS | bash"),
    // 官方包名是 `@google/gemini-cli`（Gemini 属 Google，不可能挂在 @anthropic 作用域下）。
    ("gemini", "Gemini CLI", "gemini", "npm install -g @google/gemini-cli"),

    // 第二梯队：新兴 agents
    ("opencode", "OpenCode", "opencode", "curl -fsSL https://opencode.ai/install | bash"),
    ("qoder", "Qoder", "qoder", "curl -fsSL https://qoder.ai/install.sh | bash"),
    ("trae", "Trae", "trae", "curl -fsSL https://trae.ai/install.sh | bash"),
    ("grok", "Grok Build", "grok", "curl -fsSL https://x.ai/cli/install.sh | bash"),
    ("pi", "Pi", "pi", "npm install -g @earendil-works/pi-coding-agent"),
    ("amp", "Amp", "amp", "curl -fsSL https://amp.ai/install.sh | bash"),

    // 第三梯队：其他 agents
    ("openbot", "OpenBot", "openbot", ""),
    ("copilot", "GitHub Copilot", "copilot", ""),
    ("hermes", "Hermes Agent", "hermes", ""),
    ("cline", "Cline", "cline", ""),
    ("roo", "Roo Code", "roo", ""),
    ("aider", "Aider", "aider", "pip install aider-chat"),
    ("continue", "Continue", "continue", ""),
    ("codeium", "Codeium", "codeium", ""),
    ("tabnine", "Tabnine", "tabnine", ""),
    ("windsurf", "Windsurf", "windsurf", ""),
];

/// 探测本地安装的 agent。
///
/// 返回按优先级排序的可用 agent 列表（Claude 优先）。
pub fn detect_local_agents() -> Vec<DetectedAgent> {
    let mut detected = Vec::new();

    // 1. 检查 PATH 中的二进制
    for (id, display_name, binary, _install_cmd) in KNOWN_AGENTS {
        if let Some(path) = find_in_path(binary) {
            let version = get_agent_version(&path, id);
            let signed_in = check_signed_in(&path, id);
            detected.push(DetectedAgent {
                id: id.to_string(),
                display_name: display_name.to_string(),
                binary_path: path,
                version,
                signed_in,
            });
        }
    }

    // 2. 按优先级排序：claude > codex > cursor > gemini > 其他
    detected.sort_by(|a, b| {
        let priority = |id: &str| match id {
            "claude" => 0,
            "codex" => 1,
            "cursor" => 2,
            "gemini" => 3,
            "opencode" => 4,
            "qoder" => 5,
            _ => 10,
        };
        priority(&a.id).cmp(&priority(&b.id))
    });

    detected
}

/// 在 PATH 中查找二进制。
fn find_in_path(binary: &str) -> Option<PathBuf> {
    // 先检查常见路径
    let common_paths = [
        "/usr/local/bin",
        "/usr/bin",
        "~/.local/bin",
        "~/.cargo/bin",
    ];

    for dir in &common_paths {
        let expanded = dir.replace("~", &std::env::var("HOME").unwrap_or_default());
        let path = PathBuf::from(&expanded).join(binary);
        if path.exists() && is_executable(&path) {
            return Some(path);
        }
    }

    // 再检查 PATH 环境变量
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in path_var.split(':') {
            let path = PathBuf::from(dir).join(binary);
            if path.exists() && is_executable(&path) {
                return Some(path);
            }
        }
    }

    None
}

/// 检查文件是否可执行。
#[cfg(unix)]
fn is_executable(path: &PathBuf) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &PathBuf) -> bool {
    path.exists()
}

/// 获取 agent 版本号（如果能探测到）。
fn get_agent_version(binary_path: &PathBuf, agent_id: &str) -> Option<String> {
    use std::process::Command;

    // 不同 agent 的版本命令不同
    let version_flag = match agent_id {
        "claude" | "codex" | "cursor" | "gemini" | "opencode" | "qoder" | "grok" => "--version",
        "pi" => "--version",
        "aider" => "--version",
        _ => "--version",
    };

    Command::new(binary_path)
        .arg(version_flag)
        .output()
        .ok()
        .and_then(|output| {
            let stdout = String::from_utf8_lossy(&output.stdout);
            // 提取版本号（通常是第一行或包含 "version" 的行）
            stdout
                .lines()
                .find(|line| line.contains("version") || line.chars().next().map_or(false, |c| c.is_ascii_digit()))
                .map(|line| line.trim().to_string())
        })
}

/// 检查 agent 是否已登录（参考 Codync 的 sign_in 检测）。
fn check_signed_in(binary_path: &PathBuf, agent_id: &str) -> Option<bool> {
    use std::process::Command;

    // 不同 agent 的登录状态检测命令不同
    let args: Vec<&str> = match agent_id {
        "claude" => vec!["auth", "status"],
        "codex" => vec!["login", "status"],
        "cursor" => vec!["status"],
        "gemini" => vec!["auth", "status"],
        _ => return None, // 其他 agent 暂不检测
    };

    Command::new(binary_path)
        .args(&args)
        .output()
        .ok()
        .map(|output| {
            let stdout = String::from_utf8_lossy(&output.stdout);
            // 通用检测：包含 "logged in" 或 "authenticated"
            stdout.contains("logged in") || stdout.contains("authenticated")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_returns_vec() {
        let agents = detect_local_agents();
        // 不断言具体数量（依赖环境），只验证返回类型正确
        assert!(agents.len() >= 0);
    }

    /// N1 安全边界回归守卫：安装命令是 `curl|bash` / `npm i -g` 这类**直接往本机装东西**的
    /// 命令，写错一个作用域就等于引导用户装错厂商的包（或被 typosquat）。这里钉死曾经写错的
    /// 那条 —— Gemini 是 Google 的产品，绝不允许挂到 `@anthropic` 作用域下。
    #[test]
    fn gemini_install_cmd_uses_google_scope_not_anthropic() {
        let gemini = KNOWN_AGENTS
            .iter()
            .find(|(id, ..)| *id == "gemini")
            .expect("目录里必须有 gemini");
        // gemini.3 是命令原文（tuple 第 4 项）。
        assert!(
            gemini.3.contains("@google/gemini-cli"),
            "gemini 官方 npm 包是 @google/gemini-cli，实际命令：{}",
            gemini.3
        );
        assert!(
            !gemini.3.contains("@anthropic"),
            "Gemini 属 Google，安装命令不得引用 @anthropic 作用域（会装到不存在/冒名包）：{}",
            gemini.3
        );
    }

    /// 通用防漂移：任何非空安装命令里都不许出现别的厂商的 scoped 包前缀张冠李戴。
    /// 目前全表里 `@anthropic` 只应出现在 claude 相关命令；`@openai` 只应在 codex 相关。
    /// （本用例只扫 KNOWN_AGENTS，不联网、不执行，纯字符串约束。）
    #[test]
    fn install_scopes_never_cross_vendor() {
        for (id, _display, _bin, cmd) in KNOWN_AGENTS {
            let cmd = cmd.trim();
            if cmd.is_empty() {
                continue;
            }
            // claude 可以出现 @anthropic；其余任何条目出现 @anthropic 都是张冠李戴。
            if cmd.contains("@anthropic") {
                assert_eq!(*id, "claude", "`{id}` 的安装命令不应引用 @anthropic 作用域：{cmd}");
            }
            // codex 可以出现 @openai；其余出现 @openai 同样错。
            if cmd.contains("@openai") {
                assert_eq!(*id, "codex", "`{id}` 的安装命令不应引用 @openai 作用域：{cmd}");
            }
        }
    }
}
