//! The folders that hold the user's own work, what is known about each, and the verdict:
//! would its contents survive the loss of this disk?

use crate::tm::{self, STALE, TimeMachine};
use crate::{cloud, git};
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Folders of the home directory that are not the user's own work.
const NOT_WORK: [&str; 3] = ["Library", "Applications", "Public"];
/// Never looked into for repositories: other people's code and build output.
const SKIPPED: [&str; 3] = ["node_modules", "target", "Library"];
/// How far below a listed folder repositories are looked for.
const DEPTH: usize = 3;
/// Entries looked at for the newest change, so that one huge folder costs little.
const NEWEST_CAP: usize = 5_000;
/// Files counted by Measure before it stops and says "more than".
pub const MEASURE_CAP: u64 = 2_000_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Checked<T> {
    /// Still being asked.
    Pending,
    /// Asked, no answer.
    Unknown,
    Known(T),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Git {
    NotARepo,
    Pending,
    /// git is not installed, so nothing is known of the repository.
    Missing,
    Facts(git::Facts),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Unmeasured,
    Measuring,
    /// `capped`: counting stopped at `MEASURE_CAP` files, so it is at least this much.
    Known {
        bytes: u64,
        capped: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    /// Resolved: no symlinks left in it.
    pub path: PathBuf,
    pub name: String,
    pub repo: bool,
    pub cloud: Option<&'static str>,
    /// The newest change to the folder or anything directly in it, in seconds since 1970.
    pub changed: Option<i64>,
    /// Whether Time Machine leaves it out.
    pub excluded: Checked<bool>,
    /// The rule that leaves it out.
    pub exclusion: Option<String>,
    pub git: Git,
    pub size: Size,
}

impl Folder {
    /// A folder as far as it is known without asking any program.
    pub fn new(path: PathBuf, home: &Path) -> Folder {
        let repo = path.join(".git").exists();
        Folder {
            name: path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
            repo,
            cloud: cloud::provider(&path, home, &|app| cloud::app_installed(app, home)),
            changed: newest(&path),
            excluded: Checked::Pending,
            exclusion: None,
            git: if repo { Git::Pending } else { Git::NotARepo },
            size: Size::Unmeasured,
            path,
        }
    }
}

// MARK: the verdict

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    AtRisk,
    Partly,
    Safe,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::AtRisk => "At risk",
            Level::Partly => "Partly",
            Level::Safe => "Safe",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub level: Level,
    pub why: String,
}

impl Verdict {
    /// What the word Safe leaves unsaid.
    pub fn caveat(&self) -> &'static str {
        if self.level != Level::Safe {
            ""
        } else if self.why.starts_with("Copy in ") {
            "A synced folder is a copy, not a backup with a history: what is deleted or damaged here is soon deleted or damaged there, and Spare cannot see whether everything has been uploaded."
        } else if self.why.starts_with("Copy on its git remote") {
            "That goes for what git tracks, as of the last push or fetch: files git ignores are only here."
        } else {
            "Changes made since that backup are not in it."
        }
    }
}

/// What Time Machine has to offer a folder it includes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Backup {
    NotSetUp,
    /// tmutil did not say whether there is a destination.
    Unreadable,
    /// Set up, and no backup made yet.
    NoneYet,
    /// Set up, but when it last ran cannot be seen (no Full Disk Access, or tmutil failed).
    Hidden,
    /// The newest backup is this many seconds old.
    Age(i64),
}

impl Backup {
    pub fn of(tm: &TimeMachine, now: i64) -> Backup {
        match (&tm.destinations, &tm.backups) {
            (None, _) => Backup::Unreadable,
            (Some(d), _) if d.is_empty() => Backup::NotSetUp,
            (Some(_), tm::Backups::Dates(dates)) => match dates.iter().max() {
                Some(at) => Backup::Age((now - at).max(0)),
                None => Backup::NoneYet,
            },
            (Some(_), _) => Backup::Hidden,
        }
    }
}

/// Everything the verdict is made from.
#[derive(Clone, Copy, Debug)]
pub struct Facts<'a> {
    pub backup: Backup,
    /// Whether Time Machine leaves the folder out. None: it could not say.
    pub excluded: Option<bool>,
    pub cloud: Option<&'a str>,
    /// None: not a repository.
    pub git: Option<&'a git::Facts>,
    /// A repository of which git could say nothing.
    pub git_unread: bool,
}

/// Safe: a copy of everything exists elsewhere. Partly: of some of it, or an old one. At
/// risk: none that Spare can see. A cloud folder and a git remote are copies, not backups
/// with a history, and the words say so.
pub fn verdict(f: &Facts) -> Verdict {
    let included = f.excluded == Some(false);
    let say = |level, why: String| Verdict { level, why };
    if let (true, Backup::Age(age)) = (included, f.backup)
        && age < STALE
    {
        return say(
            Level::Safe,
            format!("In the Time Machine backup of {} ago", tm::span(age)),
        );
    }
    if let Some(provider) = f.cloud {
        return say(Level::Safe, format!("Copy in {provider}"));
    }
    if f.git.is_some_and(git::Facts::all_on_remote) {
        return say(
            Level::Safe,
            "Copy on its git remote: everything is pushed".to_string(),
        );
    }
    let old_backup = match (included, f.backup) {
        (true, Backup::Age(age)) => Some(format!(
            "the last Time Machine backup is {} old",
            tm::span(age)
        )),
        (true, Backup::Hidden | Backup::Unreadable) => {
            Some("it is in Time Machine, but when that last ran cannot be seen".to_string())
        }
        _ => None,
    };
    let with_remote = f.git.filter(|g| !g.remotes.is_empty());
    if let Some(g) = with_remote {
        let only_here = g.only_here();
        let mut why = if g.unpushed.is_none() || g.changed.is_none() {
            "It has a git remote, but git did not say what is pushed".to_string()
        } else {
            let one = only_here.starts_with("1 ") && !only_here.contains(" and ");
            let verb = if one { "exists" } else { "exist" };
            format!("{only_here} {verb} only here")
        };
        if let Some(old) = &old_backup {
            why.push_str(&format!("; {old}"));
        }
        return say(Level::Partly, why);
    }
    if let Some(old) = old_backup {
        return say(Level::Partly, capitalise(&old));
    }
    let backup = match (f.backup, f.excluded) {
        (Backup::NotSetUp, _) => "Time Machine is not set up",
        (Backup::Unreadable, _) => "Time Machine could not be read",
        (_, Some(true)) => "Excluded from Time Machine",
        (_, None) => "Time Machine did not say whether it is included",
        (Backup::NoneYet, _) => "Time Machine has not made a backup yet",
        // Included with a backup of a known or hidden date was answered above.
        (Backup::Age(_) | Backup::Hidden, Some(false)) => "No Time Machine backup",
    };
    let mut why = format!("{backup}, no cloud copy");
    if f.git_unread {
        why.push_str(", git could not be read");
    } else if f.git.is_some() {
        why.push_str(", no git remote");
    }
    say(Level::AtRisk, why)
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The verdict on a folder, or None while something it depends on is still being asked.
pub fn judge(folder: &Folder, tm: Option<&TimeMachine>, now: i64) -> Option<Verdict> {
    let excluded = match folder.excluded {
        Checked::Pending => return None,
        Checked::Unknown => None,
        Checked::Known(e) => Some(e),
    };
    let (git, git_unread) = match &folder.git {
        Git::Pending => return None,
        Git::NotARepo => (None, false),
        Git::Missing => (None, true),
        Git::Facts(facts) => (Some(facts), false),
    };
    Some(verdict(&Facts {
        backup: Backup::of(tm?, now),
        excluded,
        cloud: folder.cloud,
        git,
        git_unread,
    }))
}

// MARK: finding the folders

/// The folders to judge: those of the home directory that hold the user's own work, the
/// extra `roots`, and every git repository up to three levels below any of them. Nothing on
/// another volume: that is another disk.
pub fn discover(home: &Path, roots: &[PathBuf]) -> Vec<Folder> {
    let Ok(volume) = std::fs::metadata(home).map(|m| m.dev()) else {
        return Vec::new();
    };
    let mut tops: Vec<PathBuf> = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            !name.starts_with('.') && !NOT_WORK.contains(&name.as_ref())
        })
        .map(|e| e.path())
        .collect();
    tops.sort();
    tops.extend(roots.iter().cloned());

    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut out = Vec::new();
    for top in tops {
        // Followed: Desktop or a cloud folder may be a link to where it really is.
        let Ok(path) = std::fs::canonicalize(&top) else {
            continue;
        };
        let on_volume = std::fs::metadata(&path).is_ok_and(|m| m.is_dir() && m.dev() == volume);
        if !on_volume || !seen.insert(path.clone()) {
            continue;
        }
        let folder = Folder::new(path.clone(), home);
        let repo = folder.repo;
        out.push(folder);
        if !repo {
            repositories(&path, DEPTH, volume, &mut |repo| {
                if seen.insert(repo.clone()) {
                    out.push(Folder::new(repo, home));
                }
            });
        }
    }
    out
}

/// Every git repository at most `depth` levels below `dir`. A repository is not looked
/// into for more.
fn repositories(dir: &Path, depth: usize, volume: u64, found: &mut dyn FnMut(PathBuf)) {
    if depth == 0 {
        return;
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            // Hidden folders hold tools and caches, and .git is a repository's inside.
            !name.starts_with('.') && !SKIPPED.contains(&name.as_ref())
        })
        // Not followed: a link leads somewhere that is listed where it really is.
        .filter(|e| e.metadata().is_ok_and(|m| m.is_dir() && m.dev() == volume))
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.join(".git").exists() {
            found(path);
        } else {
            repositories(&path, depth - 1, volume, found);
        }
    }
}

/// The newest change to `dir` or anything directly in it.
pub fn newest(dir: &Path) -> Option<i64> {
    let own = std::fs::metadata(dir).ok()?.mtime();
    let inside = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .take(NEWEST_CAP)
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.mtime())
        .max();
    Some(inside.map_or(own, |i| i.max(own)))
}

/// The space the folder takes on this volume, and whether counting stopped at `cap` files.
/// Walks the whole tree, so it is only done when asked for.
pub fn measure(dir: &Path, cap: u64) -> (u64, bool) {
    let Ok(volume) = std::fs::metadata(dir).map(|m| m.dev()) else {
        return (0, false);
    };
    let (mut bytes, mut seen) = (0u64, 0u64);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            // Not followed, and nothing from another volume.
            let Ok(meta) = entry.metadata() else { continue };
            if meta.dev() != volume {
                continue;
            }
            seen += 1;
            if seen > cap {
                return (bytes, true);
            }
            bytes += meta.blocks() * 512;
            if meta.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    (bytes, false)
}

// MARK: settings

/// The extra folders in a settings file: one `root = /path` per line.
pub fn parse_settings(text: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if key.trim() == "root" && !value.is_empty() && !out.iter().any(|p| p == Path::new(value)) {
            out.push(PathBuf::from(value));
        }
    }
    out
}

pub fn format_settings(roots: &[PathBuf]) -> String {
    roots
        .iter()
        .map(|r| format!("root = {}\n", r.display()))
        .collect()
}

pub fn settings_file(home: &Path) -> PathBuf {
    home.join("Library/Application Support/Spare/settings")
}

pub fn load_roots(file: &Path) -> Vec<PathBuf> {
    std::fs::read_to_string(file).map_or_else(|_| Vec::new(), |t| parse_settings(&t))
}

/// Spare's own settings: the one file it writes.
pub fn save_roots(file: &Path, roots: &[PathBuf]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(file, format_settings(roots))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::{CLEAN, Temp, commit, run_git};

    const HOUR: i64 = 3600;
    const DAY: i64 = 86_400;

    fn facts<'a>(backup: Backup, excluded: Option<bool>) -> Facts<'a> {
        Facts {
            backup,
            excluded,
            cloud: None,
            git: None,
            git_unread: false,
        }
    }

    fn repo(remote: bool, unpushed: u64, changed: u64) -> git::Facts {
        git::Facts {
            remotes: if remote {
                vec![git::Remote {
                    name: "origin".to_string(),
                    url: "https://example.com/a.git".to_string(),
                }]
            } else {
                Vec::new()
            },
            unpushed: Some(unpushed),
            changed: Some(changed),
            stashes: 0,
            branches: Vec::new(),
        }
    }

    fn check(f: Facts, level: Level, why: &str) {
        assert_eq!(
            verdict(&f),
            Verdict {
                level,
                why: why.to_string()
            }
        );
    }

    #[test]
    fn safe_says_what_it_leaves_out() {
        let v = |level, why: &str| Verdict {
            level,
            why: why.into(),
        };
        let git = v(Level::Safe, "Copy on its git remote: everything is pushed");
        assert!(git.caveat().ends_with("files git ignores are only here."));
        assert!(
            v(Level::Safe, "Copy in iCloud Drive")
                .caveat()
                .starts_with("A synced folder is a copy")
        );
        assert_eq!(v(Level::AtRisk, "no git remote").caveat(), "");
    }

    #[test]
    fn safe_through_a_recent_backup_a_cloud_folder_or_a_remote() {
        check(
            facts(Backup::Age(3 * HOUR), Some(false)),
            Level::Safe,
            "In the Time Machine backup of 3 hours ago",
        );
        let mut cloud = facts(Backup::NotSetUp, None);
        cloud.cloud = Some("iCloud Drive");
        check(cloud, Level::Safe, "Copy in iCloud Drive");
        let pushed = repo(true, 0, 0);
        let mut remote = facts(Backup::NotSetUp, Some(false));
        remote.git = Some(&pushed);
        check(
            remote,
            Level::Safe,
            "Copy on its git remote: everything is pushed",
        );
        // The backup is named first when there is one: it has the history.
        let mut both = facts(Backup::Age(HOUR), Some(false));
        both.cloud = Some("Dropbox");
        assert_eq!(
            verdict(&both).why,
            "In the Time Machine backup of 1 hour ago"
        );
    }

    #[test]
    fn a_backup_does_not_cover_what_it_excludes() {
        check(
            facts(Backup::Age(HOUR), Some(true)),
            Level::AtRisk,
            "Excluded from Time Machine, no cloud copy",
        );
        check(
            facts(Backup::Age(HOUR), None),
            Level::AtRisk,
            "Time Machine did not say whether it is included, no cloud copy",
        );
    }

    #[test]
    fn partly_when_git_holds_work_that_is_only_here() {
        let ahead = repo(true, 4, 12);
        let mut f = facts(Backup::NotSetUp, Some(false));
        f.git = Some(&ahead);
        check(
            f,
            Level::Partly,
            "4 commits and 12 changed files exist only here",
        );
        let one = repo(true, 1, 0);
        f.git = Some(&one);
        check(f, Level::Partly, "1 commit exists only here");
        let mut stash = repo(true, 0, 0);
        stash.stashes = 1;
        f.git = Some(&stash);
        check(f, Level::Partly, "1 stash exists only here");
        let mut unknown = repo(true, 0, 0);
        unknown.changed = None;
        f.git = Some(&unknown);
        check(
            f,
            Level::Partly,
            "It has a git remote, but git did not say what is pushed",
        );
        // A recent backup that includes the folder has those commits too.
        let mut backed = facts(Backup::Age(HOUR), Some(false));
        backed.git = Some(&ahead);
        assert_eq!(verdict(&backed).level, Level::Safe);
    }

    #[test]
    fn partly_when_the_backup_is_old_or_its_date_hidden() {
        check(
            facts(Backup::Age(5 * DAY), Some(false)),
            Level::Partly,
            "The last Time Machine backup is 5 days old",
        );
        check(
            facts(Backup::Age(STALE), Some(false)),
            Level::Partly,
            "The last Time Machine backup is 3 days old",
        );
        check(
            facts(Backup::Hidden, Some(false)),
            Level::Partly,
            "It is in Time Machine, but when that last ran cannot be seen",
        );
        let ahead = repo(true, 2, 0);
        let mut f = facts(Backup::Age(5 * DAY), Some(false));
        f.git = Some(&ahead);
        check(
            f,
            Level::Partly,
            "2 commits exist only here; the last Time Machine backup is 5 days old",
        );
        // An old backup still beats none for a repository without a remote.
        let local = repo(false, 3, 0);
        f.git = Some(&local);
        check(
            f,
            Level::Partly,
            "The last Time Machine backup is 5 days old",
        );
    }

    #[test]
    fn at_risk_when_no_copy_can_be_seen() {
        check(
            facts(Backup::NotSetUp, Some(false)),
            Level::AtRisk,
            "Time Machine is not set up, no cloud copy",
        );
        let local = repo(false, 3, 1);
        let mut f = facts(Backup::NotSetUp, Some(false));
        f.git = Some(&local);
        check(
            f,
            Level::AtRisk,
            "Time Machine is not set up, no cloud copy, no git remote",
        );
        check(
            facts(Backup::NoneYet, Some(false)),
            Level::AtRisk,
            "Time Machine has not made a backup yet, no cloud copy",
        );
        check(
            facts(Backup::Unreadable, None),
            Level::AtRisk,
            "Time Machine could not be read, no cloud copy",
        );
        let mut unread = facts(Backup::NotSetUp, Some(false));
        unread.git_unread = true;
        check(
            unread,
            Level::AtRisk,
            "Time Machine is not set up, no cloud copy, git could not be read",
        );
    }

    #[test]
    fn no_verdict_while_a_fact_is_pending() {
        let temp = Temp::new("judge");
        let mut folder = Folder::new(temp.0.clone(), &temp.0);
        let tm = TimeMachine {
            destinations: Some(Vec::new()),
            status: None,
            backups: tm::Backups::Unknown(String::new()),
            snapshots: None,
            prefs: None,
        };
        assert_eq!(judge(&folder, Some(&tm), 0), None);
        folder.excluded = Checked::Known(false);
        assert_eq!(judge(&folder, None, 0), None);
        assert_eq!(judge(&folder, Some(&tm), 0).unwrap().level, Level::AtRisk);
        folder.git = Git::Pending;
        assert_eq!(judge(&folder, Some(&tm), 0), None);
        folder.git = Git::Missing;
        assert!(
            judge(&folder, Some(&tm), 0)
                .unwrap()
                .why
                .ends_with("git could not be read")
        );
    }

    #[test]
    fn the_age_of_the_backup_comes_from_the_newest() {
        let mut tm = TimeMachine {
            destinations: Some(vec![tm::Destination::default()]),
            status: None,
            backups: tm::Backups::Dates(vec![100, 900, 500]),
            snapshots: None,
            prefs: None,
        };
        assert_eq!(Backup::of(&tm, 1000), Backup::Age(100));
        tm.backups = tm::Backups::Dates(Vec::new());
        assert_eq!(Backup::of(&tm, 1000), Backup::NoneYet);
        tm.backups = tm::Backups::NeedsAccess;
        assert_eq!(Backup::of(&tm, 1000), Backup::Hidden);
        tm.destinations = Some(Vec::new());
        assert_eq!(Backup::of(&tm, 1000), Backup::NotSetUp);
        tm.destinations = None;
        assert_eq!(Backup::of(&tm, 1000), Backup::Unreadable);
    }

    #[test]
    fn discovery_lists_work_folders_and_the_repositories_below_them() {
        let temp = Temp::new("discover");
        let home = temp.0.join("home");
        let mk = |rel: &str| std::fs::create_dir_all(home.join(rel)).unwrap();
        for rel in [
            "Documents/notes",
            "Library/Thing/repo/.git",
            "Applications",
            "Public",
            ".hidden/repo/.git",
            "code/a/.git",
            "code/group/b/.git",
            "code/group/deep/c/.git",
            "code/group/deep/er/d/.git",
            "code/a/vendor/inner/.git",
            "code/node_modules/dep/.git",
            "code/target/x/.git",
            "code/.cache/y/.git",
            "toprepo/.git",
            "toprepo/sub/.git",
        ] {
            mk(rel);
        }
        std::fs::write(home.join("file.txt"), "x").unwrap();
        let outside = temp.0.join("extra");
        std::fs::create_dir_all(outside.join("proj/.git")).unwrap();
        std::os::unix::fs::symlink(&outside, home.join("code/link")).unwrap();

        let rel = |folders: &[Folder]| -> Vec<(String, bool)> {
            folders
                .iter()
                .map(|f| {
                    let p = f.path.strip_prefix(&temp.0).unwrap();
                    (p.to_string_lossy().into_owned(), f.repo)
                })
                .collect()
        };
        let found = discover(&home, &[]);
        assert_eq!(
            rel(&found),
            [
                ("home/Documents".to_string(), false),
                ("home/code".to_string(), false),
                ("home/code/a".to_string(), true),
                ("home/code/group/b".to_string(), true),
                ("home/code/group/deep/c".to_string(), true),
                ("home/toprepo".to_string(), true),
            ]
        );
        assert!(found.iter().all(|f| f.excluded == Checked::Pending));
        assert_eq!(found[0].git, Git::NotARepo);
        assert_eq!(found[2].git, Git::Pending);
        assert_eq!(found[2].name, "a");

        // An extra root and what is below it; one that is already listed is not repeated.
        let more = discover(
            &home,
            &[outside.clone(), home.join("code"), temp.0.join("gone")],
        );
        assert_eq!(more.len(), found.len() + 2);
        assert_eq!(
            rel(&more)[found.len()..],
            [
                ("extra".to_string(), false),
                ("extra/proj".to_string(), true)
            ]
        );
    }

    #[test]
    fn newest_change_and_size() {
        let temp = Temp::new("size");
        std::fs::create_dir_all(temp.0.join("sub")).unwrap();
        std::fs::write(temp.0.join("a"), vec![7u8; 100_000]).unwrap();
        std::fs::write(temp.0.join("sub/b"), vec![7u8; 50_000]).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert!((newest(&temp.0).unwrap() - now).abs() < 120);
        assert_eq!(newest(&temp.0.join("missing")), None);
        let (bytes, capped) = measure(&temp.0, MEASURE_CAP);
        assert!((150_000..400_000).contains(&bytes) && !capped, "{bytes}");
        let (some, capped) = measure(&temp.0, 1);
        assert!(capped && some < bytes);
        assert_eq!(measure(&temp.0.join("missing"), 10), (0, false));
    }

    #[test]
    fn settings_round_trip() {
        let roots = parse_settings(
            "# comment\nroot = /Volumes/Work/code\nroot=/a b/c\nroot = \nother = 1\nroot = /a b/c\n",
        );
        assert_eq!(
            roots,
            [PathBuf::from("/Volumes/Work/code"), PathBuf::from("/a b/c")]
        );
        assert_eq!(parse_settings(&format_settings(&roots)), roots);
        let temp = Temp::new("settings");
        let file = settings_file(&temp.0);
        assert!(file.ends_with("Library/Application Support/Spare/settings"));
        assert!(load_roots(&file).is_empty());
        save_roots(&file, &roots).unwrap();
        assert_eq!(load_roots(&file), roots);
    }

    /// A real repository through the same path the window uses: found, read, judged.
    #[test]
    fn a_real_repository_is_found_read_and_judged() {
        let temp = Temp::new("whole");
        let home = temp.0.join("home");
        let work = home.join("code/app");
        std::fs::create_dir_all(&work).unwrap();
        run_git(&work, &["init", "-q", "."]);
        commit(&work, "a.txt");
        run_git(&temp.0, &["init", "-q", "--bare", "bare.git"]);
        let bare = temp.0.join("bare.git");
        run_git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        run_git(&work, &["push", "-q", "origin", "main"]);

        let tm = TimeMachine {
            destinations: Some(Vec::new()),
            status: None,
            backups: tm::Backups::Unknown(String::new()),
            snapshots: None,
            prefs: None,
        };
        let mut folders = discover(&home, &[]);
        let app = folders.iter_mut().find(|f| f.repo).unwrap();
        app.excluded = Checked::Known(false);
        app.git = Git::Facts(git::read_with(&app.path, &CLEAN));
        assert_eq!(judge(app, Some(&tm), 0).unwrap().level, Level::Safe);

        commit(&work, "b.txt");
        std::fs::write(work.join("c.txt"), "c").unwrap();
        app.git = Git::Facts(git::read_with(&app.path, &CLEAN));
        assert_eq!(
            judge(app, Some(&tm), 0).unwrap(),
            Verdict {
                level: Level::Partly,
                why: "1 commit and 1 changed file exist only here".to_string()
            }
        );
    }
}
