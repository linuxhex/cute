//! Agent Group Harness 集成层
//!
//! # 状态：DEPRECATED（P2，勿接 UI）
//!
//! 当前群聊真跑路径是 `agent_group_view::run_agent_cli`（一次性 `claude -p`）。
//! 本模块的长驻 stdin/stdout 模型尚未接到 View，继续留着会和文档互相误导。
//! 第一阶段统一走 one-shot Runner；本文件仅保留 `Child` / `kill_*` 形状供后续偷师，
//! 在真正需要 session 复用前 **禁止** 再接到 `AgentGroupView`。
//!
//! 原设计负责：
//! 1. 通过本地 CLI 启动 agent（claude/codex/gemini 等）
//! 2. 传递 cwork 技能上下文到 agent
//! 3. 管理 agent 生命周期（spawn/kill/restart）
//! 4. 消息路由（用户 ↔ 协调者 ↔ worker）
#![allow(dead_code)]
#![deprecated(
    note = "P2：AgentGroupHarness 未接 UI；群聊请用 agent_group_view::run_agent_cli / 后续 GroupCliRunner"
)]

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;

use cute_agent_group::{GroupMessage, MessageChannel, MessageSender};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

/// Agent 进程句柄。
struct AgentProcess {
    /// 进程 ID（用于 kill）。
    pid: Option<u32>,
    /// 子进程句柄。
    child: Option<Child>,
    /// Agent 成员 ID。
    member_id: String,
    /// Harness 类型（claude/codex/gemini）。
    harness_type: String,
}

impl AgentProcess {
    fn new(member_id: String, harness_type: String) -> Self {
        Self {
            pid: None,
            child: None,
            member_id,
            harness_type,
        }
    }
}

/// Agent Group Harness 管理器。
/// 管理所有活跃 agent 进程和消息路由。
pub struct AgentGroupHarness {
    /// 群 ID。
    group_id: String,
    /// Agent 进程映射（member_id -> AgentProcess）。
    processes: Arc<Mutex<HashMap<String, AgentProcess>>>,
    /// 消息回调（用于将 agent 输出路由回群聊）。
    message_callback: Arc<Mutex<Option<Box<dyn Fn(GroupMessage) + Send + Sync>>>>,
}

impl AgentGroupHarness {
    /// 创建新的 harness 管理器。
    pub fn new(group_id: String) -> Self {
        Self {
            group_id,
            processes: Arc::new(Mutex::new(HashMap::new())),
            message_callback: Arc::new(Mutex::new(None)),
        }
    }

    /// 设置消息回调。
    pub async fn set_message_callback<F>(&self, callback: F)
    where
        F: Fn(GroupMessage) + Send + Sync + 'static,
    {
        let mut cb = self.message_callback.lock().await;
        *cb = Some(Box::new(callback));
    }

    /// 启动协调者 agent。
    pub async fn spawn_coordinator(
        &self,
        member_id: String,
        harness_type: String,
        skill_context: String,
        work_dir: Option<String>,
    ) -> Result<(), AgentHarnessError> {
        self.spawn_agent(
            member_id,
            harness_type,
            skill_context,
            work_dir,
            "coordinator",
        )
        .await
    }

    /// 启动 worker agent。
    pub async fn spawn_worker(
        &self,
        member_id: String,
        harness_type: String,
        skill_context: String,
        work_dir: Option<String>,
        worker_name: &str,
    ) -> Result<(), AgentHarnessError> {
        self.spawn_agent(
            member_id,
            harness_type,
            skill_context,
            work_dir,
            worker_name,
        )
        .await
    }

    /// 启动 agent 进程。
    async fn spawn_agent(
        &self,
        member_id: String,
        harness_type: String,
        skill_context: String,
        work_dir: Option<String>,
        agent_name: &str,
    ) -> Result<(), AgentHarnessError> {
        // 构建 CLI 命令
        let mut cmd = match harness_type.as_str() {
            "claude" => {
                let mut cmd = Command::new("claude");
                // 传递技能上下文作为系统提示
                cmd.arg("--system-prompt").arg(&skill_context);
                cmd
            }
            "codex" => {
                let mut cmd = Command::new("codex");
                // Codex CLI 参数
                cmd.arg("--context").arg(&skill_context);
                cmd
            }
            "gemini" => {
                let mut cmd = Command::new("gemini");
                // Gemini CLI 参数
                cmd.arg("--prompt").arg(&skill_context);
                cmd
            }
            _ => {
                return Err(AgentHarnessError::UnsupportedHarness(harness_type));
            }
        };

        // 设置工作目录
        if let Some(dir) = work_dir {
            cmd.current_dir(dir);
        }

        // 设置 stdin/stdout/stderr
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        // 启动进程
        let mut child = cmd.spawn().map_err(|e| AgentHarnessError::SpawnFailed {
            harness: harness_type.clone(),
            error: e.to_string(),
        })?;

        let pid = child.id();

        // 保存进程句柄
        {
            let mut processes = self.processes.lock().await;
            let mut proc = AgentProcess::new(member_id.clone(), harness_type.clone());
            proc.pid = pid;
            proc.child = Some(child);
            processes.insert(member_id.clone(), proc);
        }

        // 启动异步任务读取 stdout
        let processes_clone = self.processes.clone();
        let callback_clone = self.message_callback.clone();
        let group_id_clone = self.group_id.clone();
        let member_id_clone = member_id.clone();
        let agent_name_owned = agent_name.to_string();

        tokio::spawn(async move {
            Self::read_agent_output(
                processes_clone,
                callback_clone,
                group_id_clone,
                member_id_clone,
                agent_name_owned,
            )
            .await;
        });

        Ok(())
    }

    /// 异步读取 agent 输出并路由消息。
    async fn read_agent_output(
        processes: Arc<Mutex<HashMap<String, AgentProcess>>>,
        callback: Arc<Mutex<Option<Box<dyn Fn(GroupMessage) + Send + Sync>>>>,
        group_id: String,
        member_id: String,
        agent_name: String,
    ) {
        let stdout = {
            let mut procs = processes.lock().await;
            if let Some(proc) = procs.get_mut(&member_id) {
                if let Some(child) = proc.child.as_mut() {
                    child.stdout.take()
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some(stdout) = stdout {
            let reader = BufReader::new(stdout);
            let mut lines = reader.lines();

            while let Ok(Some(line)) = lines.next_line().await {
                // 将 agent 输出转换为群聊消息
                let msg = GroupMessage {
                    id: uuid::Uuid::new_v4().to_string(),
                    sender: MessageSender::Agent(member_id.clone()),
                    recipient_id: "all".to_string(),
                    content: line,
                    timestamp_ms: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0),
                    message_type: cute_agent_group::MessageType::Chat,
                    image_paths: Vec::new(),
                    is_system: false,
                    seq: 0,
                    channel: MessageChannel::Broadcast,
                };

                // 调用回调路由消息
                let cb = callback.lock().await;
                if let Some(callback_fn) = cb.as_ref() {
                    callback_fn(msg);
                }
            }
        }
    }

    /// 向 agent 发送消息。
    pub async fn send_message_to_agent(
        &self,
        member_id: &str,
        message: &str,
    ) -> Result<(), AgentHarnessError> {
        let mut processes = self.processes.lock().await;
        if let Some(proc) = processes.get_mut(member_id) {
            if let Some(child) = proc.child.as_mut() {
                if let Some(stdin) = child.stdin.as_mut() {
                    use tokio::io::AsyncWriteExt;
                    stdin
                        .write_all(format!("{}\n", message).as_bytes())
                        .await
                        .map_err(|e| AgentHarnessError::SendFailed(e.to_string()))?;
                    return Ok(());
                }
            }
        }
        Err(AgentHarnessError::AgentNotFound(member_id.to_string()))
    }

    /// 停止 agent 进程。
    pub async fn kill_agent(&self, member_id: &str) -> Result<(), AgentHarnessError> {
        let mut processes = self.processes.lock().await;
        if let Some(proc) = processes.remove(member_id) {
            if let Some(mut child) = proc.child {
                let _ = child.kill().await;
            }
            Ok(())
        } else {
            Err(AgentHarnessError::AgentNotFound(member_id.to_string()))
        }
    }

    /// 停止所有 agent 进程。
    pub async fn kill_all(&self) {
        let mut processes = self.processes.lock().await;
        for (_, mut proc) in processes.drain() {
            if let Some(mut child) = proc.child {
                let _ = child.kill().await;
            }
        }
    }

    /// 获取活跃 agent 数量。
    pub async fn active_count(&self) -> usize {
        self.processes.lock().await.len()
    }

    /// 检查 agent 是否活跃。
    pub async fn is_agent_active(&self, member_id: &str) -> bool {
        self.processes.lock().await.contains_key(member_id)
    }
}

/// Agent Harness 错误类型。
#[derive(Debug, thiserror::Error)]
pub enum AgentHarnessError {
    #[error("Unsupported harness type: {0}")]
    UnsupportedHarness(String),

    #[error("Failed to spawn {harness}: {error}")]
    SpawnFailed { harness: String, error: String },

    #[error("Failed to send message: {0}")]
    SendFailed(String),

    #[error("Agent not found: {0}")]
    AgentNotFound(String),

    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn create_harness_manager() {
        let harness = AgentGroupHarness::new("test-group".to_string());
        assert_eq!(harness.active_count().await, 0);
    }

    #[tokio::test]
    async fn set_message_callback() {
        let harness = AgentGroupHarness::new("test-group".to_string());
        harness
            .set_message_callback(|msg| {
                println!("Received: {}", msg.content);
            })
            .await;
        // Callback should be set (no easy way to verify without calling it)
    }
}
