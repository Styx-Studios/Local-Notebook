//! The AI panel: the suite's chat panel and connections form, over this app's BYOK client.
//!
//! The experience - the roll, the composer, the strip, the connections form and what actually goes
//! to the model - is `craft-ai-ui`, shared with the other apps of the suite. What lives here is the
//! app's side of the contract: the system prompt, the note as context, writing an answer into the
//! note, and driving the shared `local-ai` client with what the panel hands over.

use craft_ai_ui as ui;
use localnotebook_ai as ai;

use crate::i18n;
use crate::tl;
use crate::vault_state::VaultState;

/// How much of the note goes as context. A book-length note would be refused by most providers, and
/// the tail is what the user is usually looking at.
const CONTEXT_LIMIT: usize = 12_000;

/// The whole request budget: the turns plus the note.
const BUDGET_CHARS: usize = 24_000;

/// The width of the connection dialog, from the shared component (the flashcards dialog uses it too).
pub const DIALOG_WIDTH: f32 = ui::ConnectionsPanel::WIDTH;

#[cfg(test)]
thread_local! {
    /// How many times this thread read the user's connections store (the tests check it stays 0).
    pub(crate) static STORE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What starts a streaming answer: the shared client in the app, a stand-in in the tests.
type Backend = Box<dyn FnMut(ai::Connection, Vec<ai::Msg>) -> ai::Stream>;

/// The chat beside the note.
pub struct Chat {
    pub open: bool,
    pub settings_open: bool,
    panel: ui::ChatPanel,
    strip: ui::StatusStrip,
    connections: ui::ConnectionsPanel,
    /// The connection in use, loaded from the suite's store.
    connection: Option<ai::Connection>,
    stream: Option<ai::Stream>,
    /// A model list fetched from the provider, waiting for the form.
    models_job: Option<std::sync::mpsc::Receiver<Result<Vec<String>, String>>>,
    backend: Backend,
    /// The other notes the last request carried (name, cut to fit), named above the panel.
    attached: Vec<(String, bool)>,
}

impl Default for Chat {
    fn default() -> Self {
        let mut panel = ui::ChatPanel::default();
        panel.set_policy(ui::WindowPolicy { turns: ui::Turns::LastN(8), total_budget_chars: BUDGET_CHARS });
        Self {
            open: false,
            settings_open: false,
            panel,
            strip: ui::StatusStrip::default(),
            connections: ui::ConnectionsPanel::default(),
            connection: None,
            stream: None,
            models_job: None,
            backend: Box::new(ai::Stream::start),
            attached: Vec::new(),
        }
    }
}

impl Chat {
    /// Loads the saved connection, if there is one. Only the app's start calls it: the app the
    /// tests build never touches the user's store.
    pub fn load(&mut self) {
        #[cfg(test)]
        STORE_READS.with(|reads| reads.set(reads.get() + 1));
        match ai::connections() {
            Ok(all) => self.connection = all.into_iter().next(),
            Err(error) => log::warn!("ai: cannot read the connections: {error}"),
        }
    }

    /// Whether the panel has somewhere to send a question.
    pub fn ready(&self) -> bool {
        self.connection.as_ref().is_some_and(|conn| !conn.model.trim().is_empty())
    }

    pub fn model(&self) -> &str {
        self.connection.as_ref().map(|conn| conn.model.as_str()).unwrap_or_default()
    }

    /// The connection in use, for the other AI actions of the app (the flashcards action sends its
    /// own prompts and must not duplicate the settings).
    pub fn connection(&self) -> Option<&ai::Connection> {
        self.connection.as_ref()
    }

    /// Draws the panel beside the note.
    pub fn ui(&mut self, ui: &mut egui::Ui, state: &mut VaultState) {
        // The app's side of the contract: what the panel is, and what goes as context.
        self.panel.set_system(SYSTEM_PROMPT);
        self.panel.set_context(self.context_of(state));
        let model = self.model().to_string();
        let replaces = state.selection.is_some_and(|selection| !selection.is_empty());
        let labels = chat_labels(&model, self.ready(), replaces);
        let strip_action = self.strip.show(ui, ui::StripLabels { stop: tl!("Stop"), dismiss: tl!("Close") });
        if strip_action == ui::StripAction::Stop {
            self.stop();
        }
        if !self.attached.is_empty() {
            ui.label(egui::RichText::new(self.attached_notice()).small().weak());
        }
        ui.separator();
        match self.panel.show_with(ui, &labels, &chat_texts()) {
            ui::ChatAction::None => {}
            ui::ChatAction::Send | ui::ChatAction::Retry => self.start(state),
            ui::ChatAction::Stop => self.stop(),
            ui::ChatAction::Clear => {
                self.panel.clear();
                self.attached.clear();
            }
            ui::ChatAction::Insert => {
                state.message = Some(match self.insert_answer(state) {
                    Ok(()) => tl!("Answer inserted into the note.").to_string(),
                    Err(error) => error,
                });
            }
            ui::ChatAction::Settings => self.settings_open = true,
            ui::ChatAction::Close => self.close(),
        }
    }

    /// The note as the panel's context: the tail of the buffer, within the budget.
    fn context_of(&self, state: &VaultState) -> Option<ui::ContextSource> {
        state.active.as_ref()?;
        Some(ui::ContextSource::new(ui::ContextKind::Note, tl!("the note"), state.buffer.clone(), CONTEXT_LIMIT, ui::Side::Tail))
    }

    /// The line above the panel naming the notes the last question carried.
    fn attached_notice(&self) -> String {
        let names: Vec<String> =
            self.attached.iter().map(|(name, cut)| if *cut { i18n::tr_fmt("{name} (cut)", &[("name", name)]) } else { name.clone() }).collect();
        i18n::tr_fmt("Notes sent with the last question: {notes}", &[("notes", &names.join(", "))])
    }

    /// The panel's request with what the model may read besides the open note: the system prompt
    /// says what it sees (and to say so instead of inventing the rest), and the notes the user named
    /// in the question or in the turns that go with it travel right before the question.
    fn with_vault(&mut self, mut lines: Vec<ui::Line>, state: &VaultState) -> Vec<ui::Line> {
        let asked: Vec<&str> = lines.iter().rev().filter(|line| line.role == ui::Role::User).map(|line| line.text.as_str()).collect();
        let notes = crate::chat_notes::mentioned(state, &asked);
        let attached = crate::chat_notes::attach(state, &notes);
        let system = crate::chat_notes::system_prompt(SYSTEM_PROMPT, state, &attached);
        match lines.first_mut() {
            Some(first) if first.role == ui::Role::System => first.text = system,
            _ => lines.insert(0, ui::Line { role: ui::Role::System, text: system }),
        }
        if let Some(message) = crate::chat_notes::attachment_message(&attached) {
            let at = lines.iter().rposition(|line| line.role == ui::Role::User).unwrap_or(lines.len());
            lines.insert(at, ui::Line { role: ui::Role::System, text: message });
        }
        self.attached = attached.iter().map(|note| (note.name.clone(), note.cut())).collect();
        lines
    }

    /// Hands the panel's request to the shared client.
    fn start(&mut self, state: &VaultState) {
        let Some(lines) = self.panel.take_request() else { return };
        let lines = self.with_vault(lines, state);
        // No connection, or one without a model: the failure offers the way to the connections form.
        let Some(connection) = self.connection.clone().filter(|_| self.ready()) else {
            self.panel.finish_unconfigured(tl!("No AI connection yet."));
            return;
        };
        let messages: Vec<ai::Msg> = lines
            .into_iter()
            .map(|line| match line.role {
                ui::Role::System => ai::Msg::System(line.text),
                ui::Role::User => ai::Msg::User(line.text),
                ui::Role::Assistant => ai::Msg::Assistant(line.text),
            })
            .collect();
        self.strip.begin();
        self.stream = Some((self.backend)(connection, messages));
    }

    /// Stops a streaming answer; the panel keeps what arrived.
    fn stop(&mut self) {
        if let Some(stream) = &self.stream {
            stream.cancel();
        }
        self.stream = None;
        self.strip.finish();
        self.panel.stopped();
    }

    /// What arrived since the last frame. Called once per frame from the app's own loop.
    pub fn poll(&mut self) {
        if let Some(job) = &self.models_job {
            match job.try_recv() {
                Ok(Ok(models)) => {
                    self.connections.models = models;
                    self.models_job = None;
                }
                Ok(Err(error)) => {
                    self.connections.failed(error);
                    self.models_job = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.models_job = None,
            }
        }
        let Some(stream) = &self.stream else { return };
        let (pieces, done) = stream.poll();
        for piece in pieces {
            self.strip.push(&piece);
            self.panel.push(&piece);
        }
        if let Some(result) = done {
            self.strip.finish();
            self.panel.finish(result);
            self.stream = None;
        }
    }

    /// Closes the panel, stopping whatever was running.
    pub fn close(&mut self) {
        self.stop();
        self.open = false;
    }

    /// Writes the last answer into the open note, in one edit: over the source's selection, at its
    /// caret, or at the end of the note when the source is not on screen. Why it failed, if it did.
    pub fn insert_answer(&mut self, state: &mut VaultState) -> Result<(), String> {
        let answer = self
            .panel
            .last_answer()
            .map(str::trim)
            .filter(|answer| !answer.is_empty())
            .ok_or_else(|| tl!("There is no answer to insert.").to_string())?
            .to_string();
        if state.active.is_none() {
            return Err(tl!("Open a note first").to_string());
        }
        let edit = match state.selection {
            Some(selection) => put_at(&state.buffer, selection.clamped(&state.buffer), &answer),
            None => append(&state.buffer, &answer),
        };
        state.replace_buffer(edit.text);
        state.selection = Some(edit.selection);
        state.pending_selection = Some(edit.selection);
        // The reading view alone has no source: show both, so the inserted text is seen as written.
        if state.view == crate::vault_state::ViewMode::Read {
            state.view = crate::vault_state::ViewMode::Split;
        }
        Ok(())
    }

    /// A connection and a stand-in for the provider, for the app's tests (no keychain, no network).
    #[cfg(test)]
    pub(crate) fn use_test_backend(&mut self, connection: ai::Connection, backend: Backend) {
        self.connection = Some(connection);
        self.backend = backend;
    }

    /// The panel itself, for the app's tests (the crate owns the transcript).
    #[cfg(test)]
    pub(crate) fn panel_mut(&mut self) -> &mut ui::ChatPanel {
        &mut self.panel
    }

    /// The connections form: the suite's dialog, with this app's store and keychain behind it.
    pub fn settings(&mut self, ui: &mut egui::Ui) -> Option<egui::Rect> {
        if !self.settings_open {
            self.connections.open = false;
            return None;
        }
        if !self.connections.open {
            self.connections.set_presets(presets());
            self.connections.open_with(self.connection.as_ref().map(draft_of));
        }
        let labels = form_labels();
        match self.connections.show(ui.ctx(), &labels) {
            ui::ConnectionsIntent::None => {}
            ui::ConnectionsIntent::Cancel => {
                self.connections.open = false;
                self.settings_open = false;
            }
            ui::ConnectionsIntent::Save(draft, key) => self.save(draft, key),
            ui::ConnectionsIntent::LoadModels(draft, key) => self.fetch_models(draft, key),
        }
        self.connections.rect()
    }

    /// Stores the connection (key in the keychain) and keeps it in use.
    fn save(&mut self, draft: ui::ConnectionDraft, key: String) {
        let connection = connection_of(&draft);
        if let Err(error) = connection.set_key(&ai::APP, &key) {
            log::warn!("ai: cannot store the key: {error}");
            self.connections.failed(error);
            return;
        }
        match ai::save(std::slice::from_ref(&connection)) {
            Ok(()) => {
                self.connection = Some(connection);
                self.panel.clear();
                self.attached.clear();
                self.connections.saved();
                self.settings_open = false;
            }
            Err(error) => self.connections.failed(error),
        }
    }

    /// Asks the provider for its model list, on a worker thread.
    fn fetch_models(&mut self, draft: ui::ConnectionDraft, key: String) {
        let connection = connection_of(&draft);
        // The key is not saved yet: the shared client reads it from the keychain, so trial it with
        // the value in the field by storing it first.
        if let Err(error) = connection.set_key(&ai::APP, &key) {
            self.connections.failed(error);
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("ai-models".into())
            .spawn(move || {
                let _ = sender.send(ai::models(&connection));
            })
            .map_err(|error| log::warn!("ai: cannot start the models thread: {error}"))
            .ok();
        self.models_job = Some(receiver);
    }
}

/// The connection a draft describes (one connection per app, so the id is fixed).
fn connection_of(draft: &ui::ConnectionDraft) -> ai::Connection {
    ai::Connection {
        id: "default".to_string(),
        provider: draft.provider.trim().to_string(),
        label: "Local Notebook".to_string(),
        base_url: draft.base_url.trim().to_string(),
        model: draft.model.trim().to_string(),
    }
}

/// The draft the form shows for the connection in use.
fn draft_of(connection: &ai::Connection) -> ui::ConnectionDraft {
    ui::ConnectionDraft { provider: connection.provider.clone(), base_url: connection.base_url.clone(), model: connection.model.clone() }
}

/// The provider presets the form offers, from the shared client's table.
fn presets() -> Vec<ui::Preset> {
    ai::PROVIDERS
        .iter()
        .map(|provider| ui::Preset { id: provider.id.to_string(), label: provider.label.to_string(), base_url: provider.base_url.to_string() })
        .collect()
}

/// The answer put over `selection` (a caret when it is empty). An answer of more than one line is
/// Markdown blocks, so it gets lines of its own: a line break before it when the caret is inside a
/// line, and after it when text follows on the same line. The caret ends after the answer.
fn put_at(buffer: &str, selection: localnotebook_editor::Selection, answer: &str) -> localnotebook_editor::Edit {
    let (before, after) = (&buffer[..selection.start], &buffer[selection.end..]);
    let blocks = answer.contains('\n');
    let lead = if blocks && !before.is_empty() && !before.ends_with('\n') { "\n" } else { "" };
    let tail = if blocks && !after.is_empty() && !after.starts_with('\n') { "\n" } else { "" };
    let mut text = String::with_capacity(buffer.len() + answer.len() + 2);
    text.push_str(before);
    text.push_str(lead);
    text.push_str(answer);
    let caret = text.len();
    text.push_str(tail);
    text.push_str(after);
    localnotebook_editor::Edit { text, selection: localnotebook_editor::Selection::caret(caret) }
}

/// The answer as a new paragraph at the end of the note.
fn append(buffer: &str, answer: &str) -> localnotebook_editor::Edit {
    let mut text = buffer.to_string();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(answer);
    let caret = text.len();
    text.push('\n');
    localnotebook_editor::Edit { text, selection: localnotebook_editor::Selection::caret(caret) }
}

/// The system prompt: the same for every turn of the conversation (model-facing text, not UI).
const SYSTEM_PROMPT: &str = "You are a writing assistant inside a Markdown notes app: the note is a \
     Markdown file in an editor, not a chat window. Answer in the language of the user's message. \
     The user can put your last answer into the note with one click, at the cursor or over the \
     selection, exactly as you wrote it. So when the user asks for text for the note, answer with \
     just that text, in Markdown (# headings, **bold**, *italic*, - lists, - [ ] tasks, | tables |, \
     [[wikilinks]]), without a code block around it and without remarks before or after it: no \
     preamble, and never tell the user to copy or paste it. You cannot edit the note yourself; never \
     claim to have changed it.";

/// The panel's words, in the app's language.
///
/// The insert button says what it will do: replace the selection, or insert at the cursor (the end
/// of the note when the source is not on screen).
fn chat_labels<'a>(model: &'a str, ready: bool, replaces: bool) -> ui::ChatLabels<'a> {
    ui::ChatLabels {
        title: tl!("AI"),
        not_configured: tl!("not configured"),
        configure: tl!("Set up the connection"),
        settings: tl!("Settings"),
        clear: tl!("Clear"),
        close: tl!("Close"),
        send: tl!("Send"),
        stop: tl!("Stop"),
        insert: if replaces { tl!("Replace selection") } else { tl!("Insert at cursor") },
        retry: tl!("Retry"),
        dismiss: tl!("Close"),
        empty: tl!("Ask about this note. Write another note's title, or [[its title]], to send it too."),
        input_hint: if ready { tl!("Ask about this note...") } else { tl!("configure the connection first") },
        chip: &chip,
        model,
        suggestions: &[],
        to_end: tl!("to the end"),
    }
}

/// The panel's sentences for a failed request, in the app's language.
fn chat_texts() -> ui::ChatTexts<'static> {
    ui::ChatTexts {
        key_refused: tl!("The provider refused the API key."),
        not_found: tl!("The provider did not find the model or the address."),
        rate_limited: tl!("The provider's limit was reached. Wait a moment and retry."),
        unavailable: tl!("The provider is unavailable right now. Retry in a moment."),
        timeout: tl!("The provider took too long to answer."),
        network: tl!("Could not reach the provider. Check the address and the network."),
        provider_failed: tl!("The provider answered with an error."),
        details: tl!("Details"),
    }
}

/// The context chip: what the last request really sent.
fn chip(info: &ui::ContextInfo) -> String {
    let mut text = i18n::tr_fmt("{label}: {count} characters", &[("label", &info.label), ("count", &info.sent.to_string())]);
    if info.truncated() {
        text.push_str(&i18n::tr_fmt(" (cut from {count})", &[("count", &info.total.to_string())]));
    }
    if info.turns > 0 {
        text.push_str(&i18n::tr_fmt(" · {count} turns", &[("count", &info.turns.to_string())]));
    }
    text
}

/// The connections form's words.
fn form_labels<'a>() -> ui::ConnectionsLabels<'a> {
    ui::ConnectionsLabels {
        title: tl!("AI connection"),
        provider: tl!("Provider"),
        base_url: tl!("Base URL"),
        model: tl!("Model"),
        api_key: tl!("API key"),
        list_models: tl!("List models"),
        save: tl!("Save"),
        cancel: tl!("Cancel"),
        hint_url: tl!("Ollama and llama-server are a base URL and a model."),
        hint_key: tl!("Stored in the system keychain, never in a file."),
        close: tl!("Close"),
        needs_key: tl!("Paste the API key first: this provider asks for one."),
        needs_url: tl!("Choose a provider or type its address first."),
        needs_model: tl!("Choose a model first (List models shows them)."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A vault of one note on disk, removed when the test ends.
    fn scratch(tag: &str, notes: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("localnotebook-ai-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch dir");
        for (name, text) in notes {
            std::fs::write(root.join(name), text).expect("write note");
        }
        root
    }

    #[test]
    fn without_a_caret_the_answer_is_written_at_the_end_of_the_note() {
        let root = scratch("insert", &[("Nota.md", "# Nota\n\ncorpo\n")]);
        let mut state = VaultState::default();
        state.open(root.clone()).expect("open the vault");
        state.open_note(&root.join("Nota.md"));
        state.view = crate::vault_state::ViewMode::Read;
        let mut chat = Chat::default();
        chat.panel.push_answer("resposta da IA");
        assert_eq!(chat.insert_answer(&mut state), Ok(()));
        assert_eq!(state.buffer, "# Nota\n\ncorpo\n\nresposta da IA\n");
        assert_eq!(state.view, crate::vault_state::ViewMode::Split, "the reading view alone shows the source too");
        assert!(state.dirty, "the note is edited, and saved like any edit");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_answer_replaces_the_selection_and_the_caret_ends_after_it() {
        let root = scratch("replace", &[("Nota.md", "Hello OLD world\n")]);
        let mut state = VaultState::default();
        state.open(root.clone()).expect("open the vault");
        state.open_note(&root.join("Nota.md"));
        state.selection = Some(localnotebook_editor::Selection::new(6, 9));
        let mut chat = Chat::default();
        chat.panel.push_answer("  **new**  ");
        assert_eq!(chat.insert_answer(&mut state), Ok(()));
        assert_eq!(state.buffer, "Hello **new** world\n");
        assert_eq!(state.pending_selection, Some(localnotebook_editor::Selection::caret(13)));
        assert_eq!(state.view, crate::vault_state::ViewMode::Edit, "the source stays as it was");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn blocks_at_a_caret_inside_a_line_get_lines_of_their_own() {
        let edit = put_at("ab", localnotebook_editor::Selection::caret(1), "# T\n\n- x");
        assert_eq!(edit.text, "a\n# T\n\n- x\nb");
        assert_eq!(edit.selection, localnotebook_editor::Selection::caret(10));
        // At a line start, nothing is added; a single line goes in as typed.
        assert_eq!(put_at("a\nb", localnotebook_editor::Selection::caret(2), "# T\n- x").text, "a\n# T\n- x\nb");
        assert_eq!(put_at("ab", localnotebook_editor::Selection::caret(1), "**x**").text, "a**x**b");
        // A selection at a char boundary past the ASCII range is sliced safely.
        assert_eq!(put_at("çã", localnotebook_editor::Selection::new(0, 2), "c").text, "cã");
    }

    #[test]
    fn an_answer_without_an_open_note_is_not_written() {
        let root = scratch("none", &[("Nota.md", "# Nota\n")]);
        let mut state = VaultState::default();
        state.open(root.clone()).expect("open the vault");
        let mut chat = Chat::default();
        assert!(chat.insert_answer(&mut state).is_err(), "no answer yet");
        chat.panel.push_answer("resposta");
        assert!(chat.insert_answer(&mut state).is_err(), "no note open, nowhere to write");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The prompt says where the answer goes, and asks for just the text, without preamble.
    #[test]
    fn the_system_prompt_says_the_answer_goes_into_a_markdown_note() {
        assert!(SYSTEM_PROMPT.contains("Markdown notes app"));
        assert!(SYSTEM_PROMPT.contains("at the cursor or over the selection"));
        assert!(SYSTEM_PROMPT.contains("no preamble"));
    }

    #[test]
    fn a_chat_with_no_connection_is_not_ready_and_says_so() {
        let chat = Chat::default();
        assert!(!chat.ready());
        assert!(chat.model().is_empty());
        assert!(chat.connection().is_none());
    }

    #[test]
    fn the_context_is_the_open_note_and_nothing_else() {
        let root = scratch("context", &[("Nota.md", "# Nota\n\ncorpo\n")]);
        let mut state = VaultState::default();
        state.open(root.clone()).expect("open the vault");
        let chat = Chat::default();
        assert!(chat.context_of(&state).is_none(), "no note, no context");
        state.open_note(&root.join("Nota.md"));
        let context = chat.context_of(&state).expect("the open note");
        assert_eq!(context.kind, ui::ContextKind::Note);
        assert_eq!(context.text, state.buffer);
        assert_eq!(context.side, ui::Side::Tail, "the reader is usually at the end");
        let _ = std::fs::remove_dir_all(&root);
    }
}
