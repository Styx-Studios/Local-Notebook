//! What the chat may read besides the open note: the vault's titles, and the text of the notes the
//! user names in the message.
//!
//! A small model asked about a note it cannot see makes one up. So the request says plainly what the
//! model has (the open note, the notes attached here, and the other notes by title only) and asks it
//! to say "I cannot see that note" instead of guessing. The reader brings another note in by naming
//! it: a `[[wikilink]]` (resolved the way the editor resolves it) or the note's title written as a
//! whole word. Nothing is indexed for this and nothing is written: the text comes from what the vault
//! already holds in memory, cut to a fixed budget, and never the whole vault.

use std::path::Path;

use localnotebook_md::links;
use localnotebook_vault::NoteFile;

use crate::vault_state::VaultState;

/// The most notes attached to one request.
pub const MAX_NOTES: usize = 3;

/// The most characters of one attached note (its head: where a note says what it is about).
pub const NOTE_LIMIT: usize = 4_000;

/// The most characters of all the attached notes together.
pub const ATTACH_BUDGET: usize = 8_000;

/// The most characters of the title list.
pub const TITLES_LIMIT: usize = 3_000;

/// Titles shorter than this only come in through a `[[wikilink]]`: "IA" or "UTI" written in a
/// sentence is a word far more often than it is a note.
const MIN_PLAIN_NAME: usize = 4;

/// One note sent with the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attached {
    pub name: String,
    /// The text that went (the head of the note, within the budget).
    pub text: String,
    /// The characters the note has.
    pub total: usize,
}

impl Attached {
    /// Whether the note was cut to fit.
    pub fn cut(&self) -> bool {
        self.text.chars().count() < self.total
    }
}

/// The notes `messages` name, newest message first, other than the open note and at most
/// [`MAX_NOTES`]. In each message the `[[wikilinks]]` come first, then the titles written as whole
/// words (case ignored; the longest title wins where two overlap, so "Plan 2" is not also "Plan").
pub fn mentioned<'a>(state: &'a VaultState, messages: &[&str]) -> Vec<&'a NoteFile> {
    let mut out: Vec<&NoteFile> = Vec::new();
    let push = |file: &'a NoteFile, out: &mut Vec<&'a NoteFile>| {
        if state.active.as_deref() != Some(file.path.as_path()) && !out.iter().any(|seen| seen.path == file.path) {
            out.push(file);
        }
    };
    for message in messages {
        for target in links::extract(message) {
            let note = links::parse_target(&target).note.to_string();
            if let Some(file) = state.resolve(&note) {
                push(file, &mut out);
            }
        }
        for file in named(&state.files, message) {
            push(file, &mut out);
        }
    }
    out.truncate(MAX_NOTES);
    out
}

/// The notes whose title `text` writes as a whole word, in the order they appear.
fn named<'a>(files: &'a [NoteFile], text: &str) -> Vec<&'a NoteFile> {
    let haystack = text.to_lowercase();
    // (start, end, file): every whole-word occurrence of every long enough title.
    let mut hits: Vec<(usize, usize, &NoteFile)> = Vec::new();
    for file in files {
        if file.name.chars().count() < MIN_PLAIN_NAME {
            continue;
        }
        let needle = file.name.to_lowercase();
        let mut from = 0;
        while let Some(at) = haystack[from..].find(&needle) {
            let start = from + at;
            let end = start + needle.len();
            if whole_word(&haystack, start, end) {
                hits.push((start, end, file));
            }
            from = start + needle.chars().next().map_or(1, char::len_utf8);
        }
    }
    // Leftmost first, the longest title first at the same place; an occurrence inside one already
    // taken is not a second note.
    hits.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    let mut taken_to = 0;
    let mut out: Vec<&NoteFile> = Vec::new();
    for (start, end, file) in hits {
        if start < taken_to {
            continue;
        }
        taken_to = end;
        if !out.iter().any(|seen| seen.path == file.path) {
            out.push(file);
        }
    }
    out
}

/// Whether `text[start..end]` is not glued to a letter or digit on either side.
fn whole_word(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
}

/// The text of `notes`, each cut to its head, within [`NOTE_LIMIT`] each and [`ATTACH_BUDGET`] in all.
/// A note the vault holds no text for is left out.
pub fn attach(state: &VaultState, notes: &[&NoteFile]) -> Vec<Attached> {
    let mut left = ATTACH_BUDGET;
    let mut out = Vec::new();
    for file in notes {
        if left == 0 {
            break;
        }
        let Some(text) = state.text_of(&file.path) else { continue };
        let room = left.min(NOTE_LIMIT);
        let sent: String = text.chars().take(room).collect();
        left -= sent.chars().count();
        out.push(Attached { name: file.name.clone(), total: text.chars().count(), text: sent });
    }
    out
}

/// The vault's notes by title (path inside the vault, without `.md`), within [`TITLES_LIMIT`].
fn titles(files: &[NoteFile]) -> String {
    let mut out = String::new();
    for (shown, file) in files.iter().enumerate() {
        let title = file.relative_path.strip_suffix(".md").unwrap_or(&file.relative_path);
        if out.len() + title.len() + 3 > TITLES_LIMIT {
            out.push_str(&format!("(and {} more)\n", files.len() - shown));
            break;
        }
        out.push_str("- ");
        out.push_str(title);
        out.push('\n');
    }
    out
}

/// The system prompt with what the model can and cannot see in this request.
pub fn system_prompt(base: &str, state: &VaultState, attached: &[Attached]) -> String {
    let open = state.active.as_deref().and_then(Path::file_stem).map(|stem| stem.to_string_lossy().to_string());
    let mut out = String::from(base);
    out.push_str("\n\nWhat you can see: ");
    match open {
        Some(name) => out.push_str(&format!("the text of the open note \"{name}\" (it may be cut)")),
        None => out.push_str("no note is open"),
    }
    if attached.is_empty() {
        out.push('.');
    } else {
        let names: Vec<String> = attached.iter().map(|note| format!("\"{}\"", note.name)).collect();
        out.push_str(&format!(", and the text of the notes the user mentioned: {}.", names.join(", ")));
    }
    out.push_str(
        " The other notes of the vault are listed below by title only: you cannot see their text. If the \
         user asks about a note whose text is not in this conversation, say that you cannot see that \
         note and that they can write its title or [[its title]] in the message so the app sends it. \
         Never guess or invent what a note says.",
    );
    if !state.files.is_empty() {
        out.push_str("\n\nNotes in the vault:\n");
        out.push_str(&titles(&state.files));
    }
    out
}

/// The attached notes as one message for the model, or nothing when there are none.
pub fn attachment_message(attached: &[Attached]) -> Option<String> {
    if attached.is_empty() {
        return None;
    }
    let mut out = String::from("Notes the user mentioned (read-only: you cannot change them):");
    for note in attached {
        out.push_str(&format!("\n\n### {}\n\n{}", note.name, note.text));
        if note.cut() {
            out.push_str("\n[the rest of this note was not sent]");
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A vault on disk, removed when the test ends.
    struct Vault(PathBuf, VaultState);

    impl Vault {
        fn new(tag: &str, notes: &[(&str, &str)], open: &str) -> Self {
            let root = std::env::temp_dir().join(format!("localnotebook-chat-notes-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for (relative, text) in notes {
                let path = root.join(relative);
                std::fs::create_dir_all(path.parent().expect("a parent")).expect("dir");
                std::fs::write(path, text).expect("write note");
            }
            let mut state = VaultState::default();
            state.open(root.clone()).expect("open the vault");
            state.open_note(&root.join(open));
            Self(root, state)
        }

        fn names(&self, messages: &[&str]) -> Vec<String> {
            mentioned(&self.1, messages).into_iter().map(|file| file.name.clone()).collect()
        }
    }

    impl Drop for Vault {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_title_counts_only_as_a_whole_word_and_the_longest_wins() {
        let vault =
            Vault::new("words", &[("Aberta.md", "a"), ("Plano.md", "p"), ("Plano 2.md", "p2"), ("Bolo.md", "b"), ("UTI.md", "u")], "Aberta.md");
        assert_eq!(vault.names(&["Veja o plano 2, por favor"]), ["Plano 2"], "the longer title, not also its prefix");
        assert_eq!(vault.names(&["O PLANO e o bolo."]), ["Plano", "Bolo"], "case ignored, in order");
        assert!(vault.names(&["planos e bolos"]).is_empty(), "a title glued to letters is not the note");
        assert!(vault.names(&["paciente na UTI"]).is_empty(), "a short title only through a wikilink");
        assert_eq!(vault.names(&["paciente na [[UTI]]"]), ["UTI"]);
        assert!(vault.names(&["o que diz a Aberta?"]).is_empty(), "the open note is already the context");
    }

    #[test]
    fn wikilinks_resolve_like_the_editor_and_the_newest_message_comes_first() {
        let vault =
            Vault::new("links", &[("Aberta.md", "a"), ("Pasta/Fundo.md", "f"), ("Outra.md", "o"), ("Mais.md", "m"), ("Extra.md", "e")], "Aberta.md");
        assert_eq!(vault.names(&["[[Pasta/Fundo#Seção|apelido]]"]), ["Fundo"]);
        assert_eq!(vault.names(&["[[Inexistente]]"]), Vec::<String>::new(), "a link to nothing attaches nothing");
        assert_eq!(vault.names(&["e a Outra?", "fale da [[Fundo]]"]), ["Outra", "Fundo"]);
        assert_eq!(vault.names(&["[[Fundo]] [[Outra]] [[Mais]] [[Extra]]"]).len(), MAX_NOTES, "never more than the cap");
    }

    #[test]
    fn the_attached_text_is_cut_to_the_budget_and_says_so() {
        let long = "x".repeat(NOTE_LIMIT + 500);
        let vault = Vault::new("budget", &[("Aberta.md", "a"), ("Longa.md", &long), ("Um.md", &long), ("Dois.md", &long)], "Aberta.md");
        let notes = mentioned(&vault.1, &["[[Longa]] [[Um]] [[Dois]]"]);
        let attached = attach(&vault.1, &notes);
        assert_eq!(attached.len(), 2, "the budget is spent on the first two notes");
        assert!(attached.iter().all(Attached::cut));
        assert_eq!(attached.iter().map(|note| note.text.chars().count()).sum::<usize>(), ATTACH_BUDGET);
        let message = attachment_message(&attached).expect("a message");
        assert!(message.contains("### Longa") && message.contains("was not sent"), "{message}");
        assert!(attachment_message(&[]).is_none());
    }

    #[test]
    fn the_prompt_names_what_is_seen_and_keeps_the_title_list_short() {
        let mut notes: Vec<(String, String)> = vec![("Aberta.md".into(), "a".into())];
        for index in 0..400 {
            notes.push((format!("Uma nota de título comprido número {index:03}.md"), "n".into()));
        }
        let borrowed: Vec<(&str, &str)> = notes.iter().map(|(name, text)| (name.as_str(), text.as_str())).collect();
        let vault = Vault::new("titles", &borrowed, "Aberta.md");
        let prompt = system_prompt("BASE", &vault.1, &[]);
        assert!(prompt.starts_with("BASE"));
        assert!(prompt.contains("the open note \"Aberta\""), "{prompt}");
        assert!(prompt.contains("cannot see"));
        assert!(prompt.contains("more)"), "a long vault is cut and says how much is left out");
        assert!(prompt.len() < "BASE".len() + TITLES_LIMIT + 1_000, "the list stays within its budget");

        let attached = [Attached { name: "Outra".into(), text: "t".into(), total: 1 }];
        assert!(system_prompt("B", &vault.1, &attached).contains("the notes the user mentioned: \"Outra\""));
    }
}
