//! "Start with Windows": a shortcut to this EXE in the user's Startup folder.

use crate::logger;
use std::path::PathBuf;

const LINK_NAME: &str = "QuickTranslate 2.lnk";

fn link_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join(r"Microsoft\Windows\Start Menu\Programs\Startup")
            .join(LINK_NAME),
    )
}

/// Make the Startup shortcut match the setting.
pub fn apply(enabled: bool) {
    // Test copies must not touch the real Startup shortcut.
    if std::env::var_os("QT_NO_AUTOSTART").is_some() {
        return;
    }
    let Some(link) = link_path() else { return };
    if !enabled {
        if link.exists() {
            match std::fs::remove_file(&link) {
                Ok(()) => logger::log("autostart removed"),
                Err(err) => logger::log(&format!("autostart remove failed: {err}")),
            }
        }
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if link.exists() {
        return;
    }
    // WScript.Shell writes .lnk files; the paths go in through the
    // environment, never into the script text.
    let script = "$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:QT_LNK); \
                  $s.TargetPath=$env:QT_EXE; $s.WorkingDirectory=$env:QT_DIR; $s.Save()";
    let mut command = std::process::Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("QT_LNK", &link)
        .env("QT_EXE", &exe)
        .env("QT_DIR", exe.parent().unwrap_or(&exe));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    match command.status() {
        Ok(status) if status.success() && link.exists() => logger::log("autostart added"),
        Ok(status) => logger::log(&format!("autostart add failed: {status}")),
        Err(err) => logger::log(&format!("autostart add failed: {err}")),
    }
}
