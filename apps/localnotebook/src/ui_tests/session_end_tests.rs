//! The end of the Windows session, the reviews that could not be written, and an agent's `file.exit`: what the window
//! holds is on disk, or the person is told.

use eframe::SessionEndPhase::{Cancelled, Ending, Query};
use egui::accesskit::Role;

use super::*;
use crate::app::LocalApp;
use crate::vault_state::ViewMode;

const CARD: &str = "# Nota\n\n> [!card]- Pergunta?\n> Resposta.\n";

fn app(harness: &mut Shell) -> &mut LocalApp {
    harness.state_mut().as_mut().expect("built")
}

fn type_in(harness: &mut Shell, text: &str) {
    let vault = &mut app(harness).vault;
    vault.buffer.push_str(text);
    vault.touch();
}

fn read(note: &Path) -> String {
    std::fs::read_to_string(note).expect("the note")
}

/// The files of the vault's root, by name.
fn notes(vault: &Scratch) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(&vault.0)
        .expect("the vault")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".md"))
        .collect();
    names.sort();
    names
}

fn dialog(harness: &Shell) -> Option<String> {
    harness.query_by_role(Role::Dialog).and_then(|dialog| dialog.accesskit_node().label())
}

/// `srs.json` that cannot be written: a folder has its name.
fn block_the_schedule(vault: &Scratch) -> PathBuf {
    let file = vault.0.join(".openobsidian/srs.json");
    std::fs::remove_file(&file).expect("the schedule was there");
    std::fs::create_dir(&file).expect("a folder where the schedule was");
    file
}

/// Grades the vault's only card.
fn grade(harness: &mut Shell) -> bool {
    let vault = &mut app(harness).vault;
    let id = vault.srs.cards.keys().next().expect("a card").clone();
    vault.grade_card(&id, localnotebook_review::Grade::Good)
}

/// The text is on disk after `Query`, what was typed since after `Ending`, and an `Ending` alone is enough. Nothing is
/// asked, and no close is held.
#[test]
fn the_end_of_the_session_writes_the_open_note() {
    let vault = Scratch::new("session-writes", &[("Nota.md", "# Nota\n")]);
    let note = vault.0.join("Nota.md");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    type_in(&mut harness, "um");
    app(&mut harness).before_the_session_ends(Query);
    assert_eq!(read(&note), "# Nota\num");
    type_in(&mut harness, " dois");
    app(&mut harness).before_the_session_ends(Ending);
    assert_eq!(read(&note), "# Nota\num dois");
    type_in(&mut harness, " três");
    app(&mut harness).before_the_session_ends(Ending);
    assert_eq!(read(&note), "# Nota\num dois três");
    assert!(app(&mut harness).held.is_none());
    harness.step();
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));

    app(&mut harness).before_the_session_ends(Cancelled);
    harness.run();
    assert_eq!(dialog(&harness), None, "nothing to say");
    assert_eq!(notes(&vault), ["Nota.md"]);
}

/// Another program changed the note: its version stays, the text goes to one conflict copy, and the person hears about
/// it only if the session goes on.
#[test]
fn the_end_of_the_session_keeps_both_texts_of_a_conflict() {
    let vault = Scratch::new("session-conflict", &[("Nota.md", "# Nota\n")]);
    let note = vault.0.join("Nota.md");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    type_in(&mut harness, "meu");
    std::fs::write(&note, "# de fora\n").expect("another program");
    for phase in [Query, Query, Ending] {
        app(&mut harness).before_the_session_ends(phase);
        assert!(app(&mut harness).held.is_none(), "{phase:?} asked something");
    }
    assert_eq!(read(&note), "# de fora\n");
    let kept: Vec<String> = notes(&vault).into_iter().filter(|name| name.contains("conflict")).collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(read(&vault.0.join(&kept[0])), "# Nota\nmeu");

    app(&mut harness).before_the_session_ends(Cancelled);
    settle(&mut harness);
    assert_eq!(dialog(&harness).as_deref(), Some("Your text was saved in a conflict copy"));
    assert!(harness.query_all_by_label_contains(&kept[0]).next().is_some(), "the dialog names the copy");
    harness.get_by_label("OK").click();
    settle(&mut harness);
    assert_eq!(dialog(&harness), None);
    app(&mut harness).before_the_session_ends(Cancelled);
    settle(&mut harness);
    assert_eq!(dialog(&harness), None, "said twice");
}

#[test]
fn the_end_of_the_session_writes_a_deleted_note_again() {
    let vault = Scratch::new("session-deleted", &[("Nota.md", "# Nota\n")]);
    let note = vault.0.join("Nota.md");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    type_in(&mut harness, "meu");
    std::fs::remove_file(&note).expect("deleted outside");
    app(&mut harness).before_the_session_ends(Query);
    app(&mut harness).before_the_session_ends(Ending);
    assert_eq!(read(&note), "# Nota\nmeu");
    app(&mut harness).before_the_session_ends(Cancelled);
    settle(&mut harness);
    assert_eq!(dialog(&harness).as_deref(), Some("The note was written again"));
}

/// A note that could not be written: no dialog while the session ends; when it goes on after all, the person is told,
/// and "Try again" writes the note and leaves the window open.
#[test]
fn a_note_the_end_of_the_session_could_not_write_is_told_when_the_session_goes_on() {
    let vault = Scratch::new("session-unwritable", &[("Nota.md", "# Nota\n")]);
    let note = vault.0.join("Nota.md");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    type_in(&mut harness, "meu");
    make_unwritable(&note);
    for phase in [Query, Ending] {
        app(&mut harness).before_the_session_ends(phase);
        assert!(app(&mut harness).held.is_none(), "{phase:?} asked something");
    }
    app(&mut harness).before_the_session_ends(Cancelled);
    settle(&mut harness);
    assert_eq!(dialog(&harness).as_deref(), Some("The note could not be saved"));
    harness.get_by_label("Copy the whole note");
    assert!(harness.query_by_label("Close without saving").is_none(), "nobody asked to close");

    std::fs::remove_dir(&note).expect("the cause goes away");
    std::fs::write(&note, "# Nota\n").expect("the note as it was");
    harness.get_by_label("Try again").click();
    harness.step();
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close), "the window closed");
    settle(&mut harness);
    assert_eq!(dialog(&harness), None);
    assert_eq!(read(&note), "# Nota\nmeu");
}

/// A failure at `Query` that is over at `Ending` is no news.
#[test]
fn what_worked_the_second_time_is_not_told() {
    let vault = Scratch::new("session-second", &[("Nota.md", "# Nota\n")]);
    let note = vault.0.join("Nota.md");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    type_in(&mut harness, "meu");
    make_unwritable(&note);
    app(&mut harness).before_the_session_ends(Query);
    std::fs::remove_dir(&note).expect("the cause goes away");
    std::fs::write(&note, "# Nota\n").expect("the note as it was");
    app(&mut harness).before_the_session_ends(Ending);
    assert_eq!(read(&note), "# Nota\nmeu");
    app(&mut harness).before_the_session_ends(Cancelled);
    settle(&mut harness);
    assert_eq!(dialog(&harness), None);
}

/// With a dialog up, the end of the session still writes: nobody is going to answer it.
#[test]
fn the_end_of_the_session_writes_behind_a_held_dialog() {
    let vault = Scratch::new("session-held", &[("Nota.md", "# Nota\n")]);
    let note = vault.0.join("Nota.md");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    type_in(&mut harness, "meu");
    make_unwritable(&note);
    request_close(&mut harness);
    settle(&mut harness);
    assert_eq!(dialog(&harness).as_deref(), Some("The note could not be saved"));
    std::fs::remove_dir(&note).expect("the cause goes away");
    std::fs::write(&note, "# Nota\n").expect("the note as it was");
    app(&mut harness).before_the_session_ends(Ending);
    assert_eq!(read(&note), "# Nota\nmeu");
}

/// The settings that were not saved get one try for the whole end of the session, without waiting for another window,
/// and another one the next time.
#[test]
fn the_end_of_the_session_tries_the_settings_once() {
    let vault = Scratch::new("session-settings", &[("Nota.md", "# Nota\n")]);
    let file = crate::scratch::folder("session-settings-file").join("prefs.json");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    app(&mut harness).use_settings_file_for_test(file.clone());
    let zoom = || std::fs::read_to_string(&file).ok().and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok()?["zoom"].as_f64());
    app(&mut harness).vault.zoom = 1.5;
    let other = std::fs::File::options().create(true).truncate(false).write(true).open(file.with_extension("lock")).expect("the lock");
    other.lock().expect("locked");
    let since = std::time::Instant::now();
    app(&mut harness).before_the_session_ends(Query);
    assert!(since.elapsed() < std::time::Duration::from_millis(900), "it waited for the other window: {:?}", since.elapsed());
    drop(other);
    app(&mut harness).before_the_session_ends(Ending);
    assert_eq!(zoom(), None, "tried again at Ending");
    app(&mut harness).before_the_session_ends(Cancelled);
    app(&mut harness).before_the_session_ends(Query);
    assert_eq!(zoom(), Some(1.5));
}

/// Settings that cannot be written are told once, until a save works again.
#[test]
fn settings_that_could_not_be_saved_say_so_once() {
    let vault = Scratch::new("settings-told", &[("Nota.md", "# Nota\n")]);
    let file = crate::scratch::folder("settings-told-file").join("prefs.json");
    std::fs::create_dir(&file).expect("a folder where the file goes");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    app(&mut harness).use_settings_file_for_test(file.clone());
    let toggle = |harness: &mut Shell| {
        let ctx = harness.ctx.clone();
        app(harness).vault.message = None;
        app(harness).run_command(&ctx, "view.sidebar");
        app(harness).vault.message.take()
    };
    let said = toggle(&mut harness).expect("a word about it");
    assert!(said.starts_with("The settings could not be saved"), "{said}");
    // Back to what the file would have: nothing to write, so nothing failed. Then it is news again.
    assert_eq!(toggle(&mut harness), None);
    assert!(toggle(&mut harness).is_some());
    let ctx = harness.ctx.clone();
    app(&mut harness).run_command(&ctx, "view.outline");
    assert_eq!(app(&mut harness).vault.message, None, "said twice");
}

/// Reviews that could not be written hold the close, and the dialog says what they are. They are written again by "Try
/// again", which then closes.
#[test]
fn a_close_that_would_lose_reviews_is_held() {
    let vault = Scratch::new("reviews-held", &[("Nota.md", CARD)]);
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Read);
    let file = block_the_schedule(&vault);
    assert!(!grade(&mut harness), "the schedule was written over a folder");
    request_close(&mut harness);
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::CancelClose), "the close is held");
    settle(&mut harness);
    assert_eq!(dialog(&harness).as_deref(), Some("The review schedule could not be saved"));
    harness.get_by_label_contains("your last reviews are not lost");
    assert!(harness.query_by_label("Copy the whole note").is_none(), "the note is fine");

    std::fs::remove_dir(&file).expect("the cause goes away");
    harness.get_by_label("Try again").click();
    harness.step();
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    assert!(read(&file).contains("\"reps\": 1"));
}

/// The note and the reviews: giving up the note's text says nothing about the reviews, and "Cancel" still finds both.
#[test]
fn giving_up_the_text_still_asks_about_the_reviews() {
    let vault = Scratch::new("reviews-and-note", &[("Nota.md", CARD)]);
    let note = vault.0.join("Nota.md");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    block_the_schedule(&vault);
    grade(&mut harness);
    type_in(&mut harness, "meu");
    make_unwritable(&note);
    request_close(&mut harness);
    settle(&mut harness);
    assert_eq!(dialog(&harness).as_deref(), Some("The note could not be saved"));
    harness.get_by_label("Close without saving").click();
    settle(&mut harness);
    assert_eq!(dialog(&harness).as_deref(), Some("The review schedule could not be saved"));
    assert!(app(&mut harness).vault.buffer.ends_with("meu"));
    harness.get_by_label("Close without saving").click();
    harness.step();
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    request_close(&mut harness);
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::CancelClose), "held again");
}

/// A schedule that only the notes changed is made again from them: it holds nothing.
#[test]
fn a_schedule_without_reviews_does_not_hold_the_close() {
    let vault = Scratch::new("reviews-none", &[("Nota.md", CARD)]);
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    block_the_schedule(&vault);
    type_in(&mut harness, "\n> [!card]- Outra?\n> Sim.\n");
    request_close(&mut harness);
    assert!(app(&mut harness).vault.srs_dirty, "the schedule is on disk");
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
    assert!(read(&vault.0.join("Nota.md")).contains("Outra?"));
}

/// Another vault does not take the place of one whose reviews are not on disk.
#[test]
fn switching_vaults_does_not_lose_reviews() {
    let (vault, other) = (Scratch::new("reviews-switch", &[("Nota.md", CARD)]), Scratch::new("reviews-other", &[("Outra.md", "# Outra\n")]));
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Read);
    block_the_schedule(&vault);
    grade(&mut harness);
    assert!(app(&mut harness).vault.open(other.0.clone()).is_err(), "an agent's open");
    app(&mut harness).open_vault_for_test(other.0.clone());
    settle(&mut harness);
    assert_eq!(app(&mut harness).vault.root.as_deref(), Some(vault.0.as_path()));
    harness.get_by_label("Discard the reviews and open the vault").click();
    settle(&mut harness);
    assert_eq!(app(&mut harness).vault.root.as_deref(), Some(other.0.as_path()));
    assert_eq!(dialog(&harness), None);
    assert_eq!(app(&mut harness).vault.srs_stats().total, 0, "the cards of the other vault");
}

/// The text went to a conflict copy and the reviews could not be written: the switch waits for them, and says both.
#[test]
fn a_switch_with_a_conflict_still_asks_about_the_reviews() {
    let (vault, other) =
        (Scratch::new("reviews-conflict", &[("Nota.md", CARD)]), Scratch::new("reviews-conflict-other", &[("Outra.md", "# Outra\n")]));
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    let file = block_the_schedule(&vault);
    grade(&mut harness);
    type_in(&mut harness, "meu");
    std::fs::write(vault.0.join("Nota.md"), CARD.replace("Resposta", "De fora")).expect("another program's");
    app(&mut harness).open_vault_for_test(other.0.clone());
    settle(&mut harness);
    assert_eq!(dialog(&harness).as_deref(), Some("The review schedule could not be saved"));
    let said: Vec<String> = harness.query_all_by_label_contains("(conflict ").filter_map(|node| node.value()).collect();
    assert!(said.iter().any(|text| text.contains("review schedule")), "{said:?}");
    assert_eq!(app(&mut harness).vault.root.as_deref(), Some(vault.0.as_path()));

    std::fs::remove_dir(&file).expect("the cause goes away");
    harness.get_by_label("Try again").click();
    settle(&mut harness);
    assert_eq!(app(&mut harness).vault.root.as_deref(), Some(other.0.as_path()), "the switch did not go on");
    assert!(read(&file).contains("\"reps\": 1"));
}

/// "Try again" reads a schedule that could not be read before, and writes the reviews.
#[test]
fn try_again_writes_the_reviews_once_the_schedule_can_be_read() {
    let vault = Scratch::new("reviews-read-again", &[("Nota.md", CARD)]);
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Read);
    let file = block_the_schedule(&vault);
    app(&mut harness).vault.reload().expect("reload");
    assert!(!grade(&mut harness));
    request_close(&mut harness);
    settle(&mut harness);
    std::fs::remove_dir(&file).expect("the cause goes away");
    harness.get_by_label("Try again").click();
    harness.step();
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close), "{:?}", dialog(&harness));
    assert!(read(&file).contains("\"reps\": 1"));
}

/// The answer to an agent's `file.exit` says whether the window closes.
#[test]
fn an_agents_exit_tells_the_truth() {
    let vault = Scratch::new("agent-exit", &[("Nota.md", "# Nota\n")]);
    let note = vault.0.join("Nota.md");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    let exit = |harness: &mut Shell| {
        let ctx = harness.ctx.clone();
        app(harness).live_exec(&ctx, "file.exit", &serde_json::Value::Null)
    };
    type_in(&mut harness, "meu");
    make_unwritable(&note);
    let error = exit(&mut harness).expect_err("the window stays");
    assert!(error.contains("did not close") && error.contains("could not save the note"), "{error}");
    settle(&mut harness);
    assert_eq!(dialog(&harness).as_deref(), Some("The note could not be saved"));
    assert!(exit(&mut harness).is_err(), "the dialog is up");
    harness.key_press(egui::Key::Escape);
    settle(&mut harness);

    std::fs::remove_dir(&note).expect("the cause goes away");
    std::fs::write(&note, "# de fora\n").expect("another program's");
    let error = exit(&mut harness).expect_err("the person has something to read");
    assert!(error.contains("conflict"), "{error}");
    settle(&mut harness);
    harness.get_by_label("Stay open").click();
    settle(&mut harness);

    exit(&mut harness).expect("nothing is in the way");
    harness.step();
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
}
