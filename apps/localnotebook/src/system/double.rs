//! What the tests get in the place of the system (see `system.rs`).

use std::path::PathBuf;
use std::sync::Arc;

use craft_update::Paths;
use craft_update::updater::Updater;
use localnotebook_ai::{Connection, Msg, Stream};

use crate::scratch;

const NO_NETWORK: &str = "a test has no network";

thread_local! {
    /// One per test: what a test saves, it reads back.
    static CONFIG: PathBuf = scratch::folder("config");
}

pub fn config_dir() -> Option<PathBuf> {
    Some(CONFIG.with(Clone::clone))
}

/// An updater with folders of its own, and no network: a check fails.
pub fn updater() -> Updater {
    Updater::new(&crate::suite_entry::APP, env!("CARGO_PKG_VERSION"))
        .with_paths(Paths::under(&scratch::folder("updater")))
        .with_source(Arc::new(|| Err(NO_NETWORK.into())))
}

pub fn connections() -> Result<Vec<Connection>, String> {
    Ok(Vec::new())
}

/// Saved nowhere: no file, no keychain.
pub fn save_connection(_connection: &Connection, _key: &str) -> Result<(), String> {
    Ok(())
}

pub fn models(_connection: &Connection, _key: &str) -> Result<Vec<String>, String> {
    Err(NO_NETWORK.into())
}

/// An answer that failed already.
pub fn ask(_connection: Connection, _history: Vec<Msg>) -> Stream {
    let (_, deltas) = std::sync::mpsc::channel();
    let (tell, done) = std::sync::mpsc::channel();
    let _ = tell.send(Err(NO_NETWORK.into()));
    Stream::from_parts(deltas, done, Arc::default())
}

/// Nothing starts.
pub fn start_program(_command: std::process::Command) -> std::io::Result<()> {
    Ok(())
}

/// Nothing: the tests of `legacy.rs` move folders of their own. (`main`, which calls it, is not run by a test.)
pub fn migrate_old_names() {}
