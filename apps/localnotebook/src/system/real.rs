//! The system itself. Not compiled in the tests (see `system.rs`).

use std::path::{Path, PathBuf};

use craft_update::updater::Updater;
use localnotebook_ai::{APP as AI_APP, Connection, Msg, Stream};

use crate::legacy;
use crate::suite_entry::APP;

/// The platform's folder for settings (the app's own goes inside it).
pub fn config_dir() -> Option<PathBuf> {
    super::config_under(std::env::var_os("APPDATA"), std::env::var_os("XDG_CONFIG_HOME"), std::env::var_os("HOME"))
}

/// The updater of the app: GitHub, and the person's folder of downloads with its `window.lock`.
pub fn updater() -> Updater {
    Updater::new(&APP, env!("CARGO_PKG_VERSION"))
}

/// The AI connections the person saved.
pub fn connections() -> Result<Vec<Connection>, String> {
    localnotebook_ai::connections()
}

/// Saves the connection, with its key in the OS keychain.
pub fn save_connection(connection: &Connection, key: &str) -> Result<(), String> {
    connection.set_key(&AI_APP, key)?;
    localnotebook_ai::save(std::slice::from_ref(connection))
}

/// The provider's list of models; it waits for the answer.
pub fn models(connection: &Connection, key: &str) -> Result<Vec<String>, String> {
    localnotebook_ai::models(connection, key)
}

/// Sends a question to the provider.
pub fn ask(connection: Connection, history: Vec<Msg>) -> Stream {
    Stream::start(connection, history)
}

/// Starts a program of the desktop (what opens a file or shows a folder) and does not wait for it.
pub fn start_program(mut command: std::process::Command) -> std::io::Result<()> {
    command.spawn().map(drop)
}

/// Moves every old-named folder to its new name, then copies the keychain keys. Called before anything reads or makes
/// those folders; never fails (what can't be moved is reported and tried again next start).
pub fn migrate_old_names() {
    for new in current_dirs() {
        legacy::migrate_from_old_name(&new);
    }
    // The connections file moved with its folder; the keys live in the keychain, under the old service name.
    localnotebook_ai::migrate_legacy_keys();
}

/// The folders this version reads and writes, which an old-named twin may sit beside: the settings, the AI
/// connections, and the updater's and the portable ones, which follow the executable.
fn current_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = legacy::config_dir().into_iter().chain(localnotebook_ai::data_dir()).collect();
    if let Ok(exe) = std::env::current_exe() {
        dirs.extend(legacy::dirs_beside(Path::new(&exe)));
    }
    dirs
}
