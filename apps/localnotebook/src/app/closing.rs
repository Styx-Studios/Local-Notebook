//! Leaving with nothing lost: the close request (and a vault switch) writes what is pending first,
//! and stops to say so when the note could not be written or when its text went somewhere else.
//!
//! A close comes in as one request whatever asked for it: the window's X, `Alt+F4`, the taskbar,
//! File > Exit and the palette's Exit (both send egui's `Close`, which comes back as this same
//! request), an agent's `file.exit`, the updater closing to install. The request is looked at in the
//! frame's logic (the only call while the window is minimized) and again after the page is drawn,
//! because the editor applies the frame's last keystroke - and the reading view its ticked task - only
//! then. eframe reads `CancelClose` from the whole frame's output, so either call can hold the close.
//!
//! When the first look holds the close, the frame's input is dropped before the page draws: the save
//! may just have put another program's text in the editor (a conflict), and a key of this frame must
//! not land in it. That key is lost; the text typed before it is in the conflict copy.
//!
//! The dialog is modal: the page behind it takes no click (egui's modal layer) and no key (the editor
//! loses the focus to the dialog's safe button, the window's shortcuts wait, and `Esc` is the dialog's).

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

/// What comes after a notice is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum After {
    /// The window closes ("Close", the default) or stays ("Stay open").
    Close,
    /// Nothing: the notice only tells ("OK").
    Nothing,
}

/// Where the text went when it was not the note itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notice {
    pub title: String,
    pub text: String,
}

/// Why the held dialog is on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Held {
    /// The note could not be written (read-only, disk full, folder gone): `then` waits for it.
    Unsaved { reason: String, then: Pending },
    /// The save put the text somewhere else - a conflict copy, a note written back - and the window
    /// says so once.
    Moved { notice: Notice, after: After },
}

impl LocalApp {
    /// Puts `held` on screen, with the keyboard going to its safe button on the next draw. What
    /// would take the dialog's keys from the whole window closes: the palette (it reads `Enter` and
    /// the arrows wherever the focus is; it is not drawn while a dialog is up) and the editor's
    /// `[[`/`/` popups (which also leave the keys alone while another widget has the focus).
    pub(super) fn set_held(&mut self, held: Held) {
        self.held = Some(held);
        self.held_focused = false;
        self.palette.close();
        self.vault.completion = None;
        self.vault.slash = None;
    }

    /// The dialog goes and the window stays: the keyboard goes back where it was before the dialog,
    /// on the next frame (see `show`).
    fn dismiss(&mut self) {
        self.held = None;
        self.refocus = self.held_return.take();
    }

    /// The dialog goes and something else follows (the window closes, another vault opens, another
    /// dialog): nothing to give the keyboard back to.
    fn leave(&mut self) {
        self.held = None;
        self.held_return = None;
    }

    /// A close request: write what is pending; hold the close when that failed or when the text went
    /// somewhere the person has to be told about.
    pub(super) fn on_close_request(&mut self, ctx: &egui::Context) {
        let again = self.close_seen;
        self.close_seen = true;
        // The second look of the same frame has something to do only when the first let the close
        // through after writing, and the page has edited the note since.
        if again && (self.close_held_now || self.close_unsaved_now || !self.vault.dirty) {
            return;
        }
        if !again {
            self.remember();
        }
        if std::mem::take(&mut self.close_without_saving) {
            self.close_unsaved_now = true;
            return;
        }
        match self.write_pending() {
            Ok(None) => {}
            Ok(Some(notice)) => self.hold(ctx, Held::Moved { notice, after: After::Close }),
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
        self.set_held(held);
    }

    /// Writes what the window holds that the disk does not have yet: the open note's text (by the same
    /// rules as any save) and the review schedule. `Ok(Some(..))` says where the text went when it was
    /// not the note itself; `Err` says why the note could not be written.
    pub(super) fn write_pending(&mut self) -> Result<Option<Notice>, String> {
        if self.vault.srs_dirty {
            // Not true that nothing is lost here: a schedule that cannot be written leaves its reason
            // on the status line, and a window that is closing takes that line with it - the reviews
            // since the last write that worked are gone with nobody told. Holding the close for it is
            // in the backlog; today it does not hold.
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
                    Saved::Conflict(copy) => Some(Notice {
                        title: tl!("Your text was saved in a conflict copy").to_string(),
                        text: tl!("The note changed on disk while it was open. Your text was saved as {name}, beside it.")
                            .replace("{name}", &file_name(&copy)),
                    }),
                    Saved::Recreated(note) => Some(Notice {
                        title: tl!("The note was written again").to_string(),
                        text: tl!("The note had been deleted or moved on disk. Your text was written again as {name}.")
                            .replace("{name}", &file_name(&note)),
                    }),
                })
            }
            Err(error) => {
                let reason = format!("{}: {error}", tl!("could not save the note"));
                self.vault.message = Some(reason.clone());
                Err(reason)
            }
        }
    }

    /// The held dialog, when one is up. `escape` is the `Esc` the frame's logic took for it.
    pub(super) fn held_dialog(&mut self, ui: &mut egui::Ui, escape: bool) {
        let Some(held) = self.held.clone() else { return };
        match held {
            Held::Unsaved { reason, then } => self.unsaved_dialog(ui, &reason, then, escape),
            Held::Moved { notice, after } => self.moved_dialog(ui, &notice, after, escape),
        }
    }

    /// Gives the keyboard to `button` the first time the dialog is drawn: the note behind loses it,
    /// and gets it back when the dialog is dismissed.
    fn take_focus(&mut self, ui: &egui::Ui, button: &egui::Response) {
        if !self.held_focused {
            if self.held_return.is_none() {
                self.held_return = ui.memory(|memory| memory.focused());
            }
            button.request_focus();
            self.held_focused = true;
        }
    }

    /// The note could not be written: why, and the ways out - try again (and go on if it works), copy
    /// the whole note to the clipboard, give the text up and go on, or cancel. "Try again" has the
    /// focus; `Esc`, "Cancel" and a click outside keep the window as it is.
    fn unsaved_dialog(&mut self, ui: &mut egui::Ui, reason: &str, then: Pending, escape: bool) {
        let (mut retry, mut copy, mut discard, mut cancel) = (false, false, false, false);
        let title = tl!("The note could not be saved");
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
        let modal = egui::Modal::new(egui::Id::unique(DIALOG)).show(ui.ctx(), |ui| {
            ui.set_max_width(420.0);
            ui.label(egui::RichText::new(title).strong().size(16.0));
            ui.add_space(6.0);
            ui.label(explanation);
            ui.add_space(4.0);
            ui.label(egui::RichText::new(reason).small().weak());
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let again = ui.button(tl!("Try again"));
                self.take_focus(ui, &again);
                retry = again.clicked();
                copy = ui.button(tl!("Copy the whole note")).clicked();
                discard = ui.button(give_up).clicked();
                cancel = ui.button(tl!("Cancel")).clicked();
            });
        });
        name_the_dialog(&modal.response, title);
        if copy {
            ui.ctx().copy_text(self.vault.buffer.clone());
            self.vault.message = Some(tl!("the whole note was copied to the clipboard").to_string());
        }
        if retry {
            self.leave();
            match then {
                Pending::Close => match self.write_pending() {
                    Ok(Some(notice)) => self.set_held(Held::Moved { notice, after: After::Close }),
                    Ok(None) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                    Err(reason) => self.set_held(Held::Unsaved { reason, then: Pending::Close }),
                },
                // The switch writes first and holds again, or says where the text went, by itself.
                Pending::OpenVault(path) => self.open_vault(path),
            }
        } else if discard {
            self.leave();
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
        } else if cancel || escape || modal.backdrop_response.clicked() {
            self.dismiss();
        }
    }

    /// Where the text went. After a close: "Close" (the focus: `Enter` closes, as the person had asked)
    /// or "Stay open"; after a vault switch: "OK". `Esc` and a click outside dismiss. The state is clean
    /// either way: the next close goes straight through.
    fn moved_dialog(&mut self, ui: &mut egui::Ui, notice: &Notice, after: After, escape: bool) {
        let (mut close, mut stay) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique(DIALOG)).show(ui.ctx(), |ui| {
            ui.set_max_width(420.0);
            ui.label(egui::RichText::new(&notice.title).strong().size(16.0));
            ui.add_space(6.0);
            ui.label(&notice.text);
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| match after {
                After::Close => {
                    let button = ui.button(tl!("Close"));
                    self.take_focus(ui, &button);
                    close = button.clicked();
                    stay = ui.button(tl!("Stay open")).clicked();
                }
                After::Nothing => {
                    let button = ui.button(tl!("OK"));
                    self.take_focus(ui, &button);
                    stay = button.clicked();
                }
            });
        });
        name_the_dialog(&modal.response, &notice.title);
        if close {
            self.leave();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        } else if stay || escape || modal.backdrop_response.clicked() {
            self.dismiss();
        }
    }
}

/// The dialog's title is its name for a screen reader (the modal itself has no title bar).
fn name_the_dialog(response: &egui::Response, title: &str) {
    response.ctx.accesskit_node_builder(egui::Id::unique(DIALOG), |node| node.set_label(title));
}

/// The modal's id: its area, and the dialog node a screen reader announces.
const DIALOG: &str = "held-dialog";

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default()
}
