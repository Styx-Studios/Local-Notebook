//! What is in front has the keyboard: behind the update card, a dialog or a window no key reaches the app, the note or
//! the review. And an update waits for what closing the app would cut.

use craft_update::updater::Action;
use egui::{Key, Modifiers};

use super::*;
use crate::app::{LocalApp, WindowForTest};
use crate::vault_state::ViewMode;

const CARD: &str = "# Nota\n\n- [ ] tarefa\n\n> [!card]- Pergunta?\n> Resposta.\n";

pub(super) fn app(harness: &mut Shell) -> &mut LocalApp {
    harness.state_mut().as_mut().expect("built")
}

pub(super) fn vault(tag: &str) -> Scratch {
    Scratch::new(tag, &[("Nota.md", CARD), ("Outra.md", "# Outra\n"), ("Terceira.md", "# Terceira\n")])
}

/// The window with the source and the reading view side by side, a note on each side of the history, and the keyboard
/// in the note.
pub(super) fn writing(vault: &Scratch) -> Shell {
    let mut harness = quiet_shell_on(vault, "Outra.md", ViewMode::Split);
    for note in ["Nota.md", "Terceira.md"] {
        app(&mut harness).vault.open_note(&vault.0.join(note));
    }
    app(&mut harness).vault.go_back();
    // On a slow machine the autosave would come due between two keys, and change what they are compared by.
    app(&mut harness).vault.no_autosave_for_test = true;
    harness.run();
    harness.get_by_role(egui::accesskit::Role::MultilineTextInput).click();
    harness.run();
    assert!(harness.get_by_role(egui::accesskit::Role::MultilineTextInput).is_focused());
    harness
}

/// Puts the caret right after `text` in the note.
pub(super) fn caret_after(harness: &mut Shell, text: &str) {
    let vault = &mut app(harness).vault;
    let at = vault.buffer.find(text).expect("the text") + text.len();
    vault.pending_selection = Some(localnotebook_editor::Selection::caret(at));
    harness.run_steps(2);
}

/// Every key the window, the editor and the review answer.
fn keys() -> Vec<(Modifiers, Key)> {
    let command = Modifiers::COMMAND;
    let shift = command | Modifiers::SHIFT;
    vec![
        (command, Key::S),
        (Modifiers::ALT, Key::ArrowLeft),
        (Modifiers::ALT, Key::ArrowRight),
        (shift, Key::F),
        (shift, Key::O),
        (command, Key::Equals),
        (command, Key::Minus),
        (command, Key::Num0),
        (command, Key::F),
        (command, Key::R),
        (shift, Key::K),
        (command, Key::K),
        (command, Key::B),
        (command, Key::I),
        (command, Key::E),
        (shift, Key::E),
        (command, Key::Enter),
        (Modifiers::NONE, Key::Num1),
        (Modifiers::NONE, Key::Num2),
        (Modifiers::NONE, Key::Num3),
        (Modifiers::NONE, Key::Num4),
        (Modifiers::NONE, Key::Space),
        (Modifiers::NONE, Key::Enter),
        (Modifiers::NONE, Key::Tab),
        (Modifiers::SHIFT, Key::Tab),
    ]
}

/// One key with nothing in front does something: the list above is of live keys. (`Ctrl+0`, at the middle already, and
/// the review's have tests of their own.)
#[test]
fn the_keys_work_with_nothing_in_front() {
    let review = [Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Space];
    for (modifiers, key) in keys().into_iter().filter(|(_, key)| !review.contains(key)) {
        let vault = vault("keys-live");
        let mut harness = writing(&vault);
        caret_after(&mut harness, "tarefa");
        if key == Key::S {
            app(&mut harness).vault.buffer.push('x');
            app(&mut harness).vault.touch();
        }
        let before = app(&mut harness).behind_for_test();
        harness.key_press_modifiers(modifiers, key);
        harness.run_steps(2);
        let moved = harness.query_by_role(egui::accesskit::Role::MultilineTextInput).is_none_or(|note| !note.is_focused());
        assert!(moved || app(&mut harness).behind_for_test() != before, "{modifiers:?} {key:?} does nothing");
    }
}

#[test]
fn no_key_reaches_what_is_behind_a_card_a_dialog_or_a_window() {
    let fronts = [
        // The held dialogs answer Tab, Enter and Space themselves; the fields and lists of the others too.
        // (The Tab comes last in the list: it is what gives a button of the card the keyboard.)
        (WindowForTest::Update, false),
        (WindowForTest::Settings, false),
        (WindowForTest::About, false),
        (WindowForTest::Help, false),
        (WindowForTest::AiConnection, true),
        (WindowForTest::Flashcards, true),
        (WindowForTest::NewNote, true),
        (WindowForTest::Rename, true),
        (WindowForTest::CloseHeld, true),
        (WindowForTest::CloseMoved, true),
        (WindowForTest::Palette, true),
    ];
    for (front, answers) in fronts {
        let vault = vault("front");
        let mut harness = writing(&vault);
        // An Enter here, in the note, continues the list.
        caret_after(&mut harness, "tarefa\n");
        app(&mut harness).vault.buffer.push('x');
        app(&mut harness).vault.touch();
        app(&mut harness).open_window_for_test(front);
        harness.run_steps(3);
        for (modifiers, key) in keys() {
            if (answers && matches!(key, Key::Enter | Key::Space | Key::Tab)) || (front == WindowForTest::Palette && key == Key::K) {
                continue;
            }
            let before = app(&mut harness).behind_for_test();
            if let (Modifiers::NONE, Some(text)) = (modifiers, key.symbol_or_name().chars().next().filter(char::is_ascii_digit)) {
                harness.event(egui::Event::Text(text.to_string()));
            }
            harness.key_press_modifiers(modifiers, key);
            harness.run_steps(2);
            assert_eq!(app(&mut harness).behind_for_test(), before, "{modifiers:?} {key:?} went through {front:?}");
        }
    }
}

/// The review with a card on the table and the keyboard in no field: `Space` and `1` to `4` are for what is in front.
#[test]
fn no_card_is_graded_behind_what_is_in_front() {
    let reviewing = |tag: &str| {
        let vault = vault(tag);
        let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Read);
        let ctx = harness.ctx.clone();
        app(&mut harness).run_command(&ctx, "review.vault");
        harness.run();
        (vault, harness)
    };
    let press = |harness: &mut Shell, key: Key| {
        harness.key_press(key);
        harness.run_steps(2);
    };
    let (_vault, mut harness) = reviewing("review-live");
    let before = app(&mut harness).behind_for_test();
    press(&mut harness, Key::Space);
    let revealed = app(&mut harness).behind_for_test();
    assert_ne!(revealed, before, "Space reveals the answer");
    press(&mut harness, Key::Num3);
    assert_ne!(app(&mut harness).behind_for_test(), revealed, "3 grades the card");

    let fronts = [
        WindowForTest::Update,
        WindowForTest::Settings,
        WindowForTest::About,
        WindowForTest::Help,
        WindowForTest::CloseMoved,
        WindowForTest::Palette,
    ];
    for front in fronts {
        for reveal in [false, true] {
            let (_vault, mut harness) = reviewing("review-behind");
            if reveal {
                press(&mut harness, Key::Space);
            }
            app(&mut harness).open_window_for_test(front);
            harness.run_steps(3);
            let before = app(&mut harness).behind_for_test();
            for key in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Space] {
                // The button of the held dialog is the one that Space presses.
                if front == WindowForTest::CloseMoved && key == Key::Space {
                    continue;
                }
                press(&mut harness, key);
                assert_eq!(app(&mut harness).behind_for_test(), before, "{key:?} went through {front:?}");
            }
        }
    }
}

/// `Esc` closes the window in front, and only that: the search behind stays. The keyboard goes back to the note.
#[test]
fn escape_closes_the_window_in_front_and_the_note_has_the_keyboard_again() {
    for front in [WindowForTest::Settings, WindowForTest::About, WindowForTest::Help, WindowForTest::NewNote, WindowForTest::AiConnection] {
        let vault = vault("front-escape");
        let mut harness = writing(&vault);
        app(&mut harness).vault.search.open = true;
        harness.run();
        app(&mut harness).open_window_for_test(front);
        harness.run_steps(3);
        harness.event(egui::Event::Text("Z".into()));
        harness.run_steps(2);
        assert!(!app(&mut harness).vault.buffer.contains('Z'), "typed in the note behind {front:?}");
        harness.key_press(Key::Escape);
        harness.run_steps(3);
        assert!(!app(&mut harness).window_in_front_for_test(), "{front:?} is still open");
        assert!(app(&mut harness).vault.search.open, "Esc went through {front:?}");
        harness.event(egui::Event::Text("Z".into()));
        harness.run_steps(2);
        assert!(app(&mut harness).vault.buffer.contains('Z'), "the note did not get the keyboard back from {front:?}");
    }
}

/// `Esc` on the update card is the card's: the flashcards dialog under it stays.
#[test]
fn escape_on_the_card_leaves_the_dialog_under_it() {
    let vault = vault("front-flashcards");
    let mut harness = writing(&vault);
    app(&mut harness).open_window_for_test(WindowForTest::Flashcards);
    harness.run_steps(3);
    app(&mut harness).open_window_for_test(WindowForTest::Update);
    harness.run_steps(3);
    harness.key_press(Key::Escape);
    harness.run_steps(3);
    assert!(app(&mut harness).window_in_front_for_test(), "Esc closed the dialog under the card");
}

/// The update card takes its keys out of the input by itself. Any other modal does not, and in the frame after it came
/// up the note still has the focus: whoever reads the input has to look.
#[test]
fn no_key_goes_through_a_modal_that_only_covers() {
    let under_a_modal = |harness: &mut Shell| {
        // Only its layer, as `egui::Modal` sets it in each frame: a whole one cannot be drawn from here.
        let modal: egui::plugin::ContextCallback = std::sync::Arc::new(|ui: &mut egui::Ui| {
            let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("a modal of the test"));
            ui.memory_mut(|memory| memory.set_modal_layer(layer));
        });
        harness.ctx.on_end_pass("a modal of the test", modal);
        harness.step();
    };
    let press = |harness: &mut Shell, modifiers: Modifiers, key: Key| {
        harness.input_mut().events.push(egui::Event::ModifiersChanged(modifiers));
        harness.input_mut().events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
        harness.step();
    };
    for (modifiers, key) in [(Modifiers::COMMAND, Key::B), (Modifiers::COMMAND, Key::Enter)] {
        for covered in [false, true] {
            let vault = vault("modal-note");
            let mut harness = writing(&vault);
            caret_after(&mut harness, "tarefa");
            if covered {
                under_a_modal(&mut harness);
            }
            let before = app(&mut harness).vault.buffer.clone();
            press(&mut harness, modifiers, key);
            assert_eq!(app(&mut harness).vault.buffer == before, covered, "{key:?} in the note, covered: {covered}");
        }
    }
    // The list of commands of the editor, which takes its keys when nothing has the focus too.
    for covered in [false, true] {
        let vault = vault("modal-slash");
        let mut harness = writing(&vault);
        caret_after(&mut harness, "tarefa\n");
        harness.event(egui::Event::Text("/".into()));
        harness.run_steps(2);
        if covered {
            under_a_modal(&mut harness);
            harness.run_steps(2);
        }
        let before = app(&mut harness).vault.buffer.clone();
        assert!(before.contains("tarefa\n/"));
        press(&mut harness, Modifiers::NONE, Key::Enter);
        assert_eq!(app(&mut harness).vault.buffer == before, covered, "Enter in the list, covered: {covered}");
    }
    for front in [WindowForTest::Palette, WindowForTest::Flashcards] {
        for covered in [false, true] {
            let vault = vault("modal-escape");
            let mut harness = writing(&vault);
            app(&mut harness).open_window_for_test(front);
            harness.run_steps(3);
            if covered {
                under_a_modal(&mut harness);
            }
            let before = app(&mut harness).behind_for_test();
            press(&mut harness, Modifiers::NONE, Key::Escape);
            assert_eq!(app(&mut harness).behind_for_test() == before, covered, "Esc in {front:?}, covered: {covered}");
        }
    }
}

/// Help, Settings and About are used beside the note: once the note has the keyboard, the window's keys are its own
/// again, and `Esc` is the note's before it is the window's.
#[test]
fn a_window_beside_the_note_leaves_the_keys_to_the_note_being_written() {
    for beside in [WindowForTest::Help, WindowForTest::Settings, WindowForTest::About] {
        let vault = vault("front-beside");
        let mut harness = writing(&vault);
        app(&mut harness).open_window_for_test(beside);
        harness.run_steps(3);
        let id = harness.get_by_role(egui::accesskit::Role::MultilineTextInput);
        id.focus();
        harness.run_steps(2);
        assert!(harness.get_by_role(egui::accesskit::Role::MultilineTextInput).is_focused());

        let outline = app(&mut harness).vault.outline_open;
        harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::O);
        harness.run_steps(2);
        assert_ne!(app(&mut harness).vault.outline_open, outline, "Ctrl+Shift+O beside {beside:?}");

        caret_after(&mut harness, "Resposta.\n");
        harness.event(egui::Event::Text("[[".into()));
        harness.run_steps(2);
        assert!(app(&mut harness).vault.completion.is_some());
        harness.key_press(Key::Escape);
        harness.run_steps(3);
        assert!(app(&mut harness).vault.completion.is_none(), "the list is still open");
        assert!(app(&mut harness).window_in_front_for_test(), "Esc closed {beside:?} and not the list");
        harness.key_press(Key::Escape);
        harness.run_steps(3);
        assert!(!app(&mut harness).window_in_front_for_test(), "{beside:?} is still open");
    }
}

/// What asks for something takes the keyboard from the note even when the Help is already open beside it, and gives it
/// back when it closes.
#[test]
fn a_window_that_asks_takes_the_keyboard_from_the_note_beside_another() {
    let note = |harness: &Shell| harness.query_by_role(egui::accesskit::Role::MultilineTextInput).is_some_and(|note| note.is_focused());
    for asks in [WindowForTest::Flashcards, WindowForTest::AiConnection, WindowForTest::NewNote, WindowForTest::Rename] {
        let vault = vault("front-asks");
        let mut harness = writing(&vault);
        app(&mut harness).open_window_for_test(WindowForTest::Help);
        harness.run_steps(3);
        harness.get_by_role(egui::accesskit::Role::MultilineTextInput).focus();
        harness.run_steps(2);
        assert!(note(&harness));

        app(&mut harness).open_window_for_test(asks);
        harness.run_steps(3);
        assert!(!note(&harness), "the note behind {asks:?} has the keyboard");
        let before = app(&mut harness).vault.buffer.clone();
        harness.event(egui::Event::Text("x".into()));
        harness.run_steps(2);
        assert_eq!(app(&mut harness).vault.buffer, before, "typed behind {asks:?}");
        harness.key_press(Key::Escape);
        harness.run_steps(4);
        assert!(app(&mut harness).window_in_front_for_test(), "Esc closed the Help with {asks:?}");
        assert!(note(&harness), "the keyboard did not come back from {asks:?}");
    }
}

/// The window without the focus (or minimized) with a composition open: its text reaches the disk.
#[test]
fn a_composition_is_written_when_the_person_leaves_the_window() {
    let vault = vault("composing-away");
    let mut harness = writing(&vault);
    app(&mut harness).vault.no_autosave_for_test = false;
    harness.event(egui::Event::Ime(egui::ImeEvent::Preedit { text: "´".into(), active_range_chars: None }));
    harness.run_steps(2);
    assert!(app(&mut harness).vault.composing && app(&mut harness).vault.dirty);
    harness.input_mut().focused = false;
    // Longer than the autosave's pause, and shorter than a composition is left to rest.
    std::thread::sleep(crate::vault_state::AUTOSAVE_AFTER + std::time::Duration::from_millis(100));
    harness.step();
    assert!(!app(&mut harness).vault.dirty, "the text is only in the window");
    assert!(app(&mut harness).vault.composing, "the composition was cut");
}

/// The autosave hears of a composition from the source editor, and of its end.
#[test]
fn the_editor_says_when_an_ime_is_composing() {
    let vault = vault("composing");
    let mut harness = writing(&vault);
    let preedit = |text: &str| egui::Event::Ime(egui::ImeEvent::Preedit { text: text.into(), active_range_chars: None });
    harness.event(preedit("´"));
    harness.run_steps(2);
    assert!(app(&mut harness).vault.buffer.contains('´') && app(&mut harness).vault.dirty);
    assert!(app(&mut harness).vault.composing);
    harness.event(egui::Event::Ime(egui::ImeEvent::Commit("é".into())));
    harness.run_steps(2);
    assert!(app(&mut harness).vault.buffer.contains('é'));
    assert!(!app(&mut harness).vault.composing, "the composition is over");

    // The reading view alone has no editor to compose in.
    harness.event(preedit("´"));
    harness.run_steps(2);
    app(&mut harness).vault.view = ViewMode::Read;
    harness.run_steps(2);
    assert!(!app(&mut harness).vault.composing);
}

// ---- an update waits for what it would cut ---------------------------------------------------------

/// One turn of the update card, with `answer` in the place of the real card's: what the card was told about closing the
/// app, and whether the window was asked to close.
fn update_step(app: &mut LocalApp, answer: Action) -> (bool, bool) {
    let mut answer = Some(answer);
    let mut told = None;
    let mut output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
        if let Some(answer) = answer.take() {
            app.update_step(ui.ctx(), |_, _, can_close| {
                told = Some(can_close);
                answer
            });
        }
    });
    // Nothing paints here.
    output.textures_delta.clear();
    let asked = output.viewport_output.values().any(|view| view.commands.contains(&egui::ViewportCommand::Close));
    (told.expect("the card was asked"), asked)
}

fn free_to_update(harness: &mut Shell) -> bool {
    update_step(app(harness), Action::None).0
}

#[test]
fn an_update_that_is_installed_closes_the_app() {
    let vault = vault("update-closes");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    assert_eq!(update_step(app(&mut harness), Action::None), (true, false));
    assert_eq!(update_step(app(&mut harness), Action::Close), (true, true));
}

#[test]
fn an_update_waits_for_what_is_not_saved_or_not_answered() {
    let vault = vault("update-waits");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    let ctx = harness.ctx.clone();
    assert!(free_to_update(&mut harness));

    app(&mut harness).vault.buffer.push('x');
    app(&mut harness).vault.touch();
    assert!(!free_to_update(&mut harness), "text that is not on disk");
    app(&mut harness).vault.save().expect("saved");
    assert!(free_to_update(&mut harness));

    for front in [WindowForTest::NewNote, WindowForTest::Rename, WindowForTest::AiConnection, WindowForTest::Flashcards, WindowForTest::CloseMoved] {
        app(&mut harness).open_window_for_test(front);
        harness.run_steps(2);
        assert!(!free_to_update(&mut harness), "{front:?}");
        harness.key_press(Key::Escape);
        harness.run_steps(2);
        assert!(free_to_update(&mut harness), "{front:?} is closed, and still holds the update");
    }

    app(&mut harness).run_command(&ctx, "file.open");
    assert_eq!(app(&mut harness).pickers_for_test().asked_for_test().len(), 1);
    assert!(!free_to_update(&mut harness), "a file dialog");
    app(&mut harness).pickers_for_test().answer_for_test(None);
    harness.run_steps(2);
    assert!(free_to_update(&mut harness), "the dialog was cancelled");

    // What is not the person's work, or is quick to do again, holds nothing.
    for front in [WindowForTest::Settings, WindowForTest::About, WindowForTest::Help, WindowForTest::Palette] {
        app(&mut harness).open_window_for_test(front);
    }
    assert!(free_to_update(&mut harness));
}

/// Reviews that wait for a write hold the update while something still tries; it is tried again by itself.
#[test]
fn an_update_waits_for_the_reviews() {
    let vault = vault("update-reviews");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Read);
    let schedule = vault.0.join(".openobsidian/srs.json");
    std::fs::remove_file(&schedule).expect("the schedule was there");
    std::fs::create_dir(&schedule).expect("a folder where the schedule was");
    let state = &mut app(&mut harness).vault;
    let id = state.srs.cards.keys().next().expect("a card").clone();
    assert!(!state.grade_card(&id, localnotebook_review::Grade::Good));
    assert!(!free_to_update(&mut harness));
    std::fs::remove_dir(&schedule).expect("the cause goes away");
    app(&mut harness).vault.age_the_failed_reviews_for_test();
    harness.run_steps(2);
    assert!(schedule.is_file(), "nobody tried again");
    assert!(free_to_update(&mut harness));
}

#[test]
fn an_update_waits_for_the_answer_of_the_ai() {
    let vault = vault("update-ai");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    let (stream, _, (deltas, done)) = silent_stream();
    app(&mut harness).chat_for_test().answer_with_for_test(stream);
    assert!(!free_to_update(&mut harness));
    done.send(Ok("pronto".into())).expect("the chat listens");
    drop(deltas);
    harness.run_steps(2);
    assert!(free_to_update(&mut harness), "the answer came, and still holds the update");

    // An answer whose thread is gone ends too, and says so.
    let (stream, _, feed) = silent_stream();
    app(&mut harness).chat_for_test().answer_with_for_test(stream);
    drop(feed);
    harness.run_steps(2);
    assert!(free_to_update(&mut harness), "the chat waits for nobody");
}

/// The real card, as each frame shows it: with work in progress, UPDATE AND RESTART is refused and nothing is
/// installed.
///
/// A program run by cargo is offered only the download, unless a variable says otherwise, and a debug build alone reads
/// it: the test runs itself again with that variable. (The release has nothing for any system: even an app that forgets
/// to refuse gets to no network and no file.)
#[cfg(debug_assertions)]
#[test]
fn the_update_card_of_the_frame_refuses_while_the_note_is_unsaved() {
    const NAME: &str = "ui_tests::front_tests::the_update_card_of_the_frame_refuses_while_the_note_is_unsaved";
    if std::env::var_os(craft_update::self_update::DEV_VAR).is_none() {
        let mut again = std::process::Command::new(std::env::current_exe().expect("this program"));
        again.args(["--exact", NAME, "--nocapture"]).env(craft_update::self_update::DEV_VAR, "1").env_remove("CRAFT_UPDATE_TEST_DIR");
        let again = again.output().expect("the program starts");
        let said = String::from_utf8_lossy(&again.stdout);
        assert!(again.status.success() && said.contains("1 passed"), "{said}\n{}", String::from_utf8_lossy(&again.stderr));
        return;
    }
    let vault = vault("update-frame");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    // Text that no autosave takes: the note cannot be written.
    make_unwritable(&vault.0.join("Nota.md"));
    app(&mut harness).vault.buffer.push('x');
    app(&mut harness).vault.touch();
    app(&mut harness).open_window_for_test(WindowForTest::Update);
    harness.run_steps(3);
    harness.get_by_label("UPDATE AND RESTART").click();
    harness.run_steps(3);
    harness.get_by_label_contains("Save or close your open work first");
}
