//! What the app reaches of the computer of whoever uses it: the settings folder, the updater (its network, its
//! folders and its window lock), the folders and the keychain keys of the old name, the saved AI connection with its
//! key and its provider, and the programs it starts (the desktop's opener).
//!
//! The tests get `double.rs` in the place of `real.rs`: the same functions, over temporary folders and memory. The
//! real ones are not even compiled there, so no test can write the person's settings, move their folders, read their
//! keychain, take the real `window.lock` or open a program (`system_tests.rs` refuses a way to the system anywhere
//! else).

use std::ffi::OsString;
use std::path::PathBuf;

#[cfg(test)]
mod double;
#[cfg(not(test))]
mod real;

#[cfg(test)]
pub use double::{ask, config_dir, connections, migrate_old_names, models, save_connection, start_program, updater};
#[cfg(not(test))]
pub use real::{ask, config_dir, connections, migrate_old_names, models, save_connection, start_program, updater};

/// The platform's folder for the settings of every program, from the values of `APPDATA`, `XDG_CONFIG_HOME` and
/// `HOME`: `%APPDATA%` on Windows, `~/Library/Application Support` on macOS, `$XDG_CONFIG_HOME` or `~/.config`
/// elsewhere. The app's own folder goes inside it.
fn config_under(appdata: Option<OsString>, xdg_config: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let home = home.map(PathBuf::from);
    if cfg!(windows) {
        appdata.map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home.map(|home| home.join("Library").join("Application Support"))
    } else {
        xdg_config.filter(|dir| !dir.is_empty()).map(PathBuf::from).or_else(|| home.map(|home| home.join(".config")))
    }
}

#[cfg(test)]
#[path = "system_tests.rs"]
mod tests;
