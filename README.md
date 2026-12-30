<p align="center"><img src="assets/spare.png" width="160" alt="Spare logo"></p>

<h1 align="center">Spare</h1>

<p align="center">
  <a href="https://github.com/7ucardie/Spare/actions/workflows/ci.yml">
    <img alt="CI" src="https://img.shields.io/github/actions/workflow/status/7ucardie/Spare/ci.yml?branch=main&label=CI&style=for-the-badge">
  </a>
  <a href="LICENSE">
    <img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-009688.svg?style=for-the-badge">
  </a>
  <a href="https://github.com/7ucardie/Spare/issues">
    <img alt="GitHub Issues" src="https://img.shields.io/github/issues/7ucardie/Spare?color=F44336&style=for-the-badge">
  </a>
  <a href="https://github.com/7ucardie/Spare/stargazers">
    <img alt="GitHub Stars" src="https://img.shields.io/github/stars/7ucardie/Spare?color=FFEB3B&style=for-the-badge">
  </a>
  <a href="https://github.com/7ucardie/Spare/network">
    <img alt="GitHub Forks" src="https://img.shields.io/github/forks/7ucardie/Spare?color=2196F3&style=for-the-badge">
  </a>
</p>
<p align="center">
  <img alt="Rust edition 2024" src="https://img.shields.io/badge/Rust-edition%202024-DEA584.svg?logo=rust&logoColor=white&style=for-the-badge">
  <img alt="egui 0.38" src="https://img.shields.io/badge/egui-0.38-FF5722.svg?style=for-the-badge">
  <img alt="macOS arm64 and x64" src="https://img.shields.io/badge/macOS-arm64%20%7C%20x64-000000.svg?logo=apple&logoColor=white&style=for-the-badge">

If this disk died now, what would you lose? Spare shows the state of Time Machine and, for every folder
that holds your own work, whether that work exists anywhere else: in a backup, in a cloud-synced folder,
or on a git remote. Rust and egui, for macOS.

## Install

On a Mac, the app needs macOS 26 or newer.

Download `spare-<version>-darwin-arm64.tar.gz` (Apple silicon) or `-darwin-amd64.tar.gz` (Intel) from
the [latest release](https://github.com/7ucardie/Spare/releases/latest), unpack it and move `Spare.app`
to Applications. `SHA256SUMS` in the release lists the checksum of each file. The app is signed with a Developer ID and notarized by Apple, so macOS opens it
without asking.

Or [build it yourself](#build-and-run). A tag `vX.Y.Z` that matches the version in Cargo.toml makes a
release: the Release workflow builds both archives and publishes them.

A release can also be started from GitHub's Actions tab, on a phone too: Release › Run workflow, with the tag (it must match the version in Cargo.toml). Publishing `patina-spare` to crates.io comes after, by hand, once the release has been tried: Publish › Run workflow publishes the commit of the release whose version is in Cargo.toml, and refuses when that release is not published yet. It needs the repository secret `CARGO_REGISTRY_TOKEN`.

**Where a download comes from.** Every file of a release, `SHA256SUMS` included, has a build attestation from GitHub: proof that this repository's Release workflow made it from the tagged commit. Check one with `gh attestation verify <file> -R 7ucardie/Spare`. It does not replace Apple's signature: the release signs the app with a Developer ID and has Apple notarize it, with the six signing secrets named at the top of .github/workflows/release.yml; a release made without them would be signed ad hoc, and macOS would ask once before opening it.

## What it shows

**Backups** (top): Time Machine in one line, as `tmutil` describes it.

| Line | When |
| --- | --- |
| Last backup 3 hours ago to *name* | The newest backup is less than 3 days old (the name only with a single destination) |
| No backup for 12 days | It is 3 days old or more: a warning, and an alarm from 10 days |
| A backup is running: 42 % | Followed every 3 seconds while it runs and Spare is on screen |
| Time Machine is not set up | No destination is configured |
| …hidden without Full Disk Access | macOS did not give the dates; a button opens the Privacy settings |

Below it: each destination with its kind and mount point, whether automatic backups are on (when the
preferences say so), the local snapshots of this disk (how many, oldest and newest), and the number of
exclusions listed in Time Machine's settings. Other backup tools that are installed are named: Backblaze,
Arq, Carbon Copy Cloner, SuperDuper, ChronoSync, CrashPlan, Duplicati, restic, borg and rclone.

**Folders** (main): the folders of your home folder that are not hidden and not Library, Applications or
Public, plus every git repository up to three levels below them. `node_modules`, `target`, `Library`,
hidden folders and anything on another volume are not looked into, and a repository is not searched for
more repositories. **Add Folder…** lists another folder and the repositories below it; these are
remembered in `~/Library/Application Support/Spare/settings`.

| Column | Meaning |
| --- | --- |
| Folder | Name, with the path on hover |
| Verdict | Safe, Partly or At risk |
| Why | The reason, in words |
| Time Machine | Included or Excluded (`tmutil isexcluded`), or Not set up |
| Cloud | The service that syncs the folder, judged by where it is |
| Git | Repositories only: No remote, Pushed, or what is unpushed, changed and stashed |
| Size | Empty until you ask: Measure adds up the folder on a background thread, up to 2,000,000 files |
| Last change | The newest change to the folder or anything directly in it |

| Verdict | When, in this order |
| --- | --- |
| Safe | Time Machine includes the folder and its newest backup is less than 3 days old; or the folder is inside a cloud-synced folder; or it is a git repository with a remote, no commit that is on no remote, nothing uncommitted and no stash |
| Partly | A git repository with a remote that holds commits, changed files or stashes that exist only here; or Time Machine includes the folder but its newest backup is 3 days old or more, or its date cannot be seen |
| At risk | None of the above: no backup covers it, it is not synced, and it has no remote |

A cloud folder and a git remote are copies, not backups with a history, and Spare says "copy in iCloud
Drive", never "backed up". The cloud services recognised are iCloud Drive (`~/Library/Mobile Documents`,
which is also where Desktop and Documents really are once they are linked into iCloud Drive), and
Dropbox, Google Drive, OneDrive, Box and pCloud under `~/Library/CloudStorage` or in their older folder in
the home folder while their app is installed.

Git is asked with commands that only read, with a time limit, and never over the network: "pushed" means
as of your last push or fetch.

**Toolbar**: search (⌘F) by name or path, every word must match; All, At risk, Partly and Safe with their
counts; Repositories only; Add Folder…; Refresh (⌘R). Click a column to sort by it; the default is At
risk first, then Partly, then by name. Nothing is asked again until you refresh, except the status
of a backup while one runs; when it ends, everything is gathered once more.

**Inspector** (right) for the selected folder: the verdict as a sentence, then the evidence. Whether Time
Machine includes it and, when it does not, the rule that excludes it when Spare can see it (an entry of
the exclusion list, or the folder that carries the do-not-back-up mark). The cloud service. For a
repository each remote's URL with any credentials in it removed, the branches that hold unpushed commits
with how many each, the number of uncommitted files and of stashes. The size, with Measure. The last
change.

**Actions** for a folder: Reveal in Finder, Copy Path, Open Terminal Here; Inspect in RustDU and Inspect
in Hangar; Measure Size. The Folder menu offers them for the selected folder, and right-clicking a row
selects it and opens the same menu: the same items in the same order and groups, one that does not apply
shown disabled. The inspector shows all but Measure Size as buttons, and Measure next to the size. With
[RustDU](https://github.com/7ucardie/RustDU) installed, Inspect in RustDU opens the folder there; with
Hangar installed, Inspect in Hangar opens a git repository there.

**Back Up Now…** is the one thing Spare does that is not reading: behind a confirmation it asks Time
Machine to start a backup (`tmutil startbackup --auto`), and only when a destination is configured. Spare
changes no setting and no exclusion, deletes no snapshot and no backup, and never asks for a password.

**Menus** are in the macOS menu bar: File (Add Folder…, Refresh), View (the four filters, Repositories
Only, Find…), Backup (Back Up Now…, Open Time Machine Settings, Open Full Disk Access Settings) and Folder
(the actions above, for the selected folder).

Click selects, right-click selects and opens the Folder menu for that row, ↑ and ↓ move the selection,
Esc clears the search and then the selection. `spare ~/code/app` starts with that folder selected,
listing it until you quit if it was not in the list; `spare thesis` starts with that search.

**In the Patina suite**: Spare is also a library, and a section of
[Patina](https://github.com/7ucardie/Patina). There, Inspect in RustDU and Inspect in Hangar open in
those sections, and the other sections can ask Spare about a folder.

**As a Patina module**: `spare --patina-module` runs Spare without a window of its own, for Patina to
show inside its window. Patina sends it the mouse, the keyboard and its theme over stdin; Spare answers
with what it drew, its menus and its links over stdout (the protocol is src/module.rs, the same file in
Patina and every module). The folder panel of Add Folder… is shown by Patina on its window; Patina
0.2.0 cannot show it, and there Spare says "Update Patina to choose files here" instead. It quits when
Patina tells it to or goes away. Patina installs it from its catalog, or runs a build of your own when
its settings name it: `module = /path/to/Spare.app`.

### What Spare cannot know

- **What other backup tools cover.** They are found by their app or program being installed. Spare does
  not read their data, so a folder they back up can still show as At risk.
- **Whether a cloud service has finished uploading**, or whether it keeps old versions. Spare only sees
  that a folder lies inside a synced folder.
- **Time Machine's backup dates without Full Disk Access.** macOS refuses them; Spare then says so and
  counts an included folder as Partly, not Safe.
- **Which rule of macOS's own excludes a folder.** Only your exclusion list (when the preferences are
  readable) and the do-not-back-up mark can be named.
- **Whether a backup is intact**, and what changed in a folder after the backup was made.
- **What a git remote has now.** Spare never fetches. Files git ignores are on no remote.
- **Other volumes.** Only the disk of the home folder is judged.

**Flows:** [docs/FLOWS.md](docs/FLOWS.md) walks through the common questions step by step, alone and together with the other apps in Patina.

## Command line

`spare-cli` is the same check without the window: for a terminal, a script, or Patina's AI mode. It prints
the state of Time Machine and a verdict per folder, as a table or JSON with `--json`, and only reads.

```sh
spare-cli                         # Time Machine, and every work folder and repository
spare-cli --at-risk               # only what is not safe
spare-cli --json | jq '.folders[] | select(.verdict == "At risk") | .path'
spare-cli code/                   # folders whose path contains "code/"
```

| Option | Does |
| --- | --- |
| `--at-risk` | Only folders that are not Safe |
| `-n`, `--top N` | How many rows (default all) |
| `--json` | JSON instead of a table; times in Unix seconds. `caveat` says what a Safe leaves unsaid, such as files git ignores |

It finds the same folders as the window (your settings' extra folders included), asks `tmutil` and `git`
the same read-only questions, and never starts a backup. Remote URLs come without credentials.

## Build and run

```sh
cargo run --release                # every folder
cargo run --release -- thesis      # start with a search
cargo run --release -- ~/code/app  # start with that folder selected
```

Checks, as CI runs them on macOS:

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

The tests ask `tmutil` and `git` on the machine they run on and make throwaway repositories in the temp
dir, so they only run on macOS; none of them starts a backup or changes Time Machine. tests/module.rs
starts `spare --patina-module` and checks its hello, its first frame and that it quits. Successful CI runs
also store an ad-hoc signed Apple Silicon app under the workflow run's Artifacts. That build is not
notarized.

## Package and sign

`packaging/macos-app.sh` wraps the binary in `Spare.app` with the icon and signs it ad hoc, or with
`SIGN_IDENTITY` set, with your Developer ID and the hardened runtime:

```sh
cargo build --release
sh packaging/macos-app.sh target/release/spare 0.1.0 out
SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" sh packaging/macos-app.sh target/release/spare 0.1.0 out
```

## Part of the Patina suite

Spare works on its own, and is one of the apps of the [Patina suite](https://7ucardie.github.io/Patina/):
Redline (processes), RustDU (disk), Hangar (AI coding projects), Ignition (startup items), Spare
(backups), Relay (network), Scout (what stands out), Lookout (other computers and clusters) and
Contain (acting, after asking). [Patina](https://github.com/7ucardie/Patina) runs them in one window,
with one menu bar and links from one app to another. In Spare on its own, the Spare menu › The Patina Suite… lists the
others, opens the ones you have installed and links to the download of the rest; inside Patina it is
not shown. The list is src/suite.rs, the same file in every app.

## Bills of materials

Every CI run stores what the build is made of under its Artifacts (`bom`): an SBOM and a CBOM (the
cryptography the crates and the system programs bring), CycloneDX 1.7, and the SBOM again in 1.6 for
tools that read no newer. They come from Patina's action, `.github/actions/bom`, pinned to a commit;
see [Patina's README](https://github.com/7ucardie/Patina#bills-of-materials). Releases attach them as `spare-<version>.sbom.cdx.json` and so on, listed in `SHA256SUMS`.

## Layout

```
src/main.rs        the program: `spare::run` with an optional folder or search, or a Patina module
src/lib.rs         the library: `App`, `Link`, `run` and `serve_module`, for the Patina suite
src/cli.rs         `spare-cli` (src/bin/spare-cli.rs): options, the table and JSON
src/menu.rs        the menus as data, and the macOS menu bar built from them
src/module.rs      the Patina module protocol, copied verbatim from Patina
src/run.rs         runs a program with a time limit and reads what it prints
src/tm.rs          Time Machine: tmutil and its preferences parsed, the headline, Back Up Now
src/tools.rs       other backup tools, by their app or binary
src/cloud.rs       which cloud service syncs a folder, by where it is
src/git.rs         what of a repository exists only here; credentials stripped from URLs
src/folders.rs     finding the folders, the verdict, last change, Measure, the settings file
src/scan.rs        worker threads: one gathering of everything, answers over a channel
src/gui.rs         window: toolbar, backups panel, folder table, inspector, dialog
assets/            icon
packaging/         macOS .app script
```

## From crates.io

Published as `patina-spare` when a release is made:

```sh
cargo install patina-spare
```

It installs `spare` and `spare-cli`; the library is still called `spare` in Rust code.
