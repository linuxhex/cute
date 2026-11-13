//! 数据持久化模块
//!
//! 负责 Agent、Group、Task、Conversation 的 JSON 存储

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use uuid::Uuid;

/// 测试隔离：本线程的数据根目录覆盖（线程本地，避免并行测试互相污染、且不碰真实 ~/.cute-oss）。
/// 必须与 `data_dir()` 共用同一个 static，否则 setter 写了 getter 读不到（曾经的 bug）。
#[cfg(any(test, feature = "test-util"))]
std::thread_local! {
    static TEST_DATA_DIR: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// 数据存储根目录
///
/// 生产走 `cute_core::paths::data_dir()`。为可测试性，允许覆盖（优先级从高到低）：
/// 1. 线程本地 `TEST_DATA_DIR`（单测并行隔离）；2. 环境变量 `CUTE_AGENT_GROUP_DATA_DIR`。
/// 都不设置时行为完全不变。
fn data_dir() -> PathBuf {
    #[cfg(any(test, feature = "test-util"))]
    if let Some(dir) = TEST_DATA_DIR
        .try_with(|t| t.borrow().clone())
        .ok()
        .flatten()
    {
        return dir;
    }
    if let Ok(dir) = std::env::var("CUTE_AGENT_GROUP_DATA_DIR") {
        return PathBuf::from(dir);
    }
    cute_core::paths::data_dir()
}

/// 测试专用：把本线程的数据根目录指向隔离目录（存 agents/agent_groups 等）。
#[cfg(any(test, feature = "test-util"))]
pub fn set_test_data_dir(dir: PathBuf) {
    let _ = TEST_DATA_DIR.try_with(|t| *t.borrow_mut() = Some(dir));
}

/// 本 crate 数据根目录的**对外唯一出口**（A0-1 路径根统一）。
///
/// 之前 app 侧 `group_state_path` 自己又实现了一遍覆盖逻辑（thread-local `TEST_STATE_DIR`
/// + 另一个环境变量 `CUTE_AGENT_GROUP_STATE_DIR`），而侧栏更是直接裸拼
/// `cute_core::paths::data_dir()`——结果是「写档认一套根、列表扫描认另一套根」，
/// 设了覆盖变量时写入的群在右栏永远看不见（S1 的 `.corrupt` 备份同样会隐形）。
/// 现在 app 侧一律经此函数取根，覆盖优先级只有一处定义。
pub fn data_root() -> PathBuf {
    data_dir()
}

/// 用户自建 agent 存档目录：`<数据根>/agents`。
///
/// 与 [`data_root`] 同源，供 UI 侧枚举使用（A0-1）：左栏原先直接拼
/// `cute_core::paths::data_dir()`，于是设了覆盖根时，`AgentStorage::save`
/// 写到隔离根、列表却扫真实根——建出来的 agent 根本不出现。
pub fn agents_dir() -> PathBuf {
    data_dir().join("agents")
}

/// Agent 配置（持久化用）
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentConfig {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub avatar_color: [u8; 4],

    pub model: String,
    pub tools: Vec<String>,
    pub system_prompt: String,
    pub memory_enabled: bool,
    pub memory_limit: usize,
    pub created_at: i64,
    pub updated_at: i64,
}

impl AgentConfig {
    pub fn new(name: String) -> Self {
        let now = chrono::Utc::now().timestamp_millis();
        Self {
            id: Uuid::new_v4().to_string(),
            name,
            description: None,
            avatar_color: [99, 102, 241, 255],
            model: "claude-3-sonnet".to_string(),
            tools: vec![],
            system_prompt: "你是一个有帮助的 AI 助手。".to_string(),
            memory_enabled: true,
            memory_limit: 100,
            created_at: now,
            updated_at: now,
        }
    }
}

/// 项目配置
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectConfig {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub agent_ids: Vec<String>,
    pub rules: Vec<String>,
    pub task_ids: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl ProjectConfig {
    pub fn new(name: String) -> Self {
        let now = chrono::Utc::now().timestamp_millis();
        Self {
            id: Uuid::new_v4().to_string(),
            name,
            description: None,
            agent_ids: vec![],
            rules: vec![],
            task_ids: vec![],
            created_at: now,
            updated_at: now,
        }
    }
}

/// 任务状态
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatusConfig {
    Todo,
    InProgress,
    InReview,
    Done,
    Blocked,
    Cancelled,
}

/// 优先级
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriorityConfig {
    Urgent,
    High,
    Medium,
    Low,
    None,
}

/// 任务配置
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskConfig {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub description: Option<String>,
    pub status: TaskStatusConfig,
    pub priority: PriorityConfig,
    pub assignee_id: Option<String>,
    pub due_date: Option<i64>,
    pub completed_at: Option<i64>,
    pub labels: Vec<String>,
    pub subtasks: Vec<SubtaskConfig>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl TaskConfig {
    pub fn new(project_id: String, title: String) -> Self {
        let now = chrono::Utc::now().timestamp_millis();
        Self {
            id: Uuid::new_v4().to_string(),
            project_id,
            title,
            description: None,
            status: TaskStatusConfig::Todo,
            priority: PriorityConfig::Medium,
            assignee_id: None,
            due_date: None,
            completed_at: None,
            labels: vec![],
            subtasks: vec![],
            created_at: now,
            updated_at: now,
        }
    }
}

/// 子任务
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SubtaskConfig {
    pub id: String,
    pub title: String,
    pub completed: bool,
}

/// 消息发送者
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MessageSenderConfig {
    User,
    Agent { agent_id: String },
    System,
}

/// 消息状态
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatusConfig {
    Sending,
    Sent,
    Delivered,
    Read,
    Failed,
}

/// 消息配置
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MessageConfig {
    pub id: String,
    pub conversation_id: String,
    pub sender: MessageSenderConfig,
    pub content: String,
    pub attachments: Vec<AttachmentConfig>,
    pub status: MessageStatusConfig,
    pub created_at: i64,
}

impl MessageConfig {
    pub fn new(conversation_id: String, sender: MessageSenderConfig, content: String) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            conversation_id,
            sender,
            content,
            attachments: vec![],
            status: MessageStatusConfig::Sending,
            created_at: chrono::Utc::now().timestamp_millis(),
        }
    }
}

/// 附件
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AttachmentConfig {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    pub size: u64,
    pub path: String,
}

/// 会话配置
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConversationConfig {
    pub id: String,
    pub agent_id: String,
    pub title: Option<String>,
    pub messages: Vec<MessageConfig>,
    pub context: HashMap<String, String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl ConversationConfig {
    pub fn new(agent_id: String) -> Self {
        let now = chrono::Utc::now().timestamp_millis();
        Self {
            id: Uuid::new_v4().to_string(),
            agent_id,
            title: None,
            messages: vec![],
            context: HashMap::new(),
            created_at: now,
            updated_at: now,
        }
    }
}

/// 工作群配置
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GroupConfig {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub member_ids: Vec<String>,
    pub task_ids: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl GroupConfig {
    pub fn new(name: String) -> Self {
        let now = chrono::Utc::now().timestamp_millis();
        Self {
            id: Uuid::new_v4().to_string(),
            name,
            description: None,
            member_ids: vec![],
            task_ids: vec![],
            created_at: now,
            updated_at: now,
        }
    }
}

// ============================================================================
// 存储操作
// ============================================================================

/// Agent 存储
pub struct AgentStorage;

impl AgentStorage {
    fn agents_dir() -> PathBuf {
        // 显式限定，避免与同名方法混淆（裸写 agents_dir() 在 impl 内可读性差）。
        // 单一出口：UI 枚举与此处读写必须是同一个根（A0-1）。
        crate::storage::agents_dir()
    }

    pub fn save(agent: &AgentConfig) -> Result<(), String> {
        let dir = Self::agents_dir();
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.json", agent.id));
        let content = serde_json::to_string_pretty(agent).map_err(|e| e.to_string())?;
        fs::write(&path, content).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn load(id: &str) -> Option<AgentConfig> {
        let path = Self::agents_dir().join(format!("{}.json", id));
        let content = fs::read_to_string(&path).ok()?;
        serde_json::from_str(&content).ok()
    }

    pub fn load_all() -> Vec<AgentConfig> {
        let dir = Self::agents_dir();
        if !dir.exists() {
            return vec![];
        }
        let mut agents = vec![];
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("json") {
                    if let Ok(content) = fs::read_to_string(&path) {
                        if let Ok(agent) = serde_json::from_str::<AgentConfig>(&content) {
                            agents.push(agent);
                        }
                    }
                }
            }
        }
        agents.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        agents
    }

    pub fn delete(id: &str) -> Result<(), String> {
        let path = Self::agents_dir().join(format!("{}.json", id));
        if path.exists() {
            fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// 会话存储
pub struct ConversationStorage;

impl ConversationStorage {
    fn conversations_dir(agent_id: &str) -> PathBuf {
        // 从模块级唯一出口派生（此处 Self 是 ConversationStorage，没有 agents_dir）。
        crate::storage::agents_dir().join(agent_id).join("conversations")
    }

    pub fn save(conversation: &ConversationConfig) -> Result<(), String> {
        let dir = Self::conversations_dir(&conversation.agent_id);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.json", conversation.id));
        let content = serde_json::to_string_pretty(conversation).map_err(|e| e.to_string())?;
        fs::write(&path, content).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn load(agent_id: &str, conversation_id: &str) -> Option<ConversationConfig> {
        let path = Self::conversations_dir(agent_id).join(format!("{}.json", conversation_id));
        let content = fs::read_to_string(&path).ok()?;
        serde_json::from_str(&content).ok()
    }

    pub fn load_all(agent_id: &str) -> Vec<ConversationConfig> {
        let dir = Self::conversations_dir(agent_id);
        if !dir.exists() {
            return vec![];
        }
        let mut conversations = vec![];
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("json") {
                    if let Ok(content) = fs::read_to_string(&path) {
                        if let Ok(conv) = serde_json::from_str::<ConversationConfig>(&content) {
                            conversations.push(conv);
                        }
                    }
                }
            }
        }
        conversations.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        conversations
    }

    pub fn delete(agent_id: &str, conversation_id: &str) -> Result<(), String> {
        let path = Self::conversations_dir(agent_id).join(format!("{}.json", conversation_id));
        if path.exists() {
            fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// 工作群存储
pub struct GroupStorage;

impl GroupStorage {
    fn groups_dir() -> PathBuf {
        data_dir().join("agent_groups")
    }

    pub fn save(group: &GroupConfig) -> Result<(), String> {
        let dir = Self::groups_dir();
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.json", group.id));
        let content = serde_json::to_string_pretty(group).map_err(|e| e.to_string())?;
        fs::write(&path, content).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn load(id: &str) -> Option<GroupConfig> {
        let path = Self::groups_dir().join(format!("{}.json", id));
        let content = fs::read_to_string(&path).ok()?;
        serde_json::from_str(&content).ok()
    }

    pub fn load_all() -> Vec<GroupConfig> {
        let dir = Self::groups_dir();
        if !dir.exists() {
            return vec![];
        }
        let mut groups = vec![];
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("json") {
                    if let Ok(content) = fs::read_to_string(&path) {
                        if let Ok(group) = serde_json::from_str::<GroupConfig>(&content) {
                            groups.push(group);
                        }
                    }
                }
            }
        }
        groups.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        groups
    }

    pub fn delete(id: &str) -> Result<(), String> {
        let path = Self::groups_dir().join(format!("{}.json", id));
        if path.exists() {
            fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// 任务存储
pub struct TaskStorage;

impl TaskStorage {
    fn tasks_dir(project_id: &str) -> PathBuf {
        data_dir().join("projects").join(project_id).join("tasks")
    }

    pub fn save(task: &TaskConfig) -> Result<(), String> {
        let dir = Self::tasks_dir(&task.project_id);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.json", task.id));
        let content = serde_json::to_string_pretty(task).map_err(|e| e.to_string())?;
        fs::write(&path, content).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn load(project_id: &str, task_id: &str) -> Option<TaskConfig> {
        let path = Self::tasks_dir(project_id).join(format!("{}.json", task_id));
        let content = fs::read_to_string(&path).ok()?;
        serde_json::from_str(&content).ok()
    }

    pub fn load_all(project_id: &str) -> Vec<TaskConfig> {
        let dir = Self::tasks_dir(project_id);
        if !dir.exists() {
            return vec![];
        }
        let mut tasks = vec![];
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("json") {
                    if let Ok(content) = fs::read_to_string(&path) {
                        if let Ok(task) = serde_json::from_str::<TaskConfig>(&content) {
                            tasks.push(task);
                        }
                    }
                }
            }
        }
        tasks.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        tasks
    }

    pub fn delete(project_id: &str, task_id: &str) -> Result<(), String> {
        let path = Self::tasks_dir(project_id).join(format!("{}.json", task_id));
        if path.exists() {
            fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_roundtrip_persists_and_deletes() {
        let mut agent = AgentConfig::new("__cute_test_agent__".to_string());
        agent.description = Some("roundtrip test".to_string());
        agent.model = "claude".to_string();

        // save
        AgentStorage::save(&agent).expect("save should succeed");

        // load by id
        let loaded = AgentStorage::load(&agent.id).expect("load by id should find it");
        assert_eq!(loaded.name, "__cute_test_agent__");
        assert_eq!(loaded.model, "claude");
        assert_eq!(loaded.description.as_deref(), Some("roundtrip test"));

        // appears in load_all
        let all = AgentStorage::load_all();
        assert!(all.iter().any(|a| a.id == agent.id), "saved agent must appear in load_all");

        // cleanup
        AgentStorage::delete(&agent.id).expect("delete should succeed");
        assert!(AgentStorage::load(&agent.id).is_none(), "deleted agent must be gone");
    }
}
