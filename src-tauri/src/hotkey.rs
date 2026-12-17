//! Global Ctrl+C+C detection with a low-level keyboard hook.
//!
//! The hook only timestamps key presses and hands events to a channel, so it
//! returns immediately and never slows typing down.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HotkeyEvent {
    /// First Ctrl+C: a good moment to warm up the connection.
    FirstCopy,
    /// Second Ctrl+C within the interval.
    DoubleCopy,
    /// A mouse button went down at this physical screen point.
    MouseDown(i32, i32),
    /// Esc right after a popup appeared: close that popup.
    EscapePopup,
    /// Esc while the region selection is up: cancel it.
    EscapeSelection,
}

static SENDER: OnceLock<Sender<HotkeyEvent>> = OnceLock::new();
static INTERVAL_MS: AtomicU64 = AtomicU64::new(800);
static LAST_COPY_MS: AtomicU64 = AtomicU64::new(0);
static C_DOWN: AtomicBool = AtomicBool::new(false);
/// Set when a popup appears. Popups never take focus, so Esc would reach the
/// app underneath; while armed, the first Esc closes the new popup instead.
/// Any mouse click disarms it, handing Esc back to the apps.
static ESC_ARMED: AtomicBool = AtomicBool::new(false);

/// Set while the region selection is up: Esc cancels it wherever the
/// keyboard focus is (the overlay may not have managed to take it).
static SELECTING: AtomicBool = AtomicBool::new(false);

/// The hook thread, to ask it to add or remove the mouse hook.
static HOOK_THREAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const WM_MOUSE_HOOK_ON: u32 = 0x8000 + 1; // WM_APP + 1
const WM_MOUSE_HOOK_OFF: u32 = 0x8000 + 2;

/// The mouse hook sees every mouse move on the system, so it is in place only
/// while a popup is on screen (clicks then close unpinned popups and hand Esc
/// back to the apps).
pub fn watch_mouse(on: bool) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW;
        let thread = HOOK_THREAD.load(Ordering::SeqCst);
        if thread != 0 {
            let message = if on {
                WM_MOUSE_HOOK_ON
            } else {
                WM_MOUSE_HOOK_OFF
            };
            unsafe {
                let _ = PostThreadMessageW(thread, message, WPARAM(0), LPARAM(0));
            }
        }
    }
    #[cfg(not(windows))]
    let _ = on;
}

pub fn set_selecting(on: bool) {
    SELECTING.store(on, Ordering::SeqCst);
}

pub fn arm_escape() {
    ESC_ARMED.store(true, Ordering::SeqCst);
}

pub fn disarm_escape() {
    ESC_ARMED.store(false, Ordering::SeqCst);
}

pub fn set_interval(ms: u64) {
    INTERVAL_MS.store(ms, Ordering::Relaxed);
}

/// Pure decision used by the hook: returns the event for a fresh Ctrl+C press.
pub fn on_copy_press(now_ms: u64, last_ms: &AtomicU64, interval_ms: u64) -> HotkeyEvent {
    let last = last_ms.load(Ordering::Relaxed);
    if last != 0 && now_ms.saturating_sub(last) <= interval_ms {
        last_ms.store(0, Ordering::Relaxed);
        HotkeyEvent::DoubleCopy
    } else {
        last_ms.store(now_ms, Ordering::Relaxed);
        HotkeyEvent::FirstCopy
    }
}

#[cfg(windows)]
pub fn start(sender: Sender<HotkeyEvent>) {
    let _ = SENDER.set(sender);
    std::thread::Builder::new()
        .name("qt-hotkey".into())
        .spawn(|| unsafe { run_hook_loop() })
        .expect("hotkey thread");
}

#[cfg(windows)]
unsafe fn run_hook_loop() {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, MSG, SetWindowsHookExW, TranslateMessage, WH_KEYBOARD_LL,
        WH_MOUSE_LL,
    };
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0) };
    if let Err(err) = hook {
        crate::logger::log(&format!("keyboard hook failed: {err}"));
        return;
    }
    HOOK_THREAD.store(
        unsafe { windows::Win32::System::Threading::GetCurrentThreadId() },
        Ordering::SeqCst,
    );
    // Clicks outside an unpinned popup close it; popups never take focus, so
    // there is no focus loss to watch instead. Hooked only while needed.
    let mut mouse: Option<windows::Win32::UI::WindowsAndMessaging::HHOOK> = None;
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        match msg.message {
            WM_MOUSE_HOOK_ON if mouse.is_none() => {
                match unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0) } {
                    Ok(hook) => {
                        mouse = Some(hook);
                        crate::logger::log("mouse hook on");
                    }
                    Err(err) => crate::logger::log(&format!("mouse hook failed: {err}")),
                }
            }
            WM_MOUSE_HOOK_OFF => {
                if let Some(hook) = mouse.take() {
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::UnhookWindowsHookEx(hook);
                    }
                    crate::logger::log("mouse hook off");
                }
            }
            _ => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }
}

#[cfg(windows)]
unsafe extern "system" fn hook_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };
    const VK_C: u32 = 0x43;
    const VK_ESCAPE: u32 = 0x1B;

    if code >= 0 {
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if info.vkCode == VK_ESCAPE
            && (wparam.0 as u32 == WM_KEYDOWN)
            && SELECTING.load(Ordering::SeqCst)
        {
            if let Some(sender) = SENDER.get() {
                let _ = sender.send(HotkeyEvent::EscapeSelection);
            }
            return windows::Win32::Foundation::LRESULT(1);
        }
        if info.vkCode == VK_ESCAPE
            && (wparam.0 as u32 == WM_KEYDOWN)
            && ESC_ARMED.load(Ordering::SeqCst)
            && !crate::foreground_is_ours()
        {
            ESC_ARMED.store(false, Ordering::SeqCst);
            if let Some(sender) = SENDER.get() {
                let _ = sender.send(HotkeyEvent::EscapePopup);
            }
            // Swallow it: this Esc was meant for the popup, not the app below.
            return windows::Win32::Foundation::LRESULT(1);
        }
        if info.vkCode == VK_C {
            let message = wparam.0 as u32;
            if message == WM_KEYDOWN || message == WM_SYSKEYDOWN {
                // Ignore auto-repeat while C is held.
                if !C_DOWN.swap(true, Ordering::Relaxed) {
                    let ctrl =
                        unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000 != 0;
                    if ctrl {
                        let event = on_copy_press(
                            now_ms(),
                            &LAST_COPY_MS,
                            INTERVAL_MS.load(Ordering::Relaxed),
                        );
                        if let Some(sender) = SENDER.get() {
                            let _ = sender.send(event);
                        }
                    }
                }
            } else if message == WM_KEYUP || message == WM_SYSKEYUP {
                C_DOWN.store(false, Ordering::Relaxed);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(windows)]
unsafe extern "system" fn mouse_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, MSLLHOOKSTRUCT, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN,
        WM_XBUTTONDOWN,
    };
    if code >= 0 {
        let message = wparam.0 as u32;
        if matches!(
            message,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        ) {
            let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
            ESC_ARMED.store(false, Ordering::SeqCst);
            if let Some(sender) = SENDER.get() {
                let _ = sender.send(HotkeyEvent::MouseDown(info.pt.x, info.pt.y));
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn now_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_copy_within_interval() {
        let last = AtomicU64::new(0);
        assert_eq!(on_copy_press(1000, &last, 800), HotkeyEvent::FirstCopy);
        assert_eq!(on_copy_press(1500, &last, 800), HotkeyEvent::DoubleCopy);
        // A third press starts a new pair instead of triggering again.
        assert_eq!(on_copy_press(1700, &last, 800), HotkeyEvent::FirstCopy);
        assert_eq!(on_copy_press(3000, &last, 800), HotkeyEvent::FirstCopy);
    }
}
