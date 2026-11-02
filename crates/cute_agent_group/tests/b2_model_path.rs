//! B2 model 接线路径实证：镜像 `AgentGroupModel::close_task` / 入列 observe / 投影透传。
//! app 层 `cargo test -p cute --lib` 当前受无关 mockall/ctor 依赖阻塞，本文件用 crate API
//! 复现 model 已接线的调用序，作为 B2 行为闸证据。

use cute_agent_group::{
    AgentGroup, AgentStatus, ArtifactKind, HandoffIncomplete, TaskArtifact, TaskStatus,
    HANDOFF_MISSING_SUMMARY,
};

fn fresh_group() -> (AgentGroup, String) {
    let mut g = AgentGroup::new("b2-demo".into(), "claude".into(), None, 1);
    let worker_id = g.add_worker("backend".into(), "claude".into(), 2);
    (g, worker_id)
}

/// 镜像 model：`close_task(Completed)` → `try_complete_task(..., [], [], false)`。
#[test]
fn model_path_cli_success_without_artifacts_rejected() {
    let (mut g, worker_id) = fresh_group();
    let task_id = g.dispatch_task(worker_id.clone(), "接线 B2".into(), 10);
    assert!(
        g.active_tasks
            .iter()
            .find(|t| t.id == task_id)
            .unwrap()
            .handoff_enforced
    );
    assert!(
        g.active_tasks
            .iter()
            .find(|t| t.id == task_id)
            .unwrap()
            .dispatch_message_id
            .is_some()
    );

    let rejected = g
        .try_complete_task(&task_id, vec![], &[], false, 20)
        .is_err();
    assert!(rejected);

    // model 再钉 Waiting（crate 已回 Waiting）
    if let Some(m) = g.find_member_by_id_mut(&worker_id) {
        m.set_status(AgentStatus::Waiting, 20);
    }

    let task = g.active_tasks.iter().find(|t| t.id == task_id).unwrap();
    assert_eq!(task.status, TaskStatus::InProgress);
    assert_eq!(
        g.find_member_by_id(&worker_id).unwrap().status,
        AgentStatus::Waiting
    );
    assert!(g
        .messages
        .iter()
        .any(|m| m.content.contains(HANDOFF_MISSING_SUMMARY)));
    assert!(!g.open_blocker_rows(30).is_empty());
    assert!(g
        .task_board_rows(30)
        .iter()
        .any(|r| r.task_id == task_id && r.missing_artifacts));
}

/// 镜像 `close_task_with_handoff(..., override=true)`。
#[test]
fn model_path_override_completes() {
    let (mut g, worker_id) = fresh_group();
    let task_id = g.dispatch_task(worker_id.clone(), "强制收口".into(), 10);
    g.set_task_acceptance(&task_id, vec!["cargo check".into()], 11);
    g.try_complete_task(&task_id, vec![], &[], true, 20)
        .expect("override 应收口");
    assert_eq!(
        g.active_tasks.iter().find(|t| t.id == task_id).unwrap().status,
        TaskStatus::Completed
    );
    assert_eq!(
        g.find_member_by_id(&worker_id).unwrap().status,
        AgentStatus::Done
    );
    assert!(g
        .messages
        .iter()
        .any(|m| m.content.contains("coordinator 强制收口")));
}

/// 镜像入列后 `observe_message_for_blockers`。
#[test]
fn model_path_observe_on_enqueue() {
    let (mut g, worker_id) = fresh_group();
    let msg = cute_agent_group::GroupMessage::agent_message(
        worker_id,
        "[阻塞] 缺 schema 契约".into(),
        "all".into(),
        40,
    );
    g.push_message(msg.clone());
    g.observe_message_for_blockers(&msg);
    assert_eq!(g.open_blocker_rows(50).len(), 1);
}

/// 镜像有产物的 Completed（写入面 B：显式 artifacts）。
#[test]
fn model_path_complete_with_artifact() {
    let (mut g, worker_id) = fresh_group();
    let task_id = g.dispatch_task(worker_id.clone(), "带产物完成".into(), 10);
    let art = TaskArtifact::new(ArtifactKind::Path, "app/src/pane_group/pane/agent_group_model.rs");
    g.try_complete_task(&task_id, vec![art], &[], false, 20)
        .expect("有产物应 Completed");
    assert_eq!(
        g.active_tasks.iter().find(|t| t.id == task_id).unwrap().status,
        TaskStatus::Completed
    );
    // 确认 Err 类型仍可匹配（门禁未静默吞）
    let (mut g2, w2) = fresh_group();
    let t2 = g2.dispatch_task(w2, "再拒一次".into(), 1);
    assert!(matches!(
        g2.try_complete_task(&t2, vec![], &[], false, 2),
        Err(HandoffIncomplete::MissingArtifacts)
    ));
}
