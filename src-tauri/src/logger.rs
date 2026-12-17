//! Append-only log. Never write source text, translations, images or keys.

use std::io::Write;
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());

/// This process's private memory in MB (diagnostics).
#[cfg(windows)]
pub fn private_mb() -> u64 {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    unsafe {
        let _ = GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut counters as *mut _ as *mut _,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        );
    }
    (counters.PrivateUsage / (1024 * 1024)) as u64
}

#[cfg(not(windows))]
pub fn private_mb() -> u64 {
    0
}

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
