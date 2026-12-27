# AGENTS.md — Local Notebook

Desktop app of the Local suite: **pure Rust + forked egui**, no webview/React/TS. The vault is the user's
folder (`.md` files + frontmatter + wikilinks + `_attachments/`); the only state of its own is
`.openobsidian/srs.json`. No account, telemetry or third-party service.

Structure comes from the craft standard (`docs/planos/padrao-craft.md` in dev-notes). The vault contract
with the Android app is files only (backlog B18).

## How work reaches `main` (common to every Local app)

This repository is one of the Local apps. The suite-wide rules live in the maintainer's private
`dev-notes` repository (`AGENTS.md`, `MEMORY.md`, `docs/git-protocol.md`, `docs/planos/padrao-craft.md`).
**If you are an agent and that repository is not on this machine, stop and ask the maintainer before
changing anything:** the rules below are the summary, not the whole.

- **Never in the main checkout.** Work in a worktree `<root>/worktree-claude/<repo>-<topic>` on a
  branch `claude/<topic>`, created from an up-to-date `origin/main`; push the branch. The main
  checkout stays clean on `main`. Nothing is committed directly to `main`.
- **Commits:** in Portuguese, one intent per commit, no `Co-Authored-By`. Everything published in the
  repository (README, ROADMAP, docs, code comments, this file) is in English.
- **Local gate before every push:** `cargo xtask ci` (format, clippy with `-D warnings`, build, unit
  and kittest tests, the app's own checks, `cargo deny`, the `local-libs` mirror check). Never
  `cargo fmt --all`: it reformats the vendored code in `libs/`. Changed `packaging/`? The gate still
  runs: tests read the `.wxs`, `.desktop` and metainfo files.
- **Release only through `release.sh`** (`Styx-Studios-Crates/scripts/release.sh <app> <branch> <X.Y.Z>`
  in `dev-notes`): it merges the green branch, bumps the version, waits for CI on `main` and pushes
  the tag; GitHub Actions builds and publishes. Never create a tag or a release by hand. Changes that
  do not alter the binary (docs, this file, README, workflows, `deny.toml`) need no release: open a
  pull request from the `claude/<topic>` branch, wait for green CI and merge it; no version bump, no tag.
- **Delivery standard** for code and UI:
  - a clean-context review of each unit before the next one;
  - a test that fails without the change for every bug, and a test for every new function;
    `cargo test` never reads or writes the user's real settings, files or AI connections;
  - UI: a visual pass in light and dark, at the window's minimum width and at about 1100 px, using
    mouse **and** keyboard;
  - accessibility: every new or touched control has a name, the right role and works from the
    keyboard (visible focus, Tab order, Enter/Space, Esc), with an automatic kittest check on the
    AccessKit tree;
  - docs that the change made false (README, ROADMAP, this file) fixed in the same change.
- **Dependencies:** every added, removed or updated dependency needs the committed `Cargo.lock` and a
  line in the suite's dependency inventory (kept in a private repository of the organization). No git dependencies.
- **Shared code** (`craft-update`, `craft-mcp`, `craft-ai-ui`, `craft-icons`, `craft-palette` under
  `libs/craft-libs/crates/`, the fonts under `assets/craft-fonts/`, and `libs/local-ai/` where the app
  has it): these are mirrors of `Styx-Studios/local-libs` and `Styx-Studios/local-ai`. Change them at
  the source and sync; `scripts/check-mirror.sh` fails otherwise.
- **Secrets:** never read, copy or print keys, keystores, passphrases or `.env` files.

## Rules
- **Commits:** add files by explicit path (the rest of the commit rule is in the common block above).
- **No git sources:** no dependency may point to `git+` (CI checks it; this applies to the root
  `Cargo.lock` and to the one in `libs/craft-libs`). Everything comes from crates.io (pinned by the lock) or from
  `libs/` (vendored). A new dependency must also be pure Rust (no C) and compatible with the forked egui
  through `[patch]`.
- **egui/winit/craft-libs from the vendored fork**, never from crates.io; never `lab-ui`.
- **craft-update has a single source** (`Styx-Studios/local-libs`): the copy in `libs/craft-libs/crates/update`
  is a mirror — changes are made at the source and replicated with `scripts/sync.ps1 -Mode push`.
- **Never-crash:** no `unwrap`/`expect`/`panic!`/`unreachable!`/`todo!` outside tests (clippy
  blocks them), `unsafe` denied (the one exception is the `remove_var` of the control token's variable near the
  top of `main`, which `#[allow]`s it there alone; a test counts them). Every input (path, file, argument) is hostile until proven
  otherwise — and in a vault, a third-party file is hostile input by definition.
- **Notes belong to the user:** no proprietary format, no rewriting the vault to fit the
  app. Save is atomic (temp + rename), rename preserves `[[links]]`.
- **Disk:** on the maintainer's workstation the `target/` policy of `dev-notes` (`MEMORY.md` §4) applies; elsewhere, `cargo clean` when done.

## What a change must not break
- **The first statement of `main`** is `let opengl = craft_platform::graphics::answer_opengl_probe();`, and nothing
  goes before it: to try the OpenGL driver, the app starts a copy of itself, and that copy runs whatever comes first.
  A test refuses anything else there, and `tests/opengl_probe_copy.rs` (Windows) runs the program as that copy.
- **The window opens through `craft_platform::graphics::Launch`** (`opening()`), never `eframe::run_native`: backends,
  second start, translated message and a non-zero exit code when nothing opens, and `logs/graphics.log` in the
  settings folder. `creator()` owns the settings, the control channel and the roots: `Launch` runs it once at most, and
  drops it, with the channel and its token file, when no window opens.
- **Nothing makes a folder of the new name before `system::migrate_old_names()`**, which runs once per process, after
  the paths that only print or serve (`mcp`, `run`, `commands`, `--version`, `--help`: they migrate nothing) and before
  `--finish-update`, whose helper makes the updater's folder. When the move fails, `legacy::settings_dir()` keeps this
  run in the old-named folder and the next start tries again: whoever needs the settings folder asks it, not
  `system::config_dir()`. `graphics.log` is not written in such a run.
- **The tests stay out of the system of whoever runs them.** The folders, the keychain, the updater, the AI provider
  and the programs of the desktop are reached in `src/system/real.rs`, which the test program does not compile; the
  tests get `src/system/double.rs`. `src/system_tests.rs` refuses a way to the system anywhere else, and a test that
  starts a program, opens the real channel or makes a temporary folder outside `src/scratch.rs` (a folder per call,
  gone with the test, also when it fails). A new way to the system goes into both files.
- **Command line:** `src/automation/launch.rs` (the window, which takes only options) and `src/automation/cli.rs`
  (`mcp`, `run`, `commands`). Arguments are `OsString`. One the app does not have is exit code 2 and no window; an
  unknown option is told by `control_auth::option_name`, and a stray argument, a port or a token without repeating it:
  it may be the control token.
- **What an update would cut** goes into `LocalApp::work_in_progress`, with a test in `src/ui_tests/front_tests.rs`: the
  updater closes the app without asking, so its card is drawn by `update_step` with `show_if`. Only what ends by itself,
  or is on the screen for the person to close, may hold it.
- **The end of a Windows session** (`before_the_session_ends`, in `app/closing.rs`): `write_pending()` on `Query` and
  again on `Ending`, by the rules of any other save. No dialog, no `CancelClose`, no wait on a thread, no panic; what
  there is to say is shown on `Cancelled`. Windows gives about 5 seconds for everything together. Settings that are
  pending get one try, which waits for no other window.
- **The autosave** never touches the editor under someone who is typing: the write every 5 s leaves a conflict, the
  index and the cards for the pause. During an IME composition nothing is written until it ends, or rests for 3 s (a
  pause is enough when the window has no focus).
- **Text in the editor**: what nobody typed there (another note, the note as the disk has it) goes in through
  `VaultState::show_text`, which makes the widget forget its undo history: it lives under the widget's id, and `Ctrl+Z`
  would put one note's text in another. An edit made for the person goes through `replace_buffer`, and is undone.
- **Reviews** (`VaultState::unsaved_reviews`) are the person's work, unlike the rest of `srs.json`, which is rebuilt
  from the notes: a failed write of them holds the close, the vault switch and the update, and is tried again. The file
  is the phone's too, and the phone writes its whole map from memory: `reconcile_srs` reads the file before every write,
  and `review::merge` keeps the later copy of each card. There is no time of review, only the day (`due` minus
  `interval`); on the same day, what was graded here since the last write, then more lapses, then more repetitions. A
  suspension has no date at all, and neither app can end one: a card suspended on either side stays so. (A command that
  ends it needs a rule of its own here.) A card's id has the note's path and the question in it: what the app changes in
  either goes through `VaultState::move_the_cards`, once; the pairs it keeps only translate a file with the old ids, and
  one whose old id a note has again is dropped.
- **Keyboard:** what is in front has it. `LocalApp::covered` (a modal, by egui's `top_modal_layer()`, the held dialog,
  the Settings, the About, the Help, the dialogs of a note, the flashcards, the AI connection) stops the window's keys
  and the review's; `editor_keys::behind_a_modal` stops the editor's. The Settings, the About and the Help are used
  beside the note, and cover nothing while the note has the keyboard. A window that opens takes the keyboard from the
  note, and gives it back, and so do the palette, the review and the vault's windows (`LocalApp::layers`; a new one goes there, and into
  `src/ui_tests/keyboard_tests.rs`, which opens and closes them with real clicks and keys: a hook hides that the click
  took the keyboard before the window was there). A new shortcut goes after the check and into
  `src/ui_tests/front_tests.rs`.
- **`prefs.json`** is written by `prefs::Store`: only what changed in this window, over what the file has now, under
  `prefs.lock`. What this version does not know in the file stays there, and a file that is not JSON is copied to
  `prefs.unreadable.json` first. A failed save is told once, stays pending and is tried by the next one.

## Structure
- `apps/localnotebook` — the app: `main.rs` (args, icon, window), `app.rs` (menu bar, suite buttons —
  palette, theme, gear —, Settings, About with update, the page; the command palette lives in
  `app/commands.rs`, the closes and the end of the session in `app/closing.rs`), `system.rs` (every way to the
  system of the person, with a double for the tests), `scratch.rs` (the tests' folders), `prefs.rs`, `legacy.rs` (the
  "Local Obsidian" names, moved once), `i18n.rs`, `pickers.rs`, `fonts.rs`, `suite_entry.rs` (entry in the catalogue),
  `build.rs` (icon/VERSIONINFO, i18n catalogues, fonts)
- `crates/localnotebook-*` — layers (registered in `xtask/src/layers.rs` `TABLE`); UI only in L5+
- `libs/` — vendored forks: `craft-libs` (with `crates/update` mirrored from `local-libs`), `egui` 079906a,
  `winit` 3fd7ae6, `winprint.rs`, `rustls-rustcrypto`, `local-ai` (the suite's BYOK client, conforming)
- `assets/` — `app-icon/`, `craft-fonts/` vendored (build input `CRAFT_FONTS_DIR`), `ATTRIBUTION.md`
- `i18n/locales/` — TSV catalogues `context⇥EN source⇥translation`, embedded by `build.rs`
- `packaging/` — Windows (WiX/MSI), Linux (AppImage/deb/rpm/tar), Arch (PKGBUILD)
- `xtask/` — `ci`, `fmt`, `assets`, `layers`, `version`, `ico`, `qa-vault`/`qa-shots`/`qa-sample`
- `scripts/check-mirror.sh` — checks the crates and assets (`craft-fonts`) mirrored from `local-libs` against the source (CI and `xtask ci`)

## Build
```
cargo build --locked          # debug
cargo test --locked           # the vendored sources are always used (.cargo/config.toml), same as CI
cargo xtask ci                # the local gate: the same as CI (fmt, clippy, build, assets, layers,
                              # tests, cargo-deny, local-libs mirrors)
packaging/windows/package.ps1 # MSI + portable (Windows)
packaging/linux/package.sh    # AppImage/deb/rpm/tar (Linux)
```

## Assets
- No proprietary product assets. Only own work, public domain/CC0, CC-BY with
  attribution, OFL or permissive (MIT/Apache).
- Every asset has a line in `assets/ATTRIBUTION.md` in the same commit (`cargo xtask assets` checks it;
  `libs/` is a vendored tree and carries the attribution of its origin).
- Fonts beyond what egui embeds live in craft-fonts (`assets/craft-fonts`).

## Agent-native (MCP)
Every app command is reachable by an agent. The server is `localnotebook mcp` (stdio), on top of the
suite's `craft-mcp` (`libs/craft-libs/crates/mcp`, source `local-libs` — mirror, do not edit), with
three tools: `command_list` (the catalogue: id, label, menu, `appOnly` and the parameter schema),
`command_run` (one id with `params`) and `command_batch` (steps in order, with `"$N.path"` pulling the
result of an earlier step). Without an MCP client: `localnotebook commands [--search TEXT]` prints the
catalogue and `localnotebook run --in VAULT --script job.json` runs the same steps. The catalogue is
`src/automation/catalogue.rs`: the palette commands (`src/app/commands.rs`) plus the read and
write side of the same vault — `note.open`, `note.read`, `note.write`, `vault.inspect`, `vault.search` and
`vault.diagnostics` (what the editor, the sidebar, the search panel and the diagnostics window
show). No new actions.

The vault is the document: the headless mode opens, reads, writes, creates, renames (rewriting the `[[links]]`) and
searches **through the app's own `VaultState`** (`src/automation/session.rs` — the same atomic
writes, the same index and the same search engine), and the window uses the same functions in
`src/live.rs`. HTML/PDF export too: `write_html`/`write_pdf` in `app.rs` are the same as the menu's.
What needs the window (pickers, viewport, review session, AI chat, updater, quit) says
`appOnly` and the headless mode refuses it, pointing to live mode.

Live mode: `localnotebook --control PORT` (1 to 65535) opens the JSON channel on `127.0.0.1` and
`localnotebook mcp --connect PORT` connects MCP to it (bare port = loopback; a host that is not loopback is
refused before connecting). The channel is authenticated with the suite's `craft_mcp::control_auth`
(`src/automation/control.rs`; the rules are the README of `libs/craft-libs/crates/mcp`):

- **Handshake.** The first line of every connection must be `{"id":…,"method":"auth","params":{"token":"…"}}`.
  A wrong or missing token, or no line within 10 s, is answered `authentication required` and closed before any
  line it sent runs. Two refusals say `busy` instead: a connection still waiting when the gate needs its place
  (16 waiting at once; the oldest gives way), and a ninth authenticated connection (8 are served at once).
- **The token.** `--control-token TOKEN` (at least 16 bytes of UTF-8), else `LOCALNOTEBOOK_CONTROL_TOKEN`, else a
  random one written to `control-PORT.token` for the port the listener really has, in
  `%USERPROFILE%\.localnotebook` on Windows (the profile's ACL: the user, the administrators and `SYSTEM` can read
  it) or `$XDG_RUNTIME_DIR/localnotebook` / `~/.cache/localnotebook` elsewhere (0600 in a 0700 folder). The channel
  name is `localnotebook` (`control::CHANNEL`); the old `LOCALOBSIDIAN_` prefix is not read for it. When no token
  can be set up (an invalid variable, no user folder, a folder that is a link) the app does not start, as with a
  taken port; the reason goes to stderr.
- **The variable never reaches a child.** `main` takes `LOCALNOTEBOOK_CONTROL_TOKEN` out of its own environment right
  after the OpenGL probe, in every mode (`var_os` and `remove_var`, before any thread exists; the crate denies
  `unsafe` and allows it on that block alone), and hands the value over: to the window's channel
  (`ServerToken::establish_with_variable`) and to `mcp` (`reach_app_with_variable`). The one process the app starts
  itself, the system's handler for an attachment or a folder (`src/opener.rs`), also has the variable removed from
  its environment; the opener behind a link (`ctx.open_url`), the updater's helper and the file picker never
  inherit it. An invalid value is an error only where the suite's lib reads it: with `--control` and no
  `--control-token`, and in `mcp` without `--connect` or with `--connect` and no token flag (`--headless`, a root
  flag, `--control-token` and `--control-token-file` never read it). On Linux the process's initial environment
  stays readable in `/proc/PID/environ` by the same user.
- **The file's life.** The `Control` (in `LocalApp::control`) owns the `ServerToken` and the gate's `AcceptLoop`;
  the main thread drops it when the window closes, which removes the file and then closes the port (in that order,
  so another start on the port cannot lose the file it has just written). When no window opens, `Launch` drops what
  would have made the app, and the file goes too. Nothing removes it when the process is killed, the session ends under it, or a panic does not unwind to the app's state: the
  file then stays until the next run on the same port replaces it (or, with a chosen token, removes it). The
  window's argument mistakes (exit code 2) are checked before the channel opens, and nothing calls
  `std::process::exit` after it; an exit path added there must drop the `Control` first.
- **Idle connections.** An authenticated connection that sends nothing for 600 s is closed by the app without a
  word; `Remote` (the `mcp` bridge) notices and reconnects, with the token, at its next call.
- **The client.** `mcp --connect PORT` sends `--control-token TOKEN`, else the token in `--control-token-file FILE`,
  else `LOCALNOTEBOOK_CONTROL_TOKEN`, else the file the app generated for that port, so an agent of the same user
  needs no flag when the app's token was generated (a token chosen with the flag or the variable writes no file:
  the client then needs it too). The token flags need `--connect`. `mcp` without `--connect` drives the app at
  127.0.0.1:7979 only when this app's generated file for that port is there, sending only that file's token.
  Otherwise it runs headless, with the reason on stderr (`localnotebook: headless (…)`): no such file, nothing
  listening there, or something there that is not this app's channel. It is an error instead when the variable
  is not a token, the file cannot be read, or the app is busy (or takes the token and closes without a word).
  Every `mcp` error goes to stderr: stdout is the client's JSON-RPC channel. "start the app with
  `--control PORT`" is said only when nothing listens at a port given with `--connect`.
- **Gate events** (`on_event`) run on the gate's threads, the accepting one included: the callback only
  `try_send`s the two worth saying (a failing listener, no thread for a connection) to a bounded channel, and a
  `control-log` thread writes them, so a full stderr pipe never blocks the accept loop (nor the window's close,
  which waits for it). After the channel opens, every message uses `let _ = writeln!(stderr)`, never
  `eprintln!`, which panics on a failed write. No profile sets `panic = "abort"`, but a panic that does not
  unwind to the app's state would leave the token file.
- **Tests** never touch the real profile, variable or port 7979: `craft_mcp::control_auth::testing::TestTokenDir`
  (dev-dependency feature `testing`) for the server's token, the client's lookup, `mcp`'s decision
  (`TestTokenDir::reach_app`, with a free port as the default one) and the isolated child in
  `tests/agent_native.rs`; the gate's limits are short in tests. The window's path first moves the folders of the
  app's old name, so that file's `binary()` is always a portable copy of the program with every settings, data, AI and
  updater folder inside the test's folder. The window's own binary is started with
  `--control` only on the two paths that end before the window (an invalid variable; a port the test holds, where
  the app stops before any token is set up and prints nothing of the variable), each under a deadline that kills
  it if it goes on. A channel that opens leads to the window, so the binary's open channel is left to the pass in
  a window.

`--automation-read-root DIR`/`--automation-write-root DIR`
(repeatable, `--flag=DIR`) confine the files the commands open, read, write and export
(rename needs write access to the whole vault: it can rewrite any note); a kind without a root does not
grant any of that access, and a root outside the vault is the user's consent to reach it. What holds by
mode (`Mode` in `src/automation/session.rs`, where the rules and their tests live):
- **Every mode, flags or not:** a note is what the vault tree lists (a `.md` file, not hidden, in no hidden
  folder of the vault, no trailing dot or space, no `:`). `note.*`, `file.rename`, `file.save` and the
  exports take only that, the open note included; `file.new` and `file.rename` only ever make that, never
  under a Windows device name (`CON`, `NUL`, `COM1`…), and `file.new` creates `<name>.md` from the name it
  checked (a final `.md` is taken off first). An export is written only under its format's extension
  (`.html`/`.htm`, `.pdf`), never to a name with `:` (an NTFS stream), and carries only the files the note
  shows that are inside the vault and in no hidden folder of it, of any kind (the result counts the others
  as `skipped`; the menu's export leaves them out too and says how many in the status line).
- **No flag, every mode:** the note paths (`note.*`, `file.rename`, the `note` of `file.export_*`, the
  `folder` of `file.new`; absolute, relative with `..` or a bare name) are resolved with their links
  followed and refused outside the open vault; an absolute path with no vault open is refused too. A note
  inside the vault is, flags or not, used and answered under the vault's own path (`Pasta/Nota.md`), whatever name reached it
  (`\\?\`, an 8.3 short name, a link from outside into the vault).
- **No flag, the window's channel (`--control`):** `file.open` reopens only the open vault or the one the
  app remembers, and the export destination must be inside the open vault.
- **No flag, headless (`mcp`, `run --script`):** any folder opens as the vault and an export goes anywhere.
- Still open: the reading view shows a picture from outside the vault. With an app running, the flags go to the
  app (`localnotebook --control PORT --automation-read-root DIR …`). All three paths have tests in
  `tests/agent_native.rs`. On Windows the release binary is a GUI-subsystem binary: `commands`/`run` must have
  their output redirected or come from an MCP client, which already pipes them; the same goes for the control
  channel's messages on stderr (a token that cannot be set up is not shown in a window).

## Upstream and the `C:\Dev\storytold` folder

Mentions of `storytold/*` in code, comments, docs and attributions are historical reference and
a license obligation. **Nothing** is read from `C:\Dev\storytold` in build, test or release: everything comes from the
repository itself (crates.io pinned by the lock + `libs/`/`assets/craft-fonts` vendored).
