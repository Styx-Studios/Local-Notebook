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

/// The keyboard passes by the page for a frame when `Tab` goes around: that is nobody's choice, and the note is still
/// the one to get it back.
#[test]
fn the_note_has_the_keyboard_again_after_tab_in_what_was_over_it() {
    let windows = [
        Open::Click(&["Settings"]),
        Open::Click(&["Help", "About Local Notebook"]),
        Open::Click(&["Help", "Keyboard shortcuts and help"]),
        Open::Click(&["File", "New note…"]),
        Open::Click(&["File", "Rename note…"]),
        Open::Click(&["AI", "Connection…"]),
        Open::Shortcut(Modifiers::COMMAND | Modifiers::SHIFT, Key::K),
        Open::Shortcut(Modifiers::COMMAND, Key::K),
    ];
    let mut lost = Vec::new();
    for window in windows {
        for modifiers in [Modifiers::NONE, Modifiers::SHIFT] {
            // Once, and more than once around the longest of them (the palette).
            for times in [1, 70] {
                let vault = vault("keyboard-around");
                let mut harness = writing(&vault);
                caret_after(&mut harness, "tarefa");
                open(&mut harness, window);
                for _ in 0..times {
                    harness.key_press_modifiers(modifiers, Key::Tab);
                    harness.run_steps(2);
                }
                press(&mut harness, Modifiers::NONE, Key::Escape);
                assert!(!app(&mut harness).something_is_up_for_test(), "{window:?} is still open");
                text(&mut harness, "Q");
                if !app(&mut harness).vault.buffer.contains("tarefaQ") {
                    lost.push(format!("{window:?}, {modifiers:?} Tab, {times}"));
                }
            }
        }
    }
    assert!(lost.is_empty(), "the note did not get the keyboard back:\n{}", lost.join("\n"));
}

/// `Shift+Tab` held down over the note: the keys that arrive while the keyboard passes by the source are not the note's.
#[test]
fn a_tab_held_down_does_not_indent_the_note_behind() {
    for modifiers in [Modifiers::NONE, Modifiers::SHIFT] {
        let vault =
            Scratch::new("keyboard-held-tab", &[("Nota.md", "- um\n  - [ ] sub\n"), ("Outra.md", "# Outra\n"), ("Terceira.md", "# Terceira\n")]);
        let mut harness = writing(&vault);
        app(&mut harness).vault.view = ViewMode::Edit;
        harness.run_steps(2);
        caret_after(&mut harness, "sub");
        let before = app(&mut harness).vault.buffer.clone();
        open(&mut harness, Open::Click(&["Settings"]));
        harness.input_mut().events.push(egui::Event::ModifiersChanged(modifiers));
        for _ in 0..60 {
            harness.input_mut().events.push(egui::Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: true, modifiers });
            harness.step();
            assert_eq!(app(&mut harness).vault.buffer, before, "{modifiers:?} Tab reached the note");
        }
        harness.input_mut().events.push(egui::Event::ModifiersChanged(Modifiers::NONE));
        harness.run_steps(3);
        let focused = harness.ctx.memory(|memory| memory.focused()).expect("a control of the window");
        assert!(!behind(&harness, focused), "the keyboard stayed behind the Settings");
        press(&mut harness, Modifiers::NONE, Key::Escape);
        text(&mut harness, "Q");
        assert!(app(&mut harness).vault.buffer.contains("subQ"), "the note did not get the keyboard back");
    }
}

/// The review and the Help over the same note, opened in either order: with the Help closed the keys are the review's,
/// and with the review closed they are the note's.
#[test]
fn closing_the_help_leaves_the_keys_to_the_review() {
    let help = Open::Click(&["Help", "Keyboard shortcuts and help"]);
    let reviews = [Open::Click(&["Review", "Review the whole vault"]), Open::Click(&["1 card due"])];
    for review in reviews {
        for order in [[help, review], [review, help]] {
            let vault = vault("keyboard-review-help");
            let mut harness = writing(&vault);
            caret_after(&mut harness, "tarefa");
            let before = app(&mut harness).vault.buffer.clone();
            for way_in in order {
                open(&mut harness, way_in);
            }
            press(&mut harness, Modifiers::NONE, Key::Escape);
            assert!(!app(&mut harness).window_in_front_for_test() && app(&mut harness).review_for_test().open, "{order:?}");
            text(&mut harness, " ");
            press(&mut harness, Modifiers::NONE, Key::Space);
            assert!(app(&mut harness).review_for_test().progress_for_test().1, "Space did not reveal the card: {order:?}");
            text(&mut harness, "3");
            press(&mut harness, Modifiers::NONE, Key::Num3);
            assert_eq!(app(&mut harness).review_for_test().progress_for_test().3, 1, "3 did not grade the card: {order:?}");
            assert_eq!(app(&mut harness).vault.buffer, before, "{order:?}");
            press(&mut harness, Modifiers::NONE, Key::Escape);
            assert!(!app(&mut harness).something_is_up_for_test());
            text(&mut harness, "Q");
            assert!(app(&mut harness).vault.buffer.contains("tarefaQ"), "the note did not get the keyboard back: {order:?}");
        }
    }
}

/// Another deck, or the review started again, is the same review for the note under it.
#[test]
fn another_deck_does_not_forget_the_note() {
    let again: [&[&str]; 2] = [&["Deck", "Nota ("], &["Review", "Review the whole vault"]];
    for again in again {
        let vault = vault("keyboard-deck");
        let mut harness = writing(&vault);
        caret_after(&mut harness, "tarefa");
        open(&mut harness, Open::Click(&["Review", "Review the whole vault"]));
        for name in again {
            click(&mut harness, name);
        }
        press(&mut harness, Modifiers::NONE, Key::Escape);
        assert!(!app(&mut harness).something_is_up_for_test(), "{again:?}");
        text(&mut harness, "Q");
        assert!(app(&mut harness).vault.buffer.contains("tarefaQ"), "{again:?}");
    }
}

/// A screen reader presses the X of the review while another control of the panel has the keyboard: both are gone.
#[test]
fn the_note_has_the_keyboard_after_a_screen_reader_closes_the_review() {
    let vault = vault("keyboard-reader");
    let mut harness = writing(&vault);
    caret_after(&mut harness, "tarefa");
    open(&mut harness, Open::Click(&["Review", "Review the whole vault"]));
    harness.get_by_label_contains("Reveal").focus();
    harness.run_steps(2);
    harness.get_all_by_role_and_label(Role::Button, "Close").last().expect("the X of the panel").click_accesskit();
    harness.run_steps(4);
    assert!(!app(&mut harness).something_is_up_for_test());
    text(&mut harness, "Q");
    assert!(app(&mut harness).vault.buffer.contains("tarefaQ"));
}

/// `Esc` closes the find bar before the window beside the note, wherever in the bar the keyboard is; `Enter` walks the
/// matches and leaves the keyboard in the field.
#[test]
fn the_find_bar_beside_the_help_has_its_keys() {
    let reading = || {
        let vault = Scratch::new("keyboard-bar", &[("Nota.md", "# Nota\n\nlacuna, lacuna e lacuna\n")]);
        let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Read);
        app(&mut harness).open_window_for_test(WindowForTest::Help);
        harness.run_steps(4);
        press(&mut harness, Modifiers::COMMAND, Key::F);
        text(&mut harness, "lacuna");
        harness.run_steps(2);
        assert_eq!(app(&mut harness).vault.find.total, 3);
        (vault, harness)
    };
    let (_vault, mut harness) = reading();
    for (modifiers, current) in [(Modifiers::NONE, 1), (Modifiers::NONE, 2), (Modifiers::NONE, 0), (Modifiers::SHIFT, 2)] {
        press(&mut harness, modifiers, Key::Enter);
        assert_eq!(app(&mut harness).vault.find.current, current, "{modifiers:?} Enter");
    }
    text(&mut harness, "s");
    assert_eq!(app(&mut harness).vault.find.query, "lacunas", "Enter took the keyboard from the field");

    for step in ["Enter", "Next match", "Close the find bar", "a click"] {
        let (_vault, mut harness) = reading();
        match step {
            "Enter" => press(&mut harness, Modifiers::NONE, Key::Enter),
            "a click" => click(&mut harness, "Next match"),
            control => {
                harness.get_by_label(control).focus();
                harness.run_steps(2);
            }
        }
        press(&mut harness, Modifiers::NONE, Key::Escape);
        assert!(!app(&mut harness).vault.find.open, "{step}: Esc left the bar open");
        assert!(app(&mut harness).window_in_front_for_test(), "{step}: Esc closed the Help first");
        press(&mut harness, Modifiers::NONE, Key::Escape);
        assert!(!app(&mut harness).window_in_front_for_test(), "{step}");
    }
}

/// A note at random opens at its start for who was writing, by the palette as by its own key.
#[test]
fn a_random_note_opens_at_its_start_by_the_palette_too() {
    for way_in in [Open::Shortcut(Modifiers::COMMAND, Key::R), Open::Palette("Random")] {
        let vault = vault("keyboard-random");
        let mut harness = writing(&vault);
        let before = app(&mut harness).vault.active.clone();
        open(&mut harness, way_in);
        assert_ne!(app(&mut harness).vault.active, before);
        text(&mut harness, "Q");
        let buffer = app(&mut harness).vault.buffer.clone();
        assert!(buffer.starts_with('Q'), "{way_in:?}: {buffer:?}");
    }
}

/// The calendar, the connections and the diagnostics come up over the note: opened by the palette, the note does not get
/// the keyboard under them, and it does when they close.
#[test]
fn the_vaults_windows_do_not_leave_the_keyboard_behind_them() {
    for (command, menu) in
        [("Show the calendar", "Show the calendar"), ("Show the conn", "Show the connections"), ("Vault diag", "Vault diagnostics")]
    {
        for way_in in [Open::Palette(command), Open::Click(&["View"])] {
            let vault = vault("keyboard-vault-window");
            let mut harness = writing(&vault);
            caret_after(&mut harness, "tarefa");
            let before = app(&mut harness).vault.buffer.clone();
            open(&mut harness, way_in);
            if matches!(way_in, Open::Click(_)) {
                click(&mut harness, menu);
            }
            assert!(harness.query_all_by_label("Close window").next().is_some(), "{command} did not open by {way_in:?}");
            text(&mut harness, "Z");
            assert_eq!(app(&mut harness).vault.buffer, before, "typed in the note behind {command}");
            close(&mut harness, X);
            text(&mut harness, "Q");
            assert!(app(&mut harness).vault.buffer.contains("tarefaQ"), "the note did not get the keyboard back from {command}, {way_in:?}");
            // The `Tab` of who looks for the window's controls does not indent the note.
            let before = app(&mut harness).vault.buffer.clone();
            open(&mut harness, Open::Palette(command));
            press(&mut harness, Modifiers::NONE, Key::Tab);
            assert_eq!(app(&mut harness).vault.buffer, before, "Tab indented the note behind {command}");
        }
    }
}

/// Another window beside the note does not keep the keyboard of the one that closes from who was writing.
#[test]
fn a_window_that_stays_open_beside_the_note_does_not_hold_the_keyboard() {
    let menus: [&[&str]; 4] =
        [&["View", "Show the calendar"], &["View", "Show the connections"], &["View", "Vault diagnostics"], &["Help", "Keyboard shortcuts and help"]];
    let settings = Open::Click(&["Settings"]);
    let review = Open::Click(&["Review", "Review the whole vault"]);
    let mut lost = Vec::new();
    for menu in menus {
        for over in [settings, review] {
            let vault = vault("keyboard-stays");
            let mut harness = writing(&vault);
            for name in menu {
                click(&mut harness, name);
            }
            harness.get_by_role(Role::MultilineTextInput).focus();
            harness.run_steps(3);
            caret_after(&mut harness, "tarefa");
            open(&mut harness, over);
            // The review under the Help: the Help is the first that `Esc` closes.
            let help = app(&mut harness).window_in_front_for_test() && matches!(over, Open::Click(["Review", ..]));
            if help {
                click(&mut harness, "Close");
            } else {
                press(&mut harness, Modifiers::NONE, Key::Escape);
            }
            assert!(harness.query_all_by_label("Close window").next().is_some(), "{menu:?} closed");
            text(&mut harness, "Q");
            // The review took the note from the Help when it started: it waits for the Help to close.
            if help {
                press(&mut harness, Modifiers::NONE, Key::Escape);
                text(&mut harness, "Q");
            }
            if !app(&mut harness).vault.buffer.contains("tarefaQ") {
                lost.push(format!("{menu:?}, {over:?}"));
            }
        }
    }
    assert!(lost.is_empty(), "the note did not get the keyboard back:\n{}", lost.join("\n"));
}

/// Whoever goes from the note to the review with the Help open is reviewing when the Help closes.
#[test]
fn a_click_in_the_review_under_the_help_keeps_the_digits_out_of_the_note() {
    let vault = vault("keyboard-reveal");
    let mut harness = writing(&vault);
    // Room for the review beside the Help.
    harness.set_size(egui::vec2(1900.0, 900.0));
    harness.run_steps(2);
    open(&mut harness, Open::Click(&["Review", "Review the whole vault"]));
    harness.get_by_role(Role::MultilineTextInput).click();
    harness.run_steps(3);
    caret_after(&mut harness, "tarefa");
    let before = app(&mut harness).vault.buffer.clone();
    open(&mut harness, Open::Click(&["Help", "Keyboard shortcuts and help"]));
    click(&mut harness, "Reveal");
    assert!(app(&mut harness).review_for_test().progress_for_test().1, "the click did not reveal the card");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(!app(&mut harness).window_in_front_for_test());
    text(&mut harness, "3");
    press(&mut harness, Modifiers::NONE, Key::Num3);
    assert_eq!(app(&mut harness).vault.buffer, before, "the digit went into the note");
    assert_eq!(app(&mut harness).review_for_test().progress_for_test().3, 1, "3 did not grade the card");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    text(&mut harness, "Q");
    assert!(app(&mut harness).vault.buffer.contains("tarefaQ"), "the note did not get the keyboard back from the review");
}

/// `Tab` and `Esc` in one frame, as a slow frame gets them: the window is gone, and there is nothing to go around in.
#[test]
fn a_tab_in_the_frame_the_window_closes_does_not_take_the_keyboard() {
    let vault = vault("keyboard-tab-escape");
    let mut harness = writing(&vault);
    caret_after(&mut harness, "tarefa");
    open(&mut harness, Open::Click(&["Settings"]));
    for key in [Key::Tab, Key::Escape] {
        harness.input_mut().events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    }
    harness.step();
    harness.run_steps(4);
    assert!(!app(&mut harness).window_in_front_for_test());
    text(&mut harness, "Q");
    assert!(app(&mut harness).vault.buffer.contains("tarefaQ"));
}

/// A find bar that the source view does not show takes no `Esc`.
#[test]
fn a_find_bar_out_of_sight_does_not_take_the_escape() {
    let vault = vault("keyboard-bar-hidden");
    let mut harness = quiet_shell_on(&vault, "Nota.md", ViewMode::Edit);
    app(&mut harness).vault.find.open();
    app(&mut harness).vault.search.open = true;
    app(&mut harness).open_window_for_test(WindowForTest::Help);
    harness.run_steps(4);
    harness.query_all_by_role(Role::TextInput).last().expect("the search field").focus();
    harness.run_steps(2);
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(!app(&mut harness).window_in_front_for_test(), "Esc went to the bar nobody sees");
}

/// A day of the calendar opens its note and closes the calendar, and the note has the keyboard, whoever had it before.
#[test]
fn a_day_of_the_calendar_closes_it_and_the_note_has_the_keyboard() {
    for from_the_note in [true, false] {
        let vault = vault("keyboard-day");
        let mut harness = if from_the_note { writing(&vault) } else { quiet_shell_on(&vault, "Nota.md", ViewMode::Edit) };
        open(&mut harness, Open::Click(&["View", "Show the calendar"]));
        click(&mut harness, "15");
        let note = app(&mut harness).vault.active.clone().and_then(|path| path.file_stem().map(|name| name.to_string_lossy().into_owned()));
        assert!(note.as_deref().is_some_and(|name| name.ends_with("-15")), "{note:?}");
        assert!(harness.query_all_by_label("Close window").next().is_none(), "the calendar is still open");
        text(&mut harness, "Q");
        assert!(app(&mut harness).vault.buffer.contains('Q'), "from the note: {from_the_note}");
    }
}
