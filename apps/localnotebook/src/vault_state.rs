//! The open vault, as the app holds it: the tree, the note list, the index, the note being edited
//! and everything that changes them. No egui here - the views read this state and hand back what
//! the user asked for.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use localnotebook_md::{embeds, links, outline, preview};
use localnotebook_review as review;
use localnotebook_vault as vault;

/// Autosave waits this long after the last keystroke, so a burst of typing is one write.
pub const AUTOSAVE_AFTER: Duration = Duration::from_millis(800);

/// How long someone who types without a pause may go without a write, counted from the first change that is not on
/// disk: the most a power cut takes.
pub const AUTOSAVE_AT_LATEST: Duration = Duration::from_secs(5);

/// How long a composition may rest before its text is written as it is: whoever left it open is not choosing a word.
const COMPOSITION_RESTS: Duration = Duration::from_secs(3);

/// How long until reviews that could not be written are tried again.
const REVIEWS_RETRY: Duration = Duration::from_secs(5);

/// What a `query` block answers: how many notes matched, the first few of them, and the lines the
/// parser could not use.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryOutcome {
    pub total: usize,
    pub notes: Vec<vault::NoteFile>,
    pub mistakes: Vec<String>,
}

/// `path` made absolute, its links followed as far as it exists, the names below that appended as
/// given (a note about to be created does not exist yet).
pub(crate) fn real_path(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut missing = Vec::new();
    let mut at = absolute.as_path();
    loop {
        if let Ok(mut found) = std::fs::canonicalize(at) {
            found.extend(missing.iter().rev());
            return found;
        }
        match (at.file_name(), at.parent()) {
            (Some(name), Some(parent)) => {
                missing.push(name.to_os_string());
                at = parent;
            }
            _ => return absolute,
        }
    }
}

/// Where an exported file is ([`VaultState::export_attachment`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportAttachment {
    /// In the vault: the export takes it.
    Inside(PathBuf),
    /// Found, but outside the vault or in a hidden folder of it: the export leaves it out.
    Outside,
    /// No such file.
    Missing,
}

/// What a save did with the open note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    /// The note was written (or there was nothing to write).
    Written,
    /// Another program changed the note on disk after it was opened here: the note was left as that
    /// program wrote it, the user's text went to this conflict copy beside it, and the editor now
    /// shows the note as it is on disk.
    Conflict(PathBuf),
    /// The note had been deleted or moved away by another program while the user had unsaved text
    /// here: that text was written back to the note's path (the note exists again), and the editor
    /// stays on it.
    Recreated(PathBuf),
}

/// How long a write of this window's own is recognised when the folder watch reports it back.
pub const OWN_WRITE_WINDOW: Duration = Duration::from_secs(3);

/// The open note's file, as a save finds it.
enum OnDisk {
    /// As this window last read or wrote it.
    Unchanged,
    /// Another program wrote these bytes since.
    Changed(Vec<u8>),
    /// Deleted or moved away.
    Gone,
}

/// A text in the editor that the person did not type there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewText {
    /// Another note's (or no note at all).
    Note,
    /// The same note, as it is on disk now.
    Reread,
}

/// What a rename did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renamed {
    /// Where the note is now; `None` when it was not renamed (the save before the move closed it).
    pub to: Option<PathBuf>,
    /// How many `[[links]]` were rewritten.
    pub links: usize,
    /// Linking notes that could not be read and were left as they were.
    pub skipped: usize,
    /// What saving the note's unsaved text before the move did.
    pub saved: Saved,
}

/// Which pane the note is shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    /// The Markdown source.
    #[default]
    Edit,
    /// The reading view.
    Read,
    /// Both, side by side.
    Split,
}

impl ViewMode {
    /// What the View menu and the toggle button show as the value.
    pub fn key(self) -> &'static str {
        match self {
            ViewMode::Edit => "edit",
            ViewMode::Read => "read",
            ViewMode::Split => "split",
        }
    }

    /// The mode a settings file asked for; anything unknown falls back to the editor.
    pub fn from_key(key: &str) -> Self {
        match key {
            "read" => ViewMode::Read,
            "split" => ViewMode::Split,
            _ => ViewMode::Edit,
        }
    }

    /// Whether the reading view is on screen (alone or beside the editor).
    pub fn shows_reading(self) -> bool {
        matches!(self, ViewMode::Read | ViewMode::Split)
    }
}

/// The vault and the note in front of the user.
///
/// Hand-written `Default` rather than derived, because the divider starts in the middle (a derived
/// one would start a drag away from zero).
pub struct VaultState {
    /// The vault folder, `None` before one is opened.
    pub root: Option<PathBuf>,
    /// The tree as the sidebar lists it (already ordered by [`Self::sort`]).
    pub tree: Vec<vault::Node>,
    /// Every note, for link resolution.
    pub files: Vec<vault::NoteFile>,
    /// Tags, aliases, backlinks and per-note metadata of everything that was read.
    pub index: vault::Index,
    /// The note being edited.
    pub active: Option<PathBuf>,
    /// Its text, as edited. Equals the file's content while [`Self::dirty`] is false.
    pub buffer: String,
    pub dirty: bool,
    /// The buffer was replaced ([`Self::show_text`]) since the editor was last drawn: it forgets the undo history of
    /// the text before (and its caret, for another note), then clears this.
    pub new_text: Option<NewText>,
    /// The open note's text as it was last read from or written to disk: what a save compares the
    /// file with, to notice that another program changed it in the meantime.
    on_disk: Option<String>,
    /// Every path this window wrote, created or moved away, with when: the window drains it
    /// ([`Self::take_own_writes`]) to tell its own writes from a change made elsewhere when the
    /// folder watch reports them. The time is the write's, so a path drained late never passes
    /// for a fresh write.
    own_writes: Vec<(PathBuf, Instant)>,
    /// The sidebar's filter box.
    pub filter: String,
    pub sort: vault::Sort,
    /// Which pane the note is shown in.
    pub view: ViewMode,
    /// A message for the status strip (a save, a rename's link count, an error).
    pub message: Option<String>,
    /// Bumped on every edit, so the reading view knows when to rebuild.
    pub revision: u64,
    /// The tag chip that is filtering the tree, if any.
    pub tag_filter: Option<String>,
    /// The search panel.
    pub search: SearchState,
    /// Whether the outline panel is on screen.
    pub outline_open: bool,
    /// Whether the sidebar's tag section is unfolded. Collapsed by default: the tree is the way one
    /// navigates, and a vault can carry hundreds of tags.
    pub tags_open: bool,
    /// Where the divider between the source and the reading view sits, as a share of the width.
    pub split: f32,
    /// How much the reading view is scaled: 0.8 to 1.6, 1.0 by default.
    pub zoom: f32,
    /// The open note's frontmatter, as `(key, value)` in file order, refreshed with the preview.
    properties: Vec<(String, String)>,
    /// The section a link asked for: the reading view scrolls to it, then clears it.
    pub pending_section: Option<String>,
    /// The line a search result asked for: the editor puts the caret there, then clears it.
    pub pending_line: Option<usize>,
    /// The source's caret or selection, in bytes, as of the last frame the source was drawn: where
    /// the chat's answer goes. `None` while the source is not on screen.
    pub selection: Option<localnotebook_editor::Selection>,
    /// The caret or selection an edit made from outside the source (the chat's insert) left: the
    /// editor puts it on the widget, then clears it.
    pub pending_selection: Option<localnotebook_editor::Selection>,
    /// The `[[wikilink` being typed, when the popup is open.
    pub completion: Option<crate::completions::Completion>,
    /// The `/command` being typed, when the popup is open.
    pub slash: Option<crate::slash::Slash>,
    /// The caret where the user dismissed a popup with `Escape`: the popup stays closed until the
    /// caret moves (a popup that reopened on the same frame would never close).
    pub popup_dismissed: Option<usize>,
    /// Query blocks the reader expanded (`+N more`), keyed by the block's own text.
    pub query_expanded: std::collections::BTreeSet<String>,
    /// The find bar of the reading view (where in this note).
    pub find: crate::find::Find,
    /// The notes already visited, for the two arrows of the note header.
    pub history: crate::history::History,
    /// The schedule in `.openobsidian/srs.json`, as the phone reads it.
    pub srs: review::SrsFile,
    /// The schedule changed and has not reached the disk yet.
    pub srs_dirty: bool,
    /// The schedule as it was in the file the last time it was read or written here: a file that differs has another
    /// program's reviews.
    srs_on_disk: review::SrsFile,
    /// `srs.json` was there and could not be read (nor moved aside) the last time: what the window has may be older, or
    /// nothing at all, until it is read.
    srs_unread: bool,
    /// The cards graded or parked since the schedule was last written: work of the person's, which nothing can rebuild
    /// (the rest of the schedule comes from the notes).
    touched: BTreeMap<String, review::Touched>,
    /// The cards whose id changed with a rename in this session, in order: how to read a file that the phone, which has not
    /// seen the rename, wrote with the old ids. Only for the file: what is in memory moved once, with the rename. A name
    /// that a note has again is that note's, and its pairs are dropped for good ([`Self::forget_the_moves_from`]).
    moved: Vec<review::Moved>,
    /// The reviewed cards that left their notes in this session: one that comes back (a question put back as it was, a
    /// callout cut and pasted) has its schedule again.
    left: BTreeMap<String, review::CardState>,
    /// Why the schedule could not be read or written the last time, and when that was.
    srs_failure: Option<(String, Instant)>,
    /// The cached reading view of [`Self::revision`].
    preview_cache: Option<(u64, Vec<preview::Block>)>,
    /// The cached outline of [`Self::revision`].
    outline_cache: Option<(u64, Vec<outline::Heading>)>,
    /// The filtered tree, and the inputs it was built from (the filter and the tree's generation).
    filtered_cache: Option<(u64, String, Option<String>, Vec<vault::Node>)>,
    /// Bumped whenever the tree changes, so the filtered view knows when to rebuild.
    tree_generation: u64,
    contents: BTreeMap<PathBuf, String>,
    last_edit: Option<Instant>,
    /// The first change that is not on disk yet (or the last write that failed): the ceiling of the autosave.
    unsaved_since: Option<Instant>,
    /// The save under way is one in the middle of the typing: what follows from the text waits for the pause.
    in_the_typing: bool,
    /// The note written in the middle of the typing, and when: the index and the schedule do not know its text yet.
    unindexed: Option<(PathBuf, Instant)>,
    /// When a write that must leave the editor alone was not possible: the next look waits.
    refused: Option<Instant>,
    /// The editor is in the middle of an IME composition: the autosave waits for it to end, or to rest.
    pub composing: bool,
    /// The source editor had the keyboard when it was last drawn.
    pub editor_focused: bool,
    /// The window is minimized or without the focus.
    pub away: bool,
    /// The tests of the keys: the clock writes nothing between two of them.
    #[cfg(test)]
    pub no_autosave_for_test: bool,
}

impl Default for VaultState {
    fn default() -> Self {
        Self {
            root: None,
            tree: Vec::new(),
            files: Vec::new(),
            index: vault::Index::default(),
            active: None,
            buffer: String::new(),
            dirty: false,
            new_text: None,
            on_disk: None,
            own_writes: Vec::new(),
            filter: String::new(),
            sort: vault::Sort::default(),
            view: ViewMode::default(),
            message: None,
            revision: 0,
            tag_filter: None,
            search: SearchState::default(),
            outline_open: false,
            tags_open: false,
            split: 0.5,
            zoom: 1.0,
            properties: Vec::new(),
            pending_section: None,
            pending_line: None,
            selection: None,
            pending_selection: None,
            completion: None,
            slash: None,
            popup_dismissed: None,
            history: crate::history::History::default(),
            query_expanded: std::collections::BTreeSet::new(),
            find: crate::find::Find::default(),
            srs: review::SrsFile::default(),
            srs_dirty: false,
            srs_on_disk: review::SrsFile::default(),
            srs_unread: false,
            touched: BTreeMap::new(),
            moved: Vec::new(),
            left: BTreeMap::new(),
            srs_failure: None,
            preview_cache: None,
            outline_cache: None,
            filtered_cache: None,
            tree_generation: 0,
            contents: BTreeMap::new(),
            last_edit: None,
            unsaved_since: None,
            in_the_typing: false,
            unindexed: None,
            refused: None,
            composing: false,
            editor_focused: false,
            away: false,
            #[cfg(test)]
            no_autosave_for_test: false,
        }
    }
}

/// The search panel's state: the box, its switches, and the results of the last run.
#[derive(Default)]
pub struct SearchState {
    pub open: bool,
    /// The box takes the keyboard on the next frame (the panel was just opened); asking on every frame would take it
    /// back from Tab.
    pub focus: bool,
    pub query: String,
    /// Match the free text as a regular expression.
    pub regex: bool,
    /// The pattern did not compile: shown under the box instead of searching.
    pub invalid: bool,
    pub results: Vec<SearchHit>,
    /// Notes whose every matching line is shown (the panel shows a few first).
    pub expanded: std::collections::HashSet<PathBuf>,
    /// What the results belong to (the box and the `.*` switch), so a frame that changes nothing
    /// does not walk the vault again.
    results_for: Option<(String, bool)>,
    /// Input waiting for the typing to settle, and since when.
    pending: Option<((String, bool), Instant)>,
}

impl SearchState {
    /// Forgets the results, so the next [`VaultState::refresh_search`] walks the vault again (used
    /// when the box or the `.*` switch changes, or when the panel is closed).
    pub fn invalidate(&mut self) {
        self.clear();
    }

    fn clear(&mut self) {
        self.results_for = None;
        self.pending = None;
        self.results.clear();
    }
}

/// One note in the search results.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub path: PathBuf,
    pub name: String,
    pub relative_path: String,
    pub matches: Vec<vault::search::LineMatch>,
    pub score: f32,
}

impl VaultState {
    /// Opens `root` as a vault: scans the tree, reads every note and builds the index.
    ///
    /// The open note's unsaved text is written first (and the schedule, if it is waiting). When the
    /// note or the reviews cannot be written the vault is not switched: the error comes back and they
    /// stay in the window, as the text does when another note is clicked.
    pub fn open(&mut self, root: PathBuf) -> io::Result<()> {
        if self.dirty
            && let Err(error) = self.save()
        {
            return Err(io::Error::new(error.kind(), format!("{}: {error}", crate::i18n::tr("could not save the note that was open"))));
        }
        if self.srs_dirty {
            self.save_srs();
        }
        if let Some(reason) = self.unsaved_reviews() {
            return Err(io::Error::other(reason));
        }
        self.srs = review::SrsFile::default();
        self.srs_on_disk = review::SrsFile::default();
        self.srs_unread = false;
        self.srs_dirty = false;
        self.srs_failure = None;
        self.unindexed = None;
        self.moved.clear();
        self.left.clear();
        self.root = Some(root);
        self.active = None;
        self.show_text(String::new(), NewText::Note);
        self.dirty = false;
        self.on_disk = None;
        self.filter.clear();
        // Another vault: the arrows have nowhere to go.
        self.history.clear();
        self.reload().map(|_| ())
    }

    /// Re-reads the vault from disk, keeping the open note (and unsaved text) in place.
    ///
    /// Returns `true` when it left its own message in the status line (the open note's unsaved text
    /// was written back, or could not be): the caller must not cover it with a "reloaded".
    pub fn reload(&mut self) -> io::Result<bool> {
        let Some(root) = self.root.clone() else { return Ok(false) };
        // The open note was deleted or moved away by another program while the user had unsaved
        // text: the text goes back to the note's path before the scan, so the note is in the tree
        // again instead of closing with the text in it.
        let spoke = self.write_back_vanished_note();
        let scanned = vault::scan(&root)?;
        self.tree = vault::sorted(&scanned, self.sort);
        self.files = vault::flatten(&self.tree);

        self.contents = BTreeMap::new();
        for file in &self.files {
            match vault::read_note(&file.path) {
                Ok(text) => {
                    self.contents.insert(file.path.clone(), text);
                }
                Err(error) => log::warn!("vault: cannot read {}: {error}", file.path.display()),
            }
        }
        self.index = vault::index::build(&self.files, &self.contents);
        self.unindexed = None;
        self.tree_generation = self.tree_generation.wrapping_add(1);
        // The notes changed under the results: the next frame that draws the panel searches again.
        self.search.invalidate();
        // The schedule is shared with the phone: read it again and reconcile it with the notes.
        self.load_and_sync_srs();

        // A note that disappeared from disk (renamed elsewhere) closes - unless it still holds
        // unsaved text that could not be written back: then it stays in the editor, dirty, and the
        // next save tries again.
        if !self.dirty
            && let Some(active) = &self.active
            && !self.files.iter().any(|file| &file.path == active)
        {
            self.active = None;
            self.show_text(String::new(), NewText::Note);
            self.dirty = false;
            self.on_disk = None;
        }
        Ok(spoke)
    }

    /// Re-orders the sidebar without touching the disk.
    pub fn set_sort(&mut self, sort: vault::Sort) {
        self.sort = sort;
        self.tree = vault::sorted(&self.tree, sort);
        self.tree_generation = self.tree_generation.wrapping_add(1);
    }

    /// The note to show first after opening a vault: the last one used, else the first of the tree.
    pub fn open_first_note(&mut self) {
        if self.active.is_some() {
            return;
        }
        if let Some(file) = self.files.first().map(|file| file.path.clone()) {
            self.open_note(&file);
        }
    }

    /// Puts `path` in the editor. Unsaved text of the note being left is written first, so a click in
    /// the sidebar can never lose a sentence.
    pub fn open_note(&mut self, path: &Path) {
        if self.active.as_deref() == Some(path) {
            return;
        }
        let from = self.active.clone();
        if self.load_note(path) {
            self.history.visit(from.as_deref(), path);
        }
    }

    /// Reads `path` into the buffer without touching the history. Returns whether it opened.
    fn load_note(&mut self, path: &Path) -> bool {
        // The note being left is saved first. When that fails the user stays on it, with the text
        // still unsaved: switching would throw that text away.
        if self.dirty
            && let Err(error) = self.save()
        {
            self.message = Some(format!("{}: {error}", crate::i18n::tr("could not save the note that was open")));
            return false;
        }
        match vault::read_note(path) {
            Ok(text) => {
                self.on_disk = Some(text.clone());
                self.show_text(text, NewText::Note);
                self.dirty = false;
                self.active = Some(path.to_path_buf());
                self.reset_note_view();
                true
            }
            Err(error) => {
                self.message = Some(format!("{}: {error}", path.display()));
                false
            }
        }
    }

    /// The one way into the editor for a text that nobody typed there: another note, or this one as the disk has it. An
    /// edit made for the person ([`Self::replace_buffer`]) is not one, and `Ctrl+Z` takes it back.
    ///
    /// The widget keeps its undo history under its own id, whatever the text: without a word from here, `Ctrl+Z` would
    /// put the note shown before into this one, and the autosave would write it there.
    fn show_text(&mut self, text: String, what: NewText) {
        if what == NewText::Reread && self.buffer == text {
            return;
        }
        self.buffer = text;
        self.new_text = if self.new_text == Some(NewText::Note) { self.new_text } else { Some(what) };
        self.revision = self.revision.wrapping_add(1);
        self.preview_cache = None;
        self.outline_cache = None;
    }

    /// Forgets what the editor held for the note it showed before: caret, popups, caches.
    fn reset_note_view(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.preview_cache = None;
        self.outline_cache = None;
        self.properties.clear();
        self.completion = None;
        self.slash = None;
        self.popup_dismissed = None;
        self.selection = None;
        self.pending_selection = None;
    }

    /// The note the back arrow goes to, opened. Returns false at the first note of the session.
    pub fn go_back(&mut self) -> bool {
        let Some(current) = self.active.clone() else { return false };
        let Some(target) = self.history.peek_back() else { return false };
        if !self.load_note(&target) {
            // The note is gone from the vault: the step is not taken, so the arrow does not lie
            // about where it goes (and the next one can still be reached).
            return false;
        }
        self.history.step_back(&current);
        true
    }

    /// The note the forward arrow returns to, opened.
    pub fn go_forward(&mut self) -> bool {
        let Some(current) = self.active.clone() else { return false };
        let Some(target) = self.history.peek_forward() else { return false };
        if !self.load_note(&target) {
            return false;
        }
        self.history.step_forward(&current);
        true
    }

    /// Marks the buffer as edited: dirty, a new revision for the reading view, autosave due.
    pub fn touch(&mut self) {
        if !self.dirty || self.unsaved_since.is_none() {
            self.unsaved_since = Some(Instant::now());
            self.refused = None;
        }
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        self.last_edit = Some(Instant::now());
    }

    /// Replaces the whole buffer (an edit made from the reading view, which has no caret), and marks
    /// it edited. The preview is rebuilt on the next frame.
    pub fn replace_buffer(&mut self, text: String) {
        if self.active.is_none() || self.buffer == text {
            return;
        }
        self.buffer = text;
        self.preview_cache = None;
        self.outline_cache = None;
        self.touch();
    }

    /// Gives up the open note's unsaved text (the person chose to): the editor goes back to the note
    /// as this window last read or wrote it, and nothing is written.
    pub fn discard_changes(&mut self) {
        if let Some(text) = self.on_disk.clone() {
            self.show_text(text, NewText::Reread);
        }
        self.dirty = false;
        self.last_edit = None;
    }

    /// Flips the `index`-th task checkbox of the open note (the reading view clicked it).
    pub fn toggle_task(&mut self, index: usize) -> bool {
        let Some(edit) = localnotebook_editor::toggle_task(&self.buffer, index) else { return false };
        self.replace_buffer(edit.text);
        true
    }

    /// Writes the open note. A note nobody edited is not written again.
    ///
    /// **Another program's edit is never overwritten.** The vault is a plain folder shared with the
    /// phone app and with sync clients, so the note can change on disk while the user is typing
    /// here. Right before writing, the file is compared with the text this window last read or
    /// wrote. When it differs, the note is left as the other program wrote it, the user's text is
    /// written to a conflict copy beside it (`<note> (conflict <date> <time>).md`), the editor
    /// shows the note as it now is on disk, and the status line says where the user's text went
    /// ([`Saved::Conflict`]). A note that nobody edited here is simply reloaded when it changes
    /// (the window's folder watch does that).
    ///
    /// **A note deleted or moved away outside keeps the user's text.** When the file is gone, the
    /// text is written back to the note's path (there is nothing on disk to lose there), the vault
    /// is re-read so the note is in the tree again, and the status line says so
    /// ([`Saved::Recreated`]). A file the other program moved keeps what it had.
    ///
    /// On error nothing was written and the note stays dirty, so the text is still in the editor.
    pub fn save(&mut self) -> io::Result<Saved> {
        let Some(path) = self.active.clone() else { return Ok(Saved::Written) };
        if !self.dirty {
            self.catch_up_with_the_text();
            return Ok(Saved::Written);
        }
        match self.disk_state(&path)? {
            OnDisk::Changed(outside) => self.save_conflict(&path, outside),
            OnDisk::Gone => {
                let saved = self.write_back(&path)?;
                if saved == Saved::Recreated(path.clone()) {
                    // The note is a file again: the tree, the index and the schedule pick it up.
                    if let Err(error) = self.reload() {
                        log::warn!("vault: cannot re-read the vault after writing a note back: {error}");
                    }
                }
                Ok(saved)
            }
            OnDisk::Unchanged => {
                vault::write_atomic(&path, &self.buffer)?;
                self.mark_written(&path);
                Ok(Saved::Written)
            }
        }
    }

    /// Records the buffer as what is now on disk at `path`.
    fn mark_written(&mut self, path: &Path) {
        self.on_disk = Some(self.buffer.clone());
        self.record_write(path);
        self.contents.insert(path.to_path_buf(), self.buffer.clone());
        self.dirty = false;
        let edited = self.last_edit.take();
        // Rebuilding the index of a big vault takes longer than a frame: not between two keystrokes.
        self.unindexed = Some((path.to_path_buf(), edited.unwrap_or_else(Instant::now)));
        if !self.in_the_typing {
            self.catch_up_with_the_text();
        }
    }

    /// Brings the index and the review schedule up to the text that was written in the middle of the typing.
    fn catch_up_with_the_text(&mut self) {
        let Some((path, _)) = self.unindexed.take() else { return };
        self.index = vault::index::build(&self.files, &self.contents);
        self.sync_note_srs(&path);
    }

    /// Notes `path` as written (or moved away) by this window, now.
    fn record_write(&mut self, path: &Path) {
        self.record_write_at(path, Instant::now());
    }

    /// [`Self::record_write`] at a given time. Writes older than [`OWN_WRITE_WINDOW`] are dropped
    /// first: nobody would recognise them any more, and without a window to drain the list (the
    /// headless MCP server) it would otherwise grow with every write.
    fn record_write_at(&mut self, path: &Path, at: Instant) {
        self.own_writes.retain(|(_, written)| at.saturating_duration_since(*written) < OWN_WRITE_WINDOW);
        self.own_writes.push((path.to_path_buf(), at));
    }

    /// The paths this window wrote since the last call, each with when it was written.
    pub fn take_own_writes(&mut self) -> Vec<(PathBuf, Instant)> {
        std::mem::take(&mut self.own_writes)
    }

    /// Writes the open note's text back to `path`, where its file was deleted or moved away.
    ///
    /// The write never replaces anything: if a file appeared at `path` in the meantime it is
    /// another program's, so the user's text goes to a conflict copy instead
    /// ([`Saved::Conflict`]). A vault whose folder is gone is not written into (that would rebuild
    /// it somewhere the user removed): the error leaves the note dirty in the editor.
    fn write_back(&mut self, path: &Path) -> io::Result<Saved> {
        if let Some(root) = &self.root
            && !root.is_dir()
        {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("the vault folder {} is gone", root.display())));
        }
        match vault::write_new(path, &self.buffer) {
            Ok(()) => {
                self.mark_written(path);
                let name = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
                self.message =
                    Some(crate::i18n::tr("the note was deleted or moved on disk; your text was saved again as {name}").replace("{name}", &name));
                Ok(Saved::Recreated(path.to_path_buf()))
            }
            // `AlreadyExists` from the folder step (a file named like the note's folder) is not a
            // note that appeared: only a file at `path` is.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_file() => {
                let outside = std::fs::read(path)?;
                self.save_conflict(path, outside)
            }
            Err(error) => Err(error),
        }
    }

    /// The re-read half of the vanished-note rule in [`Self::save`]: a dirty open note whose file
    /// is gone is written back before the vault is scanned. When that fails the note stays open
    /// and dirty (the caller does not close it) and the status line says why. Returns whether it
    /// left a message.
    fn write_back_vanished_note(&mut self) -> bool {
        if !self.dirty {
            return false;
        }
        let Some(path) = self.active.clone() else { return false };
        match self.disk_state(&path) {
            Ok(OnDisk::Gone) => {
                if let Err(error) = self.write_back(&path) {
                    self.message =
                        Some(format!("{}: {error}", crate::i18n::tr("the note was deleted or moved on disk and could not be saved again")));
                }
                true
            }
            // Still there (changed or not): the next save decides, as always.
            Ok(OnDisk::Unchanged | OnDisk::Changed(_)) => false,
            Err(error) => {
                log::warn!("vault: cannot look at {}: {error}", path.display());
                false
            }
        }
    }

    /// The note at `path` compared with what this window last read or wrote there. A file that
    /// cannot be read is an error: the save stops rather than write over something it could not
    /// look at.
    fn disk_state(&self, path: &Path) -> io::Result<OnDisk> {
        match std::fs::read(path) {
            Ok(bytes) => match &self.on_disk {
                Some(known) if bytes != known.as_bytes() => Ok(OnDisk::Changed(bytes)),
                _ => Ok(OnDisk::Unchanged),
            },
            // `NotADirectory`: a folder on the way became a file (Linux; Windows says `NotFound`).
            Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(OnDisk::Gone),
            Err(error) => Err(error),
        }
    }

    /// The conflict half of [`Self::save`]: the user's text to a copy, the note as it is on disk.
    fn save_conflict(&mut self, path: &Path, outside: Vec<u8>) -> io::Result<Saved> {
        // The other program wrote exactly the user's text (a sync client echoing it back): there is
        // nothing to keep apart.
        if outside == self.buffer.as_bytes() {
            self.mark_written(path);
            return Ok(Saved::Written);
        }
        let copy = self.write_conflict_copy(path)?;
        self.record_write(&copy);
        self.dirty = false;
        self.last_edit = None;
        match String::from_utf8(outside) {
            Ok(text) => {
                self.on_disk = Some(text.clone());
                self.contents.insert(path.to_path_buf(), text.clone());
                self.show_text(text, NewText::Reread);
            }
            Err(_) => {
                // The other program wrote bytes that are not text: the note cannot be shown, so it
                // closes (it stays on disk untouched, and the user's text is in the copy).
                self.active = None;
                self.show_text(String::new(), NewText::Note);
                self.on_disk = None;
            }
        }
        // The copy is a new note: the tree, the index and the schedule pick it up.
        if let Err(error) = self.reload() {
            log::warn!("vault: cannot re-read the vault after a conflict copy: {error}");
        }
        let name = copy.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
        self.message = Some(crate::i18n::tr("the note changed on disk; your text was saved as {name}").replace("{name}", &name));
        Ok(Saved::Conflict(copy))
    }

    /// Writes the buffer to a new conflict copy of `path`, never over an existing file: a name that
    /// is taken (even one that appeared a moment ago) moves on to the next number.
    fn write_conflict_copy(&self, path: &Path) -> io::Result<PathBuf> {
        let now = chrono::Local::now();
        let mut last = io::Error::new(io::ErrorKind::AlreadyExists, "no free conflict copy name");
        for number in 1..=CONFLICT_NAMES {
            let copy = conflict_path(path, now, number);
            match vault::write_new(&copy, &self.buffer) {
                Ok(()) => return Ok(copy),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last = error,
                Err(error) => return Err(error),
            }
        }
        Err(last)
    }

    /// Reconciles one note's cards with the schedule after it was written: a new card starts due
    /// today, and a card whose question disappeared leaves the schedule.
    fn sync_note_srs(&mut self, path: &Path) {
        let Some(relative) = self.files.iter().find(|note| note.path == path).map(|note| note.relative_path.clone()) else { return };
        if !self.moved.is_empty()
            && let Some(content) = self.contents.get(path)
        {
            let declared = review::cards_in_text(&relative, content).into_iter().map(|card| card.id).collect();
            self.forget_the_moves_from(&declared);
        }
        // The file has a schedule that the window does not know: a card of the notes is not new for not being here.
        if self.srs_unread {
            self.save_srs();
            return;
        }
        let Some(content) = self.contents.get(path) else { return };
        let cards = review::cards_of_note(&self.srs, &relative, content);
        let (mut next, _, _) = review::sync_file(&self.srs, &relative, &cards, &review::today());
        if next != self.srs {
            let before = std::mem::take(&mut self.srs);
            self.follow_the_cards(&before, &mut next);
            self.srs = next;
            self.srs_dirty = true;
            self.save_srs();
        }
    }

    /// Re-reads the open note from disk, keeping the caret's text only when it is dirty.
    pub fn reload_open_note(&mut self) {
        let Some(path) = self.active.clone() else { return };
        if self.dirty {
            return;
        }
        match vault::read_note(&path) {
            Ok(text) => {
                self.on_disk = Some(text.clone());
                self.show_text(text, NewText::Reread);
                if let Some(entry) = self.contents.get_mut(&path) {
                    *entry = self.buffer.clone();
                }
            }
            Err(error) => self.message = Some(format!("{}: {error}", path.display())),
        }
    }

    /// How long until the autosave is due, while there is unsaved text; `None` when there is
    /// nothing to write. egui draws a frame only on input, and the autosave runs inside a frame: the
    /// window asks for one at this moment, so an edit with no keystroke after it (a task ticked in
    /// the reading view, the chat's insert) still reaches the disk.
    pub fn autosave_due_in(&self) -> Option<Duration> {
        let write = self.next_autosave().map(|(wait, _)| wait);
        write.or_else(|| self.unindexed.as_ref().filter(|_| !self.dirty).map(|(_, edited)| AUTOSAVE_AFTER.saturating_sub(edited.elapsed())))
    }

    /// How long until the autosave is due, and whether that write must leave the editor alone.
    fn next_autosave(&self) -> Option<(Duration, bool)> {
        #[cfg(test)]
        if self.no_autosave_for_test {
            return None;
        }
        let edited = self.last_edit.filter(|_| self.dirty)?;
        let until = |from: Instant, wait: Duration| wait.saturating_sub(from.elapsed());
        if self.composing {
            let rested = until(edited, if self.away { AUTOSAVE_AFTER } else { COMPOSITION_RESTS });
            return Some((self.refused.map_or(rested, |at| rested.max(until(at, COMPOSITION_RESTS))), true));
        }
        let pause = until(edited, AUTOSAVE_AFTER);
        let latest = self.unsaved_since.max(self.refused).map_or(pause, |at| until(at, AUTOSAVE_AT_LATEST));
        Some(if latest < pause { (latest, true) } else { (pause, false) })
    }

    /// Writes the open note when the last keystroke is old enough, or when someone who does not stop typing has had
    /// text off the disk for [`AUTOSAVE_AT_LATEST`]. Returns whether it wrote (or tried to).
    ///
    /// The write in the middle of the typing never touches the editor: when another program changed the note, what
    /// [`Self::save`] does (the text to a conflict copy, the other program's in the editor) waits for the pause. During
    /// an IME composition the buffer holds text that the person has not chosen yet: nothing is written until it ends, or
    /// rests for a few seconds (less when the person left the window), and then in that same way.
    pub fn autosave(&mut self) -> bool {
        let Some((wait, leave_the_editor)) = self.next_autosave() else {
            if !self.dirty && self.unindexed.as_ref().is_some_and(|(_, edited)| edited.elapsed() >= AUTOSAVE_AFTER) {
                self.catch_up_with_the_text();
            }
            return false;
        };
        let mut due = wait.is_zero();
        if due && leave_the_editor && !self.active.as_deref().is_some_and(|path| matches!(self.disk_state(path), Ok(OnDisk::Unchanged))) {
            self.refused = Some(Instant::now());
            due = false;
        }
        if due {
            self.in_the_typing = leave_the_editor;
            let saved = self.save();
            self.in_the_typing = false;
            match saved {
                Ok(Saved::Written) => self.message = Some(crate::i18n::tr("saved").to_string()),
                // `save` already said where the text went.
                Ok(Saved::Conflict(_) | Saved::Recreated(_)) => {}
                Err(error) => {
                    self.message = Some(format!("{}: {error}", crate::i18n::tr("could not save the note")));
                    // The next try waits as long as after a keystroke, instead of every frame.
                    self.last_edit = Some(Instant::now());
                    self.unsaved_since = self.last_edit;
                }
            }
        }
        due
    }

    /// Renames the open note and rewrites every `[[link]]` that pointed at it in the vault.
    ///
    /// The open note's unsaved text is saved first, and what that save did comes back in
    /// [`Renamed::saved`] (a conflict copy or a note written back has its own message). Each linking
    /// note is rewritten as it is on disk now; one that cannot be read (not UTF-8, no permission) is
    /// left as it is and counted in [`Renamed::skipped`]. A write that fails stops the rewrite with
    /// the error, after the vault is re-read so the tree shows the renamed note.
    pub fn rename_active(&mut self, new_name: &str) -> io::Result<Renamed> {
        let Some(path) = self.active.clone() else {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no note is open"));
        };
        let old_name = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default().to_string();

        // The note's own unsaved text goes to disk first: a rename moves the file, and the buffer
        // must follow the file it belongs to.
        let saved = self.save()?;
        // A conflict whose note cannot be shown (bytes that are not text) closed it: nothing is
        // renamed, and the caller still learns where the user's text went.
        let Some(path) = self.active.clone() else {
            return Ok(Renamed { to: None, links: 0, skipped: 0, saved });
        };
        let renamed = vault::rename_note(&path, new_name)?;
        self.record_write(&path);
        self.record_write(&renamed);
        // The text written back went with the move: report where it is now.
        let saved = match saved {
            Saved::Recreated(written) if written == path => Saved::Recreated(renamed.clone()),
            other => other,
        };
        // The editor follows the file right away, so a link that cannot be rewritten below (an
        // error the caller shows) does not leave it on a path that is gone.
        self.active = Some(renamed.clone());
        // The notes visited before the rename point at the file that moved, not at a note that is
        // not there any more.
        self.history.retarget(&path, &renamed);

        let outcome = self.rewrite_links(&path, &renamed, &old_name);
        // The rename and the links are on disk either way; a tree that cannot be re-read now is
        // re-read on the next change, so that alone is not a failed rename.
        if let Err(error) = self.reload() {
            log::warn!("vault: cannot re-read the vault after a rename: {error}");
        }
        // Rewriting a large vault can outlast the window: the move is reported again, fresh, so its
        // events are still recognised when they arrive.
        self.record_write(&path);
        self.record_write(&renamed);
        let (links, skipped) = outcome?;
        Ok(Renamed { to: Some(renamed), links, skipped, saved })
    }

    /// The link half of [`Self::rename_active`]: `[[old_name]]` becomes the renamed note's name in
    /// every note as it is on disk now, not as this window last read it - another program may have
    /// edited (or deleted) a linking note since, and that edit is not this window's to throw away.
    /// Returns the links changed and the notes skipped because they could not be read.
    fn rewrite_links(&mut self, path: &Path, renamed: &Path, old_name: &str) -> io::Result<(usize, usize)> {
        let new_name = stem(renamed);
        // What the notes declared until now, before this rename adds its own.
        self.forget_the_moves_of_names_in_use();
        let mut links = 0;
        let mut skipped = 0;
        // The renamed note itself is read at its new path.
        let mut notes: Vec<(PathBuf, String)> = self
            .files
            .iter()
            .map(|file| (if file.path == path { renamed.to_path_buf() } else { file.path.clone() }, file.relative_path.clone()))
            .collect();
        notes.sort_by_key(|(note, _)| note != renamed);
        let in_its_folder = |relative: &str| format!("{}{new_name}.md", relative.rfind('/').map_or("", |slash| &relative[..=slash]));
        // Its cards have other ids from here on, whatever becomes of the links and of the file: by the text the window has,
        // which is the one its schedule is about.
        if let (Some((_, relative)), Some(text)) = (notes.first().filter(|(note, _)| note == renamed), self.contents.get(path)) {
            let pairs = review::moved_cards(relative, text, &in_its_folder(relative), text);
            self.move_the_cards(pairs);
        }
        for (note, mut relative) in notes {
            let text = match vault::read_note(&note) {
                Ok(text) => text,
                // Deleted (or its folder moved) outside: it stays that way.
                Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => continue,
                Err(error) => {
                    log::warn!("vault: rename leaves {} as it is: {error}", note.display());
                    skipped += 1;
                    continue;
                }
            };
            if note == renamed {
                relative = in_its_folder(&relative);
            }
            let (rewritten, count) = localnotebook_md::rewrite::rewrite(&text, old_name, &new_name);
            if count == 0 {
                continue;
            }
            vault::write_atomic(&note, &rewritten)?;
            self.record_write(&note);
            // A question with the link in it is another question to the schedule.
            let pairs = review::moved_cards(&relative, &text, &relative, &rewritten);
            self.move_the_cards(pairs);
            if note == renamed {
                // The note linked itself: the editor shows it as it now is on disk, so the next
                // edit is not taken for another program's change.
                self.on_disk = Some(rewritten.clone());
                self.show_text(rewritten.clone(), NewText::Reread);
                self.reset_note_view();
            }
            self.contents.insert(note, rewritten);
            links += count;
        }
        Ok((links, skipped))
    }

    /// The note a raw wikilink target points at, from the open note.
    pub fn resolve(&self, target: &str) -> Option<&vault::NoteFile> {
        vault::resolve_note(&self.files, target, self.active.as_deref(), Some(&self.index.aliases))
    }

    /// The text of the note at `path`: the editor's buffer for the open note (what the reader sees,
    /// saved or not), the vault's copy for any other.
    pub fn text_of(&self, path: &Path) -> Option<&str> {
        if self.active.as_deref() == Some(path) {
            return Some(&self.buffer);
        }
        self.contents.get(path).map(String::as_str)
    }

    /// The markdown of the note a raw wikilink target points at (what an `![[embed]]` needs).
    pub fn content_for(&self, target: &str) -> Option<String> {
        let file = self.resolve(target)?;
        if Some(&file.path) == self.active.as_ref() && !self.buffer.is_empty() {
            return Some(self.buffer.clone());
        }
        self.contents.get(&file.path).cloned()
    }

    /// The file an image destination points at, inside the vault.
    ///
    /// A note writes `![[foto.png]]` or `![alt](_attachments/foto.png)`; both land here. The lookup
    /// follows the vault's own convention - the note's folder first, then the vault root, then
    /// `_attachments/` in either - and never touches the network. A `..`, an absolute path or a
    /// link in the vault can still lead outside it: the reading view shows such a picture, the
    /// exports do not ([`Self::export_attachment`]).
    pub fn attachment_path(&self, destination: &str) -> Option<PathBuf> {
        let root = self.root.as_ref()?;
        let target = links::from_url(destination).unwrap_or_else(|| destination.to_string());
        let target = target.trim();
        if target.is_empty() || target.starts_with("http://") || target.starts_with("https://") || target.starts_with("data:") {
            return None;
        }
        let target = target.trim_start_matches('/').replace('\\', "/");
        let note_dir = self.active.as_ref().and_then(|path| path.parent().map(Path::to_path_buf)).unwrap_or_else(|| root.clone());
        [note_dir.join(&target), root.join(&target), root.join("_attachments").join(&target), note_dir.join("_attachments").join(&target)]
            .into_iter()
            .find(|candidate| candidate.is_file())
    }

    /// The file an image destination points at, for an export: only a file whose real path (links
    /// followed) is inside the vault and in no hidden folder of it ([`Self::hidden_in_vault`]). A
    /// note from someone else must not carry a file of the reader's (outside the vault, or
    /// `.git/config`, `.env`) into a page or a PDF. Any kind of file counts, not only pictures.
    pub fn export_attachment(&self, destination: &str) -> ExportAttachment {
        let Some(path) = self.attachment_path(destination) else { return ExportAttachment::Missing };
        let inside = match (self.root.as_deref().map(std::fs::canonicalize), std::fs::canonicalize(&path)) {
            (Some(Ok(root)), Ok(real)) => real.starts_with(&root) && !self.hidden_in_vault(&real),
            _ => false,
        };
        if inside { ExportAttachment::Inside(path) } else { ExportAttachment::Outside }
    }

    /// Whether `path`, links followed as far as it exists, lies in a hidden folder of the open vault
    /// (or is a hidden file there), or climbs with a `..` that could not be resolved: what the tree
    /// does not list, the automation does not touch and the exports do not carry.
    pub fn hidden_in_vault(&self, path: &Path) -> bool {
        let Some(root) = self.root.as_deref().and_then(|root| std::fs::canonicalize(root).ok()) else { return false };
        match real_path(path).strip_prefix(&root) {
            Ok(below) => below.components().any(|part| match part {
                std::path::Component::Normal(name) => name.to_string_lossy().starts_with('.'),
                std::path::Component::ParentDir => true,
                _ => false,
            }),
            Err(_) => false,
        }
    }

    /// How many of `destinations` an export leaves out because they lead outside the vault or into a
    /// hidden folder of it.
    pub fn attachments_outside(&self, destinations: &[String]) -> usize {
        destinations.iter().filter(|destination| self.export_attachment(destination) == ExportAttachment::Outside).count()
    }

    /// The bytes of an attachment of the open note, for the PDF export: `None` when the vault has
    /// no such file, when the file is outside the vault ([`Self::export_attachment`]), or when it is
    /// too big to be carried into the document (the export prints the placeholder instead).
    pub fn attachment_bytes(&self, destination: &str) -> Option<std::sync::Arc<Vec<u8>>> {
        let ExportAttachment::Inside(path) = self.export_attachment(destination) else { return None };
        let size = std::fs::metadata(&path).ok()?.len();
        if size > localnotebook_pdf::MAX_IMAGE_BYTES as u64 {
            return None;
        }
        std::fs::read(&path).ok().map(std::sync::Arc::new)
    }

    /// Rebuilds the reading view when the text changed (cheap when it did not).
    pub fn refresh_preview(&mut self) {
        let stale = self.preview_cache.as_ref().is_none_or(|(revision, _)| *revision != self.revision);
        if stale {
            let expanded = embeds::expand(&self.buffer, &|target| self.content_for(target));
            let prepared = preview::prepare(&expanded);
            self.preview_cache = Some((self.revision, preview::blocks(&prepared)));
            // The note's own fields, for the card the reading view draws at the top.
            self.properties = localnotebook_md::frontmatter::parse(&self.buffer).map(|frontmatter| frontmatter.pairs()).unwrap_or_default();
        }
    }

    /// The reading view as last built by [`Self::refresh_preview`].
    pub fn preview(&self) -> &[preview::Block] {
        self.preview_cache.as_ref().map(|(_, blocks)| blocks.as_slice()).unwrap_or_default()
    }

    /// The open note's frontmatter, in file order (empty when it has none).
    pub fn frontmatter(&self) -> &[(String, String)] {
        &self.properties
    }

    /// Rebuilds the filtered tree when the filter, the tag chip or the tree changed. The sidebar
    /// calls this before drawing; [`Self::filtered_tree`] then hands back the cached slice for free.
    pub fn rebuild_filtered_tree(&mut self) {
        let filter = self.filter.trim().to_string();
        let tag = self.tag_filter.clone();
        let stale = self.filtered_cache.as_ref().is_none_or(|(generation, cached_filter, cached_tag, _)| {
            *generation != self.tree_generation || *cached_filter != filter || *cached_tag != tag
        });
        if !stale {
            return;
        }
        let nodes =
            if filter.is_empty() && tag.is_none() { self.tree.clone() } else { filter_tree(&self.tree, &self.index, &filter, tag.as_deref()) };
        self.filtered_cache = Some((self.tree_generation, filter, tag, nodes));
    }

    /// The tree as the sidebar shows it: the cache [`Self::rebuild_filtered_tree`] filled.
    pub fn filtered_tree(&self) -> &[vault::Node] {
        self.filtered_cache.as_ref().map(|(_, _, _, nodes)| nodes.as_slice()).unwrap_or_default()
    }

    /// How many notes the current filter keeps.
    pub fn filtered_count(&self) -> usize {
        self.filtered_tree().iter().map(count_notes).sum()
    }

    /// Every tag of the vault with how many notes carry it, most used first.
    pub fn tag_counts(&self) -> Vec<(String, usize)> {
        let mut tags: Vec<(String, usize)> = self.index.tags.iter().map(|(tag, notes)| (tag.clone(), notes.len())).collect();
        tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        tags
    }

    /// The notes that link the open note (a `[[Note#Section]]` counts as a mention of `Note`).
    pub fn backlinks_of_active(&self) -> Vec<String> {
        let Some(active) = &self.active else { return Vec::new() };
        let Some(name) = active.file_stem().and_then(|stem| stem.to_str()) else { return Vec::new() };
        self.backlinks_of(name)
    }

    /// The notes that link `name`.
    pub fn backlinks_of(&self, name: &str) -> Vec<String> {
        let wanted = name.to_lowercase();
        let mut sources: Vec<String> = Vec::new();
        for (target, notes) in &self.index.backlinks {
            // `[[Nota#Seção]]` and `[[Nota]]` are both mentions of the note.
            if localnotebook_md::links::parse_target(target).note.to_lowercase() != wanted {
                continue;
            }
            for note in notes {
                if !sources.iter().any(|known| known.eq_ignore_ascii_case(note)) {
                    sources.push(note.clone());
                }
            }
        }
        sources.sort_by_key(|note| note.to_lowercase());
        sources
    }

    /// Writes a note's whole text (a note created from a template).
    pub fn create_note_with(&mut self, name: &str, content: &str, folder: Option<&Path>) -> io::Result<PathBuf> {
        let root = self.root.clone().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no vault is open"))?;
        let folder =
            folder.map(Path::to_path_buf).or_else(|| self.active.as_ref().and_then(|path| path.parent().map(Path::to_path_buf))).unwrap_or(root);
        let path = vault::create_note(&folder, name)?;
        self.record_write(&path);
        vault::write_atomic(&path, content)?;
        self.reload()?;
        self.open_note(&path);
        Ok(path)
    }

    /// Where the shared schedule lives: `.openobsidian/srs.json` in the vault.
    pub fn srs_path(&self) -> Option<PathBuf> {
        self.root.as_ref().map(|root| root.join(".openobsidian").join("srs.json"))
    }

    /// Every card the notes currently declare, keyed by the note's relative path ([`review::cards_of_note`]).
    fn cards_in_vault(&self, srs: &review::SrsFile) -> BTreeMap<String, Vec<(String, String)>> {
        let mut found = BTreeMap::new();
        for note in &self.files {
            let Some(content) = self.contents.get(&note.path) else { continue };
            found.insert(note.relative_path.clone(), review::cards_of_note(srs, &note.relative_path, content));
        }
        found
    }

    /// Reads `.openobsidian/srs.json` and reconciles it with the notes, the same way both other
    /// apps do on open. A card keeps its schedule while its question does not change.
    fn load_and_sync_srs(&mut self) {
        self.reconcile_srs(true);
    }

    /// Writes the schedule. Returns whether it reached the disk.
    pub fn save_srs(&mut self) -> bool {
        self.reconcile_srs(false)
    }

    /// The schedule of the file, of this window and of the notes made one again, in the window and on disk. Returns
    /// whether the disk has it.
    ///
    /// The file is shared with the phone, so it is read before it is written, every time: what another program changed
    /// in it stays, but for the cards that have a later review here, or that the person graded or parked here since the
    /// last write ([`review::merge`]). (The phone may still write between the reading and the writing, moments apart:
    /// nothing holds the file for both.) A file that cannot be read now is not written over: the next try reads it again.
    ///
    /// `notes_changed` reconciles it with the notes, too, which reads the cards of the whole vault.
    fn reconcile_srs(&mut self, notes_changed: bool) -> bool {
        let Some(path) = self.srs_path() else { return false };
        let review::srs::Loaded { file, dropped, unreadable, missing } = review::srs::load(&path);
        // Without a file that says something, the window's schedule is the only one.
        let mut news = !missing && file != self.srs_on_disk;
        let mut theirs = file.clone();
        if notes_changed || news || self.srs_unread {
            self.forget_the_moves_of_names_in_use();
        }
        review::follow_moves(&mut theirs, &self.moved);
        match unreadable {
            None => {}
            Some(review::srs::Unreadable::KeptAs(kept)) => {
                let name = kept.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
                self.message = Some(
                    crate::i18n::tr("the review schedule could not be read; it was kept as {name} and a new one was started")
                        .replace("{name}", &name),
                );
                news = false;
            }
            Some(review::srs::Unreadable::Stuck(reason)) => {
                if notes_changed && self.reviews_waiting() {
                    self.srs = self.synced(self.srs.clone());
                }
                self.srs_unread = true;
                self.srs_failed(crate::i18n::tr("the review schedule could not be read"), &reason);
                return false;
            }
        }
        let mut next = if news { review::merge(theirs, &self.srs, &self.touched) } else { self.srs.clone() };
        if notes_changed || news || self.srs_unread {
            next = self.synced(next);
        }
        self.srs = next;
        self.srs_on_disk = file;
        self.srs_unread = false;
        self.srs_dirty = dropped > 0 || self.srs != self.srs_on_disk;
        if self.srs_dirty {
            if let Err(error) = review::srs::save(&path, &self.srs) {
                log::warn!("srs: cannot write {}: {error}", path.display());
                self.srs_failed(crate::i18n::tr("could not write the review schedule"), &error.to_string());
                return false;
            }
            self.srs_on_disk = self.srs.clone();
            self.srs_dirty = false;
        }
        self.touched.clear();
        self.srs_failure = None;
        true
    }

    /// Records why the schedule is not on disk. Said in the status line when it is news, or when it is about reviews.
    fn srs_failed(&mut self, what: &str, error: &str) {
        let reason = format!("{what}: {error}");
        if self.reviews_waiting() || self.srs_failure.as_ref().is_none_or(|(known, _)| *known != reason) {
            self.message = Some(reason.clone());
        }
        self.srs_failure = Some((reason, Instant::now()));
    }

    /// Cards that have another id from now on, by what the app itself did to their notes: their schedule, and what the
    /// person did since the last write, go along, once.
    fn move_the_cards(&mut self, pairs: Vec<review::Moved>) {
        review::follow_moves(&mut self.srs, &pairs);
        for moved in &pairs {
            if let Some(touched) = self.touched.remove(&moved.from) {
                self.touched.insert(moved.to.clone(), touched);
            }
        }
        self.moved.extend(pairs);
    }

    /// Drops the pairs of [`Self::moved`] whose old id is in `declared`: a card of a note that is there now.
    fn forget_the_moves_from(&mut self, declared: &BTreeSet<String>) {
        self.moved.retain(|moved| !declared.contains(&moved.from));
    }

    /// [`Self::forget_the_moves_from`] for every card of the vault.
    fn forget_the_moves_of_names_in_use(&mut self) {
        if self.moved.is_empty() {
            return;
        }
        let notes = self.files.iter().filter_map(|note| Some((note, self.contents.get(&note.path)?)));
        let declared = notes.flat_map(|(note, content)| review::cards_in_text(&note.relative_path, content)).map(|card| card.id).collect();
        self.forget_the_moves_from(&declared);
    }

    /// `srs` with exactly the cards the notes declare.
    fn synced(&mut self, srs: review::SrsFile) -> review::SrsFile {
        let mut next = review::sync_vault(&srs, &self.cards_in_vault(&srs), &review::today());
        // A card with no note behind it can never be shown by a deck nor opened from the panel:
        // it only inflates the vault's numbers (and it is what a question that was rewritten
        // leaves behind).
        review::drop_orphans(&mut next);
        self.follow_the_cards(&srs, &mut next);
        next
    }

    /// Keeps the reviewed cards that left the notes between `before` and `after`, and gives their schedule back to the
    /// ones that returned.
    fn follow_the_cards(&mut self, before: &review::SrsFile, after: &mut review::SrsFile) {
        for (id, card) in &before.cards {
            // An old schedule of the phone may bring back, for a moment, a card that left with a later review.
            let later = self.left.get(id).is_none_or(|known| !review::newer(known, card));
            if later && !after.cards.contains_key(id) && (card.reps > 0 || card.lapses > 0 || card.suspended) {
                self.left.insert(id.clone(), card.clone());
            }
        }
        for (id, card) in &mut after.cards {
            if !before.cards.contains_key(id)
                && let Some(known) = self.left.remove(id)
            {
                *card = review::CardState { file: std::mem::take(&mut card.file), q: std::mem::take(&mut card.q), ..known };
            }
        }
    }

    /// Why the person's last reviews are not on disk, while they are not: a card graded or parked, whose write failed.
    /// The rest of the schedule is rebuilt from the notes, so its loss is not one.
    pub fn unsaved_reviews(&self) -> Option<String> {
        self.reviews_waiting().then(|| self.srs_failure.as_ref().map(|(reason, _)| reason.clone()).unwrap_or_default())
    }

    /// Whether reviews wait for a write, which is tried again by itself ([`Self::retry_reviews`]).
    pub fn reviews_waiting(&self) -> bool {
        !self.touched.is_empty()
    }

    /// How long until [`Self::retry_reviews`] has something to do.
    pub fn reviews_due_in(&self) -> Option<Duration> {
        let (_, failed) = self.srs_failure.as_ref().filter(|_| self.reviews_waiting() || self.srs_unread)?;
        Some(REVIEWS_RETRY.saturating_sub(failed.elapsed()))
    }

    /// Tries the reviews that could not be written (or a schedule that could not be read) again, once in a while.
    /// Returns whether it did.
    pub fn retry_reviews(&mut self) -> bool {
        let due = self.reviews_due_in().is_some_and(|wait| wait.is_zero());
        if due {
            self.save_srs();
        }
        due
    }

    /// As if the reviews had failed long ago.
    #[cfg(test)]
    pub fn age_the_failed_reviews_for_test(&mut self) {
        if let Some((_, failed)) = &mut self.srs_failure {
            *failed = failed.checked_sub(REVIEWS_RETRY).expect("the clock is older than that");
        }
    }

    /// Gives up the reviews that could not be written (the person chose to).
    pub fn discard_reviews(&mut self) {
        self.touched.clear();
        self.srs_dirty = false;
        self.srs_failure = None;
    }

    /// The schedule's numbers, for the toolbar badge and the statistics panel.
    pub fn srs_stats(&self) -> review::SrsStats {
        review::stats(&self.srs, &review::today())
    }

    /// Broken links, orphans and duplicated names of the vault, from the index it already has.
    pub fn diagnostics(&self) -> vault::Diagnostics {
        vault::diagnose(&self.files, &self.index)
    }

    /// The notes `source` (the text of a `query` fence) selects, with the mistakes it made.
    ///
    /// A block shows its first dozen results; "`+N more`" asks for the rest, up to a ceiling that
    /// keeps a giant query from drawing thousands of labels.
    pub fn query_vault(&self, source: &str) -> QueryOutcome {
        const SHOWN: usize = 12;
        const EXPANDED: usize = 200;
        let query = vault::query::parse(source);
        let notes = vault::query::run(&self.files, &self.index, &query);
        let shown = if self.query_expanded.contains(source) { EXPANDED } else { SHOWN };
        QueryOutcome { total: notes.len(), notes: notes.into_iter().take(shown).cloned().collect(), mistakes: query.mistakes }
    }

    /// The statistics of the cards in `files` (the whole schedule when `None`).
    pub fn srs_report_for(&self, files: Option<&[String]>) -> review::SrsReport {
        let today = review::today();
        match files {
            None => review::report(&self.srs, &today),
            Some(files) => {
                let mut scoped = self.srs.clone();
                scoped.cards.retain(|_, card| files.contains(&card.file));
                review::report(&scoped, &today)
            }
        }
    }

    /// How many cards `files` covers (`None` is the whole schedule).
    pub fn deck_cards(&self, files: Option<&[String]>) -> usize {
        self.srs.cards.values().filter(|card| files.is_none_or(|files| files.contains(&card.file))).count()
    }

    /// Grades a card and writes the schedule at once, so a crash cannot lose a review session.
    pub fn grade_card(&mut self, id: &str, grade: review::Grade) -> bool {
        let today = review::today();
        let Some(card) = self.srs.cards.get(id).cloned() else { return false };
        self.srs.cards.insert(id.to_string(), review::grade(&card, grade, &today));
        self.srs_dirty = true;
        self.touched.entry(id.to_string()).or_default().graded = true;
        self.save_srs()
    }

    /// Parks a card the user cannot answer yet; `suspended: false` brings it back.
    pub fn suspend_card(&mut self, id: &str, suspended: bool) {
        if let Some(card) = self.srs.cards.get_mut(id) {
            card.suspended = suspended;
            self.srs_dirty = true;
            self.touched.entry(id.to_string()).or_default().parked = true;
            self.save_srs();
        }
    }

    /// The answer of a card, read from the note it lives in: an edited answer shows on the next
    /// review without any re-sync.
    pub fn card_answer(&self, id: &str) -> Option<String> {
        let card = self.srs.cards.get(id)?;
        let note = self.note_for_card(&card.file)?;
        let content = self.contents.get(&note.path)?;
        review::extract_cards(&note.relative_path, content).into_iter().find(|found| found.id == id).map(|found| found.a)
    }

    /// The note a card's `file` (relative path) points at. Cards scheduled before the relative-path
    /// fix carry an absolute path, so both shapes are accepted.
    pub fn note_for_card(&self, file: &str) -> Option<&vault::NoteFile> {
        let wanted = file.replace('\\', "/");
        self.files
            .iter()
            .find(|note| note.relative_path.replace('\\', "/") == wanted)
            .or_else(|| self.files.iter().find(|note| note.path.to_string_lossy().replace('\\', "/") == wanted))
            .or_else(|| self.files.iter().find(|note| note.path.to_string_lossy().replace('\\', "/").ends_with(&format!("/{wanted}"))))
    }

    /// The outline of the open note, rebuilt when its text changed.
    pub fn refresh_outline(&mut self) {
        let stale = self.outline_cache.as_ref().is_none_or(|(revision, _)| *revision != self.revision);
        if stale {
            self.outline_cache = Some((self.revision, outline::outline(&self.buffer)));
        }
    }

    /// The outline as last built by [`Self::refresh_outline`].
    pub fn outline(&self) -> &[outline::Heading] {
        self.outline_cache.as_ref().map(|(_, headings)| headings.as_slice()).unwrap_or_default()
    }

    /// Opens the note a search result points at, with the caret on `line` when the caller wants it.
    pub fn show_result(&mut self, path: &Path, line: Option<usize>) {
        self.open_note(path);
        self.pending_line = line;
        if line.is_some() {
            // A line only means something in the source.
            self.view = ViewMode::Edit;
        }
    }

    /// Re-runs the search when the box changed and the typing settled. The panel calls this every
    /// frame; it is a no-op once the results match the box.
    pub fn refresh_search(&mut self) {
        if !self.search.open {
            return;
        }
        let query = self.search.query.trim().to_string();
        self.search.invalid = false;
        if query.is_empty() {
            self.search.clear();
            return;
        }
        let key = (query, self.search.regex);
        // Nothing to do: the results already belong to what the box says.
        if self.search.results_for.as_ref() == Some(&key) {
            return;
        }

        // Wait for a pause in the typing: walking every note on each keystroke would make the box
        // feel heavy in a big vault.
        const SETTLE: Duration = Duration::from_millis(200);
        match &self.search.pending {
            Some((pending, since)) if *pending == key => {
                if since.elapsed() < SETTLE {
                    return;
                }
            }
            _ => {
                self.search.pending = Some((key, Instant::now()));
                return;
            }
        }
        self.search.pending = None;
        self.search.results_for = Some(key);
        let query = self.search.query.trim().to_string();
        self.run_search(&query);
    }

    /// Runs the search now, without waiting for the typing to settle (a test, or an explicit
    /// Enter in the box).
    pub fn run_search_now(&mut self) {
        let query = self.search.query.trim().to_string();
        self.search.invalid = false;
        self.search.pending = None;
        self.search.results_for = Some((query.clone(), self.search.regex));
        if query.is_empty() {
            self.search.results.clear();
            return;
        }
        self.run_search(&query);
    }

    fn run_search(&mut self, raw: &str) {
        let query = vault::search::parse_query(raw);
        if query.is_empty() {
            self.search.results.clear();
            return;
        }
        let pattern = self.search.regex.then(|| vault::search::compile_pattern(&query.needles().join(" ")));
        if self.search.regex && pattern.as_ref().is_none_or(Option::is_none) {
            self.search.invalid = true;
            self.search.results.clear();
            return;
        }
        let pattern = pattern.flatten();

        let mut hits: Vec<SearchHit> = Vec::new();
        for file in &self.files {
            let Some(content) = self.contents.get(&file.path) else { continue };
            let info = self.index.info_of(&file.path);
            let searchable =
                vault::search::Searchable { name: &file.name, relative_path: &file.relative_path, content, tags: &info.tags, aliases: &info.aliases };
            let Some(matches) = vault::search::search_with(&searchable, &query, pattern.as_ref()) else { continue };
            let score = vault::search::score(&searchable, &query, &matches);
            hits.push(SearchHit { path: file.path.clone(), name: file.name.clone(), relative_path: file.relative_path.clone(), matches, score });
        }
        // Most relevant first: alphabetical order would bury the note the query is about under
        // every note that merely mentions the word.
        hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        self.search.results = hits;
        self.search.expanded.clear();
    }
}

fn stem(path: &Path) -> String {
    path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default().to_string()
}

fn filter_tree(nodes: &[vault::Node], index: &vault::Index, query: &str, tag: Option<&str>) -> Vec<vault::Node> {
    let mut out = Vec::new();
    for node in nodes {
        match node.kind {
            vault::Kind::File => {
                let info = index.info_of(&node.path);
                if let Some(tag) = tag
                    && !info.tags.iter().any(|own| own == tag)
                {
                    continue;
                }
                let view = vault::Filterable { name: &node.name, tags: &info.tags, aliases: &info.aliases };
                if vault::matches_filter(&view, query) {
                    out.push(node.clone());
                }
            }
            // A document is not filtered by name or tag: the filter is about notes, and a
            // PDF that matched a query would look like a note it is not.
            vault::Kind::Binary => {}
            vault::Kind::Directory => {
                let mut kept = node.clone();
                kept.children = filter_tree(&node.children, index, query, tag);
                if !kept.children.is_empty() {
                    out.push(kept);
                }
            }
        }
    }
    out
}

fn count_notes(node: &vault::Node) -> usize {
    match node.kind {
        vault::Kind::File => 1,
        vault::Kind::Binary => 0,
        vault::Kind::Directory => node.children.iter().map(count_notes).sum(),
    }
}

/// Where the user's text goes when the note changed on disk: `<note> (conflict <date> <time>).<ext>`
/// beside it, with a number when that name is taken. The time has no `:` (Windows refuses it).
fn conflict_path(note: &Path, now: chrono::DateTime<chrono::Local>, number: u32) -> PathBuf {
    let stem = note.file_stem().map(|stem| stem.to_string_lossy().to_string()).unwrap_or_default();
    let extension = note.extension().map(|ext| ext.to_string_lossy().to_string()).unwrap_or_else(|| "md".to_string());
    let stamp = now.format("%Y-%m-%d %H-%M-%S");
    let name = if number == 1 { format!("{stem} (conflict {stamp}).{extension}") } else { format!("{stem} (conflict {stamp} {number}).{extension}") };
    note.with_file_name(name)
}

/// How many numbered names a conflict copy tries before giving up.
const CONFLICT_NAMES: u32 = 1000;

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives the tests a vault without touching a disk (the graph's layout is pure).
    impl VaultState {
        pub fn replace_contents_for_tests(&mut self, contents: BTreeMap<PathBuf, String>) {
            self.contents = contents;
        }
    }

    /// A vault of this test on disk, removed when the guard drops.
    struct Scratch(PathBuf);

    impl Scratch {
        /// Writes `(relative path, text)` as the vault's notes.
        fn new(tag: &str, notes: &[(&str, &str)]) -> Self {
            let root = crate::scratch::folder(tag);
            for (relative, text) in notes {
                let path = root.join(relative);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).expect("parent");
                }
                std::fs::write(path, text).expect("write note");
            }
            Self(root)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn opened(scratch: &Scratch) -> VaultState {
        let mut state = VaultState::default();
        state.open(scratch.0.clone()).expect("open the vault");
        state
    }

    #[test]
    fn opening_a_vault_reads_the_tree_skips_dotfiles_and_builds_the_index() {
        let scratch = Scratch::new(
            "tree",
            &[
                ("Sepse.md", "#cardio e [[Choque]]"),
                ("Pasta/Choque.md", "---\ntags: [uti]\naliases: [choque septico]\n---\ncorpo"),
                (".oculto/Escondida.md", "#nada"),
                (".rascunho.md", "#nada"),
                ("Pasta/imagem.png", "binario"),
            ],
        );
        let state = opened(&scratch);
        assert_eq!(state.files.len(), 2, "{:?}", state.files.iter().map(|f| &f.name).collect::<Vec<_>>());
        assert_eq!(state.index.tag_count("cardio"), 1);
        assert_eq!(state.index.tag_count("uti"), 1);
        assert_eq!(state.index.aliases.get("choque septico"), Some(&scratch.0.join("Pasta/Choque.md")));
    }

    #[test]
    fn the_sidebar_lists_notes_before_folders() {
        let scratch = Scratch::new("order", &[("Zebra.md", ""), ("Alfa/Nota.md", "")]);
        let state = opened(&scratch);
        let names: Vec<&str> = state.tree.iter().map(|node| node.name.as_str()).collect();
        assert_eq!(names, ["Zebra", "Alfa"]);
    }

    #[test]
    fn a_wikilink_resolves_to_the_note_it_names() {
        let scratch = Scratch::new("resolve", &[("Sepse.md", "[[Choque]]"), ("Pasta/Choque.md", "x")]);
        let state = opened(&scratch);
        assert_eq!(state.resolve("Choque").map(|file| file.relative_path.as_str()), Some("Pasta/Choque.md"));
        assert!(state.resolve("Nada").is_none());
    }

    #[test]
    fn an_alias_resolves_when_no_file_has_that_name() {
        let scratch = Scratch::new("alias", &[("Choque.md", "---\naliases: [choque septico]\n---\n")]);
        let state = opened(&scratch);
        assert_eq!(state.resolve("Choque Septico").map(|file| file.name.as_str()), Some("Choque"));
    }

    #[test]
    fn editing_then_saving_writes_the_buffer_and_clears_the_dirty_flag() {
        let scratch = Scratch::new("save", &[("Nota.md", "antes")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        state.buffer = "depois".to_string();
        state.touch();
        assert!(state.dirty);
        state.save().expect("save");
        assert!(!state.dirty);
        assert_eq!(std::fs::read_to_string(scratch.0.join("Nota.md")).expect("read"), "depois");
        assert_eq!(std::fs::read_dir(&scratch.0).expect("list").count(), 1, "a staging file stayed behind");
    }

    #[test]
    fn leaving_a_dirty_note_saves_it_first() {
        let scratch = Scratch::new("switch", &[("A.md", "a"), ("B.md", "b")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("A.md"));
        state.buffer = "editado".to_string();
        state.touch();
        state.open_note(&scratch.0.join("B.md"));
        assert_eq!(std::fs::read_to_string(scratch.0.join("A.md")).expect("read"), "editado");
    }

    /// The phone (or a sync client) rewrote the note while the user had unsaved text: the save
    /// keeps both - the note holds what came from outside, a conflict copy beside it holds the
    /// user's text - and nothing is overwritten.
    #[test]
    fn a_save_after_an_outside_edit_writes_a_conflict_copy() {
        let scratch = Scratch::new("conflict", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "meu texto".to_string();
        state.touch();
        std::fs::write(&note, "do celular").expect("outside edit");

        let _ = state.save().expect("save");

        assert_eq!(std::fs::read_to_string(&note).expect("read"), "do celular");
        let copies: Vec<PathBuf> = std::fs::read_dir(&scratch.0)
            .expect("list")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("Nota (conflict ")))
            .collect();
        assert_eq!(copies.len(), 1, "no conflict copy");
        assert!(copies[0].extension().is_some_and(|ext| ext == "md"));
        assert_eq!(std::fs::read_to_string(&copies[0]).expect("read"), "meu texto");
        assert_eq!(state.active.as_deref(), Some(note.as_path()));
        assert_eq!(state.buffer, "do celular");
        assert!(!state.dirty);
    }

    /// A note nobody else touched is saved over, as always: no conflict copy.
    #[test]
    fn a_save_without_an_outside_edit_writes_the_note() {
        let scratch = Scratch::new("no-conflict", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "um".to_string();
        state.touch();
        let _ = state.save().expect("first save");
        state.buffer = "dois".to_string();
        state.touch();
        let _ = state.save().expect("second save");
        assert_eq!(std::fs::read_to_string(&note).expect("read"), "dois");
        assert_eq!(std::fs::read_dir(&scratch.0).expect("list").count(), 1);
    }

    /// The note that was open cannot be saved (here it became a folder): the click on another note
    /// does not throw the unsaved text away - the note stays open and dirty.
    #[test]
    fn a_note_that_cannot_be_saved_is_not_left() {
        let scratch = Scratch::new("stuck", &[("A.md", "a"), ("B.md", "b")]);
        let mut state = opened(&scratch);
        let a = scratch.0.join("A.md");
        state.open_note(&a);
        state.buffer = "editado".to_string();
        state.touch();
        std::fs::remove_file(&a).expect("remove");
        std::fs::create_dir(&a).expect("a folder where the note was");

        state.open_note(&scratch.0.join("B.md"));

        assert_eq!(state.active.as_deref(), Some(a.as_path()));
        assert!(state.dirty);
        assert_eq!(state.buffer, "editado");
        assert!(state.message.is_some());
    }

    /// Opening another vault with unsaved text writes it to its note first.
    #[test]
    fn opening_another_vault_saves_the_open_note_first() {
        let first = Scratch::new("switch-a", &[("Nota.md", "antes")]);
        let second = Scratch::new("switch-b", &[("Outra.md", "b")]);
        let mut state = opened(&first);
        state.open_note(&first.0.join("Nota.md"));
        state.buffer = "editado".to_string();
        state.touch();

        state.open(second.0.clone()).expect("open the second vault");

        assert_eq!(std::fs::read_to_string(first.0.join("Nota.md")).expect("read"), "editado");
        assert_eq!(state.root.as_deref(), Some(second.0.as_path()));
    }

    /// The open note cannot be saved: the vault is not switched, so its text is not thrown away.
    #[test]
    fn a_vault_is_not_left_while_its_open_note_cannot_be_saved() {
        let first = Scratch::new("switch-stuck-a", &[("Nota.md", "antes")]);
        let second = Scratch::new("switch-stuck-b", &[("Outra.md", "b")]);
        let mut state = opened(&first);
        let note = first.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "editado".to_string();
        state.touch();
        std::fs::remove_file(&note).expect("remove");
        std::fs::create_dir(&note).expect("a folder where the note was");

        let result = state.open(second.0.clone());

        assert!(result.is_err(), "the switch went through and dropped the text");
        assert_eq!(state.root.as_deref(), Some(first.0.as_path()));
        assert_eq!(state.active.as_deref(), Some(note.as_path()));
        assert!(state.dirty);
        assert_eq!(state.buffer, "editado");
    }

    #[test]
    fn a_new_note_starts_with_its_title_and_opens() {
        let scratch = Scratch::new("create", &[]);
        let mut state = opened(&scratch);
        let path = state.create_note_with("Receita", "# Receita\n\n", None).expect("create");
        assert_eq!(state.active.as_deref(), Some(path.as_path()));
        assert_eq!(state.buffer, "# Receita\n\n");
    }

    #[test]
    fn renaming_rewrites_the_links_that_pointed_at_the_note() {
        let scratch =
            Scratch::new("rename", &[("Nota.md", "# Nota"), ("Outra.md", "veja [[Nota]] e [[Nota#Seção|a seção]]"), ("Terceira.md", "[[Outra]]")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        let count = state.rename_active("Nova").expect("rename").links;
        assert_eq!(count, 2, "two links changed");
        let other = std::fs::read_to_string(scratch.0.join("Outra.md")).expect("read");
        assert_eq!(other, "veja [[Nova]] e [[Nova#Seção|a seção]]");
        assert!(!scratch.0.join("Nota.md").exists());
        assert!(scratch.0.join("Nova.md").exists());
        assert_eq!(state.active, Some(scratch.0.join("Nova.md")));
    }

    /// The phone (or a sync client) deleted the note while the user had unsaved text here: the
    /// next re-read of the vault writes the text back to the note instead of closing it.
    #[test]
    fn a_dirty_note_deleted_outside_is_written_back_when_the_vault_is_reread() {
        let scratch = Scratch::new("vanished", &[("Nota.md", "original"), ("Outra.md", "x")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "meu texto".to_string();
        state.touch();
        assert!(!state.reload().expect("reload"), "a plain re-read has nothing of its own to say");
        std::fs::remove_file(&note).expect("outside delete");

        assert!(state.reload().expect("reload"), "the re-read must say it wrote the note back");

        assert_eq!(std::fs::read_to_string(&note).expect("the note is back"), "meu texto");
        assert_eq!(state.active.as_deref(), Some(note.as_path()));
        assert_eq!(state.buffer, "meu texto");
        assert!(!state.dirty);
        assert!(state.files.iter().any(|file| file.path == note), "the note is back in the tree");
        assert!(state.message.as_deref().is_some_and(|message| message.contains("Nota.md")), "{:?}", state.message);
    }

    /// Renamed outside while dirty: the user's text is written back under the old name, the file
    /// the other program renamed keeps what it had, and nothing is lost.
    #[test]
    fn a_dirty_note_renamed_outside_keeps_both_versions() {
        let scratch = Scratch::new("moved", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "meu texto".to_string();
        state.touch();
        std::fs::rename(&note, scratch.0.join("Movida.md")).expect("outside rename");

        state.reload().expect("reload");

        assert_eq!(std::fs::read_to_string(&note).expect("the note is back"), "meu texto");
        assert_eq!(std::fs::read_to_string(scratch.0.join("Movida.md")).expect("read"), "original");
        assert_eq!(state.active.as_deref(), Some(note.as_path()));
        assert!(!state.dirty);
    }

    /// A save that finds the note gone writes it back and says so, instead of a plain "saved".
    #[test]
    fn a_save_after_an_outside_delete_writes_the_note_back_and_says_so() {
        let scratch = Scratch::new("vanished-save", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "meu texto".to_string();
        state.touch();
        std::fs::remove_file(&note).expect("outside delete");

        let saved = state.save().expect("save");

        assert_eq!(saved, Saved::Recreated(note.clone()));
        assert_eq!(std::fs::read_to_string(&note).expect("read"), "meu texto");
        assert!(state.files.iter().any(|file| file.path == note), "the note is back in the tree");
        assert!(state.message.as_deref().is_some_and(|message| message.contains("Nota.md")), "{:?}", state.message);
    }

    /// A note whose folder was replaced by a file cannot be written back: the vault still scans
    /// fine, but the note is not closed by the re-read - the text stays in the editor, unsaved, and
    /// the status line says why.
    #[test]
    fn a_dirty_note_that_cannot_be_written_back_stays_open() {
        let scratch = Scratch::new("vanished-stuck", &[("Sub/Nota.md", "original"), ("Outra.md", "x")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Sub/Nota.md");
        state.open_note(&note);
        state.buffer = "meu texto".to_string();
        state.touch();
        std::fs::remove_dir_all(scratch.0.join("Sub")).expect("outside delete");
        std::fs::write(scratch.0.join("Sub"), "a file where the folder was").expect("a file named like the folder");

        let spoke = state.reload().expect("the vault itself still reads");

        assert!(spoke);
        assert_eq!(state.active.as_deref(), Some(note.as_path()));
        assert!(state.dirty);
        assert_eq!(state.buffer, "meu texto");
        assert!(state.message.is_some());
    }

    /// The whole vault folder is gone: the note is not written back (that would rebuild a folder
    /// the user removed); the text stays in the editor, unsaved.
    #[test]
    fn a_dirty_note_is_not_written_back_into_a_vault_folder_that_is_gone() {
        let scratch = Scratch::new("vanished-root", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "meu texto".to_string();
        state.touch();
        std::fs::remove_dir_all(&scratch.0).expect("remove the vault");

        let _ = state.reload();
        let saved = state.save();

        assert!(saved.is_err(), "{saved:?}");
        assert!(!scratch.0.exists(), "the vault folder was rebuilt");
        assert_eq!(state.active.as_deref(), Some(note.as_path()));
        assert!(state.dirty);
        assert_eq!(state.buffer, "meu texto");
        assert!(state.message.is_some());
    }

    /// A file that appeared where the note was is another program's: writing back never replaces
    /// it, the user's text goes to a conflict copy.
    #[test]
    fn writing_back_never_replaces_a_file_that_appeared_meanwhile() {
        let scratch = Scratch::new("vanished-race", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "meu texto".to_string();
        state.touch();
        // Between the look (gone) and the write, another program put a file there.
        std::fs::write(&note, "do celular").expect("outside write");

        let saved = state.write_back(&note).expect("write back");

        assert!(matches!(saved, Saved::Conflict(_)), "{saved:?}");
        assert_eq!(std::fs::read_to_string(&note).expect("read"), "do celular");
        let Saved::Conflict(copy) = saved else { return };
        assert_eq!(std::fs::read_to_string(copy).expect("read"), "meu texto");
    }

    /// A save that fails waits before the autosave tries again, instead of trying every frame.
    #[test]
    fn a_failed_autosave_waits_before_trying_again() {
        let scratch = Scratch::new("autosave-pause", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "meu texto".to_string();
        state.touch();
        std::fs::remove_file(&note).expect("remove");
        std::fs::create_dir(&note).expect("a folder where the note was");
        state.last_edit = Instant::now().checked_sub(AUTOSAVE_AFTER * 2);

        assert!(state.autosave(), "the first try is due");
        assert!(state.dirty);
        assert!(!state.autosave(), "the second try came right away");
    }

    /// Discarding puts the note back as it was read and leaves the file alone.
    #[test]
    fn discarding_the_changes_restores_the_note_and_writes_nothing() {
        let scratch = Scratch::new("discard", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        state.buffer = "rascunho".to_string();
        state.touch();

        state.discard_changes();

        assert_eq!(state.buffer, "original");
        assert!(!state.dirty);
        assert_eq!(state.autosave_due_in(), None);
        assert_eq!(std::fs::read_to_string(scratch.0.join("Nota.md")).expect("read"), "original");
    }

    /// The autosave's deadline: none with nothing to write, the pause after an edit, then due at once.
    #[test]
    fn the_autosave_says_when_it_is_due_and_only_with_unsaved_text() {
        let scratch = Scratch::new("autosave-due", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        assert_eq!(state.autosave_due_in(), None, "nothing to write, no frame to ask for");

        state.buffer = "meu texto".to_string();
        state.touch();
        let due = state.autosave_due_in().expect("unsaved text has a deadline");
        assert!(due <= AUTOSAVE_AFTER && due > AUTOSAVE_AFTER / 2, "{due:?}");

        state.last_edit = Instant::now().checked_sub(AUTOSAVE_AFTER * 2);
        assert_eq!(state.autosave_due_in(), Some(Duration::ZERO), "overdue: now");
        assert!(state.autosave());
        assert_eq!(state.autosave_due_in(), None, "written: nothing left to wait for");
    }

    /// The rename saves the note first; when that save had to write the text back (the note was
    /// deleted outside), the caller learns it, to tell the user.
    /// `state` as someone who types without a pause for `long` leaves it.
    fn typing_for(state: &mut VaultState, long: Duration) {
        state.touch();
        state.unsaved_since = Instant::now().checked_sub(long);
    }

    #[test]
    fn typing_without_a_pause_is_written_every_few_seconds() {
        let scratch = Scratch::new("autosave-ceiling", &[("Nota.md", "um")]);
        let note = scratch.0.join("Nota.md");
        let mut state = opened(&scratch);
        state.open_note(&note);
        state.buffer.push_str(" dois");
        typing_for(&mut state, AUTOSAVE_AT_LATEST / 2);
        assert!(!state.autosave(), "too early");
        assert!(state.autosave_due_in().expect("text waits") <= AUTOSAVE_AFTER);

        typing_for(&mut state, AUTOSAVE_AT_LATEST);
        assert_eq!(state.autosave_due_in(), Some(Duration::ZERO));
        assert!(state.autosave());
        assert_eq!(std::fs::read_to_string(&note).expect("read"), "um dois");
        assert_eq!((state.buffer.as_str(), state.dirty), ("um dois", false));

        // The count starts at the next change, not at the last one written.
        state.buffer.push_str(" três");
        state.touch();
        assert!(!state.autosave());
        assert!(state.autosave_due_in().expect("text waits") > Duration::ZERO);
    }

    /// The other program's text takes the editor in a conflict: never under the fingers of someone who is typing.
    #[test]
    fn a_conflict_waits_for_the_pause() {
        let scratch = Scratch::new("autosave-ceiling-conflict", &[("Nota.md", "um")]);
        let note = scratch.0.join("Nota.md");
        let mut state = opened(&scratch);
        state.open_note(&note);
        state.buffer.push_str(" meu");
        std::fs::write(&note, "de fora").expect("another program");
        typing_for(&mut state, AUTOSAVE_AT_LATEST * 2);
        assert!(!state.autosave());
        assert_eq!((state.buffer.as_str(), state.dirty), ("um meu", true));
        assert!(state.autosave_due_in().expect("text waits") > Duration::ZERO, "tried again on every frame");

        state.last_edit = Instant::now().checked_sub(AUTOSAVE_AFTER);
        assert!(state.autosave());
        assert_eq!(state.buffer, "de fora");
        assert_eq!(std::fs::read_to_string(&note).expect("read"), "de fora");
    }

    #[test]
    fn nothing_is_written_in_the_middle_of_a_composition() {
        let scratch = Scratch::new("autosave-composing", &[("Nota.md", "um")]);
        let note = scratch.0.join("Nota.md");
        let mut state = opened(&scratch);
        state.open_note(&note);
        state.buffer.push_str("にほ");
        typing_for(&mut state, AUTOSAVE_AT_LATEST * 2);
        state.last_edit = Instant::now().checked_sub(AUTOSAVE_AFTER * 2);
        state.composing = true;
        assert!(!state.autosave());
        assert!(state.autosave_due_in().expect("text waits") > Duration::ZERO, "a frame for nothing, again and again");
        assert_eq!(std::fs::read_to_string(&note).expect("read"), "um");
        state.composing = false;
        assert!(state.autosave());
    }

    /// The vault read again while reviews could not be written: the window's schedule stays, not the older file's.
    #[test]
    fn reading_the_vault_again_keeps_the_reviews_that_are_not_on_disk() {
        let scratch = Scratch::new("reviews-reload", &[("Nota.md", "# Nota\n\n> [!card]- Pergunta?\n> Resposta.\n")]);
        let mut state = opened(&scratch);
        let schedule = scratch.0.join(".openobsidian/srs.json");
        let id = state.srs.cards.keys().next().expect("a card").clone();
        std::fs::remove_file(&schedule).expect("the schedule was there");
        std::fs::create_dir(&schedule).expect("a folder where the schedule was");
        assert!(!state.grade_card(&id, review::Grade::Good));
        state.reload().expect("reload");
        assert_eq!(state.srs.cards[&id].reps, 1, "the review is gone");
        assert!(state.unsaved_reviews().is_some());

        std::fs::remove_dir(&schedule).expect("the cause goes away");
        state.reload().expect("reload");
        assert_eq!(state.unsaved_reviews(), None);
        assert!(std::fs::read_to_string(&schedule).expect("written").contains("\"reps\": 1"));
    }

    /// The index of a big vault takes longer than a frame: the write in the middle of the typing leaves it, and the cards,
    /// for the pause.
    #[test]
    fn the_index_waits_for_the_pause_of_the_typing() {
        let scratch = Scratch::new("autosave-index", &[("Nota.md", "um"), ("Outra.md", "# Outra")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        state.buffer = "um #novo\n\n> [!card]- Um?\n> Sim.\n".into();
        typing_for(&mut state, AUTOSAVE_AT_LATEST);
        assert!(state.autosave());
        assert!(!state.dirty);
        assert!(!state.index.tags.contains_key("novo") && state.srs.cards.is_empty(), "rebuilt between two keystrokes");
        assert!(state.autosave_due_in().is_some_and(|wait| wait <= AUTOSAVE_AFTER), "nobody draws a frame for it");

        // The next key comes first: the text waits for its own save.
        state.buffer.push('x');
        state.touch();
        assert!(!state.autosave());
        assert!(!state.index.tags.contains_key("novo"));
        state.last_edit = Instant::now().checked_sub(AUTOSAVE_AFTER * 2);
        assert!(state.autosave());
        assert!(state.index.tags.contains_key("novo"));
        assert_eq!((state.srs.cards.len(), state.autosave_due_in()), (1, None));

        // No key after the write: the pause itself does it.
        state.buffer = "um #outro".into();
        typing_for(&mut state, AUTOSAVE_AT_LATEST);
        assert!(state.autosave());
        let (path, _) = state.unindexed.take().expect("pending");
        state.unindexed = Instant::now().checked_sub(AUTOSAVE_AFTER * 2).map(|at| (path, at));
        assert!(!state.autosave(), "nothing to write");
        assert!(state.index.tags.contains_key("outro"));
        assert_eq!((state.srs.cards.len(), state.autosave_due_in()), (0, None));
    }

    /// Two cards of one note, and the file of their schedule.
    const TWO_CARDS: &str = "# Nota\n\n> [!card]- Um?\n> Sim.\n\n> [!card]- Dois?\n> Sim.\n";

    fn schedule_of(scratch: &Scratch) -> PathBuf {
        scratch.0.join(".openobsidian/srs.json")
    }

    fn json_of(scratch: &Scratch) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(schedule_of(scratch)).expect("the schedule")).expect("JSON")
    }

    fn card(state: &VaultState, question: &str) -> String {
        state.srs.cards.iter().find(|(_, card)| card.q == question).map(|(id, _)| id.clone()).expect("the card")
    }

    /// The phone's review of `id`, `days` after today, written in the file with fields this version does not know.
    fn the_phone_reviews(scratch: &Scratch, id: &str, days: i64) {
        let mut file = json_of(scratch);
        file["from the phone"] = serde_json::json!({"kept": true});
        let card = &mut file["cards"][id];
        card["reps"] = 5.into();
        card["interval"] = 10.0.into();
        card["due"] = review::add_days(&review::today(), (10 + days) as f64).into();
        card["note of the phone"] = "kept".into();
        std::fs::write(schedule_of(scratch), file.to_string()).expect("the phone writes");
    }

    /// A schedule that could not be read once (held by a sync client) is read again before anything is written: the
    /// reviews are not stuck in the window.
    #[test]
    fn a_schedule_that_could_not_be_read_once_is_read_again() {
        let scratch = Scratch::new("srs-stuck-once", &[("Nota.md", TWO_CARDS)]);
        let mut state = opened(&scratch);
        let (one, two) = (card(&state, "Um?"), card(&state, "Dois?"));
        the_phone_reviews(&scratch, &two, 0);
        let (file, away) = (schedule_of(&scratch), scratch.0.join(".openobsidian/away"));
        let hold = || {
            std::fs::rename(&file, &away).expect("away");
            std::fs::create_dir(&file).expect("what cannot be read as a file");
        };
        let let_go = || {
            std::fs::remove_dir(&file).expect("gone");
            std::fs::rename(&away, &file).expect("back");
        };
        hold();
        state.reload().expect("reload");
        let_go();
        assert!(state.grade_card(&one, review::Grade::Good), "still blocked: {:?}", state.message);
        let written = json_of(&scratch);
        assert_eq!((&written["cards"][&one]["reps"], &written["cards"][&two]["reps"]), (&1.into(), &5.into()), "{written}");

        // Graded while it is held: the next try by itself writes it.
        hold();
        state.reload().expect("reload");
        assert!(!state.grade_card(&one, review::Grade::Good));
        assert!(state.reviews_waiting(), "nobody will try again");
        let_go();
        state.age_the_failed_reviews_for_test();
        assert!(state.retry_reviews());
        assert_eq!(state.unsaved_reviews(), None);
        assert_eq!(json_of(&scratch)["cards"][&one]["reps"], 2);

        // Held since the window opened: the cards of the notes are not taken for new ones, and the file comes in by itself.
        hold();
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        state.buffer.push_str("mais\n");
        state.touch();
        state.save().expect("save");
        assert!(state.srs.cards.is_empty(), "{:?}", state.srs);
        let_go();
        state.age_the_failed_reviews_for_test();
        assert!(state.retry_reviews());
        assert_eq!((state.srs.cards[&one].reps, state.srs.cards[&two].reps, state.reviews_due_in()), (2, 5, None));
    }

    /// The phone's reviews since this window read the file, and what this version does not know in it, stay there.
    #[test]
    fn a_review_here_does_not_undo_the_ones_of_the_phone() {
        let scratch = Scratch::new("srs-phone", &[("Nota.md", TWO_CARDS)]);
        let mut state = opened(&scratch);
        let (one, two) = (card(&state, "Um?"), card(&state, "Dois?"));
        the_phone_reviews(&scratch, &two, 0);
        assert!(state.grade_card(&one, review::Grade::Good));
        let written = json_of(&scratch);
        assert_eq!((&written["cards"][&one]["reps"], &written["cards"][&two]["reps"]), (&1.into(), &5.into()), "{written}");
        assert_eq!(written["cards"][&two]["note of the phone"], "kept");
        assert_eq!(written["from the phone"]["kept"], true);
        assert_eq!(state.srs.cards[&two].reps, 5, "the window shows what the file has");

        // Suspended here, reviewed there: both stay.
        the_phone_reviews(&scratch, &one, 0);
        state.suspend_card(&one, true);
        let written = json_of(&scratch);
        assert_eq!((&written["cards"][&one]["reps"], &written["cards"][&one]["suspended"]), (&5.into(), &true.into()), "{written}");
    }

    /// The same card reviewed on both sides: the later day wins, and on the same day this window's.
    #[test]
    fn the_later_review_of_a_card_wins() {
        for (days, reps) in [(0, 1), (1, 5), (-1, 1)] {
            let scratch = Scratch::new("srs-both", &[("Nota.md", TWO_CARDS)]);
            let mut state = opened(&scratch);
            let one = card(&state, "Um?");
            the_phone_reviews(&scratch, &one, days);
            assert!(state.grade_card(&one, review::Grade::Good));
            assert_eq!(json_of(&scratch)["cards"][&one]["reps"], reps, "the phone's was {days} day(s) from ours");
        }
    }

    /// The phone writes its whole map from memory: what this window reviewed and wrote, and the phone never read, comes back
    /// old in it (or not at all). Every card keeps its later review.
    #[test]
    fn an_old_schedule_of_the_phone_does_not_undo_the_reviews_on_disk() {
        let three = format!("{TWO_CARDS}\n> [!card]- Três?\n> Sim.\n");
        for empty in [false, true] {
            let scratch = Scratch::new("srs-stale", &[("Nota.md", &three)]);
            let mut state = opened(&scratch);
            let (one, two, other) = (card(&state, "Um?"), card(&state, "Dois?"), card(&state, "Três?"));
            let old = std::fs::read(schedule_of(&scratch)).expect("the schedule the phone knows");
            assert!(state.grade_card(&one, review::Grade::Good));
            std::fs::write(schedule_of(&scratch), if empty { b"{}".to_vec() } else { old }).expect("the phone writes");
            if !empty {
                the_phone_reviews(&scratch, &two, 0);
            }
            assert!(state.grade_card(&other, review::Grade::Good));
            let written = json_of(&scratch);
            let reps = |id: &str| written["cards"][id]["reps"].clone();
            assert_eq!((reps(&one), reps(&two), reps(&other)), (1.into(), if empty { 0 } else { 5 }.into(), 1.into()), "empty: {empty}");
        }
    }

    /// The id of a card has the path of its note, and its question may have a link: a rename changes both, and the
    /// schedule goes with the card.
    #[test]
    fn a_rename_takes_the_schedule_of_the_cards_along() {
        let own = "# Nota\n\n> [!card]- O que diz [[Nota]]?\n> Sim.\n\n> [!card] Frase\n> Um ==termo== e ==outro==.\n";
        let scratch = Scratch::new("srs-rename", &[("Pasta/Nota.md", own), ("Outra.md", "> [!card]- E [[Nota]]?\n> Sim.\n")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Pasta/Nota.md"));
        let ids: Vec<String> = state.srs.cards.keys().cloned().collect();
        assert_eq!(ids.len(), 4);
        for id in &ids {
            assert!(state.grade_card(id, review::Grade::Good));
        }
        let old = std::fs::read(schedule_of(&scratch)).expect("the schedule the phone knows");
        let all_reviewed = |state: &VaultState, note: &str| {
            let written = json_of(&scratch);
            let cards = written["cards"].as_object().expect("cards");
            assert_eq!(cards.len(), 4, "{written}");
            assert!(cards.values().all(|card| card["reps"] == 1), "{written}");
            assert_eq!(cards.values().filter(|card| card["file"] == note).count(), 3, "{written}");
            assert_eq!(state.srs.cards.len(), 4);
        };
        state.rename_active("Nova").expect("renamed");
        all_reviewed(&state, "Pasta/Nova.md");
        // The phone, which has not seen the rename, writes the old cards back.
        std::fs::write(schedule_of(&scratch), &old).expect("the phone writes");
        state.reload().expect("reload");
        all_reviewed(&state, "Pasta/Nova.md");
        // Again, and back to the first name: nothing of the way there is left.
        state.rename_active("Outro nome").expect("renamed");
        state.rename_active("Nota").expect("renamed");
        all_reviewed(&state, "Pasta/Nota.md");
        assert_eq!(state.srs.cards.keys().cloned().collect::<Vec<_>>(), ids);

        // The old name is free: a new note with it, and the same question, has cards of its own.
        state.rename_active("Nova").expect("renamed");
        std::fs::write(scratch.0.join("Pasta/Nota.md"), "> [!card] Frase\n> Um ==termo== e ==outro==.\n").expect("a new note");
        state.reload().expect("reload");
        let new = |state: &VaultState| -> Vec<(String, i64)> {
            let cards = state.srs.cards.iter().filter(|(_, card)| card.file == "Pasta/Nota.md");
            cards.map(|(id, card)| (id.clone(), card.reps)).collect()
        };
        let fresh = new(&state);
        assert_eq!((fresh.iter().map(|(_, reps)| *reps).collect::<Vec<_>>(), state.srs.cards.len()), (vec![0, 0], 6));
        assert!(state.grade_card(&fresh[0].0, review::Grade::Good));
        state.reload().expect("reload");
        assert_eq!((new(&state), state.srs.cards.len()), (vec![(fresh[0].0.clone(), 1), fresh[1].clone()], 6), "taken for the renamed note's");
    }

    /// A name that was used by two notes, one after the other, with the same question: each keeps its own reviews, whatever
    /// happens to the second one (renamed here, deleted or renamed outside, unreadable for a moment).
    #[test]
    fn a_name_used_twice_does_not_mix_the_schedules() {
        const CARD: &str = "> [!card]- Tratamento?\n> Sim.\n";
        for then in ["renamed", "deleted", "renamed outside", "unreadable"] {
            for on_screen in [false, true] {
                let scratch = Scratch::new("srs-name-twice", &[("Nota.md", CARD)]);
                let mut state = opened(&scratch);
                let first = card(&state, "Tratamento?");
                // Reviewed ten days ago, by the phone.
                the_phone_reviews(&scratch, &first, -10);
                state.reload().expect("reload");
                state.open_note(&scratch.0.join("Nota.md"));
                state.rename_active("Sepse").expect("renamed");
                let second = scratch.0.join("Nota.md");
                if on_screen {
                    state.create_note_with("Nota", "# Nota\n", None).expect("created");
                    state.buffer = CARD.to_string();
                    state.touch();
                    state.save().expect("save");
                } else {
                    std::fs::write(&second, CARD).expect("another program");
                    state.reload().expect("reload");
                    state.open_note(&second);
                }
                assert!(state.grade_card(&first, review::Grade::Good));
                let now = match then {
                    "renamed" => {
                        state.rename_active("Choque").expect("renamed");
                        "Choque.md"
                    }
                    "deleted" => {
                        std::fs::remove_file(&second).expect("deleted outside");
                        "Nota.md"
                    }
                    "renamed outside" => {
                        std::fs::rename(&second, scratch.0.join("Outra.md")).expect("renamed outside");
                        "Nota.md"
                    }
                    _ => {
                        std::fs::write(&second, [0xff, 0xfe, 0x00]).expect("bytes that are not text");
                        "Nota.md"
                    }
                };
                state.reload().expect("reload");
                // And once more after the phone wrote the same schedule its way: the old ids in it are nobody else's.
                for phone in [false, true] {
                    if phone {
                        let mut file = json_of(&scratch);
                        file["from the phone"] = "again".into();
                        std::fs::write(schedule_of(&scratch), file.to_string()).expect("the phone writes");
                        state.reload().expect("reload");
                    }
                    let written = json_of(&scratch);
                    let reps = |file: &str| -> Vec<serde_json::Value> {
                        let cards = written["cards"].as_object().expect("cards").values();
                        cards.filter(|card| card["file"] == file).map(|card| card["reps"].clone()).collect()
                    };
                    let both = (reps("Sepse.md"), reps(now));
                    assert_eq!(both, (vec![5.into()], vec![1.into()]), "{then}, on screen: {on_screen}, phone: {phone}: {written}");
                }
            }
        }
    }

    /// The cards go with the note by the text the window has: one that cannot be read right after the rename does not
    /// lose them.
    #[test]
    fn a_note_that_cannot_be_read_after_its_rename_keeps_the_schedule() {
        let scratch = Scratch::new("srs-rename-unread", &[("Nota.md", TWO_CARDS)]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        let one = card(&state, "Um?");
        assert!(state.grade_card(&one, review::Grade::Good));
        std::fs::write(scratch.0.join("Nota.md"), [0xff, 0xfe, 0x00]).expect("bytes that are not text");
        assert_eq!(state.rename_active("Nova").expect("renamed").skipped, 1);
        std::fs::write(scratch.0.join("Nova.md"), TWO_CARDS).expect("text again");
        state.reload().expect("reload");
        let mut cards: Vec<_> = state.srs.cards.values().map(|card| (card.q.as_str(), card.file.as_str(), card.reps)).collect();
        cards.sort_unstable();
        assert_eq!(cards, [("Dois?", "Nova.md", 0), ("Um?", "Nova.md", 1)]);
    }

    /// A card that left its note and comes back older in the phone's schedule does not take the place of what is kept.
    #[test]
    fn what_is_kept_of_a_card_that_left_is_its_later_review() {
        let scratch = Scratch::new("srs-left-old", &[("Nota.md", TWO_CARDS)]);
        let mut state = opened(&scratch);
        let (one, two) = (card(&state, "Um?"), card(&state, "Dois?"));
        state.open_note(&scratch.0.join("Nota.md"));
        the_phone_reviews(&scratch, &one, -10);
        let old = std::fs::read(schedule_of(&scratch)).expect("the schedule the phone knows");
        state.reload().expect("reload");
        assert!(state.grade_card(&one, review::Grade::Good));
        let write = |state: &mut VaultState, text: String| {
            state.buffer = text;
            state.touch();
            state.save().expect("save");
        };
        write(&mut state, TWO_CARDS.replace("Um?", "Um"));
        std::fs::write(schedule_of(&scratch), old).expect("the phone writes");
        assert!(state.grade_card(&two, review::Grade::Good));
        write(&mut state, TWO_CARDS.to_string());
        assert_eq!(state.srs.cards[&one].reps, 6);
    }

    /// Neither app can bring a card back from its suspension: one that is suspended on either side stays so, whatever the
    /// other one, which may not have read it, writes.
    #[test]
    fn a_suspension_is_not_undone_by_the_phone() {
        let scratch = Scratch::new("srs-suspended", &[("Nota.md", TWO_CARDS)]);
        let mut state = opened(&scratch);
        let (one, two) = (card(&state, "Um?"), card(&state, "Dois?"));
        let old = std::fs::read(schedule_of(&scratch)).expect("the schedule the phone knows");
        state.suspend_card(&one, true);
        std::fs::write(schedule_of(&scratch), old).expect("the phone writes");
        // Reviewed there, too, in the round that was open.
        the_phone_reviews(&scratch, &one, 0);
        assert!(state.grade_card(&two, review::Grade::Good));
        let written = json_of(&scratch);
        assert_eq!((&written["cards"][&one]["reps"], &written["cards"][&one]["suspended"]), (&5.into(), &true.into()), "{written}");
    }

    /// A dot in a name is not an extension: the note stays in the tree, and the links follow.
    #[test]
    fn a_rename_to_a_name_with_a_dot_keeps_the_note() {
        let scratch = Scratch::new("rename-dot", &[("Nota.md", "# Nota\n"), ("Outra.md", "[[Nota]]\n")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        let renamed = state.rename_active("Aula 1.2").expect("renamed");
        assert_eq!((renamed.to, renamed.links), (Some(scratch.0.join("Aula 1.2.md")), 1));
        assert_eq!(state.active, Some(scratch.0.join("Aula 1.2.md")));
        assert!(state.files.iter().any(|note| note.name == "Aula 1.2"), "gone from the tree");
        assert_eq!(state.resolve("Aula 1.2").map(|note| note.relative_path.clone()).as_deref(), Some("Aula 1.2.md"));
        state.create_note_with("Aula 1.3", "# Aula 1.3\n", None).expect("created");
        assert!(state.files.iter().any(|note| note.name == "Aula 1.3"));
    }

    /// Reviews that could not be written when the note was renamed go with it.
    #[test]
    fn a_rename_takes_the_reviews_that_are_not_on_disk() {
        let scratch = Scratch::new("srs-rename-stuck", &[("Nota.md", TWO_CARDS)]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        let (file, away) = (schedule_of(&scratch), scratch.0.join(".openobsidian/away"));
        std::fs::rename(&file, &away).expect("away");
        std::fs::create_dir(&file).expect("what cannot be read as a file");
        let one = card(&state, "Um?");
        assert!(!state.grade_card(&one, review::Grade::Good));
        state.rename_active("Nova").expect("renamed");
        assert!(state.unsaved_reviews().is_some());
        std::fs::remove_dir(&file).expect("gone");
        std::fs::rename(&away, &file).expect("back");
        state.age_the_failed_reviews_for_test();
        assert!(state.retry_reviews());
        let written = json_of(&scratch);
        let cards = written["cards"].as_object().expect("cards");
        assert_eq!((cards.len(), &written["cards"][card(&state, "Um?")]["reps"]), (2, &1.into()), "{written}");
        assert!(cards.values().all(|card| card["file"] == "Nova.md"), "{written}");
    }

    /// A fence that is never closed hides the cards below it, and keeps no card that is not in the text any more.
    #[test]
    fn a_fence_that_is_never_closed_does_not_collect_cards() {
        let scratch = Scratch::new("srs-fence-open", &[("Nota.md", TWO_CARDS)]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        let write = |state: &mut VaultState, text: &str| {
            state.buffer = text.to_string();
            state.touch();
            state.save().expect("save");
            let mut questions: Vec<String> = state.srs.cards.values().map(|card| card.q.clone()).collect();
            questions.sort();
            questions
        };
        // Above a block that has its own fence, the pairs are other ones, and the cards are still in the text.
        let block = "\n```\nlet x;\n```\n";
        assert_eq!(write(&mut state, &format!("```\n{TWO_CARDS}{block}")), ["Dois?", "Um?"]);
        for question in ["U", "Um", "Um d", "Um dia?"] {
            let text = format!("```\n{}", TWO_CARDS.replace("Um?", question));
            assert_eq!(write(&mut state, &text), ["Dois?"], "{question}");
        }
        assert_eq!(write(&mut state, "```\n"), [""; 0]);
    }

    /// While a code fence is being typed above the cards, everything below it is code for a moment.
    #[test]
    fn an_open_code_fence_does_not_erase_the_schedule_of_the_cards_below_it() {
        let scratch = Scratch::new("srs-fence", &[("Nota.md", TWO_CARDS)]);
        let mut state = opened(&scratch);
        let one = card(&state, "Um?");
        state.open_note(&scratch.0.join("Nota.md"));
        assert!(state.grade_card(&one, review::Grade::Good));
        let write = |state: &mut VaultState, text: String| {
            state.buffer = text;
            state.touch();
            state.save().expect("save");
        };
        write(&mut state, format!("```\nlet x;\n{TWO_CARDS}"));
        assert_eq!(json_of(&scratch)["cards"][&one]["reps"], 1, "gone from the file");
        // Read by the next start, too.
        assert_eq!(opened(&scratch).srs.cards[&one].reps, 1);
        // The fence closed around the cards is what it says, and a card that left is let go.
        write(&mut state, format!("```\nlet x;\n```\n{TWO_CARDS}"));
        assert_eq!(json_of(&scratch)["cards"][&one]["reps"], 1);
        write(&mut state, "# Nota\n\n> [!card]- Dois?\n> Sim.\n".into());
        assert_eq!(json_of(&scratch)["cards"].as_object().expect("cards").len(), 1);
    }

    /// A question that was changed, or a card that was cut, and put back in the same session has its schedule again.
    #[test]
    fn a_card_that_comes_back_has_its_schedule_again() {
        let scratch = Scratch::new("srs-back", &[("Nota.md", TWO_CARDS)]);
        let mut state = opened(&scratch);
        let one = card(&state, "Um?");
        state.open_note(&scratch.0.join("Nota.md"));
        assert!(state.grade_card(&one, review::Grade::Good));
        for text in [TWO_CARDS.replace("Um?", "Um"), TWO_CARDS.to_string()] {
            state.buffer = text;
            state.touch();
            state.save().expect("save");
        }
        assert_eq!(state.srs.cards.len(), 2);
        assert_eq!(json_of(&scratch)["cards"][&one]["reps"], 1);
    }

    /// A composition left open (the person went for a coffee) does not keep the text off the disk for ever. The editor is
    /// not touched, and another program's text waits.
    #[test]
    fn a_composition_that_rests_is_written() {
        let scratch = Scratch::new("autosave-composition-rests", &[("Nota.md", "um")]);
        let note = scratch.0.join("Nota.md");
        let mut state = opened(&scratch);
        state.open_note(&note);
        state.buffer.push_str("にほ");
        state.touch();
        state.composing = true;
        state.last_edit = Instant::now().checked_sub(Duration::from_secs(10));
        assert_eq!(state.autosave_due_in(), Some(Duration::ZERO), "nobody draws a frame for it");
        assert!(state.autosave());
        assert_eq!(std::fs::read_to_string(&note).expect("read"), "umにほ");
        assert_eq!((state.buffer.as_str(), state.dirty, state.composing), ("umにほ", false, true));

        state.buffer.push('ん');
        state.touch();
        state.last_edit = Instant::now().checked_sub(Duration::from_secs(10));
        std::fs::write(&note, "de fora").expect("another program");
        assert!(!state.autosave());
        assert_eq!((state.buffer.as_str(), state.dirty), ("umにほん", true));
        assert_eq!(std::fs::read_dir(&scratch.0).expect("list").count(), 1, "a conflict copy in the middle of a composition");
        assert!(state.autosave_due_in().expect("text waits") > Duration::ZERO, "tried again on every frame");
    }

    #[test]
    fn renaming_reports_what_the_save_before_it_did() {
        let scratch = Scratch::new("rename-saved", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "meu texto".to_string();
        state.touch();
        std::fs::remove_file(&note).expect("outside delete");

        let renamed = state.rename_active("Nova").expect("rename");

        // The text written back went with the move: the caller hears where it is now.
        assert_eq!(renamed.saved, Saved::Recreated(scratch.0.join("Nova.md")));
        assert_eq!(renamed.to, Some(scratch.0.join("Nova.md")));
        assert_eq!(std::fs::read_to_string(scratch.0.join("Nova.md")).expect("read"), "meu texto");
        assert!(!note.exists());
    }

    /// The save before the rename met bytes that are not text: the note closed and its text went
    /// to a conflict copy. Nothing is renamed, and the caller still learns where the text went.
    #[test]
    fn renaming_after_a_conflict_that_closed_the_note_says_where_the_text_went() {
        let scratch = Scratch::new("rename-closed", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "meu texto".to_string();
        state.touch();
        std::fs::write(&note, b"\xff\xfe binario").expect("outside write");

        let renamed = state.rename_active("Nova").expect("a result, not an error");

        assert_eq!(renamed.to, None);
        let Saved::Conflict(copy) = &renamed.saved else { panic!("{:?}", renamed.saved) };
        assert_eq!(std::fs::read_to_string(copy).expect("read"), "meu texto");
        assert!(note.exists() && !scratch.0.join("Nova.md").exists());
    }

    /// Everything a rename moved or wrote is reported as this window's own write, so the folder
    /// watch does not take it for news from outside.
    #[test]
    fn a_rename_reports_every_path_it_touched_as_its_own() {
        let scratch = Scratch::new("rename-own", &[("Nota.md", "# Nota"), ("Outra.md", "veja [[Nota]]"), ("Terceira.md", "nada")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        let _ = state.take_own_writes();

        state.rename_active("Nova").expect("rename");

        let own: Vec<PathBuf> = state.take_own_writes().into_iter().map(|(path, _)| path).collect();
        for path in ["Nota.md", "Nova.md", "Outra.md"] {
            assert!(own.contains(&scratch.0.join(path)), "{path} missing from {own:?}");
        }
        assert!(!own.contains(&scratch.0.join("Terceira.md")));
    }

    /// Without a window to drain them (the headless MCP server), the own writes are pruned as they
    /// come: the list never holds more than the window covers.
    #[test]
    fn own_writes_older_than_the_window_are_dropped() {
        let mut state = VaultState::default();
        let start = Instant::now();
        for second in 0..100u64 {
            state.record_write_at(Path::new("Nota.md"), start + Duration::from_secs(second));
        }
        assert!(state.own_writes.len() <= 3, "{} writes kept", state.own_writes.len());
        assert_eq!(state.own_writes.last().map(|(_, at)| *at), Some(start + Duration::from_secs(99)));
    }

    /// A write keeps the time it happened, not the time it is collected: an old write collected
    /// late does not pass for a fresh one.
    #[test]
    fn an_own_write_keeps_the_time_it_was_written() {
        let scratch = Scratch::new("own-time", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        state.buffer = "meu texto".to_string();
        state.touch();
        state.save().expect("save");
        std::thread::sleep(std::time::Duration::from_millis(50));

        let own = state.take_own_writes();

        assert_eq!(own.len(), 1);
        assert!(own[0].1.elapsed() >= std::time::Duration::from_millis(50));
    }

    /// The other program wrote exactly the user's text (a sync client echoing it): no conflict copy.
    #[test]
    fn an_outside_write_of_the_same_text_is_not_a_conflict() {
        let scratch = Scratch::new("same-bytes", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "meu texto".to_string();
        state.touch();
        std::fs::write(&note, "meu texto").expect("outside write");

        assert_eq!(state.save().expect("save"), Saved::Written);
        assert!(!state.dirty);
        assert_eq!(std::fs::read_dir(&scratch.0).expect("list").count(), 1, "a conflict copy was written");
    }

    /// A conflict copy never replaces a file: a name that is taken moves on to the next number.
    #[test]
    fn a_conflict_copy_never_replaces_a_file_with_its_name() {
        let scratch = Scratch::new("conflict-taken", &[("Nota.md", "original")]);
        let mut state = opened(&scratch);
        let note = scratch.0.join("Nota.md");
        state.open_note(&note);
        state.buffer = "meu texto".to_string();
        // The first name of this second and of the next are taken already.
        let now = chrono::Local::now();
        let taken = [conflict_path(&note, now, 1), conflict_path(&note, now + chrono::Duration::seconds(1), 1)];
        for path in &taken {
            std::fs::write(path, "outro").expect("seed");
        }

        let copy = state.write_conflict_copy(&note).expect("copy");

        assert!(!taken.contains(&copy), "{copy:?}");
        assert_eq!(std::fs::read_to_string(&copy).expect("read"), "meu texto");
        for path in &taken {
            assert_eq!(std::fs::read_to_string(path).expect("read"), "outro");
        }
    }

    /// A linking note that cannot be read (not UTF-8) is left as it is and counted; the rename and
    /// the other links go through.
    #[test]
    fn renaming_skips_a_linking_note_that_cannot_be_read() {
        let scratch = Scratch::new("rename-unreadable", &[("Nota.md", "# Nota"), ("Outra.md", "veja [[Nota]]")]);
        let bad = scratch.0.join("Ruim.md");
        std::fs::write(&bad, b"\xff\xfe [[Nota]]").expect("seed");
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));

        let renamed = state.rename_active("Nova").expect("rename");

        assert_eq!(renamed.links, 1);
        assert_eq!(renamed.skipped, 1);
        assert_eq!(std::fs::read(&bad).expect("read"), b"\xff\xfe [[Nota]]");
        assert_eq!(std::fs::read_to_string(scratch.0.join("Outra.md")).expect("read"), "veja [[Nova]]");
        assert_eq!(state.active, Some(scratch.0.join("Nova.md")));
    }

    /// Another program edited a note that links the one being renamed: the rename rewrites the
    /// link in the note as it is on disk, so the outside edit survives.
    #[test]
    fn renaming_keeps_an_outside_edit_to_a_note_that_links_it() {
        let scratch = Scratch::new("rename-outside", &[("Nota.md", "# Nota"), ("Outra.md", "veja [[Nota]]")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        std::fs::write(scratch.0.join("Outra.md"), "veja [[Nota]] e o que veio do celular").expect("outside edit");

        let count = state.rename_active("Nova").expect("rename").links;

        assert_eq!(count, 1);
        assert_eq!(std::fs::read_to_string(scratch.0.join("Outra.md")).expect("read"), "veja [[Nova]] e o que veio do celular");
    }

    /// A note that links the renamed one and was deleted outside stays deleted.
    #[test]
    fn renaming_does_not_bring_back_a_note_deleted_outside() {
        let scratch = Scratch::new("rename-deleted", &[("Nota.md", "# Nota"), ("Outra.md", "veja [[Nota]]")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        std::fs::remove_file(scratch.0.join("Outra.md")).expect("outside delete");

        let count = state.rename_active("Nova").expect("rename").links;

        assert_eq!(count, 0);
        assert!(!scratch.0.join("Outra.md").exists());
    }

    /// A note that links itself is rewritten under its new name; the old file does not come back,
    /// and the editor shows what is on disk (so the next edit is not taken for a conflict).
    #[test]
    fn renaming_a_note_that_links_itself_rewrites_it_in_place() {
        let scratch = Scratch::new("rename-self", &[("Nota.md", "# Nota\n[[Nota#Fim]]")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        // A caret past where the rewritten text ends must not survive the rewrite.
        state.selection = Some(localnotebook_editor::Selection { start: 18, end: 18 });
        state.pending_selection = Some(localnotebook_editor::Selection { start: 18, end: 18 });

        let count = state.rename_active("Nova").expect("rename").links;

        assert_eq!(count, 1);
        assert!(!scratch.0.join("Nota.md").exists(), "the old file came back");
        let renamed = scratch.0.join("Nova.md");
        assert_eq!(std::fs::read_to_string(&renamed).expect("read"), "# Nota\n[[Nova#Fim]]");
        assert_eq!(state.buffer, "# Nota\n[[Nova#Fim]]");
        assert!(state.selection.is_none() && state.pending_selection.is_none(), "the old caret survived");
        state.buffer.push_str("\nmais");
        state.touch();
        assert_eq!(state.save().expect("save"), Saved::Written);
    }

    #[test]
    fn the_filter_narrows_by_tag_and_alias_and_keeps_the_folders() {
        let scratch =
            Scratch::new("filter", &[("Pasta/Cardio.md", "#sistema/cardio"), ("Pasta/Outra.md", "#uti"), ("Raiz.md", "---\naliases: [SCA]\n---\n")]);
        let mut state = opened(&scratch);
        state.filter = "#cardio".to_string();
        state.rebuild_filtered_tree();
        let kept = state.filtered_tree();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(kept[0].children.len(), 1);
        state.filter = "sca".to_string();
        state.rebuild_filtered_tree();
        assert_eq!(state.filtered_count(), 1);
    }

    #[test]
    fn the_preview_expands_an_embed_and_links_its_target() {
        let scratch = Scratch::new("preview", &[("Alvo.md", "# Um\n\ntexto alvo"), ("Nota.md", "antes ![[Alvo#Um]] depois [[Fim]]")]);
        let mut state = opened(&scratch);
        state.open_note(&scratch.0.join("Nota.md"));
        state.refresh_preview();
        let blocks = state.preview();

        let mut text = String::new();
        let mut links = Vec::new();
        fn walk(blocks: &[localnotebook_md::preview::Block], text: &mut String, links: &mut Vec<String>) {
            use localnotebook_md::preview::{Block, Span};
            for block in blocks {
                match block {
                    Block::Heading { spans, .. } | Block::Paragraph(spans) => {
                        for span in spans {
                            text.push_str(&span.plain());
                            if let Span::Link { destination, .. } = span
                                && let Some(target) = localnotebook_md::links::from_url(destination)
                            {
                                links.push(target);
                            }
                        }
                        text.push('\n');
                    }
                    Block::Quote(inner) => walk(inner, text, links),
                    Block::List { items, .. } => {
                        for item in items {
                            for span in &item.spans {
                                text.push_str(&span.plain());
                            }
                            text.push('\n');
                        }
                    }
                    Block::Code { text: code, .. } => text.push_str(code),
                    // The callout/table/image blocks keep their own text; the walk only needs the
                    // headings, paragraphs, quotes and lists this test puts in the note.
                    Block::Callout { title, body, .. } => {
                        text.push_str(title);
                        walk(body, text, links);
                    }
                    Block::Table { headers, rows, .. } => {
                        for cell in headers.iter().chain(rows.iter().flatten()) {
                            for span in cell {
                                text.push_str(&span.plain());
                            }
                        }
                    }
                    Block::Image { destination, .. } => text.push_str(destination),
                    Block::Query { source } => text.push_str(source),
                    Block::Rule => {}
                }
            }
        }
        walk(blocks, &mut text, &mut links);
        assert!(text.contains("texto alvo"), "{text}");
        // The embed is a callout: its head is the source, its body is the embedded note.
        assert!(text.contains("Alvo › Um"), "{text}");
        assert_eq!(links, ["Fim"]);
    }
}
