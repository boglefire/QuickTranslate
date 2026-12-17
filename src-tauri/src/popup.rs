//! Translation popup windows.
//!
//! A hidden spare window is always kept loaded so a translation can be shown
//! instantly. Rust owns each popup's view state; every change sends the whole
//! view to that window, and a freshly loaded window asks for a snapshot, so no
//! update can be lost while a page is still loading.

use serde::Serialize;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio_util::sync::CancellationToken;

use crate::capture::Region;

/// Text popups need no GPU process; one renderer serves every popup.
/// (Tauri's own defaults are kept in the --disable-features list.)
pub const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
    --disable-gpu --renderer-process-limit=1";
pub const VIEW_EVENT: &str = "qt://view";
const INITIAL_HEIGHT: f64 = 84.0;

/// Default window size from the settings: (width, tallest auto height).
#[derive(Clone, Copy)]
struct Size {
    width: f64,
    max_height: f64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PopupView {
    pub job: u64,
    /// idle | waiting | streaming | done | error
    pub status: String,
    pub target_label: String,
    /// The source is an image (the model chooses the direction).
    pub image: bool,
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
    /// Tallest the page grows the window on its own.
    pub max_height: f64,
    pub line_height: f64,
    /// Estimated USD for the translation shown (None: unknown or plan-billed).
    pub cost: Option<f64>,
    /// The same source translated by other model/effort pairs, side by side.
    pub columns: Vec<Column>,
}

/// One comparison translation in a popup.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Column {
    pub id: u64,
    pub model: String,
    pub effort: Option<String>,
    /// waiting | streaming | done | error
    pub status: String,
    pub text: String,
    pub first_ms: Option<u64>,
    pub total_ms: Option<u64>,
    pub error: Option<String>,
    pub cost: Option<f64>,
}

struct Slot {
    label: String,
    visible: bool,
    pinned: bool,
    cancel: Option<CancellationToken>,
    view: PopupView,
    /// What the popup translated, kept for comparisons.
    source: Option<Arc<crate::engine::Source>>,
}

#[derive(Default)]
pub struct Popups {
    slots: Mutex<Vec<Slot>>,
    /// The popup that appeared most recently, for Esc.
    last_shown: Mutex<Option<String>>,
    next_id: AtomicU32,
}

impl Popups {
    fn create_window(&self, app: &AppHandle) -> tauri::Result<String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let label = format!("popup-{id}");
        WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
            .title("QuickTranslate")
            .inner_size(620.0, INITIAL_HEIGHT)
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
            .initialization_script(crate::win::theme_script(&theme_setting(app)))
            .additional_browser_args(BROWSER_ARGS)
            .build()?;
        if let Some(window) = app.get_webview_window(&label) {
            crate::win::disable_transitions(&window);
        }
        self.slots.lock().unwrap().push(Slot {
            label: label.clone(),
            visible: false,
            pinned: false,
            cancel: None,
            view: PopupView::default(),
            source: None,
        });
        Ok(label)
    }

    /// Keep every popup out of screen captures while a region is grabbed.
    pub fn exclude_from_capture(&self, app: &AppHandle, exclude: bool) {
        let labels: Vec<String> = self
            .slots
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.label.clone())
            .collect();
        for label in labels {
            if let Some(window) = app.get_webview_window(&label) {
                crate::win::exclude_from_capture(&window, exclude);
            }
        }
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
        settings: &crate::settings::Settings,
        job: u64,
        cancel: CancellationToken,
        base_view: PopupView,
        anchor: Option<Region>,
    ) -> tauri::Result<String> {
        let reuse = {
            let slots = self.slots.lock().unwrap();
            let visible_unpinned = (!settings.new_window_each_time)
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
            if !was_visible {
                slot.pinned = settings.pin_new_popups;
            }
            slot.visible = true;
            slot.source = None;
            slot.view = PopupView {
                job,
                pinned: slot.pinned,
                max_height: settings.popup_max_height,
                ..base_view
            };
            was_visible
        };
        // Reset size and position before the page hears about the new job, so it
        // measures the reset window rather than the previous translation's size.
        // A reused window stays where the user left it, unless the new text or
        // region is on another monitor: then it follows to that monitor.
        if let Some(window) = app.get_webview_window(&label)
            && (!was_visible || !same_monitor(&window, anchor))
        {
            let size = Size {
                width: settings.popup_width,
                max_height: settings.popup_max_height,
            };
            match anchor {
                Some(region) => place_near_region(&window, region, size),
                None => place_near_cursor(&window, size),
            }
        }
        self.emit(app, &label);
        if let Some(window) = app.get_webview_window(&label) {
            crate::win::show_no_activate(&window);
        }
        crate::logger::log(&format!("job={job} popup shown ({label})"));
        crate::hotkey::watch_mouse(true);
        *self.last_shown.lock().unwrap() = Some(label.clone());
        crate::hotkey::arm_escape();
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

    /// Remember what a popup's job translated, for comparisons.
    pub fn set_source(&self, label: &str, job: u64, source: Arc<crate::engine::Source>) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots
            .iter_mut()
            .find(|s| s.label == label && s.view.job == job)
        {
            slot.source = Some(source);
        }
    }

    /// The popup's job, source and cancel token (closing the popup cancels).
    pub fn source(
        &self,
        label: &str,
    ) -> Option<(u64, Arc<crate::engine::Source>, CancellationToken)> {
        let slots = self.slots.lock().unwrap();
        let slot = slots.iter().find(|s| s.label == label && s.visible)?;
        Some((slot.view.job, slot.source.clone()?, slot.cancel.clone()?))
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
            let mut last = self.last_shown.lock().unwrap();
            if last.as_deref() == Some(label) {
                *last = None;
                crate::hotkey::disarm_escape();
            }
        }
        {
            let mut slots = self.slots.lock().unwrap();
            if let Some(slot) = slots.iter_mut().find(|s| s.label == label) {
                if let Some(cancel) = slot.cancel.take() {
                    cancel.cancel();
                }
                slot.visible = false;
                slot.pinned = false;
                slot.source = None;
                slot.view = PopupView::default();
            }
        }
        if let Some(window) = app.get_webview_window(label) {
            crate::win::hide(&window);
        }
        self.emit(app, label);
        if !self.slots.lock().unwrap().iter().any(|s| s.visible) {
            crate::hotkey::watch_mouse(false);
            crate::hotkey::disarm_escape();
        }
    }

    /// Esc pressed while the newest popup had not been clicked away from.
    pub fn close_last_shown(&self, app: &AppHandle) {
        let label = self.last_shown.lock().unwrap().take();
        if let Some(label) = label {
            self.close(app, &label);
        }
    }

    /// Close every unpinned popup when a click lands outside all popups.
    pub fn close_unpinned_outside(&self, app: &AppHandle, x: i32, y: i32) {
        let (unpinned, visible): (Vec<String>, Vec<String>) = {
            let slots = self.slots.lock().unwrap();
            let visible: Vec<&Slot> = slots.iter().filter(|s| s.visible).collect();
            (
                visible
                    .iter()
                    .filter(|s| !s.pinned)
                    .map(|s| s.label.clone())
                    .collect(),
                visible.iter().map(|s| s.label.clone()).collect(),
            )
        };
        if unpinned.is_empty() {
            return;
        }
        let inside_any = visible.iter().any(|label| {
            app.get_webview_window(label).is_some_and(|window| {
                let (Ok(pos), Ok(size)) = (window.outer_position(), window.outer_size()) else {
                    return false;
                };
                x >= pos.x
                    && y >= pos.y
                    && x < pos.x + size.width as i32
                    && y < pos.y + size.height as i32
            })
        });
        // Our own settings and model picker (opened from a popup) are not "outside".
        let inside_own = [
            crate::windows_ui::SETTINGS,
            crate::windows_ui::PICKER,
            crate::windows_ui::HISTORY,
        ]
        .iter()
        .filter_map(|label| app.get_webview_window(label))
        .filter(|window| window.is_visible().unwrap_or(false))
        .any(|window| {
            let (Ok(pos), Ok(size)) = (window.outer_position(), window.outer_size()) else {
                return false;
            };
            x >= pos.x
                && y >= pos.y
                && x < pos.x + size.width as i32
                && y < pos.y + size.height as i32
        });
        if inside_any || inside_own {
            return;
        }
        for label in unpinned {
            self.close(app, &label);
        }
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

    pub fn set_max_height(&self, app: &AppHandle, max_height: f64) {
        let labels: Vec<String> = {
            let mut slots = self.slots.lock().unwrap();
            slots
                .iter_mut()
                .for_each(|s| s.view.max_height = max_height);
            slots.iter().map(|s| s.label.clone()).collect()
        };
        labels.iter().for_each(|label| self.emit(app, label));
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

/// Whether the window is on the monitor of the region (or else the cursor).
fn same_monitor(window: &tauri::WebviewWindow, anchor: Option<Region>) -> bool {
    let point = match anchor {
        Some(r) => Some(((r.x + r.width / 2) as f64, (r.y + r.height / 2) as f64)),
        None => window.cursor_position().ok().map(|c| (c.x, c.y)),
    };
    let Some((x, y)) = point else {
        return true;
    };
    let target = window.monitor_from_point(x, y).ok().flatten();
    let current = window.current_monitor().ok().flatten();
    match (target, current) {
        (Some(a), Some(b)) => a.position() == b.position(),
        _ => true,
    }
}

/// Put a region translation beside the region: below it, else to its right,
/// else to its left, so the popup does not cover the text it translates.
fn place_near_region(window: &tauri::WebviewWindow, region: Region, size: Size) {
    let _ = window.set_size(tauri::LogicalSize::new(size.width, INITIAL_HEIGHT));
    let center_x = region.x + region.width / 2;
    let center_y = region.y + region.height / 2;
    let Ok(Some(monitor)) = window.monitor_from_point(center_x as f64, center_y as f64) else {
        place_near_cursor(window, size);
        return;
    };
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    // Keep the window inside the work area even when set wider than it.
    let width = ((size.width * scale) as i32).min(area.size.width as i32);
    let height = ((size.max_height * scale) as i32).min(area.size.height as i32);
    let gap = (10.0 * scale) as i32;
    let (left, top) = (area.position.x, area.position.y);
    let (right, bottom) = (left + area.size.width as i32, top + area.size.height as i32);
    let clamp_x = |x: i32| x.min(right - width).max(left);
    let clamp_y = |y: i32| y.min(bottom - height).max(top);
    let below = region.y + region.height + gap;
    let (x, y) = if below + height <= bottom {
        (clamp_x(region.x), below)
    } else if region.x + region.width + gap + width <= right {
        (region.x + region.width + gap, clamp_y(region.y))
    } else if region.x - gap - width >= left {
        (region.x - gap - width, clamp_y(region.y))
    } else {
        (clamp_x(region.x), clamp_y(below))
    };
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
}

fn place_near_cursor(window: &tauri::WebviewWindow, size: Size) {
    let _ = window.set_size(tauri::LogicalSize::new(size.width, INITIAL_HEIGHT));
    let Ok(cursor) = window.cursor_position() else {
        return;
    };
    let Ok(Some(monitor)) = window.monitor_from_point(cursor.x, cursor.y) else {
        return;
    };
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    // Keep the window inside the work area even when set wider than it.
    let width = ((size.width * scale) as i32).min(area.size.width as i32);
    let height = ((size.max_height * scale) as i32).min(area.size.height as i32);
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

pub fn theme_setting(app: &AppHandle) -> String {
    app.state::<crate::engine::Engine>()
        .settings
        .lock()
        .unwrap()
        .theme
        .clone()
}
