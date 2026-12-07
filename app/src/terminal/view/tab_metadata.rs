
use panelui::{AppContext, SingletonEntity};

use crate::context_chips::display_chip::GitLineChanges;
use crate::context_chips::{git_line_changes_from_chips, ContextChipKind};
use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
use crate::terminal::TerminalView;

/// 页签改名的**落点**结果。
///
/// OMJF-00000（用户反馈「页签手动改的会话名称没持久化」）：此前本函数在
/// 「有 cli_session 但无 session_id」时直接 `return Ok(())` —— 改名只落到 pane 的
/// `custom_title`，而 app 态恢复被硬关（`lib.rs` 的 `should_skip_restore = … || true`），
/// 于是「写了但永不回读」，重启后页签退回目录名，且**全程无任何提示**。
/// 这违反 plan.md R-3「静默失败零容忍（降级必须可见）」：不是失败，也不能报成功。
/// 现在把两种落点区分出来，交给入口如实说给用户。
pub enum TabRenamePersistence {
    /// 已按 session_id 写入会话级持久真源
    /// （`external_cli_session_title_overrides.json`），重启后仍在。
    Durable,
    /// 只改到页签显示位：本 pane 尚无 CLI agent session_id 可作键，
    /// 重启后会退回目录名/会话自动名。
    DisplayOnly,
}

impl TerminalView {
    /// 将用户页签改名同步到当前明确绑定的会话，不按目录猜测其他会话。
    pub fn rename_current_conversation(
        &mut self,
        title: &str,
        ctx: &mut panelui::ViewContext<Self>,
    ) -> Result<TabRenamePersistence, String> {
        let cli_session = CLIAgentSessionsModel::as_ref(ctx).session(self.id());
        if cli_session.is_some() {
            // OMJF-00000：用 `bound_agent_session_id` 单点取 id。插件没装时它也会按
            // cwd + detected_at 下界认领到本 pane 的会话，因此改名能落进
            // `external_cli_session_title_overrides.json` 持久真源，
            // 不再退到 DisplayOnly。带下界也保证不会误改同目录其他 tab 的会话。
            if let Some(session_id) = self.bound_agent_session_id(ctx) {
                crate::ai::blocklist::external_agent_scanner::global_cache()
                    .rename_session(&session_id, title)
                    .map_err(|error| error.to_string())?;
                return Ok(TabRenamePersistence::Durable);
            }
            // 认领不到会话（该 cwd 下本 pane 启动后还没有落盘的会话）时，
            // 只保留页签改名，不误改被选中的旧托管会话。
            // 这是「降级」不是「成功」——交调用方提示（R-3）。
            return Ok(TabRenamePersistence::DisplayOnly);
        }
        let conversation_id = self
            .ai_context_model
            .as_ref(ctx)
            .selected_conversation_id(ctx);
        if let Some(conversation_id) = conversation_id {
            crate::ai::blocklist::BlocklistAIHistoryModel::handle(ctx).update(ctx, |history, ctx| {
                history.rename_conversation(conversation_id, title.to_owned(), ctx);
            });
            return Ok(TabRenamePersistence::Durable);
        }
        // 既无 CLI 会话也无托管会话：没有任何可写持久真源，仅显示位生效。
        Ok(TabRenamePersistence::DisplayOnly)
    }

    /// OMJF-00000：本 pane 绑定的 CLI agent 会话 id —— **单一真源**，
    /// 页签取标题与用户改名持久化都必须走它，避免两处各算一份而漂移。
    ///
    /// 1) 优先插件上报的 `session_context.session_id`（OSC 777 事件链）。
    /// 2) 拿不到时，接上 `detected_at` 这条**已设计、已落字段、但全仓零调用者**的
    ///    能力：在 pane 的 cwd 下，只认 `last_modified` 晚于本会话检测时刻的 JSONL。
    ///    `detected_at` 的文档注释本就写着「用于页签标题的外部会话匹配…
    ///    避免误匹配到启动前的旧会话」，`latest_session_in_directory_since` 的注释
    ///    也写着「用于裸启动的新 agent 会话」——两处都备好了，只是没接。
    ///
    /// 为什么这不是「兜底/猜测」：带 `since` 下界的匹配正是
    /// `ad8102788` 撤掉「目录下最新会话」匹配后留下的**正确形态**——旧写法会让
    /// 同目录多个 tab 共享一个标题，而每个 pane 的 `detected_at` 互不相同，
    /// 各自只会认领自己启动之后落盘的那条会话，不违背那条已定过的产品决策。
    ///
    /// 这一接同时消掉两条降级：新会话不再因为「没装 CLI 插件」而只能显示目录名；
    /// 页签手动改名也不再落到 `DisplayOnly`（能解析出 session_id 就能写持久真源）。
    pub fn bound_agent_session_id(&self, ctx: &AppContext) -> Option<String> {
        let cli_session = CLIAgentSessionsModel::as_ref(ctx).session(self.id())?;

        if let Some(id) = cli_session
            .session_context
            .session_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        {
            return Some(id.to_owned());
        }

        // 无插件事件：用 cwd + detected_at 下界去扫描索引里认领本 pane 的会话。
        let cwd = cli_session
            .session_context
            .cwd
            .as_deref()
            .filter(|cwd| !cwd.trim().is_empty())?;
        // `command_prefix()` 返回 `&'static str`（cli_agent.rs），扫描索引里的
        // `agent_type` 存的就是这个拼法（external_agent_scanner.rs KNOWN_AGENT_NAMES）。
        let agent_type = cli_session.agent.command_prefix();
        let matched = crate::ai::blocklist::external_agent_scanner::global_cache()
            .latest_session_in_directory_since(
                std::path::Path::new(cwd),
                (!agent_type.trim().is_empty()).then_some(agent_type),
                Some(cli_session.detected_at),
            )?;
        (!matched.session_id.trim().is_empty()).then_some(matched.session_id)
    }

    pub fn preferred_tab_title(&self, ctx: &AppContext) -> String {
        // 1) 优先用户显式设置的自定义标题（只有改名流程会写：workspace/view.rs
        //    的 finish_tab_rename / 程序化改名，shell 上报不会覆盖它）。
        // 渲染路径非阻塞：这一帧拿不到 model 锁时**不能**直接跳去目录名兜底——
        // 那样已经定好的会话名会在个别帧闪成目录名，页签看起来就是「名字会变」。
        // 自定义标题读不到就先继续走下面的会话名链，最后才落 shell/目录名兜底。
        let custom_title = match self.model.try_lock() {
            Some(model) => model.custom_title(),
            None => None,
        };
        if let Some(custom_title) = custom_title.filter(|title| !title.trim().is_empty()) {
            return custom_title;
        }
        // model 锁已释放，后续可以安全调用 terminal_title_from_shell

        // 页签标题必须按会话级别隔离：只用本 pane 自己的 CLIAgentSession
        // （以 self.id() 为 key 取），绝不使用全局 selected_conversation，
        // 否则一个窗口切换/新开会话时，其他页签名会被错误地改成别人的会话名。
        if let Some(cli_session) = CLIAgentSessionsModel::as_ref(ctx).session(self.id()) {
            // 优先级：**已定名的会话名（AI 提炼名优先） > 插件上报的原始 prompt**。
            // 原实现把 display_title()（原始 query）排在 session_title_by_id()（总结短标题）
            // 之前，导致总结出的会话名永远压不过原始长 prompt——页签显示的还是用户那句话的
            // 截断，达不到「页签名 = 会话名」的需求。这里调换顺序：先按 session_id 取总结名，
            // 取不到（还没总结完/无 session_id）再退回原始 prompt。
            // OMJF-00000：改用 `bound_agent_session_id` 单点——插件没装时它也会
            // 用 cwd + detected_at 下界认领到本 pane 的会话，标题链因此不再断。
            if let Some(session_id) = self.bound_agent_session_id(ctx) {
                let cache = crate::ai::blocklist::external_agent_scanner::global_cache();
                // session_title_by_id 内部先读会话名稳定真源（分级：提炼名为最终名，
                // 原文截断名为过渡名、只允许被提炼名升级一次），再读每 30s 重扫重建的
                // 索引。名字一旦定过，这里就不再降级到下面的每轮原始 prompt。
                if let Some(title) = cache.session_title_by_id(&session_id) {
                    return title;
                }
            }
            // 兜底：插件事件上报的实时标题（原始 query/summary）
            if let Some(title) = cli_session
                .session_context
                .display_title()
                .filter(|t: &String| !t.trim().is_empty())
            {
                return title;
            }

            // 注意：不再使用「目录下最新会话」来匹配标题。
            // 原因：这会导致同一目录下的多个终端 tab 共享同一个标题（最新会话的），
            // 违背了「每个页签展示会话级别标题」的原则。
            // 如果没有 session_id，直接退回下面的兜底逻辑（目录名/shell 标题）。
        }

        // 兜底：插件未上报 session_id 时（claude 未装 panel 插件），从终端
        // 命令块里解析 `<agent> -r <session_id>` 恢复命令，反查会话标题。
        if let Some(title) = self.title_from_agent_launch_command() {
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
        Some(panel_util::path::user_friendly_path(&raw, home_dir.as_deref()).to_string())
    }

    pub fn terminal_title_from_shell(&self) -> String {
        // 渲染路径非阻塞：拿不到锁就用兜底值，避免卡 UI
        let model = match self.model.try_lock() {
            Some(guard) => guard,
            None => {
                // 锁被后台线程持有，返回 pwd 目录名作为临时标题
                return self
                    .pwd()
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
