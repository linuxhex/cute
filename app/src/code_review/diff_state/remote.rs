//! Stub for remote diff state model after remote_server removal.
//!
//! This module provides a stub implementation that panics on construction
//! since remote_server has been removed. All remote diff state functionality
//! should use the local backend instead.

use std::path::PathBuf;

use anyhow::Result;
use instant::Instant;
use warp_util::remote_path::RemotePath;
use warpui::{ModelContext, SingletonEntity};

use super::{
    DiffMetadata, DiffMode, DiffState, DiffStateModelEvent, DiffStats, FileDiffAndContent,
    GitDiffData, GitDiffWithBaseContent,
};
use crate::util::git::{BranchEntry, Commit};

/// Stub remote diff state model. Construction panics since remote_server has been removed.
pub struct RemoteDiffStateModel {
    _phantom: (),
}

impl RemoteDiffStateModel {
    /// Panics: remote_server has been removed.
    pub fn new(_remote_path: RemotePath, _mode: DiffMode, _ctx: &mut ModelContext<Self>) -> Self {
        unimplemented!("RemoteDiffStateModel::new: remote_server has been removed")
    }

    pub fn get(&self) -> DiffState {
        unimplemented!("RemoteDiffStateModel::get: remote_server has been removed")
    }

    pub fn diff_mode(&self) -> DiffMode {
        unimplemented!("RemoteDiffStateModel::diff_mode: remote_server has been removed")
    }

    pub fn get_uncommitted_stats(&self) -> Option<DiffStats> {
        unimplemented!("RemoteDiffStateModel::get_uncommitted_stats: remote_server has been removed")
    }

    pub fn get_main_branch_name(&self) -> Option<String> {
        unimplemented!("RemoteDiffStateModel::get_main_branch_name: remote_server has been removed")
    }

    pub fn get_current_branch_name(&self) -> Option<String> {
        unimplemented!("RemoteDiffStateModel::get_current_branch_name: remote_server has been removed")
    }

    pub fn is_on_main_branch(&self) -> bool {
        unimplemented!("RemoteDiffStateModel::is_on_main_branch: remote_server has been removed")
    }

    pub fn unpushed_commits(&self) -> &[Commit] {
        unimplemented!("RemoteDiffStateModel::unpushed_commits: remote_server has been removed")
    }

    pub fn upstream_ref(&self) -> Option<&str> {
        unimplemented!("RemoteDiffStateModel::upstream_ref: remote_server has been removed")
    }

    pub fn upstream_differs_from_main(&self) -> bool {
        unimplemented!("RemoteDiffStateModel::upstream_differs_from_main: remote_server has been removed")
    }

    pub fn is_git_operation_blocked(&self) -> bool {
        unimplemented!("RemoteDiffStateModel::is_git_operation_blocked: remote_server has been removed")
    }

    pub fn has_head(&self) -> bool {
        unimplemented!("RemoteDiffStateModel::has_head: remote_server has been removed")
    }

    pub fn set_diff_mode(&mut self, _mode: DiffMode, _track_load_duration: bool, _ctx: &mut ModelContext<Self>) {
        unimplemented!("RemoteDiffStateModel::set_diff_mode: remote_server has been removed")
    }

    pub fn fetch_fresh_snapshot(&mut self, _track_load_duration: bool, _ctx: &mut ModelContext<Self>) {
        unimplemented!("RemoteDiffStateModel::fetch_fresh_snapshot: remote_server has been removed")
    }

    pub fn fetch_branches(&mut self, _ctx: &mut ModelContext<Self>) {
        unimplemented!("RemoteDiffStateModel::fetch_branches: remote_server has been removed")
    }

    pub fn discard_files(&mut self, _file_infos: Vec<super::FileStatusInfo>, _should_stash: bool, _branch_name: Option<String>, _ctx: &mut ModelContext<Self>) {
        unimplemented!("RemoteDiffStateModel::discard_files: remote_server has been removed")
    }

    pub fn unsubscribe(&mut self, _ctx: &mut ModelContext<Self>) {
        unimplemented!("RemoteDiffStateModel::unsubscribe: remote_server has been removed")
    }
}

impl warpui::Entity for RemoteDiffStateModel {
    type Event = DiffStateModelEvent;
}

impl SingletonEntity for RemoteDiffStateModel {}
