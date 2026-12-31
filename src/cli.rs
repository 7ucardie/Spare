//! `spare-cli`: if this disk died now, what would be lost, on the command line. The state of Time
//! Machine and a verdict per folder, as a table or JSON. It only reads: it never starts a backup.

use crate::folders::{self, Checked, Folder, Git, Level, Verdict};
use crate::scan::{self, Msg};
use crate::tm::{self, TimeMachine};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const HELP: &str = "\
spare-cli: if this disk died now, what would be lost

Usage: spare-cli [options] [search]

Without an option it shows the state of Time Machine and, for your work folders and the git
repositories in them, whether the work exists anywhere else: a backup, a synced cloud folder,
a git remote. A search keeps the folders whose path contains it.

  --at-risk        only folders that are not safe
  -n, --top N      how many rows (default 0: all)
  --json           JSON instead of a table
  -h, --help       this help
  -V, --version    the version

It only reads: it never starts a backup or changes what Time Machine includes.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opts {
    pub search: Option<String>,
    pub at_risk: bool,
    /// 0 is every row.
    pub top: usize,
    pub json: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    Run(Opts),
    Help,
    Version,
}

pub fn parse(args: &[String]) -> Result<Parsed, String> {
    let mut o = Opts {
        search: None,
        at_risk: false,
        top: 0,
        json: false,
    };
    let mut it = args.iter();
    let mut only_search = false;
    while let Some(a) = it.next() {
        if only_search || !a.starts_with('-') || a == "-" {
            if o.search.replace(a.clone()).is_some() {
                return Err("give one search".into());
            }
            continue;
        }
        match a.as_str() {
            "--" => only_search = true,
            "-h" | "--help" => return Ok(Parsed::Help),
            "-V" | "--version" => return Ok(Parsed::Version),
            "--at-risk" => o.at_risk = true,
            "--json" => o.json = true,
            "-n" | "--top" => {
                let v = it.next().ok_or(format!("{a} needs a number"))?;
                o.top = v
                    .parse()
                    .map_err(|_| format!("{a} needs a number, not {v:?}"))?;
            }
            _ => return Err(format!("unknown option {a}")),
        }
    }
    Ok(Parsed::Run(o))
}

pub fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match parse(&args) {
        Ok(Parsed::Run(o)) => o,
        Ok(Parsed::Help) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Ok(Parsed::Version) => {
            println!("spare-cli {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("spare-cli: {e}\nTry spare-cli --help.");
            return ExitCode::from(2);
        }
    };
    match run(&opts) {
        Ok(out) => {
            // A closed pipe (`| head`) is not an error worth a message.
            let _ = std::io::stdout().lock().write_all(out.as_bytes());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("spare-cli: {e}");
            ExitCode::FAILURE
        }
    }
}

/// What the command line prints for these arguments, for a host that serves it from its own
/// process: the Patina suite's MCP server. Help and version are for a terminal and are refused.
pub fn output(args: &[String]) -> Result<String, String> {
    match parse(args)? {
        Parsed::Run(opts) => run(&opts),
        Parsed::Help | Parsed::Version => Err("help and version are for the terminal".into()),
    }
}

/// What one gathering found: the same messages the window receives, applied the same way.
#[derive(Default)]
pub struct Gathered {
    pub tm: Option<TimeMachine>,
    pub tools: Vec<&'static str>,
    pub folders: Vec<Folder>,
}

impl Gathered {
    pub fn apply(&mut self, msg: Msg) {
        match msg {
            Msg::TimeMachine(tm) => self.tm = Some(*tm),
            Msg::Tools(tools) => self.tools = tools,
            Msg::Folders(found) => self.folders = found,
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
            Msg::Size(..) | Msg::Done => {}
        }
    }
}

fn run(opts: &Opts) -> Result<String, String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("no home folder")?;
    let roots = folders::load_roots(&folders::settings_file(&home));
    let mut g = Gathered::default();
    for msg in scan::spawn(home.clone(), roots, || {}) {
        let done = matches!(msg, Msg::Done);
        g.apply(msg);
        if done {
            break;
        }
    }
    let now = now();
    Ok(if opts.json {
        json(&g, opts, now)
    } else {
        text(&g, opts, now, &home)
    })
}

/// The folders with their verdicts, at risk first, as asked.
pub fn rows<'a>(g: &'a Gathered, o: &Opts, now: i64) -> Vec<(&'a Folder, Option<Verdict>)> {
    let needle = o.search.as_deref().map(str::to_lowercase);
    let mut rows: Vec<(&Folder, Option<Verdict>)> = g
        .folders
        .iter()
        .map(|f| (f, folders::judge(f, g.tm.as_ref(), now)))
        .filter(|(_, v)| !o.at_risk || v.as_ref().is_none_or(|v| v.level != Level::Safe))
        .filter(|(f, _)| {
            needle
                .as_deref()
                .is_none_or(|n| f.path.to_string_lossy().to_lowercase().contains(n))
        })
        .collect();
    rows.sort_by(|a, b| {
        let level = |v: &Option<Verdict>| v.as_ref().map_or(Level::Partly, |v| v.level);
        level(&a.1).cmp(&level(&b.1)).then(a.0.path.cmp(&b.0.path))
    });
    if o.top > 0 {
        rows.truncate(o.top);
    }
    rows
}

fn tm_level(l: tm::Level) -> &'static str {
    match l {
        tm::Level::Good => "good",
        tm::Level::Busy => "busy",
        tm::Level::Warning => "warning",
        tm::Level::Alarm => "alarm",
    }
}

fn excluded_text(f: &Folder) -> &'static str {
    match f.excluded {
        Checked::Known(true) => "Excluded",
        Checked::Known(false) => "Included",
        _ => "?",
    }
}

fn git_text(f: &Folder) -> String {
    match &f.git {
        Git::NotARepo => String::new(),
        Git::Pending | Git::Missing => "?".into(),
        Git::Facts(facts) if facts.remotes.is_empty() => "No remote".into(),
        Git::Facts(facts) => match facts.only_here() {
            s if s.is_empty() => "Pushed".into(),
            s => s,
        },
    }
}

fn short(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

pub fn text(g: &Gathered, o: &Opts, now: i64, home: &Path) -> String {
    let mut out = match &g.tm {
        Some(tm) => format!("Time Machine: {}\n", tm::headline(tm, now).1),
        None => "Time Machine: could not be read\n".into(),
    };
    if !g.tools.is_empty() {
        out.push_str(&format!(
            "Other backup tools on this Mac: {}\n",
            g.tools.join(", ")
        ));
    }
    let rows = rows(g, o, now);
    if rows.is_empty() {
        out.push_str("No folders.\n");
        return out;
    }
    let body: Vec<Vec<String>> = rows
        .iter()
        .map(|(f, v)| {
            vec![
                short(&f.path, home),
                v.as_ref()
                    .map_or("?".into(), |v| v.level.label().to_string()),
                v.as_ref().map_or(String::new(), |v| v.why.clone()),
                excluded_text(f).into(),
                f.cloud.unwrap_or("").into(),
                git_text(f),
            ]
        })
        .collect();
    out.push_str(&table(
        &["FOLDER", "VERDICT", "WHY", "TIME MACHINE", "CLOUD", "GIT"],
        &body,
    ));
    out
}

pub fn json(g: &Gathered, o: &Opts, now: i64) -> String {
    let tm = match &g.tm {
        None => "null".to_string(),
        Some(tm) => {
            let (level, headline) = tm::headline(tm, now);
            let dests: Vec<String> = tm
                .destinations
                .iter()
                .flatten()
                .map(|d| {
                    format!(
                        "{{\"name\":{},\"kind\":{}}}",
                        json_str(&d.name),
                        json_str(&d.kind)
                    )
                })
                .collect();
            format!(
                "{{\"headline\":{},\"level\":\"{}\",\"configured\":{},\"running\":{},\"latest\":{},\"destinations\":[{}]}}",
                json_str(&headline),
                tm_level(level),
                tm.configured(),
                tm.running(),
                tm.latest().map_or("null".into(), |t| t.to_string()),
                dests.join(",")
            )
        }
    };
    let tools: Vec<String> = g.tools.iter().map(|t| json_str(t)).collect();
    let folders: Vec<String> = rows(g, o, now)
        .iter()
        .map(|(f, v)| {
            let git = match &f.git {
                Git::Facts(facts) => {
                    let remotes: Vec<String> = facts
                        .remotes
                        .iter()
                        .map(|r| format!("{{\"name\":{},\"url\":{}}}", json_str(&r.name), json_str(&r.url)))
                        .collect();
                    let n = |v: Option<u64>| v.map_or("null".into(), |v| v.to_string());
                    format!(
                        "{{\"remotes\":[{}],\"unpushed\":{},\"changed\":{},\"stashes\":{}}}",
                        remotes.join(","),
                        n(facts.unpushed),
                        n(facts.changed),
                        facts.stashes
                    )
                }
                _ => "null".into(),
            };
            format!(
                "{{\"path\":{},\"name\":{},\"verdict\":{},\"why\":{},\"repo\":{},\"cloud\":{},\"time_machine\":\"{}\",\"exclusion\":{},\"changed\":{},\"git\":{},\"caveat\":{}}}",
                json_str(&f.path.to_string_lossy()),
                json_str(&f.name),
                v.as_ref().map_or("null".into(), |v| json_str(v.level.label())),
                v.as_ref().map_or("null".into(), |v| json_str(&v.why)),
                f.repo,
                f.cloud.map_or("null".into(), json_str),
                excluded_text(f),
                f.exclusion.as_deref().map_or("null".into(), json_str),
                f.changed.map_or("null".into(), |t| t.to_string()),
                git,
                v.as_ref()
                    .map(|v| v.caveat())
                    .filter(|c| !c.is_empty())
                    .map_or("null".into(), json_str)
            )
        })
        .collect();
    format!(
        "{{\"time_machine\":{tm},\"tools\":[{}],\"folders\":[{}]}}\n",
        tools.join(","),
        folders.join(",")
    )
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Columns padded to the widest cell, left-aligned.
fn table(head: &[&str], rows: &[Vec<String>]) -> String {
    let mut width: Vec<usize> = head.iter().map(|h| h.chars().count()).collect();
    for row in rows {
        for (w, cell) in width.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let mut s = String::new();
        for (c, cell) in cells.iter().enumerate() {
            if c > 0 {
                s.push_str("  ");
            }
            s.push_str(cell);
            s.push_str(&" ".repeat(width[c] - cell.chars().count()));
        }
        s.truncate(s.trim_end().len());
        s.push('\n');
        s
    };
    let mut out = line(head.to_vec());
    for row in rows {
        out.push_str(&line(row.iter().map(String::as_str).collect()));
    }
    out
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::Size;
    use crate::git::{Facts, Remote};
    use crate::tm::{Backups, Destination};

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    fn opts(s: &str) -> Opts {
        match parse(&args(s)).unwrap() {
            Parsed::Run(o) => o,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn parses_options() {
        let o = opts("");
        assert!(!o.at_risk && !o.json && o.top == 0 && o.search.is_none());
        let o = opts("--at-risk --json -n 2 code");
        assert!(o.at_risk && o.json);
        assert_eq!((o.top, o.search.as_deref()), (2, Some("code")));
        assert_eq!(opts("-- --json").search.as_deref(), Some("--json"));
        for bad in ["a b", "-n", "-n x", "--backup-now"] {
            assert!(parse(&args(bad)).is_err(), "{bad}");
        }
        assert!(output(&args("--help")).is_err());
    }

    const NOW: i64 = 1_800_000_000;

    fn folder(path: &str, excluded: bool, cloud: Option<&'static str>, git: Git) -> Folder {
        Folder {
            path: PathBuf::from(path),
            name: path.rsplit('/').next().unwrap().into(),
            repo: !matches!(git, Git::NotARepo),
            cloud,
            changed: Some(NOW - 60),
            excluded: Checked::Known(excluded),
            exclusion: excluded.then(|| "in Time Machine's settings".to_string()),
            git,
            size: Size::Unmeasured,
        }
    }

    fn facts(remote: bool, unpushed: u64) -> Git {
        Git::Facts(Facts {
            remotes: if remote {
                vec![Remote {
                    name: "origin".into(),
                    url: "https://example.com/me/api.git".into(),
                }]
            } else {
                vec![]
            },
            unpushed: Some(unpushed),
            changed: Some(0),
            stashes: 0,
            branches: vec![],
        })
    }

    fn gathered() -> Gathered {
        Gathered {
            tm: Some(TimeMachine {
                destinations: Some(vec![Destination {
                    name: "Archive".into(),
                    kind: "Local".into(),
                    ..Destination::default()
                }]),
                status: None,
                backups: Backups::Dates(vec![NOW - 3 * 3600]),
                snapshots: None,
                prefs: None,
            }),
            tools: vec!["Arq"],
            folders: vec![
                folder(
                    "/Users/me/Documents",
                    false,
                    Some("iCloud Drive"),
                    Git::NotARepo,
                ),
                folder("/Users/me/code/api", false, None, facts(true, 0)),
                folder("/Users/me/code/shop", true, None, facts(true, 2)),
                folder("/Users/me/code/blog", true, None, facts(false, 0)),
            ],
        }
    }

    #[test]
    fn folders_at_risk_first() {
        let g = gathered();
        let names = |o: &Opts| -> Vec<String> {
            rows(&g, o, NOW)
                .iter()
                .map(|(f, _)| f.name.clone())
                .collect()
        };
        let all = names(&opts(""));
        assert_eq!(all.len(), 4);
        assert!(["shop", "blog"].contains(&all[0].as_str()), "{all:?}");
        assert!(["api", "Documents"].contains(&all[3].as_str()), "{all:?}");
        let risky = names(&opts("--at-risk"));
        assert!(!risky.contains(&"api".to_string()), "{risky:?}");
        assert!(risky.contains(&"shop".to_string()), "{risky:?}");
        assert_eq!(names(&opts("code/s")), ["shop"]);
        assert_eq!(names(&opts("-n 1")).len(), 1);
    }

    #[test]
    fn text_and_json() {
        let g = gathered();
        let o = opts("");
        let t = text(&g, &o, NOW, Path::new("/Users/me"));
        assert!(t.starts_with("Time Machine: "), "{t}");
        assert!(t.contains("Other backup tools on this Mac: Arq"), "{t}");
        assert!(t.contains("~/code/shop") && t.contains("2 commits"), "{t}");
        assert!(
            t.contains("No remote") && t.contains("Pushed") && t.contains("Excluded"),
            "{t}"
        );
        let j = json(&g, &o, NOW);
        assert!(j.starts_with("{\"time_machine\":{\"headline\":"), "{j}");
        assert!(
            j.contains("\"configured\":true") && j.contains("\"name\":\"Archive\""),
            "{j}"
        );
        assert!(j.contains("\"tools\":[\"Arq\"]"), "{j}");
        assert!(
            j.contains("\"url\":\"https://example.com/me/api.git\""),
            "{j}"
        );
        assert!(j.contains("\"time_machine\":\"Excluded\""), "{j}");
        let empty = Gathered::default();
        assert!(text(&empty, &o, NOW, Path::new("/")).ends_with("No folders.\n"));
        assert!(json(&empty, &o, NOW).starts_with("{\"time_machine\":null,"));
    }

    /// Reads this Mac: tmutil and git, both only reading.
    #[test]
    fn reads_this_mac() {
        let j = output(&args("--json -n 1")).unwrap();
        assert!(j.starts_with("{\"time_machine\":"), "{j}");
    }
}
