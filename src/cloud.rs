//! Whether a folder lies inside a folder that a cloud service keeps a copy of, judged by
//! where it is: the places macOS and the services themselves put their synced folders.

use std::path::Path;

/// (the start of the folder's name under ~/Library/CloudStorage, the service)
const FILE_PROVIDERS: [(&str, &str); 5] = [
    ("Dropbox", "Dropbox"),
    ("GoogleDrive", "Google Drive"),
    ("OneDrive", "OneDrive"),
    ("Box", "Box"),
    ("pCloud", "pCloud"),
];

/// (the folder in the home directory an older client syncs, its app, the service). The
/// folder only counts while the app is installed: a folder merely called Dropbox is no copy.
const HOME_FOLDERS: [(&str, &str, &str); 6] = [
    ("Dropbox", "Dropbox", "Dropbox"),
    ("Google Drive", "Google Drive", "Google Drive"),
    ("OneDrive", "OneDrive", "OneDrive"),
    ("pCloud Drive", "pCloud Drive", "pCloud"),
    ("Box", "Box", "Box"),
    ("Box Sync", "Box Sync", "Box"),
];

/// The service that syncs `path`, which must be resolved (no symlinks left in it): Desktop
/// and Documents moved into iCloud Drive are found through where they really are.
/// `installed` says whether an app of that name is on this Mac.
pub fn provider(
    path: &Path,
    home: &Path,
    installed: &dyn Fn(&str) -> bool,
) -> Option<&'static str> {
    let rest = path.strip_prefix(home).ok()?;
    if rest.starts_with("Library/Mobile Documents") {
        return Some("iCloud Drive");
    }
    if let Ok(inside) = rest.strip_prefix("Library/CloudStorage") {
        let folder = inside.components().next()?.as_os_str().to_str()?;
        return FILE_PROVIDERS
            .iter()
            .find(|(prefix, _)| {
                folder == *prefix
                    || folder
                        .strip_prefix(prefix)
                        .is_some_and(|r| r.starts_with('-'))
            })
            .map(|(_, name)| *name);
    }
    let first = rest.components().next()?.as_os_str().to_str()?;
    HOME_FOLDERS
        .iter()
        .find(|(folder, app, _)| {
            // "OneDrive - Company" is how OneDrive names a work account's folder.
            (first == *folder
                || first
                    .strip_prefix(folder)
                    .is_some_and(|r| r.starts_with(" - ")))
                && installed(app)
        })
        .map(|(_, _, name)| *name)
}

/// Whether `/Applications` or the user's own Applications folder holds this app.
pub fn app_installed(name: &str, home: &Path) -> bool {
    Path::new("/Applications")
        .join(format!("{name}.app"))
        .is_dir()
        || home
            .join("Applications")
            .join(format!("{name}.app"))
            .is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path: &str, apps: &[&str]) -> Option<&'static str> {
        provider(Path::new(path), Path::new("/Users/ann"), &|app| {
            apps.contains(&app)
        })
    }

    #[test]
    fn icloud_drive_and_what_was_moved_into_it() {
        let docs = "/Users/ann/Library/Mobile Documents/com~apple~CloudDocs";
        assert_eq!(at(&format!("{docs}/Notes"), &[]), Some("iCloud Drive"));
        assert_eq!(at(&format!("{docs}/Desktop"), &[]), Some("iCloud Drive"));
        assert_eq!(
            at(
                "/Users/ann/Library/Mobile Documents/iCloud~md~obsidian/Documents",
                &[]
            ),
            Some("iCloud Drive")
        );
        // An unresolved Desktop says nothing: only where it really is counts.
        assert_eq!(at("/Users/ann/Desktop", &[]), None);
    }

    #[test]
    fn file_provider_folders_by_their_name() {
        let cs = "/Users/ann/Library/CloudStorage";
        assert_eq!(at(&format!("{cs}/Dropbox/work"), &[]), Some("Dropbox"));
        assert_eq!(
            at(&format!("{cs}/GoogleDrive-ann@example.com/My Drive/x"), &[]),
            Some("Google Drive")
        );
        assert_eq!(
            at(&format!("{cs}/OneDrive-Personal"), &[]),
            Some("OneDrive")
        );
        assert_eq!(at(&format!("{cs}/Box-Box/x"), &[]), Some("Box"));
        assert_eq!(at(&format!("{cs}/pCloud-1/x"), &[]), Some("pCloud"));
        // A service Spare does not know is not guessed at.
        assert_eq!(at(&format!("{cs}/Boxcryptor-x/y"), &[]), None);
        assert_eq!(at(&format!("{cs}/SomethingElse-1/y"), &[]), None);
        assert_eq!(at(cs, &[]), None);
    }

    #[test]
    fn a_home_folder_counts_only_with_its_app() {
        assert_eq!(at("/Users/ann/Dropbox/work", &["Dropbox"]), Some("Dropbox"));
        assert_eq!(at("/Users/ann/Dropbox/work", &[]), None);
        assert_eq!(
            at("/Users/ann/OneDrive - Example Ltd/x", &["OneDrive"]),
            Some("OneDrive")
        );
        assert_eq!(at("/Users/ann/Box Sync", &["Box Sync"]), Some("Box"));
        assert_eq!(at("/Users/ann/Dropbox-old", &["Dropbox"]), None);
        assert_eq!(at("/Users/ann/Documents", &["Dropbox"]), None);
        assert_eq!(at("/elsewhere/Dropbox", &["Dropbox"]), None);
    }
}
