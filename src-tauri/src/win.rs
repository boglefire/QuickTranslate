//! Raw Win32 window helpers shared by popups and the region overlay.
//!
//! Windows are shown and hidden with ShowWindow directly (popups must not steal
//! focus), so Tauri's own visibility flag stays stale and its show()/hide() can
//! become no-ops. Always show and hide through these helpers.

use tauri::WebviewWindow;

#[cfg(windows)]
use windows::Win32::Foundation::HWND;

#[cfg(windows)]
fn hwnd(window: &WebviewWindow) -> Option<HWND> {
    window.hwnd().ok().map(|h| HWND(h.0))
}

/// Show on top without taking focus.
#[cfg(windows)]
pub fn show_no_activate(window: &WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_TOPMOST, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        ShowWindow,
    };
    let Some(hwnd) = hwnd(window) else {
        let _ = window.show();
        return;
    };
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Show on top and take keyboard focus.
#[cfg(windows)]
pub fn show_activate(window: &WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_TOPMOST, SW_SHOW, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetWindowPos,
        ShowWindow,
    };
    let Some(hwnd) = hwnd(window) else {
        let _ = window.show();
        let _ = window.set_focus();
        return;
    };
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE,
        );
        let _ = SetForegroundWindow(hwnd);
    }
    let _ = window.set_focus();
}

#[cfg(windows)]
/// The window in front now (to give focus back to later).
pub fn foreground() -> isize {
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize
}

#[cfg(windows)]
/// Give the keyboard focus back to `window` (from `foreground`), if it still
/// exists and is visible.
pub fn restore_foreground(window: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, IsWindowVisible, SetForegroundWindow};
    let hwnd = HWND(window as *mut core::ffi::c_void);
    unsafe {
        if window != 0 && IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool() {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

#[cfg(windows)]
pub fn hide(window: &WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    match hwnd(window) {
        Some(hwnd) => unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        },
        None => {
            let _ = window.hide();
        }
    }
}

/// Turn off the Windows open/close fade so windows appear and disappear at once.
#[cfg(windows)]
pub fn disable_transitions(window: &WebviewWindow) {
    use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
    use windows::core::BOOL;
    if let Some(hwnd) = hwnd(window) {
        let disabled = BOOL::from(true);
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                &disabled as *const BOOL as *const _,
                std::mem::size_of::<BOOL>() as u32,
            );
        }
    }
}

/// Cloak (or uncloak) a window: a cloaked window is shown and drawn but kept
/// off the screen, so it can be revealed later already painted.
#[cfg(windows)]
pub fn set_cloaked(window: &WebviewWindow, cloaked: bool) {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
    use windows::core::BOOL;
    if let Some(hwnd) = hwnd(window) {
        let value = BOOL::from(cloaked);
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CLOAK,
                &value as *const BOOL as *const _,
                std::mem::size_of::<BOOL>() as u32,
            );
        }
    }
}

#[cfg(not(windows))]
pub fn set_cloaked(_window: &WebviewWindow, _cloaked: bool) {}

/// Keep a window out of (or back in) screen captures, so a visible popup never
/// ends up in the region it is about to translate.
#[cfg(windows)]
pub fn exclude_from_capture(window: &WebviewWindow, exclude: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    };
    if let Some(hwnd) = hwnd(window) {
        let affinity = if exclude {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        unsafe {
            let _ = SetWindowDisplayAffinity(hwnd, affinity);
        }
    }
}

#[cfg(not(windows))]
pub fn show_no_activate(window: &WebviewWindow) {
    let _ = window.show();
}

#[cfg(not(windows))]
pub fn show_activate(window: &WebviewWindow) {
    let _ = window.show();
    let _ = window.set_focus();
}

#[cfg(not(windows))]
pub fn foreground() -> isize {
    0
}

#[cfg(not(windows))]
pub fn restore_foreground(_window: isize) {}

#[cfg(not(windows))]
pub fn hide(window: &WebviewWindow) {
    let _ = window.hide();
}

#[cfg(not(windows))]
pub fn disable_transitions(_window: &WebviewWindow) {}

#[cfg(not(windows))]
pub fn exclude_from_capture(_window: &WebviewWindow, _exclude: bool) {}

/// Whether Windows apps use the dark theme (Settings > Personalization > Colors).
#[cfg(windows)]
pub fn apps_use_dark_theme() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut value: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status.is_ok() && value == 0
}

#[cfg(not(windows))]
pub fn apps_use_dark_theme() -> bool {
    false
}

/// The theme a setting resolves to now: "light" or "dark".
pub fn resolved_theme(setting: &str) -> &'static str {
    match setting {
        "light" => "light",
        "dark" => "dark",
        _ if apps_use_dark_theme() => "dark",
        _ => "light",
    }
}

/// Runs before the page's own scripts so the first frame has the right theme.
pub fn theme_script(setting: &str) -> String {
    let forced = match setting {
        "light" | "dark" => setting,
        _ => "",
    };
    format!("window.__QT_THEME__ = {forced:?};")
}

/// Make a window fully see-through and click-through (`invisible`), or
/// opaque and normal again. A webview keeps painting while it is shown this
/// way, unlike a hidden one, so new content can be drawn before it is seen.
#[cfg(windows)]
pub fn set_invisible(window: &WebviewWindow, invisible: bool) {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowLongPtrW,
        WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };
    let Some(hwnd) = hwnd(window) else { return };
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if invisible {
            let style = style | WS_EX_LAYERED.0 as isize | WS_EX_TRANSPARENT.0 as isize;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        } else {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            let style = style & !(WS_EX_LAYERED.0 as isize) & !(WS_EX_TRANSPARENT.0 as isize);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
        }
    }
}

#[cfg(not(windows))]
pub fn set_invisible(_window: &WebviewWindow, _invisible: bool) {}

/// Show a normal (not always-on-top) window without activating it.
#[cfg(windows)]
pub fn show_plain(window: &WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindow};
    match hwnd(window) {
        Some(hwnd) => unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        },
        None => {
            let _ = window.show();
        }
    }
}

#[cfg(not(windows))]
pub fn show_plain(window: &WebviewWindow) {
    let _ = window.show();
}

/// Raise a normal window above the app's other windows.
#[cfg(windows)]
pub fn raise(window: &WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_TOP, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos,
    };
    if let Some(hwnd) = hwnd(window) {
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
        }
    }
}

#[cfg(not(windows))]
pub fn raise(_window: &WebviewWindow) {}
