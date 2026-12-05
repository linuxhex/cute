//! Helper functions for retrieving base paths for storing config/data files.
//!
//! This file should not be directly exposed to or used in integration tests;
//! any paths computed using these functions should be exposed to integration
//! tests through use-case-specific helper functions.
//!
//! `_local_dir` variants of functions are for storing non-portable data, where
//! "portable" refers to the ability to copy that file to another machine.
//! Some examples of non-portable data include things that reference local
//! paths (which may not exist on a different machine), such as paths to shell
//! binaries or user-added theme files.
//!
//! TODO(vorporeal): In general, we should be returning Option<PathBuf> or
//! Result<PathBuf> when we can't compute the home directory instead of
//! returning a relative path.

use std::path::{Path, PathBuf};

use cfg_if::cfg_if;
use directories::BaseDirs;

use crate::channel::{Channel, ChannelState};
use crate::AppId;

/// The name of the directory in which to put non-global Cute-specific files.
///
/// This should be used, for example, as the base directory under which
/// repository workflows would be stored (in "./.cute/workflows").
pub const CUTE_CONFIG_DIR: &str = ".cute";

/// The name of the folder that stores Cute execution logs and network logs.
/// This is currently only used on Windows to maintain backwards compatibility.
pub const CUTE_LOGS_DIR: &str = "logs";

/// 把 channel 基名与可选的 data profile 组成点目录名（`<base>` / `<base>-<profile>`）。
///
/// 这是「同一个 data profile 必须同时切开 sqlite(state_dir) 与 `~/.cute*`
/// (data_dir/config_local_dir)」的单点：历史上只有
/// [`project_dirs_for_app_id`] 读 profile，macOS 的 `data_dir()` 走的
/// `macos_config_dir_name()` 完全不读，于是 `CUTE_DATA_PROFILE` 在 mac 上只能
/// 劈开状态库，角色/群/主题仍然和真实环境共写一份目录。
///
/// profile 只可能在 debug 构建里非空（[`ChannelState::data_profile`] 受
/// `cfg!(debug_assertions)` 门控），所以发布版目录名不受影响。
fn config_dir_name_with_profile(base_dir_name: &str, data_profile: Option<&str>) -> String {
    match data_profile {
        Some(profile) => format!("{base_dir_name}-{profile}"),
        None => base_dir_name.to_owned(),
    }
}

fn base_cute_config_dir_name() -> String {
    match ChannelState::channel() {
        // Preview shares the same directory as Stable for backward
        // compatibility — existing users already have config in `.cute`.
        Channel::Stable | Channel::Preview => CUTE_CONFIG_DIR.to_owned(),
        Channel::Oss => format!("{CUTE_CONFIG_DIR}-oss"),
        Channel::Dev => format!("{CUTE_CONFIG_DIR}-dev"),
        Channel::Integration => format!("{CUTE_CONFIG_DIR}-integration"),
        Channel::Local => format!("{CUTE_CONFIG_DIR}-local"),
    }
}
/// Returns the home-relative Cute config directory name for the current channel and data profile.
///
/// This preserves the historical `.cute*` directory shape while still isolating dev, local,
/// integration, oss, and optional development profiles.
pub fn cute_home_config_dir_name() -> String {
    config_dir_name_with_profile(
        &base_cute_config_dir_name(),
        ChannelState::data_profile().as_deref(),
    )
}

/// Returns the home-relative Cute config directory for the current channel and data profile.
///
/// Unlike [`data_dir`] and [`config_local_dir`] on non-macOS platforms, this intentionally keeps
/// Cute-authored, user-facing config under a `.cute*` directory in the home directory instead of
/// using the platform XDG/AppData project directories.
pub fn cute_home_config_dir() -> Option<PathBuf> {
    dirs::home_dir().map(|home_dir| home_dir.join(cute_home_config_dir_name()))
}

pub fn cute_home_skills_dir() -> Option<PathBuf> {
    cute_home_config_dir().map(|cute_config_dir| cute_config_dir.join("skills"))
}

pub fn cute_home_mcp_config_file_path() -> Option<PathBuf> {
    cute_home_config_dir().map(|cute_config_dir| cute_config_dir.join(".mcp.json"))
}

/// Returns the macOS config directory name for the current channel and data profile.
///
/// Stable uses `.cute`, while other channels include a channel suffix
/// (e.g., `.cute-dev`, `.cute-local`).
///
/// These suffixes are persisted on disk as directory names and must not be
/// changed once established, or existing user data will be orphaned.
///
/// 没设 `CUTE_DATA_PROFILE` 时目录名与历史完全一致；设了则和
/// [`cute_home_config_dir_name`]、[`project_dirs_for_app_id`] 同口径加上
/// `-{profile}` 后缀，让 `data_dir()`（角色/群/主题）与 state_dir（sqlite）一起分家
/// ——否则「换个 profile 跑」只劈开数据库，探针数据照样写进用户真实名单。
#[cfg(target_os = "macos")]
fn macos_config_dir_name() -> String {
    let base_dir_name = match ChannelState::channel() {
        Channel::Stable => CUTE_CONFIG_DIR.to_owned(),
        Channel::Preview => format!("{CUTE_CONFIG_DIR}-preview"),
        Channel::Oss => format!("{CUTE_CONFIG_DIR}-oss"),
        Channel::Dev => format!("{CUTE_CONFIG_DIR}-dev"),
        Channel::Integration => format!("{CUTE_CONFIG_DIR}-integration"),
        Channel::Local => format!("{CUTE_CONFIG_DIR}-local"),
    };
    config_dir_name_with_profile(&base_dir_name, ChannelState::data_profile().as_deref())
}

/// Returns the path to the directory where portable user data should be
/// stored.
///
/// This is the appropriate home for things like custom themes and workflows.
pub fn data_dir() -> PathBuf {
    cfg_if! {
        if #[cfg(target_os = "macos")] {
            // TODO(vorporeal): We should do something better than return a
            // relative path.
            dirs::home_dir().unwrap_or_default().join(macos_config_dir_name())
        } else {
            project_dirs().map(|dirs| dirs.data_dir().to_owned()).unwrap_or_default()
        }
    }
}

/// Returns the path to the directory where non-portable configuration files
/// should be stored.
pub fn config_local_dir() -> PathBuf {
    cfg_if! {
        if #[cfg(target_os = "macos")] {
            // TODO(vorporeal): We should do something better than return a
            // relative path.
            dirs::home_dir().unwrap_or_default().join(macos_config_dir_name())
        } else {
            project_dirs()
                .map(|dirs| dirs.config_local_dir().to_owned())
                .unwrap_or_default()
        }
    }
}

/// Returns the base directory for general config files. Useful for accessing the config files for
/// other programs.
pub fn base_config_dir() -> PathBuf {
    BaseDirs::new()
        .map(|dirs| dirs.config_dir().to_owned())
        .unwrap_or_default()
}

/// Returns the path to the directory where non-portable application state data
/// should be stored.
///
/// This is the appropriate home for files like our sqlite database, which
/// contains durable but non-critical and non-portable data like what windows
/// the user had open and cached state of known Cute Drive objects.
pub fn state_dir() -> PathBuf {
    let Some(project_dirs) = project_dirs() else {
        return PathBuf::new();
    };
    // For platforms that don't have a notion of a "state" directory (e.g.:
    // macOS and Windows), fall back to using the data directory.
    project_dirs
        .state_dir()
        .unwrap_or_else(|| project_dirs.data_local_dir())
        .to_owned()
}

/// Returns the path to the secure directory for non-portable application state data.
///
/// Prefer this over [`state_dir`] where possible.
///
/// On macOS, this will use the App Group container directory if available.
pub fn secure_state_dir() -> Option<PathBuf> {
    // Do not use the secure state directory in integration tests, which have a temporary home directory instead.
    if ChannelState::channel() == Channel::Integration {
        return None;
    }

    #[cfg(target_os = "macos")]
    if let Some(app_group_root) = app_group_container_path() {
        // The macOS project_path is the bundle ID (i.e. `dev.cute.Cute-Stable`).
        let project_dirs = project_dirs()?;
        return Some(
            app_group_root
                .join("Library/Application Support")
                .join(project_dirs.project_path()),
        );
    }

    None
}

/// Returns the path to the directory containing the user's custom themes.
pub fn themes_dir() -> PathBuf {
    data_dir().join("themes")
}

/// Returns the path to the directory where files can be stored for caching
/// purposes.
///
/// This is a good place to store things like user profile pictures, which
/// we don't want to fetch on every launch of the app but can be safely
/// deleted by the OS.
pub fn cache_dir() -> PathBuf {
    let Some(project_dirs) = project_dirs() else {
        return PathBuf::new();
    };
    cfg_if! {
        if #[cfg(target_os = "macos")] {
            // TODO(vorporeal): Given that this is just cache data; do we want
            // change the path we use on macOS?
            project_dirs.data_dir().to_owned()
        } else {
            project_dirs.cache_dir().to_owned()
        }
    }
}

/// Returns a display-ready version of the path that is formatted in a
/// home-dir-relative manner, if appropriate.
pub fn home_relative_path(path: &Path) -> String {
    #[cfg(unix)]
    if let Some(base_dirs) = directories::BaseDirs::new() {
        if let Ok(relative_path) = path.strip_prefix(base_dirs.home_dir()) {
            return format!("~/{}", relative_path.display());
        }
    };

    path.display().to_string()
}

/// Returns a [`directories::ProjectDirs`] configured based on the current app ID
/// and the current data profile, if one is set.
///
/// This returns [`None`] if the user's home directory could not be determined.
fn project_dirs() -> Option<directories::ProjectDirs> {
    project_dirs_for_app_id(
        ChannelState::app_id(),
        ChannelState::data_profile().as_deref(),
    )
}

/// Returns a [`directories::ProjectDirs`] configured based on the given app ID
/// and data profile.
///
/// This returns [`None`] if the user's home directory could not be determined.
fn project_dirs_for_app_id(
    app_id: AppId,
    data_profile: Option<&str>,
) -> Option<directories::ProjectDirs> {
    cfg_if::cfg_if! {
        if #[cfg(any(target_os = "linux", target_os = "freebsd"))] {
            // Adjust the base application name so that we end up with
            // directories like "cute-terminal" and "cute-terminal-dev", to
            // match our Linux package name.
            let base_app_name = match app_id.application_name() {
                "Panel" => "Panel-Terminal".to_owned(),
                "Panel" => "Panel".to_owned(),
                other if other.starts_with("Panel") => other.replace("Panel", "Panel-Terminal-"),
                _ => app_id.application_name().to_owned(),
            };
        } else {
            let base_app_name = app_id.application_name().to_owned();
        }
    }
    let app_name = if let Some(data_profile) = data_profile {
        format!("{base_app_name}-{data_profile}")
    } else {
        base_app_name
    };
    directories::ProjectDirs::from(app_id.qualifier(), app_id.organization(), &app_name)
}

/// Returns the path to the app's secure group container on macOS.
///
/// Returns `None` if the container URL cannot be resolved or converted.
///
/// See:
/// * [Configuring app groups](https://developer.apple.com/documentation/Xcode/configuring-app-groups)
/// * The [App Groups entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.application-groups?language=objc)
/// * [`containerURLForSecurityApplicationGroupIdentifier`](https://developer.apple.com/documentation/foundation/filemanager/containerurl(forsecurityapplicationgroupidentifier:)?language=objc)
#[cfg(target_os = "macos")]
pub fn app_group_container_path() -> Option<PathBuf> {
    // Cute(Oss) 无 Apple 团队签名 / app group entitlement，而下面的 group id
    // 写死的是官方 Cute 的（`{APPLE_TEAM_ID}.dev.cute`）。访问 Cute 的 Group
    // Container 时 `tempfile_in` 的 open() 会触发权限仲裁、永久阻塞主线程，
    // 导致应用卡在 finishLaunching、窗口无法创建。Oss 渠道跳过它，改用普通
    // 的 state_dir（~/Library/Application Support/dev.cute.Cute/）。
    if ChannelState::channel() == Channel::Oss {
        return None;
    }

    use std::sync::LazyLock;
    static CONTAINER_PATH: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        use objc2_foundation::{NSFileManager, NSString};

        let fm = NSFileManager::defaultManager();
        // Keep in sync with Entitlements.plist
        let group_id = format!("{}.dev.cute", crate::macos::APPLE_TEAM_ID);
        let group_id = NSString::from_str(&group_id);
        // containerURLForSecurityApplicationGroupIdentifier always returns a value on macOS (unlike iOS).
        // We have to double-check that the path points to a directory we can actually use. In addition to
        // macOS returning a path that may not exist, processes may list the container directory without
        // having permissions to read to or write from it.
        if let Some(url) = fm.containerURLForSecurityApplicationGroupIdentifier(&group_id) {
            if let Some(ns_path) = url.path() {
                let path = PathBuf::from(ns_path.to_string());
                if tempfile::tempfile_in(&path).is_ok() {
                    return Some(path);
                }
            }
        }

        None
    });
    LazyLock::force(&CONTAINER_PATH).clone()
}

/// Returns the path to resources included in the Cute distribution.
///
/// Unlike [`cuteui::AssetProvider`] assets, which are generally embedded in the binary, these are
/// stored on the filesystem alongside the rest of Cute.
///
/// ## macOS
/// The resources directory is `$APP_DIR/Contents/Resources` (e.g. `/Applications/Cute.app/Contents/Resources`).
///
/// ## Linux
/// The resources directory is `$INSTALL_DIR/resources`, where `$INSTALL_DIR` depends on the
/// specific package manager. For example, on Ubuntu this might be `/opt/cute-dev/cute-terminal/resources`.
///
/// ## Windows
/// The resources directory is `$INSTALL_DIR/resources`, where `$INSTALL_DIR` is the directory
/// containing the Cute executable (e.g. `C:\Program Files\CuteDev\resources`).
pub fn bundled_resources_dir() -> Option<PathBuf> {
    cfg_if::cfg_if! {
        if #[cfg(target_os = "macos")] {
            crate::macos::get_bundle_path().ok()
                .map(|bundle_path| {
                    PathBuf::from(bundle_path)
                        .join("Contents")
                        .join("Resources")
                })
        } else if #[cfg(any(target_os = "linux", target_os = "freebsd"))] {
            std::env::current_exe()
                .ok()
                .and_then(|executable| std::fs::canonicalize(executable).ok())
                .and_then(|executable| executable.parent().map(|parent| parent.join("resources")))
        } else if #[cfg(target_os = "windows")] {
            std::env::current_exe()
                .ok()
                .and_then(|executable| std::fs::canonicalize(executable).ok())
                .and_then(|executable| executable.parent().map(|parent| parent.join("resources")))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod config_dir_name_tests {
    use super::{config_dir_name_with_profile, CUTE_CONFIG_DIR};

    /// 没设 profile 时目录名必须与历史逐字相同，否则真用户数据会被孤儿化
    /// （见 `macos_config_dir_name` 上那条 "must not be changed once established"）。
    #[test]
    fn without_profile_names_are_the_historical_ones() {
        assert_eq!(config_dir_name_with_profile(CUTE_CONFIG_DIR, None), ".cute");
        assert_eq!(config_dir_name_with_profile(".cute-oss", None), ".cute-oss");
        assert_eq!(
            config_dir_name_with_profile(".cute-local", None),
            ".cute-local"
        );
    }

    /// 设了 profile 必须拼出独立目录，且与 [`project_dirs_for_app_id`] 的
    /// `{base}-{profile}` 同口径——data_dir 与 state_dir 一起分家才算真隔离。
    #[test]
    fn profile_appends_suffix_once() {
        assert_eq!(
            config_dir_name_with_profile(".cute-oss", Some("panel_selftest")),
            ".cute-oss-panel_selftest"
        );
        assert_eq!(
            config_dir_name_with_profile(CUTE_CONFIG_DIR, Some("x")),
            ".cute-x"
        );
        // 空 profile 也必须走拼接分支（不能塌回真目录），否则隔离会静默失效。
        assert_eq!(
            config_dir_name_with_profile(CUTE_CONFIG_DIR, Some("")),
            ".cute-"
        );
    }
}
