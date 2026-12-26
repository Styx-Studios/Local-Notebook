//! Local Notebook - notes, wikilinks and attachments in a plain folder (Rust + egui, no account,
//! no telemetry, no third-party servers).
//!
//! Usage: `localnotebook [--version] [--help]`. A born app adds its own arguments here.
//!
//! On Windows, release builds are GUI-subsystem programs: launching the app opens no console
//! window. Their `--help` / `--version` output then has no console to go to; use a debug build or
//! a terminal that captures the child's output.
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]
// `unsafe` is denied for the whole crate (the workspace's `unsafe_code = "deny"`); the one
// exception is the `remove_var` at the top of `main`, allowed there alone. Not `forbid`: that would
// not let even that one through.
#![deny(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod ai_ui;
mod app;
mod automation;
mod calendar;
mod chat_notes;
mod completions;
mod connections;
mod diagnostics_ui;
mod editor;
mod editor_keys;
mod find;
mod flashcards;
mod fonts;
mod history;
mod i18n;
mod images;
mod legacy;
mod live;
mod opener;
mod panels;
mod pickers;
mod prefs;
mod review_ui;
#[cfg(test)]
mod scratch;
mod sidebar;
mod slash;
mod suite_entry;
mod system;
mod templates;
mod theme;
mod vault_state;
mod watcher;

#[cfg(test)]
mod ui_tests;

use std::io::Write;

use app::LocalApp;
use suite_entry::APP;

/// Reverse-DNS app id: the Wayland app id, the `.desktop` file and the hicolor icon name. It must
/// match `packaging/linux/com.localobsidian.app.desktop` and the MSI's icon/registry names.
const APP_ID: &str = "com.localobsidian.app";

/// The window, taskbar and Dock icon, committed by `packaging/icons.sh`. The 256 px hicolor entry
/// is the runtime icon; the ICO built from the same SVG is the executable's (see `build.rs`).
fn app_icon() -> egui::IconData {
    let png: &[u8] = include_bytes!("../../../assets/app-icon/hicolor/256x256/apps/com.localobsidian.app.png");
    eframe::icon_data::from_png_bytes(png).unwrap_or_default()
}

const HELP: &str = "\
localnotebook - notes, wikilinks and attachments in a plain folder

USAGE: localnotebook [OPTIONS]

OPTIONS:
  -h, --help       print this help and exit
      --version    print the version and exit

The interface language follows the system's; the About window (Help menu) lets you pick another
one and checks for updates. Updates install from the GitHub releases of Styx-Studios/Local-Notebook.

SCRIPTS AND AI AGENTS:
  localnotebook commands [--search TEXT]         every command as JSON (the palette's ids)
  localnotebook mcp [--connect PORT] [--headless]  the MCP server on stdio; --connect drives a
                                                 running app (`localnotebook --control PORT
                                                 [--control-token TOKEN]`), whose channel answers
                                                 only connections that send its token
                                                 (`localnotebook mcp --help` says where it comes from)
  localnotebook run --in VAULT --script job.json   headless steps, one JSON result per line
";

/// `1440x900` → the two numbers, for the fixed-size QA window.
fn parse_size(size: &str) -> Option<[f32; 2]> {
    let (width, height) = size.split_once('x')?;
    let width: f32 = width.trim().parse().ok()?;
    let height: f32 = height.trim().parse().ok()?;
    (width >= 320.0 && height >= 240.0).then_some([width, height])
}

fn main() -> eframe::Result {
    // The control token's variable leaves the environment first thing, in every mode, so no
    // process the app starts (the system's opener behind a link or an attachment, the updater's
    // helper, the file picker) inherits it; its value goes on by hand: to the window's channel and
    // to `mcp --connect`.
    let token_variable = match automation::control::channel_name() {
        Ok(name) => {
            let value = std::env::var_os(name.env_var());
            // SAFETY: this is the first statement of `main`: no thread of this program exists yet and
            // no static of it starts one, so no other thread reads or writes the environment.
            #[allow(unsafe_code, reason = "the one environment write of the app, before any thread exists")]
            unsafe {
                std::env::remove_var(name.env_var());
            }
            value
        }
        // A constant name: never refused (the channel would then refuse to open, saying why).
        Err(_) => None,
    };
    // Windows: the update helper is a copy of this program started with `--finish-update`. Nothing
    // else runs in that mode, and nothing at all happens off Windows.
    if let Some(result) = craft_update::self_update::finish(&APP, &std::env::args_os().skip(1).collect::<Vec<_>>()) {
        std::process::exit(i32::from(result.is_err()));
    }
    // The product was renamed (Local Obsidian -> Local Notebook): move the old-named folders over
    // once, before anything reads them.
    system::migrate_old_names();
    // Nothing but these flags is accepted: a born app grows its own arguments here (a library
    // directory, files to import, .) and rejects what it does not know.
    // Agent-native: `mcp`, `run` e `commands` saem antes da janela; o `--control PORT` e as
    // raízes de automação saem dos args antes do parser da janela.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = automation::cli::run(&args, token_variable.clone()) {
        std::process::exit(code);
    }
    let launch = match automation::launch::parse(&args) {
        Ok(launch) => launch,
        Err(e) => {
            eprintln!("{}: {e}", APP.id);
            std::process::exit(2);
        }
    };
    let roots = match launch.roots.roots() {
        Ok(roots) => roots,
        Err(e) => {
            eprintln!("{}: {e}", APP.id);
            std::process::exit(2);
        }
    };
    let mut unknown = Vec::new();
    for arg in &launch.args {
        match arg.as_str() {
            "--version" => {
                println!("{} {}", APP.id, env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "-h" | "--help" => {
                print!("{HELP}");
                return Ok(());
            }
            other => unknown.push(other.to_string()),
        }
    }
    if !unknown.is_empty() {
        for option in &unknown {
            eprintln!("{}: unknown option `{option}`", APP.id);
        }
        eprintln!("\n{HELP}");
        std::process::exit(2);
    }
    // The control channel (agents, scripts). It listens on loopback before the window, so a taken
    // port or a token that cannot be set up fails here and not in the middle of use; after the
    // arguments, whose mistakes leave by `std::process::exit` and so must come before a token file
    // exists. The token: `--control-token`, else the variable taken above, else a generated one
    // written for the port. The `Control` lives in the app's state; its drop on the way out stops
    // the channel and removes the token file (no `std::process::exit` follows).
    let control = match launch.control.map(|port| automation::control::Control::start(port, launch.token, token_variable)) {
        None => None,
        Some(Ok(control)) => {
            // Not `eprintln!` once the channel is open: it panics when the write fails, and a panic
            // that does not unwind would leave the token file behind.
            let mut err = std::io::stderr();
            let _ = writeln!(err, "{}: control channel on 127.0.0.1:{}", APP.id, control.port());
            // Where the token is, never the token itself.
            let _ = match control.token_file() {
                Some(file) => writeln!(err, "{}: control token in {}", APP.id, file.display()),
                None => writeln!(err, "{}: control token chosen with --control-token or LOCALNOTEBOOK_CONTROL_TOKEN", APP.id),
            };
            Some(control)
        }
        Some(Err(e)) => {
            eprintln!("{}: {e}", APP.id);
            std::process::exit(1);
        }
    };

    // Who draws the window frame: this is the suite's one decision (the desktop on Windows, macOS
    // and X11; on Wayland, the compositor when it offers server-side decorations, the app on GNOME's
    // Mutter). `LOCALNOTEBOOK_TITLEBAR=app|system` overrides it.
    // The old `LOCALOBSIDIAN_TITLEBAR` still works when the new variable isn't set.
    let prefix = if std::env::var_os("LOCALNOTEBOOK_TITLEBAR").is_none() && std::env::var_os("LOCALOBSIDIAN_TITLEBAR").is_some() {
        craft_window::Prefix::new("LOCALOBSIDIAN")
    } else {
        craft_window::Prefix::new("LOCALNOTEBOOK")
    };
    let choice = craft_window::Choice::probe(prefix);
    let mut viewport = craft_window::decorate(
        egui::ViewportBuilder::default().with_title(APP.name).with_min_inner_size([720.0, 440.0]).with_icon(app_icon()).with_app_id(APP_ID),
        choice.frame(),
    );
    // A fixed window for the QA capture, so two runs can be compared pixel by pixel.
    if let Some(size) = legacy::env_var("QA_SIZE").and_then(|size| parse_size(&size)) {
        viewport = viewport.with_inner_size(size);
    }
    let frame = choice.into_frame();
    let mut options = eframe::NativeOptions { viewport, ..Default::default() };
    // Before the window exists: on Windows, never Vulkan, and OpenGL only where DirectX 12 has no
    // usable GPU (see `craft_platform::graphics`).
    craft_platform::graphics::configure(&mut options);
    eframe::run_native(
        APP.name,
        options,
        Box::new(move |cc| {
            let mut app = LocalApp::new(cc, frame);
            app.attach_control(control, roots);
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_id_is_reverse_dns_and_matches_the_desktop_file_name() {
        assert_eq!(APP_ID, "com.localobsidian.app");
        // The suite catalog keeps the packaging id the product shipped with (Local Obsidian's), as it
        // does for the other renamed apps, so an installed copy is still the same app to the system.
        assert_eq!(APP_ID, APP.bundle_id());
    }

    #[test]
    fn help_documents_the_flags_the_parser_accepts() {
        for flag in ["-h", "--help", "--version"] {
            assert!(HELP.contains(flag), "{flag} is parsed but not documented");
        }
    }
}
