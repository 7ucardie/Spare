//! Other backup programs, found by their app or binary being there. Nothing of theirs is
//! opened or read, so what they back up stays unknown.

use std::path::{Path, PathBuf};

const APPS: [(&str, &[&str]); 7] = [
    ("Backblaze", &["Backblaze.app"]),
    ("Arq", &["Arq.app", "Arq 7.app"]),
    ("Carbon Copy Cloner", &["Carbon Copy Cloner.app"]),
    ("SuperDuper", &["SuperDuper!.app"]),
    ("ChronoSync", &["ChronoSync.app"]),
    ("CrashPlan", &["CrashPlan.app", "Code42.app"]),
    ("Duplicati", &["Duplicati.app"]),
];

const BINARIES: [&str; 3] = ["restic", "borg", "rclone"];

/// Where Homebrew, MacPorts and people themselves put command line programs.
const BIN_DIRS: [&str; 4] = [
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/opt/local/bin",
    "/usr/bin",
];

/// The tools installed, by name, given a way to ask whether a path exists.
pub fn found(home: &Path, exists: &dyn Fn(&Path) -> bool) -> Vec<&'static str> {
    let app_dirs = [PathBuf::from("/Applications"), home.join("Applications")];
    let bin_dirs = BIN_DIRS
        .iter()
        .map(PathBuf::from)
        .chain([home.join("bin"), home.join(".local/bin")]);
    let bin_dirs: Vec<PathBuf> = bin_dirs.collect();
    let mut out: Vec<&'static str> = APPS
        .iter()
        .filter(|(_, bundles)| {
            app_dirs
                .iter()
                .any(|dir| bundles.iter().any(|b| exists(&dir.join(b))))
        })
        .map(|(name, _)| *name)
        .collect();
    out.extend(
        BINARIES
            .iter()
            .filter(|bin| bin_dirs.iter().any(|dir| exists(&dir.join(bin))))
            .copied(),
    );
    out
}

pub fn installed(home: &Path) -> Vec<&'static str> {
    found(home, &|p| p.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_by_app_or_binary() {
        let home = Path::new("/Users/ann");
        let there = [
            "/Applications/Arq.app",
            "/Users/ann/Applications/SuperDuper!.app",
            "/opt/homebrew/bin/restic",
            "/Users/ann/.local/bin/rclone",
            "/Applications/Unrelated.app",
        ];
        let found = found(home, &|p| there.iter().any(|t| Path::new(t) == p));
        assert_eq!(found, ["Arq", "SuperDuper", "restic", "rclone"]);
        assert!(super::found(home, &|_| false).is_empty());
    }

    #[test]
    fn looking_on_this_mac_returns() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert!(installed(&home).len() <= APPS.len() + BINARIES.len());
    }
}
