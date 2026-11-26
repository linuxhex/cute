//! Agent router for intelligent message routing to specialized agents.

use super::models::{AgentType, BotMessage};

/// Routes messages to the most appropriate agent based on content analysis
pub struct AgentRouter;

impl AgentRouter {
    pub fn new() -> Self {
        Self
    }

    /// Route a message to the appropriate agent
    ///
    /// Uses simple keyword matching (in production, this could use ML/NLP)
    pub fn route_message(&self, message: &BotMessage, current_agent: &str) -> AgentType {
        // If user explicitly switched agent, respect that
        if let Some(agent) = self.detect_explicit_agent_switch(&message.text) {
            return agent;
        }

        // Analyze message content for routing hints
        let text_lower = message.text.to_lowercase();

        // Code-related keywords
        if self.is_code_related(&text_lower) {
            return AgentType::Coder;
        }

        // Security/review related
        if self.is_security_related(&text_lower) {
            return AgentType::Reviewer;
        }

        // Command execution
        if self.is_command_execution(&text_lower) {
            return AgentType::Terminal;
        }

        // Research/information gathering
        if self.is_research_related(&text_lower) {
            return AgentType::Research;
        }

        // Default to current agent or default
        AgentType::from_name(current_agent).unwrap_or(AgentType::Default)
    }

    /// Detect explicit agent switch commands in natural language
    fn detect_explicit_agent_switch(&self, text: &str) -> Option<AgentType> {
        let text_lower = text.to_lowercase();

        // Patterns like "use coder", "switch to reviewer", etc.
        let patterns: [(&str, Option<&str>); 3] =
            [("use", None), ("switch to", None), ("change to", None)];

        for (pattern, _) in &patterns {
            if let Some(pos) = text_lower.find(pattern) {
                let after_pattern = &text_lower[pos + pattern.len()..].trim_start();

                for agent_type in &[
                    AgentType::Coder,
                    AgentType::Reviewer,
                    AgentType::Terminal,
                    AgentType::Research,
                    AgentType::Default,
                ] {
                    if after_pattern.starts_with(agent_type.name()) {
                        return Some(agent_type.clone());
                    }
                }
            }
        }

        None
    }

    fn is_code_related(&self, text: &str) -> bool {
        let code_keywords = [
            "code",
            "program",
            "function",
            "class",
            "variable",
            "debug",
            "compile",
            "build",
            "test",
            "refactor",
            "implement",
            "algorithm",
            "python",
            "javascript",
            "rust",
            "java",
            "typescript",
            "react",
            "api",
            "endpoint",
            "database",
            "query",
            "sql",
        ];

        code_keywords.iter().any(|&keyword| text.contains(keyword))
    }

    fn is_security_related(&self, text: &str) -> bool {
        let security_keywords = [
            "security",
            "vulnerability",
            "exploit",
            "attack",
            "threat",
            "review",
            "audit",
            "scan",
            "safe",
            "risk",
            "cve",
            "authentication",
            "authorization",
            "encryption",
        ];

        security_keywords
            .iter()
            .any(|&keyword| text.contains(keyword))
    }

    fn is_command_execution(&self, text: &str) -> bool {
        let command_keywords = [
            "run command",
            "execute",
            "terminal",
            "shell",
            "script",
            "deploy",
            "install",
            "build",
            "docker",
            "kubectl",
        ];

        command_keywords
            .iter()
            .any(|&keyword| text.contains(keyword))
    }

    fn is_research_related(&self, text: &str) -> bool {
        let research_keywords = [
            "research",
            "find",
            "search",
            "look up",
            "what is",
            "how to",
            "compare",
            "analyze",
            "study",
            "investigate",
            "explore",
            "documentation",
            "tutorial",
            "example",
        ];

        research_keywords
            .iter()
            .any(|&keyword| text.contains(keyword))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_code_routing() {
        let router = AgentRouter::new();
        let msg = BotMessage {
            id: "1".to_string(),
            platform: super::super::config::BotPlatform::Telegram,
            chat_id: "test".to_string(),
            is_group: false,
            from_user_id: "user1".to_string(),
            from_username: None,
            text: "How do I implement a binary search tree in Rust?".to_string(),
            timestamp: std::time::SystemTime::now(),
            mentions_bot: false,
            reply_to_message_id: None,
        };

        assert_eq!(router.route_message(&msg, "default"), AgentType::Coder);
    }

    #[test]
    fn test_security_routing() {
        let router = AgentRouter::new();
        let msg = BotMessage {
            id: "2".to_string(),
            platform: super::super::config::BotPlatform::Telegram,
            chat_id: "test".to_string(),
            is_group: false,
            from_user_id: "user1".to_string(),
            from_username: None,
            text: "Can you review this code for security vulnerabilities?".to_string(),
            timestamp: std::time::SystemTime::now(),
            mentions_bot: false,
            reply_to_message_id: None,
        };

        assert_eq!(router.route_message(&msg, "default"), AgentType::Reviewer);
    }
}
