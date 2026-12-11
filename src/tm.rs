//! Time Machine, as `tmutil` and its preferences describe it: destinations, whether a backup
//! is running, when the backups and local snapshots were made, and what is excluded.

use crate::git::strip_credentials;
use crate::run;
use std::collections::HashMap;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const TMUTIL: &str = "/usr/bin/tmutil";
/// A destination on a sleeping disk or a network share takes a while to answer.
const LIMIT: Duration = Duration::from_secs(30);
const DAY: i64 = 86_400;
/// A backup older than this no longer counts as a copy of what is on the disk now.
pub const STALE: i64 = 3 * DAY;
const ALARM: i64 = 10 * DAY;
/// What an app sets on a file it does not want in backups (`tmutil addexclusion` does too).
const EXCLUDE_ATTR: &str = "com.apple.metadata:com_apple_backup_excludeItem";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Destination {
    pub name: String,
    /// "Local" or "Network", as tmutil names it.
    pub kind: String,
    pub mount: Option<String>,
    /// Of a network destination, without the credentials in it.
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub running: bool,
    pub phase: Option<String>,
    /// 0 to 100.
    pub percent: Option<f32>,
}

/// A moment as Time Machine writes it in the name of a backup: local time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stamp {
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub min: i32,
    pub sec: i32,
}

impl Stamp {
    /// Seconds since 1970, reading the stamp in this Mac's time zone.
    pub fn epoch(self) -> i64 {
        // SAFETY: a zeroed `tm` is a valid one, and mktime only reads and normalises it.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            tm.tm_year = self.year - 1900;
            tm.tm_mon = self.month - 1;
            tm.tm_mday = self.day;
            tm.tm_hour = self.hour;
            tm.tm_min = self.min;
            tm.tm_sec = self.sec;
            // Let the system decide whether daylight saving time applied then.
            tm.tm_isdst = -1;
            libc::mktime(&mut tm) as i64
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Backups {
    /// When each backup was made, oldest first. Empty: there is none yet.
    Dates(Vec<i64>),
    /// macOS only tells a program with Full Disk Access.
    NeedsAccess,
    /// tmutil did not say; with what it said instead.
    Unknown(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prefs {
    /// Automatic backups. None: the preferences do not say.
    pub auto: Option<bool>,
    /// The paths the user excluded in Time Machine's settings.
    pub skip: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimeMachine {
    /// None: tmutil did not answer. Empty: Time Machine is not set up.
    pub destinations: Option<Vec<Destination>>,
    pub status: Option<Status>,
    pub backups: Backups,
    /// When each local snapshot of / was made, oldest first.
    pub snapshots: Option<Vec<i64>>,
    /// None: the preferences could not be read.
    pub prefs: Option<Prefs>,
}

impl TimeMachine {
    pub fn configured(&self) -> bool {
        self.destinations.as_ref().is_some_and(|d| !d.is_empty())
    }

    /// When the newest backup was made, if that is known.
    pub fn latest(&self) -> Option<i64> {
        match &self.backups {
            Backups::Dates(dates) if self.configured() => dates.iter().copied().max(),
            _ => None,
        }
    }

    pub fn running(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.running)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Good,
    Busy,
    Warning,
    Alarm,
}

/// The state of Time Machine in one line.
pub fn headline(tm: &TimeMachine, now: i64) -> (Level, String) {
    if let Some(status) = tm.status.as_ref().filter(|s| s.running) {
        let text = match (status.percent, &status.phase) {
            (Some(p), _) => format!("A backup is running: {p:.0} %"),
            (None, Some(phase)) => format!("A backup is running: {}", phase_words(phase)),
            (None, None) => "A backup is running".to_string(),
        };
        return (Level::Busy, text);
    }
    let Some(destinations) = &tm.destinations else {
        return (Level::Warning, "Time Machine could not be read".to_string());
    };
    if destinations.is_empty() {
        return (Level::Alarm, "Time Machine is not set up".to_string());
    }
    match (&tm.backups, tm.latest()) {
        (_, Some(at)) => {
            let age = (now - at).max(0);
            if age < STALE {
                // With several destinations tmutil does not say which one got the last backup.
                let to = match destinations.as_slice() {
                    [one] if !one.name.is_empty() => format!(" to {}", one.name),
                    _ => String::new(),
                };
                (Level::Good, format!("Last backup {} ago{to}", span(age)))
            } else {
                let level = if age >= ALARM {
                    Level::Alarm
                } else {
                    Level::Warning
                };
                (level, format!("No backup for {}", span(age)))
            }
        }
        (Backups::NeedsAccess, _) => (
            Level::Warning,
            "Time Machine is set up; when it last ran is hidden without Full Disk Access"
                .to_string(),
        ),
        (Backups::Dates(_), _) => (
            Level::Alarm,
            "Time Machine is set up but has not made a backup yet".to_string(),
        ),
        (Backups::Unknown(_), _) => (
            Level::Warning,
            "Time Machine is set up, but its backups could not be read".to_string(),
        ),
    }
}

/// "CamelCase" phases as words: "ThinningPostBackup" → "thinning post backup".
fn phase_words(phase: &str) -> String {
    let mut out = String::new();
    for c in phase.chars() {
        if c.is_uppercase() && !out.is_empty() {
            out.push(' ');
        }
        out.extend(c.to_lowercase());
    }
    out
}

/// "3 hours", "12 days": a length of time in words.
pub fn span(secs: i64) -> String {
    let plural = |n: i64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    match secs.max(0) {
        0..60 => "less than a minute".to_string(),
        s @ 60..3600 => plural(s / 60, "minute"),
        s @ 3600..DAY => plural(s / 3600, "hour"),
        s => plural(s / DAY, "day"),
    }
}

// MARK: parsing

/// `tmutil destinationinfo`. Empty: no destination is configured. None: not that output.
pub fn parse_destinations(text: &str) -> Option<Vec<Destination>> {
    if text.contains("No destinations configured") {
        return Some(Vec::new());
    }
    let mut out: Vec<Destination> = Vec::new();
    let mut open = false;
    for line in text.lines() {
        let line = line.trim_start_matches('>').trim();
        // A row of = signs stands above every destination.
        if line.len() > 3 && line.chars().all(|c| c == '=') {
            open = false;
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if !matches!(key, "Name" | "Kind" | "Mount Point" | "URL" | "ID") {
            continue;
        }
        if !open {
            out.push(Destination::default());
            open = true;
        }
        let d = out.last_mut()?;
        match key {
            "Name" => d.name = value.to_string(),
            "Kind" => d.kind = value.to_string(),
            "Mount Point" => d.mount = Some(value.to_string()),
            "URL" => d.url = Some(strip_credentials(value)),
            _ => {}
        }
    }
    (!out.is_empty()).then_some(out)
}

/// `tmutil status`: a dictionary in the old property list notation.
pub fn parse_status(text: &str) -> Option<Status> {
    let mut running = None;
    let mut phase = None;
    let mut percent = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().trim_matches('"');
        let value = value.trim().trim_end_matches(';').trim().trim_matches('"');
        match key {
            "Running" => running = Some(value == "1"),
            "BackupPhase" => phase = Some(value.to_string()),
            // A fraction; -1 while there is nothing to measure. Newer systems repeat it
            // inside a Progress dictionary: the first real one counts.
            "Percent" if percent.is_none() => {
                percent = value
                    .parse::<f32>()
                    .ok()
                    .filter(|p| (0.0..=1.0).contains(p))
                    .map(|p| p * 100.0);
            }
            _ => {}
        }
    }
    Some(Status {
        running: running?,
        phase,
        percent,
    })
}

/// The last `YYYY-MM-DD-HHMMSS` in a line: the name Time Machine gives a backup or snapshot.
pub fn find_stamp(line: &str) -> Option<Stamp> {
    let bytes = line.as_bytes();
    const SHAPE: &[u8] = b"dddd-dd-dd-dddddd";
    let fits = |at: usize| {
        SHAPE.iter().enumerate().all(|(i, shape)| match shape {
            b'd' => bytes[at + i].is_ascii_digit(),
            _ => bytes[at + i] == b'-',
        })
    };
    let at = (0..=bytes.len().checked_sub(SHAPE.len())?)
        .rev()
        .find(|&at| fits(at))?;
    let num = |from: usize, len: usize| line[at + from..at + from + len].parse::<i32>().ok();
    let stamp = Stamp {
        year: num(0, 4)?,
        month: num(5, 2)?,
        day: num(8, 2)?,
        hour: num(11, 2)?,
        min: num(13, 2)?,
        sec: num(15, 2)?,
    };
    let real = (1..=12).contains(&stamp.month)
        && (1..=31).contains(&stamp.day)
        && stamp.hour < 24
        && stamp.min < 60
        && stamp.sec < 61;
    real.then_some(stamp)
}

/// `tmutil listbackups` and `tmutil latestbackup`: one backup per line, oldest first.
pub fn parse_backups(text: &str) -> Vec<Stamp> {
    let mut out: Vec<Stamp> = text.lines().filter_map(find_stamp).collect();
    out.sort();
    out.dedup();
    out
}

/// `tmutil listlocalsnapshots /`: `com.apple.TimeMachine.2024-05-01-101500.local` per line.
pub fn parse_snapshots(text: &str) -> Vec<Stamp> {
    let mut out: Vec<Stamp> = text
        .lines()
        .filter(|l| l.contains("com.apple.TimeMachine."))
        .filter_map(find_stamp)
        .collect();
    out.sort();
    out
}

/// Whether tmutil refused because the program asking has no Full Disk Access.
pub fn needs_full_disk_access(text: &str) -> bool {
    text.contains("Full Disk Access")
}

fn backups_from(outputs: &[Option<run::Output>]) -> Backups {
    let mut stamps = Vec::new();
    let mut said = String::new();
    let mut answered = false;
    for out in outputs.iter().flatten() {
        if needs_full_disk_access(&out.text()) {
            return Backups::NeedsAccess;
        }
        if out.ok {
            answered = true;
            stamps.extend(parse_backups(&out.stdout));
        } else if said.is_empty() {
            said = out.text().trim().lines().next().unwrap_or("").to_string();
        }
    }
    if !answered {
        return Backups::Unknown(said);
    }
    stamps.sort();
    stamps.dedup();
    Backups::Dates(stamps.into_iter().map(Stamp::epoch).collect())
}

/// `defaults read /Library/Preferences/com.apple.TimeMachine`.
pub fn parse_prefs(text: &str) -> Prefs {
    let mut prefs = Prefs::default();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().trim_matches('"');
        let value = value.trim();
        match key {
            "AutoBackup" => prefs.auto = Some(value.trim_end_matches(';').trim() == "1"),
            "SkipPaths" | "ExcludeByPath" if value.starts_with('(') && !value.contains(')') => {
                for item in lines.by_ref() {
                    let item = item.trim();
                    if item.starts_with(')') {
                        break;
                    }
                    let item = item.trim_end_matches(',');
                    let item = item
                        .strip_prefix('"')
                        .and_then(|i| i.strip_suffix('"'))
                        .map_or_else(|| item.to_string(), |i| i.replace("\\\"", "\""));
                    if !item.is_empty() {
                        prefs.skip.push(item);
                    }
                }
            }
            _ => {}
        }
    }
    prefs
}

/// `tmutil isexcluded <path>…`: `[Included]  /path` per line. None: tmutil could not tell.
pub fn parse_isexcluded(text: &str) -> Vec<(PathBuf, Option<bool>)> {
    text.lines()
        .filter_map(|line| {
            let (tag, path) = line.strip_prefix('[')?.split_once(']')?;
            let excluded = match tag {
                "Excluded" => Some(true),
                "Included" => Some(false),
                _ => None,
            };
            Some((PathBuf::from(path.trim()), excluded))
        })
        .collect()
}

// MARK: asking the system

fn tmutil(args: &[&str]) -> Option<run::Output> {
    run::output(Command::new(TMUTIL).args(args), LIMIT)
}

/// `tmutil status` alone, for the line that follows a running backup.
pub fn status() -> Option<Status> {
    parse_status(&tmutil(&["status"])?.stdout)
}

/// Everything about Time Machine, each question on its own thread. Only reads.
pub fn read() -> TimeMachine {
    std::thread::scope(|s| {
        let destinations = s.spawn(|| tmutil(&["destinationinfo"]));
        let status = s.spawn(status);
        let latest = s.spawn(|| tmutil(&["latestbackup"]));
        let list = s.spawn(|| tmutil(&["listbackups"]));
        let snapshots = s.spawn(|| tmutil(&["listlocalsnapshots", "/"]));
        let prefs = s.spawn(|| {
            run::output(
                Command::new("/usr/bin/defaults")
                    .args(["read", "/Library/Preferences/com.apple.TimeMachine"]),
                LIMIT,
            )
        });
        let get = |out: Option<run::Output>| out.filter(|o| o.ok);
        TimeMachine {
            destinations: destinations
                .join()
                .ok()
                .flatten()
                .and_then(|o| parse_destinations(&o.text())),
            status: status.join().ok().flatten(),
            backups: backups_from(&[latest.join().ok().flatten(), list.join().ok().flatten()]),
            snapshots: get(snapshots.join().ok().flatten()).map(|o| {
                parse_snapshots(&o.stdout)
                    .into_iter()
                    .map(Stamp::epoch)
                    .collect()
            }),
            prefs: get(prefs.join().ok().flatten()).map(|o| parse_prefs(&o.stdout)),
        }
    })
}

/// Whether Time Machine leaves each of these folders out. Works without Full Disk Access.
pub fn excluded(paths: &[PathBuf]) -> HashMap<PathBuf, Option<bool>> {
    let mut out = HashMap::new();
    // In batches: one tmutil per folder would take seconds for a few hundred of them.
    for batch in paths.chunks(40) {
        let Some(answer) = run::output(Command::new(TMUTIL).arg("isexcluded").args(batch), LIMIT)
        else {
            continue;
        };
        out.extend(parse_isexcluded(&answer.stdout));
    }
    out
}

fn has_exclude_attr(path: &Path) -> bool {
    let (Ok(path), Ok(name)) = (
        CString::new(path.as_os_str().as_bytes()),
        CString::new(EXCLUDE_ATTR),
    ) else {
        return false;
    };
    // SAFETY: both strings are NUL-terminated, and a null buffer of size 0 only asks whether
    // the attribute is there.
    unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0, 0, 0) >= 0 }
}

/// Which rule leaves this folder out of Time Machine, as far as it can be seen.
pub fn exclusion_evidence(path: &Path, prefs: Option<&Prefs>, home: &Path) -> String {
    let listed = prefs.and_then(|prefs| listed_exclusion(path, &prefs.skip, home));
    if let Some(rule) = listed {
        return format!("Listed in Time Machine's exclusions: {rule}");
    }
    if let Some(marked) = path.ancestors().find(|p| has_exclude_attr(p)) {
        return format!(
            "{} is marked as not to be backed up (a program or tmutil set that on it)",
            marked.display()
        );
    }
    "tmutil reports it as excluded; the rule is one of macOS's own or not readable by Spare"
        .to_string()
}

/// The entry of the user's exclusion list that covers `path`.
pub fn listed_exclusion(path: &Path, skip: &[String], home: &Path) -> Option<String> {
    skip.iter()
        .find(|rule| {
            let rule = match rule.strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None => PathBuf::from(rule),
            };
            path.starts_with(rule)
        })
        .cloned()
}

/// Asks Time Machine to back up now, as the menu bar item does. The one thing Spare does
/// that is not reading; only called from the confirmation dialog.
pub fn start_backup() -> Result<(), String> {
    match tmutil(&["startbackup", "--auto"]) {
        Some(out) if out.ok => Ok(()),
        Some(out) => Err(out
            .text()
            .trim()
            .lines()
            .next()
            .unwrap_or("tmutil refused")
            .to_string()),
        None => Err("tmutil did not answer".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str = "\
====================================================
Name          : Backup Disk
Kind          : Local
Mount Point   : /Volumes/Backup Disk
ID            : 0A1B2C3D-0000-1111-2222-333344445555
";

    const SEVERAL: &str = "\
> ==================================================
Name          : Backup Disk
Kind          : Local
Mount Point   : /Volumes/Backup Disk
ID            : 0A1B2C3D-0000-1111-2222-333344445555
====================================================
Name          : Attic
Kind          : Network
URL           : smb://ann:hunter2@nas.local/Attic
ID            : 5E6F7A8B-0000-1111-2222-333344445555
";

    const IDLE: &str = "\
Backup session status:
{
    ClientID = \"com.apple.backupd\";
    Percent = \"-1\";
    Running = 0;
}
";

    const RUNNING: &str = "\
Backup session status:
{
    BackupPhase = Copying;
    ClientID = \"com.apple.backupd\";
    DateOfStateChange = \"2024-05-01 08:15:02 +0000\";
    DestinationID = \"0A1B2C3D-0000-1111-2222-333344445555\";
    DestinationMountPoint = \"/Volumes/Backup Disk\";
    Progress =     {
        Percent = \"0.4212\";
        TimeRemaining = 1234;
        \"_raw_Percent\" = \"0.4212\";
        bytes = 123456789;
        files = 4321;
        totalBytes = 293456789;
        totalFiles = 10321;
    };
    Running = 1;
    Stopping = 0;
}
";

    const LIST: &str = "\
/Volumes/.timemachine/0A1B2C3D-0000-1111-2222-333344445555/2024-04-29-031502.backup/2024-04-29-031502.backup
/Volumes/.timemachine/0A1B2C3D-0000-1111-2222-333344445555/2024-05-01-101500.backup/2024-05-01-101500.backup
/Volumes/Backup Disk/Backups.backupdb/Mac/2023-12-31-235959
";

    const SNAPSHOTS: &str = "\
Snapshots for disk /:
com.apple.TimeMachine.2024-05-01-101500.local
com.apple.TimeMachine.2024-05-01-091400.local
com.apple.os.update-0123456789ABCDEF
";

    /// What tmutil prints when the program asking has no Full Disk Access.
    const NO_ACCESS: &str = "\
tmutil: listbackups requires Full Disk Access privileges.
To allow this operation, select Full Disk Access in the Privacy
tab of the Security & Privacy preference pane, and add Terminal
to the list of applications which are allowed Full Disk Access.
";

    fn stamp(text: &str) -> Stamp {
        find_stamp(text).unwrap()
    }

    fn machine(destinations: &str, backups: Backups) -> TimeMachine {
        TimeMachine {
            destinations: parse_destinations(destinations),
            status: parse_status(IDLE),
            backups,
            snapshots: Some(Vec::new()),
            prefs: None,
        }
    }

    #[test]
    fn one_destination() {
        let d = parse_destinations(ONE).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(
            (d[0].name.as_str(), d[0].kind.as_str()),
            ("Backup Disk", "Local")
        );
        assert_eq!(d[0].mount.as_deref(), Some("/Volumes/Backup Disk"));
        assert_eq!(d[0].url, None);
    }

    #[test]
    fn several_destinations_and_no_password_from_a_url() {
        let d = parse_destinations(SEVERAL).unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(
            (d[1].name.as_str(), d[1].kind.as_str()),
            ("Attic", "Network")
        );
        assert_eq!(d[1].mount, None);
        assert_eq!(d[1].url.as_deref(), Some("smb://nas.local/Attic"));
    }

    #[test]
    fn no_destination_is_not_the_same_as_no_answer() {
        assert_eq!(
            parse_destinations("tmutil: No destinations configured.\n"),
            Some(vec![])
        );
        assert_eq!(parse_destinations(""), None);
        assert_eq!(
            parse_destinations("tmutil: something else went wrong"),
            None
        );
    }

    #[test]
    fn status_idle_and_running() {
        let idle = parse_status(IDLE).unwrap();
        assert_eq!(
            (idle.running, idle.percent, idle.phase),
            (false, None, None)
        );
        let busy = parse_status(RUNNING).unwrap();
        assert!(busy.running);
        assert_eq!(busy.phase.as_deref(), Some("Copying"));
        assert!((busy.percent.unwrap() - 42.12).abs() < 0.01);
        assert_eq!(parse_status("nothing of the kind"), None);
    }

    #[test]
    fn backups_are_read_from_either_naming_and_sorted() {
        let b = parse_backups(LIST);
        assert_eq!(b.len(), 3);
        assert_eq!(
            (b[0].year, b[0].month, b[0].day, b[0].sec),
            (2023, 12, 31, 59)
        );
        assert_eq!(b[2], stamp("2024-05-01-101500"));
        assert!(parse_backups("No machine directory found for host.\n").is_empty());
    }

    #[test]
    fn stamps() {
        let s = stamp("/x/2024-05-01-101500.backup");
        assert_eq!(
            (s.year, s.month, s.day, s.hour, s.min, s.sec),
            (2024, 5, 1, 10, 15, 0)
        );
        assert_eq!(find_stamp("2024-13-01-101500"), None);
        assert_eq!(find_stamp("short"), None);
        assert_eq!(find_stamp(""), None);
        // Local time: within a day of the same reading in UTC, wherever the test runs.
        let utc = 1_714_558_500;
        assert!((s.epoch() - utc).abs() <= DAY);
        assert!(stamp("2024-05-01-101501").epoch() - s.epoch() == 1);
    }

    #[test]
    fn local_snapshots_only_those_of_time_machine() {
        let s = parse_snapshots(SNAPSHOTS);
        assert_eq!(s, [stamp("2024-05-01-091400"), stamp("2024-05-01-101500")]);
        assert!(parse_snapshots("Snapshots for disk /:\n").is_empty());
    }

    #[test]
    fn the_full_disk_access_refusal_is_recognised() {
        assert!(needs_full_disk_access(NO_ACCESS));
        assert!(!needs_full_disk_access(LIST));
        let refused = run::Output {
            ok: false,
            stdout: String::new(),
            stderr: NO_ACCESS.to_string(),
        };
        assert_eq!(backups_from(&[Some(refused), None]), Backups::NeedsAccess);
    }

    #[test]
    fn backups_known_empty_or_unknown() {
        let said = |ok: bool, stdout: &str| {
            Some(run::Output {
                ok,
                stdout: stdout.to_string(),
                stderr: String::new(),
            })
        };
        let Backups::Dates(dates) = backups_from(&[said(true, LIST), said(true, LIST)]) else {
            panic!("dates expected");
        };
        assert_eq!(dates.len(), 3);
        assert!(dates.is_sorted());
        assert_eq!(backups_from(&[said(true, "")]), Backups::Dates(vec![]));
        assert_eq!(
            backups_from(&[said(false, "No machine directory found for host.\n"), None]),
            Backups::Unknown("No machine directory found for host.".to_string())
        );
        assert_eq!(backups_from(&[None, None]), Backups::Unknown(String::new()));
    }

    #[test]
    fn preferences() {
        let text = "{\n    AutoBackup = 1;\n    ExcludeByPath =     (\n    );\n    SkipPaths =     (\n        \"/Users/ann/Virtual Machines\",\n        \"~/Scratch\",\n        /opt/big\n    );\n    PreferencesVersion = 6;\n}\n";
        let p = parse_prefs(text);
        assert_eq!(p.auto, Some(true));
        assert_eq!(
            p.skip,
            ["/Users/ann/Virtual Machines", "~/Scratch", "/opt/big"]
        );
        let bare = parse_prefs("{\n    PreferencesVersion = 6;\n}\n");
        assert_eq!((bare.auto, bare.skip.len()), (None, 0));
        assert_eq!(parse_prefs("{\n    AutoBackup = 0;\n}\n").auto, Some(false));
    }

    #[test]
    fn the_exclusion_that_applies() {
        let home = Path::new("/Users/ann");
        let skip = [
            "/Users/ann/Virtual Machines".to_string(),
            "~/Scratch".to_string(),
        ];
        assert_eq!(
            listed_exclusion(Path::new("/Users/ann/Scratch/deep/er"), &skip, home).as_deref(),
            Some("~/Scratch")
        );
        // A path that only starts with the same letters is another folder.
        assert_eq!(
            listed_exclusion(Path::new("/Users/ann/Scratchpad"), &skip, home),
            None
        );
    }

    #[test]
    fn isexcluded_lines() {
        let text = "[Included]  /Users/ann/Documents\n[Excluded]  /Users/ann/My Stuff\n[UNKNOWN]   /nowhere\nnoise\n";
        assert_eq!(
            parse_isexcluded(text),
            [
                (PathBuf::from("/Users/ann/Documents"), Some(false)),
                (PathBuf::from("/Users/ann/My Stuff"), Some(true)),
                (PathBuf::from("/nowhere"), None),
            ]
        );
    }

    #[test]
    fn the_headline_says_it_in_words() {
        let now = 2_000_000_000;
        let at = |age: i64| Backups::Dates(vec![now - 40 * DAY, now - age]);
        let line = |tm: &TimeMachine| headline(tm, now);
        assert_eq!(
            line(&machine(ONE, at(3 * 3600))),
            (
                Level::Good,
                "Last backup 3 hours ago to Backup Disk".to_string()
            )
        );
        // Two destinations: which one got it is not known, so it is not said.
        assert_eq!(
            line(&machine(SEVERAL, at(3600))),
            (Level::Good, "Last backup 1 hour ago".to_string())
        );
        assert_eq!(
            line(&machine(ONE, at(3 * DAY))),
            (Level::Warning, "No backup for 3 days".to_string())
        );
        assert_eq!(
            line(&machine(ONE, at(12 * DAY))),
            (Level::Alarm, "No backup for 12 days".to_string())
        );
        assert_eq!(
            line(&machine("tmutil: No destinations configured.", at(3600))),
            (Level::Alarm, "Time Machine is not set up".to_string())
        );
        assert_eq!(line(&machine("", at(3600))).0, Level::Warning);
        assert_eq!(line(&machine(ONE, Backups::NeedsAccess)).0, Level::Warning);
        assert_eq!(line(&machine(ONE, Backups::Dates(vec![]))).0, Level::Alarm);
        assert_eq!(
            line(&machine(ONE, Backups::Unknown(String::new()))).0,
            Level::Warning
        );
        let mut busy = machine(ONE, at(12 * DAY));
        busy.status = parse_status(RUNNING);
        assert_eq!(
            line(&busy),
            (Level::Busy, "A backup is running: 42 %".to_string())
        );
        busy.status.as_mut().unwrap().percent = None;
        assert_eq!(line(&busy).1, "A backup is running: copying");
    }

    #[test]
    fn a_backup_only_counts_with_a_destination() {
        let tm = machine(
            "tmutil: No destinations configured.",
            Backups::Dates(vec![5]),
        );
        assert_eq!(tm.latest(), None);
        assert!(!tm.configured() && !tm.running());
    }

    #[test]
    fn spans_and_phases() {
        assert_eq!(span(30), "less than a minute");
        assert_eq!(span(60), "1 minute");
        assert_eq!(span(7200), "2 hours");
        assert_eq!(span(12 * DAY + 5), "12 days");
        assert_eq!(phase_words("ThinningPostBackup"), "thinning post backup");
    }

    /// Whatever state this Mac is in: every question returns and is parsed without a panic.
    #[test]
    fn reading_this_mac_returns() {
        let tm = read();
        let (_, line) = headline(&tm, 2_000_000_000);
        assert!(!line.is_empty());
        if let Some(snapshots) = &tm.snapshots {
            assert!(snapshots.is_sorted());
        }
        if tm.destinations.as_ref().is_some_and(Vec::is_empty) {
            assert_eq!(tm.latest(), None);
        }
    }

    #[test]
    fn exclusion_of_real_folders_returns() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let asked = [home.clone(), PathBuf::from("/no/such/folder")];
        let answer = excluded(&asked);
        // tmutil is on every Mac and answers for a folder that exists.
        assert!(answer.get(&home).is_some_and(Option::is_some));
        assert_eq!(answer.get(&asked[1]).copied().flatten(), None);
        assert!(!exclusion_evidence(&home, None, &home).is_empty());
        assert!(!has_exclude_attr(Path::new("/no/such/folder")));
    }
}
