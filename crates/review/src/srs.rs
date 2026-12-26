//! SM-2, the classic Anki algorithm, plus the file the schedule lives in.
//!
//! Port of the upstream `srs.ts`. The maths is deliberately identical to the desktop's and the
//! Android app's: the same `.openobsidian/srs.json` is read by either, so a card reviewed on the
//! phone is not asked again on the computer that evening. A bug here silently ruins months of
//! study, which is why nothing in this file touches the filesystem except [`load`] and [`save`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{Duration, Local, NaiveDate};
use serde_json::{Map, Value};

/// The four answers a review session offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grade {
    Again,
    Hard,
    Good,
    Easy,
}

/// One scheduled card, exactly as `srs.json` stores it.
#[derive(Debug, Clone, PartialEq)]
pub struct CardState {
    /// The note the card lives in, relative to the vault root.
    pub file: String,
    /// The question, kept so the review panel need not re-read the note to show it.
    pub q: String,
    pub ease: f64,
    /// Days until the next review (fractional right after an ease multiplication, like upstream).
    pub interval: f64,
    pub reps: i64,
    /// ISO date (`YYYY-MM-DD`).
    pub due: String,
    pub lapses: i64,
    pub suspended: bool,
    /// What another version wrote in the card and this one does not know: it goes back to the file.
    pub other: Map<String, Value>,
}

/// The whole schedule: what `.openobsidian/srs.json` holds.
#[derive(Debug, Clone, PartialEq)]
pub struct SrsFile {
    pub version: u32,
    /// Card id → state.
    pub cards: BTreeMap<String, CardState>,
    /// What another version wrote beside the cards and this one does not know: it goes back to the file.
    pub other: Map<String, Value>,
}

impl Default for SrsFile {
    fn default() -> Self {
        Self { version: 1, cards: BTreeMap::new(), other: Map::new() }
    }
}

/// Nothing is scheduled before this ease.
const MIN_EASE: f64 = 1.3;

/// The local date, `YYYY-MM-DD`. Local on purpose: a card due today is due today where the user is.
pub fn today_iso(now: chrono::DateTime<Local>) -> String {
    now.date_naive().format("%Y-%m-%d").to_string()
}

/// Today's date, from the system clock (what the panels and the sync use).
pub fn today() -> String {
    today_iso(Local::now())
}

/// Today plus `days`, from the system clock.
pub fn date_in(days: i64) -> String {
    add_days(&today(), days as f64)
}

/// `iso` plus `days`, rounded the way the other apps round it.
pub fn add_days(iso: &str, days: f64) -> String {
    let Ok(base) = NaiveDate::parse_from_str(iso, "%Y-%m-%d") else { return iso.to_string() };
    let shifted = base + Duration::days(days.round() as i64);
    shifted.format("%Y-%m-%d").to_string()
}

/// A new card: due today, because writing a card means wanting to learn it.
pub fn new_card(file: &str, q: &str, today: &str) -> CardState {
    CardState {
        file: file.to_string(),
        q: q.to_string(),
        ease: 2.5,
        interval: 0.0,
        reps: 0,
        due: today.to_string(),
        lapses: 0,
        suspended: false,
        other: Map::new(),
    }
}

/// SM-2. Returns a new state - never mutates, so a failed write cannot leave the schedule
/// half-updated.
pub fn grade(card: &CardState, grade: Grade, today: &str) -> CardState {
    if grade == Grade::Again {
        return CardState {
            reps: 0,
            interval: 0.0,
            ease: (card.ease - 0.2).max(MIN_EASE),
            lapses: card.lapses + 1,
            // Seen again in this same session.
            due: today.to_string(),
            ..card.clone()
        };
    }

    let interval = if card.reps == 0 {
        if grade == Grade::Easy { 4.0 } else { 1.0 }
    } else if card.reps == 1 {
        if grade == Grade::Easy { 8.0 } else { 6.0 }
    } else {
        let factor = match grade {
            Grade::Hard => 1.2,
            Grade::Easy => card.ease * 1.3,
            _ => card.ease,
        };
        (card.interval * factor).max(1.0)
    };

    let ease = match grade {
        Grade::Hard => (card.ease - 0.15).max(MIN_EASE),
        Grade::Easy => card.ease + 0.15,
        _ => card.ease,
    };

    CardState { reps: card.reps + 1, interval, ease, due: add_days(today, interval), ..card.clone() }
}

/// Whether the schedule asks for this card today.
pub fn is_due(card: &CardState, today: &str) -> bool {
    !card.suspended && card.due.as_str() <= today
}

/// Cards to review, oldest due date first so the backlog drains in order.
pub fn due_cards(file: &SrsFile, today: &str) -> Vec<(String, CardState)> {
    let mut due: Vec<(String, CardState)> =
        file.cards.iter().filter(|(_, card)| is_due(card, today)).map(|(id, card)| (id.clone(), card.clone())).collect();
    due.sort_by(|a, b| a.1.due.cmp(&b.1.due).then_with(|| a.1.q.cmp(&b.1.q)));
    due
}

/// How the vault's cards are doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SrsStats {
    pub total: usize,
    pub due: usize,
    pub suspended: usize,
    /// Cards never reviewed.
    pub fresh: usize,
}

pub fn stats(file: &SrsFile, today: &str) -> SrsStats {
    let cards: Vec<&CardState> = file.cards.values().collect();
    SrsStats {
        total: cards.len(),
        due: cards.iter().filter(|card| is_due(card, today)).count(),
        suspended: cards.iter().filter(|card| card.suspended).count(),
        fresh: cards.iter().filter(|card| card.reps == 0).count(),
    }
}

/// The statistics panel's numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct SrsReport {
    pub stats: SrsStats,
    /// Reviewed at least once and never failed since.
    pub learned: usize,
    /// Share of reviewed cards that never lapsed, 0-1.
    pub retention: f64,
    pub average_ease: f64,
    /// How many come due on each of the next 14 days.
    pub forecast: Vec<(String, usize)>,
    /// The notes holding the most cards.
    pub top_files: Vec<(String, usize)>,
}

pub fn report(file: &SrsFile, today: &str) -> SrsReport {
    let cards: Vec<&CardState> = file.cards.values().collect();
    let reviewed: Vec<&&CardState> = cards.iter().filter(|card| card.reps > 0).collect();
    let clean: Vec<&&&CardState> = reviewed.iter().filter(|card| card.lapses == 0).collect();

    let mut forecast = Vec::with_capacity(14);
    for offset in 0..14 {
        let date = add_days(today, offset as f64);
        // Day 0 carries the backlog: everything overdue is waiting today.
        let count =
            cards.iter().filter(|card| !card.suspended && if offset == 0 { card.due.as_str() <= date.as_str() } else { card.due == date }).count();
        forecast.push((date, count));
    }

    let mut by_file: BTreeMap<&str, usize> = BTreeMap::new();
    for card in &cards {
        // A card with no note is not a note with cards: it is a card the decks cannot reach.
        if card.file.is_empty() {
            continue;
        }
        *by_file.entry(card.file.as_str()).or_default() += 1;
    }
    let mut top_files: Vec<(String, usize)> = by_file.into_iter().map(|(file, count)| (file.to_string(), count)).collect();
    top_files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top_files.truncate(8);

    SrsReport {
        stats: stats(file, today),
        learned: clean.len(),
        retention: if reviewed.is_empty() { 0.0 } else { clean.len() as f64 / reviewed.len() as f64 },
        average_ease: if cards.is_empty() { 0.0 } else { cards.iter().map(|card| card.ease).sum::<f64>() / cards.len() as f64 },
        forecast,
        top_files,
    }
}

/// Reconciles the cards a note declares with what the schedule knows.
///
/// A card keeps its state while its id does not change - and the id is a hash of the *question*, so
/// editing the answer never resets the schedule. A card that disappeared from the note is pruned,
/// but only within the file being synced.
pub fn sync_file(srs: &SrsFile, file: &str, found: &[(String, String)], today: &str) -> (SrsFile, usize, usize) {
    let mut next = srs.clone();
    let cards = &mut next.cards;
    let seen: Vec<&str> = found.iter().map(|(id, _)| id.as_str()).collect();
    let mut added = 0;
    let mut removed = 0;

    for (id, question) in found {
        match cards.get_mut(id) {
            Some(existing) => {
                if existing.file != file || existing.q != *question {
                    existing.file = file.to_string();
                    existing.q = question.clone();
                }
            }
            None => {
                cards.insert(id.clone(), new_card(file, question, today));
                added += 1;
            }
        }
    }

    let stale: Vec<String> = cards.iter().filter(|(id, card)| card.file == file && !seen.contains(&id.as_str())).map(|(id, _)| id.clone()).collect();
    for id in stale {
        cards.remove(&id);
        removed += 1;
    }
    (next, added, removed)
}

/// [`sync_file`] for the whole vault in one pass, so a big vault is two walks instead of one per
/// note. A note missing from `found_by_file` was not readable this pass: its schedule stays as is.
pub fn sync_vault(srs: &SrsFile, found_by_file: &BTreeMap<String, Vec<(String, String)>>, today: &str) -> SrsFile {
    let mut next = srs.clone();
    let cards = &mut next.cards;
    // Notes that were scanned: their cards must be exactly the ones found there.
    for (file, found) in found_by_file {
        let ids: Vec<&str> = found.iter().map(|(id, _)| id.as_str()).collect();
        cards.retain(|id, card| card.file != *file || ids.contains(&id.as_str()));
    }
    for (file, found) in found_by_file {
        for (id, question) in found {
            match cards.get_mut(id) {
                Some(existing) => {
                    existing.file = file.clone();
                    existing.q = question.clone();
                }
                None => {
                    cards.insert(id.clone(), new_card(file, question, today));
                }
            }
        }
    }
    next
}

/// The cards of the note at `file`, as [`sync_file`] and [`sync_vault`] take them: the ones `content` declares and,
/// while a code fence is open in it, those `srs` already has that are written in the text, whatever the fences say.
/// Everything below a fence that is still being typed is code for a moment (and the fences after it pair up the wrong
/// way), and a card that leaves loses months of reviews.
pub fn cards_of_note(srs: &SrsFile, file: &str, content: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = crate::extract_cards(file, content).into_iter().map(|card| (card.id, card.q)).collect();
    if crate::cards::has_open_fence(content) {
        for card in crate::cards_in_text(file, content) {
            if srs.cards.contains_key(&card.id) && !found.iter().any(|(known, _)| *known == card.id) {
                found.push((card.id, card.q));
            }
        }
    }
    found
}

// ---- two writers ---------------------------------------------------------------------------

/// What the person did to a card here since the schedule was last on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Touched {
    pub graded: bool,
    /// Suspended, or brought back.
    pub parked: bool,
}

/// The day of a card's last review: the file has no such field, but the card is due `interval` days after it. `None`
/// for a card nobody reviewed.
fn reviewed_on(card: &CardState) -> Option<NaiveDate> {
    if card.reps == 0 && card.lapses == 0 {
        return None;
    }
    let due = NaiveDate::parse_from_str(&card.due, "%Y-%m-%d").ok()?;
    due.checked_sub_signed(Duration::try_days(card.interval.round() as i64)?)
}

/// Whether `one` has a later review than `other`. The file tells the day and no more; on the same day, the one with more
/// lapses, then more repetitions: every grade adds to one or the other, so of two states of a card it is the later.
pub fn newer(one: &CardState, other: &CardState) -> bool {
    let key = |card: &CardState| (reviewed_on(card), card.lapses, card.reps);
    key(one) > key(other)
}

/// `theirs`, the file as another program (the phone, another window) left it, made one with `ours`.
///
/// The phone writes its whole map from memory, so its file may be older than what this window already wrote: every card
/// keeps its later review ([`newer`]), and one that is reviewed here and not in the file goes back in. For the cards in
/// `touched`, graded here since the last write, a tie in the day is enough. A suspension has no date, and neither app has a
/// way to end one: a card suspended on either side stays so, unless this window changed that since the last write.
pub fn merge(mut theirs: SrsFile, ours: &SrsFile, touched: &BTreeMap<String, Touched>) -> SrsFile {
    for (id, mine) in &ours.cards {
        let touched = touched.get(id).copied().unwrap_or_default();
        let Some(card) = theirs.cards.get_mut(id) else {
            if touched != Touched::default() || mine.suspended || reviewed_on(mine).is_some() {
                theirs.cards.insert(id.clone(), mine.clone());
            }
            continue;
        };
        if newer(mine, card) || (touched.graded && reviewed_on(mine) == reviewed_on(card)) {
            (card.ease, card.interval, card.reps, card.lapses) = (mine.ease, mine.interval, mine.reps, mine.lapses);
            card.due.clone_from(&mine.due);
        }
        card.suspended = mine.suspended || (card.suspended && !touched.parked);
    }
    theirs
}

/// A card whose id changed with its note's path, or with a link in its question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub from: String,
    pub to: String,
    /// The note it is in now.
    pub file: String,
}

/// The cards of the note at `file` with the text `content`, once the app itself made them `new_file` and `new_content`:
/// the same cards, in the same order.
pub fn moved_cards(file: &str, content: &str, new_file: &str, new_content: &str) -> Vec<Moved> {
    let (before, after) = (crate::cards::cards_in_text(file, content), crate::cards::cards_in_text(new_file, new_content));
    let pairs = before.into_iter().zip(after).filter(|(before, after)| before.id != after.id);
    pairs.map(|(before, after)| Moved { from: before.id, to: after.id, file: new_file.to_string() }).collect()
}

/// Gives the schedule of each moved card to its new id, in the order they moved; of two, the later review stays.
pub fn follow_moves<'a>(srs: &mut SrsFile, moves: impl IntoIterator<Item = &'a Moved>) {
    for moved in moves {
        let Some(mut card) = srs.cards.remove(&moved.from) else { continue };
        if let Some(there) = srs.cards.remove(&moved.to) {
            let suspended = card.suspended || there.suspended;
            card = CardState { suspended, ..if newer(&card, &there) { card } else { there } };
        }
        srs.cards.insert(moved.to.clone(), CardState { file: moved.file.clone(), ..card });
    }
}

/// Drops the cards that belong to no note at all.
///
/// A card used to be written with an empty `file` (and an older sync left them behind when a
/// question was rewritten): no note can claim them any more, no deck can show them, and they make
/// the vault's numbers lie. A card whose note is merely unreadable keeps its `file` and stays.
pub fn drop_orphans(file: &mut SrsFile) -> usize {
    let before = file.cards.len();
    file.cards.retain(|_, card| !card.file.is_empty());
    let dropped = before - file.cards.len();
    if dropped > 0 {
        log::info!("srs: {dropped} cards belong to no note and were let go");
    }
    dropped
}

// ---- the file ------------------------------------------------------------------------------

/// What [`load`] found.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    /// The schedule (empty when there was none, or none that could be read).
    pub file: SrsFile,
    /// Cards dropped because their `file` was an absolute path (a bug of an older version).
    pub dropped: usize,
    /// The file was there but could not be used; the app must tell the user.
    pub unreadable: Option<Unreadable>,
    /// There was no file.
    pub missing: bool,
}

/// A schedule file that exists but could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unreadable {
    /// It was not a schedule (bad JSON, not UTF-8, the wrong shape): it was moved aside to this
    /// path, untouched, and the schedule starts empty. Nothing is lost: the user (or a tool) can
    /// still recover the cards from it.
    KeptAs(PathBuf),
    /// It could not be read nor moved aside (permissions, a lock), and the reason is here. It is still in place:
    /// [`save`] must not be called over it before a [`load`] that reads it.
    Stuck(String),
}

/// Reads the schedule. A missing file is an empty schedule.
///
/// A file that is there but is not a schedule is **never** replaced by an empty one: it is renamed
/// to `srs.json.corrupt-<date>-<time>` beside it ([`Unreadable::KeptAs`]) before the empty schedule
/// starts, so the next save cannot erase months of reviews; when even that fails the result says
/// so ([`Unreadable::Stuck`]). Cards whose `file` is an absolute path (a bug of an older version)
/// are dropped and counted.
pub fn load(path: &Path) -> Loaded {
    let empty = |unreadable| Loaded { file: SrsFile::default(), dropped: 0, unreadable, missing: false };
    let text = match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).ok(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Loaded { missing: true, ..empty(None) },
        Err(error) => {
            log::warn!("srs: cannot read {}: {error}", path.display());
            return empty(Some(Unreadable::Stuck(error.to_string())));
        }
    };
    let value = text.and_then(|text| serde_json::from_str::<Value>(&text).ok());
    let cards = value.as_ref().and_then(Value::as_object).and_then(|object| match object.get("cards") {
        None => Some(None),
        Some(cards) => cards.as_object().map(Some),
    });
    let (Some(value), Some(cards)) = (value.as_ref(), cards) else {
        log::warn!("srs: {} is not a review schedule; keeping it aside and starting an empty one", path.display());
        return empty(Some(set_aside(path)));
    };
    let mut file = SrsFile::default();
    if let Some(version) = value.get("version").and_then(Value::as_u64) {
        file.version = version as u32;
    }
    file.other = unknown(value.as_object(), &["version", "cards"]);
    let Some(cards) = cards else { return Loaded { file, dropped: 0, unreadable: None, missing: false } };

    for (id, card) in cards {
        let Some(object) = card.as_object() else { continue };
        let text_field = |key: &str| object.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        file.cards.insert(
            id.clone(),
            CardState {
                file: text_field("file"),
                q: text_field("q"),
                ease: object.get("ease").and_then(Value::as_f64).unwrap_or(2.5),
                interval: object.get("interval").and_then(Value::as_f64).unwrap_or(0.0),
                reps: object.get("reps").and_then(Value::as_i64).unwrap_or(0),
                due: {
                    let due = text_field("due");
                    if due.is_empty() { today_iso(Local::now()) } else { due }
                },
                lapses: object.get("lapses").and_then(Value::as_i64).unwrap_or(0),
                suspended: object.get("suspended").and_then(Value::as_bool).unwrap_or(false),
                other: unknown(Some(object), &["file", "q", "ease", "interval", "reps", "due", "lapses", "suspended"]),
            },
        );
    }

    // Cards from before the relative-path fix carry an absolute path: they belong to no note.
    let absolute: Vec<String> = file.cards.iter().filter(|(_, card)| looks_absolute(&card.file)).map(|(id, _)| id.clone()).collect();
    let dropped = absolute.len();
    for id in absolute {
        file.cards.remove(&id);
    }
    Loaded { file, dropped, unreadable: None, missing: false }
}

/// The fields of `object` that are not in `known`.
fn unknown(object: Option<&Map<String, Value>>, known: &[&str]) -> Map<String, Value> {
    object.into_iter().flatten().filter(|(key, _)| !known.contains(&key.as_str())).map(|(key, value)| (key.clone(), value.clone())).collect()
}

/// Moves an unreadable schedule out of the way, to `<name>.corrupt-<date>-<time>` (with a number
/// when that name is taken), so a fresh schedule can be written without destroying it.
fn set_aside(path: &Path) -> Unreadable {
    let name = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_else(|| "srs.json".to_string());
    let stamp = Local::now().format("%Y%m%d-%H%M%S").to_string();
    let free =
        (1..100u32)
            .map(|n| {
                if n == 1 {
                    path.with_file_name(format!("{name}.corrupt-{stamp}"))
                } else {
                    path.with_file_name(format!("{name}.corrupt-{stamp}-{n}"))
                }
            })
            .find(|candidate| !candidate.exists());
    let Some(kept) = free else { return Unreadable::Stuck(format!("no free name to keep {} aside", path.display())) };
    match std::fs::rename(path, &kept) {
        Ok(()) => Unreadable::KeptAs(kept),
        Err(error) => {
            log::warn!("srs: cannot keep {} aside: {error}", path.display());
            Unreadable::Stuck(error.to_string())
        }
    }
}

fn looks_absolute(file: &str) -> bool {
    file.starts_with('/') || file.starts_with('\\') || file.get(1..2) == Some(":")
}

/// Writes the schedule.
///
/// The bytes are built here, not by a serializer, so the field order is the one the desktop and the
/// Android app write (`file`, `q`, `ease`, `interval`, `reps`, `due`, `lapses`, `suspended?`):
/// `srs.json` lives in a folder people sync, and a different order on every save would rewrite the
/// whole file in every diff.
pub fn save(path: &Path, file: &SrsFile) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = String::with_capacity(64 + file.cards.len() * 160);
    out.push_str("{\n  \"version\": ");
    out.push_str(&file.version.to_string());
    out.push_str(",\n  \"cards\": {");
    for (index, (id, card)) in file.cards.iter().enumerate() {
        out.push_str(if index == 0 { "\n" } else { ",\n" });
        out.push_str("    ");
        out.push_str(&json_string(id));
        out.push_str(": {\n      \"file\": ");
        out.push_str(&json_string(&card.file));
        out.push_str(",\n      \"q\": ");
        out.push_str(&json_string(&card.q));
        out.push_str(",\n      \"ease\": ");
        out.push_str(&number(card.ease));
        out.push_str(",\n      \"interval\": ");
        out.push_str(&number(card.interval));
        out.push_str(",\n      \"reps\": ");
        out.push_str(&card.reps.to_string());
        out.push_str(",\n      \"due\": ");
        out.push_str(&json_string(&card.due));
        out.push_str(",\n      \"lapses\": ");
        out.push_str(&card.lapses.to_string());
        if card.suspended {
            out.push_str(",\n      \"suspended\": true");
        }
        push_unknown(&mut out, "      ", &card.other);
        out.push_str("\n    }");
    }
    out.push_str(if file.cards.is_empty() { "}" } else { "\n  }" });
    push_unknown(&mut out, "  ", &file.other);
    out.push_str("\n}\n");
    write_atomic(path, &out)
}

/// The fields this version does not know, after its own.
fn push_unknown(out: &mut String, indent: &str, fields: &Map<String, Value>) {
    for (key, value) in fields {
        out.push_str(",\n");
        out.push_str(indent);
        out.push_str(&json_string(key));
        out.push_str(": ");
        out.push_str(&value.to_string());
    }
}

/// A JSON string, escaped by the serializer (a question may hold quotes and newlines).
fn json_string(value: &str) -> String {
    Value::String(value.to_string()).to_string()
}

/// Writes the file the way a note is written: a synced temp file beside it, then a rename, so a
/// crash in the middle cannot truncate months of scheduling. A failed write is an error and the
/// old file stays as it was - never a write in place.
fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    localnotebook_atomic::write(path, content.as_bytes())
}

/// A number the way JavaScript prints it: an integral value keeps no decimal point only when it
/// came from an integer; here every stored number is fractional by nature, so `1.0` stays `1.0`.
fn number(value: f64) -> String {
    if value.is_finite() { serde_json::Number::from_f64(value).map_or_else(|| "0".to_string(), |number| number.to_string()) } else { "0".to_string() }
}

// ---- Anki plain-text exchange --------------------------------------------------------------

/// The cards of a note as Anki's tab-separated text.
pub fn to_anki_text(cards: &[(String, String)]) -> String {
    let clean = |text: &str| text.replace('\t', " ").replace("\r\n", "<br>").replace('\n', "<br>");
    cards.iter().map(|(q, a)| format!("{}\t{}", clean(q), clean(a))).collect::<Vec<_>>().join("\n")
}

/// One Anki card, as the text export describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnkiCard {
    pub q: String,
    pub a: String,
    pub tags: Vec<String>,
    /// A cloze note: the gaps are the answer, so an empty second field is normal.
    pub cloze: bool,
}

/// What a text export held.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AnkiImport {
    pub cards: Vec<AnkiCard>,
    /// Cards that referenced an image or audio the text export cannot carry.
    pub with_media: usize,
}

/// Anki's newer exports declare their layout on `#` lines; reading that keeps the tags from being
/// glued onto the answer.
fn read_directives(text: &str) -> (Option<usize>, Option<String>) {
    let mut tags_column = None;
    let mut separator = None;
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        if !line.starts_with('#') {
            break;
        }
        let lower = line.to_lowercase();
        if let Some(rest) = lower.strip_prefix("#tags column:")
            && let Ok(column) = rest.trim().parse::<usize>()
        {
            // Anki counts from 1.
            tags_column = Some(column.saturating_sub(1));
        }
        if let Some(rest) = lower.strip_prefix("#separator:") {
            separator = Some(rest.trim().to_string());
        }
    }
    (tags_column, separator)
}

/// Whether the line references media the text export cannot carry.
fn has_media(line: &str) -> bool {
    line.to_lowercase().contains("<img") || line.to_lowercase().contains("[sound:")
}

/// Parses an Anki text export into cards, tags included.
pub fn from_anki_text(text: &str) -> AnkiImport {
    let (tags_column, separator) = read_directives(text);
    let split_on = match separator.as_deref() {
        Some("semicolon") => Some(';'),
        Some("comma") => Some(','),
        _ => None,
    };
    let mut cards = Vec::new();
    let mut with_media = 0;

    for raw in text.split('\n') {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = match split_on {
            Some(delimiter) => line.split(delimiter).collect(),
            None if line.contains('\t') => line.split('\t').collect(),
            None => line.split(';').collect(),
        };
        if parts.len() < 2 {
            continue;
        }
        if has_media(line) {
            with_media += 1;
        }

        // The tags column is metadata, never part of the answer.
        let tag_index = match tags_column {
            Some(column) if column < parts.len() => column,
            _ if parts.len() > 2 => parts.len() - 1,
            _ => usize::MAX,
        };
        let tags = if tag_index != usize::MAX && tag_index > 1 { split_tags(parts[tag_index]) } else { Vec::new() };
        let answer_parts: Vec<&str> = parts.iter().enumerate().filter(|(index, _)| *index != tag_index).skip(1).map(|(_, part)| *part).collect();

        // A cloze note carries its answer inside the sentence and its "Extra" field is usually
        // empty: requiring an answer would silently throw every one of them away.
        let cloze = is_cloze(parts[0]);
        let q = anki_field_to_markdown(parts[0], false);
        let a = anki_field_to_markdown(&answer_parts.join(" "), false);
        if !q.is_empty() && (!a.is_empty() || cloze) {
            cards.push(AnkiCard { q, a, tags, cloze });
        }
    }
    AnkiImport { cards, with_media }
}

/// Whether the field uses Anki's cloze syntax (`{{c1::term}}`).
fn is_cloze(field: &str) -> bool {
    let mut rest = field;
    while let Some(start) = rest.find("{{c") {
        let after = &rest[start + 3..];
        let digits = after.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && after[digits..].starts_with("::") {
            return true;
        }
        rest = after;
    }
    false
}

fn split_tags(raw: &str) -> Vec<String> {
    raw.split_whitespace()
        .filter(|tag| !tag.is_empty())
        // Anki nests tags with `::`; this app nests them with `/`.
        .map(|tag| tag.trim_start_matches('#').replace("::", "/"))
        .collect()
}

/// One Anki field as Markdown: `{{c1::term}}` becomes `==term==` (this app's cloze syntax) and
/// `[$]x[/$]` becomes `$x$`.
pub fn anki_field_to_markdown(field: &str, keep_media: bool) -> String {
    let mut text = replace_cloze_gaps(field);
    text = text.replace("[$ $]", "");
    // `[$$]x[/$$]` and `[$]x[/$]` are display and inline math.
    text = replace_between(&text, "[$$]", "[/$$]", |inner| format!("$${inner}$$"));
    text = replace_between(&text, "[$]", "[/$]", |inner| format!("${inner}$"));
    text = replace_sound(&text, keep_media);
    text = replace_images(&text, keep_media);
    text = text.replace("\r\n", " ").replace('\n', " ");
    text = replace_between(&text, "<br", ">", |_| " ".to_string());
    text = strip_tags(&text);
    text = text.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">");
    collapse_spaces(&text).trim().to_string()
}

/// `{{c1::term}}` / `{{c1::term::hint}}` → `==term==`.
fn replace_cloze_gaps(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut rest = field;
    while let Some(start) = rest.find("{{c") {
        out.push_str(&rest[..start]);
        let after = start + 3;
        let Some(body_start) = rest[after..].find("::").map(|offset| after + offset + 2) else {
            out.push_str(&rest[start..]);
            return out;
        };
        let Some(end) = rest[body_start..].find("}}").map(|offset| body_start + offset) else {
            out.push_str(&rest[start..]);
            return out;
        };
        let body = &rest[body_start..end];
        // A hint after the second `::` is not part of the term.
        let term = body.split("::").next().unwrap_or(body);
        out.push_str("==");
        out.push_str(term);
        out.push_str("==");
        rest = &rest[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Replaces every `open…close` span with what `wrap` returns.
fn replace_between(text: &str, open: &str, close: &str, wrap: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(open) {
        out.push_str(&rest[..start]);
        let after = start + open.len();
        let Some(end) = rest[after..].find(close).map(|offset| after + offset) else {
            out.push_str(&rest[start..]);
            return out;
        };
        out.push_str(&wrap(&rest[after..end]));
        rest = &rest[end + close.len()..];
    }
    out.push_str(rest);
    out
}

/// `[sound:file.mp3]` → nothing, or a Markdown reference when the media is kept.
fn replace_sound(text: &str, keep: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.to_lowercase().find("[sound:") {
        out.push_str(&rest[..start]);
        let after = start + "[sound:".len();
        let Some(end) = rest[after..].find(']').map(|offset| after + offset) else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &rest[after..end];
        if keep {
            out.push_str(&format!(" [{name}]({name})"));
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// `<img src="x.png">` → nothing, or a Markdown reference when the media is kept.
fn replace_images(text: &str, keep: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut from = 0;
    let mut index = 0;
    while index < bytes.len() {
        // `<img`, in any case, and never across a character boundary.
        if bytes[index] == b'<' && index + 4 <= bytes.len() && text.is_char_boundary(index + 4) && text[index..index + 4].eq_ignore_ascii_case("<img")
        {
            out.push_str(&text[from..index]);
            let Some(end) = text[index..].find('>').map(|offset| index + offset + 1) else {
                out.push_str(&text[index..]);
                return out;
            };
            if keep && let Some(source) = attribute(&text[index..end], "src") {
                out.push_str(&format!(" ![]({source})"));
            }
            from = end;
            index = end;
            continue;
        }
        index += 1;
    }
    out.push_str(&text[from..]);
    out
}

/// The value of `name="…"` in a tag.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_lowercase();
    let start = lower.find(&format!("{name}="))? + name.len() + 1;
    let rest = &tag[start..];
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let inner = &rest[1..];
        let end = inner.find(quote)?;
        Some(inner[..end].to_string())
    } else {
        let end = rest.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

/// Everything between `<` and `>`.
fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            other if !in_tag => out.push(other),
            _ => {}
        }
    }
    out
}

/// Two or more spaces become one.
fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = false;
    for c in text.chars() {
        if c == ' ' {
            if !last_space {
                out.push(c);
            }
            last_space = true;
        } else {
            out.push(c);
            last_space = false;
        }
    }
    out
}

/// Anki cards → a Markdown note made of card callouts.
pub fn anki_to_markdown(title: &str, cards: &[AnkiCard]) -> String {
    let mut tags: Vec<String> = Vec::new();
    for card in cards {
        for tag in &card.tags {
            if !tags.contains(tag) {
                tags.push(tag.clone());
            }
        }
    }
    let header =
        if tags.is_empty() { String::new() } else { format!("{}\n\n", tags.iter().map(|tag| format!("#{tag}")).collect::<Vec<_>>().join(" ")) };
    let body = cards
        .iter()
        .map(|card| {
            let quote = |text: &str| text.replace('\n', "\n> ");
            if card.cloze {
                // The Extra field, when there is one, becomes the card's title.
                let head = if card.a.is_empty() { String::new() } else { format!(" {}", quote(&card.a)) };
                format!("> [!card]{head}\n> {}", quote(&card.q))
            } else {
                format!("> [!card]- {}\n> {}", card.q, quote(&card.a))
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    format!("# {title}\n\n{header}{body}\n")
}

/// File names the deck refers to, so only those get extracted.
pub fn collect_media_refs(cards: &[AnkiCard]) -> Vec<String> {
    let mut refs = Vec::new();
    for card in cards {
        for text in [&card.q, &card.a] {
            for target in markdown_links(text) {
                // A URL, or something already pointing at a folder, is not media here.
                if !target.is_empty() && !target.contains("://") && !target.contains('/') && !refs.contains(&target) {
                    refs.push(target);
                }
            }
        }
    }
    refs
}

/// The destinations of `[text](dest)` / `![alt](dest)`, in order.
fn markdown_links(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("](") {
        let after = open + 2;
        let Some(close) = rest[after..].find(')').map(|offset| after + offset) else { break };
        let target = rest[after..close].trim().to_string();
        if !target.is_empty() {
            out.push(target);
        }
        rest = &rest[close + 1..];
    }
    out
}

/// Points the references at the files that were actually written.
pub fn rewrite_media_refs(cards: &[AnkiCard], written: &BTreeMap<String, String>, prefix: &str) -> Vec<AnkiCard> {
    if written.is_empty() {
        return cards.to_vec();
    }
    // Longest first, so `foto.jpg` never eats the start of `foto.jpg.png`.
    let mut names: Vec<&String> = written.keys().collect();
    names.sort_by_key(|name| std::cmp::Reverse(name.len()));

    let fix = |text: &str| {
        let mut out = text.to_string();
        for name in &names {
            // Anki file names are full of spaces, and `![](a b.png)` is not an image in Markdown.
            let target = format!("{prefix}{}", written[*name]).replace(' ', "%20");
            out = out.replace(&format!("]({name})"), &format!("]({target})"));
        }
        out
    };
    cards.iter().map(|card| AnkiCard { q: fix(&card.q), a: fix(&card.a), ..card.clone() }).collect()
}

/// Splits a deck into notes of at most `size` cards: a single note of 2000 cards takes ~900 ms to
/// render every time it is opened; at 100 per note that is ~45 ms.
pub fn chunk_cards(cards: &[AnkiCard], size: usize) -> Vec<Vec<AnkiCard>> {
    if size == 0 || cards.len() <= size {
        return vec![cards.to_vec()];
    }
    cards.chunks(size).map(<[AnkiCard]>::to_vec).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder no other call gets, removed when the guard drops.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let folder = std::env::temp_dir().join(format!("localnotebook-srs-{}-{next}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).expect("temp dir");
            Self(folder)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const TODAY: &str = "2026-07-21";

    fn card(over: CardState) -> CardState {
        over
    }

    fn base() -> CardState {
        CardState {
            file: "Sepse.md".into(),
            q: "Tríade do qSOFA?".into(),
            ease: 2.5,
            interval: 0.0,
            reps: 0,
            due: TODAY.into(),
            lapses: 0,
            suspended: false,
            other: Map::new(),
        }
    }

    /// Of the two schedules of a moved card the later one stays, and with it the suspension of either.
    #[test]
    fn an_older_schedule_never_takes_the_place_of_a_moved_card() {
        let (old, new) = (grade(&base(), Grade::Good, "2026-07-10"), grade(&base(), Grade::Easy, "2026-07-19"));
        let moves = [Moved { from: "a".into(), to: "b".into(), file: "Nova.md".into() }];
        for (from, there) in [(CardState { suspended: true, ..old.clone() }, new.clone()), (new.clone(), CardState { suspended: true, ..old })] {
            let mut srs = SrsFile { cards: BTreeMap::from([("a".to_string(), from), ("b".to_string(), there)]), ..SrsFile::default() };
            follow_moves(&mut srs, &moves);
            assert_eq!(srs.cards.len(), 1);
            assert_eq!((srs.cards["b"].interval, &srs.cards["b"].due, srs.cards["b"].suspended), (new.interval, &new.due, true));
        }
    }

    /// The file says when a card is due and not when it was reviewed: the day comes from both fields.
    #[test]
    fn merging_keeps_the_later_review_and_the_rest_of_the_file() {
        let one = |card: CardState| SrsFile { cards: BTreeMap::from([("a".to_string(), card)]), ..SrsFile::default() };
        let graded = BTreeMap::from([("a".to_string(), Touched { graded: true, parked: false })]);
        let day = |day: &str, by: Grade| grade(&base(), by, day);
        let merged = |theirs: CardState, ours: CardState| merge(one(theirs), &one(ours), &graded).cards["a"].clone();
        // "Again" has no interval: it is due on the day it was given.
        let (again, good) = (day("2026-07-20", Grade::Again), day("2026-07-19", Grade::Good));
        assert_eq!(merged(again.clone(), good.clone()), again);
        assert_eq!(merged(good.clone(), again.clone()), again);
        // Nobody reviewed it there, whatever its due date.
        assert_eq!(merged(CardState { due: "2027-01-01".into(), ..base() }, good.clone()), good);
        // Only what was done here goes over the file: a suspension leaves the review alone, and a review the suspension.
        let parked = BTreeMap::from([("a".to_string(), Touched { graded: false, parked: true })]);
        let ours = one(CardState { suspended: true, ..base() });
        assert_eq!(merge(one(good.clone()), &ours, &parked).cards["a"], CardState { suspended: true, ..good.clone() });
        assert_eq!(merged(CardState { suspended: true, ..base() }, good.clone()), CardState { suspended: true, ..good.clone() });
        // What this window wrote before and the file has old again: the whole card is the later copy's.
        let nothing = BTreeMap::new();
        assert_eq!(merge(one(base()), &one(good.clone()), &nothing).cards["a"], good);
        // Suspended on either side, whichever has the later review.
        let parked = CardState { suspended: true, ..good.clone() };
        for (theirs, ours) in [(base(), parked.clone()), (parked.clone(), base()), (good.clone(), CardState { suspended: true, ..base() })] {
            assert_eq!(merge(one(theirs), &one(ours), &nothing).cards["a"], parked);
        }
        // On the same day: lapses first, then repetitions, whichever side has them.
        let lapsed = grade(&good, Grade::Again, "2026-07-19");
        let after = grade(&lapsed, Grade::Good, "2026-07-19");
        for (earlier, later) in [(&good, &lapsed), (&lapsed, &after), (&good, &after)] {
            assert_eq!(merge(one(earlier.clone()), &one(later.clone()), &nothing).cards["a"], *later);
            assert_eq!(merge(one(later.clone()), &one(earlier.clone()), &nothing).cards["a"], *later);
            assert_eq!(merged(later.clone(), earlier.clone()), *earlier, "graded here just now");
        }
        // A card that is only in the file stays; one that is only here goes in, if it says anything.
        assert!(merge(SrsFile::default(), &one(base()), &nothing).cards.is_empty());
        assert_eq!(merge(SrsFile::default(), &one(good.clone()), &nothing).cards["a"], good);
        let theirs = SrsFile { cards: BTreeMap::from([("b".to_string(), base())]), version: 7, ..SrsFile::default() };
        let both = merge(theirs, &one(good), &graded);
        assert_eq!((both.cards.len(), both.version), (2, 7));
    }

    #[test]
    fn the_local_date_is_the_calendar_date() {
        assert_eq!(today_iso(chrono::Local::now()), chrono::Local::now().date_naive().format("%Y-%m-%d").to_string());
    }

    #[test]
    fn days_are_added_across_months_and_leap_days() {
        assert_eq!(add_days("2026-07-30", 3.0), "2026-08-02");
        assert_eq!(add_days("2028-02-28", 1.0), "2028-02-29");
    }

    #[test]
    fn a_new_card_is_due_today() {
        let card = new_card("a.md", "q", TODAY);
        assert_eq!(card.due, TODAY);
        assert_eq!(card.ease, 2.5);
        assert_eq!(card.reps, 0);
    }

    #[test]
    fn again_resets_and_counts_a_lapse() {
        let graded = grade(&card(CardState { reps: 5, interval: 30.0, lapses: 1, ..base() }), Grade::Again, TODAY);
        assert_eq!(graded.reps, 0);
        assert_eq!(graded.interval, 0.0);
        assert_eq!(graded.due, TODAY);
        assert_eq!(graded.lapses, 2);
        assert!((graded.ease - 2.3).abs() < 1e-9);
    }

    #[test]
    fn the_ease_never_falls_below_the_floor() {
        let mut card = card(CardState { ease: 1.35, ..base() });
        card = grade(&card, Grade::Again, TODAY);
        card = grade(&card, Grade::Again, TODAY);
        assert!((card.ease - 1.3).abs() < 1e-9);
    }

    #[test]
    fn good_schedules_one_then_six_then_the_ease() {
        let first = grade(&base(), Grade::Good, TODAY);
        assert_eq!((first.interval, first.reps), (1.0, 1));
        assert_eq!(first.due, "2026-07-22");
        let second = grade(&card(CardState { reps: 1, interval: 1.0, ..base() }), Grade::Good, TODAY);
        assert_eq!(second.interval, 6.0);
        assert_eq!(second.due, "2026-07-27");
        let third = grade(&card(CardState { reps: 2, interval: 6.0, ..base() }), Grade::Good, TODAY);
        assert_eq!(third.interval, 15.0);
    }

    #[test]
    fn hard_grows_slowly_and_lowers_the_ease() {
        let graded = grade(&card(CardState { reps: 3, interval: 10.0, ..base() }), Grade::Hard, TODAY);
        assert!((graded.interval - 12.0).abs() < 1e-9);
        assert!((graded.ease - 2.35).abs() < 1e-9);
    }

    #[test]
    fn easy_grows_faster_and_raises_the_ease() {
        let graded = grade(&card(CardState { reps: 3, interval: 10.0, ..base() }), Grade::Easy, TODAY);
        assert!((graded.interval - 32.5).abs() < 1e-9);
        assert!((graded.ease - 2.65).abs() < 1e-9);
    }

    #[test]
    fn a_success_never_schedules_less_than_a_day() {
        let graded = grade(&card(CardState { reps: 4, interval: 0.5, ease: 1.3, ..base() }), Grade::Good, TODAY);
        assert!(graded.interval >= 1.0);
    }

    #[test]
    fn a_suspended_card_is_not_due() {
        assert!(!is_due(&card(CardState { suspended: true, ..base() }), TODAY));
        assert!(is_due(&base(), TODAY));
    }

    #[test]
    fn the_due_list_drains_oldest_first() {
        let mut file = SrsFile::default();
        file.cards.insert("b".into(), CardState { due: "2026-07-20".into(), q: "Z".into(), ..base() });
        file.cards.insert("a".into(), CardState { due: "2026-07-19".into(), q: "A".into(), ..base() });
        file.cards.insert("c".into(), CardState { due: "2026-08-01".into(), ..base() });
        let due = due_cards(&file, TODAY);
        assert_eq!(due.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn the_stats_count_what_the_panel_shows() {
        let mut file = SrsFile::default();
        file.cards.insert("a".into(), base());
        file.cards.insert("b".into(), CardState { reps: 3, suspended: true, ..base() });
        file.cards.insert("c".into(), CardState { due: "2026-08-30".into(), reps: 1, ..base() });
        let stats = stats(&file, TODAY);
        assert_eq!((stats.total, stats.due, stats.suspended, stats.fresh), (3, 1, 1, 1));
    }

    #[test]
    fn the_report_forecasts_the_next_two_weeks() {
        let mut file = SrsFile::default();
        file.cards.insert("a".into(), CardState { reps: 2, ..base() });
        file.cards.insert("b".into(), CardState { due: "2026-07-22".into(), ..base() });
        let report = report(&file, TODAY);
        assert_eq!(report.forecast.len(), 14);
        assert_eq!(report.forecast[0], (TODAY.to_string(), 1), "the backlog is today's column");
        assert_eq!(report.forecast[1].1, 1);
        assert!((report.average_ease - 2.5).abs() < 1e-9);
    }

    #[test]
    fn syncing_adds_new_cards_and_prunes_the_gone_ones() {
        let mut srs = SrsFile::default();
        srs.cards.insert("old".into(), CardState { file: "a.md".into(), q: "Velha".into(), ..base() });
        let found = vec![("new".to_string(), "Nova".to_string())];
        let (next, added, removed) = sync_file(&srs, "a.md", &found, TODAY);
        assert_eq!((added, removed), (1, 1));
        assert!(next.cards.contains_key("new") && !next.cards.contains_key("old"));
    }

    #[test]
    fn syncing_keeps_the_schedule_of_a_card_whose_answer_changed() {
        let mut srs = SrsFile::default();
        srs.cards.insert("same".into(), CardState { reps: 7, ease: 2.1, ..CardState { file: "a.md".into(), q: "P".into(), ..base() } });
        let (next, added, removed) = sync_file(&srs, "a.md", &[("same".to_string(), "P".to_string())], TODAY);
        assert_eq!((added, removed), (0, 0));
        assert_eq!(next.cards["same"].reps, 7);
    }

    #[test]
    fn a_vault_wide_sync_does_not_touch_a_note_it_did_not_read() {
        let mut srs = SrsFile::default();
        srs.cards.insert("keep".into(), CardState { file: "ilegivel.md".into(), ..base() });
        let mut found = BTreeMap::new();
        found.insert("a.md".to_string(), vec![("id".to_string(), "P".to_string())]);
        let next = sync_vault(&srs, &found, TODAY);
        assert!(next.cards.contains_key("keep"), "the unread note keeps its schedule");
        assert!(next.cards.contains_key("id"));
    }

    #[test]
    fn the_file_round_trips_and_keeps_the_field_order() {
        let mut file = SrsFile::default();
        file.cards.insert("abcdef0123456789".into(), CardState { suspended: true, ..base() });
        let scratch = Scratch::new();
        let path = scratch.0.join("srs.json");
        save(&path, &file).expect("save");

        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.starts_with("{\n  \"version\": 1,\n  \"cards\": {"), "{text}");
        assert!(text.contains("\"file\": \"Sepse.md\""), "{text}");
        assert!(text.contains("\"suspended\": true"), "{text}");
        let Loaded { file: again, dropped, unreadable, .. } = load(&path);
        assert_eq!(dropped, 0);
        assert_eq!(unreadable, None);
        assert_eq!(again, file);
    }

    #[test]
    fn a_file_written_by_the_phone_is_read_as_is() {
        // The Android app writes `interval` as a Double (`1.0`), the desktop as a Number (`1`), and
        // only `suspended: true` is written at all. Both shapes must land on the same schedule.
        let scratch = Scratch::new();
        let path = scratch.0.join("srs.json");
        std::fs::write(
            &path,
            r#"{"version":1,"cards":{"aa11bb22cc33dd44":{"file":"Patologias/Sepse.md","q":"Tríade do qSOFA?","ease":2.3,"interval":1.0,"reps":1,"due":"2026-07-22","lapses":0},"ee55ff66aa77bb88":{"file":"Protocolo.md","q":"Primeira hora?","ease":2.5,"interval":0.0,"reps":0,"due":"2026-07-21","lapses":0,"suspended":true}}}"#,
        )
        .expect("write");

        let Loaded { file, dropped, .. } = load(&path);
        assert_eq!(dropped, 0);
        assert_eq!(file.version, 1);
        assert_eq!(file.cards.len(), 2);
        let card = &file.cards["aa11bb22cc33dd44"];
        assert_eq!((card.ease, card.interval, card.reps), (2.3, 1.0, 1));
        assert!(!card.suspended);
        assert!(file.cards["ee55ff66aa77bb88"].suspended);

        // And what we write back is read by the phone: same keys, `suspended` only when true.
        save(&path, &file).expect("save");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.contains("\"interval\": 1.0"), "{text}");
        assert_eq!(text.matches("\"suspended\": true").count(), 1, "{text}");
        let again = load(&path).file;
        assert_eq!(again, file);
    }

    #[test]
    fn an_unreadable_file_is_an_empty_schedule() {
        let scratch = Scratch::new();
        let path = scratch.0.join("srs.json");
        std::fs::write(&path, "isto não é json").expect("write");
        let Loaded { file, dropped, unreadable, .. } = load(&path);
        assert!(file.cards.is_empty());
        assert_eq!(dropped, 0);
        assert!(matches!(unreadable, Some(Unreadable::KeptAs(_))), "the bad file was not kept aside: {unreadable:?}");
        let missing = load(&scratch.0.join("nao-existe.json"));
        assert!(missing.file.cards.is_empty());
        assert_eq!(missing.unreadable, None, "a missing file is not a corrupt one");
    }

    #[test]
    fn a_corrupt_schedule_is_kept_aside_not_overwritten() {
        let scratch = Scratch::new();
        let path = scratch.0.join("srs.json");
        std::fs::write(&path, "{\"version\": 1, \"cards\": {\"a\": ").expect("write");
        let loaded = load(&path);
        assert!(loaded.file.cards.is_empty());
        assert!(matches!(loaded.unreadable, Some(Unreadable::KeptAs(_))), "{:?}", loaded.unreadable);
        assert!(!path.exists(), "the bad file is still where a save would overwrite it");
        let kept: Vec<std::path::PathBuf> = std::fs::read_dir(&scratch.0)
            .expect("list")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|kept| kept.file_name().is_some_and(|name| name.to_string_lossy().starts_with("srs.json.corrupt-")))
            .collect();
        assert_eq!(kept.len(), 1, "the unreadable schedule was not kept aside");
        assert_eq!(std::fs::read_to_string(&kept[0]).expect("read"), "{\"version\": 1, \"cards\": {\"a\": ");
        // A save after that writes a fresh file and never touches the copy.
        save(&path, &SrsFile::default()).expect("save");
        assert_eq!(std::fs::read_to_string(&kept[0]).expect("read"), "{\"version\": 1, \"cards\": {\"a\": ");
    }

    #[test]
    fn a_card_with_an_absolute_path_is_dropped() {
        let scratch = Scratch::new();
        let path = scratch.0.join("srs.json");
        std::fs::write(
            &path,
            r#"{"version":1,"cards":{"a":{"file":"C:/vault/Nota.md","q":"P","ease":2.5,"interval":0,"reps":0,"due":"2026-07-21","lapses":0}}}"#,
        )
        .expect("write");
        let Loaded { file, dropped, .. } = load(&path);
        assert_eq!(dropped, 1);
        assert!(file.cards.is_empty());
    }

    #[test]
    fn anki_text_goes_out_tab_separated() {
        let text = to_anki_text(&[("Pergunta?\tcom tab".to_string(), "linha\nquebrada".to_string())]);
        assert_eq!(text, "Pergunta? com tab\tlinha<br>quebrada");
    }

    #[test]
    fn an_anki_text_export_comes_back_as_cards() {
        let text = "#separator:tab\n#tags column:3\nPergunta?\tResposta\tcardio uti\nCom <img src=\"a.png\">\tOutra\t";
        let import = from_anki_text(text);
        assert_eq!(import.cards.len(), 2);
        assert_eq!(import.cards[0].q, "Pergunta?");
        assert_eq!(import.cards[0].a, "Resposta");
        assert_eq!(import.cards[0].tags, ["cardio", "uti"]);
        assert_eq!(import.with_media, 1);
    }

    #[test]
    fn a_cloze_card_without_an_extra_field_is_kept() {
        let import = from_anki_text("A {{c1::mitocôndria}} produz ATP\t\tbio");
        assert_eq!(import.cards.len(), 1);
        assert!(import.cards[0].cloze);
        assert_eq!(import.cards[0].q, "A ==mitocôndria== produz ATP");
    }

    #[test]
    fn anki_fields_become_markdown() {
        assert_eq!(anki_field_to_markdown("{{c1::ATP}} é energia", false), "==ATP== é energia");
        assert_eq!(anki_field_to_markdown("[$]x^2[/$]", false), "$x^2$");
        assert_eq!(anki_field_to_markdown("a<br>b", false), "a b");
        assert_eq!(anki_field_to_markdown("<b>forte</b>", false), "forte");
        assert_eq!(anki_field_to_markdown("&amp; &nbsp; fim", false), "& fim");
        assert_eq!(anki_field_to_markdown("[sound:a.mp3]x", true), "[a.mp3](a.mp3)x");
    }

    #[test]
    fn an_anki_deck_becomes_a_note_of_callouts() {
        let cards = vec![
            AnkiCard { q: "P1".into(), a: "R1".into(), tags: vec!["cardio".into()], cloze: false },
            AnkiCard { q: "A ==x== B".into(), a: String::new(), tags: Vec::new(), cloze: true },
        ];
        let note = anki_to_markdown("Deck", &cards);
        assert!(note.starts_with("# Deck\n\n#cardio\n\n"), "{note}");
        assert!(note.contains("> [!card]- P1\n> R1"), "{note}");
        assert!(note.contains("> [!card]\n> A ==x== B"), "{note}");
    }

    #[test]
    fn media_references_are_collected_and_rewritten() {
        let cards = vec![AnkiCard { q: "![](foto um.png)".into(), a: "![](https://x/y.png)".into(), tags: Vec::new(), cloze: false }];
        assert_eq!(collect_media_refs(&cards), ["foto um.png"]);
        let mut written = BTreeMap::new();
        written.insert("foto um.png".to_string(), "foto-um.png".to_string());
        let fixed = rewrite_media_refs(&cards, &written, "_attachments/");
        assert_eq!(fixed[0].q, "![](_attachments/foto-um.png)");
    }

    #[test]
    fn a_deck_is_split_into_notes_of_a_hundred() {
        let cards: Vec<AnkiCard> = (0..250).map(|i| AnkiCard { q: format!("P{i}"), a: "R".into(), tags: Vec::new(), cloze: false }).collect();
        let chunks = chunk_cards(&cards, 100);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[2].len(), 50);
    }

    #[test]
    fn cards_that_belong_to_no_note_are_let_go() {
        let mut file = SrsFile::default();
        file.cards.insert("aa".into(), new_card("Nota.md", "pergunta", "2026-01-01"));
        file.cards.insert("bb".into(), new_card("", "órfã", "2026-01-01"));
        // A card whose note is merely unreadable keeps its file and its schedule.
        file.cards.insert("cc".into(), new_card("Sumiu.md", "de nota ilegível", "2026-01-01"));
        assert_eq!(drop_orphans(&mut file), 1);
        assert_eq!(file.cards.len(), 2);
        assert!(file.cards.contains_key("cc"));
    }

    #[test]
    fn the_report_never_lists_a_note_without_a_name() {
        // A card left behind by a rewritten question has no note: it is not a note with cards, and
        // a blank row with a number beside it is what the panel showed.
        let mut file = SrsFile::default();
        file.cards.insert("aa".into(), new_card("Nota.md", "pergunta", "2026-01-01"));
        file.cards.insert("bb".into(), new_card("", "pergunta órfã", "2026-01-01"));
        let report = report(&file, "2026-01-01");
        assert_eq!(report.top_files.len(), 1, "{:?}", report.top_files);
        assert_eq!(report.top_files[0], ("Nota.md".to_string(), 1));
    }
}
