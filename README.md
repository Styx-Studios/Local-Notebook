<p align="center">
  <img src="assets/app-icon/localnotebook-1024.png" width="96" height="96" alt="Local Notebook icon">
</p>

<h1 align="center">Local Notebook</h1>

<p align="center">
  Markdown notes in a plain folder, for Windows, Linux and Android. No account, no sync service, written in Rust.<br>
  <a href="https://github.com/Styx-Studios/Local-Notebook/releases/latest">Download</a> ·
  <a href="ROADMAP.md">Roadmap and status</a> ·
  <a href="#where-it-comes-from">Where it comes from</a> ·
  <a href="#how-it-is-made">How it is made</a>
</p>

Local Notebook is not affiliated with Obsidian or Dynalist Inc. It opens the same kind of vault (a
folder of Markdown files), but it is a separate app.

## How your notes are stored

A vault is a folder you already have. Notes are `.md` files with optional YAML frontmatter,
attachments go in `_attachments/`, and the only extra file the app writes is
`.openobsidian/srs.json` (flashcard review state). There is no database and no hidden copy: any
other editor or sync tool (OneDrive, Syncthing, git) sees exactly what the app sees, and changes made
outside are picked up while the app is open. Saves are atomic (a temporary file, then a rename), so a
crash never leaves half a note.

## What it does

- Notes with `#tags`, `[[wikilinks]]` (resolved to the nearest note), embeds (`![[Note#Section]]`),
  backlinks, aliases and templates.
- Edit, Read or Split view; the reading view draws headings, lists, tasks you can tick, quotes,
  callouts, tables, code and images.
- Search across the vault with `tag:`, `path:`, `file:`, quoted phrases, exclusions and regex.
- Slash commands (`/`) to insert blocks, an outline of the open note, daily notes.
- Flashcards from callouts and cloze deletions, reviewed with SM-2 scheduling; the Android app reviews
  the same cards.
- Import `.odt` and `.docx` as notes; export a note as HTML or as a PDF with real, selectable text.
- Optional AI chat (about the open note, plus the notes you name in the question) and flashcard generation
  with your own provider.
- Interface in English, Portuguese, Spanish and Japanese; system, light or dark theme.

The full list, what it deliberately does not do (plugins, built-in PDF viewer, rendered math) and
why, is in the [roadmap](ROADMAP.md).

## Android

The Android app lives in [`android/`](android/) and opens the same vaults, through the system file
picker. Its APK is one of the files of each release.

### Updating on Android

Every release carries one APK, `LocalNotebook-Android-vX.Y.Z.apk`, signed with the same key and with
a higher version code than the one before, so it installs over the copy you have and keeps your
settings. The vault is a folder of your own and is never touched by an update. Two ways to get it:

- **In the app:** Settings → Updates. Off until you turn it on; then the app asks GitHub at most once a day,
  shows the new version and downloads it only when you tap Update, then hands it to Android's own installer,
  which asks you to confirm.
- **[Obtainium](https://github.com/ImranR98/Obtainium):** add the app with the source URL
  `https://github.com/Styx-Studios/Local-Notebook`. No filter is needed: the APK is the only one in the
  release, and the tag `vX.Y.Z` is the app's version.

Pick one of the two for each app. Both install the same file, but Android lets only the app that
installed the current version update it without asking; if the in-app updater and Obtainium take
turns, each one has to ask for confirmation every time, and Obtainium's background updates can stay
pending until you open it and confirm.

## Download

Windows 10/11 (x64): `.msi` installer or portable `.zip`. Linux (x86_64): `.AppImage`, `.deb`,
`.rpm`, Arch package or `.tar.gz`. Android: `.apk`. All in
[Releases](https://github.com/Styx-Studios/Local-Notebook/releases). macOS is not published.

Each release has a `SHA256SUMS.txt` with the SHA-256 of every file. To check a download, compare
its hash with the file's line there (`sha256sum <file>` on Linux, `Get-FileHash <file>` in
PowerShell). The in-app updater makes the same check and refuses a file that doesn't match.

## Network and privacy

- Your notes never leave the folder you chose.
- On start the desktop app asks GitHub whether a newer version exists, and installs it only if you accept
  (Settings → "Check for updates at startup" turns that off; Help → Check for Updates… asks again). On
  Android the update check is off until you turn it on.
- AI does nothing until you add a provider and your own key (any OpenAI-compatible service, or a
  local server such as llama.cpp or Ollama). Only the note or text you send goes to it.
- No account, analytics or crash reporting.

Security notes: the app's own code (the app and its own crates) has no `unsafe` blocks but one line (at start the
app takes the control channel's token variable out of its own environment, before any thread exists), the
agents' live channel to the window (`--control PORT`) listens on loopback only and runs nothing for a connection
that does not first send its token ([AGENTS.md](AGENTS.md)), the reading
view never loads anything from the internet, and releases are built by GitHub Actions from a tagged
commit with locked dependencies checked by `cargo-deny`.

## Where it comes from

Until version 1.9 this app was called Local Obsidian; it was renamed because Obsidian is another
company's trademark.

Local Notebook is our own app, written in Rust on the structure every Local app shares (it was started
from our app template). There is no upstream project to fork. It is a small app that starts fast, with
no web engine between your files and the screen, and the same shell, updater and release process as
the other Local apps. It has no plugin system.

## How the app is built

| Crate | Role |
|---|---|
| `vault` | folder scan, note tree, the index (tags, aliases, backlinks), link resolution, safe writes |
| `md` | the note format: frontmatter, tags, wikilinks, embeds, the reading model |
| `atomic` | atomic file replacement: a synced temp file renamed over the target, never a write in place |
| `editor` | editing commands as pure text transforms (wrap, list continuation, checkboxes) |
| `review` | spaced repetition and the shared `srs.json` |
| `convert` | `.odt` / `.docx` import |
| `pdf` | PDF export with real text |
| `ai` | the optional AI chat |

None of these crates knows about the UI or the file system beyond what its role needs;
`cargo xtask layers` enforces the direction. The desktop app (`apps/localnotebook`) puts them behind
an egui interface.

## Keyboard shortcuts

`Ctrl+Shift+F` search, `Ctrl+Shift+O` outline, `Ctrl+B` / `Ctrl+I` / `Ctrl+E` bold / italic / code,
`Ctrl+Shift+E` highlight, `Ctrl+Enter` checkbox, `Ctrl+S` save (it also autosaves),
`Ctrl+=` / `Ctrl+-` / `Ctrl+0` zoom. Help → Keyboard shortcuts and help lists them all, with the note syntax.

### Keyboard only and screen readers

`Tab` and `Shift+Tab` walk every control of each screen and dialog, and `Space` or `Enter` activates the focused
one; a test walks them on every change, so a control that Tab cannot reach fails the build. The one exception is
the note's source editor, where `Tab` and `Shift+Tab` indent the lines: press `Esc` to leave it, and `Tab` goes on
from there. Controls announce a name and a role to screen readers through AccessKit (UI Automation on Windows,
AT-SPI on Linux). We have not yet run the app end to end with NVDA, Narrator or Orca: if something reads wrong or
cannot be reached, please open an issue.

## Build from source

```sh
git clone https://github.com/Styx-Studios/Local-Notebook
cd Local-Notebook
cargo run --release -p localnotebook
cargo xtask ci        # all local checks
```

`cargo xtask qa-vault` builds a test vault of 580+ notes covering every block type, and
`cargo xtask qa-shots` screenshots the app on it at four window widths.

## How it is made

Local Notebook follows the same rules as every Local app: local files and no account, Rust only
(including the UI and the cryptography), one self-contained repository per app, governed
dependencies, releases built from a tag, optional AI with your own provider, and MCP so
agents can use the app. Most of the code is written by AI coding agents
from written plans, reviewed by the maintainer and held to the same checks and CI. The reasons for
each decision:
[How we make the Local apps](https://github.com/Styx-Studios/.github/blob/main/profile/README.md#how-we-make-the-local-apps).

## License

MIT or Apache-2.0, at your option ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE));
third-party notices in [NOTICE](NOTICE) and asset credits in
[assets/ATTRIBUTION.md](assets/ATTRIBUTION.md). Other Local apps: [the full list](https://github.com/Styx-Studios).
