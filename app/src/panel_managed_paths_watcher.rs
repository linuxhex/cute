use std::path::{Path, PathBuf};
#[cfg(not(target_family = "wasm"))]
use std::{fs, sync::Arc, time::Duration};

#[cfg(not(target_family = "wasm"))]
use panelui::ModelHandle;
use panelui::{Entity, ModelContext, SingletonEntity};
use dirs::home_dir;
#[cfg(not(target_family = "wasm"))]
use notify_debouncer_full::notify::{RecursiveMode, WatchFilter};
use repo_metadata::RepositoryUpdate;
#[cfg(any(not(target_family = "wasm"), test))]
use repo_metadata::TargetFile;
#[cfg(not(target_family = "wasm"))]
use watcher::{BulkFilesystemWatcher, BulkFilesystemWatcherEvent};

/// Duration between filesystem watch events for the Panel managed paths watcher, in milliseconds.
#[cfg(not(target_family = "wasm"))]
const PANEL_MANAGED_PATHS_WATCHER_DEBOUNCE_MILLI_SECS: u64 = 500;

pub(crate) fn panel_data_dir() -> PathBuf {
    panel_core::paths::data_dir()
}

#[cfg(target_family = "wasm")]
pub(crate) fn ensure_panel_watch_roots_exist() {}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn ensure_panel_watch_roots_exist() {
    let data_dir = panel_data_dir();
    if let Err(err) = fs::create_dir_all(&data_dir) {
        log::warn!(
            "Failed to create Panel data directory {}: {err}",
            data_dir.display()
        );
    }

    let config_local_dir = panel_core::paths::config_local_dir();
    if config_local_dir != data_dir {
        if let Err(err) = fs::create_dir_all(&config_local_dir) {
            log::warn!(
                "Failed to create Panel config directory {}: {err}",
                config_local_dir.display()
            );
        }
    }
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn panel_home_config_dir() -> Option<PathBuf> {
    panel_core::paths::panel_home_config_dir()
}

pub(crate) fn panel_home_skills_dir() -> Option<PathBuf> {
    panel_core::paths::panel_home_skills_dir()
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn panel_home_mcp_config_file_path() -> Option<PathBuf> {
    panel_core::paths::panel_home_mcp_config_file_path()
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PanelMcpConfigPath {
    pub(crate) root_path: PathBuf,
    pub(crate) config_path: PathBuf,
}

pub(crate) fn panel_managed_skill_dirs() -> Vec<PathBuf> {
    panel_home_skills_dir().into_iter().collect()
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn panel_managed_mcp_config_path() -> Option<PanelMcpConfigPath> {
    Some(PanelMcpConfigPath {
        root_path: home_dir()?,
        config_path: panel_home_mcp_config_file_path()?,
    })
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn repository_update_touches_path(update: &RepositoryUpdate, path: &Path) -> bool {
    repository_update_paths(update).any(|candidate| candidate == path)
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn repository_update_touches_prefix(update: &RepositoryUpdate, prefix: &Path) -> bool {
    repository_update_paths(update).any(|candidate| candidate.starts_with(prefix))
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn filter_repository_update_by_prefix(
    update: &RepositoryUpdate,
    prefix: &Path,
) -> Option<RepositoryUpdate> {
    filter_repository_update(update, |path| path.starts_with(prefix))
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
fn repository_update_paths(update: &RepositoryUpdate) -> impl Iterator<Item = &Path> {
    update
        .added
        .iter()
        .map(|target| target.path.as_path())
        .chain(update.modified.iter().map(|target| target.path.as_path()))
        .chain(update.deleted.iter().map(|target| target.path.as_path()))
        .chain(update.moved.iter().flat_map(|(to_target, from_target)| {
            [to_target.path.as_path(), from_target.path.as_path()]
        }))
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
fn filter_repository_update(
    update: &RepositoryUpdate,
    keep_path: impl Fn(&Path) -> bool,
) -> Option<RepositoryUpdate> {
    let mut filtered = RepositoryUpdate {
        commit_updated: update.commit_updated,
        index_lock_detected: update.index_lock_detected,
        remote_ref_updated: update.remote_ref_updated,
        ..Default::default()
    };

    for target in &update.added {
        if keep_path(&target.path) {
            filtered.added.insert(target.clone());
        }
    }

    for target in &update.modified {
        if keep_path(&target.path) {
            filtered.modified.insert(target.clone());
        }
    }

    for target in &update.deleted {
        if keep_path(&target.path) {
            filtered.deleted.insert(target.clone());
        }
    }

    for (to_target, from_target) in &update.moved {
        let keep_to = keep_path(&to_target.path);
        let keep_from = keep_path(&from_target.path);

        match (keep_to, keep_from) {
            (true, true) => {
                filtered
                    .moved
                    .insert(to_target.clone(), from_target.clone());
            }
            (true, false) => {
                filtered.added.insert(to_target.clone());
            }
            (false, true) => {
                filtered.deleted.insert(from_target.clone());
            }
            (false, false) => {}
        }
    }

    (!filtered.is_empty()).then_some(filtered)
}

#[cfg(not(target_family = "wasm"))]
fn filesystem_event_to_repository_update(event: &BulkFilesystemWatcherEvent) -> RepositoryUpdate {
    RepositoryUpdate {
        added: event
            .added
            .iter()
            .cloned()
            .map(|path| TargetFile::new(path, false))
            .collect(),
        modified: event
            .modified
            .iter()
            .cloned()
            .map(|path| TargetFile::new(path, false))
            .collect(),
        deleted: event
            .deleted
            .iter()
            .cloned()
            .map(|path| TargetFile::new(path, false))
            .collect(),
        moved: event
            .moved
            .iter()
            .map(|(to_path, from_path)| {
                (
                    TargetFile::new(to_path.clone(), false),
                    TargetFile::new(from_path.clone(), false),
                )
            })
            .collect(),
        commit_updated: false,
        index_lock_detected: false,
        remote_ref_updated: false,
    }
}

#[cfg(target_family = "wasm")]
#[allow(dead_code)]
pub(crate) enum PanelManagedPathsWatcherEvent {}

#[cfg(not(target_family = "wasm"))]
pub(crate) enum PanelManagedPathsWatcherEvent {
    FilesChanged(RepositoryUpdate),
}

#[cfg(not(target_family = "wasm"))]
pub(crate) struct PanelManagedPathsWatcher {
    _watcher: ModelHandle<BulkFilesystemWatcher>,
}

#[cfg(target_family = "wasm")]
pub(crate) struct PanelManagedPathsWatcher;

#[cfg(not(target_family = "wasm"))]
impl PanelManagedPathsWatcher {
    pub(crate) fn new(ctx: &mut ModelContext<Self>) -> Self {
        Self::new_internal(ctx, true)
    }

    #[cfg(test)]
    pub(crate) fn new_for_testing(ctx: &mut ModelContext<Self>) -> Self {
        Self::new_internal(ctx, false)
    }

    fn new_internal(ctx: &mut ModelContext<Self>, should_register_watcher: bool) -> Self {
        let watcher = if should_register_watcher {
            ctx.add_model(|ctx| {
                BulkFilesystemWatcher::new(
                    Duration::from_millis(PANEL_MANAGED_PATHS_WATCHER_DEBOUNCE_MILLI_SECS),
                    ctx,
                )
            })
        } else {
            ctx.add_model(|_| BulkFilesystemWatcher::new_for_test())
        };
        ctx.subscribe_to_model(&watcher, Self::handle_fs_event);

        if should_register_watcher {
            let data_dir = panel_data_dir();
            let config_local_dir = panel_core::paths::config_local_dir();
            let should_register_config_local_dir = config_local_dir != data_dir;
            let worktrees_dir = data_dir.join("worktrees");
            // Safe to use for both directory registration and event emission.
            // If this rejects `worktrees_dir`, every descendant should be rejected too,
            // so the recursive watcher never prunes an ancestor needed to reach an allowed path.
            let filter = Arc::new(move |path: &Path| !path.starts_with(&worktrees_dir));
            Self::register_path(
                ctx,
                &watcher,
                data_dir.clone(),
                WatchFilter::with_filter(filter.clone(), filter),
                RecursiveMode::Recursive,
                "Panel data directory",
            );
            if should_register_config_local_dir {
                Self::register_path(
                    ctx,
                    &watcher,
                    config_local_dir.clone(),
                    WatchFilter::accept_all(),
                    RecursiveMode::Recursive,
                    "Panel config directory",
                );
            }
            if let Some(panel_home_skills_dir) = panel_home_skills_dir() {
                if panel_home_skills_dir.exists()
                    && !panel_home_skills_dir.starts_with(&data_dir)
                    && (!should_register_config_local_dir
                        || !panel_home_skills_dir.starts_with(&config_local_dir))
                {
                    Self::register_path(
                        ctx,
                        &watcher,
                        panel_home_skills_dir,
                        WatchFilter::accept_all(),
                        RecursiveMode::Recursive,
                        "Panel home skills directory",
                    );
                }
            }
            if let (Some(panel_home_config_dir), Some(panel_home_mcp_config_path)) =
                (panel_home_config_dir(), panel_home_mcp_config_file_path())
            {
                if panel_home_config_dir.exists()
                    && !panel_home_config_dir.starts_with(&data_dir)
                    && (!should_register_config_local_dir
                        || !panel_home_config_dir.starts_with(&config_local_dir))
                {
                    // Watch the config directory non-recursively,
                    // and ignore events for files other than the MCP config file.
                    let emit = Arc::new(move |path: &Path| path == panel_home_mcp_config_path);
                    Self::register_path(
                        ctx,
                        &watcher,
                        panel_home_config_dir,
                        WatchFilter::with_filter(Arc::new(|_: &Path| true), emit),
                        RecursiveMode::NonRecursive,
                        "Panel home MCP config directory",
                    );
                }
            }
        }

        Self { _watcher: watcher }
    }

    fn register_path(
        ctx: &mut ModelContext<Self>,
        watcher: &ModelHandle<BulkFilesystemWatcher>,
        directory_path: PathBuf,
        watch_filter: WatchFilter,
        recursive_mode: RecursiveMode,
        description: &'static str,
    ) {
        let registration_path = directory_path.clone();
        let registration = watcher.update(ctx, |watcher, _ctx| {
            watcher.register_path(&registration_path, watch_filter, recursive_mode)
        });

        ctx.spawn(registration, move |_, result, _ctx| {
            if let Err(err) = result {
                log::warn!(
                    "Failed to start watching {description} {}: {err}",
                    directory_path.display()
                );
            }
        });
    }

    fn handle_fs_event(
        &mut self,
        event: &BulkFilesystemWatcherEvent,
        ctx: &mut ModelContext<Self>,
    ) {
        let update = filesystem_event_to_repository_update(event);
        if !update.is_empty() {
            ctx.emit(PanelManagedPathsWatcherEvent::FilesChanged(update));
        }
    }
}

#[cfg(target_family = "wasm")]
impl PanelManagedPathsWatcher {
    pub(crate) fn new(_ctx: &mut ModelContext<Self>) -> Self {
        Self
    }

    #[cfg(test)]
    pub(crate) fn new_for_testing(_ctx: &mut ModelContext<Self>) -> Self {
        Self
    }
}

impl Entity for PanelManagedPathsWatcher {
    type Event = PanelManagedPathsWatcherEvent;
}

impl SingletonEntity for PanelManagedPathsWatcher {}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;

    use dirs::home_dir;
    use repo_metadata::{RepositoryUpdate, TargetFile};

    use super::{
        panel_home_mcp_config_file_path, panel_home_skills_dir, panel_managed_mcp_config_path,
        panel_managed_skill_dirs, filter_repository_update_by_prefix,
    };

    /// The two tests above compared each helper with *itself*, so they stayed
    /// green through the brand rename and pinned nothing. These pin the actual
    /// on-disk spelling instead.
    ///
    /// `ChannelState::init()` selects `Channel::Oss`, and `PANEL_DATA_PROFILE`
    /// is unset in tests, so the expected directory is exactly `.panel-oss`.
    fn expected_config_dir_name() -> Option<&'static str> {
        if std::env::var_os("PANEL_DATA_PROFILE").is_some() {
            None
        } else {
            Some(".panel-oss")
        }
    }

    #[test]
    fn panel_config_dir_constant_is_the_literal_dot_panel() {
        assert_eq!(panel_core::paths::PANEL_CONFIG_DIR, ".panel");
    }

    #[test]
    fn panel_home_skills_dir_is_pinned_to_the_literal_dot_panel_oss_path() {
        let Some(expected) = expected_config_dir_name() else {
            return;
        };
        let Some(home) = home_dir() else { return };
        assert_eq!(
            panel_home_skills_dir(),
            Some(PathBuf::from(home).join(expected).join("skills"))
        );
    }

    #[test]
    fn panel_home_mcp_config_file_is_pinned_to_the_literal_dot_panel_oss_path() {
        let Some(expected) = expected_config_dir_name() else {
            return;
        };
        let Some(home) = home_dir() else { return };
        assert_eq!(
            panel_home_mcp_config_file_path(),
            Some(PathBuf::from(home).join(expected).join(".mcp.json"))
        );
    }

    #[test]
    fn panel_managed_skill_dirs_uses_the_pinned_literal_path() {
        let Some(expected) = expected_config_dir_name() else {
            return;
        };
        let Some(home) = home_dir() else { return };
        assert_eq!(
            panel_managed_skill_dirs(),
            vec![PathBuf::from(home).join(expected).join("skills")]
        );
    }

    #[test]
    fn panel_managed_mcp_config_path_is_under_the_pinned_literal_path() {
        let Some(expected) = expected_config_dir_name() else {
            return;
        };
        let Some(home) = home_dir() else { return };
        let path = panel_managed_mcp_config_path().expect("expected a managed MCP path");
        assert_eq!(path.root_path, home);
        assert_eq!(
            path.config_path,
            PathBuf::from(home).join(expected).join(".mcp.json")
        );
    }

    #[test]
    fn filter_repository_update_by_prefix_keeps_only_matching_paths() {
        let skills_dir = PathBuf::from("/tmp/.panel-local/skills");
        let other_dir = PathBuf::from("/tmp/.panel-local/worktrees/repo");
        let skill_file = skills_dir.join("deploy").join("SKILL.md");
        let other_file = other_dir.join("README.md");

        let update = RepositoryUpdate {
            added: HashSet::from([
                TargetFile::new(skill_file.clone(), false),
                TargetFile::new(other_file.clone(), false),
            ]),
            modified: HashSet::new(),
            deleted: HashSet::new(),
            moved: HashMap::new(),
            commit_updated: false,
            index_lock_detected: false,
            remote_ref_updated: false,
        };

        let filtered =
            filter_repository_update_by_prefix(&update, &skills_dir).expect("expected update");

        assert!(filtered.contains_added_or_modified(&TargetFile::new(skill_file, false)));
        assert!(!filtered.contains_added_or_modified(&TargetFile::new(other_file, false)));
    }

    #[test]
    fn filter_repository_update_by_prefix_converts_cross_boundary_moves() {
        let skills_dir = PathBuf::from("/tmp/.panel-local/skills");
        let skill_file = skills_dir.join("deploy").join("SKILL.md");
        let ignored_file = PathBuf::from("/tmp/.panel-local/worktrees/repo/SKILL.md");

        let update = RepositoryUpdate {
            added: HashSet::new(),
            modified: HashSet::new(),
            deleted: HashSet::new(),
            moved: HashMap::from([(
                TargetFile::new(skill_file.clone(), false),
                TargetFile::new(ignored_file, false),
            )]),
            commit_updated: false,
            index_lock_detected: false,
            remote_ref_updated: false,
        };

        let filtered =
            filter_repository_update_by_prefix(&update, &skills_dir).expect("expected update");

        assert!(filtered.contains_added_or_modified(&TargetFile::new(skill_file, false)));
        assert!(filtered.moved.is_empty());
        assert!(filtered.deleted.is_empty());
    }
}
