//! Append-only log. Never write source text, translations, images or keys.

use std::io::Write;
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());

pub fn log(message: &str) {
    let _guard = LOCK.lock();
    let path = crate::settings::data_dir().join("quicktranslate2.log");
    let _ = std::fs::create_dir_all(crate::settings::data_dir());
    if let Ok(meta) = std::fs::metadata(&path)
        && meta.len() > 2 * 1024 * 1024
    {
        let _ = std::fs::rename(&path, path.with_extension("log.1"));
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let _ = writeln!(file, "{now} {message}");
    }
    #[cfg(debug_assertions)]
    eprintln!("{message}");
}
