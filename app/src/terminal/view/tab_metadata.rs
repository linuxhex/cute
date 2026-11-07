use std::path::PathBuf;

use cuteui::{AppContext, SingletonEntity};

use crate::context_chips::display_chip::GitLineChanges;
use crate::context_chips::{git_line_changes_from_chips, ContextChipKind};
use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
use crate::terminal::TerminalView;

impl TerminalView {
    pub fn preferred_tab_title(&self, ctx: &AppContext) -> String {
        // 优先使用用户设置的自定义标题
        // 渲染路径非阻塞：拿不到锁就跳过本帧，下一帧重试，避免卡 UI
        {
            let model = match self.model.try_lock() {
                Some(guard) => guard,
                None => {
                    // 锁被后台线程持有（如处理命令输出），跳过自定义标题检查
                    // 直接走后续兜底链，下一帧会重试
                    return self.terminal_title_from_shell_fallback();
                }
            };
            if let Some(custom_title) = model.custom_title() {
                if !custom_title.trim().is_empty() {
                    return custom_title;
                }
            }
        }
        // 锁已释放，可以安全调用 terminal_title_from_shell

        // 「只改一次」：agent 会话第一次解析出真实会话名后锁定，后续
        // 对话轮次/同目录新会话都不再改变标题。锁定的标题跳过全部
        // 兜底链直接返回。
        if let Some(locked) = self
            .locked_agent_tab_title
            .borrow()
            .as_ref()
            .filter(|t| !t.trim().is_empty())
        {
            return locked.clone();
        }

        // Cute: agent 会话页签优先显示会话名（与 vertical_tabs 的
        // preferred_agent_tab_titles 对齐），没有会话名才退回目录名。
        // 优先级：cute 内置会话标题 → CLI agent 会话上下文（插件事件上报的
        // query/summary）→ 按 session_id 从外部扫描缓存反查（覆盖 `claude -r`
        // 恢复后 agent 空闲、插件事件尚未上报的场景）。
        if let Some(conversation_title) = self
            .selected_conversation_display_title(ctx)
            .filter(|t| !t.trim().is_empty())
        {
            self.lock_agent_tab_title(&conversation_title);
            return conversation_title;
        }

        if let Some(cli_session) = CLIAgentSessionsModel::as_ref(ctx).session(self.id()) {
            if let Some(title) = cli_session
                .session_context
                .display_title()
                .filter(|t: &String| !t.trim().is_empty())
            {
                self.lock_agent_tab_title(&title);
                return title;
            }
            if let Some(session_id) = cli_session
                .session_context
                .session_id
                .as_deref()
                .filter(|id: &&str| !id.trim().is_empty())
            {
                let cache = crate::ai::blocklist::external_agent_scanner::global_cache();
                if let Some(title) = cache.session_title_by_id(session_id) {
                    // 标题是原文截断时触发 AI 总结升级（异步，下次渲染生效）
                    cache.request_title_summary(ctx.background_executor().clone(), session_id);
                    self.lock_agent_tab_title(&title);
                    return title;
                }
            }

            // 裸 `claude` 新会话：无 session_id 可反查。触发外部会话扫描刷新，
            // 用「该终端工作目录下、晚于会话启动时刻更新的会话」匹配当前
            // 正在跑的会话——第一次对话落盘后（JSONL 更新）才存在这样的
            // 会话，因此刚启动还没对话时不会误匹配到上一次的旧会话。
            let cache = crate::ai::blocklist::external_agent_scanner::global_cache();
            cache.ensure_scan_started(ctx.background_executor().clone());
            let cwd = self
                .pwd()
                .map(PathBuf::from)
                .or_else(|| cli_session.session_context.cwd.clone().map(PathBuf::from));
            if let Some(cwd) = cwd {
                if let Some(latest) = cache.latest_session_in_directory_since(
                    &cwd,
                    Some(cli_session.agent.command_prefix()),
                    Some(cli_session.detected_at),
                ) {
                    if !latest.title.trim().is_empty() {
                        // 标题是原文截断时触发 AI 总结升级（异步，下次渲染生效）
                        cache.request_title_summary(
                            ctx.background_executor().clone(),
                            &latest.session_id,
                        );
                        self.lock_agent_tab_title(&latest.title);
                        return latest.title;
                    }
                }
            }
        }

        // 兜底：插件未上报 session_id 时（claude 未装 cute 插件），从终端
        // 命令块里解析 `<agent> -r <session_id>` 恢复命令，反查会话标题。
        if let Some(title) = self.title_from_agent_launch_command() {
            self.lock_agent_tab_title(&title);
            return title;
        }

        // 如果没有自定义标题，使用原有的逻辑（工作目录名或 shell 标题）
        if let Some(wd) = self
            .display_working_directory(ctx)
            .filter(|wd| !wd.trim().is_empty())
        {
            if let Some(name) = std::path::Path::new(&wd)
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.trim().is_empty())
            {
                return name.to_string();
            }
            return wd;
        }
        self.terminal_title_from_shell()
    }

    /// 锁定 agent 页签标题（只改一次）。
    /// 仅当标题是「有效会话名」时锁定：非空、非 uuid/session_id 形态、
    /// 非纯目录名。目录名和 session_id 是兜底值，不算会话名——不锁定，
    /// 这样「等一会再捞」仍能把标题升级成真实会话名。
    pub(crate) fn lock_agent_tab_title(&self, title: &str) {
        let title = title.trim();
        if title.is_empty() || !Self::is_meaningful_agent_tab_title(title) {
            return;
        }
        let mut locked = self.locked_agent_tab_title.borrow_mut();
        if locked.is_none() {
            *locked = Some(title.to_string());
        }
    }

    /// 判断标题是否是「有效会话名」（而非 session_id 等兜底值）。
    /// 调用点已按来源区分：只有会话名来源（conversation title、插件
    /// query、扫描缓存标题、启动 prompt）才会调 lock_agent_tab_title，
    /// 目录名/shell 标题等兜底来源根本不走这里。这里只排除 session_id
    /// 形态——扫描缓存对「捞不到用户消息」的会话会以 session_id 做
    /// fallback 标题，那种不能锁（锁了「等一会再捞」就失效了）。
    fn is_meaningful_agent_tab_title(title: &str) -> bool {
        // session_id / uuid 形态：纯 [0-9a-f-]，长度 ≥ 20（uuid 是 36）
        let is_id_like =
            title.len() >= 20 && title.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
        !is_id_like
    }

    fn prompt_chip_value(&self, chip_kind: &ContextChipKind, ctx: &AppContext) -> Option<String> {
        self.current_prompt
            .as_ref(ctx)
            .latest_chip_value(chip_kind, ctx)
            .map(|v| v.to_string())
            .filter(|value| !value.trim().is_empty())
    }

    pub fn display_working_directory(&self, ctx: &AppContext) -> Option<String> {
        let raw = self
            .prompt_chip_value(&ContextChipKind::WorkingDirectory, ctx)
            .or_else(|| self.pwd())?;
        let home_dir = self
            .active_block_session_id()
            .and_then(|session_id| self.sessions.as_ref(ctx).get(session_id))
            .and_then(|session| session.home_dir().map(str::to_owned));
        Some(cute_util::path::user_friendly_path(&raw, home_dir.as_deref()).to_string())
    }

    pub fn terminal_title_from_shell(&self) -> String {
        // 渲染路径非阻塞：拿不到锁就用兜底值，避免卡 UI
        let model = match self.model.try_lock() {
            Some(guard) => guard,
            None => {
                // 锁被后台线程持有，返回 pwd 目录名作为临时标题
                return self.pwd()
                    .and_then(|pwd| {
                        std::path::Path::new(&pwd)
                            .file_name()
                            .and_then(|name| name.to_str())
                            .map(|s| s.to_string())
                            .filter(|name| !name.trim().is_empty())
                    })
                    .unwrap_or_else(|| "Terminal".to_string());
            }
        };
        let fallback_title = model.shell_launch_state().display_name().to_owned();
        let shell_title = model
            .terminal_title()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(fallback_title);
        // 当 shell 未上报动态标题时，优先用当前工作目录名做页签标题，
        // 避免回退到"zsh/bash"等通用 shell 名称导致所有页签同名。
        if let Some(pwd) = self.pwd().filter(|pwd| !pwd.trim().is_empty()) {
            let dir_name = std::path::Path::new(&pwd)
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(pwd);
            if shell_title == "zsh" || shell_title == "bash" || shell_title == "fish" {
                return dir_name;
            }
        }
        shell_title
    }

    /// terminal_title_from_shell 的纯兜底版本（不碰 model 锁）
    /// 用于渲染路径拿不到锁时的快速降级
    fn terminal_title_from_shell_fallback(&self) -> String {
        self.pwd()
            .and_then(|pwd| {
                std::path::Path::new(&pwd)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|s| s.to_string())
                    .filter(|name| !name.trim().is_empty())
            })
            .unwrap_or_else(|| "Terminal".to_string())
    }

    #[cfg_attr(not(feature = "local_fs"), allow(clippy::unnecessary_lazy_evaluations))]
    pub fn current_git_branch(&self, ctx: &AppContext) -> Option<String> {
        self.prompt_chip_value(&ContextChipKind::ShellGitBranch, ctx)
            .or_else(|| {
                #[cfg(feature = "local_fs")]
                {
                    self.git_status_metadata(ctx)
                        .map(|metadata| metadata.current_branch_name.clone())
                        .filter(|branch| !branch.trim().is_empty())
                }
                #[cfg(not(feature = "local_fs"))]
                {
                    None
                }
            })
    }

    pub fn last_completed_command_text(&self) -> Option<String> {
        // 渲染路径非阻塞：拿不到锁就返回 None，下一帧重试
        let model = match self.model.try_lock() {
            Some(guard) => guard,
            None => return None,
        };
        model.block_list().blocks().iter().rev().find_map(|block| {
            if block.finished()
                && !block.is_background()
                && !block.is_static()
                && (block.bootstrap_stage().is_done() || block.is_restored())
            {
                let cmd = block.command_to_string();
                if cmd.trim().is_empty() {
                    None
                } else {
                    Some(cmd)
                }
            } else {
                None
            }
        })
    }

    pub fn terminal_title_text(&self) -> String {
        if !self.terminal_title.trim().is_empty() {
            return self.terminal_title.clone();
        }
        self.terminal_title_from_shell()
    }

    pub fn current_pull_request_url(&self, ctx: &AppContext) -> Option<String> {
        self.current_prompt
            .as_ref(ctx)
            .latest_chip_value(&ContextChipKind::GithubPullRequest, ctx)
            .map(|v| v.to_string())
            .filter(|value| !value.trim().is_empty())
    }

    #[cfg_attr(not(feature = "local_fs"), allow(clippy::unnecessary_lazy_evaluations))]
    pub fn current_diff_line_changes(&self, ctx: &AppContext) -> Option<GitLineChanges> {
        // Prefer the filesystem-event-based GitRepoStatusModel (which includes
        // untracked files) over parsing the raw shell chip output. This matches
        // the preference order used by the prompt chip display (display.rs) and
        // agent footer (chips.rs).
        #[cfg(feature = "local_fs")]
        let from_model = self
            .git_status_metadata(ctx)
            .map(|metadata| GitLineChanges::from_diff_stats(&metadata.stats_against_head));
        #[cfg(not(feature = "local_fs"))]
        let from_model: Option<GitLineChanges> = None;

        from_model
            .or_else(|| {
                git_line_changes_from_chips(&self.current_prompt.as_ref(ctx).agent_view_chips(ctx))
            })
            .filter(|line_changes| {
                line_changes.files_changed > 0
                    || line_changes.lines_added > 0
                    || line_changes.lines_removed > 0
            })
    }
}

impl TerminalView {
    /// 从终端最近的命令块里解析 agent 启动命令，提取会话标题。
    /// 两种形态：
    /// 1. `<agent> -r <session_id>` → 用 session_id 从外部扫描缓存反查标题
    /// 2. `<agent> '<初始 prompt>'` → 用初始 prompt 当标题（新会话、插件
    ///    未上报时的唯一线索，与历史列表"首条用户消息"的标题规则一致）
    fn title_from_agent_launch_command(&self) -> Option<String> {
        // 渲染路径非阻塞：拿不到锁就返回 None，下一帧重试
        // 避免在高频调用的标题解析路径上阻塞 UI
        let model = match self.model.try_lock() {
            Some(guard) => guard,
            None => return None,
        };
        // 性能：command_to_string 会遍历 grid 单元格，是重操作。本方法在
        // 每次渲染（preferred_tab_title）时调用，全量遍历 blocks 会放大
        // 开销——只看最近 10 个块，agent 启动命令一定在其中。
        // 注意：不过滤未 finished 的块——agent 会话通常正在运行中，其启动
        // 命令块恰恰是未结束状态，过滤掉就永远解析不到。
        let launch_command = model
            .block_list()
            .blocks()
            .iter()
            .rev()
            .take(10)
            .find_map(|block| {
                if block.is_background() || block.is_static() {
                    return None;
                }
                let cmd = block.command_to_string();
                let tokens: Vec<&str> = cmd.split_whitespace().collect();
                if tokens.is_empty() {
                    return None;
                }
                let known_agent =
                    ["claude", "qoder", "gemini", "codex", "amp", "opencode"].contains(&tokens[0]);
                if !known_agent {
                    return None;
                }
                // 形态 1：`<agent> -r <session_id>`（允许 --resume 长参数）
                if tokens.len() >= 3 {
                    let is_resume = tokens[1] == "-r" || tokens[1] == "--resume";
                    let looks_like_id = tokens[2]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-');
                    if is_resume && looks_like_id {
                        return Some(LaunchCommand::Resume(tokens[2].to_string()));
                    }
                }
                // 形态 2：`<agent> '<初始 prompt>'` —— 新会话、插件未上报时的
                // 唯一线索，与历史列表"首条用户消息"的标题规则一致。
                extract_quoted_prompt(&cmd)
                    .filter(|p| !p.trim().is_empty())
                    .map(LaunchCommand::Prompt)
            });
        drop(model);
        let title = match launch_command? {
            LaunchCommand::Resume(session_id) => {
                crate::ai::blocklist::external_agent_scanner::global_cache()
                    .session_title_by_id(&session_id)
            }
            LaunchCommand::Prompt(prompt) => Some(prompt),
        };
        title
    }
}

/// 从终端命令块里解析出的 agent 启动命令形态。
#[derive(Debug)]
enum LaunchCommand {
    /// `<agent> -r <session_id>`：用 session_id 反查会话标题。
    Resume(String),
    /// `<agent> '<初始 prompt>'`：直接用初始 prompt 当标题。
    Prompt(String),
}

/// 从命令行字符串里提取第一个引号（单/双引号）包裹的内容，作为 agent 的初始 prompt。
fn extract_quoted_prompt(cmd: &str) -> Option<String> {
    let quote = cmd.chars().find(|c| *c == '\'' || *c == '"')?;
    let rest = &cmd[cmd.find(quote)? + 1..];
    let end = rest.find(quote)?;
    let prompt = &rest[..end];
    let prompt = prompt.trim();
    if prompt.is_empty() {
        None
    } else {
        Some(prompt.to_string())
    }
}
