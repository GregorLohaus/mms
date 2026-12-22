//! The App Sandbox of macOS, which mms runs in when it was signed for it (scripts/pkg-macos.sh).
//!
//! What mms keeps for itself goes into the app's container by itself, as that is the home the system
//! tells it. Of the rest it may only read what its entitlements name and what one picks in a dialog or
//! drops on it, and the latter only until it quits: `keep` asks for longer, and `restore` takes it up
//! again at the next start.

use std::path::{Path, PathBuf};

/// Whether this process, or the one that started it, is in the sandbox.
pub fn active() -> bool {
    cfg!(target_os = "macos") && std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some()
}

/// The folder of the user, which in the sandbox isn't the home that the system tells.
pub fn user_home() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    if active() {
        use std::os::unix::ffi::OsStrExt;
        let dir = unsafe { libc::getpwuid(libc::getuid()).as_ref() }.map(|entry| unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) })?;
        return Some(PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes())));
    }
    crate::platform::home()
}

/// Keeps the access that picking or dropping `path` gave, for the next time mms runs.
pub fn keep(path: &Path) {
    #[cfg(target_os = "macos")]
    if active()
        && let Err(e) = bookmarks::keep(path)
    {
        eprintln!("{} will have to be picked again next time: {e}", path.display());
    }
    #[cfg(not(target_os = "macos"))]
    let _ = path;
}

/// Takes up the access kept before. Programs started later get it too, so this goes first.
pub fn restore() {
    #[cfg(target_os = "macos")]
    if active() {
        bookmarks::restore();
    }
}

#[cfg(target_os = "macos")]
mod bookmarks {
    use super::*;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSData, NSString, NSURL, NSURLBookmarkCreationOptions, NSURLBookmarkResolutionOptions};

    fn folder() -> Option<PathBuf> {
        Some(crate::platform::data_dir()?.join("access"))
    }

    /// Each path's is in a file of its own, called after the path, so picking one again replaces it.
    fn file(path: &Path) -> Option<PathBuf> {
        use sha2::{Digest, Sha256};
        use std::os::unix::ffi::OsStrExt;
        let name: String = Sha256::digest(path.as_os_str().as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect();
        Some(folder()?.join(name))
    }

    pub fn keep(path: &Path) -> Result<(), String> {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let data = url
            .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(NSURLBookmarkCreationOptions::WithSecurityScope, None, None)
            .map_err(|e| e.localizedDescription().to_string())?;
        let file = file(path).ok_or("there is no folder for it")?;
        std::fs::create_dir_all(file.parent().unwrap()).and_then(|()| std::fs::write(&file, data.to_vec())).map_err(|e| e.to_string())
    }

    pub fn restore() {
        let Some(Ok(files)) = folder().map(std::fs::read_dir) else { return };
        for file in files.flatten().map(|f| f.path()) {
            let Ok(data) = std::fs::read(&file) else { continue };
            let mut stale = Bool::NO;
            let options = NSURLBookmarkResolutionOptions::WithSecurityScope | NSURLBookmarkResolutionOptions::WithoutUI;
            let url = unsafe { NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(&NSData::with_bytes(&data), options, None, &mut stale) };
            // One that doesn't resolve now may be on a disk that isn't there at the moment.
            let Ok(url) = url else { continue };
            // Held until mms quits.
            if unsafe { url.startAccessingSecurityScopedResource() }
                && stale.as_bool()
                && let Some(path) = url.path()
            {
                let _ = keep(Path::new(&path.to_string()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_folder_is_not_the_container() {
        let home = user_home().unwrap();
        assert!(!home.to_string_lossy().contains("/Library/Containers/"), "{}", home.display());
        assert_eq!(home == crate::platform::home().unwrap(), !active());
    }

    /// In the sandbox (scripts/sandboxed-tests.sh) this is of a file in the container, which it may read
    /// anyway: it shows that keeping works, not that access comes back.
    #[test]
    fn what_was_picked_is_kept() {
        let path = std::env::temp_dir().join(format!("mms-kept-{}", std::process::id()));
        std::fs::write(&path, "kept").unwrap();
        keep(&path);
        restore();
        assert_eq!(std::fs::read(&path).unwrap(), b"kept");
        std::fs::remove_file(&path).unwrap();
    }
}
