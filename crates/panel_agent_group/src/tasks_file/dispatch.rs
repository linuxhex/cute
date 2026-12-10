//! A dispatch and the human-readable task share one rename. Enable writes only after every
//! writer (including editors/deleters) cooperates. Old readers ignore the trailing comment.
use super::{Task, TaskFileError, TaskId, TaskStatus, parse_task_file, validate_session_id};
use crate::contract::fnv1a;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
use uuid::Uuid;

const PREFIX: &str = "# panel-dispatch:";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Offered,
    Accepted,
    Retired,
    Finished,
}

/// Durable attribution only. A fresh handshake must establish liveness in each process.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attribution {
    pub task_id: TaskId,
    pub dispatch_id: Uuid,
    pub session_id: String,
    pub phase: Phase,
    version: u8,
    // Detect accidental out-of-band edits. This checksum is not an authentication token.
    checksum: u64,
}

impl Attribution {
    fn content_checksum(&self, path: &Path, text: &str) -> Result<u64, TaskFileError> {
        let fields = (
            self.version,
            &self.task_id,
            self.dispatch_id,
            &self.session_id,
            self.phase,
            text,
        );
        serde_json::to_string(&fields)
            .map(|encoded| fnv1a(&encoded))
            .map_err(|e| error(path, e))
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    bytes: String,
    pub task: Task,
    pub attribution: Option<Attribution>,
}

fn error(path: &Path, reason: impl ToString) -> TaskFileError {
    TaskFileError {
        path: path.into(),
        reason: reason.to_string(),
    }
}

pub(super) fn marked(text: &str) -> bool {
    text.lines().any(|line| line.starts_with(PREFIX))
}

fn payload(text: &str) -> &str {
    text.rsplit_once("\n# panel-dispatch:")
        .map_or(text, |(before, _)| &text[..before.len() + 1])
}

pub fn read(path: &Path) -> Result<Snapshot, TaskFileError> {
    let bytes = fs::read_to_string(path).map_err(|e| error(path, e))?;
    let task = parse_task_file(path, &bytes)?;
    let attribution = if marked(&bytes) {
        let value = bytes
            .lines()
            .last()
            .and_then(|s| s.strip_prefix(PREFIX))
            .ok_or_else(|| error(path, "派工记录必须位于任务末行"))?;
        let record: Attribution = serde_json::from_str(value).map_err(|e| error(path, e))?;
        if marked(payload(&bytes))
            || record.version != 1
            || record.task_id != task.id
            || task.session_id.is_some()
            || validate_session_id(&record.session_id).is_err()
            || record.checksum != record.content_checksum(path, payload(&bytes))?
        {
            return Err(error(path, "派工版本、任务内容或归属不匹配，请人工复核"));
        }
        Some(record)
    } else {
        None
    };
    Ok(Snapshot {
        bytes,
        task,
        attribution,
    })
}

// The caller holds the directory's writer lock, including changes to both edges.
fn require_prerequisites(path: &Path, id: &TaskId) -> Result<(), TaskFileError> {
    let dir = path.parent().ok_or_else(|| error(path, "任务缺少目录"))?;
    let board = super::load_tasks_dir(dir).board;
    if !board.prerequisites_complete(id) {
        return Err(error(path, "任务有未完成或无法读取的前置任务"));
    }
    Ok(())
}

/// Creates or replaces a pending offer against the exact disk snapshot reviewed by the caller.
pub fn offer(path: &Path, reviewed: &Snapshot, target: &str) -> Result<Uuid, TaskFileError> {
    validate_session_id(target).map_err(|e| error(path, e))?;
    let _lock = super::lock_writers(path.parent().ok_or_else(|| error(path, "任务缺少目录"))?)?;
    let current = read(path)?;
    super::reject_alias(
        path.parent().ok_or_else(|| error(path, "任务缺少目录"))?,
        path,
        &current.task.id,
    )?;
    if current.bytes != reviewed.bytes
        || current.task.status != TaskStatus::Pending
        || current.task.session_id.is_some()
        || current
            .attribution
            .as_ref()
            .is_some_and(|a| matches!(a.phase, Phase::Accepted | Phase::Finished))
    {
        return Err(error(path, "任务已更改或已有接单归属"));
    }
    require_prerequisites(path, &current.task.id)?;
    let id = Uuid::new_v4();
    let record = Attribution {
        version: 1,
        task_id: current.task.id,
        dispatch_id: id,
        session_id: target.into(),
        phase: Phase::Offered,
        checksum: 0,
    };
    store(path, payload(&current.bytes).into(), record)?;
    Ok(id)
}

/// The caller supplies the session observed in its current handshake, never a session inferred
/// from a disk read. Duplicate receipts and superseded attempts cannot change the file.
pub fn accept(
    path: &Path,
    task: &TaskId,
    attempt: Uuid,
    observed_session: &str,
) -> Result<(), TaskFileError> {
    let _lock = super::lock_writers(path.parent().ok_or_else(|| error(path, "任务缺少目录"))?)?;
    let current = read(path)?;
    let mut record = current
        .attribution
        .ok_or_else(|| error(path, "没有待接派工"))?;
    if record.task_id != *task
        || record.dispatch_id != attempt
        || record.session_id != observed_session
        || record.phase != Phase::Offered
        || current.task.status != TaskStatus::Pending
    {
        return Err(error(path, "派工已过期、已接单或会话不匹配"));
    }
    require_prerequisites(path, task)?;
    record.phase = Phase::Accepted;
    let text = with_status(path, payload(&current.bytes), TaskStatus::InProgress)?;
    store(path, text, record)
}

/// Declining retires only the reviewed offer and leaves the underlying task pending.
pub fn decline(
    path: &Path,
    task: &TaskId,
    attempt: Uuid,
    observed_session: &str,
) -> Result<(), TaskFileError> {
    let _lock = super::lock_writers(path.parent().ok_or_else(|| error(path, "任务缺少目录"))?)?;
    let current = read(path)?;
    let mut record = current
        .attribution
        .ok_or_else(|| error(path, "没有待确认的派工"))?;
    if record.task_id != *task
        || record.dispatch_id != attempt
        || record.session_id != observed_session
        || record.phase != Phase::Offered
        || current.task.status != TaskStatus::Pending
    {
        return Err(error(path, "派工已过期或会话不匹配"));
    }
    record.phase = Phase::Retired;
    store(path, payload(&current.bytes).into(), record)
}

/// Complete only the accepted attempt associated with the caller's live host handshake.
pub fn finish(
    path: &Path,
    task: &TaskId,
    attempt: Uuid,
    observed: &str,
) -> Result<bool, TaskFileError> {
    let _lock = super::lock_writers(path.parent().ok_or_else(|| error(path, "任务缺少目录"))?)?;
    let current = read(path)?;
    let Some(mut record) = current.attribution else {
        return Ok(false);
    };
    if record.task_id != *task
        || record.dispatch_id != attempt
        || record.session_id != observed
        || record.phase != Phase::Accepted
        || current.task.status != TaskStatus::InProgress
    {
        return Ok(false);
    }
    record.phase = Phase::Finished;
    store(
        path,
        with_status(path, payload(&current.bytes), TaskStatus::Completed)?,
        record,
    )?;
    Ok(true)
}

/// A manual status change retires the old attempt and keeps its attribution.
/// A task moved back to pending can then receive a fresh offer.
pub fn set_manual_status(
    path: &Path,
    reviewed: &Snapshot,
    status: TaskStatus,
) -> Result<(), TaskFileError> {
    let _lock = super::lock_writers(path.parent().ok_or_else(|| error(path, "任务缺少目录"))?)?;
    let current = read(path)?;
    if current.bytes != reviewed.bytes {
        return Err(error(path, "人工审核后任务已更改"));
    }
    if current.task.status == status {
        return Ok(());
    }
    let Some(mut record) = current.attribution else {
        return super::replace_task(path, &with_status(path, &current.bytes, status)?);
    };
    record.phase = Phase::Retired;
    store(
        path,
        with_status(path, payload(&current.bytes), status)?,
        record,
    )
}

/// Prepare a dependency-only update under the caller's directory writer lock.
/// Retired attempts keep their identity, and the existing task body remains untouched.
pub(super) fn update_retired_dependencies(
    path: &Path,
    desired: &Task,
) -> Result<String, TaskFileError> {
    let current = read(path)?;
    let record = current
        .attribution
        .ok_or_else(|| error(path, "缺少任务派工记录"))?;
    if current.task.id != desired.id
        || current.task.status != TaskStatus::Pending
        || record.phase != Phase::Retired
    {
        return Err(error(path, "只可修改旧派工已失效的待办任务依赖"));
    }
    if desired.blocked_by.len() > 1 || desired.blocks.len() > 1 {
        return Err(error(
            path,
            "任务文件的每个依赖方向最多支持一条边，请先解除原依赖",
        ));
    }
    let text = with_fields(
        path,
        payload(&current.bytes),
        &[
            ("blocked_by", desired.blocked_by.first().map(TaskId::as_str)),
            ("blocks", desired.blocks.first().map(TaskId::as_str)),
        ],
    )?;
    let updated = parse_task_file(path, &text)?;
    if updated.blocked_by != desired.blocked_by || updated.blocks != desired.blocks {
        return Err(error(path, "无法无损更新任务依赖"));
    }
    encode_record(path, text, record)
}

fn with_status(path: &Path, bytes: &str, next: TaskStatus) -> Result<String, TaskFileError> {
    let text = with_fields(path, bytes, &[("status", Some(super::status_name(next)))])?;
    if parse_task_file(path, &text)?.status != next {
        return Err(error(path, "无法无损更新任务状态"));
    }
    Ok(text)
}

fn with_fields(
    path: &Path,
    bytes: &str,
    fields: &[(&str, Option<&str>)],
) -> Result<String, TaskFileError> {
    let mut text = String::new();
    let mut opened = false;
    let mut closed = false;
    let mut seen = vec![false; fields.len()];
    for line in bytes.split_inclusive('\n') {
        let eol = if line.ends_with("\r\n") { "\r\n" } else { "\n" };
        if !closed && line.trim() == "---" && line.trim_start() == line {
            if opened {
                closed = true;
                for ((key, value), seen) in fields.iter().zip(&seen) {
                    if !seen {
                        append_field(&mut text, key, *value, eol);
                    }
                }
            }
            opened = true;
        } else if opened
            && !closed
            && let Some((key, _)) = line.split_once(':')
            && let Some(index) = fields
                .iter()
                .position(|(field, _)| *field == key.trim_end())
        {
            if seen[index] {
                return Err(error(path, "重复的任务字段"));
            }
            seen[index] = true;
            let (key, value) = fields[index];
            append_field(&mut text, key, value, eol);
            continue;
        }
        text.push_str(line);
    }
    if !closed {
        return Err(error(path, "任务头部未结束"));
    }
    Ok(text)
}

fn append_field(output: &mut String, key: &str, value: Option<&str>, eol: &str) {
    if let Some(value) = value {
        output.push_str(key);
        output.push_str(": ");
        output.push_str(value);
        output.push_str(eol);
    }
}

fn store(path: &Path, text: String, record: Attribution) -> Result<(), TaskFileError> {
    super::replace_task(path, &encode_record(path, text, record)?)
}

fn encode_record(
    path: &Path,
    mut text: String,
    mut record: Attribution,
) -> Result<String, TaskFileError> {
    if !text.ends_with('\n') {
        text.push('\n');
    }
    record.checksum = record.content_checksum(path, &text)?;
    text.push_str(PREFIX);
    text.push_str(&serde_json::to_string(&record).map_err(|e| error(path, e))?);
    text.push('\n');
    Ok(text)
}
