//! Reading and writing notes, creating and renaming them.
//!
//! Every write goes through [`write_atomic`]: a synced temp file beside the note, then a rename
//! (`localnotebook-atomic`). A save that cannot complete is an error the caller shows, and the note
//! on disk is left exactly as it was - never truncated, never written in place.

use std::io;
use std::path::{Path, PathBuf};

/// Whether `name` is a temp file a save stages beside a note (hidden from the tree and the watcher).
pub fn is_staging_name(name: &str) -> bool {
    localnotebook_atomic::is_staging_name(name)
}

/// The note's text. Bytes that are not UTF-8 are refused instead of being replaced: a vault holds
/// the user's notes, and silently swapping characters out of one is worse than not opening it.
pub fn read_note(path: &Path) -> io::Result<String> {
    std::fs::read_to_string(path)
}

/// Writes `content` to `path` atomically, creating the folder it needs. On error the file that was
/// at `path` is untouched and no temp file is left behind.
pub fn write_atomic(path: &Path, content: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    localnotebook_atomic::write(path, content.as_bytes())
}

/// Writes `content` to `path` only if nothing is there, creating the folder it needs: a file that
/// appeared at `path` is never replaced (the error is `AlreadyExists` and the file is untouched).
pub fn write_new(path: &Path, content: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    localnotebook_atomic::write_new(path, content.as_bytes())
}

/// The file of a note called `name`: `<name>.md`, whether or not the person wrote the `.md`. Any other dot belongs to the
/// name (`Aula 1.2`): what does not end in `.md` is not a note, and would leave the tree.
fn note_file(name: &str) -> io::Result<String> {
    let name = name.trim();
    let written = name.len().checked_sub(3).and_then(|at| name.split_at_checked(at)).filter(|(_, end)| end.eq_ignore_ascii_case(".md"));
    let stem = written.map_or(name, |(stem, _)| stem);
    if stem.trim().is_empty() || stem.contains(['/', '\\']) || stem.contains("..") {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a note name is a single file name"));
    }
    Ok(format!("{stem}.md"))
}

/// Creates `dir/<name>.md` with a title line, like the upstream `file:create`. Refuses a name that
/// is empty, holds a path separator, or already exists - a note is never silently overwritten.
pub fn create_note(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let file = note_file(name)?;
    let path = dir.join(&file);
    if path.exists() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} already exists", path.display())));
    }
    std::fs::create_dir_all(dir)?;
    write_atomic(&path, &format!("# {}\n\n", file.trim_end_matches(".md")))?;
    Ok(path)
}

/// Renames a note inside its own folder. The result is a note, whatever the name: `rename("Nota", "Outra")` writes
/// `Outra.md` and never `Outra`.
pub fn rename_note(path: &Path, new_name: &str) -> io::Result<PathBuf> {
    let target = path.parent().unwrap_or_else(|| Path::new(".")).join(note_file(new_name)?);
    if target != path && target.exists() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} already exists", target.display())));
    }
    std::fs::rename(path, &target)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch directory of this test, removed when the guard drops.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            // A folder per call: the process alone is not enough for two tests with one tag.
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("localnotebook-test-{tag}-{}-{next}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("scratch dir");
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_save_replaces_the_note_and_leaves_no_temp_behind() {
        let scratch = Scratch::new("save");
        let path = scratch.0.join("Nota.md");
        write_atomic(&path, "primeiro").expect("first save");
        write_atomic(&path, "segundo").expect("second save");
        assert_eq!(read_note(&path).expect("read"), "segundo");
        assert_eq!(entries(&scratch.0), ["Nota.md"], "the staging file stayed behind");
    }

    /// The names of what sits in `dir`, so a test can see stray staging files.
    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(dir).expect("list").filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().to_string()).collect();
        names.sort();
        names
    }

    /// Another program (a sync client, an antivirus) holds the note open without letting it be
    /// replaced: the rename keeps failing. The save must fail and leave the note as it was - never
    /// fall back to truncating it in place.
    #[cfg(windows)]
    #[test]
    fn a_rename_that_keeps_failing_leaves_the_note_intact_and_no_temp() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        let scratch = Scratch::new("held");
        let path = scratch.0.join("Nota.md");
        std::fs::write(&path, "original").expect("seed");
        let holder = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(&path).expect("hold");
        let result = write_atomic(&path, "novo");
        drop(holder);
        assert!(result.is_err(), "a save that could not replace the note must say so");
        assert_eq!(read_note(&path).expect("read"), "original");
        assert_eq!(entries(&scratch.0), ["Nota.md"]);
    }

    /// A folder that refuses new files (read-only, or the disk is full): the temp file cannot be
    /// staged, so the save fails and the note is not written in place.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_refuses_the_temp_file_leaves_the_note_intact() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new("readonly");
        let path = scratch.0.join("Nota.md");
        std::fs::write(&path, "original").expect("seed");
        std::fs::set_permissions(&scratch.0, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        let staged = std::fs::write(scratch.0.join("probe"), "x").is_ok();
        let result = write_atomic(&path, "novo");
        std::fs::set_permissions(&scratch.0, std::fs::Permissions::from_mode(0o755)).expect("chmod back");
        if staged {
            // Running as root: the folder cannot refuse anything, so there is nothing to test.
            return;
        }
        assert!(result.is_err(), "a save that could not stage the note must say so");
        assert_eq!(read_note(&path).expect("read"), "original");
        assert_eq!(entries(&scratch.0), ["Nota.md"]);
    }

    #[test]
    fn a_save_creates_the_folder_it_needs() {
        let scratch = Scratch::new("mkdir");
        let path = scratch.0.join("Pasta").join("Nova").join("Nota.md");
        write_atomic(&path, "x").expect("save");
        assert!(path.exists());
    }

    #[test]
    fn a_new_note_starts_with_its_title_and_is_never_overwritten() {
        let scratch = Scratch::new("create");
        let path = create_note(&scratch.0, "Receita").expect("create");
        assert_eq!(read_note(&path).expect("read"), "# Receita\n\n");
        let again = create_note(&scratch.0, "Receita");
        assert_eq!(again.expect_err("must refuse").kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn a_note_name_cannot_escape_its_folder() {
        let scratch = Scratch::new("escape");
        for name in ["../fora", "pasta/nota", "  ", ".."] {
            assert!(create_note(&scratch.0, name).is_err(), "{name} was accepted");
        }
    }

    #[test]
    fn a_rename_keeps_the_extension() {
        let scratch = Scratch::new("rename");
        let path = create_note(&scratch.0, "Antiga").expect("create");
        let renamed = rename_note(&path, "Nova").expect("rename");
        assert_eq!(renamed.file_name().and_then(|n| n.to_str()), Some("Nova.md"));
        assert!(!path.exists());
    }

    #[test]
    fn only_md_is_an_extension() {
        let scratch = Scratch::new("names");
        let mut path = create_note(&scratch.0, "Antiga").expect("create");
        for (name, file) in [
            ("Aula 1.2", "Aula 1.2.md"),
            ("Dr. House", "Dr. House.md"),
            ("Com ponto.md", "Com ponto.md"),
            ("Maior.MD", "Maior.md"),
            ("lista.txt", "lista.txt.md"),
        ] {
            path = rename_note(&path, name).expect("rename");
            assert_eq!(path.file_name().and_then(|n| n.to_str()), Some(file));
            std::fs::remove_file(&path).expect("removed");
            let created = create_note(&scratch.0, name).expect("create");
            assert_eq!(created, path);
        }
        for name in [".md", " .MD "] {
            assert!(rename_note(&path, name).is_err() && create_note(&scratch.0, name).is_err(), "{name:?} is no name");
        }
    }

    #[test]
    fn a_rename_does_not_overwrite_a_note_that_exists() {
        let scratch = Scratch::new("rename-clash");
        let first = create_note(&scratch.0, "Antiga").expect("create");
        let _second = create_note(&scratch.0, "Ocupada").expect("create");
        assert_eq!(rename_note(&first, "Ocupada").expect_err("must refuse").kind(), io::ErrorKind::AlreadyExists);
    }
}
