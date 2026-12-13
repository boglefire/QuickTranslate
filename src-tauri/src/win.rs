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
