//! Translation popup windows.
//!
//! A hidden spare window is always kept loaded so a translation can be shown
//! instantly. Rust owns each popup's view state; every change sends the whole
//! view to that window, and a freshly loaded window asks for a snapshot, so no
//! update can be lost while a page is still loading.

use serde::Serialize;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio_util::sync::CancellationToken;

/// Text popups need no GPU process; one renderer serves every popup.
/// (Tauri's own defaults are kept in the --disable-features list.)
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
    --disable-gpu --renderer-process-limit=1";
pub const VIEW_EVENT: &str = "qt://view";
const INITIAL_WIDTH: f64 = 460.0;
const INITIAL_HEIGHT: f64 = 84.0;
const MAX_AUTO_HEIGHT: f64 = 520.0;

#[derive(Clone, Debug, Default, Serialize)]
pub struct PopupView {
    pub job: u64,
    /// idle | waiting | streaming | done | error
    pub status: String,
    pub target_label: String,
    pub model: String,
    pub effort: Option<String>,
    pub text: String,
    pub started_at_ms: u64,
    pub first_ms: Option<u64>,
    pub total_ms: Option<u64>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub pinned: bool,
    pub font_size: f64,
    pub line_height: f64,
}

struct Slot {
    label: String,
    visible: bool,
    pinned: bool,
    cancel: Option<CancellationToken>,
    view: PopupView,
}

#[derive(Default)]
pub struct Popups {
    slots: Mutex<Vec<Slot>>,
    next_id: AtomicU32,
}

impl Popups {
    fn create_window(&self, app: &AppHandle) -> tauri::Result<String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let label = format!("popup-{id}");
        WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
            .title("QuickTranslate")
            .inner_size(INITIAL_WIDTH, INITIAL_HEIGHT)
            .min_inner_size(240.0, 72.0)
            .decorations(false)
            .shadow(false)
            // Transparent so the page can draw its own rounded corners without a shadow.
            .transparent(true)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(true)
            .focused(false)
            .visible(false)
            .additional_browser_args(BROWSER_ARGS)
            .build()?;
        if let Some(window) = app.get_webview_window(&label) {
            disable_transitions(&window);
        }
        self.slots.lock().unwrap().push(Slot {
            label: label.clone(),
            visible: false,
            pinned: false,
            cancel: None,
            view: PopupView::default(),
        });
        Ok(label)
    }

    /// Keep one hidden, already-loaded window ready.
    pub fn ensure_spare(&self, app: &AppHandle) {
        let has_spare = self.slots.lock().unwrap().iter().any(|s| !s.visible);
        if !has_spare && let Err(err) = self.create_window(app) {
            crate::logger::log(&format!("popup create failed: {err}"));
        }
    }

    /// Pick the window for a new translation and give it a fresh job.
    pub fn acquire(
        &self,
        app: &AppHandle,
        new_window_each_time: bool,
        job: u64,
        cancel: CancellationToken,
        base_view: PopupView,
    ) -> tauri::Result<String> {
        let reuse = {
            let slots = self.slots.lock().unwrap();
            let visible_unpinned = (!new_window_each_time)
                .then(|| {
                    slots
                        .iter()
                        .rev()
                        .find(|s| s.visible && !s.pinned)
                        .map(|s| s.label.clone())
                })
                .flatten();
            visible_unpinned.or_else(|| slots.iter().find(|s| !s.visible).map(|s| s.label.clone()))
        };
        let label = match reuse {
            Some(label) => label,
            None => self.create_window(app)?,
        };
        let was_visible = {
            let mut slots = self.slots.lock().unwrap();
            let slot = slots.iter_mut().find(|s| s.label == label).expect("slot");
            if let Some(old) = slot.cancel.replace(cancel) {
                old.cancel();
            }
            let was_visible = slot.visible;
            slot.visible = true;
            slot.view = PopupView {
                job,
                pinned: slot.pinned,
                ..base_view
            };
            was_visible
        };
        // Reset size and position before the page hears about the new job, so it
        // measures the reset window rather than the previous translation's size.
        if !was_visible && let Some(window) = app.get_webview_window(&label) {
            place_near_cursor(&window);
        }
        self.emit(app, &label);
        if let Some(window) = app.get_webview_window(&label) {
            show_without_focus(&window);
        }
        Ok(label)
    }

    /// Change a popup's view if it still shows `job`, then push it to the window.
    pub fn update(
        &self,
        app: &AppHandle,
        label: &str,
        job: u64,
        change: impl FnOnce(&mut PopupView),
    ) {
        let changed = {
            let mut slots = self.slots.lock().unwrap();
            match slots
                .iter_mut()
                .find(|s| s.label == label && s.view.job == job)
            {
                Some(slot) => {
                    change(&mut slot.view);
                    true
                }
                None => false,
            }
        };
        if changed {
            self.emit(app, label);
        }
    }

    fn emit(&self, app: &AppHandle, label: &str) {
        if let Some(view) = self.snapshot(label) {
            let _ = app.emit_to(label, VIEW_EVENT, view);
        }
    }

    pub fn snapshot(&self, label: &str) -> Option<PopupView> {
        self.slots
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.label == label)
            .map(|s| s.view.clone())
    }

    pub fn close(&self, app: &AppHandle, label: &str) {
        {
            let mut slots = self.slots.lock().unwrap();
            if let Some(slot) = slots.iter_mut().find(|s| s.label == label) {
                if let Some(cancel) = slot.cancel.take() {
                    cancel.cancel();
                }
                slot.visible = false;
                slot.pinned = false;
                slot.view = PopupView::default();
            }
        }
        if let Some(window) = app.get_webview_window(label) {
            hide_window(&window);
        }
        self.emit(app, label);
    }

    pub fn set_pinned(&self, app: &AppHandle, label: &str, pinned: bool) {
        {
            let mut slots = self.slots.lock().unwrap();
            if let Some(slot) = slots.iter_mut().find(|s| s.label == label) {
                slot.pinned = pinned;
                slot.view.pinned = pinned;
            }
        }
        self.emit(app, label);
    }

    pub fn set_font(&self, app: &AppHandle, font_size: f64) {
        let labels: Vec<String> = {
            let mut slots = self.slots.lock().unwrap();
            slots.iter_mut().for_each(|s| s.view.font_size = font_size);
            slots.iter().map(|s| s.label.clone()).collect()
        };
        labels.iter().for_each(|label| self.emit(app, label));
    }
}

fn place_near_cursor(window: &tauri::WebviewWindow) {
    let _ = window.set_size(tauri::LogicalSize::new(INITIAL_WIDTH, INITIAL_HEIGHT));
    let Ok(cursor) = window.cursor_position() else {
        return;
    };
    let Ok(Some(monitor)) = window.monitor_from_point(cursor.x, cursor.y) else {
        return;
    };
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let width = (INITIAL_WIDTH * scale) as i32;
    let height = (MAX_AUTO_HEIGHT * scale) as i32;
    let gap = (14.0 * scale) as i32;
    let (left, top) = (area.position.x, area.position.y);
    let (right, bottom) = (left + area.size.width as i32, top + area.size.height as i32);
    let mut x = cursor.x as i32 + gap;
    let mut y = cursor.y as i32 + gap;
    if x + width > right {
        x = (cursor.x as i32 - gap - width).max(left);
    }
    if y + height > bottom {
        y = (bottom - height).max(top);
    }
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
}

#[cfg(windows)]
fn show_without_focus(window: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_TOPMOST, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        ShowWindow,
    };
    match window.hwnd() {
        Ok(handle) => unsafe {
            let hwnd = HWND(handle.0);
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
        },
        Err(_) => {
            let _ = window.show();
        }
    }
}

/// Windows are shown with raw ShowWindow (to avoid stealing focus), so Tauri
/// still thinks they are hidden and its own hide() is a no-op. Hide the same way.
/// Turn off the Windows open/close fade so the popup appears and disappears at once.
#[cfg(windows)]
fn disable_transitions(window: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
    use windows::core::BOOL;
    if let Ok(handle) = window.hwnd() {
        let disabled = BOOL::from(true);
        unsafe {
            let _ = DwmSetWindowAttribute(
                HWND(handle.0),
                DWMWA_TRANSITIONS_FORCEDISABLED,
                &disabled as *const BOOL as *const _,
                std::mem::size_of::<BOOL>() as u32,
            );
        }
    }
}

#[cfg(not(windows))]
fn disable_transitions(_window: &tauri::WebviewWindow) {}

#[cfg(windows)]
fn hide_window(window: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    match window.hwnd() {
        Ok(handle) => unsafe {
            let _ = ShowWindow(HWND(handle.0), SW_HIDE);
        },
        Err(_) => {
            let _ = window.hide();
        }
    }
}

#[cfg(not(windows))]
fn hide_window(window: &tauri::WebviewWindow) {
    let _ = window.hide();
}

#[cfg(not(windows))]
fn show_without_focus(window: &tauri::WebviewWindow) {
    let _ = window.show();
}
