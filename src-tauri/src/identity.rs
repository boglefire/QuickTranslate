//! The app identifier changed from com.yoonch9009.quicktranslate to
//! com.boglefire.quicktranslate (GitHub account rename, 2026-12-20). Windows
//! keys the WebView2 data (window state, the model picker's saved filters)
//! on it, so the old folder is moved to the new name once, before any window
//! opens. Settings, keys, history and the Startup shortcut do not depend on
//! the identifier and need nothing.

use crate::logger;
use std::path::{Path, PathBuf};
use std::time::Duration;

const OLD: &str = "com.yoonch9009.quicktranslate";
const NEW: &str = "com.boglefire.quicktranslate";

fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

/// Move the old identifier's data folder to the new one, if only the old one
/// exists. A folder still in use (an old copy closing) is retried briefly;
/// on failure the app starts with fresh window data, which loses nothing
/// that matters.
pub fn migrate() {
    let Some(base) = local_app_data() else {
        return;
    };
    migrate_in(&base);
}

fn migrate_in(base: &Path) {
    let old = base.join(OLD);
    let new = base.join(NEW);
    if !old.is_dir() || new.exists() {
        return;
    }
    for attempt in 0..10 {
        match std::fs::rename(&old, &new) {
            Ok(()) => {
                logger::log(&format!("moved window data {OLD} -> {NEW}"));
                return;
            }
            Err(err) if attempt == 9 => {
                logger::log(&format!("window data not moved ({err}); starting fresh"));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(300)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_old_folder_once() {
        let base = std::env::temp_dir().join(format!("qt-ident-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join(OLD).join("EBWebView")).unwrap();
        std::fs::write(base.join(OLD).join("EBWebView").join("x"), b"1").unwrap();
        migrate_in(&base);
        assert!(!base.join(OLD).exists());
        assert!(base.join(NEW).join("EBWebView").join("x").is_file());
        // A second run (or both present) changes nothing.
        std::fs::create_dir_all(base.join(OLD)).unwrap();
        migrate_in(&base);
        assert!(base.join(OLD).exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
