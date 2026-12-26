//! The settings the app remembers between runs: the last vault, the sidebar order, whether the
//! reading view was open, whether the update check runs at startup, and the interface language.
//!
//! One small JSON file in the platform's config folder (`%APPDATA%\LocalNotebook` on Windows,
//! `~/Library/Application Support/LocalNotebook` on macOS, `$XDG_CONFIG_HOME/localnotebook`
//! otherwise). A file that is missing or damaged is not fatal: the defaults are used. The app can be
//! open more than once over the same file, and a newer version may have written it: [`Store`] writes
//! only what changed in its own window, and keeps the rest as it is there.
//! `LOCALNOTEBOOK_NO_PREFS=1` turns the file off (scripted runs).

use std::fs::{self, File, TryLockError};
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use craft_icons::ThemeMode;
use localnotebook_vault::Sort;
use serde_json::{Map, Value};

use crate::vault_state::ViewMode;

/// The file name inside the app's folder.
const FILE: &str = "prefs.json";

/// What an error says when another window keeps the file. The interface translates it.
pub const BUSY: &str = "another window is writing the settings";
/// What an error says when the environment has no folder for settings. The interface translates it.
pub const NO_FOLDER: &str = "there is no folder for settings";

/// The divider between the source and the reading view can be dragged, but not past these: a pane
/// narrower than this is a pane one cannot read.
pub const SPLIT_MIN: f32 = 0.2;
pub const SPLIT_MAX: f32 = 0.8;

/// The reading view's scale: small enough to fit a wide table, large enough to read from far away.
pub const ZOOM_MIN: f32 = 0.8;
pub const ZOOM_MAX: f32 = 1.6;

/// What the app remembers. Every field has a default that is safe to start from.
#[derive(Debug, Clone, PartialEq)]
pub struct Prefs {
    pub last_vault: Option<PathBuf>,
    pub sort: Sort,
    pub view: ViewMode,
    pub sidebar_open: bool,
    /// Whether the outline panel was on screen.
    pub outline_open: bool,
    /// Whether the tag section of the sidebar was unfolded. Collapsed by default: a vault of 148
    /// tags would otherwise bury the tree, which is the way one navigates.
    pub tags_open: bool,
    /// Where the divider between the source and the reading view sits, as a share of the width.
    pub split: f32,
    /// How much the reading view is scaled, 0.8 to 1.6.
    pub zoom: f32,
    /// [`crate::i18n::AUTO`] or a language code.
    pub language: String,
    /// The interface theme (the suite's Automatic/Light/Dark): `system` (follow the OS, the default), `light` or
    /// `dark`. A value this build does not know follows the system.
    pub theme: ThemeMode,
    /// Check for a new release when the app opens, on by default: the updater's card appears when
    /// there is one. Off, that check does not run; "Check for Updates…" in About still does.
    pub check_updates_at_startup: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            last_vault: None,
            sort: Sort::Name,
            view: ViewMode::Edit,
            sidebar_open: true,
            outline_open: false,
            tags_open: false,
            split: 0.5,
            zoom: 1.0,
            language: crate::i18n::AUTO.to_string(),
            theme: ThemeMode::default(),
            check_updates_at_startup: true,
        }
    }
}

impl Prefs {
    /// Each choice on its own: one that is missing, or that isn't written as this version writes it, is the default.
    fn from_fields(value: &Map<String, Value>) -> Self {
        let mut prefs = Self::default();
        prefs.last_vault = value.get("last_vault").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(PathBuf::from);
        prefs.sort = match value.get("sort").and_then(|v| v.as_str()) {
            Some("name-desc") => Sort::NameDesc,
            Some("modified") => Sort::Modified,
            _ => Sort::Name,
        };
        // `preview_open` is the settings file of the first release: a reading view that was on is
        // the Read mode, and one that was off is the editor.
        prefs.view = match value.get("view").and_then(|v| v.as_str()) {
            Some(key) => ViewMode::from_key(key),
            None if value.get("preview_open").and_then(|v| v.as_bool()).unwrap_or(false) => ViewMode::Read,
            None => ViewMode::Edit,
        };
        prefs.sidebar_open = value.get("sidebar_open").and_then(|v| v.as_bool()).unwrap_or(prefs.sidebar_open);
        prefs.outline_open = value.get("outline_open").and_then(|v| v.as_bool()).unwrap_or(prefs.outline_open);
        prefs.tags_open = value.get("tags_open").and_then(|v| v.as_bool()).unwrap_or(prefs.tags_open);
        if let Some(split) = value.get("split").and_then(|v| v.as_f64()) {
            prefs.split = (split as f32).clamp(SPLIT_MIN, SPLIT_MAX);
        }
        if let Some(zoom) = value.get("zoom").and_then(|v| v.as_f64()) {
            prefs.zoom = (zoom as f32).clamp(ZOOM_MIN, ZOOM_MAX);
        }
        if let Some(theme) = value.get("theme").and_then(|v| v.as_str()) {
            prefs.theme = ThemeMode::from_id(theme);
        }
        if let Some(language) = value.get("language").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            prefs.language = language.to_string();
        }
        prefs.check_updates_at_startup = value.get("check_updates_at_startup").and_then(|v| v.as_bool()).unwrap_or(true);
        prefs
    }

    /// Each choice under its name in the file.
    fn fields(&self) -> [(&'static str, Value); 11] {
        let sort = match self.sort {
            Sort::Name => "name",
            Sort::NameDesc => "name-desc",
            Sort::Modified => "modified",
        };
        [
            ("last_vault", self.last_vault.as_ref().map(|path| path.to_string_lossy().into_owned()).into()),
            ("sort", sort.into()),
            ("view", self.view.key().into()),
            ("sidebar_open", self.sidebar_open.into()),
            ("outline_open", self.outline_open.into()),
            ("tags_open", self.tags_open.into()),
            ("split", self.split.into()),
            ("zoom", self.zoom.into()),
            ("language", self.language.as_str().into()),
            ("theme", self.theme.id().into()),
            ("check_updates_at_startup", self.check_updates_at_startup.into()),
        ]
    }
}

/// Where the settings of this run are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    File(PathBuf),
    /// The environment has no folder for them: a save is an error.
    NoFolder,
    /// This run keeps none (`LOCALNOTEBOOK_NO_PREFS`, and the windows the tests build).
    Off,
}

impl Place {
    /// `<config>/LocalNotebook/prefs.json`, or the one in the old-named folder while that folder still waits to be
    /// moved ([`crate::legacy::settings_dir`]).
    pub fn of_this_run() -> Self {
        if crate::legacy::env_var_os("NO_PREFS").is_some() {
            return Self::Off;
        }
        crate::legacy::settings_dir().map_or(Self::NoFolder, |dir| Self::File(dir.join(FILE)))
    }
}

/// What the file holds.
enum OnDisk {
    Nothing,
    /// The choices, and all the file has as it has it: also what this version doesn't know.
    Settings(Prefs, Map<String, Value>),
    /// Something that is not a JSON object.
    Unreadable,
}

fn read(path: &Path) -> Result<OnDisk> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(OnDisk::Nothing),
        Err(e) => return Err(e),
    };
    let settings = serde_json::from_slice::<Map<String, Value>>(&bytes);
    Ok(settings.map_or(OnDisk::Unreadable, |settings| OnDisk::Settings(Prefs::from_fields(&settings), settings)))
}

/// How long a save waits for another window that is saving.
const LOCK_WAIT: Duration = Duration::from_secs(1);

/// The settings file, and what this window last read from it or wrote to it.
#[derive(Debug)]
pub struct Store {
    place: Place,
    saved: Prefs,
}

impl Store {
    /// Reads the file of `place`. Without one the defaults hold.
    pub fn open(place: Place) -> Self {
        let saved = match &place {
            Place::NoFolder | Place::Off => Prefs::default(),
            Place::File(file) => match read(file) {
                Ok(OnDisk::Nothing) => Prefs::default(),
                Ok(OnDisk::Settings(prefs, _)) => prefs,
                Ok(OnDisk::Unreadable) => {
                    log::warn!("prefs: {} is not a settings file; using the defaults", file.display());
                    Prefs::default()
                }
                Err(e) => {
                    log::warn!("prefs: {} could not be read ({e}); using the defaults", file.display());
                    Prefs::default()
                }
            },
        };
        Self { place, saved }
    }

    /// Settings that are `saved` in `place` (tests).
    #[cfg(test)]
    pub fn with(place: Place, saved: Prefs) -> Self {
        Self { place, saved }
    }

    pub fn saved(&self) -> &Prefs {
        &self.saved
    }

    /// Whether `prefs` has a choice that is not in the file yet: a save that failed.
    pub fn is_pending(&self, prefs: &Prefs) -> bool {
        self.saved != *prefs
    }

    /// Writes the choices of `prefs` that changed in this window; the rest stays as the file has it: what another
    /// window saved, a field of a newer version, a theme or a language this one doesn't know. A file that can't be
    /// understood is copied to `prefs.unreadable.json` before it is written over, and one that can't be read is left
    /// alone. After an error everything is still pending: the next save tries it again.
    pub fn save(&mut self, prefs: &Prefs) -> Result<()> {
        self.write(prefs, LOCK_WAIT)
    }

    /// [`Self::save`] without waiting for another window, for the end of the Windows session, whose time is short.
    pub fn save_at_once(&mut self, prefs: &Prefs) -> Result<()> {
        self.write(prefs, Duration::ZERO)
    }

    fn write(&mut self, prefs: &Prefs, wait: Duration) -> Result<()> {
        if !self.is_pending(prefs) {
            return Ok(());
        }
        let file = match &self.place {
            Place::File(file) => file,
            Place::NoFolder => return Err(Error::new(ErrorKind::NotFound, NO_FOLDER)),
            Place::Off => {
                self.saved = prefs.clone();
                return Ok(());
            }
        };
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let _saving = lock(file, wait)?;
        let on_disk = match read(file)? {
            OnDisk::Settings(_, settings) => Some(settings),
            OnDisk::Nothing => None,
            OnDisk::Unreadable => {
                fs::copy(file, file.with_extension("unreadable.json"))?;
                None
            }
        };
        let all = on_disk.is_none();
        let mut settings = on_disk.unwrap_or_default();
        for ((name, ours), (_, before)) in prefs.fields().into_iter().zip(self.saved.fields()) {
            if all || ours != before {
                settings.insert(name.into(), ours);
            }
        }
        let text = serde_json::to_string_pretty(&settings)?;
        localnotebook_vault::write_atomic(file, &text)?;
        self.saved = prefs.clone();
        Ok(())
    }
}

/// One window at a time between reading the file and writing it. The system lets go of the lock with its holder, also
/// after a crash. `None` where the folder's file system has no locks: better to save without one.
fn lock(file: &Path, wait: Duration) -> Result<Option<File>> {
    let lock = File::options().create(true).write(true).truncate(false).open(file.with_extension("lock"))?;
    let started = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(Some(lock)),
            Err(TryLockError::Error(_)) => return Ok(None),
            Err(TryLockError::WouldBlock) if started.elapsed() < wait => std::thread::sleep(Duration::from_millis(10)),
            Err(TryLockError::WouldBlock) => return Err(Error::new(ErrorKind::TimedOut, BUSY)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from_json(value: Value) -> Prefs {
        Prefs::from_fields(value.as_object().expect("an object"))
    }

    fn round_trip(prefs: &Prefs) -> Prefs {
        Prefs::from_fields(&prefs.fields().into_iter().map(|(name, value)| (name.to_string(), value)).collect())
    }

    fn scratch(name: &str) -> PathBuf {
        crate::scratch::folder(name).join(FILE)
    }

    fn prefs(language: &str, theme: ThemeMode) -> Prefs {
        Prefs { language: language.into(), theme, ..Prefs::default() }
    }

    fn load(path: &Path) -> Prefs {
        Store::open(Place::File(path.to_path_buf())).saved().clone()
    }

    fn json(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).expect("the file")).expect("JSON")
    }

    /// The folder is made with the first save, and every choice comes back.
    #[test]
    fn a_first_save_makes_the_folder_and_writes_every_choice() {
        let path = crate::scratch::folder("roundtrip").join("new").join(FILE);
        let prefs = Prefs { zoom: 1.2, last_vault: Some(PathBuf::from("C:/vault")), ..prefs("pt-br", ThemeMode::Dark) };
        let mut store = Store::open(Place::File(path.clone()));
        assert!(store.is_pending(&prefs));
        store.save(&prefs).expect("saved");
        assert!(!store.is_pending(&prefs));
        assert_eq!(load(&path), prefs);
        assert_eq!(json(&path).as_object().map(Map::len), Some(prefs.fields().len()));
    }

    /// A file of the first release says how the note opened in a field of its own, and a save of something else does
    /// not change that.
    #[test]
    fn a_save_does_not_undo_what_the_first_releases_file_said() {
        let path = scratch("first-release");
        fs::write(&path, r#"{"preview_open":true,"sort":"name"}"#).expect("a file");
        let mut store = Store::open(Place::File(path.clone()));
        let mut prefs = store.saved().clone();
        assert_eq!(prefs.view, ViewMode::Read);
        prefs.sort = Sort::Modified;
        store.save(&prefs).expect("saved");
        assert_eq!(load(&path), prefs);
        prefs.view = ViewMode::Edit;
        store.save(&prefs).expect("saved");
        assert_eq!(load(&path), prefs);
    }

    /// Without a folder for settings the app opens with the defaults, and a choice says it can't be kept. A run that
    /// keeps none says nothing.
    #[test]
    fn without_a_folder_the_defaults_hold_and_a_save_says_so() {
        let mut store = Store::open(Place::NoFolder);
        assert_eq!(store.saved(), &Prefs::default());
        let refused = store.save(&prefs("es", ThemeMode::Dark)).expect_err("nowhere to write");
        assert_eq!(refused.to_string(), NO_FOLDER);
        Store::open(Place::Off).save(&prefs("es", ThemeMode::Dark)).expect("nothing to write");
    }

    /// Two windows over the same file: each saves its own choice and keeps the other's.
    #[test]
    fn a_window_keeps_what_another_saved() {
        let path = scratch("two-windows");
        let start = prefs("en", ThemeMode::Light);
        let open = || Store::open(Place::File(path.clone()));
        open().save(&start).expect("a file");
        let (mut one, mut other) = (open(), open());
        one.save(&Prefs { language: "es".into(), ..start.clone() }).expect("the language");
        other.save(&Prefs { check_updates_at_startup: false, ..start }).expect("the update check");
        let both = Prefs { check_updates_at_startup: false, ..prefs("es", ThemeMode::Light) };
        assert_eq!(load(&path), both);
        // Again from the first, whose window never heard of the other's choice.
        one.save(&prefs("es", ThemeMode::Dark)).expect("the theme");
        assert_eq!(load(&path), Prefs { theme: ThemeMode::Dark, ..both });
    }

    /// What this version doesn't know stays in the file until the person changes that very choice.
    #[test]
    fn what_a_newer_version_wrote_is_kept() {
        let path = scratch("newer");
        fs::write(&path, r#"{"language":"tlh","theme":"sepia","pinned":{"last":2}}"#).expect("a file");
        let mut store = Store::open(Place::File(path.clone()));
        let mut prefs = store.saved().clone();
        assert_eq!(crate::i18n::resolve(&prefs.language), crate::i18n::resolve("en"));
        assert_eq!(prefs.theme, ThemeMode::System);
        prefs.check_updates_at_startup = false;
        store.save(&prefs).expect("saved");
        let mut expected = serde_json::json!({"language": "tlh", "theme": "sepia", "pinned": {"last": 2}, "check_updates_at_startup": false});
        assert_eq!(json(&path), expected);
        prefs.theme = ThemeMode::Dark;
        store.save(&prefs).expect("saved");
        expected["theme"] = "dark".into();
        assert_eq!(json(&path), expected);
    }

    /// A choice that a newer version writes as something else is the default here, and spoils none of the others.
    #[test]
    fn a_choice_of_another_type_is_the_default_and_is_kept() {
        let path = scratch("other-type");
        fs::write(&path, r#"{"language":"es","theme":{"day":"sepia"},"check_updates_at_startup":false}"#).expect("a file");
        let mut prefs = Prefs { check_updates_at_startup: false, ..prefs("es", ThemeMode::System) };
        assert_eq!(load(&path), prefs);
        let mut store = Store::open(Place::File(path.clone()));
        prefs.language = "en".into();
        store.save(&prefs).expect("saved");
        assert_eq!(json(&path), serde_json::json!({"language": "en", "theme": {"day": "sepia"}, "check_updates_at_startup": false}));
        assert!(!path.with_file_name("prefs.unreadable.json").exists());
    }

    /// Reading, merging and writing are one step for the other windows: with nothing between them, choices get lost.
    #[test]
    fn windows_that_save_at_the_same_time_lose_nothing() {
        let path = scratch("same-time");
        for round in 0..20 {
            let start = prefs("en", ThemeMode::Light);
            fs::write(&path, r#"{"language":"en","theme":"light"}"#).expect("a file");
            let choices = [
                Prefs { language: "es".into(), ..start.clone() },
                Prefs { theme: ThemeMode::Dark, ..start.clone() },
                Prefs { check_updates_at_startup: false, ..start },
            ];
            let together = std::sync::Barrier::new(choices.len());
            std::thread::scope(|scope| {
                for choice in &choices {
                    scope.spawn(|| {
                        let mut store = Store::open(Place::File(path.clone()));
                        together.wait();
                        // On a slow disk the others may keep the file longer than a save waits.
                        let deadline = Instant::now() + Duration::from_secs(60);
                        while let Err(e) = store.save(choice) {
                            assert!(e.kind() == ErrorKind::TimedOut && Instant::now() < deadline, "{e}");
                        }
                    });
                }
            });
            assert_eq!(load(&path), Prefs { check_updates_at_startup: false, ..prefs("es", ThemeMode::Dark) }, "round {round}");
        }
    }

    /// Settings nobody can understand are kept aside before the app writes its own over them.
    #[test]
    fn an_unreadable_file_is_kept_before_it_is_written_over() {
        let path = scratch("kept");
        fs::write(&path, "{ by hand, and wrong").expect("a file");
        assert_eq!(load(&path), Prefs::default());
        let prefs = prefs("es", ThemeMode::Dark);
        Store::open(Place::File(path.clone())).save(&prefs).expect("saved");
        assert_eq!(load(&path), prefs);
        let kept = fs::read_to_string(path.with_file_name("prefs.unreadable.json")).expect("the copy");
        assert_eq!(kept, "{ by hand, and wrong");
    }

    /// A save that fails is still to be done, and the next one does it.
    #[test]
    fn a_save_that_failed_is_done_by_the_next_one() {
        let path = scratch("retry");
        // A folder where the file goes.
        fs::create_dir_all(&path).expect("a folder");
        let mut store = Store::with(Place::File(path.clone()), Prefs::default());
        let mut prefs = Prefs { language: "es".into(), ..Prefs::default() };
        store.save(&prefs).expect_err("a folder is no file");
        assert!(store.is_pending(&prefs));
        fs::remove_dir(&path).expect("the folder goes");
        prefs.theme = ThemeMode::Dark;
        store.save(&prefs).expect("saved");
        assert_eq!(load(&path), prefs);
    }

    #[test]
    fn the_defaults_are_safe() {
        let prefs = Prefs::default();
        assert!(prefs.last_vault.is_none());
        assert_eq!(prefs.sort, Sort::Name);
        assert!(prefs.sidebar_open);
        assert_eq!(prefs.view, ViewMode::Edit);
    }

    #[test]
    fn a_written_file_reads_back_the_same() {
        let prefs = Prefs {
            last_vault: Some(PathBuf::from("C:/vault")),
            sort: Sort::Modified,
            view: ViewMode::Split,
            sidebar_open: false,
            outline_open: true,
            tags_open: true,
            split: 0.62,
            zoom: 1.2,
            language: "pt-br".to_string(),
            theme: ThemeMode::Light,
            check_updates_at_startup: false,
        };
        let again = round_trip(&prefs);
        assert_eq!(again, prefs);
    }

    /// A settings file from before the choice (no such field) opens checking.
    #[test]
    fn a_file_without_the_update_check_opens_checking() {
        let prefs = from_json(serde_json::json!({ "language": "es", "theme": "dark" }));
        assert!(prefs.check_updates_at_startup);
    }

    #[test]
    fn the_update_check_choice_survives_a_round_trip() {
        let mut prefs = Prefs::default();
        assert!(prefs.check_updates_at_startup, "on by default");
        prefs.check_updates_at_startup = false;
        let again = round_trip(&prefs);
        assert!(!again.check_updates_at_startup);
    }

    #[test]
    fn the_tags_start_collapsed_and_the_divider_in_the_middle() {
        let prefs = Prefs::default();
        assert!(!prefs.tags_open, "a vault of tags must not bury the tree");
        assert_eq!(prefs.split, 0.5);
        let again = from_json(serde_json::json!({}));
        assert!(!again.tags_open);
        assert_eq!(again.split, 0.5);
    }

    #[test]
    fn a_divider_off_the_rails_is_pulled_back() {
        // A hand-edited file (or a window that was very wide) cannot leave a pane of zero width.
        assert_eq!(from_json(serde_json::json!({ "split": 0.02 })).split, SPLIT_MIN);
        assert_eq!(from_json(serde_json::json!({ "split": 3.0 })).split, SPLIT_MAX);
    }

    #[test]
    fn the_first_releases_settings_file_still_reads() {
        let legacy = from_json(serde_json::json!({ "preview_open": true }));
        assert_eq!(legacy.view, ViewMode::Read);
        let legacy = from_json(serde_json::json!({ "preview_open": false }));
        assert_eq!(legacy.view, ViewMode::Edit);
    }

    #[test]
    fn missing_fields_keep_the_defaults() {
        let again = from_json(serde_json::json!({ "sort": "name-desc" }));
        assert_eq!(again.sort, Sort::NameDesc);
        assert_eq!(again.language, crate::i18n::AUTO);
        assert!(again.last_vault.is_none());
    }

    #[test]
    fn an_unknown_sort_falls_back_to_name() {
        assert_eq!(from_json(serde_json::json!({"sort": "aleatorio"})).sort, Sort::Name);
    }

    #[test]
    fn the_theme_follows_the_system_until_the_user_pins_one() {
        assert_eq!(Prefs::default().theme, ThemeMode::System, "a machine in light mode opens in light mode");
        assert_eq!(from_json(serde_json::json!({})).theme, ThemeMode::System);
        for theme in ThemeMode::EVERY {
            assert_eq!(from_json(serde_json::json!({ "theme": theme.id() })).theme, theme);
        }
        assert_eq!(from_json(serde_json::json!({ "theme": "sepia" })).theme, ThemeMode::System, "a value from the future follows the system");
    }
}
