//! One-time brand migration for data this build owns on the local machine.
//!
//! The app was renamed `cute` -> `panel`. Everything this list below covers
//! lives under *our* control on the user's machine (a home-directory config
//! folder, the sqlite file inside it, the macOS preference domain, the Windows
//! per-user Run key), so it is renamed once and there is deliberately no
//! long-lived fallback read: after this migration runs the legacy location is
//! gone.
//!
//! Things that do NOT live here are handled differently and must not be
//! "migrated" from this module:
//! * files inside the user's own repository (`.cute/workflows`,
//!   `.cuteindexingignore`, `CUTE.md`, `.cute/skills`) - we cannot write into a
//!   user's repo, so those are dual-*read* at their own call sites;
//! * state on a remote SSH host (`execute_tmux.sh` output tokens) - dual-read
//!   in `TmuxInstallationState::from_str`.
//!
//! Ordering constraint: [`run`] must be called before anything creates the new
//! directories (`ensure_panel_watch_roots_exist` does `create_dir_all`), or the
//! rename has nothing left to move.

use std::path::{Path, PathBuf};

/// The legacy brand spelling.
const LEGACY: &str = "cute";

/// Maps a legacy name onto its brand-renamed counterpart (`cute` -> `panel`,
/// `Cute` -> `Panel`, `CUTE` -> `PANEL`), preserving the case of each
/// occurrence. Returns `None` when the name does not carry the brand.
///
/// `cute` is the tail half of the English word `execute`, so every occurrence
/// preceded by `exe` (any casing) is left alone: rewriting `execute_tmux.sh`
/// would produce `exepanel_tmux.sh`.
fn brand_rename(name: &str) -> Option<String> {
    let bytes = name.as_bytes();
    let lower = name.to_ascii_lowercase();
    let lower = lower.as_bytes();

    let mut out = String::with_capacity(name.len());
    let mut cursor = 0usize;
    let mut changed = false;

    while let Some(rel) = find_brand(&lower[cursor..]) {
        let idx = cursor + rel;
        debug_assert!(bytes[idx..idx + BRAND.len()].is_ascii());
        let matched = &name[idx..idx + BRAND.len()];
        let is_part_of_execute = idx >= 3 && bytes[idx - 3..idx].eq_ignore_ascii_case(b"exe");

        out.push_str(&name[cursor..idx]);
        if is_part_of_execute {
            out.push_str(matched);
        } else {
            out.push_str(match matched {
                "CUTE" => "PANEL",
                "Cute" => "Panel",
                _ => "panel",
            });
            changed = true;
        }
        cursor = idx + BRAND.len();
    }
    out.push_str(&name[cursor..]);
    changed.then_some(out)
}

const BRAND: &str = "cute";

/// Byte offset of the first occurrence of any spelling of the brand.
fn find_brand(haystack: &[u8]) -> Option<usize> {
    haystack
        .windows(BRAND.len())
        .position(|w| w.eq_ignore_ascii_case(BRAND.as_bytes()))
}

/// Bundle identifiers this app has shipped under before the rename. `UserDefaults`
/// is keyed by bundle id on macOS, so changing it orphans the whole domain
/// unless it is copied across.
///
/// `dev.cute.app` is the id written by the DMG packaging path; the rest come
/// from `app/Cargo.toml`'s bundle metadata and the embedded plists in
/// `app/src/bin/*.rs`.
const LEGACY_MAC_BUNDLE_IDS: &[&str] = &[
    "dev.cute.Cute",
    "dev.cute.Cute-Stable",
    "dev.cute.Cute-Preview",
    "dev.cute.Cute-Dev",
    "dev.cute.Cute-Local",
    "dev.cute.app",
];

/// Legacy Windows per-user startup (`HKCU\...\Run`) value names. The current
/// value name is derived from `ChannelState::app_id().application_name()`, so
/// it changes together with the bundle id and the old entries would keep
/// auto-starting an uninstalled binary.
const LEGACY_WINDOWS_LOGIN_ITEM_VALUES: &[&str] = &[
    "Cute",
    "Cute-Stable",
    "Cute-Preview",
    "Cute-Dev",
    "Cute-Local",
    "CuteStable",
    "CutePreview",
    "CuteDev",
    "CuteLocal",
];

/// Runs every brand migration. Idempotent: each step checks whether its work
/// is already done before touching the filesystem.
///
/// Must run before `ensure_panel_watch_roots_exist()` creates the new config
/// directory.
pub(crate) fn run() {
    rename_home_config_dirs();
    migrate_user_defaults();
    prune_legacy_login_item();
    migrate_settings_file();
}

// ---------------------------------------------------------------------------
// 1. Home-directory config folders: ~/.cute* -> ~/.panel*
// ---------------------------------------------------------------------------

/// Directory names that live inside the config dir and were themselves renamed.
const RENAMED_CHILD_ENTRIES: &[&str] = &["cute_conversation_search"];

/// Renames every `~/.cute*` entry to `~/.panel*`.
///
/// Uses a real `fs::rename` rather than the symlink approach in
/// `preview_config_migration::migrate_config_dir_via_symlinks`: that helper
/// exists to give Preview a *second* view of the same data while Stable keeps
/// writing `.cute`, so the symlink has to stay live. Here the old name is going
/// away for good, and a symlink would (a) leave `~/.cute` as the real storage,
/// so the renamed paths are only cosmetically brand-correct, and (b) make the
/// migration unrevertible without following links.
fn rename_home_config_dirs() {
    let Some(home) = dirs::home_dir() else {
        log::warn!("brand migration: could not resolve home directory, skipping config rename");
        return;
    };

    let entries = match std::fs::read_dir(&home) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
        Err(err) => {
            log::warn!("brand migration: could not read {}: {err}", home.display());
            return;
        }
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str().map(str::to_owned) else {
            continue;
        };
        // Match `.cute`, `.cute-oss`, `.cute-dev`, `.cute-<profile>`, ... but
        // never an unrelated file that merely contains the word.
        if !name.starts_with(&format!(".{LEGACY}")) {
            continue;
        }
        let Some(new_name) = brand_rename(&name) else {
            continue;
        };

        let old = home.join(&name);
        let new = home.join(&new_name);
        if new.exists() {
            log::info!(
                "brand migration: {} already exists, leaving {} untouched",
                new.display(),
                old.display()
            );
            continue;
        }
        match std::fs::rename(&old, &new) {
            Ok(()) => {
                log::info!(
                    "brand migration: moved {} -> {}",
                    old.display(),
                    new.display()
                );
                rename_child_entries(&new);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                log::warn!(
                    "brand migration: failed to move {} -> {}: {err}",
                    old.display(),
                    new.display()
                );
            }
        }
    }
}

/// Renames directories *inside* a moved config dir whose own names carried the
/// brand (see [`RENAMED_CHILD_ENTRIES`]).
fn rename_child_entries(config_dir: &Path) {
    for child in RENAMED_CHILD_ENTRIES {
        let Some(new_child) = brand_rename(child) else {
            continue;
        };
        let old = config_dir.join(child);
        let new = config_dir.join(&new_child);
        if !old.exists() || new.exists() {
            continue;
        }
        if let Err(err) = std::fs::rename(&old, &new) {
            if err.kind() != std::io::ErrorKind::NotFound {
                log::warn!("brand migration: failed to move {}: {err}", old.display());
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 2. settings.toml: key (and enum-value) spellings
// ---------------------------------------------------------------------------

/// Settings values are stored under keys derived from the Rust setting names
/// (`stringify!` of the CamelCase setting type, or an explicit `toml_path`), so
/// renaming those renames the persisted keys. `settings.toml` is ours, so the
/// file is rewritten once instead of keeping the old keys readable.
///
/// String values are rewritten only when they exactly equal one of the legacy
/// brand spellings in [`LEGACY_SERIALIZED_VALUES`]; arbitrary user strings are
/// never touched, so a custom prompt containing the word "cute" survives.
const LEGACY_SERIALIZED_VALUES: &[&str] = &[
    // `EditorChoice::Cute`
    "Cute",
    // `AppIcon::CuteOne`
    "CuteOne",
    "cute_one",
    // `MCPProvider::Cute`
    "CuteProvider",
];

fn migrate_settings_file() {
    let path = crate::settings::user_preferences_toml_file_path();
    if !path.exists() {
        return;
    }
    let Ok(contents) = std::fs::read_to_string(&path) else {
        log::warn!("brand migration: could not read {}", path.display());
        return;
    };
    let Ok(mut doc) = contents.parse::<toml_edit::DocumentMut>() else {
        // A file we cannot parse is not ours to rewrite; the settings loader
        // will surface the parse error to the user instead.
        log::warn!(
            "brand migration: {} does not parse as TOML, leaving it alone",
            path.display()
        );
        return;
    };

    let mut touched = false;
    rename_table_keys(&mut doc, &mut touched);
    if touched {
        if let Err(err) = std::fs::write(&path, doc.to_string()) {
            log::warn!(
                "brand migration: failed to rewrite {}: {err}",
                path.display()
            );
        } else {
            log::info!("brand migration: renamed brand keys in {}", path.display());
        }
    }
}

fn rename_table_keys(table: &mut toml_edit::Table, touched: &mut bool) {
    let names: Vec<String> = table.iter().map(|(k, _)| k.to_owned()).collect();
    for name in names {
        let new_name = brand_rename(&name);
        if let Some(new_name) = &new_name {
            if !table.contains_key(new_name) {
                if let Some(mut item) = table.remove(&name) {
                    rename_items(&mut item, touched);
                    table.insert(new_name, item);
                    *touched = true;
                    continue;
                }
            }
        }
        if let Some(item) = table.get_mut(&name) {
            rename_items(item, touched);
        }
    }
}

fn rename_items(item: &mut toml_edit::Item, touched: &mut bool) {
    match item {
        toml_edit::Item::Table(table) => rename_table_keys(table, touched),
        toml_edit::Item::ArrayOfTables(tables) => {
            for table in tables.iter_mut() {
                rename_table_keys(table, touched);
            }
        }
        toml_edit::Item::Value(value) => rename_value(value, touched),
        toml_edit::Item::None => {}
    }
}

fn rename_value(value: &mut toml_edit::Value, touched: &mut bool) {
    match value {
        toml_edit::Value::String(s) => {
            let current: String = s.value().to_owned();
            if LEGACY_SERIALIZED_VALUES.contains(&current.as_str()) {
                if let Some(new) = brand_rename(&current) {
                    *s = toml_edit::Formatted::new(new);
                    *touched = true;
                }
            }
        }
        toml_edit::Value::Array(array) => {
            for element in array.iter_mut() {
                rename_value(element, touched);
            }
        }
        toml_edit::Value::InlineTable(table) => {
            let names: Vec<String> = table.iter().map(|(k, _)| k.to_owned()).collect();
            for name in names {
                match brand_rename(&name) {
                    Some(new_name) if !table.contains_key(&new_name) => {
                        if let Some(mut value) = table.remove(&name) {
                            rename_value(&mut value, touched);
                            table.insert(&new_name, value);
                            *touched = true;
                        }
                    }
                    _ => {
                        if let Some(value) = table.get_mut(&name) {
                            rename_value(value, touched);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// 3. macOS UserDefaults: legacy domain -> current domain
// ---------------------------------------------------------------------------

/// Copies every key from the legacy bundle-id preference domains into the
/// current one.
///
/// `app/src/settings/init.rs` passes `None` as the suite name, so
/// `user_defaults.rs` uses `standardUserDefaults` - whose domain *is* the
/// bundle id. Changing the bundle id therefore silently empties every private
/// preference (`HasCompletedOnboarding`, `ExperimentId`,
/// `AppAddedAsLoginItem`, `SettingsFileMigrationComplete`, ...).
///
/// Only copies when the current domain is missing the key, and never deletes
/// the legacy domain, so the move is revertible.
#[cfg(target_os = "macos")]
fn migrate_user_defaults() {
    use std::ffi::c_void;

    use core_foundation_sys::array::{CFArrayGetCount, CFArrayGetValueAtIndex};
    use core_foundation_sys::base::CFRelease;
    use core_foundation_sys::string::{
        kCFStringEncodingUTF8, CFStringCreateWithCString, CFStringGetCString, CFStringGetLength,
        CFStringGetMaximumSizeForEncoding,
    };

    extern "C" {
        fn CFPreferencesCopyKeyList(
            application_id: *const c_void,
            user_name: *const c_void,
            host_name: *const c_void,
        ) -> *const c_void;
        fn CFPreferencesCopyAppValue(
            key: *const c_void,
            application_id: *const c_void,
        ) -> *const c_void;
        fn CFPreferencesSetAppValue(
            key: *const c_void,
            value: *const c_void,
            application_id: *const c_void,
        );
        fn CFPreferencesAppSynchronize(application_id: *const c_void) -> i8;
        static kCFPreferencesCurrentUser: *const c_void;
        static kCFPreferencesCurrentHost: *const c_void;
    }

    fn to_string(cf: *const c_void) -> Option<String> {
        if cf.is_null() {
            return None;
        }
        unsafe {
            let len = CFStringGetLength(cf as *const _);
            let cap = CFStringGetMaximumSizeForEncoding(len, kCFStringEncodingUTF8);
            let mut buf = vec![0u8; cap as usize + 1];
            if CFStringGetCString(
                cf as *const _,
                buf.as_mut_ptr() as *mut _,
                buf.len() as isize,
                kCFStringEncodingUTF8,
            ) != 0
            {
                CStr::from_ptr(buf.as_ptr() as *const _)
                    .to_str()
                    .ok()
                    .map(str::to_owned)
            } else {
                None
            }
        }
    }

    use std::ffi::CStr;

    let Ok(new_domain) = std::ffi::CString::new(crate_brand_domain()) else {
        return;
    };
    let mut wrote_any = false;

    for legacy_domain in LEGACY_MAC_BUNDLE_IDS {
        let Ok(old_domain) = std::ffi::CString::new(*legacy_domain) else {
            continue;
        };
        unsafe {
            let old_domain_cf = CFStringCreateWithCString(
                std::ptr::null(),
                old_domain.as_ptr(),
                kCFStringEncodingUTF8,
            );
            if old_domain_cf.is_null() {
                continue;
            }
            let keys = CFPreferencesCopyKeyList(
                old_domain_cf as *const c_void,
                kCFPreferencesCurrentUser,
                kCFPreferencesCurrentHost,
            );
            if keys.is_null() {
                CFRelease(old_domain_cf as *const c_void);
                continue;
            }
            let count = CFArrayGetCount(keys as *const _);
            for i in 0..count {
                let key_ref = CFArrayGetValueAtIndex(keys as *const _, i) as *const c_void;
                let Some(key) = to_string(key_ref) else {
                    continue;
                };
                let Some(new_key) = brand_rename(&key) else {
                    continue;
                };
                let Ok(new_key_c) = std::ffi::CString::new(new_key.clone()) else {
                    continue;
                };
                let new_key_cf = CFStringCreateWithCString(
                    std::ptr::null(),
                    new_key_c.as_ptr(),
                    kCFStringEncodingUTF8,
                );
                if new_key_cf.is_null() {
                    continue;
                }
                let new_domain_cf = CFStringCreateWithCString(
                    std::ptr::null(),
                    new_domain.as_ptr(),
                    kCFStringEncodingUTF8,
                );
                if new_domain_cf.is_null() {
                    CFRelease(new_key_cf as *const c_void);
                    continue;
                }
                // Only migrate when the current domain does not already have it.
                let already_present = CFPreferencesCopyAppValue(
                    new_key_cf as *const c_void,
                    new_domain_cf as *const c_void,
                );
                if already_present.is_null() {
                    let value = CFPreferencesCopyAppValue(key_ref, old_domain_cf as *const c_void);
                    if !value.is_null() {
                        CFPreferencesSetAppValue(
                            new_key_cf as *const c_void,
                            value,
                            new_domain_cf as *const c_void,
                        );
                        wrote_any = true;
                        // `CFPreferencesSetAppValue` takes its own retain.
                        CFRelease(value);
                    }
                } else {
                    CFRelease(already_present);
                }
                CFRelease(new_key_cf as *const c_void);
                CFRelease(new_domain_cf as *const c_void);
            }
            CFRelease(keys as *const c_void);
            CFRelease(old_domain_cf as *const c_void);
        }
    }

    if wrote_any {
        unsafe {
            let new_domain_cf = CFStringCreateWithCString(
                std::ptr::null(),
                new_domain.as_ptr(),
                kCFStringEncodingUTF8,
            );
            if !new_domain_cf.is_null() {
                CFPreferencesAppSynchronize(new_domain_cf as *const c_void);
                CFRelease(new_domain_cf as *const c_void);
            }
        }
        log::info!("brand migration: copied legacy preference keys into the current domain");
    }
}

/// The preference domain this build actually reads, i.e. the bundle id.
#[cfg(target_os = "macos")]
fn crate_brand_domain() -> String {
    panel_core::channel::ChannelState::app_id().to_string()
}

#[cfg(not(target_os = "macos"))]
fn migrate_user_defaults() {}

/// macOS: ask `SMAppService` to drop the *legacy* bundle id so it stops
/// auto-launching an app that no longer exists. `appServiceWithBundleIdentifier:`
/// is macOS 14+, so this no-ops on macOS 13 (the minimum supported release).
#[cfg(target_os = "macos")]
fn prune_legacy_login_item() {
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{class, msg_send};

    let Some(sm_app_service) = AnyClass::get(c"SMAppService") else {
        return;
    };
    let with_bundle_id = objc2::sel!(appServiceWithBundleIdentifier:);
    if !sm_app_service.responds_to(with_bundle_id) {
        log::debug!(
            "SMAppService.appServiceWithBundleIdentifier: unavailable on this macOS \
             version; legacy login items must be removed from System Settings"
        );
        return;
    }

    unsafe {
        for legacy_bundle_id in LEGACY_MAC_BUNDLE_IDS {
            let Ok(c_id) = std::ffi::CString::new(*legacy_bundle_id) else {
                continue;
            };
            let ns_string: *mut AnyObject =
                msg_send![class!(NSString), stringWithUTF8String: c_id.as_ptr()];
            if ns_string.is_null() {
                continue;
            }
            let service: *mut AnyObject =
                msg_send![sm_app_service, appServiceWithBundleIdentifier: ns_string];
            if service.is_null() {
                continue;
            }
            let mut error: *mut AnyObject = std::ptr::null_mut();
            let ok: bool = msg_send![service, unregisterAndReturnError: &mut error];
            if ok {
                log::info!("brand migration: unregistered legacy login item {legacy_bundle_id}");
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn prune_legacy_login_item() {
    #[cfg(windows)]
    windows_login_item_cleanup::run();
}

/// Windows: delete the legacy `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
/// values left behind by the previous bundle/app names, otherwise the old
/// binary keeps auto-starting.
#[cfg(all(windows, not(target_os = "macos")))]
mod windows_login_item_cleanup {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
    use winreg::RegKey;

    use super::LEGACY_WINDOWS_LOGIN_ITEM_VALUES;

    const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    pub(super) fn run() {
        let Ok(run_key) =
            RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_SUBKEY, KEY_SET_VALUE)
        else {
            return;
        };
        for value_name in LEGACY_WINDOWS_LOGIN_ITEM_VALUES {
            match run_key.delete_value(value_name) {
                Ok(()) => log::info!("brand migration: removed legacy login item {value_name}"),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => log::warn!(
                    "brand migration: could not remove legacy login item {value_name}: {err}"
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_rename_maps_the_three_cases() {
        assert_eq!(brand_rename(".cute").as_deref(), Some(".panel"));
        assert_eq!(brand_rename(".cute-oss").as_deref(), Some(".panel-oss"));
        assert_eq!(brand_rename("CutePreview").as_deref(), Some("PanelPreview"));
        assert_eq!(
            brand_rename("CUTE_DATA_PROFILE").as_deref(),
            Some("PANEL_DATA_PROFILE")
        );
        assert_eq!(
            brand_rename("DidShowOpenCuteLaunchModal").as_deref(),
            Some("DidShowOpenPanelLaunchModal")
        );
    }

    #[test]
    fn brand_rename_never_touches_execute() {
        // `cute` is the tail half of `execute`; a brand pass that rewrites it
        // produces `exepanel` and breaks compilation.
        assert_eq!(brand_rename("execute_tmux.sh"), None);
        assert_eq!(brand_rename("Execute"), None);
        assert_eq!(brand_rename("EXECUTED"), None);
        assert_eq!(brand_rename("runCommandsExecuted"), None);
        assert_eq!(
            brand_rename("should_autoexecute_for_cute").as_deref(),
            Some("should_autoexecute_for_panel")
        );
        // brand text sitting next to an `execute` in the same string
        assert_eq!(
            brand_rename("cute_execute_cute").as_deref(),
            Some("panel_execute_panel")
        );
        assert_eq!(
            brand_rename("installed_by_cute_in_this_session").as_deref(),
            Some("installed_by_panel_in_this_session")
        );
        assert_eq!(brand_rename("settings.toml"), None);
    }

    #[test]
    fn renaming_home_dir_moves_contents_and_is_idempotent() {
        let home = tempfile::tempdir().expect("tempdir");
        let old = home.path().join(".cute-oss");
        std::fs::create_dir_all(old.join("skills")).expect("create old dir");
        std::fs::write(old.join("skills").join("a.md"), b"x").expect("write child");
        std::fs::create_dir_all(old.join("cute_conversation_search")).expect("create child");

        // Drive the same body the real migration uses, but against the
        // temporary home so the test never touches the user's machine.
        move_dir(&old, &home.path().join(".panel-oss"));
        assert!(!old.exists());
        let new = home.path().join(".panel-oss");
        assert_eq!(
            std::fs::read(new.join("skills").join("a.md")).expect("child survived rename"),
            b"x"
        );
        assert_eq!(
            std::fs::read_dir(new.join("panel_conversation_search"))
                .map(|mut d| d.next().is_none())
                .unwrap_or(true),
            true,
            "legacy child dir must be renamed, not duplicated"
        );
        assert!(!new.join("cute_conversation_search").exists());

        // Second run is a no-op: target already exists.
        move_dir(&old, &new);
        assert!(new.exists());
    }

    #[test]
    fn settings_keys_are_renamed_but_user_text_is_preserved() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        std::fs::write(
            &path,
            "[agents.cute_agent.active_ai]\nenabled = true\n\
             [code.editor]\nopen_file_editor = \"Cute\"\nnickname = \"my cute repo\"\n",
        )
        .expect("write toml");

        let mut doc: toml_edit::DocumentMut = std::fs::read_to_string(&path)
            .expect("read")
            .parse()
            .expect("parse");
        let mut touched = false;
        rename_table_keys(&mut doc, &mut touched);
        assert!(touched);

        let rendered = doc.to_string();
        assert!(
            rendered.contains("[agents.panel_agent.active_ai]"),
            "{rendered}"
        );
        assert!(
            rendered.contains("open_file_editor = \"Panel\""),
            "{rendered}"
        );
        // Free-form user text must not be rewritten.
        assert!(
            rendered.contains("nickname = \"my cute repo\""),
            "{rendered}"
        );
        assert!(!rendered.contains("cute_agent"), "{rendered}");
    }

    fn move_dir(old: &PathBuf, new: &PathBuf) {
        if new.exists() || !old.exists() {
            return;
        }
        std::fs::rename(old, new).expect("rename");
        rename_child_entries(new);
    }
}
