//! What the rename from Local Obsidian to Local Notebook left behind.
//!
//! The product was called Local Obsidian, and its per-user folders and environment variables with
//! it. This module does two things, both quietly and both safe to run on every start:
//!
//! * [`crate::system::migrate_old_names`] moves each old-named folder (preferences, the AI connections, the updater's
//!   data and cache, the portable data folder) to its new name, once. It never overwrites: when the
//!   new folder exists the old one is left alone, and when the move has to be a copy (another
//!   volume, a file still open) the old folder stays as it was. Every move is logged. The API keys
//!   in the OS keychain are copied to the new service name too. The settings folder that could not
//!   be moved stays in use under its old name ([`settings_dir`]) until a start moves it.
//! * [`env_var_os`] reads `LOCALNOTEBOOK_<NAME>` and falls back to the old `LOCALOBSIDIAN_<NAME>`.
//!
//! The notes are not touched: a vault is the user's folder and keeps its `.openobsidian/` state.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::suite_entry::APP;

/// The app's own folder inside the platform's settings folder.
const SETTINGS: &str = if cfg!(any(windows, target_os = "macos")) { "LocalNotebook" } else { "localnotebook" };

/// `(new, old)` for each folder-name convention: the app folder on Windows and macOS, the XDG
/// folder on Linux, the updater's per-user folder (the display name on Windows and macOS) and the
/// portable data folder beside the executable.
const NAMES: [(&str, &str); 4] = [
    ("LocalNotebook", "LocalObsidian"),
    ("localnotebook", "localobsidian"),
    ("Local Notebook", "Local Obsidian"),
    ("LocalNotebookData", "LocalObsidianData"),
];

/// How deep [`copy_tree`] follows folders: settings are a few levels deep at most.
const MAX_DEPTH: u32 = 16;

/// What [`migrate_dir`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// There is no old folder, or the new one exists already: nothing to do.
    Nothing,
    /// The old folder was renamed to the new one.
    Moved,
    /// The contents were copied; the old folder is still there.
    Copied,
    /// Neither worked; the old folder is untouched and the next start tries again.
    Failed(String),
}

/// An environment variable of this app: `LOCALNOTEBOOK_<name>`, else the old `LOCALOBSIDIAN_<name>`.
pub fn env_var_os(name: &str) -> Option<OsString> {
    std::env::var_os(format!("LOCALNOTEBOOK_{name}")).or_else(|| std::env::var_os(format!("LOCALOBSIDIAN_{name}")))
}

/// [`env_var_os`] as text; `None` when unset or not Unicode.
pub fn env_var(name: &str) -> Option<String> {
    env_var_os(name).and_then(|value| value.into_string().ok())
}

/// The folder the old name used in place of `new` (the last component swapped), when `new` carries
/// one of the app's folder names.
pub fn old_dir_of(new: &Path) -> Option<PathBuf> {
    let name = new.file_name()?.to_str()?;
    let (_, old) = NAMES.iter().find(|(current, _)| *current == name)?;
    Some(new.with_file_name(old))
}

/// Whether the old-named folder is still in the place of `new`: its move failed and the next start tries again. Until
/// then nobody may make `new`, or the old one would have nowhere to go.
pub fn waits_to_move(new: &Path) -> bool {
    std::fs::symlink_metadata(new).is_err() && old_dir_of(new).is_some_and(|old| old.is_dir())
}

/// Where the app's settings folder is, by platform convention.
pub fn config_dir() -> Option<PathBuf> {
    crate::system::config_dir().map(|dir| dir.join(SETTINGS))
}

/// The app's settings folder in use: [`config_dir`], or the old-named one while it [waits](waits_to_move), so the
/// person's settings are still found, and what this run writes moves along with them.
pub fn settings_dir() -> Option<PathBuf> {
    config_dir().map(|new| match old_dir_of(&new) {
        Some(old) if waits_to_move(&new) => old,
        _ => new,
    })
}

/// [`migrate_dir`] from the folder the old name used in place of `new`, when there is one.
pub fn migrate_from_old_name(new: &Path) -> Outcome {
    old_dir_of(new).map_or(Outcome::Nothing, |old| {
        // An interrupted copy left its staging folder beside the destination: it goes first, or a
        // rename that succeeds would keep it around forever (the copy path's cleanup never runs).
        clear_stale_stages(new);
        migrate_dir(&old, new)
    })
}

/// Move `old` to `new`, once: only when `old` is a folder and `new` doesn't exist. A rename on one
/// volume; otherwise the contents are copied to a staging folder beside `new` that is renamed into
/// place when complete, so `new` never exists half-copied. Nothing at `new` is ever replaced.
pub fn migrate_dir(old: &Path, new: &Path) -> Outcome {
    migrate_dir_with(old, new, rename_path)
}

/// The real rename, as a plain function: [`std::fs::rename`] is generic over `AsRef<Path>` and does
/// not satisfy the higher-ranked closure the copy path is tested with.
fn rename_path(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

/// [`migrate_dir`] with the rename passed in, so both the copy path (another volume, a file held
/// open) and the race that ends in [`Outcome::Nothing`] can be tested.
fn migrate_dir_with(old: &Path, new: &Path, rename: impl Fn(&Path, &Path) -> std::io::Result<()>) -> Outcome {
    if !old.is_dir() || std::fs::symlink_metadata(new).is_ok() {
        return Outcome::Nothing;
    }
    if let Some(parent) = new.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        log::warn!("couldn't move {} to {}: {e}", old.display(), new.display());
        return Outcome::Failed(e.to_string());
    }
    if rename(old, new).is_ok() {
        log::info!("moved the Local Obsidian folder {} to {}", old.display(), new.display());
        return Outcome::Moved;
    }
    // `migrate_from_old_name` sweeps a staging folder left by an interrupted copy before it tries
    // the rename; a direct call to this function gets the same before the copy starts.
    clear_stale_stages(new);
    let stage = stage_of(new);
    let copied = copy_tree(old, &stage, 0).and_then(|()| {
        if std::fs::symlink_metadata(new).is_ok() {
            Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "the new folder appeared meanwhile"))
        } else {
            rename(&stage, new)
        }
    });
    match copied {
        Ok(()) => {
            log::info!("copied the Local Obsidian folder {} to {} (the old one stays)", old.display(), new.display());
            Outcome::Copied
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&stage);
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                return Outcome::Nothing;
            }
            log::warn!("couldn't copy {} to {}: {e}; the old settings stay where they are", old.display(), new.display());
            Outcome::Failed(e.to_string())
        }
    }
}

/// Where a copy lands before being renamed into place: beside `new`, named after it and this
/// process, so two instances never write the same staging folder.
fn stage_of(new: &Path) -> PathBuf {
    let name = new.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    new.with_file_name(format!(".{name}.migrating-{}", std::process::id()))
}

/// Removes the staging folders an interrupted copy left beside `new`: same parent, same name, the
/// `.{name}.migrating-<pid>` shape [`stage_of`] writes, and nothing else — a file, a folder with a
/// name that only looks similar, or the staging of another destination is left alone. Another
/// instance copying this same folder right now would be interrupted; its copy is logged as failed
/// and tried again next start.
fn clear_stale_stages(new: &Path) {
    let (Some(parent), Some(name)) = (new.parent(), new.file_name().and_then(|n| n.to_str())) else { return };
    let prefix = format!(".{name}.migrating-");
    let Ok(entries) = std::fs::read_dir(parent) else { return };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else { continue };
        let Some(pid) = file_name.strip_prefix(&prefix) else { continue };
        if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Copy the folder `from` to the new folder `to`: plain files and folders only (links are skipped).
fn copy_tree(from: &Path, to: &Path, depth: u32) -> std::io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(std::io::Error::other(format!("{} is nested too deep", from.display())));
    }
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &target, depth.saturating_add(1))?;
        } else if kind.is_file() {
            let mut src = std::fs::File::open(entry.path())?;
            let mut dst = std::fs::OpenOptions::new().write(true).create_new(true).open(&target)?;
            std::io::copy(&mut src, &mut dst)?;
            dst.sync_all()?;
            // A plain copy takes the contents and the default mode with them. On Unix the mode
            // carries the executable bit the updater's tarball installs need (`<data>/apps/…`), so
            // it is copied over; on Windows the read-only bit lives in the attributes and a new
            // file inherits its folder's permissions, so there is nothing to carry.
            #[cfg(unix)]
            if let Ok(meta) = entry.metadata()
                && let Err(e) = std::fs::set_permissions(&target, meta.permissions())
            {
                // The contents are there already: a mode that could not be copied is logged, not fatal.
                log::warn!("copied {} but not its permissions: {e}", target.display());
            }
        }
    }
    Ok(())
}

/// The folders this version reads and writes beside the executable: the updater's records, logs and
/// downloads (under the portable root when `portable.txt` is there) and the portable root itself.
pub fn dirs_beside(exe: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(paths) = craft_update::Paths::for_exe(&APP, exe) {
        dirs.push(paths.data);
        dirs.push(paths.cache);
    }
    if let Some(exe_dir) = exe.parent() {
        dirs.push(exe_dir.join("LocalNotebookData"));
    }
    // On Windows the updater's data and cache folders are the same one.
    dirs.dedup();
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::folder as temp;

    fn old_folder(root: &Path, name: &str) -> PathBuf {
        let old = root.join(name);
        std::fs::create_dir_all(old.join("logs")).expect("old folder");
        std::fs::write(old.join("prefs.json"), b"{\"theme\":\"dark\"}").expect("prefs");
        std::fs::write(old.join("logs").join("update.log"), b"log").expect("log");
        old
    }

    #[test]
    fn the_old_name_of_each_folder_convention() {
        for (new, old) in NAMES {
            assert_eq!(old_dir_of(Path::new("/a").join(new).as_path()), Some(PathBuf::from("/a").join(old)));
        }
        assert_eq!(old_dir_of(Path::new("/a/Other")), None);
    }

    #[test]
    fn an_old_folder_is_moved_to_the_new_name_with_its_contents() {
        let root = temp("moved");
        let old = old_folder(&root, "LocalObsidian");
        let new = root.join("LocalNotebook");
        assert_eq!(migrate_from_old_name(&new), Outcome::Moved);
        assert!(!old.exists());
        assert_eq!(std::fs::read(new.join("prefs.json")).expect("prefs"), b"{\"theme\":\"dark\"}");
        assert_eq!(std::fs::read(new.join("logs/update.log")).expect("log"), b"log");
        // One time: a second start finds the new folder and does nothing.
        assert_eq!(migrate_from_old_name(&new), Outcome::Nothing);
    }

    #[test]
    fn every_name_convention_migrates() {
        for (n, (new, old)) in NAMES.into_iter().enumerate() {
            // A root of its own each time: Windows and macOS folders ignore case, so
            // `LocalNotebook` and `localnotebook` would be the same folder.
            let root = temp(&format!("all{n}"));
            old_folder(&root, old);
            assert_eq!(migrate_from_old_name(&root.join(new)), Outcome::Moved, "{old} -> {new}");
            assert!(root.join(new).join("prefs.json").is_file(), "{new}");
            assert!(!root.join(old).exists(), "{old}");
        }
    }

    #[test]
    fn an_existing_new_folder_is_never_overwritten() {
        let root = temp("exists");
        let old = old_folder(&root, "LocalObsidian");
        let new = root.join("LocalNotebook");
        std::fs::create_dir_all(&new).expect("new folder");
        std::fs::write(new.join("prefs.json"), b"new").expect("prefs");
        assert_eq!(migrate_dir(&old, &new), Outcome::Nothing);
        assert_eq!(std::fs::read(new.join("prefs.json")).expect("prefs"), b"new");
        assert!(old.join("prefs.json").is_file(), "the old folder stays");
    }

    #[test]
    fn no_old_folder_is_not_an_error_and_creates_nothing() {
        let root = temp("none");
        assert_eq!(migrate_from_old_name(&root.join("LocalNotebook")), Outcome::Nothing);
        assert!(!root.join("LocalNotebook").exists());
    }

    #[test]
    fn a_plain_file_with_the_old_name_is_not_a_folder_to_move() {
        let root = temp("file");
        std::fs::write(root.join("LocalObsidian"), b"x").expect("file");
        assert_eq!(migrate_from_old_name(&root.join("LocalNotebook")), Outcome::Nothing);
        assert!(!root.join("LocalNotebook").exists());
    }

    /// A rename that fails the first time (another volume, a file held open) and really renames
    /// after that, so a copy is taken and placed.
    fn cross_volume_once() -> impl Fn(&Path, &Path) -> std::io::Result<()> {
        let calls = std::cell::Cell::new(0);
        move |from: &Path, to: &Path| {
            let n = calls.get() + 1;
            calls.set(n);
            if n == 1 {
                Err(std::io::Error::other(format!("cross-device: {} -> {}", from.display(), to.display())))
            } else {
                std::fs::rename(from, to)
            }
        }
    }

    fn stages(root: &Path, name: &str) -> Vec<String> {
        let prefix = format!(".{name}.migrating-");
        std::fs::read_dir(root)
            .expect("dir")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(&prefix))
            .collect()
    }

    #[test]
    fn the_copy_path_leaves_the_old_folder_and_a_complete_new_one() {
        let root = temp("copy");
        let old = old_folder(&root, "LocalObsidian");
        let new = root.join("LocalNotebook");
        assert_eq!(migrate_dir_with(&old, &new, cross_volume_once()), Outcome::Copied);
        assert_eq!(std::fs::read(new.join("prefs.json")).expect("prefs"), b"{\"theme\":\"dark\"}");
        assert_eq!(std::fs::read(new.join("logs/update.log")).expect("log"), b"log");
        assert!(old.join("prefs.json").is_file(), "the copy keeps the original");
        assert!(stages(&root, "LocalNotebook").is_empty(), "a staging folder stayed behind: {:?}", stages(&root, "LocalNotebook"));
    }

    #[test]
    fn a_folder_that_appears_during_the_copy_is_left_as_it_is() {
        let root = temp("raced");
        let old = old_folder(&root, "LocalObsidian");
        let new = root.join("LocalNotebook");
        let calls = std::cell::Cell::new(0);
        let rename = |_from: &Path, to: &Path| {
            let n = calls.get() + 1;
            calls.set(n);
            if n == 1 {
                return Err(std::io::Error::other("cross-device"));
            }
            // Another instance placed the folder while this one was copying.
            std::fs::create_dir_all(to)?;
            std::fs::write(to.join("theirs.json"), b"x")?;
            Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "the new folder appeared meanwhile"))
        };
        assert_eq!(migrate_dir_with(&old, &new, rename), Outcome::Nothing);
        assert!(new.join("theirs.json").is_file(), "the other instance's folder is kept as it is");
        assert!(old.join("prefs.json").is_file(), "the old folder stays");
        assert!(stages(&root, "LocalNotebook").is_empty(), "the staging folder stayed behind");
    }

    #[test]
    fn an_interrupted_copy_leaves_no_staging_folder_behind_the_next_time() {
        let root = temp("stale");
        let old = old_folder(&root, "LocalObsidian");
        let new = root.join("LocalNotebook");
        // What a killed copy left: this destination's own staging, the staging of another
        // destination, and a name that only looks like a staging folder.
        let stale = root.join(".LocalNotebook.migrating-4242");
        std::fs::create_dir_all(stale.join("half")).expect("stale");
        let other = root.join(".LocalObsidian.migrating-4242");
        std::fs::create_dir_all(&other).expect("other");
        let lookalike = root.join(".LocalNotebook.migrating-not-a-pid");
        std::fs::create_dir_all(&lookalike).expect("lookalike");
        assert_eq!(migrate_dir_with(&old, &new, cross_volume_once()), Outcome::Copied);
        assert!(!stale.exists(), "the interrupted copy's staging folder is gone");
        assert!(other.is_dir(), "another destination's staging folder is left alone");
        assert!(lookalike.is_dir(), "a name that only looks like a staging folder is left alone");
    }

    /// The normal path: the copy of a previous start died, and this start's rename succeeds at
    /// once. The staging folder must not survive it (the copy path's cleanup never runs then).
    #[test]
    fn a_rename_that_succeeds_still_sweeps_the_staging_of_an_interrupted_copy() {
        let root = temp("stale-moved");
        old_folder(&root, "LocalObsidian");
        let new = root.join("LocalNotebook");
        let stale = root.join(".LocalNotebook.migrating-4242");
        std::fs::create_dir_all(stale.join("half")).expect("stale");
        let other = root.join(".LocalObsidian.migrating-4242");
        std::fs::create_dir_all(&other).expect("other");
        assert_eq!(migrate_from_old_name(&new), Outcome::Moved);
        assert!(!stale.exists(), "the interrupted copy's staging folder is gone");
        assert!(other.is_dir(), "another destination's staging folder is left alone");
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_keeps_the_mode_of_the_files() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp("mode");
        let old = old_folder(&root, "LocalObsidian");
        let tool = old.join("apps").join("localnotebook");
        std::fs::create_dir_all(old.join("apps")).expect("apps");
        std::fs::write(&tool, b"#!/bin/sh\n").expect("tool");
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        copy_tree(&old, &root.join("dst"), 0).expect("copy");
        let copied = root.join("dst").join("apps").join("localnotebook");
        assert_eq!(std::fs::metadata(&copied).expect("meta").permissions().mode() & 0o111, 0o111, "the executable bit survives");
    }

    #[test]
    fn a_portable_install_migrates_the_folder_beside_the_executable() {
        let root = temp("portable");
        std::fs::write(root.join("portable.txt"), b"").expect("portable");
        let dirs = dirs_beside(&root.join("localnotebook.exe"));
        let portable = root.join("LocalNotebookData");
        assert!(dirs.contains(&portable), "the portable root is not visited: {dirs:?}");
        assert!(dirs.contains(&portable.join("data")), "the updater's portable data folder is not visited: {dirs:?}");
        // The old portable folder beside the executable is the one that moves, with what it holds.
        let old = root.join("LocalObsidianData");
        std::fs::create_dir_all(old.join("logs")).expect("old");
        std::fs::write(old.join("logs").join("update.log"), b"log").expect("log");
        assert_eq!(migrate_from_old_name(&portable), Outcome::Moved);
        assert_eq!(std::fs::read(portable.join("logs/update.log")).expect("log"), b"log");
        assert!(!old.exists());
    }

    /// An old folder that could not be moved stays in use, whole, and nothing makes the new one: the next start moves
    /// it with all that was written meanwhile.
    #[test]
    fn a_settings_folder_that_waits_to_be_moved_stays_in_use() {
        let new = config_dir().expect("a folder");
        let old = old_dir_of(&new).expect("an old name");
        assert_eq!((settings_dir(), waits_to_move(&new)), (Some(new.clone()), false), "a first start");
        std::fs::create_dir_all(&old).expect("the old folder");
        std::fs::write(old.join("prefs.json"), r#"{"language":"es"}"#).expect("the old settings");
        assert_eq!((settings_dir(), waits_to_move(&new)), (Some(old.clone()), true));

        let open = || crate::prefs::Store::open(crate::prefs::Place::of_this_run());
        let mut store = open();
        assert_eq!(store.saved().language, "es");
        let prefs = crate::prefs::Prefs { zoom: 1.2, ..store.saved().clone() };
        store.save(&prefs).expect("saved");
        assert!(!new.exists(), "the new folder was made while the old one waits");

        assert_eq!(migrate_from_old_name(&new), Outcome::Moved);
        assert_eq!((settings_dir(), waits_to_move(&new)), (Some(new.clone()), false));
        assert_eq!(open().saved(), &prefs);
        // An old folder that came back (another version of the app) is not the one in use.
        std::fs::create_dir_all(&old).expect("the old folder");
        assert_eq!((settings_dir(), waits_to_move(&new)), (Some(new), false));
    }

    #[test]
    fn a_nested_too_deep_tree_is_refused_not_followed() {
        let root = temp("deep");
        let mut deep = root.join("src");
        for _ in 0..(MAX_DEPTH + 3) {
            deep = deep.join("d");
        }
        std::fs::create_dir_all(&deep).expect("deep");
        assert!(copy_tree(&root.join("src"), &root.join("dst"), 0).is_err());
    }
}
