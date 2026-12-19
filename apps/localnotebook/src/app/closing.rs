//! Leaving with nothing lost: the close request (and a vault switch) writes what is pending first,
//! and stops to say so when the note could not be written or when its text went somewhere else.
//!
//! A close comes in as one request whatever asked for it: the window's X, `Alt+F4`, the taskbar,
//! File > Exit and the palette's Exit (both send egui's `Close`, which comes back as this same
//! request), an agent's `file.exit`, the updater closing to install. The request is looked at in the
//! frame's logic (the only call while the window is minimized) and again after the page is drawn,
//! because the editor applies the frame's last keystroke - and the reading view its ticked task - only
//! then. eframe reads `CancelClose` from the whole frame's output, so either call can hold the close.

use std::path::PathBuf;

use super::LocalApp;
use crate::tl;
use crate::vault_state::Saved;

/// What waits for the note to be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pending {
    /// The window closing.
    Close,
    /// Another vault opening (the one the person picked).
    OpenVault(PathBuf),
}

/// Why the held dialog is on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Held {
    /// The note could not be written (read-only, disk full, folder gone): `then` waits for it.
    Unsaved { reason: String, then: Pending },
    /// The close's save put the text somewhere else - a conflict copy, a note written back -
    /// and the window stops once to say where before it closes.
    Moved { notice: String },
}

impl LocalApp {
    /// A close request: write what is pending; hold the close when that failed or when the text went
    /// somewhere the person has to be told about.
    pub(super) fn on_close_request(&mut self, ctx: &egui::Context) {
        let again = self.close_seen;
        self.close_seen = true;
        // The second look of the same frame has something to do only when the first let the close
        // through and the page has edited the note since.
        if again && (self.close_held_now || !self.vault.dirty) {
            return;
        }
        if !again {
            self.remember();
        }
        if self.close_without_saving {
            return;
        }
        match self.write_pending() {
            Ok(None) => {}
            Ok(Some(notice)) => self.hold(ctx, Held::Moved { notice }),
            Err(reason) => self.hold(ctx, Held::Unsaved { reason, then: Pending::Close }),
        }
    }

    /// Keeps the window open with `held` on screen. A window closed from the taskbar while minimized
    /// comes back, or the dialog would wait where nobody sees it.
    fn hold(&mut self, ctx: &egui::Context, held: Held) {
        self.close_held_now = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.held = Some(held);
    }

    /// Writes what the window holds that the disk does not have yet: the open note's text (by the same
    /// rules as any save) and the review schedule. `Ok(Some(..))` says where the text went when it was
    /// not the note itself; `Err` says why the note could not be written.
    pub(super) fn write_pending(&mut self) -> Result<Option<String>, String> {
        if self.vault.srs_dirty {
            // A schedule that cannot be written has already said so in the status line; it holds no
            // typed text, so it does not hold the window.
            self.vault.save_srs();
        }
        if !self.vault.dirty {
            return Ok(None);
        }
        match self.vault.save() {
            Ok(saved) => {
                self.note_own_write();
                Ok(match saved {
                    Saved::Written => None,
                    Saved::Conflict(copy) => Some(
                        tl!("The note changed on disk while it was open. Your text was saved as {name}, beside it.")
                            .replace("{name}", &file_name(&copy)),
                    ),
                    Saved::Recreated(note) => Some(
                        tl!("The note had been deleted or moved on disk. Your text was written again as {name}.")
                            .replace("{name}", &file_name(&note)),
                    ),
                })
            }
            Err(error) => {
                let reason = format!("{}: {error}", tl!("could not save the note"));
                self.vault.message = Some(reason.clone());
                Err(reason)
            }
        }
    }

    /// The held dialog. `Esc` closes it only when nothing drawn before it used the key (the search
    /// box, the `/` popup, the palette that was open at the start of the frame).
    pub(super) fn held_dialog(&mut self, ui: &mut egui::Ui, palette_was_open: bool) {
        let Some(held) = self.held.clone() else { return };
        let escape = !palette_was_open && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        match held {
            Held::Unsaved { reason, then } => self.unsaved_dialog(ui, &reason, then, escape),
            Held::Moved { notice } => self.moved_dialog(ui, &notice, escape),
        }
    }

    /// The note could not be written: why, and the ways out - try again (and go on if it works), copy
    /// the whole note to the clipboard, or give the text up and go on. Its X and `Esc` stay.
    fn unsaved_dialog(&mut self, ui: &mut egui::Ui, reason: &str, then: Pending, escape: bool) {
        let mut open = true;
        let (mut retry, mut copy, mut discard) = (false, false, false);
        let (explanation, give_up) = match &then {
            Pending::Close => (
                tl!("The window stayed open so your text is not lost. Try again, copy the whole note somewhere safe, or close without saving."),
                tl!("Close without saving"),
            ),
            Pending::OpenVault(_) => (
                tl!(
                    "The other vault was not opened so your text is not lost. Try again, copy the whole note somewhere safe, or discard the changes and open the vault."
                ),
                tl!("Discard the changes and open the vault"),
            ),
        };
        egui::Window::new(tl!("The note could not be saved"))
            .open(&mut open)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ui.ctx(), |ui| {
                ui.set_max_width(420.0);
                ui.label(explanation);
                ui.add_space(4.0);
                ui.label(egui::RichText::new(reason).small().weak());
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    retry = ui.button(tl!("Try again")).clicked();
                    copy = ui.button(tl!("Copy the whole note")).clicked();
                    discard = ui.button(give_up).clicked();
                });
            });
        if copy {
            ui.ctx().copy_text(self.vault.buffer.clone());
            self.vault.message = Some(tl!("the whole note was copied to the clipboard").to_string());
        }
        if retry {
            match self.write_pending() {
                Ok(notice) => {
                    self.held = None;
                    self.go_on(ui.ctx(), then, notice);
                }
                Err(reason) => self.held = Some(Held::Unsaved { reason, then }),
            }
        } else if discard {
            self.held = None;
            match then {
                Pending::Close => {
                    self.close_without_saving = true;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Pending::OpenVault(path) => {
                    self.vault.discard_changes();
                    self.open_vault(path);
                }
            }
        } else if !open || escape {
            self.held = None;
        }
    }

    /// What waited, now that the note is written. A close whose text went somewhere else says where
    /// first; a vault switch has said it on the status line.
    fn go_on(&mut self, ctx: &egui::Context, then: Pending, notice: Option<String>) {
        match (then, notice) {
            (Pending::Close, Some(notice)) => self.held = Some(Held::Moved { notice }),
            (Pending::Close, None) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            (Pending::OpenVault(path), _) => self.open_vault(path),
        }
    }

    /// Where the text went, said once before the window closes. "Close" closes; "Stay open", the X
    /// and `Esc` keep the window. The state is clean either way: the next close goes straight through.
    fn moved_dialog(&mut self, ui: &mut egui::Ui, notice: &str, escape: bool) {
        let mut open = true;
        let (mut close, mut stay) = (false, false);
        egui::Window::new(tl!("Your text was saved elsewhere"))
            .open(&mut open)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ui.ctx(), |ui| {
                ui.set_max_width(420.0);
                ui.label(notice);
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    let button = ui.button(tl!("Close"));
                    // The default: Enter closes, as the person had asked.
                    if !button.has_focus() && ui.memory(|memory| memory.focused().is_none()) {
                        button.request_focus();
                    }
                    close = button.clicked();
                    stay = ui.button(tl!("Stay open")).clicked();
                });
            });
        if close {
            self.held = None;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        } else if stay || !open || escape {
            self.held = None;
        }
    }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default()
}
