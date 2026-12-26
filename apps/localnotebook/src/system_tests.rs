//! The tests stay out of the system of whoever runs them: its settings, its old-named folders, its keychain, its
//! AI provider, its updates, its dialogs and its programs. Said of the text of the sources, so nothing of the system
//! is read to prove it.

use std::path::{Path, PathBuf};

/// The one file that reaches the system, and the declaration that leaves it out of the test program.
const REAL: &str = "system/real.rs";
const LEFT_OUT: &str = "#[cfg(not(test))]\nmod real;";

/// The ways to the system, as they are written in Rust: the person's folders, the keychain, the saved AI connection,
/// the client that goes to the network, the native dialogs, the programs of the desktop, and an updater, which has the
/// person's folders unless told otherwise.
const REACHES: [&str; 20] = [
    "\"APPDATA\"",
    "\"XDG_CONFIG_HOME\"",
    "\"HOME\"",
    "home_dir(",
    "data_dir(",
    "rfd::",
    "Updater::new(",
    "Paths::for_app(",
    "Paths::per_user(",
    "ai::connections(",
    "ai::save(",
    "ai::models(",
    "ai::ask(",
    "Stream::start",
    ".set_key(",
    "migrate_legacy_keys",
    "local_ai::",
    "process::command(",
    ".spawn()",
    "use localnotebook_ai::{",
];

/// Where one of them is allowed outside [`REAL`], and why no test gets there.
const ALLOWED: [(&str, &str, &str); 4] = [
    ("system/double.rs", "Updater::new(", "the lines after it give it folders of the test's"),
    ("system/double.rs", "use localnotebook_ai::{", "only the types of the answers"),
    ("pickers.rs", "rfd::", "described there; `run`, which shows it, is not compiled in the tests"),
    ("opener.rs", "process::command(", "described there; `system::start_program` starts it, and the double does not"),
];

/// What a test must not do by itself: start a program, open the channel or look for the app with the person's token
/// folder, build the window's app as `main` does, and make a temporary folder that nobody removes.
const NOT_IN_TESTS: [&str; 6] =
    ["Command::new(", "Control::start(", "establish_with_variable(", "reach_app_with_variable(", "LocalApp::new(", "temp_dir()"];

/// The programs a test does start: `cmd`'s `mklink`, for a junction between two folders of the test's, and the test
/// program itself, for one of its tests.
const STARTED: [(&str, &str); 2] = [
    ("automation/session.rs", "std::process::Command::new(\"cmd\")"),
    ("ui_tests/front_tests.rs", "std::process::Command::new(std::env::current_exe()"),
];

fn rs_files(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).expect("a source folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            rs_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

fn code(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines().enumerate().map(|(n, line)| (n + 1, line)).filter(|(_, line)| !line.trim_start().starts_with("//"))
}

fn source(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name);
    std::fs::read_to_string(path).expect("a source file").replace('\r', "")
}

#[test]
fn the_code_that_reaches_the_system_is_not_in_the_test_program() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    let mut found = Vec::new();
    for path in &files {
        let name = path.strip_prefix(&src).expect("inside src").to_string_lossy().replace('\\', "/");
        // The file that may, and these lists.
        if name == REAL || name == "system_tests.rs" {
            continue;
        }
        let text = source(&name);
        for (n, line) in code(&text) {
            let allowed = |what: &str| ALLOWED.iter().any(|(file, reach, _)| *file == name && *reach == what);
            found.extend(REACHES.iter().filter(|what| line.contains(**what) && !allowed(what)).map(|what| format!("{name}:{n}: {what}")));
        }
        if name == "scratch.rs" {
            continue;
        }
        // The files of tests, and the tests at the end of the others.
        let whole = name.ends_with("_tests.rs");
        let tests = if whole { text.as_str() } else { text.split_once("mod tests {").map_or("", |(_, tests)| tests) };
        for (_, line) in code(tests).filter(|(_, line)| !STARTED.iter().any(|(file, start)| *file == name && line.contains(start))) {
            found.extend(NOT_IN_TESTS.iter().filter(|what| line.contains(**what)).map(|what| format!("the tests of {name}: {what}")));
        }
    }
    assert!(found.is_empty(), "reaches the system outside {REAL}:\n{}", found.join("\n"));

    let declared = source("system.rs");
    assert!(declared.contains(LEFT_OUT) && declared.matches("mod real;").count() == 1, "{REAL} is compiled in the tests");
    let double = source("system/double.rs");
    assert_eq!(
        (double.matches("Updater::new(").count(), double.matches(".with_paths(").count(), double.matches(".with_source(").count()),
        (1, 1, 1),
        "the double's updater has the real folders or the network"
    );
    let pickers = source("pickers.rs");
    assert!(pickers.contains("#[cfg(not(test))]\n    fn run("), "the native dialog is compiled in the tests");
}

/// What only the real start may turn on: the settings file, the person's connection and the `LOCALNOTEBOOK_QA_*`
/// variables, which may name a real vault. The app the tests build has none of them.
#[test]
fn only_the_real_start_turns_on_the_settings_the_connection_and_the_capture() {
    let app = source("app.rs");
    let body = |from: &str| app.split_once(from).unwrap_or_else(|| panic!("no `{from}`")).1.split_once("\n    }\n").expect("its end").0.to_owned();
    let new = body("    pub fn new(cc: ");
    for on in ["app.chat.load();", "app.set_up_the_capture("] {
        assert!(new.contains(on), "the real start lost `{on}`");
        assert_eq!(app.matches(on).count(), 1, "`{on}` outside the real start");
    }
    for shared in [body("    fn build(ctx: "), body("    pub(crate) fn for_test(ctx: ")] {
        assert!(!shared.contains("env_var"), "the app of the tests reads the environment");
    }
    // The person's settings file is the one `main` hands over: the app never looks for it.
    assert!(body("    pub(crate) fn for_test(ctx: ").contains("Place::Off"));
    assert!(!app.contains("of_this_run"), "the window looks for the settings file by itself");
    assert!(source("main.rs").contains("Store::open(Place::of_this_run())"));
}

/// The tests that run the program itself do it in one place, away from every folder of the person's.
#[test]
fn the_program_runs_isolated_in_the_tests() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut files = Vec::new();
    rs_files(&tests, &mut files);
    assert!(!files.is_empty());
    for path in files {
        let text = std::fs::read_to_string(&path).expect("a test file");
        let started = code(&text).filter(|(_, line)| line.contains("Command::new(")).count();
        assert!(started <= 1, "{}: the program is started in more than one place", path.display());
        for variable in
            ["APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "LOCAL_AI_TEST_DIR", "CRAFT_UPDATE_TEST_DIR"]
        {
            assert!(started == 0 || text.contains(&format!("\"{variable}\"")), "{}: {variable} is the person's", path.display());
        }
    }
}

/// The settings stay where every version has kept them (these are the folders of the 1.14.8).
#[test]
fn the_settings_folder_is_where_it_has_always_been() {
    let folder = |appdata: Option<&str>, xdg: Option<&str>, home: Option<&str>| {
        super::config_under(appdata.map(Into::into), xdg.map(Into::into), home.map(Into::into))
    };
    if cfg!(windows) {
        let roaming = "C:/Users/someone/AppData/Roaming";
        assert_eq!(folder(Some(roaming), Some("/xdg"), Some("C:/Users/someone")).as_deref(), Some(Path::new(roaming)));
        assert_eq!(folder(None, Some("/xdg"), Some("C:/Users/someone")), None);
    } else if cfg!(target_os = "macos") {
        assert_eq!(folder(None, None, Some("/Users/someone")).as_deref(), Some(Path::new("/Users/someone/Library/Application Support")));
    } else {
        assert_eq!(folder(None, Some("/xdg"), Some("/home/someone")).as_deref(), Some(Path::new("/xdg")));
        assert_eq!(folder(None, Some(""), Some("/home/someone")).as_deref(), Some(Path::new("/home/someone/.config")));
        assert_eq!(folder(None, None, Some("/home/someone")).as_deref(), Some(Path::new("/home/someone/.config")));
        assert_eq!(folder(None, None, None), None);
    }
    let own = if cfg!(any(windows, target_os = "macos")) { "LocalNotebook" } else { "localnotebook" };
    assert!(crate::legacy::config_dir().expect("a folder").ends_with(own));
    // Each variable goes to its own place.
    let call = r#"super::config_under(std::env::var_os("APPDATA"), std::env::var_os("XDG_CONFIG_HOME"), std::env::var_os("HOME"))"#;
    assert!(source(REAL).contains(call), "{REAL}");
}

/// The migration of the old name in the real program: the folders first, then the keys (the pieces are tested in
/// `legacy.rs` and in the `localnotebook-ai` crate, on folders of the tests).
#[test]
fn the_real_migration_moves_every_folder_and_then_copies_the_keys() {
    let real = source(REAL);
    let body = real.split_once("pub fn migrate_old_names() {").expect("the migration").1;
    let place = |what: &str| body.find(what).unwrap_or_else(|| panic!("the migration lost `{what}`"));
    assert!(place("in current_dirs()") < place("legacy::migrate_from_old_name(&new);"));
    assert!(place("legacy::migrate_from_old_name(&new);") < place("localnotebook_ai::migrate_legacy_keys();"));
    for dir in ["legacy::config_dir()", "localnotebook_ai::data_dir()", "legacy::dirs_beside("] {
        assert!(place(dir) > 0);
    }
}

/// The updater of a test takes its window lock in a folder of the test's.
#[test]
fn the_updater_of_a_test_has_no_network_and_folders_of_its_own() {
    let mut updater = super::updater();
    let ctx = egui::Context::default();
    updater.check_now(&ctx);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while *updater.status() == craft_update::updater::Status::Checking {
        assert!(std::time::Instant::now() < deadline, "the check did not end");
        std::thread::sleep(std::time::Duration::from_millis(5));
        updater.tick(&ctx);
    }
    let craft_update::updater::Status::Failed(why) = updater.status() else { panic!("{:?}", updater.status()) };
    assert!(why.contains("a test has no network"), "{why}");
}
