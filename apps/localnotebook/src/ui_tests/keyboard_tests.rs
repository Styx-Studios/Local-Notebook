//! Where the keyboard is when a window, the palette or the review opens and closes. With the clicks and the keys of a
//! person: a click takes the keyboard from the note before the window it opens is there, and the palette's field asks
//! for it in the frame it opens in. The hooks that only turn a window on show neither.

use egui::accesskit::Role;
use egui::{Key, Modifiers};

use super::front_tests::{app, caret_after, vault, writing};
use super::*;
use crate::app::WindowForTest;
use crate::vault_state::ViewMode;

/// A way in.
#[derive(Debug, Clone, Copy)]
enum Open {
    Shortcut(Modifiers, Key),
    /// Buttons, one after the other: a menu and its item.
    Click(&'static [&'static str]),
    /// `Ctrl+K`, the start of a command's name, `Enter`.
    Palette(&'static str),
}

/// A way out.
#[derive(Debug, Clone, Copy)]
enum Close {
    Shortcut(Modifiers, Key),
    Click(&'static str),
    Palette(&'static str),
    /// A click on the empty part of the status bar.
    Outside,
}

const ESC: Close = Close::Shortcut(Modifiers::NONE, Key::Escape);
const X: Close = Close::Click("Close window");

fn press(harness: &mut Shell, modifiers: Modifiers, key: Key) {
    harness.key_press_modifiers(modifiers, key);
    harness.run_steps(4);
}

fn text(harness: &mut Shell, text: &str) {
    harness.event(egui::Event::Text(text.into()));
    harness.run_steps(2);
}

/// Clicks the control called `name`, or whose name starts so; the last one drawn, when there are more.
fn click(harness: &mut Shell, name: &str) {
    let control = |role: Role| !matches!(role, Role::Label | Role::Window | Role::TextInput | Role::MultilineTextInput);
    let named = |exact: bool| {
        harness
            .query_all_by(move |node| {
                control(node.role()) && node.label().is_some_and(|label| if exact { label == name } else { label.starts_with(name) })
            })
            .last()
    };
    named(true).or_else(|| named(false)).unwrap_or_else(|| panic!("no control called {name}")).click();
    harness.run_steps(4);
}

fn from_the_palette(harness: &mut Shell, command: &str) {
    press(harness, Modifiers::COMMAND, Key::K);
    text(harness, command);
    press(harness, Modifiers::NONE, Key::Enter);
}

fn open(harness: &mut Shell, how: Open) {
    match how {
        Open::Shortcut(modifiers, key) => press(harness, modifiers, key),
        Open::Click(names) => names.iter().for_each(|name| click(harness, name)),
        Open::Palette(command) => from_the_palette(harness, command),
    }
}

fn close(harness: &mut Shell, how: Close) {
    match how {
        Close::Shortcut(modifiers, key) => press(harness, modifiers, key),
        Close::Click(name) => click(harness, name),
        Close::Palette(command) => from_the_palette(harness, command),
        Close::Outside => {
            let pos = egui::pos2(700.0, 692.0);
            harness.event(egui::Event::PointerMoved(pos));
            for pressed in [true, false] {
                harness.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            }
            harness.run_steps(4);
        }
    }
}

/// Every window the note is under, by every way in and out: nothing typed meanwhile reaches the note, and what is
/// typed after goes where the caret was, with no click.
#[test]
fn the_note_has_the_keyboard_again_when_what_was_over_it_closes() {
    let command = Modifiers::COMMAND;
    let windows: [(&str, &[Open], &[Close]); 9] = [
        ("Settings", &[Open::Click(&["Settings"]), Open::Click(&["File", "Settings…"]), Open::Palette("Settings")], &[ESC, X]),
        ("About", &[Open::Click(&["Help", "About Local Notebook"]), Open::Palette("About Local")], &[ESC, X]),
        ("Help", &[Open::Click(&["Help", "Keyboard shortcuts and help"]), Open::Palette("Keyboard shortcuts")], &[ESC, X]),
        ("AI", &[Open::Click(&["AI", "Connection…"]), Open::Palette("Connection")], &[ESC, Close::Click("Cancel")]),
        ("New note", &[Open::Click(&["File", "New note…"]), Open::Palette("New note")], &[ESC, X, Close::Click("Cancel")]),
        ("Rename", &[Open::Click(&["File", "Rename note…"]), Open::Palette("Rename note")], &[ESC, X, Close::Click("Cancel")]),
        (
            "Flashcards",
            &[Open::Shortcut(command | Modifiers::SHIFT, Key::K), Open::Click(&["AI", "Create flashcards"]), Open::Palette("Create flash")],
            &[ESC, X],
        ),
        (
            "Review",
            &[Open::Click(&["Review", "Review the whole vault"]), Open::Palette("Review the whole")],
            &[ESC, Close::Click("Close"), Close::Palette("Close the review")],
        ),
        ("Palette", &[Open::Shortcut(command, Key::K), Open::Click(&["Search commands"])], &[ESC, Close::Shortcut(command, Key::K), Close::Outside]),
    ];
    let mut lost = Vec::new();
    for (window, ways_in, ways_out) in windows {
        for way_in in ways_in {
            for way_out in ways_out {
                let vault = vault("keyboard-back");
                let mut harness = writing(&vault);
                caret_after(&mut harness, "tarefa");
                open(&mut harness, *way_in);
                assert!(app(&mut harness).something_is_up_for_test(), "{window} did not open by {way_in:?}");
                text(&mut harness, "Z");
                assert!(!app(&mut harness).vault.buffer.contains('Z'), "typed in the note behind {window}, open by {way_in:?}");
                close(&mut harness, *way_out);
                assert!(!app(&mut harness).something_is_up_for_test(), "{window} did not close by {way_out:?}");
                text(&mut harness, "Q");
                if !app(&mut harness).vault.buffer.contains("tarefaQ") {
                    lost.push(format!("{window}: {way_in:?}, {way_out:?}"));
                }
            }
        }
    }
    assert!(lost.is_empty(), "the note did not get the keyboard back:\n{}", lost.join("\n"));
}

/// `Enter` in the name of a new note, or of the note being renamed, leaves the keyboard in the note.
#[test]
fn the_note_has_the_keyboard_after_its_name_is_given() {
    for way_in in [Open::Click(&["File", "New note…"]), Open::Palette("New note"), Open::Palette("Rename note")] {
        let vault = vault("keyboard-named");
        let mut harness = writing(&vault);
        open(&mut harness, way_in);
        text(&mut harness, "Nova");
        press(&mut harness, Modifiers::NONE, Key::Enter);
        assert!(!app(&mut harness).something_is_up_for_test(), "{way_in:?}");
        text(&mut harness, "Q");
        assert!(app(&mut harness).vault.buffer.contains('Q'), "{way_in:?}");
    }
}

/// The review closed by its button from the keyboard: the button had the focus, and went with the panel.
#[test]
fn the_note_has_the_keyboard_after_the_reviews_button_is_pressed_with_a_key() {
    let vault = vault("keyboard-button");
    let mut harness = writing(&vault);
    caret_after(&mut harness, "tarefa");
    open(&mut harness, Open::Palette("Review the whole"));
    harness.get_all_by_role_and_label(Role::Button, "Close").last().expect("the button of the panel").focus();
    harness.run_steps(2);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert!(!app(&mut harness).something_is_up_for_test());
    text(&mut harness, "Q");
    assert!(app(&mut harness).vault.buffer.contains("tarefaQ"));
}

/// The keyboard goes back only to who had it: not to the note when the person had left it for the review, nor when the
/// command that ran asked for the keyboard itself.
#[test]
fn the_keyboard_does_not_go_to_a_note_that_did_not_have_it() {
    let revealed = |harness: &mut Shell| app(harness).review_for_test().progress_for_test().1;

    // The review has it from the moment it starts, also the second time.
    let first = vault("keyboard-review");
    let mut harness = writing(&first);
    for _ in 0..2 {
        harness.get_by_role(Role::MultilineTextInput).click();
        harness.run_steps(3);
        let before = app(&mut harness).vault.buffer.clone();
        from_the_palette(&mut harness, "Review the whole");
        assert!(!revealed(&mut harness));
        text(&mut harness, " ");
        press(&mut harness, Modifiers::NONE, Key::Space);
        assert!(revealed(&mut harness), "Space did not reach the review");
        assert_eq!(app(&mut harness).vault.buffer, before);
    }
    // A click in the panel, and then a window: the digits after it are still the review's.
    harness.get_by_role(Role::MultilineTextInput).click();
    harness.run_steps(3);
    click(&mut harness, "Statistics");
    harness.run_steps(4);
    click(&mut harness, "Settings");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    let before = app(&mut harness).vault.buffer.clone();
    text(&mut harness, "3");
    assert_eq!(app(&mut harness).vault.buffer, before, "the digit went into the note");

    let second = vault("keyboard-search");
    let mut harness = writing(&second);
    let before = app(&mut harness).vault.buffer.clone();
    from_the_palette(&mut harness, "Search the vault");
    text(&mut harness, "Q");
    assert_eq!(app(&mut harness).vault.search.query, "Q");
    assert_eq!(app(&mut harness).vault.buffer, before);
}

/// With the Help open beside the note being written: the palette opens and closes by its key and gives the keyboard
/// back, and closing the Help under a dialog leaves the dialog typing.
#[test]
fn what_opens_over_the_note_beside_the_help_gives_the_keyboard_back() {
    let vault = vault("keyboard-beside");
    let mut harness = writing(&vault);
    open(&mut harness, Open::Click(&["Help", "Keyboard shortcuts and help"]));
    harness.get_by_role(Role::MultilineTextInput).focus();
    harness.run_steps(3);
    caret_after(&mut harness, "tarefa");
    for _ in 0..2 {
        press(&mut harness, Modifiers::COMMAND, Key::K);
    }
    text(&mut harness, "Q");
    assert!(app(&mut harness).vault.buffer.contains("tarefaQ"), "the palette did not close, or kept the keyboard");
    assert!(app(&mut harness).window_in_front_for_test(), "the Help closed");

    from_the_palette(&mut harness, "New note");
    let help = harness.query_all_by_label("Close window").min_by(|a, b| a.rect().top().total_cmp(&b.rect().top())).expect("two windows with an X");
    help.click();
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::TextInput, "Note name").click();
    harness.run_steps(2);
    text(&mut harness, "W");
    assert!(!app(&mut harness).vault.buffer.contains('W'), "the note behind the dialog has the keyboard");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(!app(&mut harness).something_is_up_for_test());
    text(&mut harness, "Q");
    assert!(app(&mut harness).vault.buffer.contains("tarefaQQ"), "the note did not get the keyboard back");
}

/// The held dialog closes the palette it finds open. The one who had the keyboard before the palette gets it when the
/// dialog goes.
#[test]
fn the_note_has_the_keyboard_after_a_dialog_that_closed_the_palette() {
    let vault = vault("keyboard-held");
    let mut harness = writing(&vault);
    caret_after(&mut harness, "tarefa");
    press(&mut harness, Modifiers::COMMAND, Key::K);
    app(&mut harness).open_window_for_test(WindowForTest::VaultMoved);
    harness.run_steps(4);
    assert!(!app(&mut harness).something_is_up_for_test(), "the palette is still open");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(app(&mut harness).held.is_none());
    text(&mut harness, "Q");
    assert!(app(&mut harness).vault.buffer.contains("tarefaQ"));
}

/// `Tab` and `Shift+Tab` go around in what is in front: never to the menus and the note behind it.
#[test]
fn tab_stays_in_what_is_in_front() {
    let fronts = [
        WindowForTest::Settings,
        WindowForTest::About,
        WindowForTest::Help,
        WindowForTest::NewNote,
        WindowForTest::Rename,
        WindowForTest::AiConnection,
        WindowForTest::Flashcards,
        WindowForTest::Palette,
    ];
    for front in fronts {
        for modifiers in [Modifiers::NONE, Modifiers::SHIFT] {
            let vault = vault("keyboard-tab");
            let mut harness = writing(&vault);
            app(&mut harness).open_window_for_test(front);
            harness.run_steps(4);
            let mut visited: Vec<egui::Id> = Vec::new();
            // More than any of them has (the palette lists every command).
            for _ in 0..70 {
                press(&mut harness, modifiers, Key::Tab);
                let id = harness.ctx.memory(|memory| memory.focused()).unwrap_or_else(|| panic!("nothing has the keyboard in {front:?}"));
                assert!(!behind(&harness, id), "{modifiers:?} Tab went behind {front:?} after {} controls", visited.len());
                if visited.first() == Some(&id) {
                    break;
                }
                assert!(!visited.contains(&id), "Tab goes around in a part of {front:?}");
                visited.push(id);
            }
            assert!(!visited.is_empty() && visited.len() < 70, "{front:?}: {} controls", visited.len());
        }
    }
}

/// Whether a control is of the page or the top bar.
fn behind(harness: &Shell, id: egui::Id) -> bool {
    harness.ctx.viewport(|view| view.prev_pass.widgets.get(id).is_some_and(|widget| widget.layer_id == egui::LayerId::background()))
}

/// Who is on the page beside the Help goes on there with `Tab`.
#[test]
fn tab_on_the_page_beside_the_help_stays_on_the_page() {
    let vault = vault("keyboard-tab-beside");
    let mut harness = writing(&vault);
    app(&mut harness).vault.search.open = true;
    app(&mut harness).open_window_for_test(WindowForTest::Help);
    harness.run_steps(4);
    let search = harness.query_all_by_role(Role::TextInput).last().expect("the search field");
    search.focus();
    harness.run_steps(2);
    let before = harness.ctx.memory(|memory| memory.focused()).expect("the search field has the keyboard");
    assert!(behind(&harness, before));
    press(&mut harness, Modifiers::NONE, Key::Tab);
    let after = harness.ctx.memory(|memory| memory.focused()).expect("the next control");
    assert!(after != before && behind(&harness, after));
}

/// In the reading view the note cannot take the keyboard from the Help by a click in its source: `Ctrl+F` is the note's
/// all the same, and `Esc` closes the bar before the window.
#[test]
fn find_works_in_the_note_being_read_beside_a_window() {
    for beside in [WindowForTest::Help, WindowForTest::Settings, WindowForTest::About] {
        let vault = vault("keyboard-find");
        let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Read);
        app(&mut harness).open_window_for_test(beside);
        harness.run_steps(4);
        press(&mut harness, Modifiers::COMMAND, Key::F);
        assert!(app(&mut harness).vault.find.open, "Ctrl+F does nothing beside {beside:?}");
        text(&mut harness, "tarefa");
        assert_eq!(app(&mut harness).vault.find.query, "tarefa");
        assert_eq!(app(&mut harness).vault.find.total, 1);
        press(&mut harness, Modifiers::NONE, Key::Escape);
        assert!(!app(&mut harness).vault.find.open, "Esc left the bar open");
        assert!(app(&mut harness).window_in_front_for_test(), "Esc closed {beside:?} with the bar");
        // A control of the window has the keyboard: the key is the window's.
        press(&mut harness, Modifiers::NONE, Key::Tab);
        press(&mut harness, Modifiers::COMMAND, Key::F);
        assert!(!app(&mut harness).vault.find.open, "Ctrl+F went through {beside:?}");
        press(&mut harness, Modifiers::NONE, Key::Escape);
        assert!(!app(&mut harness).window_in_front_for_test());
    }
    // What asks for something keeps it.
    for asks in [WindowForTest::NewNote, WindowForTest::Palette, WindowForTest::Flashcards] {
        let vault = vault("keyboard-find-not");
        let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Read);
        app(&mut harness).open_window_for_test(asks);
        harness.run_steps(4);
        press(&mut harness, Modifiers::COMMAND, Key::F);
        assert!(!app(&mut harness).vault.find.open, "Ctrl+F went through {asks:?}");
    }
}
