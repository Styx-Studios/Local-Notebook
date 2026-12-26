//! Replacing a file without ever leaving it half-written, and without ever writing it in place.
//!
//! `fs::write` opens the real file and truncates it before the new bytes go in: a crash, a power
//! cut, a full disk or a killed process inside that window leaves the note empty or cut in half.
//! [`write`] stages the bytes in a temp file of its own beside the target, forces them to disk
//! (`sync_all`), then renames the temp file over the target - atomic on NTFS and ext4, so the target
//! is either the old file or the new one, never a fragment.
//!
//! **A failed save is an error, never a write in place.** When the temp file cannot be created or
//! written (read-only folder, full disk), or the rename keeps failing (a sync client or an
//! antivirus holding the target on Windows), the target is left exactly as it was, the temp file is
//! removed, and the caller gets the error to show. An earlier version fell back to writing in
//! place, which is the very truncation this module exists to avoid.
//!
//! The temp file's name starts with a dot and ends with `.saving`: the vault tree hides the first
//! and the folder watcher ignores both, so a save never flickers a phantom note into the sidebar. A
//! process id and a counter make it unique, so two saves of the same file never share one.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The suffix every staging file carries (what the folder watcher filters out).
pub const STAGING_SUFFIX: &str = ".saving";

/// How many times a rename refused by a busy target is tried again, and the base pause between
/// tries (it grows with each one: 40, 80, 120, 160 ms).
const RENAME_RETRIES: u32 = 4;
const RENAME_PAUSE: Duration = Duration::from_millis(40);

/// Writes `bytes` to `path` through a synced temp file and a rename. The folder must exist.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_with(path, bytes, &SYSTEM)
}

/// Writes `bytes` to `path` only if nothing is there: a synced temp file, then a hard link to the
/// target (which the filesystem refuses when the name is taken), then the temp file goes. An
/// existing file is never replaced: the error is [`io::ErrorKind::AlreadyExists`] and the file is
/// untouched. On a filesystem without hard links (FAT, some network shares) it falls back to
/// [`write`]'s rename, after checking the name is still free.
pub fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_new_with(path, bytes, &SYSTEM)
}

/// Whether `name` is the name of a staging file [`write`] creates.
pub fn is_staging_name(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(STAGING_SUFFIX)
}

/// The filesystem steps [`write`] takes, as plain function pointers so a test can make one fail.
struct Steps {
    create: fn(&Path) -> io::Result<File>,
    fill: fn(&mut File, &[u8]) -> io::Result<()>,
    rename: fn(&Path, &Path) -> io::Result<()>,
    link: fn(&Path, &Path) -> io::Result<()>,
}

const SYSTEM: Steps =
    Steps { create: create_new, fill: fill_and_sync, rename: |from, to| fs::rename(from, to), link: |from, to| fs::hard_link(from, to) };

fn create_new(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn fill_and_sync(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    // The bytes reach the disk before the rename makes them the target: a power cut right after
    // the rename must not leave a target that names blocks never written.
    file.sync_all()
}

fn write_with(path: &Path, bytes: &[u8], steps: &Steps) -> io::Result<()> {
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("{} is not a file path", path.display())))?;
    let shown = name.to_string_lossy().to_string();
    let mut staged = Staged::create(path, &shown, steps).map_err(|error| unchanged(error, "cannot create a temporary file beside it"))?;
    let file = staged.file.as_mut().ok_or_else(|| io::Error::other("the temporary file is closed"))?;
    (steps.fill)(file, bytes).map_err(|error| unchanged(error, "cannot write the temporary file"))?;
    staged.commit(path, steps).map_err(|error| unchanged(error, "cannot replace it (another program may be holding it open)"))?;
    sync_parent(path);
    Ok(())
}

fn write_new_with(path: &Path, bytes: &[u8], steps: &Steps) -> io::Result<()> {
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("{} is not a file path", path.display())))?;
    let shown = name.to_string_lossy().to_string();
    let mut staged = Staged::create(path, &shown, steps).map_err(|error| unchanged(error, "cannot create a temporary file beside it"))?;
    let file = staged.file.as_mut().ok_or_else(|| io::Error::other("the temporary file is closed"))?;
    (steps.fill)(file, bytes).map_err(|error| unchanged(error, "cannot write the temporary file"))?;
    drop(staged.file.take());
    match (steps.link)(&staged.path, path) {
        // The temp file is removed when `staged` drops; the target keeps the bytes.
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(error),
        Err(error) if no_hard_links(&error) => {
            // The rename below would replace a file that appeared meanwhile: look first. There is a
            // window between the look and the rename; on such a filesystem there is no closer one.
            match path.symlink_metadata() {
                Ok(_) => return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{shown} already exists"))),
                // Only a name that is certainly free is taken; anything else is not looked past.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(unchanged(error, "cannot tell whether it exists")),
            }
            staged.commit(path, steps).map_err(|error| unchanged(error, "cannot create it"))?;
        }
        Err(error) => return Err(unchanged(error, "cannot create it")),
    }
    sync_parent(path);
    Ok(())
}

/// A filesystem that has no hard links: FAT and exFAT, some network shares and FUSE mounts.
fn no_hard_links(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::Unsupported {
        return true;
    }
    // Windows: invalid function (1), not supported (50). Linux: EPERM (1, what its FAT says),
    // ENOSYS (38), EOPNOTSUPP (95). Other systems number these differently: only `Unsupported`.
    let codes: &[i32] = if cfg!(windows) {
        &[1, 50]
    } else if cfg!(target_os = "linux") {
        &[1, 38, 95]
    } else {
        &[]
    };
    error.raw_os_error().is_some_and(|code| codes.contains(&code))
}

/// The error of a save that did not happen, saying the old file is still there.
fn unchanged(error: io::Error, what: &str) -> io::Error {
    io::Error::new(error.kind(), format!("{what}: {error}; the file on disk was left unchanged"))
}

/// A temp file this save owns. Dropped before the rename succeeded, it is removed.
struct Staged {
    path: PathBuf,
    file: Option<File>,
    committed: bool,
}

impl Staged {
    fn create(target: &Path, name: &str, steps: &Steps) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // A short stem: the temp name must still fit when the target's name is near the limit.
        let stem: String = name.chars().take(40).collect();
        let mut last = io::Error::new(io::ErrorKind::AlreadyExists, "no free temporary file name");
        for _ in 0..64 {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = target.with_file_name(format!(".{stem}.{}-{id}{STAGING_SUFFIX}", std::process::id()));
            match (steps.create)(&path) {
                Ok(file) => return Ok(Self { path, file: Some(file), committed: false }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last = error,
                Err(error) => return Err(error),
            }
        }
        Err(last)
    }

    fn commit(&mut self, target: &Path, steps: &Steps) -> io::Result<()> {
        // Closed first: Windows refuses to rename a file that is still open.
        drop(self.file.take());
        let mut attempt = 0;
        loop {
            match (steps.rename)(&self.path, target) {
                Ok(()) => {
                    self.committed = true;
                    return Ok(());
                }
                Err(error) if attempt < RENAME_RETRIES && busy(&error) => {
                    attempt += 1;
                    std::thread::sleep(RENAME_PAUSE * attempt);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.committed {
            // Best effort: a folder that refused the save may refuse this too, and there is no one
            // left to tell. Only our own temp file is ever removed, never the target.
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Errors a second try can fix: on Windows a sync client, an indexer or an antivirus holds the
/// target for a moment and the replace fails with access denied (5), a sharing violation (32) or
/// a lock violation (33).
fn busy(error: &io::Error) -> bool {
    const WINDOWS_BUSY: [i32; 3] = [5, 32, 33];
    if cfg!(windows) && error.raw_os_error().is_some_and(|code| WINDOWS_BUSY.contains(&code)) {
        return true;
    }
    matches!(error.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::ResourceBusy | io::ErrorKind::WouldBlock)
}

/// On Unix the rename itself lives in the folder's table: syncing the folder makes it survive a
/// power cut. Best effort - some filesystems refuse to open or sync a folder, and the file's own
/// bytes are already on disk.
fn sync_parent(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
        if let Ok(folder) = File::open(parent) {
            let _ = folder.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch directory of this test, removed when the guard drops.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            // A folder per call: the process alone is not enough for two tests with one tag.
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let next = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("localnotebook-atomic-{tag}-{}-{next}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("scratch dir");
            Self(path)
        }

        /// A note holding `original`, in the scratch directory.
        fn note(&self, original: &str) -> PathBuf {
            let path = self.0.join("Nota.md");
            fs::write(&path, original).expect("seed");
            path
        }

        fn entries(&self) -> Vec<String> {
            let mut names: Vec<String> =
                fs::read_dir(&self.0).expect("list").filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().to_string()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn refused(_: &Path) -> io::Result<File> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "read-only folder"))
    }

    fn disk_full(file: &mut File, bytes: &[u8]) -> io::Result<()> {
        // Half the bytes go in, then the disk is full.
        file.write_all(&bytes[..bytes.len() / 2])?;
        Err(io::Error::new(io::ErrorKind::StorageFull, "no space left on device"))
    }

    fn held(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "held by another program"))
    }

    #[test]
    fn a_save_replaces_the_file_and_leaves_no_temp() {
        let scratch = Scratch::new("save");
        let path = scratch.note("original");
        write(&path, b"novo").expect("save");
        write(&path, b"de novo").expect("save again");
        assert_eq!(fs::read_to_string(&path).expect("read"), "de novo");
        assert_eq!(scratch.entries(), ["Nota.md"]);
    }

    #[test]
    fn a_temp_file_that_cannot_be_created_fails_the_save_and_keeps_the_file() {
        let scratch = Scratch::new("create");
        let path = scratch.note("original");
        let error = write_with(&path, b"novo", &Steps { create: refused, ..SYSTEM }).expect_err("must fail");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("left unchanged"), "{error}");
        assert_eq!(fs::read_to_string(&path).expect("read"), "original");
        assert_eq!(scratch.entries(), ["Nota.md"]);
    }

    #[test]
    fn a_full_disk_fails_the_save_keeps_the_file_and_removes_the_temp() {
        let scratch = Scratch::new("full");
        let path = scratch.note("original");
        let error = write_with(&path, b"novo texto", &Steps { fill: disk_full, ..SYSTEM }).expect_err("must fail");
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert_eq!(fs::read_to_string(&path).expect("read"), "original");
        assert_eq!(scratch.entries(), ["Nota.md"]);
    }

    #[test]
    fn a_rename_that_keeps_failing_fails_the_save_keeps_the_file_and_removes_the_temp() {
        let scratch = Scratch::new("rename");
        let path = scratch.note("original");
        let error = write_with(&path, b"novo", &Steps { rename: held, ..SYSTEM }).expect_err("must fail");
        assert!(error.to_string().contains("left unchanged"), "{error}");
        assert_eq!(fs::read_to_string(&path).expect("read"), "original");
        assert_eq!(scratch.entries(), ["Nota.md"]);
    }

    #[test]
    fn a_new_only_write_creates_the_file_and_leaves_no_temp() {
        let scratch = Scratch::new("new-only");
        let path = scratch.0.join("Nota.md");
        write_new(&path, b"texto").expect("create");
        assert_eq!(fs::read_to_string(&path).expect("read"), "texto");
        assert_eq!(scratch.entries(), ["Nota.md"]);
    }

    #[test]
    fn a_new_only_write_never_replaces_a_file_that_is_there() {
        let scratch = Scratch::new("new-only-taken");
        let path = scratch.note("de outro programa");
        let error = write_new(&path, b"meu texto").expect_err("must refuse");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&path).expect("read"), "de outro programa");
        assert_eq!(scratch.entries(), ["Nota.md"]);
    }

    fn no_links(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no hard links here"))
    }

    #[test]
    fn without_hard_links_a_new_only_write_renames_and_still_refuses_a_taken_name() {
        let scratch = Scratch::new("new-only-fat");
        let free = scratch.0.join("Livre.md");
        write_new_with(&free, b"texto", &Steps { link: no_links, ..SYSTEM }).expect("create");
        assert_eq!(fs::read_to_string(&free).expect("read"), "texto");
        let taken = scratch.note("de outro programa");
        let error = write_new_with(&taken, b"meu texto", &Steps { link: no_links, ..SYSTEM }).expect_err("must refuse");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&taken).expect("read"), "de outro programa");
        assert_eq!(scratch.entries(), ["Livre.md", "Nota.md"]);
    }

    #[test]
    fn a_new_file_is_created_too() {
        let scratch = Scratch::new("new");
        let path = scratch.0.join("Nova.md");
        write(&path, b"x").expect("save");
        assert_eq!(fs::read_to_string(&path).expect("read"), "x");
    }

    #[test]
    fn staging_names_are_dotfiles_ending_in_saving_and_short() {
        let scratch = Scratch::new("names");
        let long = "n".repeat(200);
        let path = scratch.0.join(format!("{long}.md"));
        let staged = Staged::create(&path, &format!("{long}.md"), &SYSTEM).expect("stage");
        let name = staged.path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
        assert!(is_staging_name(&name), "{name}");
        assert!(name.len() < 80, "{name}");
        let other = Staged::create(&path, &format!("{long}.md"), &SYSTEM).expect("stage");
        assert_ne!(staged.path, other.path, "two saves shared one temp file");
        drop(staged);
        drop(other);
        assert!(scratch.entries().is_empty(), "an uncommitted temp file stayed behind");
    }
}
