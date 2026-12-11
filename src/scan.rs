//! One gathering of everything Spare shows, off the window's thread: Time Machine, the
//! other backup tools, the folders, and for each folder its exclusion and its git state.
//! Results arrive as messages, in whatever order the programs asked finish.

use crate::folders::{self, Folder};
use crate::tm::{self, TimeMachine};
use crate::{git, tools};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

/// git processes running at once.
const GIT_WORKERS: usize = 6;

pub enum Msg {
    TimeMachine(Box<TimeMachine>),
    Tools(Vec<&'static str>),
    Folders(Vec<Folder>),
    /// Per folder: whether Time Machine leaves it out, and by which rule.
    Excluded(Vec<(PathBuf, Option<bool>, Option<String>)>),
    /// None: git is not installed.
    Git(PathBuf, Option<git::Facts>),
    Size(PathBuf, u64, bool),
    Done,
}

/// Starts a gathering. `wake` is called after every message. Dropping the receiver ends
/// the work early: nothing is asked for a window that no longer listens.
pub fn spawn(
    home: PathBuf,
    roots: Vec<PathBuf>,
    wake: impl Fn() + Send + Sync + 'static,
) -> Receiver<Msg> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || gather(&home, &roots, &tx, &wake));
    rx
}

fn gather(home: &Path, roots: &[PathBuf], tx: &Sender<Msg>, wake: &(dyn Fn() + Sync)) {
    let send = |msg: Msg| {
        let sent = tx.send(msg).is_ok();
        wake();
        sent
    };
    std::thread::scope(|s| {
        let machine = s.spawn(|| {
            let tm = tm::read();
            let prefs = tm.prefs.clone();
            send(Msg::TimeMachine(Box::new(tm)));
            prefs
        });
        send(Msg::Tools(tools::installed(home)));
        let found = folders::discover(home, roots);
        let paths: Vec<PathBuf> = found.iter().map(|f| f.path.clone()).collect();
        let repos: Vec<PathBuf> = found
            .iter()
            .filter(|f| f.repo)
            .map(|f| f.path.clone())
            .collect();
        if !send(Msg::Folders(found)) {
            return;
        }
        let next = AtomicUsize::new(0);
        let has_git = git::available();
        // A scope of its own: the workers borrow what was found above.
        std::thread::scope(|workers| {
            for _ in 0..GIT_WORKERS.min(repos.len()) {
                workers.spawn(|| {
                    while let Some(repo) = repos.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let facts = has_git.then(|| git::read(repo));
                        if !send(Msg::Git(repo.clone(), facts)) {
                            break;
                        }
                    }
                });
            }
            let answers = tm::excluded(&paths);
            // The rule behind an exclusion may be in the preferences, which that thread read.
            let prefs = machine.join().ok().flatten();
            let excluded = paths
                .iter()
                .map(|path| {
                    let excluded = answers.get(path).copied().flatten();
                    let rule = (excluded == Some(true))
                        .then(|| tm::exclusion_evidence(path, prefs.as_ref(), home));
                    (path.clone(), excluded, rule)
                })
                .collect();
            send(Msg::Excluded(excluded));
        });
    });
    send(Msg::Done);
}

/// Measures one folder on a thread of its own.
pub fn measure(path: PathBuf, tx: Sender<Msg>, wake: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        let (bytes, capped) = folders::measure(&path, folders::MEASURE_CAP);
        let _ = tx.send(Msg::Size(path, bytes, capped));
        wake();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::Temp;
    use std::time::Duration;

    /// A gathering over a made-up home on this Mac: every stage reports, and it ends.
    #[test]
    fn a_gathering_reports_every_stage_and_ends() {
        let temp = Temp::new("scan");
        let home = temp.0.join("home");
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        std::fs::create_dir_all(home.join("code/app/.git")).unwrap();
        let rx = spawn(home.clone(), Vec::new(), || {});
        let (mut tm, mut tools, mut folders, mut excluded, mut git) = (0, 0, 0, 0, 0);
        loop {
            match rx
                .recv_timeout(Duration::from_secs(120))
                .expect("the gathering ends")
            {
                Msg::TimeMachine(_) => tm += 1,
                Msg::Tools(_) => tools += 1,
                Msg::Folders(found) => {
                    folders += 1;
                    assert_eq!(found.len(), 3);
                }
                Msg::Excluded(answers) => {
                    excluded += 1;
                    assert_eq!(answers.len(), 3);
                    // Only an exclusion has a rule to name.
                    assert!(
                        answers
                            .iter()
                            .all(|(_, e, rule)| (*e == Some(true)) == rule.is_some())
                    );
                }
                Msg::Git(path, _) => {
                    git += 1;
                    assert_eq!(path, home.join("code/app"));
                }
                Msg::Size(..) => panic!("nothing was measured"),
                Msg::Done => break,
            }
        }
        assert_eq!((tm, tools, folders, excluded, git), (1, 1, 1, 1, 1));
    }

    #[test]
    fn measuring_reports_once() {
        let temp = Temp::new("scan-size");
        std::fs::write(temp.0.join("a"), vec![1u8; 10_000]).unwrap();
        let (tx, rx) = mpsc::channel();
        measure(temp.0.clone(), tx, || {});
        let Ok(Msg::Size(path, bytes, capped)) = rx.recv_timeout(Duration::from_secs(30)) else {
            panic!("a size expected");
        };
        assert!(path == temp.0 && bytes >= 10_000 && !capped);
    }
}
