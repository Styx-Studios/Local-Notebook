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
  blocks them), `unsafe` forbidden. Every input (path, file, argument) is hostile until proven
  otherwise — and in a vault, a third-party file is hostile input by definition.
- **Notes belong to the user:** no proprietary format, no rewriting the vault to fit the
  app. Save is atomic (temp + rename), rename preserves `[[links]]`.
- **Disk:** on the maintainer's workstation the `target/` policy of `dev-notes` (`MEMORY.md` §4) applies; elsewhere, `cargo clean` when done.

## Structure
- `apps/localnotebook` — the app: `main.rs` (args, icon, window), `app.rs` (menu bar, suite buttons —
  palette, theme, gear —, Settings, About with update, the page; the command palette lives in
  `app/commands.rs`), `i18n.rs`, `pickers.rs`, `fonts.rs`, `suite_entry.rs` (entry in the catalogue),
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

Live mode: `localnotebook --control PORT` opens the JSON channel on `127.0.0.1` and
`localnotebook mcp --connect PORT` connects MCP to it (bare port = loopback; a host that is not loopback is
refused before connecting). `--automation-read-root DIR`/`--automation-write-root DIR`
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
- Still open: the channel has no token (any local process that reaches the port drives the window), and
  the reading view shows a picture from outside the vault. With an app running, the flags go to the app.
  All three paths have tests in `tests/agent_native.rs`.

## Upstream and the `C:\Dev\storytold` folder

Mentions of `storytold/*` in code, comments, docs and attributions are historical reference and
a license obligation. **Nothing** is read from `C:\Dev\storytold` in build, test or release: everything comes from the
repository itself (crates.io pinned by the lock + `libs/`/`assets/craft-fonts` vendored).
