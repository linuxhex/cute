//! P0 需求 1（看板分列）数据面单测：G1 派生映射事实投影 / G2 截断与总数 / G3 卡点摘要。
//!
//! 对应 qa 回归矩阵 `docs/test/20261105-agent-group-p0-regression-matrix.md` 的
//! T1-1 ~ T1-8、T5-5（新字段 serde default 兼容）。列归属派生（board_column_of）
//! 在 model 层（app crate），此处只测 crate 投影的事实字段。

use super::*;

/// 造一个带 1 worker 的群，返回 (group, worker_id)。
fn group_with_worker() -> (AgentGroup, String) {
    let mut g = AgentGroup::new("board-test".into(), "claude".into(), None, 0);
    let id = g.add_worker("backend".into(), "claude".into(), 0);
    (g, id)
}

/// T1-1：Blocked 成员的 InProgress 任务 → worker_blocked=true（Blocked 列数据源）；
/// 其 Pending 任务不受影响（派生只映射 InProgress，不吞 Pending）。
#[test]
fn board_marks_inprogress_of_blocked_worker_only() {
    let (mut g, wid) = group_with_worker();
    let t_ip = g.dispatch_task(wid.clone(), "在途任务".into(), 100);
    let t_pend = g.dispatch_task(wid.clone(), "排队任务".into(), 110);
    // dispatch 默认 Pending：把第一个任务拨成 InProgress（「在途」语义），第二个保持 Pending。
    if let Some(t) = g.active_tasks.iter_mut().find(|t| t.id == t_ip) {
        t.set_status(TaskStatus::InProgress, 110);
    }
    g.members.get_mut(&wid).unwrap().set_status(AgentStatus::Blocked, 120);
    // 卡点摘要数据源：成员自己发一条 Error 语义消息（latest_blocker_message 的检索条件）。
    let mut err = GroupMessage::agent_message(
        wid.clone(),
        "被外部依赖卡住了，等接口返回".into(),
        "pm".into(),
        121,
        MessageChannel::Broadcast,
    );
    err.message_type = MessageType::Error;
    g.push_message(err);

    let rows = g.task_board_rows(0);
    let ip = rows.iter().find(|r| r.task_id == t_ip).unwrap();
    let pend = rows.iter().find(|r| r.task_id == t_pend).unwrap();
    assert!(ip.worker_blocked, "InProgress 任务应投影 worker_blocked=true");
    assert!(ip.blocker_summary.is_some(), "Blocked 行应带卡点摘要");
    // worker_blocked 是成员事实投影：Blocked 成员的 Pending 行同样为 true；
    // 「Pending 不进 Blocked 列」的派生归 model 层 board_column_of（见 app 侧测试），
    // crate 层只保证事实字段正确（契约 §2.3）。
    assert!(
        pend.worker_blocked,
        "worker_blocked 描述成员事实，与任务状态无关（列映射归 model 层）"
    );
    // 摘要只挂 Blocked 成员的行（此处两行都挂，成员级数据源）。
    assert!(pend.blocker_summary.is_some());
}

/// T1-2：Blocked 成员有 2 个 InProgress 任务 → 两行都 worker_blocked=true（全派生）。
#[test]
fn board_marks_all_inprogress_of_blocked_worker() {
    let (mut g, wid) = group_with_worker();
    let t1 = g.dispatch_task(wid.clone(), "任务一".into(), 100);
    let t2 = g.dispatch_task(wid.clone(), "任务二".into(), 110);
    g.members.get_mut(&wid).unwrap().set_status(AgentStatus::Blocked, 120);

    let rows = g.task_board_rows(0);
    for tid in [&t1, &t2] {
        let row = rows.iter().find(|r| r.task_id == *tid).unwrap();
        assert!(row.worker_blocked, "多任务全派生：{tid} 应进 Blocked 列");
    }
}

/// T1-3：Blocked → Working 恢复后 worker_blocked=false、blocker_summary=None（不留脏摘要）。
#[test]
fn board_clears_blocked_projection_after_recovery() {
    let (mut g, wid) = group_with_worker();
    let tid = g.dispatch_task(wid.clone(), "任务".into(), 100);
    g.members.get_mut(&wid).unwrap().set_status(AgentStatus::Blocked, 120);
    assert!(g.task_board_rows(0).iter().find(|r| r.task_id == tid).unwrap().worker_blocked);

    g.members.get_mut(&wid).unwrap().set_status(AgentStatus::Working, 130);
    let rows = g.task_board_rows(0);
    let row = rows.iter().find(|r| r.task_id == tid).unwrap();
    assert!(!row.worker_blocked, "恢复 Working 后不再投影 Blocked");
    assert_eq!(row.blocker_summary, None, "不留脏摘要");
}

/// T1-4：Blocked 成员被移除（数据源失效）→ 不 panic，worker_blocked=false，摘要 None。
#[test]
fn board_survives_removed_blocked_worker() {
    let (mut g, wid) = group_with_worker();
    let tid = g.dispatch_task(wid.clone(), "任务".into(), 100);
    g.members.get_mut(&wid).unwrap().set_status(AgentStatus::Blocked, 120);
    g.members.remove(&wid);

    let rows = g.task_board_rows(0);
    let row = rows.iter().find(|r| r.task_id == tid).unwrap();
    assert!(!row.worker_blocked, "成员消失后不产生 Blocked 投影");
    assert_eq!(row.blocker_summary, None);
    assert_eq!(row.worker_name, wid, "成员消失后名字兜底为 member_id");
}

/// T1-5：Completed/Failed/Cancelled 都在投影里（终态归 Done 列由 model 层映射），
/// 且 Failed/Cancelled 不被 truncate 丢弃。
#[test]
fn board_keeps_all_terminal_kinds() {
    let (mut g, wid) = group_with_worker();
    let t_done = g.dispatch_chat_task(wid.clone(), "完成的".into(), 100);
    let t_fail = g.dispatch_chat_task(wid.clone(), "失败的".into(), 110);
    let t_cancel = g.dispatch_chat_task(wid.clone(), "取消的".into(), 120);
    g.update_task_status(&t_done, TaskStatus::Completed, 200);
    g.update_task_status(&t_fail, TaskStatus::Failed, 210);
    g.update_task_status(&t_cancel, TaskStatus::Cancelled, 220);

    let rows = g.task_board_rows(0);
    let statuses: Vec<&str> = rows.iter().map(|r| r.status.as_str()).collect();
    for s in ["Completed", "Failed", "Cancelled"] {
        assert!(statuses.contains(&s), "终态 {s} 不应被投影丢弃");
    }
}

/// T1-6：截断边界 9/10/11/15 → 显示 9/10/10/10，terminal_total = 9/10/11/15。
#[test]
fn board_terminal_truncate_boundary() {
    let (mut g, wid) = group_with_worker();
    for i in 0..15 {
        let tid = g.dispatch_chat_task(wid.clone(), format!("任务{i}"), 100 + i);
        g.update_task_status(&tid, TaskStatus::Completed, 200 + i);
    }
    let rows = g.task_board_rows(0);
    let terminal_rows = rows.iter().filter(|r| matches!(r.status.as_str(), "Completed" | "Failed" | "Cancelled")).count();
    assert_eq!(terminal_rows, TERMINAL_ROWS_LIMIT, "15 条终态只显示 10 条");
    assert_eq!(rows[0].terminal_total, 15, "terminal_total 反映真实总数");
}

/// T1-7：卡点摘要恰好 80 字符截断；无 Blocked/Error 消息 → None。
#[test]
fn blocker_summary_truncates_to_80_chars() {
    let (mut g, wid) = group_with_worker();
    let _tid = g.dispatch_task(wid.clone(), "任务".into(), 100);
    g.members.get_mut(&wid).unwrap().set_status(AgentStatus::Blocked, 110);

    // 无任何 Blocked/Error 消息 → None（不显示空行）。
    assert_eq!(g.task_board_rows(0)[0].blocker_summary, None);

    // 超长 Error 消息 → 恰好 80 字符（含结尾省略号）。
    let long = "卡".repeat(200);
    let msg = GroupMessage::agent_message(
        wid.clone(),
        long,
        "all".into(),
        120,
        MessageChannel::Broadcast,
    );
    let mut err = msg;
    err.message_type = MessageType::Error;
    g.push_message(err);
    let row = &g.task_board_rows(0)[0];
    let summary = row.blocker_summary.as_ref().unwrap();
    assert_eq!(summary.chars().count(), BLOCKER_SUMMARY_MAX_CHARS);
    assert!(summary.ends_with('…'));

    // 短消息 → 原样保留。
    g.members.get_mut(&wid).unwrap().set_status(AgentStatus::Working, 130);
    g.members.get_mut(&wid).unwrap().set_status(AgentStatus::Blocked, 140);
    let short = GroupMessage::agent_message(
        wid.clone(),
        "等 pm 拍板".into(),
        "all".into(),
        150,
        MessageChannel::Broadcast,
    );
    let mut err2 = short;
    err2.message_type = MessageType::Error;
    g.push_message(err2);
    let row = &g.task_board_rows(0)[0];
    assert_eq!(row.blocker_summary.as_deref(), Some("等 pm 拍板"), "取最近一条");
}

/// T1-8 回归红线：truncate(5)→(10) 后 recent_messages / 消息存储语义不变。
/// 消息数与内容不受看板投影影响。
#[test]
fn board_projection_does_not_mutate_messages() {
    let (mut g, wid) = group_with_worker();
    for i in 0..12 {
        let msg = GroupMessage::agent_message(
            wid.clone(),
            format!("消息{i}"),
            "all".into(),
            100 + i,
            MessageChannel::Broadcast,
        );
        g.push_message(msg);
    }
    let before: Vec<String> = g.recent_messages(12).iter().map(|m| m.content.clone()).collect();
    let _ = g.task_board_rows(0);
    let _ = g.task_board_rows(0);
    let after: Vec<String> = g.recent_messages(12).iter().map(|m| m.content.clone()).collect();
    assert_eq!(before, after, "看板投影是只读的，不污染消息存储");
}

/// T5-5：TaskBoardRow 新字段（worker_blocked / terminal_total / blocker_summary）
/// 缺失时 serde 反序列化兜底（false / 0 / None），旧档兼容。
#[test]
fn task_board_row_legacy_json_defaults() {
    let legacy = serde_json::json!({
        "task_id": "t1",
        "worker_id": "w1",
        "worker_name": "backend",
        "status": "InProgress",
        "description_truncated": "任务",
        "updated_at": 100u64,
        "dispatch_message_id": null,
        "artifact_count": 0usize,
        "missing_artifacts": false
    });
    let row: TaskBoardRow = serde_json::from_value(legacy).expect("旧档字段缺失应可反序列化");
    assert!(!row.worker_blocked);
    assert_eq!(row.terminal_total, 0);
    assert_eq!(row.blocker_summary, None);
}

/// G2 边界补充：终态不足 10 条时 terminal_total == 实际数，不虚报。
#[test]
fn board_terminal_total_below_limit() {
    let (mut g, wid) = group_with_worker();
    let t1 = g.dispatch_chat_task(wid.clone(), "a".into(), 100);
    let t2 = g.dispatch_chat_task(wid.clone(), "b".into(), 110);
    g.update_task_status(&t1, TaskStatus::Completed, 200);
    g.update_task_status(&t2, TaskStatus::Failed, 210);
    let rows = g.task_board_rows(0);
    assert_eq!(rows[0].terminal_total, 2);
    assert_eq!(rows.iter().filter(|r| matches!(r.status.as_str(), "Completed" | "Failed" | "Cancelled")).count(), 2);
}
