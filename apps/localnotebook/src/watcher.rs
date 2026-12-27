//! Watching the vault folder so a note changed elsewhere shows up here.
//!
//! The OS tells us a file changed; deciding what that *means* is the interesting part, and it is
//! what this module does not do - it only collects and debounces, and the window decides:
//!
//! - **Our own writes are not news.** Autosave stages a dotfile ending in `.saving` beside the note and
//!   renames it; a save would come back as two events and reload the vault under the user's caret. The temp
//!   names are dropped here, and the note that was just written is filtered by the caller.
//! - **The state folder is not a note.** `.openobsidian/srs.json` changes on every review; a review
//!   session must not reload the vault.
//! - **Reading is not a change.** Linux reports each file that is opened, also by this window.
//! - **A burst is one change.** Editors and sync clients write in flurries; the events are collected
//!   and only a quiet moment counts as a change ([`Watcher::settled`]).
//!
//! Behind it is the `notify` crate (pure Rust bindings to the OS API: ReadDirectoryChangesW on
//! Windows, inotify on Linux, kqueue on macOS). It has no C code of its own.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use notify::event::{AccessKind, AccessMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

/// How long the folder has to stay quiet before a change is acted on.
pub const SETTLE: Duration = Duration::from_millis(300);

/// The vault's folder as the operating system sees it changing.
pub struct Watcher {
    /// Kept alive: dropping it stops the watch.
    _watcher: RecommendedWatcher,
    events: Receiver<notify::Result<Event>>,
    /// The paths seen since the last time the caller took them.
    changed: Vec<PathBuf>,
}

impl Watcher {
    /// Starts watching `root` (recursively). `None` when the platform refuses - a vault that cannot
    /// be watched still works, it just needs the Refresh item in the menu.
    pub fn start(root: &Path) -> Option<Self> {
        let (sender, events) = channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            // A closed receiver means the window is gone; dropping the event is fine.
            let _ = sender.send(event);
        })
        .map_err(|error| log::warn!("watch: cannot start: {error}"))
        .ok()?;
        watcher.watch(root, RecursiveMode::Recursive).map_err(|error| log::warn!("watch: cannot watch {}: {error}", root.display())).ok()?;
        Some(Self { _watcher: watcher, events, changed: Vec::new() })
    }

    /// Collects what the OS reported since the last call. Returns `true` when something worth
    /// reloading happened (the caller drains [`Self::changed`] after `SETTLE`).
    pub fn poll(&mut self) -> bool {
        let mut saw_something = false;
        while let Ok(event) = self.events.try_recv() {
            let Ok(event) = event else { continue };
            if only_read(event.kind) {
                continue;
            }
            for path in event.paths {
                if is_noise(&path) {
                    continue;
                }
                saw_something = true;
                if !self.changed.contains(&path) {
                    self.changed.push(path);
                }
            }
        }
        saw_something
    }

    /// The paths collected so far; the caller clears them by taking them.
    pub fn take(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.changed)
    }

    /// Whether the folder has been quiet long enough to act on what was collected.
    pub fn settled(since: Option<Instant>) -> bool {
        since.is_some_and(|at| at.elapsed() >= SETTLE)
    }
}

/// Whether somebody only opened or read the file. inotify tells of that too, and reading the vault again opens every
/// note: each reload would be the cause of the next one. (Who closes a file after writing did change it.)
fn only_read(kind: EventKind) -> bool {
    matches!(kind, EventKind::Access(access) if access != AccessKind::Close(AccessMode::Write))
}

/// Files that never mean "a note changed": the atomic write's temp file, the state folder, and
/// anything hidden (which the tree does not show either).
fn is_noise(path: &Path) -> bool {
    let name = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
    if name.starts_with('.') || name.ends_with(".saving") {
        return true;
    }
    path.components().any(|component| {
        let part = component.as_os_str().to_string_lossy();
        part == ".openobsidian" || part == ".git"
    })
}

/// Whether a changed path is a note the tree would list.
pub fn is_note_path(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("md")) && !is_noise(path)
}

/// Whether every changed path is the app's own write coming back: a file it wrote or moved away
/// (`own`), or a folder that holds one of them and is there now (writing a note back recreates the
/// folder it was in). A folder that is gone was moved or deleted by someone else, and is news.
pub fn all_own_writes(changed: &[PathBuf], own: &[PathBuf]) -> bool {
    !own.is_empty() && changed.iter().all(|path| own.iter().any(|written| path == written || (written.starts_with(path) && path.is_dir())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_a_write_back_recreated_is_an_own_write_and_a_gone_folder_is_not() {
        let root = crate::scratch::folder("watch-own");
        std::fs::create_dir_all(root.join("Pasta")).expect("folder");
        let own = root.join("Pasta").join("Nota.md");

        let mine = std::slice::from_ref(&own);
        assert!(all_own_writes(mine, mine));
        assert!(all_own_writes(&[root.join("Pasta"), own.clone()], mine), "the recreated folder is ours");
        assert!(!all_own_writes(&[root.join("Movida")], mine), "another folder is news");
        assert!(!all_own_writes(mine, &[]));
        // A rename: the old path, the new one and a rewritten note all come back as ours.
        let moved = [root.join("Velha.md"), root.join("Nova.md"), root.join("Outra.md")];
        assert!(all_own_writes(&moved, &moved));
        assert!(!all_own_writes(&[root.join("Velha.md"), root.join("Terceira.md")], &moved), "a note the rename did not touch is news");
        std::fs::remove_dir_all(root.join("Pasta")).expect("remove");
        assert!(!all_own_writes(&[root.join("Pasta")], mine), "a folder that went away is news");
    }

    #[test]
    fn the_atomic_writes_temp_file_is_noise() {
        assert!(is_noise(Path::new("/v/Nota/.Nota.md.saving")));
        assert!(is_noise(Path::new("/v/.openobsidian/srs.json")));
        assert!(is_noise(Path::new("/v/.rascunho.md")));
        assert!(!is_noise(Path::new("/v/Nota.md")));
    }

    #[test]
    fn only_markdown_notes_are_notes() {
        assert!(is_note_path(Path::new("/v/Nota.md")));
        assert!(is_note_path(Path::new("/v/Nota.MD")));
        assert!(!is_note_path(Path::new("/v/foto.png")));
        assert!(!is_note_path(Path::new("/v/.oculta.md")));
    }

    /// inotify tells of every file that is opened, and the reload that follows a change opens all of them.
    #[test]
    fn who_only_reads_a_note_changes_nothing() {
        use notify::event::{DataChange, ModifyKind};

        let (sender, events) = channel();
        let mut watcher = Watcher { _watcher: notify::recommended_watcher(|_| {}).expect("a watcher"), events, changed: Vec::new() };
        let mut saw = |kind| {
            sender.send(Ok(Event::new(kind).add_path(PathBuf::from("/v/Nota.md")))).expect("it listens");
            (watcher.poll(), watcher.take().len())
        };
        assert_eq!(saw(EventKind::Access(AccessKind::Open(AccessMode::Any))), (false, 0));
        assert_eq!(saw(EventKind::Access(AccessKind::Read)), (false, 0));
        assert_eq!(saw(EventKind::Access(AccessKind::Close(AccessMode::Read))), (false, 0));
        assert_eq!(saw(EventKind::Access(AccessKind::Close(AccessMode::Write))), (true, 1), "whoever wrote closed it");
        assert_eq!(saw(EventKind::Modify(ModifyKind::Data(DataChange::Any))), (true, 1));
    }

    /// The same with the real one of this system.
    #[test]
    fn a_note_that_was_read_is_not_among_the_changed() {
        let root = crate::scratch::folder("watch-read");
        std::fs::write(root.join("Lida.md"), "# Lida\n").expect("note");
        let mut watcher = Watcher::start(&root).expect("a watch");
        assert_eq!(std::fs::read_to_string(root.join("Lida.md")).expect("read"), "# Lida\n");
        std::fs::write(root.join("Escrita.md"), "# Escrita\n").expect("note");
        let since = Instant::now();
        while !watcher.changed.iter().any(|path| path.ends_with("Escrita.md")) {
            assert!(since.elapsed() < Duration::from_secs(10), "the write was not seen");
            std::thread::sleep(Duration::from_millis(5));
            watcher.poll();
        }
        assert!(!watcher.changed.iter().any(|path| path.ends_with("Lida.md")), "{:?}", watcher.changed);
    }

    #[test]
    fn a_quiet_folder_settles() {
        assert!(Watcher::settled(Some(Instant::now() - SETTLE)));
        assert!(!Watcher::settled(Some(Instant::now())));
        assert!(!Watcher::settled(None));
    }
}
