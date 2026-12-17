//! Region selection: a dimmed, click-to-drag overlay on every monitor.
//!
//! One overlay window per monitor is created ahead of time and kept hidden,
//! so the hotkey shows it instantly. Each window covers exactly one monitor,
//! so its CSS pixels map to physical pixels with a single scale factor.

use crate::capture::{self, Region};
use crate::engine::{self, Engine};
use crate::logger;
use crate::popup::{BROWSER_ARGS, Popups};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const RESET_EVENT: &str = "qt://overlay-reset";
/// Drags smaller than this (physical px) are treated as a stray click.
const MIN_SIZE: i32 = 6;

#[derive(Default)]
pub struct Overlays {
    labels: Mutex<Vec<String>>,
    active: AtomicBool,
    last_region: Mutex<Option<Region>>,
    /// Where the drag started, in physical virtual-desktop pixels.
    drag_start: Mutex<Option<(i32, i32)>>,
}

impl Overlays {
    /// Make sure there is one hidden overlay per monitor.
    pub fn prepare(&self, app: &AppHandle) {
        let monitors = app.available_monitors().unwrap_or_default();
        let mut labels = self.labels.lock().unwrap();
        while labels.len() < monitors.len().max(1) {
            let label = format!("overlay-{}", labels.len() + 1);
            match create_window(app, &label) {
                Ok(()) => labels.push(label),
                Err(err) => {
                    logger::log(&format!("overlay create failed: {err}"));
                    return;
                }
            }
        }
    }

    /// Dim every monitor and wait for the user to drag a region.
    pub fn begin(&self, app: &AppHandle) {
        if self.active.swap(true, Ordering::SeqCst) {
            return;
        }
        self.prepare(app);
        *self.drag_start.lock().unwrap() = None;
        let monitors = app.available_monitors().unwrap_or_default();
        let labels = self.labels.lock().unwrap().clone();
        let cursor = app.cursor_position().ok();
        let mut focus: Option<WebviewWindow> = None;
        for (index, label) in labels.iter().enumerate() {
            let Some(window) = app.get_webview_window(label) else {
                continue;
            };
            let Some(monitor) = monitors.get(index) else {
                crate::win::hide(&window);
                continue;
            };
            let position = *monitor.position();
            let size = *monitor.size();
            // Position first: moving onto a monitor with another DPI may rescale
            // the window, so the size is applied after it.
            let _ = window.set_position(position);
            let _ = window.set_size(size);
            let _ = window.emit_to(label.as_str(), RESET_EVENT, ());
            let under_cursor = cursor.is_some_and(|c| {
                c.x >= position.x as f64
                    && c.y >= position.y as f64
                    && c.x < (position.x + size.width as i32) as f64
                    && c.y < (position.y + size.height as i32) as f64
            });
            if under_cursor {
                focus = Some(window.clone());
            } else {
                crate::win::show_no_activate(&window);
            }
        }
        // The monitor under the cursor gets keyboard focus, for Esc.
        let focus = focus.or_else(|| {
            labels
                .first()
                .and_then(|label| app.get_webview_window(label))
        });
        if let Some(window) = focus {
            crate::win::show_activate(&window);
        }
        logger::log("region selection started");
    }

    pub fn cancel(&self, app: &AppHandle) {
        self.hide_all(app);
        logger::log("region selection cancelled");
    }

    fn hide_all(&self, app: &AppHandle) {
        for label in self.labels.lock().unwrap().iter() {
            if let Some(window) = app.get_webview_window(label) {
                crate::win::hide(&window);
            }
        }
        self.active.store(false, Ordering::SeqCst);
        *self.drag_start.lock().unwrap() = None;
    }

    /// The mouse went down on an overlay, at CSS point (x, y) of that window.
    pub fn drag_begin(&self, window: &WebviewWindow, x: f64, y: f64) {
        if !self.active.load(Ordering::SeqCst) {
            return;
        }
        let start = to_physical(window, x, y);
        *self.drag_start.lock().unwrap() = Some(start);
        watch_release(window.app_handle().clone());
    }

    /// The button came up but no overlay reported it (a drag that crossed to
    /// another monitor): finish at the real cursor position.
    fn release_without_event(&self, app: &AppHandle) {
        if self.drag_start.lock().unwrap().is_none() {
            return;
        }
        // Take the label out first: drag_end locks `labels` again.
        let first = self.labels.lock().unwrap().first().cloned();
        if let Some(window) = first.and_then(|label| app.get_webview_window(&label)) {
            logger::log("region drag ended outside the overlays; using the cursor");
            self.drag_end(app, &window, 0.0, 0.0, true);
        }
    }

    /// The mouse was released, at CSS point (x, y) of the overlay that saw it.
    ///
    /// Once a drag leaves its monitor, WebView2 pins the point to that window's
    /// edge (clientX reads 0 on a monitor at negative x), so a point on the
    /// edge is replaced by the real cursor position.
    pub fn drag_end(&self, app: &AppHandle, window: &WebviewWindow, x: f64, y: f64, edge: bool) {
        let Some((x1, y1)) = self.drag_start.lock().unwrap().take() else {
            return;
        };
        let end = if edge {
            cursor(app)
        } else {
            Some(to_physical(window, x, y))
        };
        let Some((x2, y2)) = end else {
            return;
        };
        let region = Region::from_corners(x1, y1, x2, y2);
        self.hide_all(app);
        if region.width < MIN_SIZE || region.height < MIN_SIZE {
            logger::log("region selection too small; ignored");
            return;
        }
        *self.last_region.lock().unwrap() = Some(region);
        capture_and_translate(app, region, true);
    }

    /// Translate the last region again; with none yet, start a selection.
    pub fn repeat(&self, app: &AppHandle) {
        let last = *self.last_region.lock().unwrap();
        match last {
            Some(region) => capture_and_translate(app, region, false),
            None => self.begin(app),
        }
    }
}

/// Watch the left button during a drag. WebView2 can drop the button-up when
/// the drag ends on another monitor's overlay; then this finishes the drag.
#[cfg(windows)]
fn watch_release(app: AppHandle) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    // GetAsyncKeyState reads the physical buttons; the primary one is the
    // right button when the user swapped them.
    let primary = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
        VK_RBUTTON
    } else {
        VK_LBUTTON
    };
    std::thread::spawn(move || {
        let overlays = app.state::<Overlays>();
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(120) {
            std::thread::sleep(Duration::from_millis(15));
            if !overlays.active.load(Ordering::SeqCst)
                || overlays.drag_start.lock().unwrap().is_none()
            {
                return;
            }
            let down = unsafe { GetAsyncKeyState(primary.0 as i32) } as u16 & 0x8000 != 0;
            if !down {
                // Give the page's own button-up (exact point) a moment first.
                std::thread::sleep(Duration::from_millis(120));
                overlays.release_without_event(&app);
                return;
            }
        }
    });
}

#[cfg(not(windows))]
fn watch_release(_app: AppHandle) {}

/// A CSS point of an overlay window, in physical virtual-desktop pixels.
fn to_physical(window: &WebviewWindow, x: f64, y: f64) -> (i32, i32) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let origin = window.outer_position().unwrap_or_default();
    (
        origin.x + (x * scale).round() as i32,
        origin.y + (y * scale).round() as i32,
    )
}

fn cursor(app: &AppHandle) -> Option<(i32, i32)> {
    app.cursor_position()
        .ok()
        .map(|p| (p.x.round() as i32, p.y.round() as i32))
}

fn create_window(app: &AppHandle, label: &str) -> tauri::Result<()> {
    let window = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .title("QuickTranslate 영역 선택")
        .decorations(false)
        .shadow(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .visible(false)
        .initialization_script(crate::win::theme_script(&crate::popup::theme_setting(app)))
        .additional_browser_args(BROWSER_ARGS)
        .build()?;
    crate::win::disable_transitions(&window);
    Ok(())
}

/// Grab the region off-thread and hand the PNG to the engine.
fn capture_and_translate(app: &AppHandle, region: Region, after_overlay: bool) {
    app.state::<Engine>().warm_up();
    let app = app.clone();
    std::thread::spawn(move || {
        let popups = app.state::<Popups>();
        popups.exclude_from_capture(&app, true);
        // Let the compositor drop the overlay (and apply the exclusion) first.
        std::thread::sleep(Duration::from_millis(if after_overlay { 70 } else { 40 }));
        let started = Instant::now();
        let grabbed = capture::grab(region);
        popups.exclude_from_capture(&app, false);
        let image = grabbed.and_then(|rgba| capture::encode(&rgba));
        match image {
            Ok(image) => {
                logger::log(&format!(
                    "region {}x{} at ({},{}) captured in {}ms",
                    region.width,
                    region.height,
                    region.x,
                    region.y,
                    started.elapsed().as_millis()
                ));
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    engine::translate_image(&handle, image, Some(region))
                });
            }
            Err(err) => {
                logger::log(&format!("region capture failed: {err}"));
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    engine::show_message(&handle, "화면을 캡처하지 못했습니다.")
                });
            }
        }
    });
}
