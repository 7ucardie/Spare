//! The window: the state of Time Machine on top, the table of folders with a verdict each,
//! and the inspector that gives the evidence for the selected folder.

use crate::folders::{self, Checked, Folder, Git, Level, Size, Verdict};
use crate::menu::{self, Menu, MenuItem};
use crate::module;
use crate::scan::{self, Msg};
use crate::tm::{self, Backups, TimeMachine};
use eframe::egui;
use egui_extras::{Column, TableBuilder};
use std::cmp::Ordering;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// ⌘F
const SEARCH_KEY: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::F);
/// ⌘R
const REFRESH_KEY: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::R);
const ROW_HEIGHT: f32 = 22.0;
const NOTICE_TIME: Duration = Duration::from_secs(8);
/// The id of the Add Folder panel, which its answer comes back with.
const ADD_FOLDER: &str = "file.add_folder";
/// Between two looks at a running backup.
const STATUS_EVERY: Duration = Duration::from_secs(3);
/// How long after Back Up Now the status is watched for the backup to begin.
const WATCH_AFTER_START: Duration = Duration::from_secs(90);
const FULL_DISK_ACCESS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
const TIME_MACHINE_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.Time-Machine-Settings.extension";

const GREEN: egui::Color32 = egui::Color32::from_rgb(0x3C, 0xB4, 0x6E);
const ORANGE: egui::Color32 = egui::Color32::from_rgb(0xE8, 0x9A, 0x3C);
const RED: egui::Color32 = egui::Color32::from_rgb(0xE0, 0x4E, 0x4E);
const BLUE: egui::Color32 = egui::Color32::from_rgb(0x4E, 0x9A, 0xE0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Col {
    Folder,
    Verdict,
    Why,
    TimeMachine,
    Cloud,
    Git,
    Size,
    Changed,
}

const COLS: [Col; 8] = [
    Col::Folder,
    Col::Verdict,
    Col::Why,
    Col::TimeMachine,
    Col::Cloud,
    Col::Git,
    Col::Size,
    Col::Changed,
];

impl Col {
    fn label(self) -> &'static str {
        match self {
            Col::Folder => "Folder",
            Col::Verdict => "Verdict",
            Col::Why => "Why",
            Col::TimeMachine => "Time Machine",
            Col::Cloud => "Cloud",
            Col::Git => "Git",
            Col::Size => "Size",
            Col::Changed => "Last change",
        }
    }

    fn tip(self) -> &'static str {
        match self {
            Col::Verdict => "Would the contents survive the loss of this disk?",
            Col::TimeMachine => "Whether Time Machine includes the folder or leaves it out",
            Col::Cloud => "The service that keeps a synced copy, judged by where the folder is",
            Col::Git => "Commits no remote has, files not committed, stashes",
            Col::Size => "Only known after Measure: Spare does not walk every folder by itself",
            Col::Changed => "The newest change to the folder or anything directly in it",
            _ => "",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Sort {
    col: Col,
    desc: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Filter {
    All,
    Only(Level),
}

const FILTERS: [(Filter, &str, &str); 4] = [
    (Filter::All, "view.filter.all", "All"),
    (
        Filter::Only(Level::AtRisk),
        "view.filter.at_risk",
        "At risk",
    ),
    (Filter::Only(Level::Partly), "view.filter.partly", "Partly"),
    (Filter::Only(Level::Safe), "view.filter.safe", "Safe"),
];

/// Something Spare asks a sibling app of the Patina suite to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// Disk usage of this folder (RustDU).
    DiskUsage(PathBuf),
    /// The project this folder belongs to (Hangar).
    Project(PathBuf),
}

/// What decides which rows are shown and in what order.
struct View<'a> {
    /// Lower-case search words; all must match.
    tokens: &'a [String],
    filter: Filter,
    repos_only: bool,
    sort: Sort,
}

enum Action {
    Select(PathBuf),
    Reveal(PathBuf),
    Copy(String),
    RustDu(PathBuf),
    Hangar(PathBuf),
    Terminal(PathBuf),
    Measure(PathBuf),
    AddFolder,
    Refresh,
    AskBackup,
    OpenSettings(&'static str),
}

/// Which sibling apps a folder can be handed to.
#[derive(Clone, Copy)]
struct Links {
    disk: bool,
    project: bool,
}

pub struct App {
    /// Inside the Patina window: links go to the host instead of launching another app.
    embedded: bool,
    links: Vec<Link>,
    /// The section is the one on screen; a running backup is only followed while it is.
    active: bool,
    home: PathBuf,
    /// Where the extra folders are remembered. None: nowhere.
    settings: Option<PathBuf>,
    /// The extra folders the user added.
    roots: Vec<PathBuf>,
    /// Folders another app asked about: listed until Spare quits.
    session: Vec<PathBuf>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The gathering under way.
    rx: Option<Receiver<Msg>>,
    started: Option<Instant>,
    size_tx: Sender<Msg>,
    size_rx: Receiver<Msg>,
    tm: Option<TimeMachine>,
    tools: Vec<&'static str>,
    folders: Vec<Folder>,
    /// One per folder; None while its facts are still coming in.
    verdicts: Vec<Option<Verdict>>,
    /// Indexes into `folders`, as shown.
    rows: Vec<usize>,
    rows_dirty: bool,
    query: String,
    focus_search: bool,
    filter: Filter,
    repos_only: bool,
    sort: Sort,
    selected: Option<PathBuf>,
    /// Bring the selected row into view once it is in the table.
    reveal: bool,
    scroll_to: Option<usize>,
    confirm_backup: bool,
    backup_rx: Option<Receiver<Result<(), String>>>,
    status_rx: Option<Receiver<Option<tm::Status>>>,
    status_at: Instant,
    watch_until: Option<Instant>,
    notice: Option<(String, Instant)>,
    rustdu: Option<PathBuf>,
    hangar: Option<PathBuf>,
}

/// The standalone window. `start` is what was typed after `spare`: a folder to open the
/// inspector on, or anything else to search for.
pub fn run(start: Option<String>) -> Result<(), Box<dyn std::error::Error>> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Spare")
            .with_inner_size([1500.0, 900.0])
            .with_min_inner_size([900.0, 500.0])
            .with_app_id("spare")
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/spare.png"))
                    .expect("bundled icon is a valid png"),
            ),
        ..Default::default()
    };
    eframe::run_native(
        "Spare",
        opts,
        Box::new(move |cc| {
            let mut app = App::start(&cc.egui_ctx, false);
            match start {
                Some(text) if Path::new(&text).is_dir() => app.show_folder(PathBuf::from(text)),
                Some(text) => app.show_search(&text),
                None => {}
            }
            let bar = menu::Native::new(&cc.egui_ctx);
            Ok(Box::new(Window(app, bar, Suite::default())))
        }),
    )?;
    Ok(())
}

/// The app as the only thing in its own window, with the way to the rest of the suite in the
/// application menu.
struct Window(App, menu::Native, Suite);

/// Whether the suite window is open, and the bundles found when it opened.
#[derive(Default)]
struct Suite {
    open: bool,
    found: Option<Vec<Option<std::path::PathBuf>>>,
}

impl eframe::App for Window {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        for id in self.1.clicked() {
            if id == crate::suite::MENU_ID {
                self.2.open = true;
            } else {
                self.0.menu_action(ctx, &id);
            }
        }
        self.0.logic(ctx, true);
        self.1
            .set("Spare", &crate::suite::with_menu("Spare", self.0.menus()));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.0.ui(ui);
        let ctx = ui.ctx().clone();
        crate::suite::window(&ctx, &mut self.2.open, "Spare", &mut self.2.found);
    }
}

impl App {
    /// For use inside another window (the Patina suite): links to sibling apps are handed to
    /// the host through `take_links` instead of launching them, and a running backup is only
    /// followed while the section is on screen.
    pub fn embedded(ctx: &egui::Context) -> Self {
        Self::start(ctx, true)
    }

    fn start(ctx: &egui::Context, embedded: bool) -> Self {
        let ctx = ctx.clone();
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let settings = folders::settings_file(&home);
        let mut app = App::new(
            home,
            Some(settings),
            Arc::new(move || ctx.request_repaint()),
        );
        app.embedded = embedded;
        app.refresh();
        app
    }

    /// Select this folder, adding it to the list for this session if it is not in it:
    /// "is this backed up?" asked from another app.
    pub fn show_folder(&mut self, folder: PathBuf) {
        // Resolved, because the list holds resolved paths.
        let folder = std::fs::canonicalize(&folder).unwrap_or(folder);
        let listed = self.folders.iter().any(|f| f.path == folder);
        if !listed && !self.session.contains(&folder) && !self.roots.contains(&folder) {
            if !on_volume_of(&folder, &self.home) {
                self.note(format!(
                    "{} is on another disk: Spare judges what is on the disk of the home folder",
                    folder.display()
                ));
                return;
            }
            self.session.push(folder.clone());
            self.refresh();
        }
        // Nothing may hide the row that was asked for.
        self.query.clear();
        self.filter = Filter::All;
        self.repos_only = false;
        self.selected = Some(folder);
        self.reveal = true;
        self.rows_dirty = true;
    }

    /// Search for this text.
    pub fn show_search(&mut self, text: &str) {
        self.query = text.to_string();
        self.rows_dirty = true;
    }

    /// The menus for the state the app is in now: Spare shows them in the macOS menu bar,
    /// and so does Patina while this section is on screen.
    pub fn menus(&self) -> Vec<Menu> {
        let item = MenuItem::action;
        let file = vec![
            item("file.add_folder", "Add Folder…"),
            item("file.refresh", "Refresh").shortcut(REFRESH_KEY),
        ];
        let mut view: Vec<MenuItem> = FILTERS
            .iter()
            .map(|(filter, id, label)| item(id, label).checked(self.filter == *filter))
            .collect();
        view.extend([
            MenuItem::Separator,
            item("view.repos_only", "Repositories Only").checked(self.repos_only),
            MenuItem::Separator,
            item("view.find", "Find…").shortcut(SEARCH_KEY),
        ]);
        let backup = vec![
            item("backup.now", "Back Up Now…")
                .enabled(self.tm.as_ref().is_some_and(TimeMachine::configured)),
            MenuItem::Separator,
            item("backup.settings", "Open Time Machine Settings"),
            item("backup.access", "Open Full Disk Access Settings"),
        ];
        let chosen = self.chosen();
        let folder = folder_items(chosen, self.links_for(chosen));
        let menu = |title: &str, items| Menu {
            title: title.to_string(),
            items,
        };
        vec![
            menu("File", file),
            menu("View", view),
            menu("Backup", backup),
            menu("Folder", folder),
        ]
    }

    /// Does what the menu item with this id does. Unknown ids are ignored.
    pub fn menu_action(&mut self, ctx: &egui::Context, id: &str) {
        let chosen = self.chosen();
        let folder = chosen.and_then(|f| folder_action(id, f, self.links_for(Some(f))));
        let action = match (id, folder) {
            ("file.add_folder", _) => Some(Action::AddFolder),
            ("file.refresh", _) => Some(Action::Refresh),
            ("view.repos_only", _) => {
                self.repos_only = !self.repos_only;
                self.rows_dirty = true;
                None
            }
            ("view.find", _) => {
                self.focus_search = true;
                None
            }
            ("backup.now", _) => Some(Action::AskBackup),
            ("backup.settings", _) => Some(Action::OpenSettings(TIME_MACHINE_SETTINGS)),
            ("backup.access", _) => Some(Action::OpenSettings(FULL_DISK_ACCESS)),
            (_, Some(action)) => Some(action),
            (other, _) => {
                if let Some((filter, ..)) = FILTERS.iter().find(|(_, id, _)| *id == other) {
                    self.filter = *filter;
                    self.rows_dirty = true;
                }
                None
            }
        };
        if let Some(action) = action {
            self.apply(action, ctx);
        }
    }

    fn chosen(&self) -> Option<&Folder> {
        let path = self.selected.as_ref()?;
        self.folders.iter().find(|f| &f.path == path)
    }

    fn links_for(&self, folder: Option<&Folder>) -> Links {
        Links {
            disk: folder.is_some() && (self.embedded || self.rustdu.is_some()),
            // Hangar is about projects, and here a project is a repository.
            project: folder.is_some_and(|f| f.repo) && (self.embedded || self.hangar.is_some()),
        }
    }

    /// The requests for sibling apps raised since the last call.
    pub fn take_links(&mut self) -> Vec<Link> {
        std::mem::take(&mut self.links)
    }

    /// Background work for every frame. Keyboard shortcuts are only handled when `active`:
    /// the section is the one on screen.
    pub fn logic(&mut self, ctx: &egui::Context, active: bool) {
        self.active = active;
        self.poll();
        if let Some(Some(folder)) = module::answer(ctx, ADD_FOLDER) {
            self.add_root(folder);
        }
        if active {
            self.keys(ctx);
            self.follow_backup(ctx);
        }
        if self.rows_dirty {
            self.rebuild_rows();
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > NOTICE_TIME)
        {
            self.notice = None;
        }
        if self.notice.is_some() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    /// Draws the whole app into `ui`.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut actions: Vec<Action> = Vec::new();
        self.top_bar(ui, &mut actions);
        self.backups_panel(ui, &mut actions);
        self.status_bar(ui);
        self.inspector(ui, &mut actions);
        egui::CentralPanel::default().show(ui, |ui| self.table(ui, &mut actions));
        for a in actions {
            self.apply(a, &ctx);
        }
        self.backup_dialog(&ctx);
    }

    fn new(home: PathBuf, settings: Option<PathBuf>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (size_tx, size_rx) = mpsc::channel();
        App {
            embedded: false,
            links: Vec::new(),
            active: true,
            roots: settings
                .as_deref()
                .map(folders::load_roots)
                .unwrap_or_default(),
            settings,
            session: Vec::new(),
            wake,
            rx: None,
            started: None,
            size_tx,
            size_rx,
            tm: None,
            tools: Vec::new(),
            folders: Vec::new(),
            verdicts: Vec::new(),
            rows: Vec::new(),
            rows_dirty: false,
            query: String::new(),
            focus_search: false,
            filter: Filter::All,
            repos_only: false,
            sort: Sort {
                col: Col::Verdict,
                desc: false,
            },
            selected: None,
            reveal: false,
            scroll_to: None,
            confirm_backup: false,
            backup_rx: None,
            status_rx: None,
            status_at: Instant::now(),
            watch_until: None,
            notice: None,
            rustdu: find_app("RustDU", &home),
            hangar: find_app("Hangar", &home),
            home,
        }
    }

    /// Gathers everything again. What is on screen stays until the new answers arrive.
    fn refresh(&mut self) {
        // ⌘R reaches the app through the menu bar and through the window: once is enough.
        if self
            .started
            .is_some_and(|at| self.rx.is_some() && at.elapsed() < Duration::from_millis(500))
        {
            return;
        }
        let roots: Vec<PathBuf> = self.roots.iter().chain(&self.session).cloned().collect();
        let wake = self.wake.clone();
        // Replacing the receiver ends a gathering that was still under way.
        self.rx = Some(scan::spawn(self.home.clone(), roots, move || wake()));
        self.started = Some(Instant::now());
    }

    fn loading(&self) -> bool {
        self.rx.is_some()
    }

    fn poll(&mut self) {
        let mut done = false;
        let mut msgs: Vec<Msg> = self.size_rx.try_iter().collect();
        if let Some(rx) = &self.rx {
            msgs.extend(rx.try_iter());
        }
        for msg in msgs {
            self.rows_dirty = true;
            match msg {
                Msg::TimeMachine(tm) => self.tm = Some(*tm),
                Msg::Tools(tools) => self.tools = tools,
                Msg::Folders(mut found) => {
                    // A size that was measured is still true enough after a refresh.
                    for f in &mut found {
                        if let Some(old) = self.folders.iter().find(|o| o.path == f.path) {
                            f.size = old.size;
                        }
                    }
                    self.folders = found;
                }
                Msg::Excluded(answers) => {
                    for (path, excluded, rule) in answers {
                        if let Some(f) = self.folders.iter_mut().find(|f| f.path == path) {
                            f.excluded = excluded.map_or(Checked::Unknown, Checked::Known);
                            f.exclusion = rule;
                        }
                    }
                }
                Msg::Git(path, facts) => {
                    if let Some(f) = self.folders.iter_mut().find(|f| f.path == path) {
                        f.git = facts.map_or(Git::Missing, Git::Facts);
                    }
                }
                Msg::Size(path, bytes, capped) => {
                    if let Some(f) = self.folders.iter_mut().find(|f| f.path == path) {
                        f.size = Size::Known { bytes, capped };
                    }
                }
                Msg::Done => done = true,
            }
        }
        if done {
            self.rx = None;
        }
        if let Some(Ok(result)) = self.backup_rx.as_ref().map(Receiver::try_recv) {
            self.backup_rx = None;
            match result {
                Ok(()) => {
                    self.note("Time Machine was asked to back up".to_string());
                    self.watch_until = Some(Instant::now() + WATCH_AFTER_START);
                }
                Err(e) => self.note(format!("The backup did not start: {e}")),
            }
        }
        if let Some(Ok(status)) = self.status_rx.as_ref().map(Receiver::try_recv) {
            self.status_rx = None;
            let was_running = self.tm.as_ref().is_some_and(TimeMachine::running);
            let runs = status.as_ref().is_some_and(|s| s.running);
            if let Some(tm) = &mut self.tm {
                tm.status = status;
            }
            if runs {
                self.watch_until = None;
            } else if was_running {
                // It finished: there is a new backup to date the verdicts by.
                self.refresh();
            }
        }
    }

    /// While a backup runs, or one was just asked for, look at its status now and then.
    fn follow_backup(&mut self, ctx: &egui::Context) {
        if self.watch_until.is_some_and(|until| Instant::now() > until) {
            self.watch_until = None;
        }
        let running = self.tm.as_ref().is_some_and(TimeMachine::running);
        if !running && self.watch_until.is_none() {
            return;
        }
        ctx.request_repaint_after(STATUS_EVERY);
        if self.status_rx.is_none() && self.status_at.elapsed() >= STATUS_EVERY {
            let (tx, rx) = mpsc::channel();
            let wake = self.wake.clone();
            std::thread::spawn(move || {
                let _ = tx.send(tm::status());
                wake();
            });
            self.status_rx = Some(rx);
            self.status_at = Instant::now();
        }
    }

    fn note(&mut self, text: String) {
        self.notice = Some((text, Instant::now()));
    }

    fn rebuild_rows(&mut self) {
        self.rows_dirty = false;
        let now = now();
        self.verdicts = self
            .folders
            .iter()
            .map(|f| folders::judge(f, self.tm.as_ref(), now))
            .collect();
        let tokens = tokens(&self.query);
        self.rows = build_rows(
            &self.folders,
            &self.verdicts,
            &View {
                tokens: &tokens,
                filter: self.filter,
                repos_only: self.repos_only,
                sort: self.sort,
            },
        );
        if self.reveal
            && let Some(at) = self.selected_row()
        {
            self.scroll_to = Some(at);
            self.reveal = false;
        }
    }

    fn selected_row(&self) -> Option<usize> {
        let path = self.selected.as_ref()?;
        self.rows
            .iter()
            .position(|&i| &self.folders[i].path == path)
    }

    fn click_sort(&mut self, col: Col) {
        self.sort = if self.sort.col == col {
            Sort {
                col,
                desc: !self.sort.desc,
            }
        } else {
            // Sizes and dates start with the biggest and the newest, the rest with A.
            Sort {
                col,
                desc: matches!(col, Col::Size | Col::Changed),
            }
        };
        self.rows_dirty = true;
    }

    fn move_selection(&mut self, down: bool) {
        if self.rows.is_empty() {
            return;
        }
        let next = match (self.selected_row(), down) {
            (None, _) => 0,
            (Some(i), true) => (i + 1).min(self.rows.len() - 1),
            (Some(i), false) => i.saturating_sub(1),
        };
        self.scroll_to = Some(next);
        self.selected = Some(self.folders[self.rows[next]].path.clone());
    }

    fn apply(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::Select(path) => self.selected = Some(path),
            Action::Reveal(path) => {
                spawn_quiet(Command::new("/usr/bin/open").arg("-R").arg(path));
            }
            Action::Copy(text) => ctx.copy_text(text),
            Action::Terminal(path) => {
                spawn_quiet(
                    Command::new("/usr/bin/open")
                        .args(["-a", "Terminal"])
                        .arg(path),
                );
            }
            Action::RustDu(folder) if self.embedded => self.links.push(Link::DiskUsage(folder)),
            Action::Hangar(folder) if self.embedded => self.links.push(Link::Project(folder)),
            Action::RustDu(folder) => open_in(self.rustdu.as_deref(), &folder),
            Action::Hangar(folder) => open_in(self.hangar.as_deref(), &folder),
            Action::Measure(path) => {
                if let Some(f) = self.folders.iter_mut().find(|f| f.path == path)
                    && f.size != Size::Measuring
                {
                    f.size = Size::Measuring;
                    let wake = self.wake.clone();
                    scan::measure(path, self.size_tx.clone(), move || wake());
                }
            }
            Action::AddFolder => {
                // The system's own panel: on its own Spare's window waits for it, as a module
                // Patina shows it and the folder comes in `logic`.
                module::ask(
                    ctx,
                    module::Dialog::folder(ADD_FOLDER, "Add a folder to judge"),
                );
            }
            Action::Refresh => self.refresh(),
            Action::AskBackup => {
                // Without a destination there is nothing to back up to.
                if self.tm.as_ref().is_some_and(TimeMachine::configured) {
                    self.confirm_backup = true;
                }
            }
            Action::OpenSettings(url) => spawn_quiet(Command::new("/usr/bin/open").arg(url)),
        }
    }

    /// Remembers the folder as one to list, with the repositories below it.
    fn add_root(&mut self, folder: PathBuf) {
        let folder = std::fs::canonicalize(&folder).unwrap_or(folder);
        if !on_volume_of(&folder, &self.home) {
            self.note(format!(
                "{} is on another disk: Spare judges what is on the disk of the home folder",
                folder.display()
            ));
            return;
        }
        if !self.roots.contains(&folder) {
            self.roots.push(folder.clone());
            if let Some(file) = &self.settings
                && let Err(e) = folders::save_roots(file, &self.roots)
            {
                self.note(format!(
                    "The folder is listed, but could not be remembered: {e}"
                ));
            }
            self.started = None;
            self.refresh();
        }
        self.show_folder(folder);
    }
}

impl App {
    fn keys(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|i| i.consume_shortcut(&SEARCH_KEY)) {
            self.focus_search = true;
        }
        if ctx.input_mut(|i| i.consume_shortcut(&REFRESH_KEY)) {
            self.refresh();
        }
        if self.confirm_backup {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.query.is_empty() {
                self.selected = None;
            } else {
                self.show_search("");
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
            self.move_selection(true);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
            self.move_selection(false);
        }
    }
}

// MARK: panels

impl App {
    fn top_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let hint = format!("Search folders  {}", ui.ctx().format_shortcut(&SEARCH_KEY));
        let counts = counts(
            &self.folders,
            &self.verdicts,
            &tokens(&self.query),
            self.repos_only,
        );
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                let search = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.query)
                            .hint_text(hint)
                            .desired_width(220.0),
                    )
                    .on_hover_text("Name or path; every word must match");
                if std::mem::take(&mut self.focus_search) {
                    search.request_focus();
                }
                if search.changed() {
                    self.rows_dirty = true;
                }
                ui.separator();
                let (filter, repos_only) = (self.filter, self.repos_only);
                for ((value, _, label), n) in FILTERS.iter().zip(counts) {
                    ui.selectable_value(&mut self.filter, *value, format!("{label} {n}"));
                }
                ui.separator();
                ui.toggle_value(&mut self.repos_only, "Repositories only")
                    .on_hover_text("Only folders that are git repositories");
                if filter != self.filter || repos_only != self.repos_only {
                    self.rows_dirty = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("Refresh")
                        .on_hover_text(format!(
                            "Ask everything again  {}",
                            ui.ctx().format_shortcut(&REFRESH_KEY)
                        ))
                        .clicked()
                    {
                        actions.push(Action::Refresh);
                    }
                    if ui
                        .button("Add Folder…")
                        .on_hover_text(
                            "List another folder, and the git repositories up to three levels below it",
                        )
                        .clicked()
                    {
                        actions.push(Action::AddFolder);
                    }
                    if self.loading() {
                        ui.spinner();
                    }
                });
            });
            ui.add_space(5.0);
        });
    }

    fn backups_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let now = now();
        egui::Panel::top("backups").show(ui, |ui| {
            ui.add_space(4.0);
            let Some(tm) = &self.tm else {
                ui.weak("Asking Time Machine…");
                ui.add_space(4.0);
                return;
            };
            let (level, line) = tm::headline(tm, now);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Time Machine Settings").clicked() {
                        actions.push(Action::OpenSettings(TIME_MACHINE_SETTINGS));
                    }
                    if tm.configured()
                        && ui
                            .add_enabled(!tm.running(), egui::Button::new("Back Up Now…"))
                            .clicked()
                    {
                        actions.push(Action::AskBackup);
                    }
                    // What is left of the row, so that a long line is cut and not the buttons.
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(line)
                                    .heading()
                                    .color(headline_color(level)),
                            )
                            .truncate(),
                        );
                    });
                });
            });
            ui.horizontal_wrapped(|ui| {
                for d in tm.destinations.iter().flatten() {
                    let place = d.mount.as_deref().or(d.url.as_deref()).unwrap_or("not connected");
                    badge(ui, &format!("{} · {} · {place}", d.name, d.kind), BLUE);
                }
                ui.weak(match tm.prefs.as_ref().map(|p| p.auto) {
                    Some(Some(true)) => "Automatic backups on",
                    Some(Some(false)) => "Automatic backups off",
                    _ => "Automatic backups: not stated in the preferences",
                });
                ui.weak("·");
                ui.weak(snapshots_line(tm.snapshots.as_deref(), now))
                    .on_hover_text(
                        "Local snapshots are on this same disk: they bring back a deleted file, but are lost with the disk",
                    );
                ui.weak("·");
                match &tm.prefs {
                    Some(prefs) if prefs.skip.is_empty() => {
                        ui.weak("No exclusions listed");
                    }
                    Some(prefs) => {
                        ui.weak(format!("{} exclusions listed", prefs.skip.len()))
                            .on_hover_text(prefs.skip.join("\n"));
                    }
                    None => {
                        ui.weak("Exclusion list not readable");
                    }
                }
            });
            if tm.configured() && tm.backups == Backups::NeedsAccess {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(ORANGE, "Grant Full Disk Access to see backup dates");
                    if ui.button("Open Full Disk Access Settings").clicked() {
                        actions.push(Action::OpenSettings(FULL_DISK_ACCESS));
                    }
                });
            }
            if !self.tools.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.weak(format!(
                        "Other backup tools: {} installed — Spare cannot see what they cover",
                        self.tools.join(", ")
                    ));
                });
            }
            ui.add_space(4.0);
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let all = counts(&self.folders, &self.verdicts, &[], false);
        let repos = self.folders.iter().filter(|f| f.repo).count();
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(format!("Spare {VERSION}"));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.label(format!(
                            "{} folders · {} repositories · {} at risk · {} partly · {} safe",
                            count(all[0] as u64),
                            count(repos as u64),
                            count(all[1] as u64),
                            count(all[2] as u64),
                            count(all[3] as u64),
                        ));
                        if self.loading() {
                            ui.weak("· checking…");
                        }
                        if let Some((text, _)) = &self.notice {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("· {text}")).color(ORANGE),
                                )
                                .truncate(),
                            );
                        } else if let Some(tm) = &self.tm {
                            let (level, line) = tm::headline(tm, now());
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("· {line}"))
                                        .color(headline_color(level)),
                                )
                                .truncate(),
                            );
                        }
                    });
                });
            });
        });
    }

    fn table(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        if self.folders.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.weak(if self.loading() {
                    "Looking for folders…"
                } else {
                    "No folders found in the home folder"
                });
            });
            return;
        }
        if self.rows.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.weak("No folder matches");
            });
            return;
        }
        let (folders, verdicts, rows, sort) =
            (&self.folders, &self.verdicts, &self.rows, self.sort);
        let (tm, selected) = (self.tm.as_ref(), self.selected.as_ref());
        let (embedded, rustdu, hangar) =
            (self.embedded, self.rustdu.is_some(), self.hangar.is_some());
        let now = now();
        let mut header_clicks: Vec<Col> = Vec::new();
        // A selectable label takes a click as the start of a text selection, so a click or
        // right-click on a name would not reach its row.
        ui.style_mut().interaction.selectable_labels = false;
        let mut table = TableBuilder::new(ui)
            .id_salt("folders")
            .striped(true)
            .resizable(true)
            .sense(egui::Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(230.0).at_least(120.0).clip(true))
            .column(Column::initial(76.0).at_least(64.0))
            .column(Column::initial(380.0).at_least(140.0).clip(true))
            .column(Column::initial(104.0).at_least(84.0).clip(true))
            .column(Column::initial(100.0).at_least(60.0).clip(true))
            .column(Column::initial(190.0).at_least(80.0).clip(true))
            .column(Column::initial(88.0).at_least(70.0))
            .column(Column::remainder().at_least(84.0).clip(true))
            .min_scrolled_height(0.0);
        if let Some(row) = self.scroll_to.take() {
            table = table.scroll_to_row(row, None);
        }
        table
            .header(24.0, |mut h| {
                for col in COLS {
                    h.col(|ui| {
                        if header_button(ui, col, sort).clicked() {
                            header_clicks.push(col);
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, rows.len(), |mut row| {
                    let f = &folders[rows[row.index()]];
                    let v = verdicts[rows[row.index()]].as_ref();
                    row.set_selected(selected == Some(&f.path));
                    row.col(|ui| {
                        ui.add(egui::Label::new(&f.name).truncate())
                            .on_hover_text(f.path.display().to_string());
                    });
                    row.col(|ui| match v {
                        Some(v) => badge(ui, v.level.label(), level_color(v.level)),
                        None => {
                            ui.weak("…");
                        }
                    });
                    row.col(|ui| {
                        if let Some(v) = v {
                            ui.add(egui::Label::new(&v.why).truncate());
                        }
                    });
                    row.col(|ui| cell(ui, tm_cell(f, tm), f.excluded != Checked::Known(false)));
                    row.col(|ui| cell(ui, f.cloud.unwrap_or("—"), f.cloud.is_none()));
                    row.col(|ui| cell(ui, &git_cell(&f.git), !f.repo));
                    row.col(|ui| number(ui, size_cell(f.size), true));
                    row.col(|ui| {
                        cell(
                            ui,
                            &f.changed.map_or(String::new(), |at| ago(at, now)),
                            true,
                        )
                    });
                    let resp = row.response();
                    if resp.clicked() || resp.secondary_clicked() {
                        actions.push(Action::Select(f.path.clone()));
                    }
                    let links = Links {
                        disk: embedded || rustdu,
                        project: f.repo && (embedded || hangar),
                    };
                    resp.context_menu(|ui| {
                        if let Some(id) = show_items(ui, &folder_items(Some(f), links))
                            && let Some(action) = folder_action(&id, f, links)
                        {
                            actions.push(action);
                        }
                    });
                });
            });
        for col in header_clicks {
            self.click_sort(col);
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let Some(at) = self
            .selected
            .as_ref()
            .and_then(|path| self.folders.iter().position(|f| &f.path == path))
        else {
            return;
        };
        let (f, v) = (
            &self.folders[at],
            self.verdicts.get(at).and_then(Option::as_ref),
        );
        let links = self.links_for(Some(f));
        let tm = self.tm.as_ref();
        let now = now();
        egui::Panel::right("inspector")
            .resizable(true)
            .default_size(430.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.add(egui::Label::new(egui::RichText::new(&f.name).heading()).truncate());
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        inspector_body(ui, f, v, tm, links, now, actions);
                    });
            });
    }

    fn backup_dialog(&mut self, ctx: &egui::Context) {
        if !self.confirm_backup {
            return;
        }
        let to = self
            .tm
            .iter()
            .flat_map(|tm| tm.destinations.iter().flatten())
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let (mut go, mut cancel) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique("backup")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading("Back up now?");
            ui.label(
                "Time Machine is asked to start a backup, as its menu bar item does. Spare changes no setting and no exclusion, and removes nothing.",
            );
            if !to.is_empty() {
                ui.weak(format!("Destination: {to}"));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
                let button =
                    egui::Button::new(egui::RichText::new("Back Up Now").color(egui::Color32::WHITE))
                        .fill(egui::Color32::from_rgb(0x2E, 0x8B, 0x57));
                if ui.add(button).clicked() {
                    go = true;
                }
            });
        });
        if modal.should_close() {
            cancel = true;
        }
        if go {
            self.confirm_backup = false;
            let (tx, rx) = mpsc::channel();
            let wake = self.wake.clone();
            std::thread::spawn(move || {
                let _ = tx.send(tm::start_backup());
                wake();
            });
            self.backup_rx = Some(rx);
        } else if cancel {
            self.confirm_backup = false;
        }
    }
}

// MARK: rows

fn tokens(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

fn matches(f: &Folder, tokens: &[String], repos_only: bool) -> bool {
    if repos_only && !f.repo {
        return false;
    }
    let hay = format!("{}\n{}", f.name, f.path.display()).to_lowercase();
    tokens.iter().all(|t| hay.contains(t.as_str()))
}

/// How many folders the search and the repositories toggle leave: all, at risk, partly, safe.
fn counts(
    folders: &[Folder],
    verdicts: &[Option<Verdict>],
    tokens: &[String],
    repos_only: bool,
) -> [usize; 4] {
    let mut out = [0; 4];
    for (i, f) in folders.iter().enumerate() {
        if !matches(f, tokens, repos_only) {
            continue;
        }
        out[0] += 1;
        match verdicts.get(i).and_then(Option::as_ref).map(|v| v.level) {
            Some(Level::AtRisk) => out[1] += 1,
            Some(Level::Partly) => out[2] += 1,
            Some(Level::Safe) => out[3] += 1,
            None => {}
        }
    }
    out
}

/// The rows of the table, as indexes into `folders`: filtered, then sorted by the chosen
/// column and within equal values by name. A folder without a verdict yet comes last.
fn build_rows(folders: &[Folder], verdicts: &[Option<Verdict>], view: &View) -> Vec<usize> {
    let verdict = |i: usize| verdicts.get(i).and_then(Option::as_ref);
    let mut rows: Vec<usize> = (0..folders.len())
        .filter(|&i| matches(&folders[i], view.tokens, view.repos_only))
        .filter(|&i| match view.filter {
            Filter::All => true,
            Filter::Only(level) => verdict(i).is_some_and(|v| v.level == level),
        })
        .collect();
    let name = |i: usize| (folders[i].name.to_lowercase(), &folders[i].path);
    rows.sort_by(|&a, &b| {
        let (fa, fb) = (&folders[a], &folders[b]);
        let by = match view.sort.col {
            Col::Folder => Some(Ordering::Equal),
            Col::Verdict => opt_cmp(verdict(a).map(|v| v.level), verdict(b).map(|v| v.level)),
            Col::Why => opt_cmp(verdict(a).map(|v| &v.why), verdict(b).map(|v| &v.why)),
            Col::TimeMachine => Some(tm_rank(fa).cmp(&tm_rank(fb))),
            Col::Cloud => opt_cmp(fa.cloud, fb.cloud),
            Col::Git => opt_cmp(git_rank(&fa.git), git_rank(&fb.git)),
            Col::Size => opt_cmp(size_bytes(fa.size), size_bytes(fb.size)),
            Col::Changed => opt_cmp(fa.changed, fb.changed),
        };
        let by = match by {
            Some(order) if view.sort.desc => order.reverse(),
            Some(order) => order,
            // One of the two has no value: it goes below, whichever way the column is sorted.
            None => {
                return missing_last(view.sort.col, folders, verdicts, a, b)
                    .then_with(|| name(a).cmp(&name(b)));
            }
        };
        let names = name(a).cmp(&name(b));
        by.then(if view.sort.col == Col::Folder && view.sort.desc {
            names.reverse()
        } else {
            names
        })
    });
    rows
}

/// Compares two values that may be missing. None: at least one is, and they differ in that.
fn opt_cmp<T: Ord>(a: Option<T>, b: Option<T>) -> Option<Ordering> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.cmp(&b)),
        (None, None) => Some(Ordering::Equal),
        _ => None,
    }
}

fn missing_last(
    col: Col,
    folders: &[Folder],
    verdicts: &[Option<Verdict>],
    a: usize,
    b: usize,
) -> Ordering {
    let has = |i: usize| match col {
        Col::Verdict | Col::Why => verdicts.get(i).is_some_and(Option::is_some),
        Col::Cloud => folders[i].cloud.is_some(),
        Col::Git => git_rank(&folders[i].git).is_some(),
        Col::Size => size_bytes(folders[i].size).is_some(),
        Col::Changed => folders[i].changed.is_some(),
        Col::Folder | Col::TimeMachine => true,
    };
    has(b).cmp(&has(a))
}

fn tm_rank(f: &Folder) -> u8 {
    match f.excluded {
        Checked::Known(true) => 0,
        Checked::Unknown => 1,
        Checked::Known(false) => 2,
        Checked::Pending => 3,
    }
}

/// The repositories with the most to lose first. None: not a repository.
fn git_rank(git: &Git) -> Option<u8> {
    match git {
        Git::NotARepo => None,
        Git::Facts(g) if g.remotes.is_empty() => Some(0),
        Git::Facts(g) if !g.all_on_remote() => Some(1),
        Git::Missing | Git::Pending => Some(2),
        Git::Facts(_) => Some(3),
    }
}

fn size_bytes(size: Size) -> Option<u64> {
    match size {
        Size::Known { bytes, .. } => Some(bytes),
        _ => None,
    }
}

// MARK: cells and texts

fn tm_cell(f: &Folder, tm: Option<&TimeMachine>) -> &'static str {
    match (tm.map(|tm| &tm.destinations), &f.excluded) {
        (None, _) | (_, Checked::Pending) => "…",
        (Some(Some(d)), _) if d.is_empty() => "Not set up",
        (_, Checked::Unknown) => "Unknown",
        (_, Checked::Known(true)) => "Excluded",
        (_, Checked::Known(false)) => "Included",
    }
}

fn git_cell(git: &Git) -> String {
    match git {
        Git::NotARepo => "—".to_string(),
        Git::Pending => "…".to_string(),
        Git::Missing => "git not installed".to_string(),
        Git::Facts(g) if g.unpushed.is_none() || g.changed.is_none() => "Not readable".to_string(),
        Git::Facts(g) => {
            let mut parts = Vec::new();
            if g.remotes.is_empty() {
                parts.push("No remote".to_string());
            } else if let Some(n) = g.unpushed.filter(|n| *n > 0) {
                parts.push(format!("{n} unpushed"));
            }
            if let Some(n) = g.changed.filter(|n| *n > 0) {
                parts.push(format!("{n} changed"));
            }
            if g.stashes > 0 {
                parts.push(format!("{} stashed", g.stashes));
            }
            if parts.is_empty() {
                "Pushed".to_string()
            } else {
                parts.join(" · ")
            }
        }
    }
}

fn size_cell(size: Size) -> String {
    match size {
        Size::Unmeasured => "—".to_string(),
        Size::Measuring => "…".to_string(),
        Size::Known {
            bytes,
            capped: false,
        } => self::size(bytes),
        Size::Known {
            bytes,
            capped: true,
        } => format!("> {}", self::size(bytes)),
    }
}

fn snapshots_line(snapshots: Option<&[i64]>, now: i64) -> String {
    match snapshots {
        None => "Local snapshots: not readable".to_string(),
        Some([]) => "No local snapshots".to_string(),
        Some([one]) => format!("1 local snapshot, {}", ago(*one, now)),
        Some(all) => format!(
            "{} local snapshots, oldest {}, newest {}",
            all.len(),
            ago(all[0], now),
            ago(all[all.len() - 1], now)
        ),
    }
}

/// The verdict as a sentence, with what the word leaves unsaid.
fn sentence(v: &Verdict) -> String {
    let lead = match v.level {
        Level::Safe => "This folder would survive the loss of this disk.",
        Level::Partly => "Some of this folder would be lost with this disk.",
        Level::AtRisk => "This folder would be lost with this disk.",
    };
    let caveat = if v.level != Level::Safe {
        ""
    } else if v.why.starts_with("Copy in ") {
        " A synced folder is a copy, not a backup with a history: what is deleted or damaged here is soon deleted or damaged there, and Spare cannot see whether everything has been uploaded."
    } else if v.why.starts_with("Copy on its git remote") {
        " That goes for what git tracks, as of the last push or fetch: files git ignores are only here."
    } else {
        " Changes made since that backup are not in it."
    };
    format!("{lead} {}.{caveat}", v.why)
}

fn inspector_body(
    ui: &mut egui::Ui,
    f: &Folder,
    v: Option<&Verdict>,
    tm: Option<&TimeMachine>,
    links: Links,
    now: i64,
    actions: &mut Vec<Action>,
) {
    match v {
        Some(v) => {
            ui.horizontal_wrapped(|ui| {
                badge(ui, v.level.label(), level_color(v.level));
                if f.repo {
                    badge(ui, "git repository", BLUE);
                }
            });
            ui.add_space(2.0);
            ui.label(sentence(v));
        }
        None => {
            ui.weak("Checking…");
        }
    }
    ui.add_space(6.0);
    // The buttons are the Folder menu's items, but Measure Size: that one is next to the size.
    ui.horizontal_wrapped(|ui| {
        for item in folder_items(Some(f), links) {
            let MenuItem::Action {
                id, label, enabled, ..
            } = item
            else {
                continue;
            };
            if !INSPECTOR_ITEMS.contains(&id.as_str()) {
                continue;
            }
            if ui.add_enabled(enabled, egui::Button::new(label)).clicked()
                && let Some(action) = folder_action(&id, f, links)
            {
                actions.push(action);
            }
        }
    });
    ui.separator();
    field(ui, "Path", &f.path.display().to_string());

    ui.strong("Time Machine");
    let state = match (tm, &f.excluded) {
        (None, _) | (_, Checked::Pending) => "Asking…".to_string(),
        (Some(tm), excluded) => {
            let folder = match excluded {
                Checked::Known(true) => "Excluded: no backup holds this folder.",
                Checked::Known(false) => "Included (tmutil isexcluded).",
                _ => "tmutil did not say whether it is included.",
            };
            format!("{folder} {}.", tm::headline(tm, now).1)
        }
    };
    ui.label(state);
    if let Some(rule) = &f.exclusion {
        ui.weak(rule);
    }
    ui.add_space(6.0);

    ui.strong("Cloud");
    ui.label(match f.cloud {
        Some(provider) => format!(
            "Inside a folder that {provider} syncs, judged by where it is. Whether the upload is complete is not visible to Spare."
        ),
        None => "Not inside a cloud-synced folder that Spare recognises.".to_string(),
    });
    ui.add_space(6.0);

    if f.repo {
        ui.strong("Git");
        match &f.git {
            Git::Facts(g) => git_facts(ui, g),
            Git::Pending => {
                ui.weak("Asking git…");
            }
            _ => {
                ui.label("git is not installed, so nothing is known of this repository.");
            }
        }
        ui.add_space(6.0);
    }

    ui.strong("Size");
    ui.horizontal_wrapped(|ui| match f.size {
        Size::Unmeasured => {
            ui.weak("Not measured");
            if ui
                .button("Measure")
                .on_hover_text("Adds up every file in the folder; takes a while for a big one")
                .clicked()
            {
                actions.push(Action::Measure(f.path.clone()));
            }
        }
        Size::Measuring => {
            ui.spinner();
            ui.weak("Measuring…");
        }
        Size::Known { capped, .. } => {
            ui.label(size_cell(f.size));
            if capped {
                ui.weak(format!(
                    "counting stopped at {} files",
                    count(folders::MEASURE_CAP)
                ));
            }
            if ui.small_button("Measure again").clicked() {
                actions.push(Action::Measure(f.path.clone()));
            }
        }
    });
    ui.add_space(6.0);
    if let Some(at) = f.changed {
        ui.strong("Last change");
        ui.label(format!(
            "{}, among the folder and what is directly in it",
            ago(at, now)
        ));
    }
}

fn git_facts(ui: &mut egui::Ui, g: &crate::git::Facts) {
    if g.remotes.is_empty() {
        ui.label("No remote: the history exists only in this folder.");
    }
    for remote in &g.remotes {
        field(ui, &format!("Remote {}", remote.name), &remote.url);
    }
    match g.unpushed {
        None => {
            ui.label("git did not say which commits are pushed.");
        }
        Some(0) if g.remotes.is_empty() => {}
        Some(0) => {
            ui.label(
                "Every commit on a local branch is on a remote, as of the last push or fetch.",
            );
        }
        Some(n) => {
            ui.label(format!(
                "{} on no remote:",
                if n == 1 {
                    "1 commit is".to_string()
                } else {
                    format!("{} commits are", count(n))
                }
            ));
            for (branch, n) in &g.branches {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.add(
                        egui::Label::new(egui::RichText::new(format!("{branch}  {n}")).monospace())
                            .truncate(),
                    );
                });
            }
        }
    }
    match g.changed {
        None => {
            ui.label("git did not say what is uncommitted.");
        }
        Some(0) => {
            ui.label("Nothing uncommitted.");
        }
        Some(n) => {
            ui.label(format!(
                "{} not committed.",
                if n == 1 {
                    "1 file is".to_string()
                } else {
                    format!("{} files are", count(n))
                }
            ));
        }
    }
    if g.stashes > 0 {
        ui.label(format!(
            "{} only here.",
            if g.stashes == 1 {
                "1 stash exists".to_string()
            } else {
                format!("{} stashes exist", g.stashes)
            }
        ));
    }
}

/// The Folder menu's items the inspector shows as buttons.
const INSPECTOR_ITEMS: [&str; 5] = [
    "folder.reveal",
    "folder.copy_path",
    "folder.terminal",
    "folder.rustdu",
    "folder.hangar",
];

/// What can be done to one folder. The Folder menu in the menu bar, a row's right-click menu
/// and the inspector's buttons are all this list, so they cannot drift apart.
fn folder_items(f: Option<&Folder>, links: Links) -> Vec<MenuItem> {
    let item = MenuItem::action;
    let has = f.is_some();
    vec![
        item("folder.reveal", "Reveal in Finder").enabled(has),
        item("folder.copy_path", "Copy Path").enabled(has),
        item("folder.terminal", "Open Terminal Here").enabled(has),
        MenuItem::Separator,
        item("folder.rustdu", "Inspect in RustDU").enabled(has && links.disk),
        item("folder.hangar", "Inspect in Hangar").enabled(has && links.project),
        MenuItem::Separator,
        item("folder.measure", "Measure Size")
            .enabled(f.is_some_and(|f| f.size != Size::Measuring)),
    ]
}

/// What the item of `folder_items` with this id does to that folder; None when the item is
/// not enabled for it.
fn folder_action(id: &str, f: &Folder, links: Links) -> Option<Action> {
    let enabled = folder_items(Some(f), links)
        .iter()
        .any(|item| matches!(item, MenuItem::Action { id: have, enabled: true, .. } if have == id));
    if !enabled {
        return None;
    }
    let path = f.path.clone();
    Some(match id {
        "folder.reveal" => Action::Reveal(path),
        "folder.copy_path" => Action::Copy(path.display().to_string()),
        "folder.terminal" => Action::Terminal(path),
        "folder.rustdu" => Action::RustDu(path),
        "folder.hangar" => Action::Hangar(path),
        "folder.measure" => Action::Measure(path),
        _ => return None,
    })
}

/// Menu items drawn by egui, as a right-click menu: disabled ones show disabled, as in the
/// menu bar. Returns the id of the item clicked.
fn show_items(ui: &mut egui::Ui, items: &[MenuItem]) -> Option<String> {
    let mut clicked = None;
    for item in items {
        match item {
            MenuItem::Action {
                id, label, enabled, ..
            } => {
                if ui.add_enabled(*enabled, egui::Button::new(label)).clicked() {
                    clicked = Some(id.clone());
                    ui.close();
                }
            }
            MenuItem::Submenu(menu) => {
                ui.menu_button(&menu.title, |ui| {
                    if let Some(id) = show_items(ui, &menu.items) {
                        clicked = Some(id);
                    }
                });
            }
            MenuItem::Separator => {
                ui.separator();
            }
        }
    }
    clicked
}

fn header_button(ui: &mut egui::Ui, col: Col, sort: Sort) -> egui::Response {
    let text = if sort.col == col {
        format!("{} {}", col.label(), if sort.desc { "▼" } else { "▲" })
    } else {
        col.label().to_string()
    };
    let r = ui.add(egui::Button::new(egui::RichText::new(text).strong()).frame(false));
    if col.tip().is_empty() {
        r
    } else {
        r.on_hover_text(col.tip())
    }
}

/// A cell of text that is cut to its column instead of widening it.
fn cell(ui: &mut egui::Ui, text: &str, weak: bool) {
    let text = egui::RichText::new(text);
    ui.add(egui::Label::new(if weak { text.weak() } else { text }).truncate());
}

fn number(ui: &mut egui::Ui, text: String, weak: bool) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let text = egui::RichText::new(text).monospace();
        ui.label(if weak { text.weak() } else { text });
    });
}

fn badge(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.2))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).small().color(color));
        });
}

/// A weak label with its value underneath, wrapped: paths and urls get long.
fn field(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.weak(label);
    ui.add(egui::Label::new(egui::RichText::new(value).monospace()).wrap());
    ui.add_space(4.0);
}

fn level_color(level: Level) -> egui::Color32 {
    match level {
        Level::AtRisk => RED,
        Level::Partly => ORANGE,
        Level::Safe => GREEN,
    }
}

fn headline_color(level: tm::Level) -> egui::Color32 {
    match level {
        tm::Level::Good => GREEN,
        tm::Level::Busy => BLUE,
        tm::Level::Warning => ORANGE,
        tm::Level::Alarm => RED,
    }
}

// MARK: helpers

fn spawn_quiet(cmd: &mut Command) {
    let _ = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Hands the folder to a sibling app that is installed.
fn open_in(app: Option<&Path>, folder: &Path) {
    if let Some(app) = app {
        // -n: an app that is already open would ignore the folder.
        spawn_quiet(
            Command::new("/usr/bin/open")
                .arg("-n")
                .arg("-a")
                .arg(app)
                .arg("--args")
                .arg(folder),
        );
    }
}

fn find_app(name: &str, home: &Path) -> Option<PathBuf> {
    [
        PathBuf::from(format!("/Applications/{name}.app")),
        home.join(format!("Applications/{name}.app")),
    ]
    .into_iter()
    .find(|p| p.is_dir())
}

fn on_volume_of(folder: &Path, home: &Path) -> bool {
    match (std::fs::metadata(folder), std::fs::metadata(home)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev(),
        _ => false,
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// "812 MB", "1.4 GB": decimal units, for bytes on disk.
fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e12 {
        format!("{:.2} TB", b / 1e12)
    } else if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{bytes} B")
    }
}

/// "12,345"
fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "3 h ago"
fn ago(secs: i64, now: i64) -> String {
    let d = (now - secs).max(0);
    match d {
        0..60 => "just now".to_string(),
        60..3600 => format!("{} min ago", d / 60),
        3600..86400 => format!("{} h ago", d / 3600),
        _ => format!("{} d ago", d / 86400),
    }
}

/// Spare as a module of the Patina window: this process draws, Patina shows what it drew.
/// Returns when Patina says Quit or goes away.
pub fn serve_module() -> std::io::Result<()> {
    crate::module::serve("Spare", VERSION, App::embedded)
}

impl crate::module::Module for App {
    fn logic(&mut self, ctx: &egui::Context, active: bool) {
        App::logic(self, ctx, active);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        App::ui(self, ui);
    }

    fn menus(&self) -> Vec<Menu> {
        App::menus(self)
    }

    fn menu_action(&mut self, ctx: &egui::Context, id: &str) {
        App::menu_action(self, ctx, id);
    }

    fn take_links(&mut self) -> Vec<crate::module::Link> {
        use crate::module::Link as Wire;
        App::take_links(self)
            .into_iter()
            .map(|link| match link {
                Link::DiskUsage(folder) => Wire::DiskUsage(folder),
                Link::Project(folder) => Wire::Project(folder),
            })
            .collect()
    }

    fn open(&mut self, request: crate::module::Request) {
        use crate::module::Request;
        match request {
            Request::Folder(folder) => self.show_folder(folder),
            Request::Search(text) => self.show_search(&text),
            // Spare knows folders, not processes.
            Request::Pid(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::Temp;
    use crate::git::{Facts, Remote};
    use std::collections::HashSet;

    fn folder(name: &str, repo: bool) -> Folder {
        Folder {
            path: PathBuf::from(format!("/Users/ann/{name}")),
            name: name.rsplit('/').next().unwrap().to_string(),
            repo,
            cloud: None,
            changed: None,
            excluded: Checked::Known(false),
            exclusion: None,
            git: if repo { Git::Pending } else { Git::NotARepo },
            size: Size::Unmeasured,
        }
    }

    fn said(level: Level) -> Option<Verdict> {
        Some(Verdict {
            level,
            why: level.label().to_string(),
        })
    }

    fn sample() -> (Vec<Folder>, Vec<Option<Verdict>>) {
        let mut folders = vec![
            folder("Documents", false),
            folder("code/zeta", true),
            folder("code/Alpha", true),
            folder("Pictures", false),
            folder("Movies", false),
        ];
        folders[0].changed = Some(500);
        folders[3].changed = Some(900);
        folders[3].size = Size::Known {
            bytes: 10,
            capped: false,
        };
        folders[4].size = Size::Known {
            bytes: 99,
            capped: true,
        };
        folders[4].cloud = Some("Dropbox");
        let verdicts = vec![
            said(Level::Safe),
            said(Level::Partly),
            said(Level::AtRisk),
            said(Level::AtRisk),
            None,
        ];
        (folders, verdicts)
    }

    fn rows(query: &str, filter: Filter, repos_only: bool, col: Col, desc: bool) -> Vec<String> {
        let (folders, verdicts) = sample();
        let tokens = tokens(query);
        let view = View {
            tokens: &tokens,
            filter,
            repos_only,
            sort: Sort { col, desc },
        };
        build_rows(&folders, &verdicts, &view)
            .into_iter()
            .map(|i| folders[i].name.clone())
            .collect()
    }

    #[test]
    fn at_risk_first_then_partly_then_by_name() {
        assert_eq!(
            rows("", Filter::All, false, Col::Verdict, false),
            ["Alpha", "Pictures", "zeta", "Documents", "Movies"]
        );
        // Turned around, the folder without a verdict still comes last.
        assert_eq!(
            rows("", Filter::All, false, Col::Verdict, true),
            ["Documents", "zeta", "Alpha", "Pictures", "Movies"]
        );
    }

    #[test]
    fn filters_search_and_repositories_only() {
        assert_eq!(
            rows("", Filter::Only(Level::AtRisk), false, Col::Folder, false),
            ["Alpha", "Pictures"]
        );
        assert_eq!(
            rows("", Filter::All, true, Col::Folder, false),
            ["Alpha", "zeta"]
        );
        assert_eq!(
            rows("", Filter::All, true, Col::Folder, true),
            ["zeta", "Alpha"]
        );
        // Words match the name or the path, in any case.
        assert_eq!(
            rows("CODE al", Filter::All, false, Col::Folder, false),
            ["Alpha"]
        );
        assert!(rows("nothing", Filter::All, false, Col::Folder, false).is_empty());
        assert!(rows("", Filter::Only(Level::Safe), true, Col::Folder, false).is_empty());
    }

    #[test]
    fn columns_sort_with_the_unknown_last() {
        assert_eq!(
            rows("", Filter::All, false, Col::Size, true),
            ["Movies", "Pictures", "Alpha", "Documents", "zeta"]
        );
        assert_eq!(
            rows("", Filter::All, false, Col::Changed, false)[..2],
            ["Documents", "Pictures"]
        );
        assert_eq!(rows("", Filter::All, false, Col::Cloud, false)[0], "Movies");
        assert_eq!(
            rows("", Filter::All, false, Col::Git, false)[..2],
            ["Alpha", "zeta"]
        );
    }

    #[test]
    fn counts_follow_the_search_but_not_the_filter() {
        let (folders, verdicts) = sample();
        assert_eq!(counts(&folders, &verdicts, &[], false), [5, 2, 1, 1]);
        assert_eq!(counts(&folders, &verdicts, &[], true), [2, 1, 1, 0]);
        assert_eq!(
            counts(&folders, &verdicts, &tokens("pic"), false),
            [1, 1, 0, 0]
        );
    }

    fn app(home: &Path) -> App {
        App::new(home.to_path_buf(), None, Arc::new(|| {}))
    }

    #[test]
    fn every_menu_item_has_its_own_id_and_is_acted_on() {
        let temp = Temp::new("menus");
        let mut app = app(&temp.0);
        let ids: Vec<String> = menu::ids(&app.menus())
            .iter()
            .map(|s| s.to_string())
            .collect();
        let unique: HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
        assert!(ids.iter().all(|id| {
            id.contains('.')
                && id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '.' || c == '_')
        }));

        // Every id is one menu_action knows: a made-up id falls through to the same arm
        // as the filters, so each real one is checked for its effect.
        let ctx = egui::Context::default();
        let titles: Vec<String> = app.menus().into_iter().map(|m| m.title).collect();
        assert_eq!(titles, ["File", "View", "Backup", "Folder"]);
        let handled = [
            "file.add_folder",
            "file.refresh",
            "view.filter.all",
            "view.filter.at_risk",
            "view.filter.partly",
            "view.filter.safe",
            "view.repos_only",
            "view.find",
            "backup.now",
            "backup.settings",
            "backup.access",
            "folder.reveal",
            "folder.copy_path",
            "folder.terminal",
            "folder.rustdu",
            "folder.hangar",
            "folder.measure",
        ];
        assert_eq!(ids, handled);

        app.menu_action(&ctx, "view.filter.partly");
        app.menu_action(&ctx, "view.repos_only");
        app.menu_action(&ctx, "view.find");
        app.menu_action(&ctx, "no.such.item");
        assert!(app.filter == Filter::Only(Level::Partly) && app.repos_only && app.focus_search);
        let ticked = |menus: &[Menu], id: &str| {
            menus.iter().flat_map(|m| &m.items).any(|i| {
                matches!(i, MenuItem::Action { id: have, checked: Some(true), .. } if have == id)
            })
        };
        assert!(ticked(&app.menus(), "view.filter.partly"));
        assert!(!ticked(&app.menus(), "view.filter.all"));
        assert!(ticked(&app.menus(), "view.repos_only"));

        // Nothing is selected and Time Machine is unknown: these do nothing rather than guess.
        for id in [
            "folder.reveal",
            "folder.rustdu",
            "folder.hangar",
            "folder.measure",
            "backup.now",
        ] {
            app.menu_action(&ctx, id);
        }
        assert!(!app.confirm_backup && app.links.is_empty());
    }

    fn machine(destinations: Vec<tm::Destination>) -> TimeMachine {
        TimeMachine {
            destinations: Some(destinations),
            status: None,
            backups: Backups::Unknown(String::new()),
            snapshots: None,
            prefs: None,
        }
    }

    #[test]
    fn back_up_now_only_with_a_destination_and_only_asks() {
        let temp = Temp::new("backup");
        let mut app = app(&temp.0);
        let ctx = egui::Context::default();
        let enabled = |app: &App| {
            app.menus().iter().flat_map(|m| &m.items).any(
                |i| matches!(i, MenuItem::Action { id, enabled: true, .. } if id == "backup.now"),
            )
        };
        app.tm = Some(machine(Vec::new()));
        app.menu_action(&ctx, "backup.now");
        assert!(!enabled(&app) && !app.confirm_backup);
        app.tm = Some(machine(vec![tm::Destination::default()]));
        app.menu_action(&ctx, "backup.now");
        // The dialog is up; nothing was started.
        assert!(enabled(&app) && app.confirm_backup && app.backup_rx.is_none());
    }

    #[test]
    fn a_rows_right_click_menu_is_the_folder_menu() {
        let temp = Temp::new("rightclick");
        let mut app = app(&temp.0);
        app.embedded = true;
        let (folders, _) = sample();
        app.folders = folders;
        let ids = |items: &[MenuItem]| -> Vec<(String, bool)> {
            items
                .iter()
                .map(|i| match i {
                    MenuItem::Action { id, enabled, .. } => (id.clone(), *enabled),
                    _ => ("-".to_string(), false),
                })
                .collect()
        };
        for at in [0, 1] {
            app.selected = Some(app.folders[at].path.clone());
            let menus = app.menus();
            let bar = &menus.iter().find(|m| m.title == "Folder").unwrap().items;
            let f = app.chosen().unwrap();
            // What the table hands to the right-click menu of that row.
            let links = Links {
                disk: app.embedded || app.rustdu.is_some(),
                project: f.repo && (app.embedded || app.hangar.is_some()),
            };
            let row = folder_items(Some(f), links);
            assert_eq!(ids(bar), ids(&row));
            assert!(
                INSPECTOR_ITEMS
                    .iter()
                    .all(|i| ids(&row).iter().any(|(id, _)| id == i))
            );
            // Hangar only knows repositories: a plain folder has the item, disabled.
            let hangar = ids(&row).into_iter().find(|(id, _)| id == "folder.hangar");
            assert_eq!(hangar, Some(("folder.hangar".to_string(), f.repo)));
            assert_eq!(folder_action("folder.hangar", f, links).is_some(), f.repo);
        }
    }

    #[test]
    fn embedded_links_go_to_the_host_and_hangar_only_for_repositories() {
        let temp = Temp::new("links");
        let mut app = app(&temp.0);
        app.embedded = true;
        let ctx = egui::Context::default();
        let (folders, _) = sample();
        app.folders = folders;
        app.selected = Some(app.folders[0].path.clone());
        app.menu_action(&ctx, "folder.hangar");
        app.menu_action(&ctx, "folder.rustdu");
        assert_eq!(
            app.take_links(),
            [Link::DiskUsage(PathBuf::from("/Users/ann/Documents"))]
        );
        app.selected = Some(app.folders[1].path.clone());
        app.menu_action(&ctx, "folder.hangar");
        assert_eq!(
            app.take_links(),
            [Link::Project(PathBuf::from("/Users/ann/code/zeta"))]
        );
        assert!(app.take_links().is_empty());
    }

    #[test]
    fn a_folder_asked_for_is_listed_for_the_session_and_selected() {
        let temp = Temp::new("show");
        let home = temp.0.join("home");
        let asked = temp.0.join("elsewhere/project");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&asked).unwrap();
        let mut app = app(&home);
        app.filter = Filter::Only(Level::Safe);
        app.show_search("something");
        app.show_folder(asked.clone());
        assert_eq!(app.session, std::slice::from_ref(&asked));
        assert_eq!(app.selected.as_ref(), Some(&asked));
        assert!(app.query.is_empty() && app.filter == Filter::All && app.loading());
        // Not remembered: only Add Folder writes the settings.
        assert!(app.roots.is_empty());
        // Wait for the gathering, as the window does frame by frame.
        let began = Instant::now();
        while app.loading() && began.elapsed() < Duration::from_secs(120) {
            app.poll();
            std::thread::sleep(Duration::from_millis(20));
        }
        app.rebuild_rows();
        assert_eq!(app.folders.len(), 1);
        assert_eq!(app.selected_row(), Some(0));
        assert!(app.verdicts[0].is_some());
        // Asked again, it is not listed twice.
        app.show_folder(asked);
        assert_eq!(app.session.len(), 1);
    }

    #[test]
    fn cells() {
        let mut g = Facts {
            remotes: vec![Remote {
                name: "origin".to_string(),
                url: "https://example.com/a.git".to_string(),
            }],
            unpushed: Some(0),
            changed: Some(0),
            stashes: 0,
            branches: Vec::new(),
        };
        assert_eq!(git_cell(&Git::Facts(g.clone())), "Pushed");
        g.unpushed = Some(4);
        g.changed = Some(12);
        g.stashes = 1;
        assert_eq!(
            git_cell(&Git::Facts(g.clone())),
            "4 unpushed · 12 changed · 1 stashed"
        );
        g.remotes.clear();
        assert_eq!(
            git_cell(&Git::Facts(g.clone())),
            "No remote · 12 changed · 1 stashed"
        );
        g.changed = None;
        assert_eq!(git_cell(&Git::Facts(g)), "Not readable");
        assert_eq!(git_cell(&Git::NotARepo), "—");

        let f = folder("Documents", false);
        assert_eq!(tm_cell(&f, None), "…");
        assert_eq!(tm_cell(&f, Some(&machine(Vec::new()))), "Not set up");
        assert_eq!(
            tm_cell(&f, Some(&machine(vec![tm::Destination::default()]))),
            "Included"
        );

        assert_eq!(size_cell(Size::Unmeasured), "—");
        assert_eq!(
            size_cell(Size::Known {
                bytes: 2_000_000,
                capped: true
            }),
            "> 2.0 MB"
        );
        assert_eq!(snapshots_line(Some(&[]), 0), "No local snapshots");
        assert_eq!(
            snapshots_line(Some(&[0, 7200]), 7200 + 3600),
            "2 local snapshots, oldest 3 h ago, newest 1 h ago"
        );
    }

    #[test]
    fn the_sentence_never_calls_a_copy_a_backup() {
        let say = |level, why: &str| {
            sentence(&Verdict {
                level,
                why: why.to_string(),
            })
        };
        let cloud = say(Level::Safe, "Copy in iCloud Drive");
        assert!(cloud.contains("not a backup") && cloud.contains("uploaded"));
        let remote = say(Level::Safe, "Copy on its git remote: everything is pushed");
        assert!(remote.contains("files git ignores are only here"));
        assert!(
            say(Level::AtRisk, "Time Machine is not set up, no cloud copy")
                .starts_with("This folder would be lost")
        );
        assert!(say(Level::Partly, "1 commit exists only here").ends_with("only here."));
    }

    #[test]
    fn formatting() {
        assert_eq!(size(999), "999 B");
        assert_eq!(size(812_000_000), "812.0 MB");
        assert_eq!(size(1_400_000_000), "1.40 GB");
        assert_eq!(count(1_234_567), "1,234,567");
        assert_eq!(count(12), "12");
        assert_eq!(ago(100, 100 + 7200), "2 h ago");
        assert_eq!(ago(100, 130), "just now");
    }
}
