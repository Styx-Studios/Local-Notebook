//! The window: title bar (when the app draws it), menus, the vault page, the About window that
//! fronts the update check, and the small dialogs the vault needs (new note, rename).
//!
//! The page is the sidebar plus the note pane; the vault's own state lives in
//! [`crate::vault_state::VaultState`], and the views hand back what the user asked for.

use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;

use craft_icons::{Icon, ThemeMode};
use craft_update::updater::{Action, Status, Updater};

use crate::ai_ui::Chat;
use crate::calendar;
use crate::connections::{self, Map};
use crate::editor::{self, EditorAction};
use crate::i18n;
use crate::images::Images;
use crate::panels::{self, PanelAction};
use crate::pickers::{Pick, Pickers};
use crate::prefs::{Prefs, Store};
use crate::review_ui::{Deck, Review};
use crate::sidebar::{self, SidebarAction};
use crate::suite_entry::APP;
use crate::templates;
use crate::tl;
use crate::vault_state::{VaultState, ViewMode};

mod closing;
mod commands;

use closing::{After, Held, Pending, Work};

/// A small dialog the page opens on top of itself.
enum Dialog {
    /// `focused`: the name field already took the keyboard when the dialog opened (asking on every frame would
    /// take it back from Tab).
    NewNote {
        name: String,
        template: String,
        focused: bool,
    },
    Rename {
        name: String,
        focused: bool,
    },
}

/// The windows the narrow-window test opens, one by one (test-only: the app never asks for them by name).
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowForTest {
    NewNote,
    Rename,
    Diagnostics,
    Connections,
    Calendar,
    Help,
    About,
    Settings,
    AiConnection,
    Flashcards,
    Palette,
    Update,
    CloseHeld,
    /// The held vault switch ("Discard the changes and open the vault").
    VaultHeld,
    /// The held vault switch over reviews that could not be written.
    ReviewsHeld,
    /// The notice after a close whose text went to a conflict copy ("Close", "Stay open").
    CloseMoved,
    /// The notice after a vault switch whose text went to a conflict copy ("OK").
    VaultMoved,
}

/// The dev-only window capture (`LOCALNOTEBOOK_QA_SHOT="<png>" LOCALNOTEBOOK_QA_VAULT="<folder>"
/// LOCALNOTEBOOK_QA_NOTE="<name>" LOCALNOTEBOOK_QA_FRAMES=40`): wait for the layout to settle, write
/// one PNG of the real window and close. It is what the visual QA of a whole window looks at, and it
/// does nothing unless the variable is set.
struct QaShot {
    path: PathBuf,
    frames: u32,
    taken: bool,
}

pub struct LocalApp {
    updater: Updater,
    pickers: Pickers,
    /// Who draws the window frame (probed before the window was created).
    frame: craft_window::Frame,
    about_open: bool,
    /// The Settings window (language and theme), opened by the gear and File > Settings….
    settings_open: bool,
    /// The command palette (Ctrl+K, or the search icon of the top bar).
    palette: craft_palette::Palette,
    /// The settings file, and what it had of them the last time this window read or wrote it.
    store: Store,
    /// The settings could not be saved: said once, until a save works again.
    save_failed: bool,
    /// Whether the shortcuts window is on screen.
    help_open: bool,
    /// The `language` setting: [`i18n::AUTO`] or a code from [`i18n::LANGUAGES`].
    language: String,
    pub(crate) prefs: Prefs,
    pub(crate) vault: VaultState,
    /// The pictures the reading view has decoded (`![[foto.png]]`).
    images: Images,
    /// The review session and its statistics panel.
    review: Review,
    /// The AI flashcards action (a new note beside the one it started on).
    flashcards: crate::flashcards::Flashcards,
    /// Whether the vault diagnostics window is on screen.
    diagnostics_open: bool,
    /// Whether the connection map is on screen, and where it started.
    connections_open: bool,
    connections: Map,
    /// Whether the calendar popover is on screen, and the month it shows.
    calendar_open: bool,
    calendar_month: String,
    /// The vault folder as the OS sees it changing.
    watcher: Option<crate::watcher::Watcher>,
    /// When the folder was last seen changing (the debounce clock).
    fs_change: Option<std::time::Instant>,
    /// The paths this app wrote or moved lately, each with when: its own writes are not news.
    saved_at: Vec<(std::path::PathBuf, std::time::Instant)>,
    sidebar_open: bool,
    dialog: Option<Dialog>,
    /// The last vault is opened on the first frame, not in the constructor: building the window
    /// must not wait for a scan of a large folder.
    restore_pending: bool,
    /// The window capture of a QA run, if one was asked for.
    qa_shot: Option<QaShot>,
    /// The chat panel and its connection.
    chat: Chat,
    /// The control channel of `--control PORT` (agents and scripts), when the app was started with it.
    pub(crate) control: Option<crate::automation::control::Control>,
    /// The automation roots given with `--control` (none: the note commands reach only the open vault).
    pub(crate) roots: Option<craft_mcp::automation::Roots>,
    /// A close (or a vault switch) that stopped to say something: the note could not be written, or
    /// its text went somewhere else. See [`closing`].
    pub(crate) held: Option<Held>,
    /// A close request was looked at in this frame's logic: the look after the page (which may have
    /// edited the note) is the second one, and does not decide twice.
    close_seen: bool,
    /// This frame held the close.
    close_held_now: bool,
    /// This frame let the close through without writing ("Close without saving").
    close_unsaved_now: bool,
    /// The held dialog already gave the keyboard to its safe button.
    held_focused: bool,
    /// Where the keyboard was before the held dialog took it: it goes back there when the dialog is
    /// dismissed and the window stays.
    held_return: Option<egui::Id>,
    /// The keyboard to give back on this frame, the held dialog being gone.
    refocus: Option<egui::Id>,
    /// The `Esc` of this frame, taken in the logic for the held dialog (it is modal: the key is its own).
    held_escape: bool,
    /// The person chose "Close without saving": the next close goes through without writing.
    close_without_saving: bool,
    /// What the end of the Windows session did so far.
    session_end: closing::SessionEnd,
    /// The window's context: the end of the session arrives outside of a frame.
    egui: egui::Context,
    /// What had the keyboard when each of [`LocalApp::layers`] came up, for the ones that are up.
    under: [Option<Option<egui::Id>>; LAYERS],
    /// What of the page has the keyboard, or had it until the click that is being made.
    page_focus: Option<egui::Id>,
    /// A `Tab` pressed in what is in front, for the frame of the key and the next one (egui moves the keyboard in either).
    tab: Option<Tab>,
    /// Where the review's panel was drawn in this frame.
    review_rect: Option<egui::Rect>,
    /// What had the keyboard when the last frame ended: an `Esc` takes it from a field before anyone is asked.
    last_focus: Option<egui::Id>,
}

/// How many [`LocalApp::layers`] there are; the last one is what comes over the others.
const LAYERS: usize = 8;
/// The calendar's place in them.
const CALENDAR: usize = 3;
/// The Help, the About and the Settings.
const ABOUT_THE_APP: std::ops::Range<usize> = 4..7;

impl LocalApp {
    /// Give the window the control channel and the roots it enforces (`--control PORT`).
    pub(crate) fn attach_control(&mut self, control: Option<crate::automation::control::Control>, roots: Option<craft_mcp::automation::Roots>) {
        self.control = control;
        self.roots = roots;
    }

    /// `store` is the settings file `main` read; the interface is in its language already.
    pub fn new(cc: &eframe::CreationContext<'_>, frame: craft_window::Frame, store: Store) -> Self {
        crate::fonts::install(&cc.egui_ctx);
        install_styles(&cc.egui_ctx);
        // Linux: the desktop's light/dark choice, which winit does not report.
        craft_desktop_theme::follow(&cc.egui_ctx);
        let mut app = Self::build(&cc.egui_ctx, frame, store);
        app.chat.load();
        app.set_up_the_capture(&cc.egui_ctx);
        app
    }

    /// The app the headless tests drive: no window, and nothing written to the user's settings file.
    #[cfg(test)]
    pub(crate) fn for_test(ctx: &egui::Context, prefs: Prefs) -> Self {
        Self::build(ctx, craft_window::Frame::Desktop, Store::with(crate::prefs::Place::Off, prefs))
    }

    /// Opens a vault the way the app does at start (the QA shots need a window with notes in it).
    #[cfg(test)]
    pub(crate) fn open_vault_for_test(&mut self, path: PathBuf) {
        self.open_vault(path);
    }

    /// What the palette lists (the tests compare it with the menus).
    #[cfg(test)]
    pub(crate) fn palette_commands(&self, ctx: &egui::Context) -> Vec<craft_palette::Command> {
        self.commands(ctx)
    }

    /// What the shell tests look at.
    #[cfg(test)]
    pub(crate) fn shell_state(&self) -> (ThemeMode, bool, bool) {
        (self.prefs.theme, self.settings_open, self.palette.is_open())
    }

    /// The startup update check as the Settings test reads it.
    #[cfg(test)]
    pub(crate) fn check_updates_at_startup(&self) -> bool {
        self.prefs.check_updates_at_startup
    }

    /// Everything a key could change behind what is in front, as text.
    #[cfg(test)]
    pub(crate) fn behind_for_test(&self) -> String {
        let vault = &self.vault;
        format!(
            "{:?}",
            (
                (&vault.buffer, &vault.active, vault.dirty, vault.zoom, vault.view),
                (vault.search.open, vault.outline_open, vault.find.open, vault.completion.is_some()),
                (self.flashcards.open, self.palette.is_open(), self.window_in_front(), self.held.is_some()),
                (self.review.progress_for_test(), &vault.srs),
            )
        )
    }

    #[cfg(test)]
    pub(crate) fn window_in_front_for_test(&self) -> bool {
        self.window_in_front()
    }

    /// Whether a window, the palette or the review is open.
    #[cfg(test)]
    pub(crate) fn something_is_up_for_test(&self) -> bool {
        self.window_in_front() || self.palette.is_open() || self.review.open
    }

    #[cfg(test)]
    pub(crate) fn review_for_test(&self) -> &Review {
        &self.review
    }

    #[cfg(test)]
    pub(crate) fn pickers_for_test(&self) -> &Pickers {
        &self.pickers
    }

    #[cfg(test)]
    pub(crate) fn chat_for_test(&mut self) -> &mut Chat {
        &mut self.chat
    }

    /// Settings that are written, to a file of the test's.
    #[cfg(test)]
    pub(crate) fn use_settings_file_for_test(&mut self, file: PathBuf) {
        self.store = Store::with(crate::prefs::Place::File(file), self.prefs.clone());
    }

    /// The windows of the narrow-window test, one by one, over a vault with notes.
    #[cfg(test)]
    pub(crate) fn open_window_for_test(&mut self, window: WindowForTest) {
        match window {
            WindowForTest::NewNote => self.begin_new_note(),
            WindowForTest::Rename => self.begin_rename(),
            WindowForTest::Diagnostics => self.diagnostics_open = true,
            WindowForTest::Connections => self.set_connections(true),
            WindowForTest::Calendar => self.calendar_open = true,
            WindowForTest::Help => self.help_open = true,
            WindowForTest::About => self.about_open = true,
            WindowForTest::Settings => self.settings_open = true,
            WindowForTest::AiConnection => self.chat.settings_open = true,
            WindowForTest::Flashcards => self.start_flashcards(),
            WindowForTest::Palette => self.palette.open(),
            WindowForTest::Update => self.offer_update_for_test(),
            WindowForTest::CloseHeld => {
                self.set_held(Held::Unsaved { work: Work::Note, reason: "could not save the note: the reason".to_string(), then: Pending::Close });
            }
            WindowForTest::ReviewsHeld => self.set_held(Held::Unsaved {
                work: Work::Reviews,
                reason: "could not write the review schedule: the reason".to_string(),
                then: Pending::OpenVault(PathBuf::from("elsewhere")),
            }),
            WindowForTest::VaultHeld => self.set_held(Held::Unsaved {
                work: Work::Note,
                reason: "could not save the note that was open: the reason".to_string(),
                then: Pending::OpenVault(PathBuf::from("elsewhere")),
            }),
            WindowForTest::CloseMoved | WindowForTest::VaultMoved => {
                let notice = closing::Notice {
                    title: tl!("Your text was saved in a conflict copy").to_string(),
                    text: tl!("The note changed on disk while it was open. Your text was saved as {name}, beside it.")
                        .replace("{name}", "Nota (conflict 2026-12-19 10-00).md"),
                };
                let after = if window == WindowForTest::CloseMoved { After::Close } else { After::Nothing };
                self.set_held(Held::Moved { notice, after });
            }
        }
    }

    /// The update card as the UI test sees it: a release far ahead.
    #[cfg(test)]
    fn offer_update_for_test(&mut self) {
        self.updater.offer_without_a_pause(craft_update::Release {
            tag: "v99.0.0".to_string(),
            name: "Local Notebook v99.0.0".to_string(),
            html_url: "https://example.invalid/local-obsidian-v99".to_string(),
            ..Default::default()
        });
    }

    /// The app over `prefs`, on a context whose fonts and styles are installed (the tests build it without a window).
    fn build(ctx: &egui::Context, frame: craft_window::Frame, store: Store) -> Self {
        let prefs = store.saved().clone();
        // The SVG loader for the suite's icons (theme, settings, search).
        egui_extras::install_image_loaders(ctx);
        // The theme the settings ask for: the system's (the default) or the one the user pinned.
        apply_theme(ctx, prefs.theme);

        let mut vault = VaultState::default();
        vault.sort = prefs.sort;
        vault.view = prefs.view;
        vault.outline_open = prefs.outline_open;
        vault.tags_open = prefs.tags_open;
        vault.split = prefs.split;
        vault.zoom = prefs.zoom;

        Self {
            updater: crate::system::updater(),
            pickers: Pickers::default(),
            frame,
            about_open: false,
            settings_open: false,
            palette: craft_palette::Palette::default(),
            store,
            save_failed: false,
            help_open: false,
            language: prefs.language.clone(),
            restore_pending: prefs.last_vault.is_some(),
            sidebar_open: prefs.sidebar_open,
            prefs,
            vault,
            images: Images::default(),
            review: Review::default(),
            connections_open: false,
            diagnostics_open: false,
            flashcards: crate::flashcards::Flashcards::default(),
            connections: Map::default(),
            calendar_open: false,
            calendar_month: crate::calendar::today_iso(),
            watcher: None,
            fs_change: None,
            saved_at: Vec::new(),
            dialog: None,
            // The user's connection is read by `new`, not here: the app the tests build stays off it.
            chat: Chat::default(),
            qa_shot: None,
            control: None,
            roots: None,
            held: None,
            close_seen: false,
            close_held_now: false,
            close_unsaved_now: false,
            held_focused: false,
            held_return: None,
            refocus: None,
            held_escape: false,
            close_without_saving: false,
            session_end: closing::SessionEnd::default(),
            egui: ctx.clone(),
            under: [None; LAYERS],
            page_focus: None,
            tab: None,
            review_rect: None,
            last_focus: None,
        }
    }

    /// The window of a QA run (see [`QaShot`]), as the `LOCALNOTEBOOK_QA_*` variables ask. Only `new` calls it: they may
    /// name a real vault, which is no business of a test.
    fn set_up_the_capture(&mut self, ctx: &egui::Context) {
        self.qa_shot = crate::legacy::env_var_os("QA_SHOT").map(|path| QaShot {
            path: PathBuf::from(path),
            frames: crate::legacy::env_var("QA_FRAMES").and_then(|frames| frames.parse().ok()).unwrap_or(40),
            taken: false,
        });
        // `LOCALNOTEBOOK_QA_VAULT` opens a vault before the first frame - the capture has no hands to
        // click with - and `LOCALNOTEBOOK_QA_NOTE` opens a note by name inside it.
        if let Some(view) = crate::legacy::env_var("QA_VIEW") {
            self.vault.view = ViewMode::from_key(&view);
        }
        if crate::legacy::env_var_os("QA_TAGS_OPEN").is_some() {
            self.vault.tags_open = true;
        }
        // `LOCALNOTEBOOK_QA_THEME=light|dark|system` picks the theme of the capture: the machine's
        // own theme would make two runs (and two reviewers) disagree.
        if let Some(theme) = crate::legacy::env_var("QA_THEME") {
            self.prefs.theme = ThemeMode::from_id(&theme);
            apply_theme(ctx, self.prefs.theme);
        }
        if let Some(vault) = crate::legacy::env_var_os("QA_VAULT") {
            self.restore_pending = false;
            self.open_vault(PathBuf::from(vault));
            if let Some(name) = crate::legacy::env_var_os("QA_NOTE") {
                let wanted = name.to_string_lossy().to_string();
                if let Some(note) = self.vault.files.iter().find(|note| note.name.eq_ignore_ascii_case(&wanted)) {
                    let path = note.path.clone();
                    self.vault.open_note(&path);
                }
            }
            // `LOCALNOTEBOOK_QA_CONNECTIONS=1` opens the connection map at that note: the capture
            // has no hands to reach the menu with.
            if crate::legacy::env_var_os("QA_CONNECTIONS").is_some()
                && let Some(active) = self.vault.active.clone()
            {
                self.connections_open = true;
                self.connections.start_from(&active);
            }
        }
    }

    /// One picture of the real window, for the visual QA run (see [`QaShot`]).
    fn qa_capture(&mut self, ctx: &egui::Context) {
        let Some(plan) = &mut self.qa_shot else { return };
        if plan.taken {
            return;
        }
        if plan.frames > 0 {
            plan.frames -= 1;
            ctx.request_repaint();
            return;
        }
        plan.taken = true;
        let path = plan.path.clone();
        let close_ctx = ctx.clone();
        ctx.request_screenshot(move |image| {
            let [width, height] = [image.size[0] as u32, image.size[1] as u32];
            let bytes: Vec<u8> = image.pixels.iter().flat_map(|pixel| pixel.to_array()).collect();
            if let Some(folder) = path.parent() {
                let _ = std::fs::create_dir_all(folder);
            }
            match image::save_buffer(&path, &bytes, width, height, image::ExtendedColorType::Rgba8) {
                Ok(()) => log::info!("qa: wrote {} ({width}x{height})", path.display()),
                Err(error) => log::warn!("qa: cannot write {}: {error}", path.display()),
            }
            close_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        });
    }

    /// Writes what changed of the settings. A failure is told once, until a save works again: the choice holds in this
    /// window, and the next save tries it again.
    fn remember(&mut self) {
        self.collect_the_settings();
        match self.store.save(&self.prefs) {
            Ok(()) => self.save_failed = false,
            Err(e) => {
                log::warn!("prefs: the settings could not be saved: {e}");
                if !std::mem::replace(&mut self.save_failed, true) {
                    self.vault.message = Some(i18n::tr_fmt("The settings could not be saved: {error}", &[("error", tl!(&e.to_string()))]));
                }
            }
        }
    }

    /// The choices that live in the window's own state, into the settings.
    fn collect_the_settings(&mut self) {
        self.prefs.sort = self.vault.sort;
        self.prefs.view = self.vault.view;
        self.prefs.outline_open = self.vault.outline_open;
        self.prefs.tags_open = self.vault.tags_open;
        self.prefs.split = self.vault.split;
        self.prefs.zoom = self.vault.zoom;
        self.prefs.sidebar_open = self.sidebar_open;
        self.prefs.language.clone_from(&self.language);
    }

    /// One try to write settings that are not in the file yet, without waiting for another window and without a word
    /// on the screen: for the end of the Windows session.
    fn remember_at_once(&mut self) {
        self.collect_the_settings();
        match self.store.save_at_once(&self.prefs) {
            Ok(()) => self.save_failed = false,
            Err(e) => log::warn!("prefs: the session is ending and the settings could not be saved: {e}"),
        }
    }

    /// Switches to `mode`: the egui theme and the saved preference follow.
    fn set_mode(&mut self, ctx: &egui::Context, mode: ThemeMode) {
        self.prefs.theme = mode;
        apply_theme(ctx, mode);
        self.remember();
    }

    /// The suite's controls at the right of the top bar: the command palette, the theme (Automatic/Light/Dark) and the
    /// gear that opens Settings. Called inside a right-to-left layout, so the gear is drawn first and ends up rightmost.
    fn shell_buttons(&mut self, ui: &mut egui::Ui) {
        // Off the window's edge, and a finger's width between them.
        ui.add_space(8.0);
        if craft_icons::ui::button(ui, Icon::Settings, tl!("Settings")).clicked() {
            self.settings_open = true;
        }
        ui.add_space(6.0);
        let mut mode = self.prefs.theme;
        let tooltip = i18n::tr_fmt("Theme: {mode}", &[("mode", tl!(mode.label()))]);
        if craft_icons::ui::theme_button(ui, &mut mode, &tooltip) {
            self.set_mode(ui.ctx(), mode);
        }
        ui.add_space(6.0);
        let shortcut = ui.ctx().format_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K));
        let search = i18n::tr_fmt("Search commands ({shortcut})", &[("shortcut", &shortcut)]);
        if craft_icons::ui::button(ui, Icon::Search, &search).clicked() {
            self.palette.open();
        }
    }

    /// The command palette, when open: runs what the user picked.
    fn palette(&mut self, ctx: &egui::Context) {
        // Not under a dialog or the update card: the palette reads `Enter` and `Esc` wherever the focus is.
        if !self.palette.is_open() || self.under_a_modal(ctx) {
            return;
        }
        let commands = self.commands(ctx);
        let labels = craft_palette::Labels { placeholder: tl!("Search commands"), empty: tl!("No command matches.") };
        if let Some(id) = self.palette.show(ctx, &labels, &commands) {
            self.run_command(ctx, &id);
            // The source gets the keyboard back after the palette: the note that is new in it opens at its start, as it
            // does for `Ctrl+R`, and not at its end, where a source without a caret is typed in.
            let writing = self.under[LAYERS - 1].flatten() == Some(crate::editor::source_id());
            if id == "view.random" && writing && self.vault.view != ViewMode::Read {
                self.vault.pending_selection = Some(localnotebook_editor::Selection::caret(0));
            }
        }
    }

    /// Why a command that needs a vault cannot run right now, or `None` when it can.
    fn needs_vault(&self) -> Option<&'static str> {
        self.vault.root.is_none().then(|| tl!("Open a vault first"))
    }

    /// Why a command that needs the note in front cannot run right now.
    fn needs_note(&self) -> Option<&'static str> {
        self.vault.active.is_none().then(|| tl!("Open a note first"))
    }

    /// Why a command that opens a file dialog cannot run right now.
    fn needs_free_dialog(&self) -> Option<&'static str> {
        self.pickers.busy().then(|| tl!("Finish the open dialog first"))
    }

    /// File > New note…: the dialog that asks for the name.
    fn begin_new_note(&mut self) {
        self.dialog = Some(Dialog::NewNote { name: String::new(), template: String::new(), focused: false });
    }

    /// File > Rename note…: the dialog, starting from the note's own name.
    fn begin_rename(&mut self) {
        let name = self.vault.active.as_ref().and_then(|path| path.file_stem()).map(|stem| stem.to_string_lossy().to_string()).unwrap_or_default();
        self.dialog = Some(Dialog::Rename { name, focused: false });
    }

    /// View > Zoom: one step of a tenth, or back to the middle.
    fn step_zoom(&mut self, step: i32) {
        self.vault.zoom = (self.vault.zoom + 0.1 * step as f32).clamp(crate::prefs::ZOOM_MIN, crate::prefs::ZOOM_MAX);
        self.remember();
    }

    /// View > Show the connections: a checkbox that opens the map at the note in front of the reader.
    fn set_connections(&mut self, open: bool) {
        self.connections_open = open;
        if open && let Some(active) = self.vault.active.clone() {
            self.connections.start_from(&active);
        }
    }

    /// AI > Create flashcards from this note (the shortcut and the palette do the same).
    fn start_flashcards(&mut self) {
        self.flashcards.start(&self.vault, None);
    }

    /// Review > the note in front, as a deck.
    fn review_note(&mut self) {
        let relative = self
            .vault
            .active
            .as_ref()
            .and_then(|path| self.vault.files.iter().find(|file| &file.path == path))
            .map(|file| file.relative_path.clone());
        if let Some(relative) = relative {
            self.review.start(&self.vault, Deck::Note(relative));
        }
    }

    /// The menu bar: the app's commands and Help.
    fn menus(&mut self, ui: &mut egui::Ui) {
        let mut quit = false;
        let ctx = ui.ctx().clone();
        let (no_vault, no_note, busy) = (self.needs_vault(), self.needs_note(), self.needs_free_dialog());
        let with_vault = no_vault.or(busy);
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button(tl!("File"), |ui| {
                if item(ui, tl!("Open a vault…"), "", busy).clicked() {
                    self.ask_vault(ui.ctx());
                    ui.close();
                }
                if item(ui, tl!("New note…"), "", no_vault).clicked() {
                    self.begin_new_note();
                    ui.close();
                }
                if item(ui, tl!("Import a Word or OpenDocument file…"), "", with_vault)
                    .on_hover_text(tl!("Reads a .docx or .odt into a note. Pictures are left out."))
                    .clicked()
                {
                    self.ask_document(ui.ctx());
                    ui.close();
                }
                if item(ui, tl!("Import Anki cards (text)…"), "", with_vault)
                    .on_hover_text(tl!("A text export from Anki (.txt, .tsv, .csv). A .apkg package is not read."))
                    .clicked()
                {
                    self.ask_anki(ui.ctx());
                    ui.close();
                }
                if item(ui, tl!("Rename note…"), "", no_note).clicked() {
                    self.begin_rename();
                    ui.close();
                }
                ui.separator();
                let nothing_to_save = (!self.vault.dirty).then(|| tl!("No unsaved changes"));
                if item(ui, tl!("Save"), &keys(&ctx, egui::Modifiers::COMMAND, egui::Key::S), no_note.or(nothing_to_save)).clicked() {
                    self.save();
                    ui.close();
                }
                if item(ui, tl!("Export the note as HTML…"), "", no_note.or(busy)).clicked() {
                    self.ask_export(ui.ctx());
                    ui.close();
                }
                if item(ui, tl!("Export the note as PDF…"), "", no_note.or(busy))
                    .on_hover_text(tl!("A4 pages with selectable text. Pictures and links are the next phase."))
                    .clicked()
                {
                    self.ask_export_pdf(ui.ctx());
                    ui.close();
                }
                ui.separator();
                if item(ui, tl!("Settings…"), "", None).clicked() {
                    self.settings_open = true;
                    ui.close();
                }
                ui.separator();
                if item(ui, tl!("Exit"), "", None).clicked() {
                    quit = true;
                    ui.close();
                }
            });
            ui.menu_button(tl!("View"), |ui| {
                if ui.checkbox(&mut self.sidebar_open, tl!("Show the sidebar")).clicked() {
                    self.remember();
                    ui.close();
                }
                ui.menu_button(tl!("Note view"), |ui| {
                    for (mode, label) in [(ViewMode::Edit, tl!("Edit")), (ViewMode::Read, tl!("Read")), (ViewMode::Split, tl!("Split"))] {
                        if ui.radio(self.vault.view == mode, label).clicked() {
                            self.vault.view = mode;
                            self.remember();
                            ui.close();
                        }
                    }
                });
                ui.menu_button(tl!("Theme"), |ui| {
                    for mode in ThemeMode::EVERY {
                        if ui.radio(self.prefs.theme == mode, tl!(mode.label())).clicked() {
                            self.set_mode(ui.ctx(), mode);
                            ui.close();
                        }
                    }
                });
                ui.menu_button(tl!("Zoom"), |ui| {
                    for (label, step) in [(tl!("Zoom in"), 1), (tl!("Zoom out"), -1)] {
                        if ui.button(label).clicked() {
                            self.step_zoom(step);
                            ui.close();
                        }
                    }
                    if ui.button(tl!("Reset the zoom")).clicked() {
                        self.vault.zoom = 1.0;
                        self.remember();
                        ui.close();
                    }
                });
                ui.menu_button(tl!("Sort notes"), |ui| {
                    for (sort, label) in [
                        (localnotebook_vault::Sort::Name, tl!("Name")),
                        (localnotebook_vault::Sort::NameDesc, tl!("Name (Z to A)")),
                        (localnotebook_vault::Sort::Modified, tl!("Last modified")),
                    ] {
                        if ui.radio(self.vault.sort == sort, label).clicked() {
                            self.vault.set_sort(sort);
                            self.remember();
                            ui.close();
                        }
                    }
                });
                ui.separator();
                let search_keys = keys(&ctx, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::F);
                if item(ui, tl!("Search the vault"), &search_keys, no_vault).clicked() {
                    self.toggle_search();
                    ui.close();
                }
                if ui.checkbox(&mut self.vault.outline_open, tl!("Show the outline")).clicked() {
                    self.remember();
                    ui.close();
                }
                let mut connections_open = self.connections_open;
                if ui.checkbox(&mut connections_open, tl!("Show the connections")).clicked() {
                    self.set_connections(connections_open);
                    ui.close();
                }
                if ui.checkbox(&mut self.diagnostics_open, tl!("Vault diagnostics")).clicked() {
                    ui.close();
                }
                if item(ui, tl!("Random note"), &keys(&ctx, egui::Modifiers::COMMAND, egui::Key::R), no_vault).clicked() {
                    self.open_random_note();
                    ui.close();
                }
                if ui.checkbox(&mut self.calendar_open, tl!("Show the calendar")).clicked() {
                    ui.close();
                }
                ui.separator();
                if item(ui, tl!("Refresh the vault"), "", no_vault).clicked() {
                    self.reload();
                    ui.close();
                }
            });
            ui.menu_button(tl!("Review"), |ui| {
                if item(ui, tl!("Review the whole vault"), "", no_vault).clicked() {
                    self.review.start(&self.vault, Deck::All);
                    ui.close();
                }
                let note = self.vault.active.as_ref().and_then(|path| {
                    self.vault.files.iter().find(|file| &file.path == path).map(|file| (file.relative_path.clone(), file.name.clone()))
                });
                // The two entries are not the same thing, so they do not read the same: the note's
                // own name and how many cards it has, then the vault (which is always the bigger
                // number, and the one that used to swallow the other).
                if let Some((relative, name)) = &note {
                    let cards = self.vault.deck_cards(Some(std::slice::from_ref(relative)));
                    let label = i18n::tr_fmt("Review “{note}” ({count} cards)", &[("note", name), ("count", &cards.to_string())]);
                    if ui.button(label).on_hover_text(tl!("Only the cards of the note that is open")).clicked() {
                        self.review_note();
                        ui.close();
                    }
                } else {
                    ui.add_enabled(false, egui::Button::new(tl!("Review this note"))).on_disabled_hover_text(tl!("Open a note first"));
                }
                if let Some(tag) = self.vault.tag_filter.clone() {
                    let files: Option<Vec<String>> = self.vault.index.tags.get(&tag).map(|names| {
                        names
                            .iter()
                            .filter_map(|name| self.vault.files.iter().find(|file| file.name.eq_ignore_ascii_case(name)))
                            .map(|file| file.relative_path.clone())
                            .collect()
                    });
                    let cards = self.vault.deck_cards(files.as_deref());
                    let label = i18n::tr_fmt("Review #{tag} ({count} cards)", &[("tag", &tag), ("count", &cards.to_string())]);
                    if ui.button(label).clicked() {
                        self.review.start(&self.vault, Deck::Tag(tag));
                        ui.close();
                    }
                }
                ui.separator();
                let all = self.vault.deck_cards(None);
                let label = i18n::tr_fmt("Review the whole vault ({count} cards)", &[("count", &all.to_string())]);
                if item(ui, &label, "", no_vault).clicked() {
                    self.review.start(&self.vault, Deck::All);
                    ui.close();
                }
                if ui.button(tl!("Review statistics")).clicked() {
                    self.review.stats_open = true;
                    ui.close();
                }
                if self.review.open && ui.button(tl!("Close the review panel")).clicked() {
                    self.review.open = false;
                    ui.close();
                }
            });
            ui.menu_button(tl!("AI"), |ui| {
                if ui.checkbox(&mut self.chat.open, tl!("Chat about the note")).clicked() {
                    ui.close();
                }
                if ui.button(tl!("Connection…")).clicked() {
                    self.chat.settings_open = true;
                    ui.close();
                }
                ui.separator();
                let flashcards_keys = keys(&ctx, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::K);
                if item(ui, tl!("Create flashcards from this note"), &flashcards_keys, no_note).clicked() {
                    self.start_flashcards();
                    ui.close();
                }
            });
            ui.menu_button(tl!("Help"), |ui| {
                if ui.button(tl!("Keyboard shortcuts and help")).clicked() {
                    self.help_open = true;
                    ui.close();
                }
                ui.separator();
                if ui.button(tl!("Check for Updates…")).clicked() {
                    // The outcome shows in the About window, which is where a check belongs.
                    self.about_open = true;
                    self.updater.check_now(ui.ctx());
                    ui.close();
                }
                if ui.button(tl!("About Local Notebook")).clicked() {
                    self.about_open = true;
                    ui.close();
                }
            });
        });
        if quit {
            self.remember();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn page(&mut self, ui: &mut egui::Ui) {
        if self.vault.root.is_none() {
            self.welcome(ui);
            return;
        }
        if self.sidebar_open {
            // Panels push the page; they never take it. The ceiling is a share of what is left, so
            // a long note name or a wide result cannot stretch a sidebar into the window.
            let ceiling = panel_ceiling(ui.available_width(), 0.34, 380.0);
            egui::Panel::left("sidebar").resizable(true).default_size(240.0).max_size(ceiling).show(ui, |ui| {
                match sidebar::show(ui, &mut self.vault) {
                    SidebarAction::None => {}
                    SidebarAction::OpenNote(path) => self.vault.open_note(&path),
                    SidebarAction::OpenBinary(path) => self.open_with_system(&path),
                    SidebarAction::RevealFolder(path) => self.reveal_folder(&path),
                    SidebarAction::Flashcards(path) => self.flashcards.start(&self.vault, Some(&path)),
                }
            });
        }
        if self.vault.search.open {
            let ceiling = panel_ceiling(ui.available_width(), 0.5, 520.0);
            egui::Panel::right("search").resizable(true).default_size(320.0).max_size(ceiling).show(ui, |ui| {
                match panels::search(ui, &mut self.vault) {
                    PanelAction::None => {}
                    PanelAction::Open { path, line } => self.vault.show_result(&path, line),
                    PanelAction::GoToSection(section) => self.goto_section(&section),
                }
            });
        }
        if self.vault.outline_open {
            let ceiling = panel_ceiling(ui.available_width(), 0.5, 400.0);
            egui::Panel::right("outline").resizable(true).default_size(220.0).max_size(ceiling).show(ui, |ui| {
                match panels::outline(ui, &mut self.vault) {
                    PanelAction::None => {}
                    PanelAction::Open { path, line } => self.vault.show_result(&path, line),
                    PanelAction::GoToSection(section) => self.goto_section(&section),
                }
            });
        }
        self.review_rect = None;
        if self.review.open {
            let ceiling = panel_ceiling(ui.available_width(), 0.5, 520.0);
            let panel = egui::Panel::right("review").resizable(true).default_size(320.0).max_size(ceiling).show(ui, |ui| {
                self.review.ui(ui, &mut self.vault, &mut self.images);
            });
            self.review_rect = Some(panel.response.rect);
        }
        if self.chat.open {
            let ceiling = panel_ceiling(ui.available_width(), 0.5, 560.0);
            egui::Panel::right("ai-chat").resizable(true).default_size(340.0).max_size(ceiling).show(ui, |ui| {
                self.chat.ui(ui, &mut self.vault);
            });
        }
        if self.review.stats_open {
            let ceiling = panel_ceiling(ui.available_width(), 0.5, 460.0);
            egui::Panel::right("review-stats").resizable(true).default_size(300.0).max_size(ceiling).show(ui, |ui| {
                self.review.stats_ui(ui, &mut self.vault);
            });
        }
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                let notes = self.vault.files.len();
                ui.label(egui::RichText::new(i18n::trn(notes as u64, "{n} note", "{n} notes")).small().weak());
                let due = self.vault.srs_stats().due;
                if due > 0 {
                    ui.separator();
                    if ui.small_button(i18n::trn(due as u64, "{n} card due", "{n} cards due")).clicked() {
                        self.review.start(&self.vault, Deck::All);
                    }
                }
                if let Some(message) = &self.vault.message {
                    ui.separator();
                    ui.label(egui::RichText::new(message).small());
                }
            });
        });
        egui::CentralPanel::default_margins().show(ui, |ui| match editor::show(ui, &mut self.vault, &mut self.images) {
            EditorAction::None => {}
            EditorAction::Save => self.save(),
            EditorAction::Back => {
                self.vault.go_back();
            }
            EditorAction::Forward => {
                self.vault.go_forward();
            }
            EditorAction::Navigate(target) => self.navigate(&target),
            EditorAction::ToggleTask(index) => {
                self.vault.toggle_task(index);
            }
            EditorAction::ToggleQuery(source) => {
                if !self.vault.query_expanded.remove(&source) {
                    self.vault.query_expanded.insert(source);
                }
            }
            EditorAction::FilterTag(tag) => {
                self.vault.tag_filter = Some(tag);
            }
        });
    }

    /// What a vault-less window shows: the one action worth taking, and what a vault is.
    fn welcome(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(48.0);
            ui.heading(tl!("Local Notebook"));
            ui.add_space(4.0);
            ui.label(tl!("A vault is a folder of Markdown notes: no database, no lock-in."));
            ui.add_space(12.0);
            if ui.add_enabled(!self.pickers.busy(), egui::Button::new(tl!("Open a vault…"))).clicked() {
                self.ask_vault(ui.ctx());
            }
            if let Some(message) = &self.vault.message {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(message).small().weak());
            }
        });
    }

    fn dialogs(&mut self, ui: &mut egui::Ui) {
        let Some(dialog) = self.dialog.take() else { return };
        let mut submitted = false;
        let mut cancel = false;
        let mut open = true;
        match dialog {
            Dialog::NewNote { mut name, mut template, mut focused } => {
                if template.is_empty() {
                    template = "blank".to_string();
                }
                // The picker offers the built-ins and the user's own notes under `_templates/`.
                let user_templates: Vec<(String, String)> = self
                    .vault
                    .files
                    .iter()
                    .filter(|note| templates::is_template_path(&note.relative_path))
                    .map(|note| (note.path.to_string_lossy().to_string(), note.name.clone()))
                    .collect();
                egui::Window::new(tl!("New note"))
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                    .show(ui.ctx(), |ui| {
                        let label = ui.label(tl!("Note name"));
                        let response = ui.add(egui::TextEdit::singleline(&mut name).desired_width(300.0)).labelled_by(label.id);
                        if !focused {
                            // The field is the one of the last time: its undo history has another name.
                            crate::editor_keys::start_over(ui.ctx(), response.id, crate::vault_state::NewText::Note);
                            response.request_focus();
                            focused = true;
                        }
                        submitted |= response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new(tl!("Template")).small().weak());
                        for builtin in templates::builtins() {
                            let label = tl!(builtin.label);
                            if ui.selectable_label(template == builtin.id, label).clicked() {
                                template = builtin.id.to_string();
                            }
                        }
                        for (path, label) in &user_templates {
                            if ui.selectable_label(template == *path, label).clicked() {
                                template = path.clone();
                            }
                        }
                        if !user_templates.is_empty() {
                            ui.label(
                                egui::RichText::new(i18n::tr_fmt("your own templates live in {folder}/", &[("folder", templates::TEMPLATES_DIR)]))
                                    .small()
                                    .weak(),
                            );
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            submitted |= ui.add_enabled(!name.trim().is_empty(), egui::Button::new(tl!("Create"))).clicked();
                            cancel |= ui.button(tl!("Cancel")).clicked();
                        });
                    });
                if submitted && !name.trim().is_empty() {
                    let now = chrono::Local::now();
                    // A user template is a note of the vault: read it and expand its placeholders.
                    let content = match self.vault.files.iter().find(|note| note.path.to_string_lossy() == template) {
                        Some(note) => match std::fs::read_to_string(&note.path) {
                            Ok(raw) => templates::expand_vars(&raw, name.trim(), now),
                            Err(error) => {
                                self.vault.message = Some(format!("{}: {error}", tl!("could not read the template")));
                                String::new()
                            }
                        },
                        None => templates::expand_builtin(&template, name.trim(), now),
                    };
                    if !content.is_empty() {
                        match self.vault.create_note_with(name.trim(), &content, None) {
                            Ok(_) => {
                                // The file we just wrote is not an outside change.
                                self.note_own_write();
                                self.remember();
                            }
                            Err(error) => self.vault.message = Some(format!("{}: {error}", tl!("could not create the note"))),
                        }
                    }
                } else if open && !cancel {
                    self.dialog = Some(Dialog::NewNote { name, template, focused });
                }
            }
            Dialog::Rename { mut name, mut focused } => {
                egui::Window::new(tl!("Rename note"))
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                    .show(ui.ctx(), |ui| {
                        let label = ui.label(tl!("Note name"));
                        let response = ui.add(egui::TextEdit::singleline(&mut name).desired_width(240.0)).labelled_by(label.id);
                        if !focused {
                            // The field is the one of the last time: its undo history has another name.
                            crate::editor_keys::start_over(ui.ctx(), response.id, crate::vault_state::NewText::Note);
                            response.request_focus();
                            focused = true;
                        }
                        submitted |= response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                        ui.horizontal(|ui| {
                            submitted |= ui.add_enabled(!name.trim().is_empty(), egui::Button::new(tl!("Rename"))).clicked();
                            cancel |= ui.button(tl!("Cancel")).clicked();
                        });
                    });
                if submitted && !name.trim().is_empty() {
                    let before = self.vault.message.clone();
                    match self.vault.rename_active(name.trim()) {
                        Ok(renamed) => {
                            // Where the unsaved text went (a conflict copy, a note written back)
                            // stays in front of the link count.
                            let mut parts = Vec::new();
                            match &renamed.saved {
                                crate::vault_state::Saved::Written => {}
                                crate::vault_state::Saved::Conflict(_) => parts.extend(self.vault.message.take()),
                                // Named by where the note is now, not where it was written back.
                                crate::vault_state::Saved::Recreated(path) => {
                                    let name = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
                                    parts.push(
                                        tl!("the note was deleted or moved on disk; your text was saved again as {name}").replace("{name}", &name),
                                    );
                                }
                            }
                            if renamed.to.is_none() {
                                parts.push(tl!("the note was not renamed").to_string());
                            } else {
                                parts.push(i18n::tr_fmt("{count} links updated", &[("count", &renamed.links.to_string())]));
                            }
                            if renamed.skipped > 0 {
                                parts.push(i18n::tr_fmt(
                                    "{count} notes could not be read and were left as they were",
                                    &[("count", &renamed.skipped.to_string())],
                                ));
                            }
                            self.vault.message = Some(parts.join("; "));
                        }
                        Err(error) => {
                            let failed = format!("{}: {error}", tl!("could not rename the note"));
                            // The save before the move may have said where the text went: keep it.
                            self.vault.message = match self.vault.message.take() {
                                Some(said) if Some(&said) != before.as_ref() => Some(format!("{said}; {failed}")),
                                _ => Some(failed),
                            };
                        }
                    }
                    self.note_own_write();
                } else if open && !cancel {
                    self.dialog = Some(Dialog::Rename { name, focused });
                }
            }
        }
    }

    /// Opens a note picked at random, never the one already open.
    fn open_random_note(&mut self) {
        if self.vault.files.is_empty() {
            return;
        }
        // No extra dependency for one number: the hasher's per-process seed is random enough here.
        let seed = std::collections::hash_map::RandomState::new().build_hasher().finish();
        let current = self.vault.active.as_ref().and_then(|path| self.vault.files.iter().position(|note| &note.path == path));
        let index = random_pick(self.vault.files.len(), current, seed);
        let path = self.vault.files[index].path.clone();
        self.vault.open_note(&path);
    }

    /// The vault diagnostics, in its own window.
    fn diagnostics(&mut self, ui: &mut egui::Ui) {
        if !self.diagnostics_open {
            return;
        }
        let mut open = true;
        egui::Window::new(tl!("Vault diagnostics"))
            .open(&mut open)
            .default_size([640.0, 560.0])
            .default_pos(centred(ui.ctx(), egui::vec2(640.0, 560.0)))
            .show(ui.ctx(), |ui| {
                if let Some(path) = crate::diagnostics_ui::show(ui, &self.vault) {
                    self.vault.open_note(&path);
                }
            });
        self.diagnostics_open = open;
    }

    /// The connection map of the open note, in its own window.
    fn connections(&mut self, ui: &mut egui::Ui) {
        if !self.connections_open {
            return;
        }
        let mut open = true;
        egui::Window::new(tl!("Connections"))
            .open(&mut open)
            .default_size([760.0, 600.0])
            .default_pos(centred(ui.ctx(), egui::vec2(760.0, 600.0)))
            .show(ui.ctx(), |ui| match connections::show(ui, &self.vault, &mut self.connections) {
                connections::Action::None => {}
                connections::Action::Open(path) => self.vault.open_note(&path),
                connections::Action::Start(path) => self.connections.start_from(&path),
            });
        self.connections_open = open;
    }

    /// The calendar window: a day with a note opens it, a day without creates it.
    fn calendar(&mut self, ui: &mut egui::Ui) {
        if !self.calendar_open {
            return;
        }
        let (mut open, mut picked) = (true, false);
        egui::Window::new(tl!("Calendar"))
            .open(&mut open)
            .default_size([330.0, 340.0])
            .default_pos(centred(ui.ctx(), egui::vec2(330.0, 340.0)))
            .resizable(false)
            .show(ui.ctx(), |ui| {
                let marked = |iso: &str| self.vault.files.iter().any(|note| note.name == iso);
                if let Some(iso) = calendar::show(ui, &mut self.calendar_month, &marked, i18n::code()) {
                    self.open_daily_note(&iso);
                    picked = true;
                }
            });
        self.calendar_open = open && !picked;
        // The day's note is there to be written, whoever had the keyboard before. (Not for who is reviewing.)
        if picked && !self.review.open && self.vault.view != ViewMode::Read {
            self.under[CALENDAR] = Some(Some(crate::editor::source_id()));
        }
    }

    /// Asks for a `.docx`/`.odt` to read into a note.
    fn ask_document(&mut self, ctx: &egui::Context) {
        let start = self.prefs.last_vault.as_ref().map(|path| path.display().to_string());
        if !self.pickers.ask_document(ctx, tl!("Import a document"), start.as_deref()) {
            log::debug!("a picker is already open");
        }
    }

    /// Asks for an Anki text export.
    fn ask_anki(&mut self, ctx: &egui::Context) {
        let start = self.prefs.last_vault.as_ref().map(|path| path.display().to_string());
        if !self.pickers.ask_anki(ctx, tl!("Import an Anki deck"), start.as_deref()) {
            log::debug!("a picker is already open");
        }
    }

    /// Reads the document at `path` into a note next to the open one.
    ///
    /// The upstream converts in the source's own folder; a document picked from outside the vault
    /// has no folder here, so the note lands beside the open one (or in the vault's root) under the
    /// document's name. A note that already has that name is opened instead of overwritten.
    fn import_document(&mut self, path: &std::path::Path) {
        let name = path.file_stem().map(|stem| stem.to_string_lossy().trim().to_string()).unwrap_or_default();
        if name.is_empty() {
            return;
        }
        if let Some(existing) = self.vault.files.iter().find(|note| note.name.eq_ignore_ascii_case(&name)) {
            let existing = existing.path.clone();
            self.vault.open_note(&existing);
            self.vault.message = Some(i18n::tr_fmt("the note {name} already exists; it was opened", &[("name", &name)]));
            return;
        }
        let markdown = match localnotebook_convert::to_markdown(path) {
            Ok(markdown) => markdown,
            Err(error) => {
                self.vault.message = Some(format!("{}: {error}", tl!("could not read the document")));
                return;
            }
        };
        if markdown.trim().is_empty() {
            self.vault.message = Some(tl!("the document has no text to import").to_string());
            return;
        }
        match self.vault.create_note_with(&name, &markdown, None) {
            Ok(_) => {
                // Our own write is not an outside change.
                self.note_own_write();
                self.vault.message = Some(i18n::tr_fmt("imported {name}", &[("name", &name)]));
            }
            Err(error) => self.vault.message = Some(format!("{}: {error}", tl!("could not create the note"))),
        }
    }

    /// Reads the Anki text export at `path` into notes of card callouts, the way the upstream's
    /// `srs:anki-write` does: a deck of 2000 cards becomes notes of 100, so opening one is cheap.
    ///
    /// A text export never carries media, so nothing has to be copied - the cards that show a picture
    /// keep the reference and the note says how many did.
    fn import_anki(&mut self, path: &std::path::Path) {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => {
                self.vault.message = Some(format!("{}: {error}", tl!("could not read the export")));
                return;
            }
        };
        let import = localnotebook_review::from_anki_text(&text);
        if import.cards.is_empty() {
            self.vault.message = Some(tl!("no cards were found in the export").to_string());
            return;
        }
        let deck = path.file_stem().map(|stem| stem.to_string_lossy().trim().to_string()).unwrap_or_default();
        let deck = if deck.is_empty() { tl!("Anki deck").to_string() } else { deck };
        let chunks = localnotebook_review::chunk_cards(&import.cards, CARDS_PER_NOTE);
        let root = self.vault.root.clone();
        let mut written = 0;
        for (index, chunk) in chunks.iter().enumerate() {
            let base = if chunks.len() == 1 { deck.clone() } else { format!("{deck} {}", index + 1) };
            let name = self.free_note_name(&base);
            let markdown = localnotebook_review::anki_to_markdown(&name, chunk);
            match self.vault.create_note_with(&name, &markdown, root.as_deref()) {
                Ok(_) => {
                    self.note_own_write();
                    written += 1;
                }
                Err(error) => {
                    self.vault.message = Some(format!("{}: {error}", tl!("could not create the note")));
                    return;
                }
            }
        }
        let mut message =
            i18n::tr_fmt("imported {cards} cards into {notes} notes", &[("cards", &import.cards.len().to_string()), ("notes", &written.to_string())]);
        if import.with_media > 0 {
            message.push_str(&format!(" — {}", tl!("media was left out")));
        }
        self.vault.message = Some(message);
    }

    /// `base`, or `base 2`, `base 3`… - the first name no note in the vault has.
    fn free_note_name(&self, base: &str) -> String {
        let taken = |name: &str| self.vault.files.iter().any(|note| note.name.eq_ignore_ascii_case(name));
        if !taken(base) {
            return base.to_string();
        }
        for number in 2..1000 {
            let candidate = format!("{base} {number}");
            if !taken(&candidate) {
                return candidate;
            }
        }
        base.to_string()
    }

    /// Asks where to write the open note's HTML.
    fn ask_export(&mut self, ctx: &egui::Context) {
        let Some(active) = self.vault.active.clone() else { return };
        let name = active.file_stem().map(|stem| stem.to_string_lossy().to_string()).unwrap_or_default();
        let name = if name.is_empty() { tl!("note").to_string() } else { name };
        if !self.pickers.ask_save(ctx, tl!("Export as HTML"), &format!("{name}.html")) {
            log::debug!("a picker is already open");
        }
    }

    /// Asks where to write the open note as a PDF.
    fn ask_export_pdf(&mut self, ctx: &egui::Context) {
        let Some(active) = self.vault.active.clone() else { return };
        let name = active.file_stem().map(|stem| stem.to_string_lossy().to_string()).unwrap_or_default();
        let name = if name.is_empty() { tl!("note").to_string() } else { name };
        if !self.pickers.ask_pdf(ctx, tl!("Export as PDF"), &format!("{name}.pdf")) {
            log::debug!("a picker is already open");
        }
    }

    /// Writes the open note as a PDF and says how many pages it made.
    fn export_pdf(&mut self, path: std::path::PathBuf) {
        if self.vault.active.is_none() {
            self.vault.message = Some(tl!("open a note first").to_string());
            return;
        }
        match write_pdf(&mut self.vault, &path) {
            Ok(PdfExport { report, skipped }) => {
                let pages = report.pages.to_string();
                let mut message = i18n::tr_fmt("{pages} pages written to {path}", &[("pages", &pages), ("path", &path.display().to_string())]);
                // A picture the preview shows but the PDF could not carry is said, not only logged.
                if let Some(left_out) = left_out_status(skipped) {
                    message.push_str(" · ");
                    message.push_str(&left_out);
                }
                self.vault.message = Some(message);
            }
            Err(error) => self.vault.message = Some(format!("{}: {error}", tl!("could not write the PDF"))),
        }
    }

    /// Writes the open note as one HTML page, and copies the pictures it shows beside it.
    ///
    /// The page is what the reading view draws: the same blocks, the same callouts, the stylesheet
    /// inlined and the palette following the reader's system. A `[[Nota]]` becomes `Nota.html`, so
    /// exporting the notes it points at into the same folder makes the link work.
    fn export_html(&mut self, path: std::path::PathBuf) {
        if self.vault.active.is_none() {
            self.vault.message = Some(tl!("open a note first").to_string());
            return;
        }
        let HtmlExport { copied, skipped } = match write_html(&mut self.vault, &path, i18n::code()) {
            Ok(written) => written,
            Err(error) => {
                self.vault.message = Some(format!("{}: {error}", tl!("could not write the page")));
                return;
            }
        };

        let file = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
        let mut message = i18n::tr_fmt("exported to {file}", &[("file", &file)]);
        if copied > 0 {
            message.push_str(" · ");
            message.push_str(&i18n::trn(copied as u64, "{n} image copied", "{n} images copied"));
        }
        if let Some(left_out) = left_out_status(skipped) {
            message.push_str(" · ");
            message.push_str(&left_out);
        }
        self.vault.message = Some(message);
    }

    /// Opens the daily note for `iso`, creating it from `_templates/daily.md` when the user has one.
    fn open_daily_note(&mut self, iso: &str) {
        if !calendar::is_daily_note_name(iso) {
            return;
        }
        if let Some(note) = self.vault.files.iter().find(|note| note.name == iso) {
            let path = note.path.clone();
            self.vault.open_note(&path);
            return;
        }
        let template = self
            .vault
            .files
            .iter()
            .find(|note| templates::is_template_path(&note.relative_path) && note.name.eq_ignore_ascii_case("daily"))
            .map(|note| note.path.clone());
        let now = calendar::local_midnight(iso).unwrap_or_else(chrono::Local::now);
        let content = match template.and_then(|path| std::fs::read_to_string(path).ok()) {
            Some(raw) => templates::expand_vars(&raw, iso, now),
            None => format!("# {iso}\n\n"),
        };
        let root = self.vault.root.clone();
        match self.vault.create_note_with(iso, &content, root.as_deref()) {
            Ok(_) => {
                self.note_own_write();
                self.remember();
            }
            Err(error) => self.vault.message = Some(format!("{}: {error}", tl!("could not create the note"))),
        }
    }

    /// The help window: what the app does, the keys it answers, and the syntax a note holds.
    fn help(&mut self, ui: &mut egui::Ui) {
        if !self.help_open {
            return;
        }
        let mut open = true;
        egui::Window::new(tl!("Help")).open(&mut open).default_size([560.0, 540.0]).default_pos(centred(ui.ctx(), egui::vec2(560.0, 540.0))).show(
            ui.ctx(),
            |ui| {
                egui::ScrollArea::vertical().id_salt("help-body").auto_shrink([false, false]).show(ui, help_body);
            },
        );
        self.help_open = open;
    }

    fn about(&mut self, ui: &mut egui::Ui) {
        let mut open = self.about_open;
        egui::Window::new(tl!("About Local Notebook"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ui.ctx(), |ui| {
                ui.heading(APP.name);
                ui.label(i18n::tr_fmt("version {version}", &[("version", env!("CARGO_PKG_VERSION"))]));
                ui.label(APP.tagline);
                ui.add_space(6.0);
                ui.hyperlink_to(APP.repo, APP.repo_url());
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let checking = matches!(self.updater.status(), Status::Checking);
                    if ui.add_enabled(!checking, egui::Button::new(tl!("Check for Updates…"))).clicked() {
                        self.updater.check_now(ui.ctx());
                    }
                    match self.updater.status() {
                        Status::Idle => {}
                        Status::Checking => {
                            ui.spinner();
                        }
                        Status::UpToDate => {
                            ui.label(tl!("You are on the newest version."));
                        }
                        Status::Failed(reason) => {
                            ui.label(i18n::tr_fmt("checking for updates failed: {reason}", &[("reason", reason)]));
                        }
                    };
                });
            });
        self.about_open = open;
    }

    /// Settings: the interface language, the theme and whether the update check runs at startup (the
    /// gear and File > Settings… open it).
    fn settings(&mut self, ui: &mut egui::Ui) {
        let mut open = self.settings_open;
        let mut mode = self.prefs.theme;
        egui::Window::new(tl!("Settings"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ui.ctx(), |ui| {
                egui::Grid::new("settings").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    self.language_picker(ui);
                    ui.end_row();
                    ui.label(tl!("Theme"));
                    ui.horizontal(|ui| {
                        for choice in ThemeMode::EVERY {
                            ui.selectable_value(&mut mode, choice, tl!(choice.label()));
                        }
                    });
                    ui.end_row();
                    self.startup_update_check(ui);
                    ui.end_row();
                });
            });
        if mode != self.prefs.theme {
            self.set_mode(ui.ctx(), mode);
        }
        self.settings_open = open;
    }

    /// The language row of Settings: the label, then the selector (two grid cells), straight from
    /// [`i18n::LANGUAGES`].
    fn language_picker(&mut self, ui: &mut egui::Ui) {
        ui.label(tl!("Language"));
        ui.horizontal(|ui| {
            let current = i18n::code();
            let combo = egui::ComboBox::from_id_salt("language").selected_text(i18n::name_of(current)).show_ui(ui, |ui| {
                for (code, name) in i18n::languages() {
                    if ui.selectable_label(code == current, name).clicked() && code != current {
                        self.language = code.to_string();
                        i18n::set_lang(i18n::resolve(&self.language));
                        self.remember();
                    }
                }
            });
            // A combo box with no label is a widget a screen reader cannot announce.
            combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, tl!("Language")));
            if self.language == i18n::AUTO {
                ui.label(tl!("(following the system)"));
            }
        });
    }

    /// The startup update check row of Settings: the label, then the checkbox (two grid cells). Off,
    /// the check at start does not run; "Check for Updates…" in About still does.
    fn startup_update_check(&mut self, ui: &mut egui::Ui) {
        let label = ui.label(tl!("Check for updates at startup"));
        if ui.checkbox(&mut self.prefs.check_updates_at_startup, "").labelled_by(label.id).changed() {
            self.remember();
        }
    }

    /// The app-drawn title bar (GNOME on Wayland; see `craft-window`).
    fn header_bar(&mut self, ui: &mut egui::Ui, layout: &craft_window::Layout) {
        egui::Panel::top("title_bar").show(ui, |ui| {
            craft_window::title_bar::empty_area(ui, ui.max_rect());
            ui.horizontal(|ui| {
                for button in &layout.left {
                    window_button(ui, *button);
                }
                self.menus(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for button in layout.right.iter().rev() {
                        window_button(ui, *button);
                    }
                    self.shell_buttons(ui);
                });
            });
        });
    }

    fn ask_vault(&mut self, ctx: &egui::Context) {
        let start = self.prefs.last_vault.as_ref().map(|path| path.display().to_string());
        if !self.pickers.ask_folder(ctx, tl!("Open a vault…"), start.as_deref()) {
            log::debug!("a folder picker is already open");
        }
    }

    fn open_vault(&mut self, path: PathBuf) {
        // The note being left is written first, and the reviews. When they cannot be, the vault is not switched and the
        // held dialog offers the ways out (try again, copy the note, discard and open). When the text
        // went to a conflict copy (or wrote a deleted note back), the notice after the switch names the
        // file and the vault it stayed in.
        let mut moved = None;
        if self.vault.dirty || self.vault.unsaved_reviews().is_some() {
            match self.write_pending() {
                Ok(notice) => {
                    // The text is on disk and the reviews are not: the switch waits for them, and the dialog says both.
                    if let (Some(notice), Some(reason)) = (&notice, self.vault.unsaved_reviews()) {
                        let reason = format!("{} {reason}", notice.text);
                        self.set_held(Held::Unsaved { work: Work::Reviews, reason, then: Pending::OpenVault(path) });
                        return;
                    }
                    moved = notice;
                }
                Err(unwritten) => {
                    self.set_held(unwritten.held(Pending::OpenVault(path)));
                    return;
                }
            }
        }
        // Said whether the other vault opens or not: the old one is left either way.
        if let Some(mut notice) = moved {
            let vault = self.vault.root.as_ref().map(|root| root.display().to_string()).unwrap_or_default();
            notice.text = format!("{} {}", notice.text, tl!("It is in the vault you left: {path}").replace("{path}", &vault));
            self.set_held(Held::Moved { notice, after: After::Nothing });
        }
        match self.vault.open(path.clone()) {
            Ok(()) => {
                self.vault.open_first_note();
                // The OS watch: a note changed elsewhere (another editor, a sync client) shows up.
                self.watcher = crate::watcher::Watcher::start(&path);
                self.fs_change = None;
                self.prefs.last_vault = Some(path);
                self.remember();
            }
            Err(error) => self.vault.message = Some(format!("{}: {error}", tl!("could not open the vault"))),
        }
    }

    /// The window's own follow-up of opening a vault: the folder watch and the remembered folder.
    pub(crate) fn after_open_vault(&mut self) {
        if let Some(root) = self.vault.root.clone() {
            self.watcher = crate::watcher::Watcher::start(&root);
            self.fs_change = None;
            self.prefs.last_vault = Some(root);
            self.remember();
        }
    }

    fn reload(&mut self) {
        match self.vault.reload() {
            // A note written back said so itself.
            Ok(true) => {}
            Ok(false) => self.vault.message = Some(tl!("vault refreshed").to_string()),
            Err(error) => self.vault.message = Some(format!("{}: {error}", tl!("could not read the vault"))),
        }
        self.note_own_write();
    }

    /// Our own writes are not news from the outside: the watcher must ignore them when they come
    /// back. Each keeps the time it was written, and only the recent ones count.
    fn note_own_write(&mut self) {
        let now = std::time::Instant::now();
        self.saved_at.extend(self.vault.take_own_writes());
        self.saved_at.retain(|(_, at)| now.duration_since(*at) < crate::vault_state::OWN_WRITE_WINDOW);
    }

    /// Opens a document with the desktop's own handler (a PDF is not a note).
    fn open_with_system(&mut self, path: &std::path::Path) {
        if let Err(error) = crate::opener::open(path) {
            self.vault.message = Some(format!("{}: {error}", tl!("could not open the file")));
        }
    }

    /// Shows a folder in the file manager.
    fn reveal_folder(&mut self, path: &std::path::Path) {
        if let Err(error) = crate::opener::reveal(path) {
            self.vault.message = Some(format!("{}: {error}", tl!("could not open the folder")));
        }
    }

    fn save(&mut self) {
        match self.vault.save() {
            Ok(saved) => {
                // A conflict already left its own message (where the user's text went).
                if saved == crate::vault_state::Saved::Written {
                    self.vault.message = Some(tl!("saved").to_string());
                }
                self.note_own_write();
            }
            Err(error) => self.vault.message = Some(format!("{}: {error}", tl!("could not save the note"))),
        }
    }

    /// Asks for a frame when the autosave is due: egui draws only on input, and an edit with no
    /// keystroke after it would otherwise wait on disk for the next mouse move. Nothing is asked
    /// while nothing is pending.
    fn schedule_autosave(&self, ctx: &egui::Context) {
        if self.held.is_none() {
            for after in [self.vault.autosave_due_in(), self.vault.reviews_due_in()].into_iter().flatten() {
                ctx.request_repaint_after(after);
            }
        }
    }

    /// What to do about a change another program made in the vault.
    ///
    /// If the open note is dirty, the text the user is typing is not replaced here, and the window
    /// says so; the next save then notices the change and keeps both versions (the note as the other
    /// program wrote it, the user's text in a conflict copy: [`crate::vault_state::VaultState::save`]).
    /// Everything else is re-read.
    fn react_to_disk(&mut self, changed: &[std::path::PathBuf]) {
        // A folder can appear or vanish without its notes being reported one by one.
        let relevant: Vec<std::path::PathBuf> =
            changed.iter().filter(|path| crate::watcher::is_note_path(path) || path.extension().is_none()).cloned().collect();
        if relevant.is_empty() {
            return;
        }
        let changed = relevant.as_slice();
        // Whatever wrote without draining (a rename, a template) is drained here, with its own time.
        self.note_own_write();
        let own: Vec<std::path::PathBuf> = self.saved_at.iter().map(|(path, _)| path.clone()).collect();
        if crate::watcher::all_own_writes(changed, &own) {
            return;
        }
        let touches_open = changed.iter().any(|path| Some(path) == self.vault.active.as_ref());
        if touches_open && self.vault.dirty {
            self.vault.message = Some(tl!("the note changed on disk; your unsaved text was kept").to_string());
            return;
        }
        match self.vault.reload() {
            Ok(spoke) => {
                if touches_open {
                    self.vault.reload_open_note();
                }
                // A note written back said so itself.
                if !spoke {
                    self.vault.message = Some(tl!("the vault changed on disk and was reloaded").to_string());
                }
            }
            Err(error) => self.vault.message = Some(format!("{}: {error}", tl!("could not read the vault"))),
        }
        self.note_own_write();
    }

    /// Follows a `[[wikilink]]`: opens the note it names, at the section when it names one.
    fn navigate(&mut self, target: &str) {
        let parsed = localnotebook_md::parse_target(target);
        if let Some(note) = self.vault.resolve(parsed.note) {
            let path = note.path.clone();
            self.vault.open_note(&path);
            if let Some(section) = parsed.hash {
                self.goto_section(section);
            }
        } else {
            self.vault.message = Some(i18n::tr_fmt("no note is called {name}", &[("name", parsed.note)]));
        }
    }

    /// Shows the reading view scrolled to `section` of the open note.
    fn goto_section(&mut self, section: &str) {
        self.vault.pending_section = Some(section.to_string());
        self.vault.view = ViewMode::Read;
        self.remember();
    }

    /// Opens or closes the search panel. Opening it puts the caret in the box.
    fn toggle_search(&mut self) {
        self.vault.search.open = !self.vault.search.open;
        self.vault.search.focus = self.vault.search.open;
        if !self.vault.search.open {
            self.vault.search.query.clear();
            self.vault.search.results.clear();
            self.vault.search.invalidate();
        }
    }
}

/// Cards per note when an Anki deck is imported: a note of 2000 cards takes ~900 ms to draw, and a
/// session of 100 is what a person reviews in one sitting.
const CARDS_PER_NOTE: usize = 100;

/// The body of the help window: the keys, what a note holds, and where the files live. A free
/// function so the QA test can draw it without a whole window.
pub(crate) fn help_body(ui: &mut egui::Ui) {
    section(ui, tl!("Getting around"));
    shortcut(ui, "Ctrl+K", tl!("Search commands"));
    shortcut(ui, "Ctrl+Shift+O", tl!("Show the outline"));
    shortcut(ui, "Ctrl+Shift+F", tl!("Search the vault"));
    shortcut(ui, "Ctrl+S", tl!("Save the note"));
    shortcut(ui, "Ctrl+F", tl!("Find in the note being read"));
    shortcut(ui, "Ctrl+R", tl!("Open a note at random"));
    shortcut(ui, "Ctrl+Shift+K", tl!("Create flashcards from the note being read"));
    shortcut(ui, "Alt+Left / Alt+Right", tl!("Go back or forward between the notes you visited"));
    shortcut(ui, "Esc", tl!("Close the panel or the window in front"));

    section(ui, tl!("Writing"));
    shortcut(ui, "Ctrl+B", tl!("Bold"));
    shortcut(ui, "Ctrl+I", tl!("Italic"));
    shortcut(ui, "Ctrl+E", tl!("Inline code"));
    shortcut(ui, "Ctrl+Shift+E", tl!("Highlight"));
    shortcut(ui, "Tab / Shift+Tab", tl!("Indent or outdent the line"));
    shortcut(ui, "Ctrl+Enter", tl!("Tick or untick a task"));
    shortcut(ui, "[[", tl!("Link to another note, with completion"));
    shortcut(ui, "/", tl!("A block at the start of a line: table, callout, code, task, contents, date"));

    section(ui, tl!("What a note holds"));
    for (syntax, what) in [
        (tl!("# Title"), tl!("a heading, ## for the next level")),
        (tl!("**bold** and *italic*"), tl!("and `code`, ==highlight==, ~~struck~~")),
        (tl!("[[Note]] or [[Note#Section]]"), tl!("a link; ![[Note]] shows its text here")),
        (tl!("- [ ] task"), tl!("a task list; Ctrl+Enter ticks it")),
        (tl!("> [!warning] Title"), tl!("a callout: note, tip, warning, danger…")),
        (tl!("> [!card]- Question"), tl!("a flashcard; the answer goes in the body")),
        (tl!("> [!card]"), tl!("with ==highlights==: one cloze card per highlight")),
    ] {
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(syntax).monospace().small());
            ui.label(egui::RichText::new(what).small().weak());
        });
    }

    section(ui, tl!("Where things live"));
    ui.label(egui::RichText::new(tl!("A vault is a folder of .md files. Pictures and audio go in _attachments/, your own templates in _templates/, and the review schedule in .openobsidian/srs.json - the same file the phone app reads.")).small());
    ui.label(egui::RichText::new(tl!("Notes save themselves as you type. If another program (the phone app, a sync client) changes the open note while you have unsaved text, the note keeps that program's version and your text is saved beside it as \"<note> (conflict <date> <time>).md\".")).small());

    section(ui, tl!("Reviewing"));
    shortcut(ui, "Space", tl!("Show the answer"));
    shortcut(ui, "1 2 3 4", &format!("{} / {} / {} / {}", tl!("Again"), tl!("Hard"), tl!("Good"), tl!("Easy")));

    ui.separator();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tl!("The full documentation is in the repository:")).small().weak());
        ui.hyperlink_to(egui::RichText::new(tl!("README")).small(), APP.repo_url());
    });
}

/// The one colour the note itself carries (links, tags, quotes): the icon's violet, darkened for a
/// light background and lightened for a dark one so it stays readable either way.
///
/// Installed on **both** styles, so switching the theme never loses the accent.
pub(crate) fn install_styles(ctx: &egui::Context) {
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.visuals.hyperlink_color = crate::theme::ACCENT_DARK;
    });
    ctx.style_mut_of(egui::Theme::Light, |style| {
        style.visuals.hyperlink_color = crate::theme::ACCENT_LIGHT;
    });
}

/// Applies the theme the settings ask for. `System` follows the desktop's own light/dark choice; the
/// per-theme accent (links, tags, quotes) is already installed on both styles in [`LocalApp::new`].
pub(crate) fn apply_theme(ctx: &egui::Context, mode: ThemeMode) {
    ctx.set_theme(match mode {
        ThemeMode::System => egui::ThemePreference::System,
        ThemeMode::Light => egui::ThemePreference::Light,
        ThemeMode::Dark => egui::ThemePreference::Dark,
    });
}

/// The faces a PDF is written with: egui's bundled Latin pair, plus the craft-fonts faces the app
/// already embeds (CJK, Arabic, Hebrew, Devanagari) as fallbacks.
fn pdf_faces() -> localnotebook_pdf::Faces {
    use localnotebook_pdf::Face;
    let fallbacks = crate::fonts::CRAFT_FONTS.iter().map(|font| Face::new(font.bytes)).collect();
    localnotebook_pdf::Faces {
        regular: Face::new(epaint_default_fonts::UBUNTU_LIGHT),
        mono: Face::new(epaint_default_fonts::HACK_REGULAR),
        fallbacks,
    }
}

/// Writes the reading view's blocks to `path` as a PDF: what the menu does, without the menu (the
/// tests and the QA use it). The pictures the note embeds are read from the vault, at the paths
/// the preview resolves them by.
pub(crate) fn export_note_pdf(
    blocks: &[localnotebook_md::preview::Block],
    title: &str,
    vault: &VaultState,
    path: &std::path::Path,
) -> Result<localnotebook_pdf::Report, localnotebook_pdf::Error> {
    let images = |destination: &str| vault.attachment_bytes(destination);
    localnotebook_pdf::export(blocks, title, &pdf_faces(), &images, path)
}

/// Writes the open note as a PDF, for the menu and for an agent (`file.export_pdf`). The faces are
/// the app's own (embedded at build time).
///
/// A picture outside the vault is left out (the placeholder is printed); `skipped` counts them.
pub(crate) fn write_pdf(vault: &mut VaultState, path: &std::path::Path) -> Result<PdfExport, String> {
    let Some(active) = vault.active.clone() else { return Err("no note is open".into()) };
    let title = active.file_stem().map(|stem| stem.to_string_lossy().to_string()).unwrap_or_default();
    vault.refresh_preview();
    let blocks = vault.preview().to_vec();
    let skipped = vault.attachments_outside(&localnotebook_md::html::images(&blocks));
    let report = export_note_pdf(&blocks, &title, vault, path).map_err(|e| e.to_string())?;
    Ok(PdfExport { report, skipped })
}

/// What [`write_pdf`] wrote.
pub(crate) struct PdfExport {
    pub report: localnotebook_pdf::Report,
    /// Pictures left out because they are outside the vault.
    pub skipped: usize,
}

/// What [`write_html`] wrote beside the page.
pub(crate) struct HtmlExport {
    /// Pictures copied into `_attachments/` beside the page.
    pub copied: usize,
    /// Pictures left out because they are outside the vault.
    pub skipped: usize,
}

/// Writes the open note as one HTML page and copies the pictures it shows beside it, for the menu
/// and for an agent (`file.export_html`). Returns how many pictures were copied.
///
/// The page is what the reading view draws: the same blocks, the same callouts, the stylesheet
/// inlined and the palette following the reader's system. A `[[Nota]]` becomes `Nota.html`, so
/// exporting the notes it points at into the same folder makes the link work. Only pictures inside
/// the vault are copied: one outside it (a `..`, an absolute path, a link) is counted in `skipped`.
pub(crate) fn write_html(vault: &mut VaultState, path: &std::path::Path, lang: &str) -> Result<HtmlExport, String> {
    let Some(active) = vault.active.clone() else { return Err("no note is open".into()) };
    let name = active.file_stem().map(|stem| stem.to_string_lossy().to_string()).unwrap_or_default();
    vault.refresh_preview();
    let html = localnotebook_md::html::document(&name, lang, vault.preview());
    localnotebook_vault::write_atomic(path, &html).map_err(|e| e.to_string())?;

    // The pictures keep the vault's `_attachments/` layout, so the note's own paths stay right.
    let mut copied = 0;
    let mut skipped = 0;
    if let Some(folder) = path.parent() {
        let wanted = localnotebook_md::html::images(vault.preview());
        for destination in wanted {
            let source = match vault.export_attachment(&destination) {
                crate::vault_state::ExportAttachment::Inside(source) => source,
                crate::vault_state::ExportAttachment::Outside => {
                    skipped += 1;
                    continue;
                }
                crate::vault_state::ExportAttachment::Missing => continue,
            };
            let Some(file_name) = source.file_name().map(|name| name.to_os_string()) else { continue };
            let target_folder = folder.join("_attachments");
            if std::fs::create_dir_all(&target_folder).is_err() {
                continue;
            }
            if std::fs::copy(&source, target_folder.join(file_name)).is_ok() {
                copied += 1;
            }
        }
    }
    Ok(HtmlExport { copied, skipped })
}

/// Which note a random open picks: any of them, never the one already open.
///
/// `seed` is only a number the caller brings (the clock or a hasher); the rule that the current note
/// is skipped lives here, where it can be tested.
fn random_pick(len: usize, current: Option<usize>, seed: u64) -> usize {
    if len == 0 {
        return 0;
    }
    let index = (seed as usize) % len;
    match current {
        Some(current) if len > 1 && index == current => (index + 1) % len,
        _ => index,
    }
}

/// The widest a side panel may get: a share of the room left, never more than `absolute`.
///
/// A resizable panel grows to fit its content, and content that asks for `f32::INFINITY` (a text
/// field that wants the row, a row of results) made the panel the page: the note disappeared under
/// it and the input stretched to the edge. The ceiling is what keeps a sidebar a sidebar.
fn panel_ceiling(available: f32, share: f32, absolute: f32) -> f32 {
    (available * share).clamp(160.0, absolute)
}

/// Where a window of `size` starts so that it sits in the middle of the app.
///
/// The tool windows (graph, calendar, help) are movable, so this is only the first position: it
/// keeps them from opening over the corner the user is reading.
fn centred(ctx: &egui::Context, size: egui::Vec2) -> egui::Pos2 {
    let middle = ctx.content_rect().center();
    egui::pos2(middle.x - size.x / 2.0, middle.y - size.y / 2.0)
}

/// A shortcut as the menus and the palette show it (`Ctrl+S`, `⌘S`).
fn keys(ctx: &egui::Context, modifiers: egui::Modifiers, key: egui::Key) -> String {
    ctx.format_shortcut(&egui::KeyboardShortcut::new(modifiers, key))
}

/// A menu item: its name, the shortcut beside it, and - when it cannot run - why, as the hover of the greyed item.
fn item(ui: &mut egui::Ui, label: &str, shortcut: &str, off: Option<&str>) -> egui::Response {
    let mut button = egui::Button::new(label);
    if !shortcut.is_empty() {
        button = button.shortcut_text(shortcut);
    }
    let response = ui.add_enabled(off.is_none(), button);
    match off {
        Some(reason) => response.on_disabled_hover_text(reason),
        None => response,
    }
}

/// A section heading in the help window.
fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(egui::RichText::new(title).strong());
    ui.add_space(2.0);
}

/// One key combination and what it does.
fn shortcut(ui: &mut egui::Ui, keys: &str, what: &str) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(keys).monospace().small());
        ui.label(egui::RichText::new(what).small());
    });
}

/// Whether the update check at startup runs: the Settings choice, on by default.
pub(crate) fn wants_the_startup_update_check(prefs: &Prefs) -> bool {
    prefs.check_updates_at_startup
}

impl eframe::App for LocalApp {
    /// Work that is not drawing: restoring the last vault, the update check, the pickers' answers,
    /// the autosave, and the shortcuts.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.run_logic(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }

    fn on_session_end(&mut self, ending: &eframe::SessionEnding) {
        self.before_the_session_ends(ending.phase);
    }
}

/// See [`LocalApp::tab`].
#[derive(Debug, Clone, Copy)]
struct Tab {
    backwards: bool,
    /// The frame after the key's.
    late: bool,
}

impl LocalApp {
    /// Whether the update card or the held dialog is over everything.
    fn under_a_modal(&self, ctx: &egui::Context) -> bool {
        // egui knows the modal of the last frame. The progress of an update is a strip in the corner: not modal.
        self.held.is_some() || ctx.memory(|memory| memory.top_modal_layer()).is_some()
    }

    /// Whether a window that is about the app is open: it is used beside the note, and covers it until the note has the
    /// keyboard. The vault's own windows (the diagnostics, the connections, the calendar) take the keyboard when they
    /// open too ([`Self::layers`]), but cover nothing: the window's keys go on working.
    fn window_beside(&self) -> bool {
        self.settings_open || self.about_open || self.help_open
    }

    #[cfg(test)]
    fn window_in_front(&self) -> bool {
        self.window_beside() || self.asks_for_something()
    }

    /// Whether a card, a dialog or a window is over the page: the window's keys are not for what is behind it.
    ///
    /// The Settings, the About and the Help stay open beside the note: while the note has the keyboard they cover
    /// nothing. What asks for something (a dialog, the flashcards, the AI connection) does: its answer is about the note
    /// that was open.
    fn covered(&self, ctx: &egui::Context) -> bool {
        self.under_a_modal(ctx) || self.asks_for_something() || (self.window_beside() && !self.vault.editor_focused)
    }

    /// Whether a window is open that wants an answer, unlike the ones that are used beside the note.
    fn asks_for_something(&self) -> bool {
        self.chat.settings_open || self.dialog.is_some() || self.flashcards.open
    }

    /// What takes the keyboard from the page: the review, which is on the page itself, each window that is used beside
    /// the note, and what comes over those too (the palette and the windows that ask for something).
    fn layers(&self) -> [bool; LAYERS] {
        [
            self.review.open,
            self.diagnostics_open,
            self.connections_open,
            self.calendar_open,
            self.help_open,
            self.about_open,
            self.settings_open,
            self.palette.is_open() || self.asks_for_something(),
        ]
    }

    /// Whether `id` was drawn by the page or the top bar, and not by a window, a menu or the palette.
    fn on_the_page(ctx: &egui::Context, id: egui::Id) -> bool {
        ctx.viewport(|view| {
            let widget = view.this_pass.widgets.get(id).or_else(|| view.prev_pass.widgets.get(id));
            widget.is_some_and(|widget| widget.layer_id == egui::LayerId::background())
        })
    }

    /// Takes the keyboard from the page when something opens over it, or the note behind would still be typed in, and
    /// gives it back when that closes. Called after the page and before the windows, whose fields may ask for it.
    ///
    /// - Who gets it back is who had it on the page: by the time a window opens the click that opened it has taken the
    ///   focus away, and the palette that opened it had its own field. A control of the review is never the one: the
    ///   review's keys work with the keyboard in no field.
    /// - One layer in the place of another (the palette runs "Settings") inherits it, and the review that starts under
    ///   an open window takes it from there: the window that closes then has nothing to give to the note.
    /// - A window that closes gives it back at once, unless the Help, the About or the Settings is open and came up after
    ///   the note had lost it: that one has the keyboard, and gives it back when it closes.
    /// - Who goes to the review with a window open is reviewing when the window closes.
    /// - A click on the note beside an open window is the person's choice, and stands. So does what the page itself asked
    ///   for, as the search field does when the palette opens the search. A `Tab` that passes by the page on its way
    ///   around the window ([`Self::keep_the_tab_in_front`]) is no choice.
    fn keep_the_keyboard_in_front(&mut self, ctx: &egui::Context) {
        if self.under_a_modal(ctx) {
            // The card and the held dialog have it, and what they cover opens and closes nothing.
            self.page_focus = None;
            return;
        }
        let open = self.layers();
        // What was drawn now: the control of a panel that closed still has the focus, and is gone.
        let widget = ctx.memory(|memory| memory.focused()).and_then(|id| ctx.viewport(|view| view.this_pass.widgets.get(id).copied()));
        let page = widget.filter(|widget| self.tab.is_none() && widget.layer_id == egui::LayerId::background());
        let in_the_review = page.is_some_and(|widget| self.review_rect.is_some_and(|rect| rect.contains(widget.rect.center())));
        let choice = page.filter(|_| !in_the_review).map(|widget| widget.id);
        let clicking = ctx.input(|input| input.pointer.any_down() || input.pointer.any_released()) || egui::Popup::is_any_open(ctx);
        if choice.is_some() || !clicking {
            self.page_focus = choice;
        }

        let into_the_review = ctx.input(|input| {
            let clicked = input.pointer.any_pressed() || input.pointer.any_released();
            input.pointer.interact_pos().filter(|_| clicked)
        });
        let into_the_review = into_the_review.is_some_and(|at| {
            // Not a click in a window that is over the panel.
            self.review_rect.is_some_and(|rect| rect.contains(at)) && ctx.layer_id_at(at).is_none_or(|layer| layer == egui::LayerId::background())
        });
        if in_the_review || into_the_review {
            for under in self.under.iter_mut().skip(1).flatten() {
                *under = None;
            }
        }

        // What is to be given: to what opens now, or to the page.
        let mut back = None;
        if self.review.take_the_start() {
            // A review that starts, also again, takes the keyboard from the note wherever it was waiting.
            for under in self.under.iter_mut().rev().flatten() {
                back = back.or(under.take());
            }
            self.under[0] = None;
        }
        for layer in (0..LAYERS).rev() {
            if open[layer] {
                continue;
            }
            let Some(before) = self.under[layer].take() else { continue };
            // What asks for something keeps it whatever closes under it.
            if let Some(asks) = &mut self.under[LAYERS - 1] {
                *asks = asks.or(before);
                continue;
            }
            let has_it = self.under[ABOUT_THE_APP].iter_mut().flatten().find(|under| under.is_none());
            match has_it {
                Some(under) if layer + 1 < LAYERS => *under = before,
                _ => back = back.or(before),
            }
        }
        // While something is open, the page's last choice is the one to go back to; under the review, only the note is.
        let mut opened = false;
        for (layer, (under, open)) in self.under.iter_mut().zip(open).enumerate() {
            if open && under.is_none() {
                *under = Some(self.page_focus.or(back.take()));
                opened = true;
            } else if let Some(before) = under
                && choice.is_some()
                && (layer > 0 || self.vault.editor_focused)
            {
                *before = choice;
            }
        }
        if opened {
            if let Some(id) = ctx.memory(|memory| memory.focused()) {
                ctx.memory_mut(|memory| memory.surrender_focus(id));
            }
            self.vault.editor_focused = false;
        } else if back.is_some() && choice.is_none() && !(in_the_review && open[0]) {
            self.refocus = back;
        }
    }

    /// Notes a `Tab` that is of the window in front, or of the palette: not the one of who is on the page beside it.
    fn watch_the_tab(&mut self, ctx: &egui::Context, covered: bool) {
        let pressed = ctx.input(|input| {
            let alone = !input.modifiers.command && !input.modifiers.alt;
            (alone && input.key_pressed(egui::Key::Tab)).then_some(input.modifiers.shift)
        });
        let on_the_page = || ctx.memory(|memory| memory.focused()).is_some_and(|id| Self::on_the_page(ctx, id));
        if let Some(backwards) = pressed
            && (covered || self.palette.is_open())
            && !self.under_a_modal(ctx)
            && (self.tab.is_some() || !on_the_page())
        {
            self.tab = Some(Tab { backwards, late: false });
            // The key is held down and the last one left the keyboard on the page for this frame: the source would
            // take this one for an indent.
            if on_the_page() {
                ctx.input_mut(|input| input.events.retain(|event| !matches!(event, egui::Event::Key { key: egui::Key::Tab, .. })));
            }
        }
    }

    /// `Tab` goes around in what is in front: egui goes on to the page behind it after the last control, and starts
    /// there when nothing has the keyboard. Called after the windows, whose controls it reads.
    fn keep_the_tab_in_front(&mut self, ctx: &egui::Context) {
        let Some(tab) = self.tab.take() else { return };
        if !self.window_beside() && !self.asks_for_something() && !self.palette.is_open() {
            // It closed in the frame of the key: there is nothing to go around in.
            return;
        }
        let Some(behind) = ctx.memory(|memory| memory.focused()).filter(|&id| Self::on_the_page(ctx, id)) else {
            if !tab.late {
                self.tab = Some(Tab { late: true, ..tab });
                ctx.request_repaint();
            }
            return;
        };
        let order = if self.palette.is_open() { egui::Order::Foreground } else { egui::Order::Middle };
        let layers: Vec<egui::LayerId> = ctx.memory(|memory| memory.layer_ids().filter(|layer| layer.order == order).collect());
        // The topmost one that was drawn now: egui remembers the place of a closed window too.
        let control = ctx.viewport(|view| {
            layers.iter().rev().find_map(|&layer| {
                let mut controls = view.this_pass.widgets.get_layer(layer).filter(|widget| widget.enabled && widget.sense.is_focusable());
                let control = if tab.backwards { controls.last() } else { controls.next() };
                control.map(|widget| widget.id)
            })
        });
        ctx.memory_mut(|memory| match control {
            Some(id) => memory.request_focus(id),
            None => memory.surrender_focus(behind),
        });
        // The source may have been the one it passed by. And with the key held down egui may be on its way to another
        // control of the page: one more look.
        self.vault.editor_focused = false;
        self.tab = Some(Tab { late: true, ..tab });
        ctx.request_repaint();
    }

    /// Whether the note is only read, beside the Settings, the About or the Help, and none of them has the keyboard. In
    /// the reading view there is no source to click in, which is how the note takes the keyboard in the others.
    fn reads_beside_a_window(&self, ctx: &egui::Context) -> bool {
        self.vault.view == ViewMode::Read
            && !self.under_a_modal(ctx)
            && !self.asks_for_something()
            && !self.palette.is_open()
            && ctx.memory(|memory| memory.focused()).is_none_or(|id| Self::on_the_page(ctx, id))
    }

    /// `Esc` closes the find bar before the window that is open beside the note: when the keyboard was in the bar or
    /// elsewhere on the page, and in the reading view also when it was nowhere.
    fn escape_closes_the_find_bar(&mut self, ctx: &egui::Context) -> bool {
        let the_notes = self.vault.find.open
            && self.vault.view.shows_reading()
            && !self.under_a_modal(ctx)
            && !self.asks_for_something()
            && !egui::Popup::is_any_open(ctx)
            && self.last_focus.map_or(self.vault.view == ViewMode::Read, |id| Self::on_the_page(ctx, id));
        let closes = the_notes && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if closes {
            self.vault.find.close();
        }
        closes
    }

    /// `Esc` closes the window in front, as the Help says: a dialog that asks for something, then the Settings, the
    /// About and the Help. The flashcards' and the held dialog take their own, and so does an open list.
    fn escape_closes_the_window_in_front(&mut self, ctx: &egui::Context) -> bool {
        if self.under_a_modal(ctx)
            || self.palette.is_open()
            || self.flashcards.open
            || egui::Popup::is_any_open(ctx)
            || !ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            return false;
        }
        if self.dialog.is_some() {
            self.dialog = None;
        } else if self.chat.settings_open {
            self.chat.settings_open = false;
        } else if self.settings_open {
            self.settings_open = false;
        } else if self.about_open {
            self.about_open = false;
        } else {
            self.help_open = false;
        }
        true
    }

    /// Whether closing the app now would cut something the person or an agent started. An update waits for it to close
    /// the app, so each of these ends by itself or is on the screen to be closed: text and reviews that are not on
    /// disk (both are tried again by themselves), a dialog, a file dialog, an answer of the AI, a command of the
    /// control channel. An import or an export starts and ends within a frame.
    fn work_in_progress(&self) -> bool {
        self.vault.dirty
            || self.vault.reviews_waiting()
            || self.held.is_some()
            || self.dialog.is_some()
            || self.flashcards.open
            || self.chat.settings_open
            || self.chat.is_busy()
            || self.pickers.busy()
            || self.control.as_ref().is_some_and(crate::automation::control::Control::is_answering)
    }

    /// The update card for this frame (`show` is [`Updater::show_if`]), and what it asks for.
    pub(crate) fn update_step(&mut self, ctx: &egui::Context, show: impl FnOnce(&mut Updater, &egui::Context, bool) -> Action) {
        let can_close = !self.work_in_progress();
        match show(&mut self.updater, ctx, can_close) {
            Action::None => {}
            Action::OpenUrl(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            // The update is installed: close through the normal path, and the helper restarts us.
            Action::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    /// What `logic` does (a method of its own so the tests can run it without an `eframe::Frame`).
    pub(crate) fn run_logic(&mut self, ctx: &egui::Context) {
        // Anything done here shows up on the *next* frame, and egui only redraws when asked to
        // (a static window waits for input). Opening the vault or a picked folder therefore has to
        // wake the window, or the welcome page would stay on screen until the mouse moves.
        let mut wake = false;

        // Closing writes what is pending before anything else of this frame runs (and again after the page).
        self.close_seen = false;
        self.close_held_now = false;
        self.close_unsaved_now = false;
        if ctx.input(|input| input.viewport().close_requested()) {
            self.on_close_request(ctx);
            wake = true;
        }
        // The close was held: this frame's keys and text are dropped before the page draws (a click
        // or a scroll still comes from the pointer's state). The save may have put another program's
        // text in the editor (a conflict), and a key of this frame must not land in it; the key is
        // lost, what was typed before it is in the conflict copy.
        if self.close_held_now {
            ctx.input_mut(|input| input.events.clear());
        }
        // The held dialog is modal: `Esc` is its own.
        self.held_escape = self.held.is_some() && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        // Behind a card or a dialog the window's keys wait, and the review's; the palette has the keyboard while it is open.
        let covered = self.covered(ctx);
        let keys = !covered && !self.palette.is_open();

        if std::mem::take(&mut self.restore_pending)
            && let Some(path) = self.prefs.last_vault.clone()
        {
            self.open_vault(path);
            wake = true;
        }
        // The check at startup, only when the person did not turn it off in Settings (the manual
        // "Check for Updates…" stays). The decision is a function of its own because running it for
        // real starts a network request, which a test does not do.
        if wants_the_startup_update_check(&self.prefs) {
            self.updater.check_at_start(ctx);
        }
        self.updater.tick(ctx);

        for pick in self.pickers.take() {
            match pick {
                Pick::Folder(path) => self.open_vault(path),
                Pick::Document(path) => self.import_document(&path),
                Pick::Anki(path) => self.import_anki(&path),
                Pick::Save(path) => self.export_html(path),
                Pick::SavePdf(path) => self.export_pdf(path),
            }
            wake = true;
        }

        if keys && self.review.handle_keys(&mut self.vault, ctx) {
            wake = true;
        }

        // The vault folder as the OS sees it: collect the events, act when it is quiet again.
        if let Some(watcher) = &mut self.watcher
            && watcher.poll()
        {
            self.fs_change = Some(std::time::Instant::now());
        }
        if crate::watcher::Watcher::settled(self.fs_change) {
            let changed = self.watcher.as_mut().map(crate::watcher::Watcher::take).unwrap_or_default();
            self.fs_change = None;
            if !changed.is_empty() {
                self.react_to_disk(&changed);
                wake = true;
            }
        }
        if let Some(at) = self.fs_change {
            // The frame that acts on it, not one now, which would have nothing to do. A little later than the pause:
            // egui draws a bit before it is asked to.
            let pause = crate::watcher::SETTLE.saturating_sub(at.elapsed());
            ctx.request_repaint_after(pause + std::time::Duration::from_millis(50));
        }
        self.watch_the_tab(ctx, covered);
        if self.palette.is_open() && !self.under_a_modal(ctx) {
            // Its own key closes it, also beside the Help.
            if craft_palette::Palette::shortcut_pressed(ctx) {
                self.palette.toggle();
                wake = true;
            }
        } else if covered && self.escape_closes_the_find_bar(ctx) {
            wake = true;
        } else if covered {
            wake |= self.escape_closes_the_window_in_front(ctx);
        }
        // Find in the note being read: `Ctrl+F` opens the bar over the reading view (`Ctrl+Shift+F`
        // is the vault search). Nothing to scroll in the editor, so the key is ignored there.
        if ctx.input(|input| input.modifiers.command && !input.modifiers.shift && input.key_pressed(egui::Key::F))
            && (keys || self.reads_beside_a_window(ctx))
            && self.vault.view.shows_reading()
            && self.vault.active.is_some()
        {
            self.vault.find.open();
            wake = true;
        }
        if keys {
            let save_shortcut = ctx.input(|input| input.modifiers.command && input.key_pressed(egui::Key::S));
            if save_shortcut && self.vault.dirty {
                self.save();
            }
            // Back and forward: the mouse's side buttons and `Alt+←`/`Alt+→`, the same pair every
            // browser has. Only when a note is open.
            if self.vault.active.is_some() {
                match crate::history::requested(ctx) {
                    Some(crate::history::Direction::Back) => {
                        self.vault.go_back();
                        // The editor must not also move the caret with the same key press.
                        ctx.input_mut(|input| input.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft));
                        wake = true;
                    }
                    Some(crate::history::Direction::Forward) => {
                        self.vault.go_forward();
                        ctx.input_mut(|input| input.consume_key(egui::Modifiers::ALT, egui::Key::ArrowRight));
                        wake = true;
                    }
                    None => {}
                }
            }
            let search_shortcut = ctx.input(|input| input.modifiers.command && input.modifiers.shift && input.key_pressed(egui::Key::F));
            if search_shortcut && self.vault.root.is_some() {
                self.toggle_search();
                wake = true;
            }
            let outline_shortcut = ctx.input(|input| input.modifiers.command && input.modifiers.shift && input.key_pressed(egui::Key::O));
            if outline_shortcut && self.vault.root.is_some() {
                self.vault.outline_open = !self.vault.outline_open;
                self.remember();
                wake = true;
            }
            // Zoom of the reading view: `Ctrl+=`, `Ctrl+-` and `Ctrl+0` for the middle. Consumed before
            // the note sees the key, or the editor would insert the character.
            let zoom_step = ctx.input(|input| {
                if !input.modifiers.command {
                    return 0;
                }
                if input.key_pressed(egui::Key::Equals) || input.key_pressed(egui::Key::Plus) {
                    1
                } else if input.key_pressed(egui::Key::Minus) {
                    -1
                } else {
                    0
                }
            });
            if zoom_step != 0 {
                self.vault.zoom = (self.vault.zoom + 0.1 * zoom_step as f32).clamp(crate::prefs::ZOOM_MIN, crate::prefs::ZOOM_MAX);
                ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Equals));
                ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Minus));
                wake = true;
            }
            if ctx.input(|input| input.modifiers.command && input.key_pressed(egui::Key::Num0)) {
                self.vault.zoom = 1.0;
                wake = true;
            }
            // A note at random: the reader's "get me somewhere I have not been today".
            if ctx.input(|input| input.modifiers.command && input.key_pressed(egui::Key::R)) && self.vault.root.is_some() {
                self.open_random_note();
                wake = true;
            }
            // Flashcards from the note in front of the reader: the Ação-Artefato entry, same as the
            // menu and the tree's context menu.
            // Consumed before Ctrl+K below: egui matches Ctrl+K with Shift held too, and that is the palette.
            let flashcards_shortcut = ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::K));
            if flashcards_shortcut && self.vault.active.is_some() {
                self.start_flashcards();
                wake = true;
            }
            // The command palette: Ctrl+K opens it, and the same key closes it.
            if craft_palette::Palette::shortcut_pressed(ctx) {
                self.palette.toggle();
                wake = true;
            }
            // The flashcards dialog is drawn over everything and takes Escape for itself (it closes).
            let mut escape = ctx.input(|input| input.key_pressed(egui::Key::Escape)) && !self.flashcards.open;
            if escape && self.vault.find.open {
                // The find bar closes before anything else looks at Escape.
                self.vault.find.close();
                ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                escape = false;
                wake = true;
            }
            if escape && self.vault.search.open && !self.vault.search.query.is_empty() {
                // Escape clears the box first, closes the panel second: losing the query to a stray key
                // press is worse than one more key.
                self.vault.search.query.clear();
                self.vault.search.results.clear();
                self.vault.search.invalidate();
                wake = true;
            } else if escape && self.vault.search.open {
                self.vault.search.open = false;
                wake = true;
            }
        }
        self.vault.refresh_search();
        self.vault.away = ctx.input(|input| !input.focused || input.viewport().minimized == Some(true));
        // Not behind the held dialog: "Try again" is what writes, so the text the person sees, copies
        // and decides about stays the one in the editor (an autosave could make a conflict copy and
        // put another program's text there).
        if self.held.is_none() && self.vault.autosave() {
            // The autosave's own write comes back through the watcher; it is not news from outside.
            self.note_own_write();
            wake = true;
        }
        if self.held.is_none() && self.vault.retry_reviews() {
            wake = true;
        }
        self.chat.poll();
        // The divider and the panes are the user's; remember them once the hand lets go, not on
        // every frame of a drag (the settings file would be rewritten sixty times a second).
        let dragging = ctx.input(|input| input.pointer.primary_down());
        if !dragging && (self.vault.split != self.prefs.split || self.vault.view != self.prefs.view || self.vault.tags_open != self.prefs.tags_open) {
            self.remember();
        }
        self.qa_capture(ctx);
        self.schedule_autosave(ctx);
        if wake {
            ctx.request_repaint();
        }
    }

    /// What `ui` draws: the top bar, the page and the windows over it.
    pub(crate) fn show(&mut self, ui: &mut egui::Ui) {
        // The control channel (`--control PORT`): answer what the agent asked, with the vault's state.
        self.pump_control(ui.ctx());
        match self.frame.clone() {
            craft_window::Frame::App(layout) => self.header_bar(ui, &layout),
            // The desktop draws the frame; the menus still need a strip inside the window.
            craft_window::Frame::Desktop => {
                egui::Panel::top("menu_bar").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        self.menus(ui);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.shell_buttons(ui));
                    });
                });
            }
        }

        self.page(ui);
        self.keep_the_keyboard_in_front(ui.ctx());

        if self.about_open {
            self.about(ui);
        }
        if self.settings_open {
            self.settings(ui);
        }
        self.dialogs(ui);
        let _ = self.chat.settings(ui);
        self.flashcards.dialog(ui, &mut self.vault, &self.chat);
        self.connections(ui);
        self.diagnostics(ui);
        self.calendar(ui);
        self.help(ui);
        self.palette(ui.ctx());
        self.keep_the_tab_in_front(ui.ctx());

        // The update prompt and its progress, drawn last so it sits above the window's content.
        self.update_step(ui.ctx(), Updater::show_if);
        // The page and the windows above may have edited the note in this frame (the last keystroke, a
        // task ticked in the reading view, the chat's insert): a close request of this frame is looked
        // at again now, and the autosave's frame is asked for after them.
        if ui.input(|input| input.viewport().close_requested()) {
            self.on_close_request(ui.ctx());
        }
        // Drawn after the update card and the palette, in the foreground: nothing covers it.
        // The keyboard back to where it was before the held dialog, one frame after the dialog went:
        // asked for after the page, in a frame whose page is no longer behind the modal, or egui
        // takes the focus away again from a widget it still counts as covered.
        if self.held.is_none()
            && let Some(id) = self.refocus.take()
        {
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        self.held_dialog(ui, self.held_escape);
        // What closed in this frame gives the keyboard back in the next one (under a modal, when the modal goes).
        let closed = self.under.iter().zip(self.layers()).any(|(under, open)| under.is_some() && !open);
        if self.refocus.is_some() || (closed && !self.under_a_modal(ui.ctx())) {
            ui.ctx().request_repaint();
        }
        self.last_focus = ui.memory(|memory| memory.focused());
        self.schedule_autosave(ui.ctx());
    }
}

/// One window button of the app-drawn header bar.
fn window_button(ui: &mut egui::Ui, button: craft_window::Button) {
    let (label, tooltip) = match button {
        craft_window::Button::Minimize => ("-", tl!("Minimize")),
        craft_window::Button::Maximize => ("[]", tl!("Maximize")),
        craft_window::Button::Close => ("x", tl!("Close")),
    };
    if ui.button(label).on_hover_text(tooltip).clicked() {
        let command = match button {
            craft_window::Button::Minimize => egui::ViewportCommand::Minimized(true),
            craft_window::Button::Maximize => {
                let maximized = ui.input(|i| i.viewport().maximized).unwrap_or(false);
                egui::ViewportCommand::Maximized(!maximized)
            }
            craft_window::Button::Close => egui::ViewportCommand::Close,
        };
        ui.ctx().send_viewport_cmd(command);
    }
}

/// What an export's status line adds when files the note shows were left out because they are
/// outside the vault or in a hidden folder: `None` when none were.
pub(crate) fn left_out_status(skipped: usize) -> Option<String> {
    (skipped > 0).then(|| {
        i18n::trn(
            skipped as u64,
            "{n} file outside the vault or in a hidden folder was left out",
            "{n} files outside the vault or in a hidden folder were left out",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_export_status_says_how_many_files_were_left_out() {
        crate::i18n::set_language("en");
        assert_eq!(left_out_status(0), None, "nothing left out, nothing said");
        assert_eq!(left_out_status(1).as_deref(), Some("1 file outside the vault or in a hidden folder was left out"));
        assert_eq!(left_out_status(3).as_deref(), Some("3 files outside the vault or in a hidden folder were left out"));
        crate::i18n::set_language("pt-br");
        assert_eq!(left_out_status(1).as_deref(), Some("1 arquivo fora do cofre ou em pasta oculta ficou de fora"));
        assert_eq!(left_out_status(2).as_deref(), Some("2 arquivos fora do cofre ou em pasta oculta ficaram de fora"));
        crate::i18n::set_language(crate::i18n::AUTO);
    }

    #[test]
    fn a_random_note_is_never_the_one_already_open() {
        // Every seed, on a vault of three: the note in front is skipped, and the pick stays in range.
        for seed in 0..300u64 {
            let pick = random_pick(3, Some(1), seed);
            assert!(pick < 3, "seed {seed} left the vault");
            assert_ne!(pick, 1, "seed {seed} picked the note already open");
        }
        assert_eq!(random_pick(1, Some(0), 7), 0, "one note: it is the only answer");
        assert_eq!(random_pick(0, None, 7), 0, "no notes: nothing to break");
        assert_eq!(random_pick(3, None, 7), 1, "no note open: any of them by the seed");
    }
}
