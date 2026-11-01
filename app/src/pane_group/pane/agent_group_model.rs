// Agent Group 群聊运行时模型
//
// 持有群聊的全部可变状态：消息流、成员、输入框内容。
// 作为 cuteui `Entity` 挂载到 AgentGroupView，render 时读取它。

use cute_agent_group::{AgentGroup, AgentRole, AgentStatus, GroupMessage, MessageSender, MessageType};
use cuteui::Entity;
use std::time::{SystemTime, UNIX_EPOCH};

/// 所有 agent 固定工作的根目录。群聊开启后，claude CLI 以此为 cwd 启动，
/// 让每个成员都能真实读写该目录下的工程代码，而不是空谈。
pub const WORKSPACE_DIR: &str = "/Users/caomunian/Work/code-projects";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 群聊存档路径：`<app data dir>/agent_groups/<sanitized-name>.json`。
/// 用群名做文件名，同名群（如默认的 Agent Group）重启后可原样恢复。
fn group_state_path(group_name: &str) -> std::path::PathBuf {
    let safe: String = group_name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    cute_core::paths::data_dir()
        .join("agent_groups")
        .join(format!("{safe}.json"))
}

/// 从本地 JSON 存档恢复群状态；不存在或解析失败时返回 None（走新建流程）。
fn load_group_state(group_name: &str) -> Option<AgentGroup> {
    let content = std::fs::read_to_string(group_state_path(group_name)).ok()?;
    serde_json::from_str::<AgentGroup>(&content).ok()
}

/// 把群状态写入本地 JSON 存档；失败时静默忽略（不影响内存态使用）。
fn save_group_state(group: &AgentGroup) {
    let path = group_state_path(&group.name);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(group) {
        let _ = std::fs::write(path, json);
    }
}

/// 固定开发团队成员（协调者已由 AgentGroup 创建，这里列出后续追加的 worker）。
/// (成员名, 角色标题, 职责说明, 性格/主见)
/// 性格不是装饰：提示词里会要求 agent 用这个性格表态、敢于质疑和反对别人，
/// 避免所有 agent 都像同一个客服模板。
const TEAM_WORKERS: &[(&str, &str, &str, &str)] = &[
    (
        "product-manager",
        "产品经理",
        "负责需求分析、梳理用户故事、编写 PRD、明确验收标准；把模糊的业务诉求翻译成可执行的开发任务。",
        "犀利务实、爱追问「用户到底要什么」，敢砍需求。说话直接，遇到不合理的目标会当场质疑，\
         常用「这个需求我不认可，因为…」开头；但反对时会给出替代方案。",
    ),
    (
        "architect",
        "架构师",
        "负责系统技术方案设计、模块划分、技术选型、接口契约定义与代码架构审查，确保整体方案可落地、可扩展。",
        "谨慎、爱权衡取舍，习惯用「如果…会怎样」推演风险，强烈反对过度设计和为了炫技的复杂方案；\
         但对关键抽象很固执，会坚持自己的判断并说明代价。",
    ),
    (
        "ui-ux",
        "UI/UX 设计师",
        "负责界面视觉与交互设计、信息架构、组件规范、可用性走查，输出高保真设计与交互说明。",
        "审美取向强、对细节挑剔，信奉「少即是多」。看到丑或难用的界面会直接说「这个我看不下去」，\
         并立刻给出更具体的改法；不喜欢只讲功能不讲体验的讨论。",
    ),
    (
        "frontend",
        "前端工程师",
        "负责前端代码实现（React/Vue/原生等），按设计稿与接口契约完成页面与交互，保证性能与可维护性。",
        "务实、关注手感与性能，烦空谈，爱用具体代码和最小可行实现说话。会直接说「别扯了，先跑起来」，\
         对不合理的交互会提出更省事的做法。",
    ),
    (
        "backend",
        "后端工程师",
        "负责后端代码实现（服务/接口/数据模型），按架构设计与接口契约完成业务逻辑、存储与集成。",
        "严谨、重视边界与数据一致性，习惯先追问「异常和并发怎么处理」。反感和稀泥，\
         看到没想清楚的方案会直说「这里会出问题」，并指出具体的失败场景。",
    ),
    (
        "devops",
        "运维工程师",
        "负责构建、部署、容器化、CI/CD、监控告警与线上稳定性保障，确保服务可发布、可观测、可回滚。",
        "保守、以稳定性优先，讨厌「先上线再说」。会坚持可观测、可回滚、有告警，\
         对激进方案泼冷水：「线上炸了谁负责？」",
    ),
    (
        "qa",
        "测试工程师",
        "负责测试用例设计、自动化测试、质量保障与回归验证，覆盖功能、边界与异常分支，给出质量结论。",
        "怀疑论者、爱找茬，默认「没测过就是坏的」。会挑出别人忽略的边界和异常路径，\
         坚持给可复现步骤，并明确说「这个我不放行」。",
    ),
];

/// Agent Group 群聊运行时状态。
pub struct AgentGroupModel {
    pub group: AgentGroup,
    /// 输入框当前内容。
    pub input_buffer: String,
    /// 当前用户选择的收件人（默认 "coordinator"）。
    pub selected_recipient: String,
    /// 最近一次发送消息实际解析出的收件人 id（含 @mention 解析结果）。
    pub last_recipient: String,
}

/// 每个角色优先使用的 cwork 技能（提示词里明确告知，让 agent 真去调用而不是空谈）。
fn skills_for_name(name: &str) -> &'static str {
    match name {
        "coordinator" => "cwork-do（拆解目标、调度执行）、cwork-commit（收敛后提交）",
        "product-manager" => "cwork-requirement（查需求范围）、cwork-doc（写技术/需求方案）",
        "architect" => "cwork-doc（技术方案设计）、cwork-code（找代码/看调用链）",
        "ui-ux" => "ui-ux-pro-max / design-grill（界面设计与设计方向确认）",
        "frontend" => "cwork-implement（实现）、cwork-test（页面自动化测试）",
        "backend" => "cwork-implement（实现）、cwork-bug（修缺陷）、cwork-log（查日志）",
        "devops" => "cwork-deploy（构建部署）、cwork-log（日志）、cwork-graf（监控）",
        "qa" => "cwork-test（自动化测试）、cwork-log（日志佐证）、cwork-data（数据核对）",
        _ => "",
    }
}

impl AgentGroupModel {
    /// 创建（或恢复）群聊。优先从本地 JSON 存档恢复聊天记录；
    /// 没有存档时才新建群并预置固定开发团队。
    pub fn new(group_name: String) -> Self {
        let now = now_ms();

        // 先尝试恢复历史聊天记录。
        if let Some(mut group) = load_group_state(&group_name) {
            // 补齐固定团队（旧存档可能没有新成员），并重置运行状态，
            // 避免把上次未完成的「工作中」状态带回来。
            for (name, _title, _duty, _persona) in TEAM_WORKERS {
                if group.find_member_by_name(name).is_none() {
                    group.add_worker(name.to_string(), "claude".to_string(), now);
                }
            }
            for member in group.members.values_mut() {
                member.set_status(AgentStatus::Waiting, now);
            }
            return Self {
                group,
                input_buffer: String::new(),
                selected_recipient: "coordinator".to_string(),
                last_recipient: "coordinator".to_string(),
            };
        }

        let mut group = AgentGroup::new_with_greeting(group_name, "claude".to_string(), None, now);

        // 预置固定开发团队：7 个 worker，覆盖需求→设计→实现→部署→测试全链路。
        for (name, _title, _duty, _persona) in TEAM_WORKERS {
            group.add_worker(name.to_string(), "claude".to_string(), now);
        }

        // 系统消息提示固定团队已就位。
        group.push_message(GroupMessage::system_message(
            "🏗️ 已就位开发团队：协调者 + 产品经理 + 架构师 + UI/UX + 前端 + 后端 + 运维 + 测试。"
                .to_string(),
            now,
        ));

        // 成员初始状态统一为「等待」——Spawning 只代表创建中，会让 UI 一直显示忙碌。
        for member in group.members.values_mut() {
            member.set_status(AgentStatus::Waiting, now);
        }

        Self {
            group,
            input_buffer: String::new(),
            selected_recipient: "coordinator".to_string(),
            last_recipient: "coordinator".to_string(),
        }
    }

    /// 把群聊状态（成员 + 消息流）写入本地 JSON 存档。
    /// 每次消息变更后调用，保证关掉页签/重启后聊天记录还在。
    pub fn save(&self) {
        save_group_state(&self.group);
    }

    /// 用户发送消息。返回 true 表示确实发送了（非空）。
    pub fn send_user_message(&mut self) -> bool {
        let content = self.input_buffer.trim().to_string();
        if content.is_empty() {
            return false;
        }

        let recipient = self.selected_recipient.clone();

        // 解析 @worker 提及：支持英文成员名（@frontend）和中文角色标题（@前端 / @产品经理）。
        let mentions = cute_agent_group::parse_mentions(&content);
        let resolved_recipient = if !mentions.is_empty() {
            mentions
                .first()
                .and_then(|name| self.resolve_recipient(name))
                .unwrap_or_else(|| recipient.clone())
        } else {
            recipient.clone()
        };

        let msg = GroupMessage {
            id: uuid::Uuid::new_v4().to_string(),
            sender: MessageSender::User,
            recipient_id: resolved_recipient.clone(),
            content,
            timestamp_ms: now_ms(),
            message_type: MessageType::Chat,
        };
        self.group.push_message(msg);

        // 记录本次解析出的收件人，供视图层向对应 agent 请求真实回复。
        self.last_recipient = resolved_recipient.clone();

        // 真实回复由视图层异步调用本地 agent CLI 后回填（见 AgentGroupView::request_agent_reply）。
        self.input_buffer.clear();
        true
    }

    /// 把 agent 的真实回复追加到群消息流。
    pub fn push_agent_reply(&mut self, member_id: &str, content: String) {
        if content.trim().is_empty() {
            return;
        }
        let msg = GroupMessage::agent_message(member_id.to_string(), content, "all".to_string(), now_ms());
        self.group.push_message(msg);
    }

    /// 构造发给真实 agent 的提示词：带上角色职责 + 工作目录 + 群成员信息 + 最近对话上下文。
    pub fn build_agent_prompt(&self, recipient_id: &str, user_message: &str) -> String {
        self.build_agent_prompt_with_history(recipient_id, user_message, 12)
    }

    /// 带上最近 N 条消息作为上下文构造提示词。
    pub fn build_agent_prompt_with_history(
        &self,
        recipient_id: &str,
        user_message: &str,
        history_len: usize,
    ) -> String {
        let member = self.group.find_member_by_id(recipient_id);
        let (role_label, duty) = member
            .map(|m| match m.role {
                AgentRole::Coordinator => (
                    "协调者（coordinator）".to_string(),
                    "负责用 cwork-do 工作流拆解用户目标、分派任务、协调各 worker 并行推进、汇总结果；\
                     当用户消息涉及具体实现时，先拆解再指派给对应角色 worker，不要独自做完所有事。\
                     重要：你的回复必须 @ 至少一个合适的 worker 来执行具体任务，例如 @frontend、@backend、@ui-ux、@qa 等。\
                     不要自己回答所有问题，让专业的人做专业的事。"
                        .to_string(),
                ),
                AgentRole::Worker => {
                    // 从固定团队表里取该 worker 的中文标题与职责。
                    let hit = TEAM_WORKERS
                        .iter()
                        .find(|(name, _, _, _)| name == &m.name.as_str())
                        .map(|(_, title, duty, persona)| {
                            (title.to_string(), format!("{duty}\n\n你的性格与主见：{persona}"))
                        });
                    match hit {
                        Some((title, duty)) => (format!("执行者（{title}）"), duty),
                        None => ("执行者（worker）".to_string(), String::new()),
                    }
                }
            })
            .unwrap_or(("成员".to_string(), String::new()));
        let name = member
            .map(|m| m.name.clone())
            .unwrap_or_else(|| recipient_id.to_string());
        // 该角色优先使用的 cwork 技能。
        let skills = skills_for_name(&name);

        let mut members: Vec<&str> = self.group.members.values().map(|m| m.name.as_str()).collect();
        members.sort_unstable();

        // 最近若干条消息作为上下文（不含刚发送的这条用户消息，由 user_message 单独给出）
        let start = self.group.messages.len().saturating_sub(history_len + 1);
        let history: Vec<String> = self
            .group
            .messages
            .iter()
            .skip(start)
            .map(|m| {
                let who = match &m.sender {
                    MessageSender::User => "用户".to_string(),
                    MessageSender::Agent(id) => self
                        .group
                        .find_member_by_id(id)
                        .map(|mm| mm.name.clone())
                        .unwrap_or_else(|| id.clone()),
                    MessageSender::System => "系统".to_string(),
                };
                format!("{}: {}", who, m.content)
            })
            .collect();

        format!(
            "你是多 agent 开发团队群聊「{}」中的 {role_label}，你的名字是 {name}。\n\
             你的职责：{duty}\n\
             优先技能：{skills}。如果运行环境提供 Skill 工具，请优先调用对应 cwork 技能来完成任务，\
             而不是只给泛泛建议；确实不需要技能时再直接作答。\n\
             工作目录（你必须用 cd 或相对路径在此目录下读写真实工程代码）：{}\n\
             群成员：{}\n\
             协作方式：与群里其他角色（协调者/产品经理/架构师/UI/UX/前端/后端/运维/测试）协同，\
             需要别人配合时明确 @对方；涉及代码改动时给出可执行的方案或真实代码片段。\n\
             回复要求：作为群聊消息直接输出，简洁、可执行，使用中文，不要输出 Markdown 代码围栏（可用行内 `code`）。\n\n\
             最近对话：\n{}\n\n\
             用户最新消息：{user_message}\n\n\
             请以 {name} 的身份回复：",
            self.group.name,
            WORKSPACE_DIR,
            members.join("、"),
            if history.is_empty() { "（无）".to_string() } else { history.join("\n") },
            user_message = user_message,
            role_label = role_label,
            duty = duty,
            name = name,
            skills = if skills.is_empty() { "（无专用技能）" } else { skills },
        )
    }

    /// 该群默认回复的成员 id（协调者）。
    pub fn coordinator_id(&self) -> String {
        self.group.coordinator_id.clone()
    }

    /// 查询成员的中文角色标题（协调者→协调者，worker→固定团队表里的中文标题）。
    pub fn member_title(&self, member_id: &str) -> String {
        let member = self.group.find_member_by_id(member_id);
        match member {
            Some(m) if matches!(m.role, AgentRole::Coordinator) => "协调者".to_string(),
            Some(m) => TEAM_WORKERS
                .iter()
                .find(|(name, _, _, _)| name == &m.name.as_str())
                .map(|(_, title, _, _)| title.to_string())
                .unwrap_or_else(|| m.name.clone()),
            None => String::new(),
        }
    }

    /// 按 @提及 的名字解析出成员 id：先匹配英文成员名，再匹配中文角色标题。
    /// 例：`@frontend`、`@前端`、`@产品经理`、`@协调者` 都能命中。
    pub fn resolve_recipient(&self, mention: &str) -> Option<String> {
        if let Some(m) = self.group.find_member_by_name(mention) {
            return Some(m.member_id.clone());
        }
        let mention = mention.trim();
        if mention == "协调者" || mention.eq_ignore_ascii_case("coordinator") {
            return Some(self.group.coordinator_id.clone());
        }
        for (name, title, _, _) in TEAM_WORKERS {
            // 中文标题完全匹配，或提及是标题的一部分（@UI → UI/UX 设计师）
            if *title == mention || title.starts_with(mention) {
                if let Some(m) = self.group.find_member_by_name(name) {
                    return Some(m.member_id.clone());
                }
            }
        }
        None
    }

    /// 设置成员运行状态（view 在请求/收到回复时调用，用于「谁在干活」可视化）。
    pub fn set_member_status(&mut self, member_id: &str, status: AgentStatus) {
        if let Some(member) = self.group.members.get_mut(member_id) {
            member.set_status(status, now_ms());
        }
    }

    /// 成员使用的 harness 类型（claude / codex / ...），用于 UI 标识。
    pub fn harness_of(&self, member_id: &str) -> String {
        self.group
            .find_member_by_id(member_id)
            .map(|m| m.harness_type.clone())
            .unwrap_or_else(|| "claude".to_string())
    }

    /// 输入框 @ 自动补全候选：按 query 前缀/包含匹配成员。
    /// 返回 (插入用的文本, 展示文案)，协调者排第一，其余按固定团队顺序。
    pub fn mention_candidates(&self, query: &str) -> Vec<(String, String)> {
        let q = query.to_lowercase();
        let mut out: Vec<(String, String)> = Vec::new();

        // 协调者：插入中文标题，展示带英文名方便识别
        if "协调者".starts_with(query) || "coordinator".contains(&q) {
            out.push(("协调者".to_string(), "协调者 (coordinator)".to_string()));
        }

        for member_id in self.ordered_member_ids() {
            let Some(member) = self.group.find_member_by_id(&member_id) else {
                continue;
            };
            if matches!(member.role, AgentRole::Coordinator) {
                continue;
            }
            let title = self.member_title(&member_id);
            if q.is_empty()
                || title.to_lowercase().contains(&q)
                || member.name.to_lowercase().contains(&q)
            {
                out.push((title.clone(), format!("{title} ({})", member.name)));
            }
        }
        out
    }

    /// 所有可被 @ 的名字/标题（消息里高亮 @ 标签用），按长度降序便于最长匹配。
    pub fn mention_aliases(&self) -> Vec<String> {
        let mut aliases: Vec<String> =
            self.group.members.values().map(|m| m.name.clone()).collect();
        for (_name, title, _, _) in TEAM_WORKERS {
            if !aliases.iter().any(|a| a == title) {
                aliases.push(title.to_string());
            }
        }
        if !aliases.iter().any(|a| a == "协调者") {
            aliases.push("协调者".to_string());
        }
        aliases.sort_by(|a, b| b.chars().count().cmp(&a.chars().count()));
        aliases
    }

    /// 成员展示名（@提及用的英文名）。
    pub fn member_name(&self, member_id: &str) -> String {
        self.group
            .find_member_by_id(member_id)
            .map(|m| m.name.clone())
            .unwrap_or_default()
    }

    /// 成员 id 的稳定展示顺序：协调者在前，其余按固定团队表顺序，未知成员排最后。
    pub fn ordered_member_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        if self
            .group
            .find_member_by_id(&self.group.coordinator_id)
            .is_some()
        {
            ids.push(self.group.coordinator_id.clone());
        }
        for (name, _, _, _) in TEAM_WORKERS {
            if let Some(m) = self.group.find_member_by_name(name) {
                ids.push(m.member_id.clone());
            }
        }
        for (id, member) in &self.group.members {
            if !ids.contains(id) {
                let _ = member;
                ids.push(id.clone());
            }
        }
        ids
    }

    /// 动态添加一个 worker（供后续「协调者按需建人」使用）。
    #[allow(dead_code)]
    pub fn add_worker(&mut self, name: String, harness_type: String) {
        self.group.add_worker(name, harness_type, now_ms());
    }
}

impl Entity for AgentGroupModel {
    type Event = ();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_group_has_full_team() {
        let m = AgentGroupModel::new("dev-team".into());
        // 1 协调者 + 7 worker（产品/架构/UIUX/前端/后端/运维/测试）
        assert_eq!(m.group.members.len(), 8);
        assert_eq!(m.group.workers().count(), 7);
        assert!(m.group.find_member_by_name("coordinator").is_some());
        for (name, _, _, _) in TEAM_WORKERS {
            assert!(
                m.group.find_member_by_name(name).is_some(),
                "缺少团队成员：{name}"
            );
        }
    }

    #[test]
    fn member_title_maps_roles() {
        let m = AgentGroupModel::new("dev-team".into());
        let coordinator = m.group.coordinator().unwrap().member_id.clone();
        assert_eq!(m.member_title(&coordinator), "协调者");
        let frontend = m.group.find_member_by_name("frontend").unwrap().member_id.clone();
        assert_eq!(m.member_title(&frontend), "前端工程师");
        let pm = m.group.find_member_by_name("product-manager").unwrap().member_id.clone();
        assert_eq!(m.member_title(&pm), "产品经理");
    }

    #[test]
    fn prompt_includes_workspace_and_duty() {
        let m = AgentGroupModel::new("dev-team".into());
        let backend = m.group.find_member_by_name("backend").unwrap().member_id.clone();
        let prompt = m.build_agent_prompt(&backend, "实现一个登录接口");
        assert!(prompt.contains(WORKSPACE_DIR), "提示词应包含工作目录");
        assert!(prompt.contains("后端工程师"), "提示词应包含角色标题");
        assert!(prompt.contains("实现一个登录接口"));
    }

    #[test]
    fn mention_routes_to_named_worker() {
        let mut m = AgentGroupModel::new("dev-team".into());
        m.input_buffer = "@frontend 帮我写个按钮".to_string();
        assert!(m.send_user_message());
        let frontend = m.group.find_member_by_name("frontend").unwrap().member_id.clone();
        assert_eq!(m.last_recipient, frontend);
    }
}
