//! File-level exercise with synthetic task receipts. Pass a new directory as the sole argument.
use std::{fs, io, path::Path};

use panel_agent_group::{
    AgentId, Task, TaskId, TaskStatus,
    dispatch::{DispatchEvent, TaskDispatch},
    tasks_file::{load_tasks_dir, write_task_file},
};
use uuid::Uuid;

fn deliver(
    dir: &Path,
    dispatch: &mut TaskDispatch,
    file_task: &TaskId,
    receipt_task: &TaskId,
    attempt: Uuid,
    session: &str,
    event: DispatchEvent,
) -> io::Result<bool> {
    let loaded = load_tasks_dir(dir);
    assert!(loaded.errors.is_empty());
    let task = &loaded.board.tasks[file_task];
    let mut writes = 0;
    let applied = dispatch.apply(task, receipt_task, attempt, session, event, |next| {
        writes += 1;
        write_task_file(dir, next)
            .map(|_| ())
            .map_err(|e| io::Error::other(e.reason))
    })?;
    assert_eq!(writes, usize::from(applied));
    Ok(applied)
}

fn main() -> io::Result<()> {
    use DispatchEvent::{Accepted, Completed};
    let dir = std::env::args_os()
        .nth(1)
        .ok_or_else(|| io::Error::other("pass a new fixture directory"))?;
    let dir = Path::new(&dir);
    fs::create_dir(dir)?;
    let seed = |title| -> io::Result<_> {
        let mut task = Task::new(title, "fixture body", None).map_err(io::Error::other)?;
        task.assignee = Some(AgentId::from_raw("Claude"));
        let path = write_task_file(dir, &task).map_err(|e| io::Error::other(e.reason))?;
        Ok((task, path))
    };
    let (a, ap) = seed("A")?;
    let (b, bp) = seed("B")?;
    let (_, unclaimed) = seed("unclaimed")?;
    let untouched = fs::read(&unclaimed)?;
    let sa = "claude:session-a";
    let sb = "claude:session-b";
    let mut da = TaskDispatch::new(a.id.clone(), sa.into());
    let mut db = TaskDispatch::new(b.id.clone(), sb.into());
    let (aid, bid) = (da.id(), db.id());
    let previous_attempt = TaskDispatch::new(a.id.clone(), sa.into()).id();
    let original_a = fs::read(&ap)?;
    let original_b = fs::read(&bp)?;
    for (target, receipt, attempt, session, kind) in [
        (&a.id, &a.id, aid, sb, Accepted),
        (&a.id, &a.id, aid, "", Accepted),
        (&a.id, &a.id, bid, sa, Accepted),
        (&a.id, &b.id, aid, sa, Accepted),
        (&b.id, &a.id, aid, sa, Accepted),
        (&a.id, &a.id, aid, sa, Completed),
    ] {
        assert!(!deliver(
            dir, &mut da, target, receipt, attempt, session, kind
        )?);
    }
    assert_eq!(fs::read(&ap)?, original_a);
    assert_eq!(fs::read(&bp)?, original_b);
    let failed = da.apply(&a, &a.id, aid, sa, Accepted, |_| {
        Err::<(), _>("write failed")
    });
    assert_eq!(failed, Err("write failed"));
    assert!(deliver(dir, &mut da, &a.id, &a.id, aid, sa, Accepted)?);
    assert_eq!(fs::read(&bp)?, original_b);
    assert!(deliver(dir, &mut db, &b.id, &b.id, bid, sb, Accepted)?);
    let active_a = fs::read(&ap)?;
    let active_b = fs::read(&bp)?;
    assert!(!deliver(dir, &mut da, &a.id, &a.id, aid, sa, Accepted)?);
    assert!(!deliver(dir, &mut da, &a.id, &a.id, aid, sb, Completed)?);
    assert!(!deliver(
        dir,
        &mut da,
        &a.id,
        &a.id,
        previous_attempt,
        sa,
        Completed
    )?);
    assert_eq!(fs::read(&ap)?, active_a);
    assert!(deliver(dir, &mut da, &a.id, &a.id, aid, sa, Completed)?);
    assert_eq!(fs::read(&bp)?, active_b);
    assert!(deliver(dir, &mut db, &b.id, &b.id, bid, sb, Completed)?);
    let final_a = fs::read(&ap)?;
    assert!(!deliver(dir, &mut da, &a.id, &a.id, aid, sa, Completed)?);
    assert_eq!(fs::read(&ap)?, final_a);
    assert_eq!(fs::read(&unclaimed)?, untouched);
    let loaded = load_tasks_dir(dir);
    assert!(loaded.errors.is_empty());
    for (id, session) in [(&a.id, sa), (&b.id, sb)] {
        let task = &loaded.board.tasks[id];
        assert_eq!(task.status, TaskStatus::Completed);
        assert_eq!(task.session_id.as_deref(), Some(session));
        assert_eq!(task.detail, "fixture body");
    }
    println!(
        "PASS two synthetic Claude receipts, four writes, rejection/replay zero writes, three files reread"
    );
    Ok(())
}
