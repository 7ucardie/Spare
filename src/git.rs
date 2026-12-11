//! What of a git repository exists only on this disk: commits no remote has, changes not
//! committed, stashes. Asked of `git` with commands that only read and never use the network.

use crate::run;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

/// `git status` on a very large tree can take long; past this the answer is "unknown".
const LIMIT: Duration = Duration::from_secs(15);
/// Branches asked one by one for what they hold that no remote has.
const MAX_BRANCHES: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Remote {
    pub name: String,
    /// Without any credentials that were in it.
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub remotes: Vec<Remote>,
    /// Commits on a local branch that are on no remote, as of the last fetch or push.
    /// None: git did not answer.
    pub unpushed: Option<u64>,
    /// Files changed, added or untracked and not committed. None: git did not answer.
    pub changed: Option<u64>,
    pub stashes: u64,
    /// The branches holding those commits, with how many each.
    pub branches: Vec<(String, u64)>,
}

impl Facts {
    /// A remote has every commit and nothing is waiting to be committed.
    pub fn all_on_remote(&self) -> bool {
        !self.remotes.is_empty()
            && self.unpushed == Some(0)
            && self.changed == Some(0)
            && self.stashes == 0
    }

    /// "4 commits and 12 changed files": what is in the repository and nowhere else. Empty:
    /// nothing, or not known.
    pub fn only_here(&self) -> String {
        let plural = |n: u64, one: &str, many: &str| {
            (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { many }))
        };
        let parts: Vec<String> = [
            plural(self.unpushed.unwrap_or(0), "commit", "commits"),
            plural(self.changed.unwrap_or(0), "changed file", "changed files"),
            plural(self.stashes, "stash", "stashes"),
        ]
        .into_iter()
        .flatten()
        .collect();
        match parts.as_slice() {
            [] => String::new(),
            [one] => one.clone(),
            [first @ .., last] => format!("{} and {last}", first.join(", ")),
        }
    }
}

/// A url as it can be shown: `https://user:token@host/x` becomes `https://host/x`. Only the
/// user name of an ssh url stays, which is `git` and never a secret.
pub fn strip_credentials(url: &str) -> String {
    let url = url.trim();
    if let Some((scheme, rest)) = url.split_once("://") {
        let (authority, path) = match rest.find('/') {
            Some(at) => rest.split_at(at),
            None => (rest, ""),
        };
        let Some((user, host)) = authority.rsplit_once('@') else {
            return url.to_string();
        };
        let ssh = matches!(scheme, "ssh" | "git+ssh" | "ssh+git");
        return if ssh && !user.contains(':') {
            format!("{scheme}://{user}@{host}{path}")
        } else {
            format!("{scheme}://{host}{path}")
        };
    }
    // The short ssh form, `git@host:path`. A password in front of the @ is not valid there,
    // but if one was written it is not shown.
    match url.split_once('@') {
        Some((user, rest)) if user.contains(':') && !user.contains('/') => rest.to_string(),
        _ => url.to_string(),
    }
}

/// `git remote -v`: each remote once, with the url it fetches from.
pub fn parse_remotes(text: &str) -> Vec<Remote> {
    let mut out: Vec<Remote> = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(url)) = (parts.next(), parts.next()) else {
            continue;
        };
        if !out.iter().any(|r| r.name == name) {
            out.push(Remote {
                name: name.to_string(),
                url: strip_credentials(url),
            });
        }
    }
    out
}

/// `git rev-list --count`: one number.
pub fn parse_count(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

/// `git status --porcelain` and `git stash list`: one entry per line.
pub fn count_lines(text: &str) -> u64 {
    text.lines().filter(|l| !l.trim().is_empty()).count() as u64
}

/// The git to run, or None when there is none. /usr/bin/git without Apple's developer tools
/// is a stub that puts up an install dialog, so it is only used when they are there.
fn program() -> Option<&'static PathBuf> {
    static GIT: OnceLock<Option<PathBuf>> = OnceLock::new();
    GIT.get_or_init(|| {
        let tools = run::output(
            Command::new("/usr/bin/xcode-select").arg("-p"),
            Duration::from_secs(5),
        )
        .is_some_and(|o| o.ok && Path::new(o.stdout.trim()).is_dir());
        if tools {
            return Some(PathBuf::from("/usr/bin/git"));
        }
        ["/opt/homebrew/bin/git", "/usr/local/bin/git"]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
    })
    .as_ref()
}

pub fn available() -> bool {
    program().is_some()
}

fn git(repo: &Path, env: &[(&str, &str)], args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program()?);
    cmd.arg("-C")
        .arg(repo)
        // A repository's own config may name a program for git to run on every status.
        .args(["-c", "core.fsmonitor=false"])
        .args(args)
        // Reading must not write: without this, status refreshes the index on disk.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    for (key, value) in env {
        cmd.env(key, value);
    }
    run::output(&mut cmd, LIMIT)
        .filter(|o| o.ok)
        .map(|o| o.stdout)
}

/// Reads the repository at `repo`.
pub fn read(repo: &Path) -> Facts {
    read_with(repo, &[])
}

/// `env` is added to git's environment: the tests keep the user's own git config out.
pub fn read_with(repo: &Path, env: &[(&str, &str)]) -> Facts {
    let git = |args: &[&str]| git(repo, env, args);
    let remotes = git(&["remote", "-v"]).map(|t| parse_remotes(&t));
    let heads = git(&["for-each-ref", "--format=%(refname:short)", "refs/heads"]);
    let names: Vec<&str> = heads.iter().flat_map(|h| h.lines()).collect();
    // A repository without a commit has nothing to push; rev-list has nothing to count.
    let unpushed = match &heads {
        Some(_) if names.is_empty() => Some(0),
        Some(_) => git(&["rev-list", "--count", "--branches", "--not", "--remotes"])
            .and_then(|t| parse_count(&t)),
        None => None,
    };
    let mut branches = Vec::new();
    if unpushed.is_some_and(|n| n > 0) {
        for name in names.iter().take(MAX_BRANCHES) {
            let head = format!("refs/heads/{name}");
            let count = git(&["rev-list", "--count", &head, "--not", "--remotes"])
                .and_then(|t| parse_count(&t))
                .unwrap_or(0);
            if count > 0 {
                branches.push((name.to_string(), count));
            }
        }
    }
    Facts {
        remotes: remotes.unwrap_or_default(),
        unpushed,
        changed: git(&["status", "--porcelain"]).map(|t| count_lines(&t)),
        stashes: git(&["stash", "list"]).map_or(0, |t| count_lines(&t)),
        branches,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Nothing of the user's git config, and no system one either.
    pub(crate) const CLEAN: [(&str, &str); 3] = [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_SYSTEM", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
    ];

    /// A folder of its own under the system's temp dir, removed when dropped.
    pub(crate) struct Temp(pub PathBuf);

    impl Temp {
        pub(crate) fn new(tag: &str) -> Temp {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "spare-test-{tag}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            // Resolved: /var is a link to /private/var, and paths are compared.
            Temp(std::fs::canonicalize(dir).unwrap())
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Runs git for the set-up of a test: a fixed identity, no hooks, no signing.
    pub(crate) fn run_git(dir: &Path, args: &[&str]) {
        let mut cmd = Command::new(program().expect("the tests need git"));
        cmd.arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(["-c", "protocol.file.allow=always"])
            .args(args);
        for (key, value) in CLEAN {
            cmd.env(key, value);
        }
        let out = run::output(&mut cmd, Duration::from_secs(30)).expect("git runs");
        assert!(out.ok, "git {args:?}: {}", out.text());
    }

    pub(crate) fn commit(repo: &Path, file: &str) {
        std::fs::write(repo.join(file), file).unwrap();
        run_git(repo, &["add", "."]);
        run_git(repo, &["commit", "-q", "-m", file]);
    }

    #[test]
    fn credentials_never_survive() {
        let strip = strip_credentials;
        assert_eq!(
            strip("https://ann:ghp_secret@example.com/a/b.git"),
            "https://example.com/a/b.git"
        );
        assert_eq!(
            strip("https://ghp_secret@example.com/a/b.git"),
            "https://example.com/a/b.git"
        );
        assert_eq!(
            strip("https://x-access-token:s3cr3t@example.com"),
            "https://example.com"
        );
        assert_eq!(
            strip("https://example.com/a/b.git"),
            "https://example.com/a/b.git"
        );
        assert_eq!(
            strip("ssh://git@example.com:22/a/b.git"),
            "ssh://git@example.com:22/a/b.git"
        );
        assert_eq!(
            strip("ssh://ann:pw@example.com/a.git"),
            "ssh://example.com/a.git"
        );
        assert_eq!(strip("git@example.com:a/b.git"), "git@example.com:a/b.git");
        assert_eq!(strip("ann:pw@example.com:a/b.git"), "example.com:a/b.git");
        assert_eq!(strip("/local/path/with@sign"), "/local/path/with@sign");
        assert_eq!(strip("../bare.git"), "../bare.git");
        // An @ later in the path is not a user name.
        assert_eq!(
            strip("https://example.com/a@b/c"),
            "https://example.com/a@b/c"
        );
        assert_eq!(
            strip("smb://ann:pw@nas.local/share"),
            "smb://nas.local/share"
        );
    }

    #[test]
    fn remotes_once_each_and_stripped() {
        let text = "origin\thttps://ann:tok@example.com/a.git (fetch)\norigin\thttps://ann:tok@example.com/a.git (push)\nfork\tgit@example.com:b/a.git (fetch)\nfork\tgit@example.com:b/a.git (push)\n";
        let remotes = parse_remotes(text);
        assert_eq!(remotes.len(), 2);
        assert_eq!(remotes[0].url, "https://example.com/a.git");
        assert_eq!(
            (remotes[1].name.as_str(), remotes[1].url.as_str()),
            ("fork", "git@example.com:b/a.git")
        );
        assert!(parse_remotes("").is_empty());
    }

    #[test]
    fn counts() {
        assert_eq!(parse_count("12\n"), Some(12));
        assert_eq!(parse_count("fatal: not a git repository"), None);
        assert_eq!(count_lines(" M a.rs\n?? b.rs\n\n"), 2);
        assert_eq!(count_lines(""), 0);
    }

    #[test]
    fn what_exists_only_here_in_words() {
        let facts = |unpushed, changed, stashes| Facts {
            unpushed: Some(unpushed),
            changed: Some(changed),
            stashes,
            ..Facts::default()
        };
        assert_eq!(
            facts(4, 12, 0).only_here(),
            "4 commits and 12 changed files"
        );
        assert_eq!(
            facts(1, 1, 1).only_here(),
            "1 commit, 1 changed file and 1 stash"
        );
        assert_eq!(facts(0, 0, 2).only_here(), "2 stashes");
        assert_eq!(facts(0, 0, 0).only_here(), "");
    }

    #[test]
    fn a_repository_followed_from_nothing_to_pushed_to_ahead() {
        let temp = Temp::new("git");
        let (work, bare) = (temp.0.join("work"), temp.0.join("bare.git"));
        std::fs::create_dir_all(&work).unwrap();
        run_git(&temp.0, &["init", "-q", "work"]);
        let read = || read_with(&work, &CLEAN);

        // No commit, no remote.
        let empty = read();
        assert_eq!(
            (empty.remotes.len(), empty.unpushed, empty.changed),
            (0, Some(0), Some(0))
        );
        assert!(!empty.all_on_remote());

        // One commit and nowhere to push it.
        commit(&work, "a.txt");
        let alone = read();
        assert_eq!(
            (alone.remotes.len(), alone.unpushed, alone.changed),
            (0, Some(1), Some(0))
        );
        assert_eq!(alone.branches, [("main".to_string(), 1)]);

        // A remote that has everything.
        run_git(&temp.0, &["init", "-q", "--bare", "bare.git"]);
        run_git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        run_git(&work, &["push", "-q", "origin", "main"]);
        let pushed = read();
        assert_eq!(pushed.remotes.len(), 1);
        assert_eq!(pushed.remotes[0].name, "origin");
        assert_eq!(
            (pushed.unpushed, pushed.changed, pushed.stashes),
            (Some(0), Some(0), 0)
        );
        assert!(pushed.all_on_remote() && pushed.branches.is_empty());

        // One commit ahead, on main and on a second branch that shares it.
        commit(&work, "b.txt");
        run_git(&work, &["branch", "side"]);
        let ahead = read();
        assert_eq!(ahead.unpushed, Some(1));
        assert_eq!(
            ahead.branches,
            [("main".to_string(), 1), ("side".to_string(), 1)]
        );
        assert!(!ahead.all_on_remote());
        assert_eq!(ahead.only_here(), "1 commit");

        // A file changed, one new, and then both put in a stash.
        std::fs::write(work.join("a.txt"), "changed").unwrap();
        std::fs::write(work.join("new.txt"), "new").unwrap();
        assert_eq!(read().changed, Some(2));
        run_git(&work, &["stash", "-q", "--include-untracked"]);
        let stashed = read();
        assert_eq!((stashed.changed, stashed.stashes), (Some(0), 1));
        assert_eq!(stashed.only_here(), "1 commit and 1 stash");
    }

    #[test]
    fn reading_does_not_write_to_the_repository() {
        let temp = Temp::new("git-ro");
        run_git(&temp.0, &["init", "-q", "."]);
        commit(&temp.0, "a.txt");
        let index = temp.0.join(".git/index");
        let before = std::fs::metadata(&index).unwrap().modified().unwrap();
        // A newer file makes git want to refresh the index, which it must not do here.
        std::thread::sleep(Duration::from_millis(1100));
        std::fs::write(temp.0.join("a.txt"), "a.txt").unwrap();
        read_with(&temp.0, &CLEAN);
        assert_eq!(
            std::fs::metadata(&index).unwrap().modified().unwrap(),
            before
        );
    }

    #[test]
    fn a_folder_that_is_no_repository_is_all_unknown() {
        let temp = Temp::new("git-none");
        let facts = read_with(&temp.0, &CLEAN);
        assert_eq!(
            (facts.remotes.len(), facts.unpushed, facts.changed),
            (0, None, None)
        );
        assert!(!facts.all_on_remote());
        assert!(available());
    }
}
