//! A single live dispatch. Its owner must serialize task edits, pass a freshly read task,
//! and drop the previous dispatch on replacement. A process restart requires a new handshake.
use crate::{Task, TaskId, TaskStatus};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchEvent {
    Accepted,
    Completed,
}

/// Preparing delivery does not change the task. The session is a stable, source-qualified ID.
#[derive(Debug)]
pub struct TaskDispatch {
    id: Uuid,
    task_id: TaskId,
    target_session: String,
    last_event: Option<DispatchEvent>,
}

impl TaskDispatch {
    pub fn new(task_id: TaskId, target_session: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            task_id,
            target_session,
            last_event: None,
        }
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    /// Apply a task-scoped receipt from the observed execution session. The caller routes by
    /// the receipt's task ID. Only a successful write consumes the transition, allowing retries.
    pub fn apply<E>(
        &mut self,
        task: &Task,
        receipt_task_id: &TaskId,
        dispatch_id: Uuid,
        actual_session: &str,
        event: DispatchEvent,
        persist: impl FnOnce(&Task) -> Result<(), E>,
    ) -> Result<bool, E> {
        if receipt_task_id != &self.task_id
            || task.id != self.task_id
            || dispatch_id != self.id
            || actual_session.trim().is_empty()
            || actual_session != self.target_session
        {
            return Ok(false);
        }
        let status = match (
            self.last_event,
            event,
            task.status,
            task.session_id.as_deref(),
        ) {
            (None, DispatchEvent::Accepted, TaskStatus::Pending, None) => TaskStatus::InProgress,
            (
                Some(DispatchEvent::Accepted),
                DispatchEvent::Completed,
                TaskStatus::InProgress,
                Some(owner),
            ) if owner == actual_session => TaskStatus::Completed,
            _ => return Ok(false),
        };
        let mut next = task.clone();
        if event == DispatchEvent::Accepted {
            next.session_id = Some(actual_session.to_owned());
        }
        next.set_status(status);
        persist(&next)?;
        self.last_event = Some(event);
        Ok(true)
    }
}
