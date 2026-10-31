#!/bin/bash
# Agent Group Chat 功能演示脚本

set -e

echo "========================================="
echo "Agent Group Chat 功能演示"
echo "========================================="
echo ""

# 1. 运行单元测试
echo "1. 运行 cute_agent_group 单元测试..."
cargo test --package cute_agent_group --lib 2>&1 | grep -E "test result:|running"
echo ""

# 2. 检查编译
echo "2. 检查完整项目编译..."
cargo check --package cute 2>&1 | grep -E "Finished|error"
echo ""

# 3. 显示实现的功能
echo "3. 已实现的功能："
echo "   ✅ AgentGroup 数据模型（协调者 + worker）"
echo "   ✅ 消息系统（用户/Agent/系统消息）"
echo "   ✅ 任务管理（分派/状态更新/完成）"
echo "   ✅ cwork 技能集成（默认 15+ 技能）"
echo "   ✅ Harness 集成层（claude/codex/gemini CLI）"
echo "   ✅ Agent 生命周期管理（spawn/kill）"
echo "   ✅ 消息路由（异步读取 agent 输出）"
echo "   ✅ UI 入口（T 按钮）"
echo "   ✅ Pane 系统（AgentGroupPane）"
echo "   ✅ 持久化骨架（SQLite）"
echo ""

# 4. 显示代码统计
echo "4. 代码统计："
echo "   - cute_agent_group crate: $(find crates/cute_agent_group/src -name '*.rs' | wc -l) 个文件"
echo "   - agent_group_harness: $(wc -l < app/src/ai/agent_sdk/agent_group_harness.rs) 行代码"
echo "   - 单元测试: 7 个测试用例"
echo ""

# 5. 显示 git 提交
echo "5. 最近的 Git 提交："
git log --oneline --since="2024-01-01" | head -10
echo ""

echo "========================================="
echo "演示完成！"
echo "========================================="
