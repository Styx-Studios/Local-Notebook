//! `Ctrl+Z` belongs to the note on screen: whatever put another text in the editor, undoing never brings back the text
//! of a note in another one (the autosave would write it there).

use egui::accesskit::Role;
use egui::{Key, Modifiers};

use super::*;
use crate::app::{LocalApp, WindowForTest};
use crate::vault_state::ViewMode;

fn app(harness: &mut Shell) -> &mut LocalApp {
    harness.state_mut().as_mut().expect("built")
}

fn vault(tag: &str) -> Scratch {
    Scratch::new(tag, &[("Alfa.md", "# Alfa\n\n- [ ] tarefa de alfa\n"), ("Beta.md", "# Beta\n\nveja [[Beta]]\n")])
}

/// The note in the source, with the keyboard, and one undo point of its own.
fn writing(vault: &Scratch, note: &str) -> Shell {
    let mut harness = quiet_shell_on(vault, note, ViewMode::Edit);
    harness.get_by_role(Role::MultilineTextInput).focus();
    harness.run_steps(3);
    assert!(harness.get_by_role(Role::MultilineTextInput).is_focused());
    harness
}

fn press(harness: &mut Shell, modifiers: Modifiers, key: Key) {
    harness.key_press_modifiers(modifiers, key);
    harness.run_steps(2);
}

fn text(harness: &mut Shell) -> String {
    app(harness).vault.buffer.clone()
}

/// What puts another text in the editor that the person did not type there.
type Change = fn(&mut LocalApp, &Scratch);

#[test]
fn undo_never_brings_back_what_the_editor_showed_before() {
    let changes: [(&str, Change); 9] = [
        ("another note", |app, vault| app.vault.open_note(&vault.0.join("Beta.md"))),
        ("back", |app, vault| {
            app.vault.open_note(&vault.0.join("Beta.md"));
            app.vault.go_back();
            app.vault.go_forward();
        }),
        ("changed outside", |app, vault| {
            std::fs::write(vault.0.join("Alfa.md"), "# Alfa de fora\n").expect("another program");
            app.vault.reload().expect("reload");
            app.vault.reload_open_note();
        }),
        ("discarded", |app, _| {
            app.vault.buffer.push_str("rascunho");
            app.vault.touch();
            app.vault.discard_changes();
            // As if it had been read so: the text before is not the one of the undo point.
            app.vault.reload_open_note();
        }),
        ("conflict", |app, vault| {
            app.vault.buffer.push_str("meu");
            app.vault.touch();
            std::fs::write(vault.0.join("Alfa.md"), "# Alfa de fora\n").expect("another program");
            app.vault.save().expect("a conflict copy");
        }),
        ("another vault", |app, vault| {
            let other = vault.0.join("Outro");
            std::fs::create_dir_all(&other).expect("the other vault");
            std::fs::write(other.join("Gama.md"), "# Gama\n").expect("its note");
            app.open_vault_for_test(other);
        }),
        ("new note", |app, _| {
            app.vault.create_note_with("Nova", "# Nova\n", None).expect("created");
        }),
        ("renamed, with its own links", |app, vault| {
            app.vault.open_note(&vault.0.join("Beta.md"));
            app.vault.rename_active("Delta").expect("renamed");
        }),
        ("an agent's note", |app, vault| {
            app.vault.open_note(&vault.0.join("Beta.md"));
            app.vault.replace_buffer("# Beta do agente\n".into());
        }),
    ];
    for (what, change) in changes {
        let vault = vault("undo");
        let mut harness = writing(&vault, "Alfa.md");
        change(app(&mut harness), &vault);
        harness.run_steps(3);
        harness.get_by_role(Role::MultilineTextInput).focus();
        harness.run_steps(2);
        let shown = text(&mut harness);
        for (modifiers, key) in [(Modifiers::COMMAND, Key::Z), (Modifiers::COMMAND, Key::Z), (Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)] {
            press(&mut harness, modifiers, key);
            assert_eq!(text(&mut harness), shown, "{what}: {modifiers:?} {key:?}");
        }
        // What is typed from here on is undone, and stops at the note as it was shown.
        harness.event(egui::Event::Text("digitado".into()));
        harness.run_steps(2);
        assert_ne!(text(&mut harness), shown, "{what}");
        press(&mut harness, Modifiers::COMMAND, Key::Z);
        assert_eq!(text(&mut harness), shown, "{what}: the undo of what was typed");
    }
}

/// The source alone and the source beside the reading are one editor: a note that opens in one of them leaves nothing of
/// the note before for the other.
#[test]
fn undo_never_brings_back_another_note_through_a_change_of_view() {
    use ViewMode::{Edit, Read, Split};
    // The view the first note is written in, the ones the second passes through, and the one that undoes.
    let paths: [&[ViewMode]; 8] = [
        &[Split, Edit, Split],
        &[Edit, Split, Edit],
        &[Split, Split, Edit],
        &[Edit, Edit, Split],
        &[Split, Read, Split],
        &[Edit, Read, Edit],
        &[Split, Read, Edit],
        &[Edit, Read, Split],
    ];
    for path in paths {
        for typed in [false, true] {
            let vault = vault("undo-views");
            let mut harness = writing(&vault, "Alfa.md");
            let show = |harness: &mut Shell, view: ViewMode| {
                app(harness).vault.view = view;
                harness.run_steps(3);
            };
            show(&mut harness, path[0]);
            harness.get_by_role(Role::MultilineTextInput).focus();
            harness.run_steps(2);
            if typed {
                harness.event(egui::Event::Text("digitado".into()));
                harness.run_steps(2);
            }
            show(&mut harness, path[1]);
            app(&mut harness).vault.open_note(&vault.0.join("Beta.md"));
            harness.run_steps(3);
            show(&mut harness, path[2]);
            harness.get_by_role(Role::MultilineTextInput).focus();
            harness.run_steps(2);
            let shown = text(&mut harness);
            assert!(shown.contains("Beta"));
            for _ in 0..3 {
                press(&mut harness, Modifiers::COMMAND, Key::Z);
                assert_eq!(text(&mut harness), shown, "{path:?}, typed: {typed}");
            }
        }
    }
}

/// What was typed is undone in the other view of the same note, too: it is one history.
#[test]
fn undo_goes_on_in_the_other_view_of_the_same_note() {
    let vault = vault("undo-same");
    let mut harness = writing(&vault, "Alfa.md");
    let shown = text(&mut harness);
    harness.event(egui::Event::Text("digitado".into()));
    harness.run_steps(2);
    app(&mut harness).vault.view = ViewMode::Split;
    harness.run_steps(3);
    harness.get_by_role(Role::MultilineTextInput).focus();
    harness.run_steps(2);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(text(&mut harness), shown);
}

/// What the app writes in the open note for the person is undone like something typed.
#[test]
fn undo_takes_back_what_the_app_wrote_in_the_open_note() {
    let edits: [(&str, fn(&mut Shell)); 5] = [
        ("a completed link", |harness| {
            harness.event(egui::Event::Text("[[Be".into()));
            harness.run_steps(2);
            assert!(app(harness).vault.completion.is_some());
            press(harness, Modifiers::NONE, Key::Enter);
            assert!(text(harness).contains("[[Beta]]"));
        }),
        ("a command", |harness| {
            harness.event(egui::Event::Text("/h1".into()));
            harness.run_steps(2);
            assert!(app(harness).vault.slash.is_some());
            press(harness, Modifiers::NONE, Key::Enter);
            assert!(!text(harness).contains("/h1"));
        }),
        ("a task", |harness| {
            assert!(app(harness).vault.toggle_task(0));
        }),
        ("the answer of the AI, or an agent's text", |harness| {
            let longer = format!("{}\nresposta", text(harness));
            app(harness).vault.replace_buffer(longer);
        }),
        ("bold", |harness| press(harness, Modifiers::COMMAND, Key::B)),
    ];
    for (what, edit) in edits {
        let vault = vault("undo-edits");
        let mut harness = writing(&vault, "Alfa.md");
        let end = text(&mut harness).len();
        app(&mut harness).vault.pending_selection = Some(localnotebook_editor::Selection::caret(end));
        harness.run_steps(2);
        let before = text(&mut harness);
        edit(&mut harness);
        harness.run_steps(2);
        assert_ne!(text(&mut harness), before, "{what} did nothing");
        for _ in 0..4 {
            press(&mut harness, Modifiers::COMMAND, Key::Z);
        }
        assert_eq!(text(&mut harness), before, "{what}");
    }
}

/// The caret of the note before means nothing in the one that opens: what is typed goes to its start.
#[test]
fn a_note_opens_without_the_caret_of_the_one_before() {
    let vault = vault("undo-caret");
    let mut harness = writing(&vault, "Alfa.md");
    let end = text(&mut harness).len();
    app(&mut harness).vault.pending_selection = Some(localnotebook_editor::Selection::new(2, end));
    harness.run_steps(2);
    app(&mut harness).vault.open_note(&vault.0.join("Beta.md"));
    harness.run_steps(2);
    let shown = text(&mut harness);
    harness.event(egui::Event::Text("x".into()));
    harness.run_steps(2);
    assert_eq!(text(&mut harness), format!("x{shown}"));

    // A search result says where the caret goes, and that wins.
    app(&mut harness).vault.show_result(&vault.0.join("Alfa.md"), Some(3));
    harness.run_steps(2);
    harness.event(egui::Event::Text("y".into()));
    harness.run_steps(2);
    assert_eq!(text(&mut harness), "# Alfa\n\ny- [ ] tarefa de alfa\n");
}

/// The field of a dialog that opens again starts over: `Ctrl+Z` does not bring the name typed the last time.
#[test]
fn the_name_of_a_dialog_is_not_the_one_of_the_last_time() {
    for dialog in [WindowForTest::Rename, WindowForTest::NewNote] {
        let vault = vault("undo-dialog");
        let mut harness = writing(&vault, "Alfa.md");
        let value = |harness: &Shell| harness.get_by_role_and_label(Role::TextInput, "Note name").value().unwrap_or_default();
        app(&mut harness).open_window_for_test(dialog);
        harness.run_steps(3);
        harness.event(egui::Event::Text("de antes".into()));
        harness.run_steps(8);
        assert!(value(&harness).contains("de antes"));
        harness.key_press(Key::Escape);
        harness.run_steps(3);
        app(&mut harness).vault.open_note(&vault.0.join("Beta.md"));
        app(&mut harness).open_window_for_test(dialog);
        harness.run_steps(3);
        let shown = value(&harness);
        for _ in 0..3 {
            press(&mut harness, Modifiers::COMMAND, Key::Z);
        }
        assert_eq!(value(&harness), shown, "{dialog:?}");
    }
}
