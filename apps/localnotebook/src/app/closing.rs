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

/// What could not be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Work {
    /// The text of the open note.
    Note,
    /// The cards graded or parked since the schedule was last written.
    Reviews,
}

/// What waits for the note (or the reviews) to be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pending {
    /// The window closing.
    Close,
    /// Another vault opening (the one the person picked).
    OpenVault(PathBuf),
    /// Nothing: Windows was ending the session and gave it up, and the window stays.
    Stay,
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
    /// `work` could not be written (read-only, disk full, folder gone): `then` waits for it.
    Unsaved { work: Work, reason: String, then: Pending },
    /// The save put the text somewhere else - a conflict copy, a note written back - and the window
    /// says so once.
    Moved { notice: Notice, after: After },
}

/// Why something the window holds is not on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unwritten {
    pub work: Work,
    pub reason: String,
}

impl Unwritten {
    /// The dialog that says so, with `then` waiting for it.
    pub fn held(self, then: Pending) -> Held {
        Held::Unsaved { work: self.work, reason: self.reason, then }
    }
}

/// What the end of the Windows session left to say, should the session go on after all.
#[derive(Default)]
pub(crate) struct SessionEnd {
    /// The settings had their one try.
    tried_the_settings: bool,
    /// Where the text went, or what could not be written.
    to_say: Option<Held>,
}

impl LocalApp {
    /// Windows asks whether the session may end (`Query`), ends it (`Ending`), or gives it up (`Cancelled`), and may kill
    /// the process as soon as `Ending` is handled. The open note and the reviews are written by the rules of any other
    /// save (a note changed on disk leaves the text in a conflict copy, a deleted one is written again), then the
    /// settings. Nothing is asked and no close is held: nobody would answer. What there is to say waits for `Cancelled`.
    ///
    /// Windows gives about 5 seconds for all of it. The waits here are short: a file that another program holds is tried
    /// for less than half a second at each write, and the settings get one try for the whole of it, which waits for no
    /// other window.
    pub(crate) fn before_the_session_ends(&mut self, phase: eframe::SessionEndPhase) {
        if phase == eframe::SessionEndPhase::Cancelled {
            let ended = std::mem::take(&mut self.session_end);
            // A dialog about the same failure is already up, and its buttons still do what they say.
            let said = matches!((&self.held, &ended.to_say), (Some(Held::Unsaved { .. }), Some(Held::Unsaved { .. })));
            if let Some(held) = ended.to_say
                && !said
            {
                self.set_held(held);
            }
            self.egui.request_repaint();
            return;
        }
        // "Close without saving" was the person's choice, and the close is on its way.
        if !self.close_without_saving {
            match self.write_pending() {
                Ok(Some(notice)) => self.session_end.to_say = Some(Held::Moved { notice, after: After::Nothing }),
                // It worked this time; where the text went before is still news.
                Ok(None) => {
                    if matches!(self.session_end.to_say, Some(Held::Unsaved { .. })) {
                        self.session_end.to_say = None;
                    }
                }
                Err(unwritten) => {
                    log::warn!("the session is ending and something could not be saved: {}", unwritten.reason);
                    if self.session_end.to_say.is_none() {
                        self.session_end.to_say = Some(unwritten.held(Pending::Stay));
                    }
                }
            }
        }
        if !std::mem::replace(&mut self.session_end.tried_the_settings, true) {
            self.remember_at_once();
        }
    }

    /// An agent's `file.exit`: the window closes, or the answer says what keeps it open (and the dialog tells the
    /// person, as it does for any other close).
    pub(crate) fn exit_for_an_agent(&mut self, ctx: &egui::Context) -> Result<(), String> {
        const WAITS: &str = "the window did not close: it is waiting for the person to answer a dialog";
        if self.held.is_some() {
            return Err(WAITS.into());
        }
        match self.write_pending() {
            Ok(None) => {
                self.run_command(ctx, "file.exit");
                Ok(())
            }
            Ok(Some(notice)) => {
                let answer = format!("{WAITS}. {}", notice.text);
                self.hold(ctx, Held::Moved { notice, after: After::Close });
                Err(answer)
            }
            Err(unwritten) => {
                let answer = format!("{WAITS}. {}", unwritten.reason);
                self.hold(ctx, unwritten.held(Pending::Close));
                Err(answer)
            }
        }
    }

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
            Err(unwritten) => self.hold(ctx, unwritten.held(Pending::Close)),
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
    /// not the note itself; `Err` says what could not be written, and why. Both are always tried; with
    /// two things to say, the note's comes first, and the reviews are still there for the next call.
    pub(super) fn write_pending(&mut self) -> Result<Option<Notice>, Unwritten> {
        if self.vault.srs_dirty {
            self.vault.save_srs();
        }
        let moved = self.write_the_note().map_err(|reason| Unwritten { work: Work::Note, reason })?;
        match self.vault.unsaved_reviews() {
            Some(reason) if moved.is_none() => Err(Unwritten { work: Work::Reviews, reason }),
            _ => Ok(moved),
        }
    }

    /// The note's half of [`Self::write_pending`].
    fn write_the_note(&mut self) -> Result<Option<Notice>, String> {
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
            Held::Unsaved { work, reason, then } => self.unsaved_dialog(ui, work, &reason, then, escape),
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

    /// The note (or the reviews) could not be written: why, and the ways out - try again (and go on if it works), copy
    /// the whole note to the clipboard, give the work up and go on, or cancel. "Try again" has the
    /// focus; `Esc`, "Cancel" and a click outside keep the window as it is.
    fn unsaved_dialog(&mut self, ui: &mut egui::Ui, work: Work, reason: &str, then: Pending, escape: bool) {
        let (mut retry, mut copy, mut discard, mut cancel) = (false, false, false, false);
        let title = match work {
            Work::Note => tl!("The note could not be saved"),
            Work::Reviews => tl!("The review schedule could not be saved"),
        };
        let (explanation, give_up) = match (work, &then) {
            (Work::Reviews, Pending::Close) => (
                tl!("The window stayed open so your last reviews are not lost. Try again, or close without saving them."),
                tl!("Close without saving"),
            ),
            (Work::Reviews, Pending::OpenVault(_)) => (
                tl!("The other vault was not opened so your last reviews are not lost. Try again, or discard them and open the vault."),
                tl!("Discard the reviews and open the vault"),
            ),
            (Work::Reviews, Pending::Stay) => (tl!("Your last reviews are only in this window. Try again."), ""),
            (Work::Note, Pending::Stay) => (tl!("Your text is only in this window. Try again, or copy the whole note somewhere safe."), ""),
            (Work::Note, Pending::Close) => (
                tl!("The window stayed open so your text is not lost. Try again, copy the whole note somewhere safe, or close without saving."),
                tl!("Close without saving"),
            ),
            (Work::Note, Pending::OpenVault(_)) => (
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
                copy = work == Work::Note && ui.button(tl!("Copy the whole note")).clicked();
                discard = then != Pending::Stay && ui.button(give_up).clicked();
                cancel = ui.button(tl!("Cancel")).clicked();
            });
        });
        name_the_dialog(&modal.response, title);
        if copy {
            ui.ctx().copy_text(self.vault.buffer.clone());
            self.vault.message = Some(tl!("the whole note was copied to the clipboard").to_string());
        }
        if retry {
            match then {
                Pending::Close => {
                    self.leave();
                    match self.write_pending() {
                        Ok(Some(notice)) => self.set_held(Held::Moved { notice, after: After::Close }),
                        Ok(None) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(unwritten) => self.set_held(unwritten.held(Pending::Close)),
                    }
                }
                // The window stays either way, so the keyboard goes back to where it was.
                Pending::Stay => match self.write_pending() {
                    Ok(Some(notice)) => self.set_held(Held::Moved { notice, after: After::Nothing }),
                    Ok(None) => self.dismiss(),
                    Err(unwritten) => self.set_held(unwritten.held(Pending::Stay)),
                },
                // The switch writes first and holds again, or says where the text went, by itself.
                Pending::OpenVault(path) => {
                    self.leave();
                    self.open_vault(path);
                }
            }
        } else if discard {
            self.leave();
            match (then, self.vault.unsaved_reviews()) {
                (Pending::Stay, _) => {}
                // The person gave the text up, not the reviews: they were never told about those. The text stays until
                // the window closes, or "Cancel" would find it gone.
                (Pending::Close, Some(reason)) if work == Work::Note => {
                    self.set_held(Held::Unsaved { work: Work::Reviews, reason, then: Pending::Close });
                }
                (Pending::Close, _) => {
                    self.close_without_saving = true;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
                (Pending::OpenVault(path), _) => {
                    match work {
                        Work::Note => self.vault.discard_changes(),
                        Work::Reviews => self.vault.discard_reviews(),
                    }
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
