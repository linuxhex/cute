//! 创建群模态框的数据结构

use std::collections::HashSet;

/// 可用的 Agent 选项
#[derive(Clone, Debug)]
pub struct AgentOption {
    pub id: String,
    pub name: String,
    pub harness_type: String,
}

/// 创建群表单数据
#[derive(Clone, Debug)]
pub struct CreateGroupFormData {
    pub group_name: String,
    pub selected_agents: HashSet<String>,
}

impl CreateGroupFormData {
    pub fn new() -> Self {
        Self {
            group_name: String::new(),
            selected_agents: HashSet::new(),
        }
    }

    pub fn can_create(&self) -> bool {
        !self.group_name.trim().is_empty() && !self.selected_agents.is_empty()
    }
}
