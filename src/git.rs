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

/// The git dir holding the repo's shared config; `None` when the folder has no `.git`, or one that
/// cannot be read the way git reads it (so the repo is treated as unsafe rather than checked elsewhere).
fn gitdir(dir: &Path) -> Option<PathBuf> {
    let g = dot_git(dir)?;
    // Git takes the config from the dir `commondir` names, in a `.git` folder as much as in a worktree's.
    match std::fs::read(g.join("commondir")) {
        Ok(c) => Some(g.join(written_path(&c)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(g),
        Err(_) => None,
    }
}

/// The git dir this folder's own `.git` is, or names.
fn dot_git(dir: &Path) -> Option<PathBuf> {
    let dotgit = dir.join(".git");
    if dotgit.is_dir() {
        return Some(dotgit);
    }
    // Worktrees and submodules: `.git` is a file pointing at the real git dir, after exactly `gitdir: `.
    let s = std::fs::read(&dotgit).ok()?;
    Some(dir.join(written_path(s.strip_prefix(b"gitdir: ")?)?))
}

/// Whether `found`, the git dir git itself arrives at from `dir`, is the one whose config was checked.
/// Git passes over a `.git` it does not accept and takes the folder itself, or a parent, instead.
fn is_own_git_dir(dir: &Path, found: Option<String>) -> bool {
    let ours = dot_git(dir).and_then(|g| std::fs::canonicalize(g).ok());
    let theirs = found.and_then(|f| std::fs::canonicalize(f.trim_end_matches(['\n', '\r'])).ok());
    ours.is_some() && ours == theirs
}

/// A path as git reads it from a file: as bytes, trailing newlines gone, the rest as written.
fn written_path(bytes: &[u8]) -> Option<&str> {
    let end = bytes
        .iter()
        .rposition(|&b| b != b'\n' && b != b'\r')
        .map_or(0, |i| i + 1);
    std::str::from_utf8(&bytes[..end])
        .ok()
        .filter(|t| !t.is_empty())
}

/// Whether git may run on this repo: its shared config must be readable as UTF-8 (git accepts other
/// bytes in comments, so a lossy read could hide a filter) and must not run programs (see `config_runs_filters`).
fn repo_config_is_safe(dir: &Path) -> bool {
    gitdir(dir)
        .and_then(|g| std::fs::read(g.join("config")).ok())
        .and_then(|b| String::from_utf8(b).ok())
        .is_some_and(|c| !config_runs_filters(&c))
}

/// A repo config that defines a filter, includes another file that could, or turns on worktree
/// config (a `config.worktree` that git then reads). Such a config doesn't come with a clone, only
/// with a copied folder, and `git status` would run its filter's command.
/// Git accepts several section headers on one line, so every `[` is checked, not only line starts.
fn config_runs_filters(config: &str) -> bool {
    let lower = config.to_ascii_lowercase();
    lower.split('[').skip(1).any(|s| {
        let s = s.trim_start();
        s.starts_with("filter") || s.starts_with("include")
    }) || lower.contains("worktreeconfig")
}

fn git(repo: &Path, env: &[(&str, &str)], args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program()?);
    cmd.arg("-C")
        .arg(repo)
        // A repository's own config may name a program for git to run on every status or log.
        .args(["-c", "core.fsmonitor=false"])
        .args(["-c", "log.showSignature=false"])
        .args(args)
        // Reading must not write: without this, status refreshes the index on disk.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        // Nor is a missing object of a partial clone fetched: that runs a program the config names too.
        .env("GIT_ALLOW_PROTOCOL", "none");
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
        // status runs the filters a repository's config defines, and a submodule has a config of its own.
        changed: (repo_config_is_safe(repo)
            && is_own_git_dir(repo, git(&["rev-parse", "--absolute-git-dir"])))
        .then(|| git(&["status", "--porcelain", "--ignore-submodules=dirty"]))
        .flatten()
        .map(|t| count_lines(&t)),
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

    /// Git reads the config of the dir `commondir` names, from a `.git` folder too: a clean `.git/config`
    /// next to it says nothing.
    #[test]
    fn the_config_checked_is_the_one_git_reads() {
        let dir = std::env::temp_dir().join(format!("spare-commondir-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("common")).unwrap();
        std::fs::write(dir.join(".git/config"), "[core]\n\tbare = false\n").unwrap();
        std::fs::write(
            dir.join("common/config"),
            "[filter \"x\"]\n\tclean = run-me\n",
        )
        .unwrap();
        assert!(repo_config_is_safe(&dir));
        let commondir = dir.join(".git/commondir");
        std::fs::write(&commondir, "../common\r\n").unwrap();
        assert_eq!(gitdir(&dir), Some(dir.join(".git/../common")));
        assert!(!repo_config_is_safe(&dir));
        // Git keeps the rest as written, a leading space too.
        std::fs::write(&commondir, " ../common\n").unwrap();
        assert_eq!(gitdir(&dir), Some(dir.join(".git").join(" ../common")));
        assert!(!repo_config_is_safe(&dir));
        std::fs::write(&commondir, b"\xff\n").unwrap();
        assert_eq!(gitdir(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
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

    /// What a repository's own config can make git run must not run because someone looks at it.
    #[cfg(unix)]
    #[test]
    fn looking_at_a_repository_runs_nothing_it_names() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        let temp = Temp::new("git-runs");
        let dir = &temp.0;
        fs::create_dir_all(dir.join("repo")).unwrap();
        let git = |args: &[&str]| run_git(&dir.join("repo"), args);
        let (repo, ran, script) = (dir.join("repo"), dir.join("ran"), dir.join("run.sh"));
        fs::write(
            &script,
            format!("#!/bin/sh\necho x >> '{}'\nexit 1\n", ran.display()),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let run = script.to_str().unwrap();
        git(&["init", "-q"]);
        fs::write(repo.join(".gitattributes"), "*.txt filter=x\n").unwrap();
        fs::write(repo.join("a.txt"), "one").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "one"]);
        // The same size and another time: git has to read the file, through its filter.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        fs::write(repo.join("a.txt"), "two").unwrap();
        git(&["config", "filter.x.clean", run]);
        assert_eq!(read_with(&repo, &CLEAN).changed, None);
        assert!(!ran.exists(), "status ran the filter");

        // A commit that is missing, and a remote that promises to have it.
        let head = fs::read_to_string(repo.join(".git/refs/heads/main")).unwrap();
        let head = head.trim();
        fs::remove_file(repo.join(".git/objects").join(&head[..2]).join(&head[2..])).unwrap();
        for (key, value) in [
            ("core.repositoryformatversion", "1"),
            ("extensions.partialClone", "origin"),
            ("remote.origin.url", "ssh://example.invalid/x"),
            ("remote.origin.promisor", "true"),
            ("core.sshCommand", run),
        ] {
            git(&["config", key, value]);
        }
        read_with(&repo, &CLEAN);
        assert!(!ran.exists(), "git fetched the missing commit");
    }

    /// Git passes over a `.git` it does not accept and takes the folder itself, or a parent, for the
    /// repository: a config nobody checked, so status must not run there.
    #[cfg(unix)]
    #[test]
    fn status_runs_only_in_the_git_dir_that_was_checked() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("spare-git-elsewhere-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let git = |repo: &std::path::Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(["-c", "commit.gpgsign=false", "-C"])
                .arg(repo)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        let (ran, script) = (dir.join("ran"), dir.join("run.sh"));
        // A repository whose status runs `script`, and a clean `.git/config` that is not a git dir.
        let with_filter = |repo: &std::path::Path| {
            std::fs::create_dir_all(repo).unwrap();
            git(repo, &["init", "-q"]);
            std::fs::write(repo.join(".gitattributes"), "*.txt filter=x\n").unwrap();
            std::fs::write(repo.join("a.txt"), "one").unwrap();
            git(repo, &["add", "."]);
            git(repo, &["commit", "-q", "-m", "one"]);
            git(
                repo,
                &["config", "filter.x.clean", script.to_str().unwrap()],
            );
        };
        let decoy = |at: &std::path::Path| {
            std::fs::create_dir_all(at.join(".git")).unwrap();
            std::fs::write(at.join(".git/config"), "[core]\n\tbare = false\n").unwrap();
        };
        let (parent, own) = (dir.join("parent"), dir.join("own"));
        with_filter(&parent);
        with_filter(&own);
        std::fs::write(
            &script,
            format!("#!/bin/sh\necho x >> '{}'\nexit 1\n", ran.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The same size and another time: git has to read the file, through its filter.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(parent.join("a.txt"), "two").unwrap();
        std::fs::write(own.join("a.txt"), "two").unwrap();

        // The folder is itself a git dir.
        for entry in std::fs::read_dir(own.join(".git")).unwrap() {
            let entry = entry.unwrap();
            std::fs::rename(entry.path(), own.join(entry.file_name())).unwrap();
        }
        git(&own, &["--git-dir=.", "config", "core.worktree", "."]);
        decoy(&own);
        assert_eq!(read_with(&own, &CLEAN).changed, None);
        assert!(!ran.exists(), "status ran the folder's own filter");

        // The folder is inside another repository.
        let sub = parent.join("sub");
        decoy(&sub);
        assert_eq!(read_with(&sub, &CLEAN).changed, None);
        assert!(!ran.exists(), "status ran the parent's filter");

        // A worktree's `.git` is a file that names its git dir: it keeps its status.
        let plain = dir.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        git(&plain, &["init", "-q"]);
        git(&plain, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&plain, &["worktree", "add", "-q", "../tree"]);
        assert_eq!(read_with(&dir.join("tree"), &CLEAN).changed, Some(0));
        std::fs::remove_dir_all(&dir).unwrap();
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
