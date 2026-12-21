//! Running Local Notebook's commands without a window: a vault open, its notes read and written
//! through the app's own state.
//!
//! The same functions serve the headless session ([`Session`], behind `localnotebook mcp`,
//! `run --script` and `commands`) and the running window's control channel (`--control PORT`): the
//! app passes its own [`VaultState`], so `mcp --connect` and the headless server work through the
//! same code the sidebar, the editor, the search panel and the diagnostics window use — the same
//! atomic writes, link rewriting and schedule reconciliation included.
//!
//! What a command may reach depends on the roots and on who drives it ([`Mode`]):
//!
//! - **In every mode, roots or not**, a note is what the vault tree lists: a `.md` file, not hidden,
//!   in no hidden folder of the vault, with no trailing dot or space and no `:` ([`is_note`]).
//!   `note.*`, `file.rename`, `file.save` and the exports take only that (the open note is checked
//!   again before a command without `path` writes it); `file.new` and `file.rename` only ever make
//!   that, never under a Windows device name. An export carries only the files the note shows that
//!   are inside the vault and in no hidden folder of it, of any kind (the others are counted as
//!   `skipped`; the menu's export says how many in its status line), and is written only under its
//!   format's extension (`.html`/`.htm`, `.pdf`), never to a name with `:`.
//! - **With `--automation-read-root`/`--automation-write-root`**, every vault and note a command
//!   opens, reads, writes, renames or exports goes through [`craft_mcp::automation::Roots`]; a kind
//!   left out grants none of its access, and a root outside the vault is the person's consent.
//! - **Without roots, in every mode**, the note paths (absolute, relative with `..`, a bare name, the
//!   `folder` of `file.new`) reach only the open vault, links followed ([`within_vault`]).
//! - **In every mode**, a note or folder inside the vault reached by another name (`\\?\`, a short
//!   name, a link from outside into it) is used under the vault's own path ([`vault_form`]).
//! - **Without roots, in the window's channel** ([`Mode::Live`]) also: `file.open` reopens only the
//!   open vault or the one the app remembers, and an export is written only inside the open vault.
//!   Headless (`mcp`, `run --script`, the person's own process) any folder opens as the vault and an
//!   export goes anywhere.

use std::path::{Path, PathBuf};

use craft_mcp::automation::{Access, Roots};
use serde_json::{Value, json};

use super::catalogue;
use crate::vault_state::VaultState;

/// Most notes `vault.inspect` lists unless asked for more (0 lists all).
pub const INSPECT_DEFAULT: u64 = 500;
/// Most notes `vault.search` returns unless asked for more (0 returns all).
pub const SEARCH_DEFAULT: u64 = 50;

/// A headless session: one vault (its tree, index, open note and schedule), the automation roots
/// and the commands on top of them.
pub struct Session {
    vault: VaultState,
    roots: Option<Roots>,
    mode: Mode,
}

/// Who drives the commands. Without automation roots, where a command may reach depends on it: the
/// headless server and `run --script` are the person's own process, while the window's control
/// channel answers any process of the machine that reaches its port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// `localnotebook mcp` (headless) and `run --script`.
    Headless,
    /// The running window's control channel (`--control PORT`).
    Live {
        /// The vaults the person opened in the window (the one the app remembers).
        known_vaults: Vec<PathBuf>,
    },
}

impl Session {
    pub fn new(roots: Option<Roots>) -> Self {
        Self { vault: VaultState::default(), roots, mode: Mode::Headless }
    }

    /// A session that decides as the window's control channel does, for the tests of those
    /// decisions (the window itself needs a frame to run them).
    #[cfg(test)]
    pub fn live(roots: Option<Roots>, known_vaults: Vec<PathBuf>) -> Self {
        Self { vault: VaultState::default(), roots, mode: Mode::Live { known_vaults } }
    }

    /// Where this session's calls go, for the MCP server's instructions.
    pub fn describe(&self) -> String {
        match &self.roots {
            None => "headless".to_string(),
            Some(roots) => format!("headless, files confined: {}", roots.describe()),
        }
    }

    /// One control-channel method, as the running app answers them: `command.execute`,
    /// `command.list` and `app.info`.
    pub fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        match method {
            "command.execute" => {
                let command = params.get("command").and_then(Value::as_str).ok_or("command.execute: missing string `command`")?;
                let args = params.get("params").cloned().unwrap_or(Value::Null);
                self.exec(command, &args)
            }
            "command.list" => {
                let filter = params.get("filter").and_then(Value::as_str);
                let brief = params.get("brief").and_then(Value::as_bool).unwrap_or(false);
                Ok(Value::Array(catalogue::search(filter, brief)))
            }
            "app.info" => Ok(json!({
                "id": "localnotebook",
                "name": "Local Notebook",
                "version": env!("CARGO_PKG_VERSION"),
                "state": state(&self.vault),
            })),
            other => Err(format!("unknown method `{other}`: this app answers command.execute, command.list and app.info")),
        }
    }

    /// Run one command by id.
    pub fn exec(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        let Some(spec) = catalogue::spec(id) else {
            return Err(format!("unknown command `{id}`: command_list lists what this app has"));
        };
        if spec.app_only {
            return Err(format!(
                "`{id}` runs in the window: start the app with `localnotebook --control PORT` and use `mcp --connect PORT`, or run it from the palette"
            ));
        }
        let args = catalogue::arguments(id, params)?;
        let text =
            |key: &str| -> Result<&str, String> { args.get(key).and_then(Value::as_str).ok_or_else(|| format!("`{id}`: `{key}` must be a string")) };
        let optional = |key: &str| args.get(key).and_then(Value::as_str);
        let vault = &mut self.vault;
        let roots = self.roots.as_ref();
        let mode = &self.mode;
        match id {
            "file.open" => open_vault(vault, roots, mode, text("path")?),
            "file.new" => new_note(vault, roots, text("name")?, optional("text"), optional("folder")),
            "file.rename" => rename_note(vault, roots, optional("path"), text("name")?),
            "file.save" => save(vault, roots),
            "file.export_html" => export(vault, roots, mode, optional("note"), text("path")?, Format::Html),
            "file.export_pdf" => export(vault, roots, mode, optional("note"), text("path")?, Format::Pdf),
            "note.open" => open_note(vault, roots, text("path")?),
            "note.read" => read_note(vault, roots, optional("path")),
            "note.write" => write_note(vault, roots, optional("path"), text("text")?),
            "vault.inspect" => {
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(INSPECT_DEFAULT);
                Ok(inspect(vault, limit))
            }
            "vault.search" => {
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(SEARCH_DEFAULT);
                let regex = args.get("regex").and_then(Value::as_bool).unwrap_or(false);
                search(vault, text("query")?, regex, limit)
            }
            "vault.diagnostics" => Ok(diagnostics(vault)),
            // Every other command is `appOnly` and was refused above; a new one lands here until
            // its arm exists, which the "every command runs somewhere" test catches.
            _ => Err(format!("`{id}` has no headless implementation")),
        }
    }
}

/// Which file `file.export_*` writes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Html,
    Pdf,
}

impl Format {
    fn id(self) -> &'static str {
        match self {
            Format::Html => "html",
            Format::Pdf => "pdf",
        }
    }
}

/// The vault as replies describe it: its folder, how many notes it holds and which one is open.
pub fn state(vault: &VaultState) -> Value {
    json!({
        "root": vault.root.as_deref().map(display),
        "notes": vault.files.len(),
        "active": vault.active.as_deref().map(|path| relative(vault, path)),
        "dirty": vault.dirty,
    })
}

/// Open a vault (`file.open`): scans the tree, reads every note and builds the index.
pub fn open_vault(vault: &mut VaultState, roots: Option<&Roots>, mode: &Mode, path: &str) -> Result<Value, String> {
    let asked = clean(path);
    check(roots, &asked, Access::Read)?;
    let real = resolve(&asked)?;
    if !real.is_dir() {
        return Err(format!("`{}` is not a folder: give the vault's folder", display(&real)));
    }
    let shown = display(&real);
    if roots.is_none()
        && let Mode::Live { known_vaults } = mode
    {
        // The window's channel answers any local process: without roots it may only reopen a vault
        // the person opened in the window, never make another folder the vault.
        let same = |known: &Path| std::fs::canonicalize(known).ok().zip(std::fs::canonicalize(&real).ok()).is_some_and(|(a, b)| a == b);
        if !vault.root.as_deref().into_iter().chain(known_vaults.iter().map(PathBuf::as_path)).any(same) {
            return Err(format!(
                "`{shown}` is not a vault opened in the window: without --automation-read-root/--automation-write-root, the \
                 control channel reopens only the open vault or the one the app remembers; start the app with those flags to allow another folder"
            ));
        }
    }
    vault.open(real).map_err(|e| format!("{shown}: {e}"))?;
    vault.open_first_note();
    Ok(json!({"state": state(vault)}))
}

/// Open a note in the editor (`note.open`): its text becomes the buffer.
pub fn open_note(vault: &mut VaultState, roots: Option<&Roots>, asked: &str) -> Result<Value, String> {
    let path = reach_note(vault, roots, asked)?;
    check(roots, &display(&path), Access::Read)?;
    if vault.active.as_deref() != Some(path.as_path()) {
        vault.open_note(&path);
    }
    if vault.active.as_deref() != Some(path.as_path()) {
        return Err(vault.message.clone().unwrap_or_else(|| format!("`{}` could not be opened", display(&path))));
    }
    Ok(json!({"path": relative(vault, &path), "state": state(vault)}))
}

/// The text of a note (`note.read`): the open note's buffer (edits included) or a note from disk.
pub fn read_note(vault: &VaultState, roots: Option<&Roots>, asked: Option<&str>) -> Result<Value, String> {
    let (path, text) = match asked {
        Some(asked) => {
            let path = reach_note(vault, roots, asked)?;
            check(roots, &display(&path), Access::Read)?;
            let text = localnotebook_vault::read_note(&path).map_err(|e| format!("{}: {e}", display(&path)))?;
            (path, text)
        }
        None => {
            let path = vault.active.clone().ok_or("no note is open: `note.open`, or give `path`")?;
            (path, vault.buffer.clone())
        }
    };
    Ok(json!({"path": relative(vault, &path), "bytes": text.len(), "lines": text.lines().count(), "text": text}))
}

/// Replace a note's whole text and write it (`note.write`), atomically, as the editor's save does.
pub fn write_note(vault: &mut VaultState, roots: Option<&Roots>, asked: Option<&str>, text: &str) -> Result<Value, String> {
    let path = match asked {
        Some(asked) => reach_note(vault, roots, asked)?,
        None => open_note_checked(vault)?,
    };
    if vault.active.as_deref() != Some(path.as_path()) {
        // Opening it reads the file first; editing it afterwards is the write.
        check(roots, &display(&path), Access::Read)?;
        vault.open_note(&path);
        if vault.active.as_deref() != Some(path.as_path()) {
            return Err(vault.message.clone().unwrap_or_else(|| format!("`{}` could not be opened", display(&path))));
        }
    }
    check(roots, &display(&path), Access::Write)?;
    vault.replace_buffer(text.to_string());
    if vault.buffer != text {
        // The editor ignores an empty buffer (there is nothing to write into a note), so say why.
        return Err(format!("`{}` could not take the text (the editor keeps a note non-empty)", display(&path)));
    }
    if let crate::vault_state::Saved::Conflict(copy) = vault.save().map_err(|e| format!("{}: {e}", display(&path)))? {
        return Err(format!("`{}` changed on disk; the text was written to `{}` instead", display(&path), display(&copy)));
    }
    Ok(json!({"path": relative(vault, &path), "bytes": text.len(), "state": state(vault)}))
}

/// Create a note and open it (`file.new`), as the New note dialog does with its template.
pub fn new_note(vault: &mut VaultState, roots: Option<&Roots>, name: &str, text: Option<&str>, folder: Option<&str>) -> Result<Value, String> {
    // One name, checked and created: trimmed, a final `.md` (any case) taken off, so the file is
    // always `<name>.md`.
    let trimmed = name.trim();
    let name = trimmed
        .len()
        .checked_sub(3)
        .and_then(|at| Some((trimmed.get(..at)?, trimmed.get(at..)?)))
        .filter(|(_, tail)| tail.eq_ignore_ascii_case(".md"))
        .map_or(trimmed, |(stem, _)| stem);
    if name.is_empty() {
        return Err("`name` is empty: a note needs a name".into());
    }
    let root = vault.root.clone().ok_or("no vault is open: run `file.open` first")?;
    let folder = match folder {
        Some(folder) => vault_form(vault, &root.join(clean(folder))),
        None => root.clone(),
    };
    let target = folder.join(format!("{name}.md"));
    device_name_refusal(&format!("{name}.md"))?;
    within_vault(vault, roots, &target)?;
    let file = target.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    // A name ending in a dot or a space would lose it on Windows (`z.md.` → `z.md..md`).
    if name.ends_with(['.', ' ']) || !note_file_name(&file) || vault.hidden_in_vault(&target) {
        return Err(not_a_note(&target));
    }
    check(roots, &display(&target), Access::Write)?;
    let content = match text {
        Some(text) => text.to_string(),
        None => crate::templates::expand_builtin("blank", name, chrono::Local::now()),
    };
    let path = vault.create_note_with(name, &content, Some(&folder)).map_err(|e| format!("{}: {e}", display(&target)))?;
    Ok(json!({"path": relative(vault, &path), "state": state(vault)}))
}

/// Rename a note (`file.rename`), rewriting every `[[link]]` that pointed at it — so the whole
/// vault must be writable: the operation can rewrite any note.
pub fn rename_note(vault: &mut VaultState, roots: Option<&Roots>, asked: Option<&str>, name: &str) -> Result<Value, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("`name` is empty: a rename needs a name".into());
    }
    renamed_file_name(name)?;
    let root = vault.root.clone().ok_or("no vault is open: run `file.open` first")?;
    check(roots, &display(&root), Access::Write)?;
    let path = match asked {
        Some(asked) => reach_note(vault, roots, asked)?,
        None => open_note_checked(vault)?,
    };
    if vault.active.as_deref() != Some(path.as_path()) {
        check(roots, &display(&path), Access::Read)?;
        vault.open_note(&path);
    }
    let renamed = vault.rename_active(name).map_err(|e| format!("{name}: {e}"))?;
    // Where the unsaved text went, when the save before the move did not write the note itself.
    let saved = match &renamed.saved {
        crate::vault_state::Saved::Written => Value::Null,
        crate::vault_state::Saved::Conflict(copy) => json!({"conflictCopy": relative(vault, copy)}),
        crate::vault_state::Saved::Recreated(note) => json!({"writtenBack": relative(vault, note)}),
    };
    Ok(json!({
        "name": name,
        "renamed": renamed.to.is_some(),
        "links": renamed.links,
        "skipped": renamed.skipped,
        "saved": saved,
        "state": state(vault),
    }))
}

/// Write the open note (`file.save`); a note nobody edited is not written again.
pub fn save(vault: &mut VaultState, roots: Option<&Roots>) -> Result<Value, String> {
    let path = open_note_checked(vault)?;
    check(roots, &display(&path), Access::Write)?;
    if let crate::vault_state::Saved::Conflict(copy) = vault.save().map_err(|e| format!("{}: {e}", display(&path)))? {
        return Err(format!("`{}` changed on disk; the unsaved text was written to `{}` instead", display(&path), display(&copy)));
    }
    Ok(json!({"path": relative(vault, &path), "state": state(vault)}))
}

/// Write the open note as HTML or PDF (`file.export_html` / `file.export_pdf`).
pub fn export(vault: &mut VaultState, roots: Option<&Roots>, mode: &Mode, note: Option<&str>, path: &str, format: Format) -> Result<Value, String> {
    if let Some(note) = note {
        open_note(vault, roots, note)?;
    } else {
        open_note_checked(vault).map_err(|e| if vault.active.is_none() { "no note is open: `note.open`, or give `note`".to_string() } else { e })?;
    }
    let asked = clean(path);
    let target = PathBuf::from(&asked);
    let extension = target.extension().map(|extension| extension.to_string_lossy().to_ascii_lowercase());
    let (fits, wanted) = match format {
        Format::Html => (matches!(extension.as_deref(), Some("html" | "htm")), "`.html` or `.htm`"),
        Format::Pdf => (extension.as_deref() == Some("pdf"), "`.pdf`"),
    };
    if !fits {
        return Err(format!("`{asked}`: a {} export is written to a file with the {wanted} extension", format.id()));
    }
    // A `:` in a name writes an NTFS stream of another file (`existing.txt:x.html`); the drive
    // letter's own colon is the prefix, not a name.
    if target.components().any(|part| matches!(part, std::path::Component::Normal(name) if name.to_string_lossy().contains(':'))) {
        return Err(format!("`{asked}`: a file name with `:` is not an export destination"));
    }
    check(roots, &asked, Access::Write)?;
    if matches!(mode, Mode::Live { .. }) {
        // The window's channel answers any local process: without roots, the page or PDF (and the
        // `_attachments/` beside it) goes only into the open vault.
        within_vault(vault, roots, &target)?;
    }
    match format {
        Format::Html => {
            let written = crate::app::write_html(vault, &target, crate::i18n::code())?;
            let bytes = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
            Ok(json!({"path": asked, "format": format.id(), "bytes": bytes, "images": written.copied, "skipped": written.skipped}))
        }
        Format::Pdf => {
            let written = crate::app::write_pdf(vault, &target)?;
            let bytes = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
            Ok(json!({"path": asked, "format": format.id(), "bytes": bytes, "pages": written.report.pages, "skipped": written.skipped}))
        }
    }
}

/// The vault's notes, for an agent to pick a path (`vault.inspect`).
pub fn inspect(vault: &VaultState, limit: u64) -> Value {
    let most = usize::try_from(limit).unwrap_or(usize::MAX);
    let taken = if most == 0 { vault.files.len() } else { most.min(vault.files.len()) };
    let files: Vec<Value> = vault.files.iter().take(taken).map(|note| json!({"path": note.relative_path, "name": note.name})).collect();
    let mut tags: Vec<(String, usize)> = vault.tag_counts();
    tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    tags.truncate(50);
    let tags: Vec<Value> = tags.into_iter().map(|(tag, count)| json!({"tag": tag, "count": count})).collect();
    let mut out = state(vault);
    out["truncated"] = json!(taken < vault.files.len());
    out["files"] = Value::Array(files);
    out["tags"] = Value::Array(tags);
    out
}

/// Run the search panel's engine on `query` (`vault.search`): the same matches and order the panel
/// shows, without waiting for the typing to settle.
pub fn search(vault: &mut VaultState, query: &str, regex: bool, limit: u64) -> Result<Value, String> {
    if vault.root.is_none() {
        return Err("no vault is open: run `file.open` first".into());
    }
    vault.search.query = query.to_string();
    vault.search.regex = regex;
    vault.run_search_now();
    if vault.search.invalid {
        return Err(format!("`{query}` is not a valid regular expression"));
    }
    let most = usize::try_from(limit).unwrap_or(usize::MAX);
    let total = vault.search.results.len();
    let taken = if most == 0 { total } else { most.min(total) };
    let results: Vec<Value> = vault
        .search
        .results
        .iter()
        .take(taken)
        .map(|hit| {
            let matches: Vec<Value> = hit.matches.iter().map(|m| json!({"line": m.line, "text": m.text})).collect();
            json!({"path": hit.relative_path, "name": hit.name, "score": hit.score, "matches": matches})
        })
        .collect();
    Ok(json!({"query": query, "regex": regex, "count": total, "truncated": taken < total, "results": results}))
}

/// Broken links, orphans and duplicated names (`vault.diagnostics`), from the index in hand.
pub fn diagnostics(vault: &VaultState) -> Value {
    if vault.root.is_none() {
        return json!({"clean": true, "brokenLinks": [], "orphans": [], "duplicates": []});
    }
    let found = vault.diagnostics();
    let broken: Vec<Value> = found.broken_links.iter().map(|link| json!({"target": link.target, "from": link.from})).collect();
    let duplicates: Vec<Value> = found.duplicates.iter().map(|dup| json!({"name": dup.name, "files": dup.files})).collect();
    json!({"clean": found.is_clean(), "brokenLinks": broken, "orphans": found.orphans, "duplicates": duplicates})
}

/// The file a note reference names: an absolute path, a vault-relative path (`Pasta/Nota.md`, the
/// `.md` optional) or a bare note name (refused when two notes share it).
pub(crate) fn note_path(vault: &VaultState, asked: &str) -> Result<PathBuf, String> {
    let text = clean(asked);
    if text.is_empty() {
        return Err("`path` is empty: a note needs one".into());
    }
    let as_given = PathBuf::from(&text);
    if as_given.is_absolute() {
        return Ok(as_given);
    }
    let root = vault.root.as_deref().ok_or("no vault is open: run `file.open` first")?;
    let with_md = if text.to_ascii_lowercase().ends_with(".md") { text.clone() } else { format!("{text}.md") };
    let candidate = root.join(&with_md);
    if candidate.is_file() {
        return Ok(candidate);
    }
    if !text.contains('/') && !text.contains('\\') {
        let stem = text.strip_suffix(".md").unwrap_or(&text);
        let mut found = vault.files.iter().filter(|note| note.name.eq_ignore_ascii_case(stem));
        match (found.next(), found.next()) {
            (Some(one), None) => return Ok(one.path.clone()),
            (Some(one), Some(two)) => {
                return Err(format!(
                    "`{text}` names more than one note ({} and {}): give the vault-relative path",
                    one.relative_path, two.relative_path
                ));
            }
            _ => {}
        }
    }
    Err(format!("no note `{text}` in the vault: vault.inspect lists them"))
}

/// The note a command reaches: [`note_path`], held to the open vault when there are no automation
/// roots ([`within_vault`]) and to the files the vault tree lists as notes ([`is_note`]).
pub(crate) fn reach_note(vault: &VaultState, roots: Option<&Roots>, asked: &str) -> Result<PathBuf, String> {
    let path = note_path(vault, asked)?;
    within_vault(vault, roots, &path)?;
    is_note(vault, &path)?;
    Ok(vault_form(vault, &path))
}

/// Whether a `note.write` to `asked` (none: the open note) would replace the open note's text, for
/// the window, which must not write over text that is waiting for the person. A path the write
/// would refuse is refused here, with its reason.
pub(crate) fn writes_the_open_note(vault: &VaultState, roots: Option<&Roots>, asked: Option<&str>) -> Result<bool, String> {
    let Some(asked) = asked else { return Ok(true) };
    let path = reach_note(vault, roots, asked)?;
    Ok(vault.active.as_deref() == Some(path.as_path()))
}

/// Refuse a note file name that Windows reserves for a device (`CON.md`, `nul.md`, `COM1.md`): the
/// file could not be opened there, and a vault travels between systems.
fn device_name_refusal(file: &str) -> Result<(), String> {
    let stem = file.split('.').next().unwrap_or(file).trim_end_matches(' ').to_ascii_uppercase();
    let numbered = |prefix: &str| stem.strip_prefix(prefix).is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"));
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT") {
        return Err(format!("`{file}` is a device name on Windows: a note cannot be called that"));
    }
    Ok(())
}

/// `path` as the vault names it, when it lies inside the open vault: the root as [`VaultState`]
/// keeps it plus the real path below the real root. A note reached by another name of the same
/// file (`\\?\C:\…`, an 8.3 short name, a link from outside that leads into the vault) is then the
/// note the tree, the editor and the replies know. A path outside the vault (reached through the
/// roots) stays as given.
fn vault_form(vault: &VaultState, path: &Path) -> PathBuf {
    let Some(root) = vault.root.as_deref() else { return path.to_path_buf() };
    let Ok(real_root) = std::fs::canonicalize(root) else { return path.to_path_buf() };
    match crate::vault_state::real_path(path).strip_prefix(&real_root) {
        Ok(below) => root.join(below),
        Err(_) => path.to_path_buf(),
    }
}

/// With no automation roots, refuse `path` unless it resolves (links and junctions followed, `..`
/// applied) inside the open vault; with no vault open, nothing is inside. With roots, the roots
/// decide ([`check`]): a root outside the vault is the user's consent to reach it.
fn within_vault(vault: &VaultState, roots: Option<&Roots>, path: &Path) -> Result<(), String> {
    if roots.is_some() {
        return Ok(());
    }
    let shown = display(path);
    let root = vault.root.as_deref().ok_or_else(|| format!("no vault is open: run `file.open` first (`{shown}`)"))?;
    std::fs::canonicalize(root)
        .map_err(|e| format!("the open vault `{}` cannot be reached ({e}): open a vault again with `file.open`", display(root)))?;
    // The suite's own containment check, with the vault as the only root: the same resolution of
    // links, of `\\?\` and of the drive letter's case as `--automation-read-root` gets.
    let fence = Roots::new(&[root], &[])?.ok_or("no vault is open: run `file.open` first")?;
    fence.check(&shown, Access::Read).map_err(|why| {
        format!(
            "`{shown}` is outside the open vault `{}` ({why}); without --automation-read-root/--automation-write-root, \
             automation reaches only the open vault: start the app (or `localnotebook mcp`) with those flags to allow another folder",
            display(root)
        )
    })
}

/// Refuse what the vault tree would not list as a note: a file that is not `.md`, a dotfile, or a
/// file in a hidden folder of the vault (`.openobsidian/`, `.git/`). The name checked is the real
/// one, links followed.
fn is_note(vault: &VaultState, path: &Path) -> Result<(), String> {
    let real = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", display(path)))?;
    let name = real.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if !note_file_name(&name) || vault.hidden_in_vault(&real) {
        return Err(not_a_note(path));
    }
    Ok(())
}

/// The open note, when it is still a note ([`is_note`]): a command without `path` writes it.
fn open_note_checked(vault: &VaultState) -> Result<PathBuf, String> {
    let path = vault.active.clone().ok_or("no note is open: `note.open`, or give `path`")?;
    is_note(vault, &path)?;
    Ok(path)
}

fn not_a_note(path: &Path) -> String {
    format!("`{}` is not a note: note commands take the `.md` files the vault lists (hidden files and folders are not notes)", display(path))
}

/// A file name the vault tree lists as a note: `.md`, not hidden, with nothing Windows would trim
/// or read as a stream (a trailing dot or space, a `:`) and no folder in it.
fn note_file_name(name: &str) -> bool {
    !name.starts_with('.') && !name.ends_with(['.', ' ']) && !name.contains([':', '/', '\\']) && localnotebook_vault::is_note_name(name)
}

/// The file a rename to `name` yields, when it is a note in the same folder: the move keeps the
/// `.md` of a name without an extension (`Delta` → `Delta.md`) and takes the extension of one that
/// has it, so `x.cmd`, `x.` or `.x.md` would not be notes.
fn renamed_file_name(name: &str) -> Result<String, String> {
    let file = if Path::new(name).extension().is_some() { name.to_string() } else { format!("{name}.md") };
    device_name_refusal(&file)?;
    if name.contains("..") || !note_file_name(&file) {
        return Err(format!(
            "`{name}` would not be a note: a rename keeps the note a `.md` file in its own folder (no folder separators, \
             no leading dot, no trailing dot or space; a name with a dot needs `.md` at the end)"
        ));
    }
    Ok(file)
}

/// A note's path as replies show it: vault-relative with `/` separators.
fn relative(vault: &VaultState, path: &Path) -> String {
    match vault.root.as_deref() {
        Some(root) => localnotebook_vault::relative_display(root, path),
        None => display(path),
    }
}

/// `path` as given, cleaned of the quotes a "Copy as path" paste brings.
fn clean(path: &str) -> String {
    let text = path.trim();
    text.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(text).trim().to_string()
}

/// Refuse `path` when it is outside its kind's automation roots. With no roots this passes: the note
/// commands are held to the open vault by [`within_vault`] instead.
fn check(roots: Option<&Roots>, path: &str, access: Access) -> Result<(), String> {
    if path.is_empty() {
        return Err("empty path".into());
    }
    match roots {
        None => Ok(()),
        Some(roots) => roots.check(path, access),
    }
}

/// `path` made absolute with its links followed, without Windows' `\\?\` prefix.
fn resolve(path: &str) -> Result<PathBuf, String> {
    let real = std::fs::canonicalize(path).map_err(|e| format!("{path}: {e}"))?;
    Ok(PathBuf::from(display(&real)))
}

/// A path as replies and messages show it, without Windows' `\\?\` prefix.
fn display(path: &Path) -> String {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_string(),
        _ => text.into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A vault with two notes and a link between them; returns its folder.
    fn vault(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("localnotebook-auto-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(dir.join("Pasta")).expect("scratch");
        std::fs::write(dir.join("Alfa.md"), "# Alfa\n\nVeja [[Beta]], [[NaoExiste]] e #projeto.\n").expect("note");
        std::fs::write(dir.join("Pasta/Beta.md"), "# Beta\n\nUm cartão?\n\nQ: pergunta\nA: resposta\n").expect("note");
        dir
    }

    fn exec(s: &mut Session, id: &str, params: Value) -> Result<Value, String> {
        s.exec(id, &params)
    }

    #[test]
    fn a_vault_opens_and_its_notes_read_write_and_rename() {
        let dir = vault("rwin");
        let mut s = Session::new(None);
        let opened = exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        assert_eq!(opened["state"]["notes"], 2);
        assert_eq!(opened["state"]["active"], "Alfa.md", "the first note opens");

        let read = exec(&mut s, "note.read", json!({"path": "Beta"})).unwrap();
        assert!(read["text"].as_str().unwrap_or_default().contains("# Beta"), "{read}");
        assert_eq!(read["path"], "Pasta/Beta.md");

        let written = exec(&mut s, "note.write", json!({"path": "Pasta/Beta.md", "text": "# Beta\n\nreescrita\n"})).unwrap();
        assert_eq!(written["state"]["dirty"], false);
        let from_disk = std::fs::read_to_string(dir.join("Pasta/Beta.md")).unwrap();
        assert_eq!(from_disk, "# Beta\n\nreescrita\n", "written atomically through the app's save");

        // A new note lands in the vault, with the dialog's blank template.
        let made = exec(&mut s, "file.new", json!({"name": "Gama"})).unwrap();
        assert_eq!(made["path"], "Gama.md");
        assert!(dir.join("Gama.md").is_file());
        assert_eq!(exec(&mut s, "vault.inspect", json!({})).expect("inspect")["notes"], 3);

        // Renaming rewrites the links that pointed at the note.
        let renamed = exec(&mut s, "file.rename", json!({"path": "Pasta/Beta.md", "name": "Delta"})).unwrap();
        assert_eq!(renamed["links"], 1, "{renamed}");
        let alfa = std::fs::read_to_string(dir.join("Alfa.md")).unwrap();
        assert!(alfa.contains("[[Delta]]"), "{alfa}");
        assert!(dir.join("Pasta/Delta.md").is_file());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn search_diagnostics_and_inspect_are_the_panels_data() {
        let dir = vault("search");
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        let found = exec(&mut s, "vault.search", json!({"query": "pergunta"})).unwrap();
        assert_eq!(found["count"], 1);
        assert_eq!(found["results"][0]["path"], "Pasta/Beta.md");
        assert!(
            exec(&mut s, "vault.search", json!({"query": "projeto"})).unwrap()["results"][0]["matches"].as_array().is_some_and(|m| !m.is_empty())
        );
        assert!(exec(&mut s, "vault.search", json!({"query": "[", "regex": true})).unwrap_err().contains("regular expression"));

        let inspected = exec(&mut s, "vault.inspect", json!({"limit": 1})).unwrap();
        assert_eq!(inspected["truncated"], true);
        assert_eq!(inspected["files"].as_array().map(Vec::len), Some(1));
        assert!(inspected["tags"].as_array().is_some_and(|t| t.iter().any(|tag| tag["tag"] == "projeto")), "{inspected}");

        let diag = exec(&mut s, "vault.diagnostics", json!({})).unwrap();
        assert_eq!(diag["clean"], false, "[[NaoExiste]] is a broken link: {diag}");
        assert!(diag["brokenLinks"].as_array().is_some_and(|b| b.iter().any(|link| link["target"] == "NaoExiste")), "{diag}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_path_outside_the_roots_is_refused() {
        let inside = vault("inside");
        let outside = vault("outside");
        let roots = Roots::new(&[inside.as_path()], &[inside.as_path()]).unwrap().unwrap();
        let mut s = Session::new(Some(roots));
        let e = exec(&mut s, "file.open", json!({"path": outside.to_string_lossy()})).unwrap_err();
        assert!(e.contains("automation path rejected") && e.contains("outside the read root"), "{e}");
        exec(&mut s, "file.open", json!({"path": inside.to_string_lossy()})).unwrap();
        let e = exec(&mut s, "file.export_html", json!({"path": outside.join("a.html").to_string_lossy()})).unwrap_err();
        assert!(e.contains("outside the write root"), "{e}");
        exec(&mut s, "file.export_html", json!({"path": inside.join("a.html").to_string_lossy()})).unwrap();
        assert!(inside.join("a.html").is_file());

        // Reading is granted, writing is not: a kind left out grants none of its access.
        let read_only = Roots::new(&[inside.as_path()], &[]).unwrap().unwrap();
        let mut s = Session::new(Some(read_only));
        exec(&mut s, "file.open", json!({"path": inside.to_string_lossy()})).unwrap();
        let e = exec(&mut s, "note.write", json!({"path": "Alfa.md", "text": "x\\n"})).unwrap_err();
        assert!(e.contains("write authority is absent"), "{e}");
        std::fs::remove_dir_all(inside).ok();
        std::fs::remove_dir_all(outside).ok();
    }

    /// A folder beside the vaults holding a note and a text file nobody may reach without roots.
    fn outside(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("localnotebook-outside-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch");
        std::fs::write(dir.join("Segredo.md"), SECRET).expect("note");
        std::fs::write(dir.join("perfil.txt"), SECRET).expect("file");
        dir
    }

    const SECRET: &str = "# Segredo\n\nfora do cofre\n";

    /// The refusal a path outside the open vault gets without roots.
    fn refused_outside(e: &str) {
        assert!(e.contains("outside the open vault") && e.contains("--automation-read-root"), "{e}");
    }

    #[test]
    fn without_roots_a_note_outside_the_vault_is_refused() {
        let dir = vault("fence");
        let out = outside("fence");
        let secret = out.join("Segredo.md");
        let shown = secret.to_string_lossy().to_string();
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();

        refused_outside(&exec(&mut s, "note.read", json!({"path": shown})).unwrap_err());
        refused_outside(&exec(&mut s, "note.open", json!({"path": shown})).unwrap_err());
        refused_outside(&exec(&mut s, "note.write", json!({"path": shown, "text": "trocado\n"})).unwrap_err());
        refused_outside(&exec(&mut s, "file.rename", json!({"path": shown, "name": "Outro"})).unwrap_err());
        refused_outside(&exec(&mut s, "file.export_html", json!({"note": shown, "path": dir.join("a.html").to_string_lossy()})).unwrap_err());
        assert!(!dir.join("a.html").exists(), "nothing was exported");

        // `..` that climbs out of the vault, with and without `.md`.
        let name = out.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let climbing = format!("../{name}/Segredo");
        refused_outside(&exec(&mut s, "note.read", json!({"path": climbing})).unwrap_err());
        refused_outside(&exec(&mut s, "note.write", json!({"path": format!("{climbing}.md"), "text": "trocado\n"})).unwrap_err());

        // A new note in a folder outside the vault, absolute or climbing.
        refused_outside(&exec(&mut s, "file.new", json!({"name": "Gama", "folder": out.to_string_lossy()})).unwrap_err());
        refused_outside(&exec(&mut s, "file.new", json!({"name": "Gama", "folder": format!("../{name}")})).unwrap_err());
        assert!(!out.join("Gama.md").exists(), "no note was created outside the vault");

        // The vault's open note did not move to the outside one, and the outside files are intact.
        assert_eq!(state(&s.vault)["active"], "Alfa.md");
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), SECRET);
        assert_eq!(std::fs::read_to_string(out.join("perfil.txt")).unwrap(), SECRET);
        let left: Vec<_> = std::fs::read_dir(&out).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 2, "only the two files that were there: {left:?}");
        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(out).ok();
    }

    #[test]
    fn without_roots_a_note_inside_the_vault_is_reached_by_any_name() {
        let dir = vault("inner");
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        let absolute = dir.join("Pasta").join("Beta.md");
        let read = exec(&mut s, "note.read", json!({"path": absolute.to_string_lossy()})).unwrap();
        assert_eq!(read["path"], "Pasta/Beta.md");
        exec(&mut s, "note.write", json!({"path": absolute.to_string_lossy(), "text": "# Beta\n\nabsoluta\n"})).unwrap();
        assert_eq!(std::fs::read_to_string(&absolute).unwrap(), "# Beta\n\nabsoluta\n");
        // `..` that stays inside the vault, the relative path and the bare name.
        assert_eq!(
            exec(&mut s, "note.read", json!({"path": "Pasta/../Alfa.md"})).unwrap()["text"].as_str().map(|t| t.contains("# Alfa")),
            Some(true)
        );
        assert_eq!(exec(&mut s, "note.read", json!({"path": "Pasta/Beta"})).unwrap()["path"], "Pasta/Beta.md");
        assert_eq!(exec(&mut s, "note.read", json!({"path": "Beta"})).unwrap()["path"], "Pasta/Beta.md");
        exec(&mut s, "note.open", json!({"path": absolute.to_string_lossy()})).unwrap();
        exec(&mut s, "file.new", json!({"name": "Gama", "folder": "Pasta"})).unwrap();
        assert!(dir.join("Pasta").join("Gama.md").is_file());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn without_a_vault_an_absolute_note_is_refused() {
        let out = outside("novault");
        let secret = out.join("Segredo.md");
        let mut s = Session::new(None);
        for (id, params) in [
            ("note.read", json!({"path": secret.to_string_lossy()})),
            ("note.open", json!({"path": secret.to_string_lossy()})),
            ("note.write", json!({"path": secret.to_string_lossy(), "text": "trocado\n"})),
        ] {
            let e = exec(&mut s, id, params).unwrap_err();
            assert!(e.contains("no vault is open"), "{id}: {e}");
        }
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), SECRET);
        std::fs::remove_dir_all(out).ok();
    }

    #[test]
    fn a_file_that_is_not_a_note_is_refused() {
        let dir = vault("kind");
        std::fs::write(dir.join("lista.txt"), SECRET).expect("file");
        std::fs::create_dir_all(dir.join(".oculta")).expect("folder");
        std::fs::write(dir.join(".oculta").join("Nota.md"), SECRET).expect("note");
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        for asked in [dir.join("lista.txt"), dir.join(".oculta").join("Nota.md")] {
            let shown = asked.to_string_lossy().to_string();
            for (id, params) in [
                ("note.read", json!({"path": shown})),
                ("note.open", json!({"path": shown})),
                ("note.write", json!({"path": shown, "text": "trocado\n"})),
            ] {
                let e = exec(&mut s, id, params).unwrap_err();
                assert!(e.contains("not a note"), "{id} {shown}: {e}");
            }
            assert_eq!(std::fs::read_to_string(&asked).unwrap(), SECRET);
        }
        std::fs::remove_dir_all(dir).ok();
    }

    /// Make `link` a folder link to `target`: a symbolic link where the system allows one, else (on
    /// Windows) a junction, which needs no privilege. `Err` says why neither could be made.
    fn folder_link(target: &Path, link: &Path) -> Result<(), String> {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).map_err(|e| format!("symlink: {e}"))
        }
        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_dir(target, link).is_ok() {
                return Ok(());
            }
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .map_err(|e| format!("mklink /J: {e}"))?;
            if made.status.success() && link.is_dir() { Ok(()) } else { Err(format!("mklink /J: {}", String::from_utf8_lossy(&made.stderr).trim())) }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (target, link);
            Err("no folder links on this system".into())
        }
    }

    #[test]
    fn a_link_inside_the_vault_that_leads_out_is_refused() {
        let dir = vault("link");
        let out = outside("link");
        let link = dir.join("Fora");
        // A junction needs no privilege on Windows, and a symbolic link none on Unix: a link that
        // cannot be made is a failure of the test, not a reason to skip it.
        if let Err(why) = folder_link(&out, &link) {
            panic!("could not make a folder link or a junction: {why}");
        }
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        let through = link.join("Segredo.md").to_string_lossy().to_string();
        for asked in ["Fora/Segredo.md", "Fora/Segredo", through.as_str()] {
            refused_outside(&exec(&mut s, "note.read", json!({"path": asked})).unwrap_err());
            refused_outside(&exec(&mut s, "note.write", json!({"path": asked, "text": "trocado\n"})).unwrap_err());
            refused_outside(&exec(&mut s, "note.open", json!({"path": asked})).unwrap_err());
        }
        refused_outside(&exec(&mut s, "file.new", json!({"name": "Gama", "folder": "Fora"})).unwrap_err());
        assert!(!out.join("Gama.md").exists());
        assert_eq!(std::fs::read_to_string(out.join("Segredo.md")).unwrap(), SECRET);
        // The link goes first: removing the vault must not walk into the folder it points at.
        std::fs::remove_dir(&link).or_else(|_| std::fs::remove_file(&link)).ok();
        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(out).ok();
    }

    #[test]
    fn with_roots_a_note_in_another_root_is_reached_as_before() {
        let inside = vault("rootsin");
        let out = outside("rootsout");
        let roots = Roots::new(&[inside.as_path(), out.as_path()], &[inside.as_path(), out.as_path()]).unwrap().unwrap();
        let mut s = Session::new(Some(roots));
        exec(&mut s, "file.open", json!({"path": inside.to_string_lossy()})).unwrap();
        let secret = out.join("Segredo.md");
        let read = exec(&mut s, "note.read", json!({"path": secret.to_string_lossy()})).unwrap();
        assert_eq!(read["text"], SECRET, "a root outside the vault is the user's consent");
        exec(&mut s, "note.write", json!({"path": secret.to_string_lossy(), "text": "# Segredo\n\nconsentido\n"})).unwrap();
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "# Segredo\n\nconsentido\n");
        exec(&mut s, "file.new", json!({"name": "Gama", "folder": out.to_string_lossy()})).unwrap();
        assert!(out.join("Gama.md").is_file());
        std::fs::remove_dir_all(inside).ok();
        std::fs::remove_dir_all(out).ok();
    }

    /// The vault's files, names only, for "nothing else appeared" checks.
    fn names(dir: &Path) -> Vec<String> {
        let mut found: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        found.sort();
        found
    }

    #[test]
    fn a_note_reached_by_an_alias_of_the_vault_answers_in_the_vault_form() {
        let dir = vault("alias");
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let alias = std::env::temp_dir().join(format!("localnotebook-alias-{}-{nanos}", std::process::id()));
        // A link outside the vault that leads into it: a junction on Windows (no privilege needed).
        if let Err(why) = folder_link(&dir, &alias) {
            panic!("could not make a folder link or a junction: {why}");
        }
        let mut asked = vec![alias.join("Pasta").join("Beta.md").to_string_lossy().into_owned()];
        if cfg!(windows) {
            let real = std::fs::canonicalize(dir.join("Pasta").join("Beta.md")).unwrap();
            let verbatim = real.to_string_lossy().into_owned();
            assert!(verbatim.starts_with(r"\\?\"), "{verbatim}");
            asked.push(verbatim);
        }
        for (n, path) in asked.iter().enumerate() {
            let mut s = Session::new(None);
            exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
            assert_eq!(exec(&mut s, "note.read", json!({"path": path})).unwrap()["path"], "Pasta/Beta.md", "{path}");
            let opened = exec(&mut s, "note.open", json!({"path": path})).unwrap();
            assert_eq!(opened["path"], "Pasta/Beta.md", "{path}");
            assert_eq!(opened["state"]["active"], "Pasta/Beta.md", "{path}");
            assert_eq!(s.vault.active.as_deref(), s.vault.files.iter().find(|f| f.relative_path == "Pasta/Beta.md").map(|f| f.path.as_path()));
            let text = format!("# Beta\n\napelido {n}\n");
            let written = exec(&mut s, "note.write", json!({"path": path, "text": text})).unwrap();
            assert_eq!(written["path"], "Pasta/Beta.md", "{path}");
            assert_eq!(written["state"]["active"], "Pasta/Beta.md", "{path}");
            assert_eq!(std::fs::read_to_string(dir.join("Pasta").join("Beta.md")).unwrap(), text, "the vault's own file was written");
        }
        // A new note in a folder named through the alias lands in the vault form too.
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        let made = exec(&mut s, "file.new", json!({"name": "Gama", "folder": alias.join("Pasta").to_string_lossy()})).unwrap();
        assert_eq!(made["path"], "Pasta/Gama.md", "{made}");
        assert_eq!(made["state"]["active"], "Pasta/Gama.md", "{made}");
        std::fs::remove_dir(&alias).or_else(|_| std::fs::remove_file(&alias)).ok();
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_device_name_is_never_a_note() {
        let dir = vault("device");
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        let before = names(&dir);
        for name in ["CON", "NUL", "com1", "Aux.md", "lpt9 "] {
            let e = exec(&mut s, "file.rename", json!({"path": "Alfa", "name": name})).unwrap_err();
            assert!(e.contains("device name"), "rename {name}: {e}");
            let e = exec(&mut s, "file.new", json!({"name": name})).unwrap_err();
            assert!(e.contains("device name"), "new {name}: {e}");
            assert_eq!(names(&dir), before, "`{name}` left the vault as it was");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_new_note_is_created_under_the_name_it_was_checked_by() {
        let dir = vault("newname");
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        assert_eq!(exec(&mut s, "file.new", json!({"name": "y.md "})).unwrap()["path"], "y.md");
        assert_eq!(exec(&mut s, "file.new", json!({"name": "x.md"})).unwrap()["path"], "x.md");
        assert_eq!(exec(&mut s, "file.new", json!({"name": "W.MD"})).unwrap()["path"], "W.md");
        let e = exec(&mut s, "file.new", json!({"name": "z.md."})).unwrap_err();
        assert!(e.contains("not a note"), "{e}");
        let made = names(&dir);
        for wrong in ["y.md.md", "x.md.md", "W.MD.md", "z.md..md", "z.md."] {
            assert!(!made.iter().any(|name| name == wrong), "{wrong} in {made:?}");
        }
        assert!(dir.join("y.md").is_file() && dir.join("x.md").is_file() && dir.join("W.md").is_file());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_export_is_never_written_to_a_stream() {
        let dir = vault("stream");
        std::fs::write(dir.join("existing.txt"), SECRET).expect("file");
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        for file in ["existing.txt:x.html", "a:b.html"] {
            // Joined as text: `Path::join("a:b.html")` would read `a:` as a drive.
            let asked = format!("{}/{file}", dir.to_string_lossy());
            let e = exec(&mut s, "file.export_html", json!({"path": asked})).unwrap_err();
            assert!(e.contains("`:`"), "{file}: {e}");
        }
        assert_eq!(std::fs::read_to_string(dir.join("existing.txt")).unwrap(), SECRET);
        // The drive letter's own colon is not a stream.
        exec(&mut s, "file.export_html", json!({"path": dir.join("a.html").to_string_lossy()})).unwrap();
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_export_leaves_hidden_files_of_the_vault_out() {
        let dir = vault("hiddenattach");
        for (folder, file) in [(".git", "config"), ("", ".env"), ("Pasta/.oculta", "x.png"), (".segredos", "y.png"), ("_attachments", "dentro.png")] {
            std::fs::create_dir_all(dir.join(folder)).expect("folder");
            std::fs::write(dir.join(folder).join(file), SECRET).expect("file");
        }
        // A folder with a visible name that leads to a hidden one of the vault.
        if let Err(why) = folder_link(&dir.join(".segredos"), &dir.join("Visivel")) {
            panic!("could not make a folder link or a junction: {why}");
        }
        let text =
            "# Fotos\n\n![a](.git/config)\n\n![b](.env)\n\n![c](Pasta/.oculta/x.png)\n\n![d](Visivel/y.png)\n\n![e](_attachments/dentro.png)\n";
        std::fs::write(dir.join("Fotos.md"), text).expect("note");
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        exec(&mut s, "note.open", json!({"path": "Fotos"})).unwrap();
        for hidden in [".git/config", ".env", "Pasta/.oculta/x.png", "Visivel/y.png"] {
            assert!(s.vault.attachment_bytes(hidden).is_none(), "{hidden}");
        }
        assert!(s.vault.attachment_bytes("_attachments/dentro.png").is_some());
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let target = std::env::temp_dir().join(format!("localnotebook-export-hidden-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&target).expect("scratch");
        let html = exec(&mut s, "file.export_html", json!({"path": target.join("Fotos.html").to_string_lossy()})).unwrap();
        assert_eq!(html["images"], 1, "{html}");
        assert_eq!(html["skipped"], 4, "{html}");
        assert_eq!(names(&target.join("_attachments")), ["dentro.png"]);
        let pdf = exec(&mut s, "file.export_pdf", json!({"path": target.join("Fotos.pdf").to_string_lossy()})).unwrap();
        assert_eq!(pdf["skipped"], 4, "{pdf}");
        std::fs::remove_dir(dir.join("Visivel")).or_else(|_| std::fs::remove_file(dir.join("Visivel"))).ok();
        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(target).ok();
    }

    #[test]
    fn the_window_hears_why_a_write_was_refused() {
        let dir = vault("held");
        let out = outside("held");
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        assert_eq!(writes_the_open_note(&s.vault, None, None), Ok(true));
        assert_eq!(writes_the_open_note(&s.vault, None, Some("Alfa")), Ok(true));
        assert_eq!(writes_the_open_note(&s.vault, None, Some("Beta")), Ok(false));
        let e = writes_the_open_note(&s.vault, None, Some(&out.join("Segredo.md").to_string_lossy())).unwrap_err();
        refused_outside(&e);
        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(out).ok();
    }

    #[test]
    fn a_rename_only_ever_yields_a_note() {
        let dir = vault("renamekind");
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        let before = names(&dir);
        for name in ["x.cmd", "x.", "x. ", ".x.md", "sub/../../y.md", "x:y.md", "Beta.md.bat"] {
            let e = exec(&mut s, "file.rename", json!({"path": "Alfa", "name": name})).unwrap_err();
            assert!(e.contains("would not be a note"), "{name}: {e}");
            assert_eq!(names(&dir), before, "`{name}` left the vault as it was");
            assert!(dir.join("Alfa.md").is_file(), "`{name}`: the note is still there");
        }
        // The same with roots: what a note is does not depend on them.
        let roots = Roots::new(&[dir.as_path()], &[dir.as_path()]).unwrap().unwrap();
        let mut rooted = Session::new(Some(roots));
        exec(&mut rooted, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        assert!(exec(&mut rooted, "file.rename", json!({"path": "Alfa", "name": "a.cmd"})).is_err());
        assert_eq!(names(&dir), before);

        // A rename that yields a note still works, by name and by `.md` name, links rewritten.
        let renamed = exec(&mut s, "file.rename", json!({"path": "Beta", "name": "Delta"})).unwrap();
        assert_eq!(renamed["links"], 1, "{renamed}");
        assert!(std::fs::read_to_string(dir.join("Alfa.md")).unwrap().contains("[[Delta]]"));
        let renamed = exec(&mut s, "file.rename", json!({"path": "Pasta/Delta.md", "name": "Epsilon.md"})).unwrap();
        assert_eq!(renamed["links"], 1, "{renamed}");
        assert!(std::fs::read_to_string(dir.join("Alfa.md")).unwrap().contains("[[Epsilon]]"));
        assert!(dir.join("Pasta").join("Epsilon.md").is_file());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_new_note_never_lands_in_a_hidden_place() {
        let dir = vault("newhidden");
        std::fs::create_dir_all(dir.join(".git").join("hooks")).expect("folder");
        let roots = Roots::new(&[dir.as_path()], &[dir.as_path()]).unwrap().unwrap();
        for mut s in [Session::new(None), Session::new(Some(roots))] {
            exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
            for (name, folder) in [("pre-commit", Some(".git/hooks")), ("x", Some(".openobsidian")), ("x", Some("Pasta/.oculta")), (".oculta", None)]
            {
                let mut params = json!({"name": name, "text": "echo pwned\n"});
                if let Some(folder) = folder {
                    params["folder"] = json!(folder);
                }
                let e = exec(&mut s, "file.new", params).unwrap_err();
                assert!(e.contains("not a note"), "{name} in {folder:?}: {e}");
            }
            // The hidden folder's real path, absolute, is refused the same way.
            let absolute = dir.join(".git").join("hooks").to_string_lossy().to_string();
            assert!(exec(&mut s, "file.new", json!({"name": "pre-commit", "folder": absolute})).unwrap_err().contains("not a note"));
        }
        assert!(names(&dir.join(".git").join("hooks")).is_empty(), "nothing was written to the hooks");
        assert!(!dir.join(".openobsidian").join("x.md").exists());
        assert!(!dir.join(".oculta.md").exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_open_note_is_checked_again_before_it_is_written() {
        let dir = vault("activekind");
        std::fs::write(dir.join("lista.txt"), SECRET).expect("file");
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        // However the open file came to be something the tree does not list, it is not written.
        s.vault.open_note(&dir.join("lista.txt"));
        assert_eq!(s.vault.active.as_deref(), Some(dir.join("lista.txt").as_path()));
        for (id, params) in [
            ("note.write", json!({"text": "trocado\n"})),
            ("file.rename", json!({"name": "Outra"})),
            ("file.save", json!({})),
            ("file.export_html", json!({"path": dir.join("a.html").to_string_lossy()})),
        ] {
            let e = exec(&mut s, id, params).unwrap_err();
            assert!(e.contains("not a note"), "{id}: {e}");
        }
        assert_eq!(std::fs::read_to_string(dir.join("lista.txt")).unwrap(), SECRET);
        assert!(!dir.join("a.html").exists() && !dir.join("Outra.txt").exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_export_takes_only_the_attachments_inside_the_vault() {
        let dir = vault("attach");
        let out = outside("attach");
        std::fs::create_dir_all(dir.join("_attachments")).expect("folder");
        std::fs::write(dir.join("_attachments").join("dentro.png"), b"inside").expect("image");
        std::fs::write(out.join("perfil2.txt"), SECRET).expect("file");
        std::fs::write(out.join("perfil3.txt"), SECRET).expect("file");
        if let Err(why) = folder_link(&out, &dir.join("Fora")) {
            panic!("could not make a folder link or a junction: {why}");
        }
        let name = out.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let absolute = out.join("perfil2.txt").to_string_lossy().replace('\\', "/");
        let text = format!("# Fotos\n\n![a](_attachments/dentro.png)\n\n![b](../{name}/perfil.txt)\n\n![c]({absolute})\n\n![d](Fora/perfil3.txt)\n");
        std::fs::write(dir.join("Fotos.md"), &text).expect("note");
        // An absolute destination is a file path on Windows only (elsewhere it reads as vault-relative
        // and is simply not found).
        let outside_found = if cfg!(windows) { 3 } else { 2 };

        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        exec(&mut s, "note.open", json!({"path": "Fotos"})).unwrap();
        // The PDF export reads its pictures through `attachment_bytes`: the outside ones are not read.
        assert!(s.vault.attachment_bytes("_attachments/dentro.png").is_some());
        assert!(s.vault.attachment_bytes(&format!("../{name}/perfil.txt")).is_none());
        assert!(s.vault.attachment_bytes("Fora/perfil3.txt").is_none());
        if cfg!(windows) {
            assert!(s.vault.attachment_bytes(&absolute).is_none());
        }

        let target = std::env::temp_dir().join(format!("localnotebook-export-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&target).expect("scratch");
        let html = exec(&mut s, "file.export_html", json!({"path": target.join("Fotos.html").to_string_lossy()})).unwrap();
        assert_eq!(html["images"], 1, "{html}");
        assert_eq!(html["skipped"], outside_found, "{html}");
        assert_eq!(names(&target.join("_attachments")), ["dentro.png"]);
        let pdf = exec(&mut s, "file.export_pdf", json!({"path": target.join("Fotos.pdf").to_string_lossy()})).unwrap();
        assert_eq!(pdf["skipped"], outside_found, "{pdf}");
        std::fs::remove_dir(dir.join("Fora")).or_else(|_| std::fs::remove_file(dir.join("Fora"))).ok();
        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(out).ok();
        std::fs::remove_dir_all(target).ok();
    }

    #[test]
    fn an_export_is_written_only_under_its_own_extension() {
        let dir = vault("exportkind");
        std::fs::write(dir.join("perfil.txt"), SECRET).expect("file");
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        for (id, file) in [("file.export_html", "perfil.txt"), ("file.export_html", "a.pdf"), ("file.export_pdf", "a.html"), ("file.export_pdf", "a")]
        {
            let e = exec(&mut s, id, json!({"path": dir.join(file).to_string_lossy()})).unwrap_err();
            assert!(e.contains("extension"), "{id} {file}: {e}");
        }
        assert_eq!(std::fs::read_to_string(dir.join("perfil.txt")).unwrap(), SECRET);
        assert!(!dir.join("a.pdf").exists() && !dir.join("a.html").exists() && !dir.join("a").exists());
        exec(&mut s, "file.export_html", json!({"path": dir.join("a.HTM").to_string_lossy()})).unwrap();
        exec(&mut s, "file.export_pdf", json!({"path": dir.join("a.pdf").to_string_lossy()})).unwrap();
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn live_without_roots_exports_only_inside_the_vault() {
        let dir = vault("liveexport");
        let out = outside("liveexport");
        let mut s = Session::live(None, vec![dir.clone()]);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        refused_outside(&exec(&mut s, "file.export_html", json!({"path": out.join("a.html").to_string_lossy()})).unwrap_err());
        refused_outside(&exec(&mut s, "file.export_pdf", json!({"path": out.join("a.pdf").to_string_lossy()})).unwrap_err());
        assert_eq!(names(&out), ["Segredo.md", "perfil.txt"]);
        exec(&mut s, "file.export_html", json!({"path": dir.join("a.html").to_string_lossy()})).unwrap();

        // With roots, the roots decide; headless without roots, the destination is free.
        let roots = Roots::new(&[dir.as_path(), out.as_path()], &[dir.as_path(), out.as_path()]).unwrap().unwrap();
        let mut rooted = Session::live(Some(roots), vec![]);
        exec(&mut rooted, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        exec(&mut rooted, "file.export_html", json!({"path": out.join("a.html").to_string_lossy()})).unwrap();
        let mut headless = Session::new(None);
        exec(&mut headless, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        exec(&mut headless, "file.export_html", json!({"path": out.join("b.html").to_string_lossy()})).unwrap();
        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(out).ok();
    }

    #[test]
    fn live_without_roots_opens_only_a_vault_the_person_opened() {
        let dir = vault("liveopen");
        let other = vault("liveother");
        std::fs::create_dir_all(other.join(".oculta")).expect("folder");
        let mut s = Session::live(None, vec![dir.clone()]);
        for folder in [other.clone(), other.join(".oculta")] {
            let e = exec(&mut s, "file.open", json!({"path": folder.to_string_lossy()})).unwrap_err();
            assert!(e.contains("not a vault opened in the window") && e.contains("--automation-read-root"), "{e}");
        }
        assert!(s.vault.root.is_none(), "no vault was opened");
        // The vault the app remembers, and the one already open, are taken.
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        let mut empty = Session::live(None, vec![]);
        assert!(exec(&mut empty, "file.open", json!({"path": dir.to_string_lossy()})).is_err(), "nothing known, nothing open");

        // With roots, the roots decide; headless, any folder opens as before.
        let roots = Roots::new(&[other.as_path()], &[]).unwrap().unwrap();
        let mut rooted = Session::live(Some(roots), vec![]);
        exec(&mut rooted, "file.open", json!({"path": other.to_string_lossy()})).unwrap();
        let mut headless = Session::new(None);
        exec(&mut headless, "file.open", json!({"path": other.to_string_lossy()})).unwrap();
        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(other).ok();
    }

    #[test]
    fn with_roots_a_text_file_in_a_root_is_not_a_note() {
        let dir = vault("rootstxt");
        std::fs::write(dir.join("lista.txt"), SECRET).expect("file");
        let roots = Roots::new(&[dir.as_path()], &[dir.as_path()]).unwrap().unwrap();
        let mut s = Session::new(Some(roots));
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        let e = exec(&mut s, "note.read", json!({"path": dir.join("lista.txt").to_string_lossy()})).unwrap_err();
        assert!(e.contains("not a note"), "{e}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_vault_that_vanished_is_named_as_the_vault() {
        let dir = vault("vanished");
        let mut s = Session::new(None);
        exec(&mut s, "file.open", json!({"path": dir.to_string_lossy()})).unwrap();
        std::fs::remove_dir_all(&dir).expect("remove");
        let e = exec(&mut s, "note.read", json!({"path": dir.join("Alfa.md").to_string_lossy()})).unwrap_err();
        assert!(e.contains("open vault") && !e.contains("automation read root"), "{e}");
    }

    #[test]
    fn window_only_commands_say_where_they_run() {
        let mut s = Session::new(None);
        for id in ["view.sidebar", "review.vault", "ai.chat", "file.exit"] {
            let e = exec(&mut s, id, json!({})).unwrap_err();
            assert!(e.contains("runs in the window") && e.contains("--control"), "{id}: {e}");
        }
        assert!(exec(&mut s, "note.delete", json!({})).is_err(), "an unknown id is refused");
        assert!(exec(&mut s, "file.save", json!({"force": true})).unwrap_err().contains("unknown parameter `force`"));
    }

    #[test]
    fn every_command_runs_somewhere() {
        let mut s = Session::new(None);
        for spec in catalogue::SPECS {
            let result = exec(&mut s, spec.id, json!({}));
            if spec.app_only {
                assert!(result.as_ref().err().is_some_and(|e| e.contains("runs in the window")), "{}", spec.id);
            } else {
                assert!(!result.as_ref().err().is_some_and(|e| e.contains("no headless implementation")), "{}: {result:?}", spec.id);
            }
        }
    }

    #[test]
    fn the_control_methods_answer_command_list_and_app_info() {
        let mut s = Session::new(None);
        assert_eq!(s.call("command.list", &json!({"filter": "vault."})).unwrap().as_array().map(Vec::len), Some(3));
        let info = s.call("app.info", &json!({})).unwrap();
        assert_eq!(info["id"], "localnotebook");
        assert!(s.call("engine.execute", &json!({})).unwrap_err().contains("unknown method"));
    }
}
