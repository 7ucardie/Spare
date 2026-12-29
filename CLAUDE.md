# Spare

If this disk died now, what would be lost: the state of Time Machine and, per folder, whether the work in
it exists anywhere else. Rust (edition 2024), egui/eframe, the same stack and packaging as
[RustDU](https://github.com/7ucardie/RustDU). macOS only.

## Checks

Run all three before saying a change works, and quote their result:

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

The tests run `tmutil` (reading only) and `git` on this machine, and make throwaway repositories in the
temp dir, so they only run on macOS. Keep parsing and judging in plain functions with a fixture test:
`parse_destinations`, `parse_status`, `parse_backups`, `parse_snapshots`, `needs_full_disk_access`,
`parse_prefs`, `parse_isexcluded`, `headline`, `parse_remotes`, `strip_credentials`, `verdict`,
`cloud::provider`, `tools::found`, `discover`, `parse_settings`, `build_rows`, and for `spare-cli`
`cli::parse`, `rows`, `text`, `json`. tests/module.rs runs the
binary as a module: hello, a first frame, the Add Folder panel with a Patina that shows panels and
without one with Patina 0.2.0's, Quit, and quitting when stdin closes.

## Rules

- Code by [ponytail](https://github.com/DietrichGebert/ponytail): the smallest change that fully solves the task.
  In this order: leave it out, reuse what is here, std or macOS itself, a crate already in Cargo.toml, and only
  then new code. No new dependency for a few lines, no option or abstraction nobody asked for; deleting beats
  adding. Never cut checks on input from outside, errors that would lose data, security, accessibility or tests.
- Spare only reads. The one call that acts is `tm::start_backup` (`tmutil startbackup --auto`), behind
  the Back Up Now dialog and only offered when a destination is configured. It changes no setting, no
  exclusion and no file, and never deletes a snapshot or a backup. The one file Spare writes is its own
  settings file.
- `spare-cli` (src/cli.rs) is the check on the command line, and `cli::output` the same for Patina's AI
  mode. It gathers through `scan::spawn` like the window and never calls `tm::start_backup`.
- Never run `tmutil startbackup`, `addexclusion`, `removeexclusion`, `delete` or anything else that
  changes Time Machine in a test or a check. No sudo, no password prompt.
- The window never waits on a subprocess or the disk: `tmutil`, `defaults`, `git`, finding the folders
  and measuring one run on worker threads (src/scan.rs) and answer over a channel.
- git is run with `-C`, read-only commands, a time limit, `GIT_OPTIONAL_LOCKS=0` and
  `core.fsmonitor=false`; never a fetch or anything else that uses the network or writes to a repository.
- Never overclaim. A cloud folder and a git remote are copies, not backups with a history: the words say
  "copy in", not "backed up". A detection that cannot be verified is not shown.
- A remote's URL is only shown through `strip_credentials`. Other backup tools are found by their app or
  binary being there; their data is never read.
- Spare is a library with a thin binary. `App::embedded`, `logic`, `ui`, `show_folder`, `show_search`,
  `take_links`, `menus` and `menu_action` are what the Patina suite builds against: change them together
  with [Patina](https://github.com/7ucardie/Patina). Embedded, a link goes to the host as a `Link`;
  standalone it launches the other app.
- src/module.rs is the Patina suite's module protocol, copied verbatim from Patina: never edit it here
  alone; change it in Patina and copy it into every module. `spare --patina-module` serves `App` through
  it (`serve_module` in src/gui.rs); served, Spare takes its look from Patina and never sets visuals.
  File panels go through `module::ask` and come back through `module::answer`: rfd in Spare's own
  window, Patina's panel as a module.
- The right-click menu of a row and the item menu in the menu bar (Folder) are built from the same
  list, `folder_items`, and act through `folder_action`; the inspector's buttons are items of that list
  too. A new action for a folder is a line there, never a button or menu entry of its own.
- src/suite.rs is the Patina suite as an app on its own shows it, the same file in every app: change
  it in all of them at once. Its window and entry are only in the standalone window, never embedded.
- Comment only the why. Update README.md when a column, filter, action or script changes.
