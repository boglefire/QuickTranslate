//! Region selection: a dimmed, click-to-drag overlay on every monitor.
//!
//! One overlay window per monitor is created ahead of time and kept hidden,
//! so the hotkey shows it instantly. Each window covers exactly one monitor,
//! so its CSS pixels map to physical pixels with a single scale factor.
//!
//! The screen is frozen first, as in Snipaste: every monitor is captured at
//! once and its overlay, an opaque window, shows that still picture with the
//! dim and the selection drawn over it. Nothing behind has to be composited
//! through a transparent window while dragging, and the region is cut from
//! the very picture the user selected on.

use crate::capture::{self, Region};
use crate::engine::{self, Engine};
use crate::logger;
use crate::popup::{BROWSER_ARGS, Popups};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const RESET_EVENT: &str = "qt://overlay-reset";
const CLEAR_EVENT: &str = "qt://overlay-clear";
/// Where the overlays load their still pictures (the `qtshot` scheme).
pub const SHOT_ORIGIN: &str = "http://qtshot.localhost";
/// The selection rectangle in the receiving overlay's CSS pixels (or null).
pub const DRAG_EVENT: &str = "qt://overlay-drag";
/// Drags smaller than this (physical px) are treated as a stray click.
const MIN_SIZE: i32 = 6;

#[derive(Default)]
pub struct Overlays {
    labels: Mutex<Vec<String>>,
    active: AtomicBool,
    last_region: Mutex<Option<Region>>,
    /// Where the drag started, in physical virtual-desktop pixels.
    drag_start: Mutex<Option<(i32, i32)>>,
    /// Overlays that currently show part of the selection.
    drag_sent: Mutex<std::collections::HashSet<String>>,
    /// Each monitor's still picture, by overlay label.
    frozen: Mutex<Vec<Still>>,
    /// The window that had the keyboard focus before the selection, to give
    /// it back when the selection closes.
    previous_focus: Mutex<isize>,
    /// Overlays still painting their picture; all are revealed together.
    painting: Mutex<std::collections::HashSet<String>>,
    /// The overlay to give keyboard focus (under the cursor), for Esc.
    focus: Mutex<Option<String>>,
    /// Bumped on every start and end, so late work for an old one is dropped.
    session: AtomicU64,
}

struct Still {
    label: String,
    rect: Region,
    /// The pixels regions are cut from (exact, never re-encoded).
    image: Arc<capture::Rgba>,
    /// What the overlay shows: horizontal strips, encoded in parallel.
    strips: Vec<Strip>,
}

struct Strip {
    top: u32,
    rows: u32,
    jpeg: Arc<Vec<u8>>,
}

/// A monitor's picture and the strips the overlay shows of it.
type Frozen = (Arc<capture::Rgba>, Vec<Strip>);

/// Strips per monitor picture: encoding a 4K JPEG whole takes over 100 ms.
const STRIPS: u32 = 8;

#[derive(Clone, serde::Serialize)]
struct Reset {
    /// This overlay's still picture, as strips from top to bottom.
    shots: Vec<ShotStrip>,
}

#[derive(Clone, serde::Serialize)]
struct ShotStrip {
    url: String,
    /// Position and height as fractions of the window height.
    top: f64,
    height: f64,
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

    /// Freeze the screen and wait for the user to drag a region on it.
    pub fn begin(&self, app: &AppHandle) {
        if self.active.swap(true, Ordering::SeqCst) {
            return;
        }
        self.prepare(app);
        *self.drag_start.lock().unwrap() = None;
        let session = self.session.fetch_add(1, Ordering::SeqCst) + 1;
        logger::log(&format!(
            "region selection requested ({} MB)",
            logger::private_mb()
        ));
        *self.previous_focus.lock().unwrap() = crate::win::foreground();
        crate::hotkey::set_selecting(true);
        let app = app.clone();
        // Off the hotkey's thread: the capture takes some milliseconds.
        std::thread::spawn(move || app.state::<Overlays>().freeze(&app, session));
    }

    /// Capture every monitor at once, then lay each overlay on its monitor
    /// with that picture. An overlay shows itself once its picture is painted.
    fn freeze(&self, app: &AppHandle, session: u64) {
        let started = Instant::now();
        let monitors = app.available_monitors().unwrap_or_default();
        let labels = self.labels.lock().unwrap().clone();
        let rects: Vec<Region> = monitors
            .iter()
            .map(|m| Region {
                x: m.position().x,
                y: m.position().y,
                width: m.size().width as i32,
                height: m.size().height as i32,
            })
            .collect();
        // Translation popups stay out of the picture, as out of a capture.
        let popups = app.state::<Popups>();
        popups.exclude_from_capture(app, true);
        // Desktop duplication first (fast); GDI for any monitor it misses.
        let duplicated = if std::env::var("QT_NO_DXGI").is_ok() {
            vec![None; rects.len()]
        } else {
            crate::dxgi::grab_monitors(&rects)
        };
        let dup_ms = started.elapsed().as_millis();
        let grabs: Vec<Result<Frozen, String>> = std::thread::scope(|scope| {
            let handles: Vec<_> = rects
                .iter()
                .zip(duplicated)
                .map(|(&rect, duplicated)| {
                    scope.spawn(move || {
                        let t0 = Instant::now();
                        let (image, how) = match duplicated {
                            Some(image) => (image, "duplicated"),
                            None => (Arc::new(capture::grab(rect)?), "GDI"),
                        };
                        logger::log(&format!(
                            "monitor at ({},{}) {how} in {dup_ms}+{}ms",
                            rect.x,
                            rect.y,
                            t0.elapsed().as_millis()
                        ));
                        Ok((image, Vec::new()))
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|_| Err("capture panicked".into())))
                .collect()
        });
        popups.exclude_from_capture(app, false);
        let mut stills = Vec::new();
        for ((label, rect), grabbed) in labels.iter().zip(&rects).zip(grabs) {
            match grabbed {
                Ok((image, strips)) => stills.push(Still {
                    label: label.clone(),
                    rect: *rect,
                    image,
                    strips,
                }),
                Err(err) => logger::log(&format!("screen freeze failed on {label}: {err}")),
            }
        }
        if stills.is_empty() {
            self.hide_all(app);
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                engine::show_message(&handle, "화면을 캡처하지 못했습니다.")
            });
            return;
        }
        let cursor = app.cursor_position().ok();
        let focus = stills
            .iter()
            .find(|s| {
                cursor.is_some_and(|c| {
                    let (x, y) = (c.x as i32, c.y as i32);
                    x >= s.rect.x
                        && y >= s.rect.y
                        && x < s.rect.x + s.rect.width
                        && y < s.rect.y + s.rect.height
                })
            })
            .or(stills.first())
            .map(|s| s.label.clone());
        {
            let mut frozen = self.frozen.lock().unwrap();
            if !self.active.load(Ordering::SeqCst) || self.session.load(Ordering::SeqCst) != session
            {
                return;
            }
            *self.focus.lock().unwrap() = focus;
            *frozen = stills;
        }
        logger::log(&format!(
            "screen frozen ({} monitors) in {}ms",
            rects.len(),
            started.elapsed().as_millis()
        ));
        for (label, rect) in labels.iter().zip(&rects) {
            let Some(window) = app.get_webview_window(label) else {
                continue;
            };
            let image = self
                .frozen
                .lock()
                .unwrap()
                .iter()
                .find(|s| &s.label == label)
                .map(|s| s.image.clone());
            let Some(image) = image else {
                crate::win::hide(&window);
                continue;
            };
            // Position first: moving onto a monitor with another DPI may
            // rescale the window, so the size is applied after it.
            let _ = window.set_position(tauri::PhysicalPosition::new(rect.x, rect.y));
            let _ = window.set_size(tauri::PhysicalSize::new(
                rect.width as u32,
                rect.height as u32,
            ));
            // Shown but cloaked: it draws the new picture off screen and is
            // revealed only once every monitor's is painted, so nothing stale
            // or half-drawn ever flashes.
            crate::win::set_cloaked(&window, true);
            crate::win::show_no_activate(&window, Some((rect.x, rect.y)));
            self.painting.lock().unwrap().insert(label.clone());
            // The raw pixels go to the page through shared memory (no
            // encoding or decoding); JPEG strips are the fallback.
            let posted = post_picture(&window, image.clone(), session);
            if let Err(err) = posted {
                logger::log(&format!(
                    "shared picture failed on {label}: {err}; using JPEG"
                ));
                self.send_strips(&window, label, *rect, &image, session);
            }
        }
        // Reveal anyway if a page never reports back.
        let handle = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            let overlays = handle.state::<Overlays>();
            if overlays.active.load(Ordering::SeqCst)
                && overlays.session.load(Ordering::SeqCst) == session
                && !overlays.painting.lock().unwrap().is_empty()
            {
                logger::log("region overlays revealed before painting finished");
                overlays.painting.lock().unwrap().clear();
                let inner = handle.clone();
                let _ = handle.run_on_main_thread(move || inner.state::<Overlays>().reveal(&inner));
            }
        });
        for label in labels.iter().skip(rects.len()) {
            if let Some(window) = app.get_webview_window(label) {
                crate::win::hide(&window);
            }
        }
    }

    /// Fallback: send the picture as JPEG strips the page loads by URL.
    fn send_strips(
        &self,
        window: &WebviewWindow,
        label: &str,
        rect: Region,
        image: &capture::Rgba,
        session: u64,
    ) {
        let strips = match encode_strips(image) {
            Ok(strips) => strips,
            Err(err) => {
                logger::log(&format!("still picture encode failed: {err}"));
                return;
            }
        };
        let total = rect.height.max(1) as f64;
        let reset = Reset {
            shots: strips
                .iter()
                .enumerate()
                .map(|(i, s)| ShotStrip {
                    url: format!("{SHOT_ORIGIN}/{label}/{i}?n={session}"),
                    top: s.top as f64 / total,
                    height: s.rows as f64 / total,
                })
                .collect(),
        };
        if let Some(still) = self
            .frozen
            .lock()
            .unwrap()
            .iter_mut()
            .find(|s| s.label == label)
        {
            still.strips = strips;
        }
        let _ = window.emit_to(label, RESET_EVENT, reset);
    }

    /// An overlay painted its still picture: show it (the one under the
    /// cursor takes keyboard focus, for Esc).
    pub fn ready(&self, window: &WebviewWindow) {
        if !self.active.load(Ordering::SeqCst) {
            return;
        }
        let label = window.label().to_string();
        let all_painted = {
            let mut painting = self.painting.lock().unwrap();
            painting.remove(&label) && painting.is_empty()
        };
        if all_painted {
            self.reveal(window.app_handle());
        }
    }

    /// Uncloak every overlay at once; the one under the cursor takes the
    /// keyboard focus, for Esc.
    fn reveal(&self, app: &AppHandle) {
        if !self.active.load(Ordering::SeqCst) {
            return;
        }
        let labels: Vec<String> = self
            .frozen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.label.clone())
            .collect();
        let focus = self.focus.lock().unwrap().clone();
        for label in &labels {
            if let Some(window) = app.get_webview_window(label) {
                crate::win::set_cloaked(&window, false);
            }
        }
        if let Some(window) = focus.and_then(|l| app.get_webview_window(&l)) {
            crate::win::show_activate(&window);
            logger::log(&format!("region selection started on {}", window.label()));
        }
    }

    /// One strip of an overlay's still picture.
    pub fn shot_jpeg(&self, label: &str, index: usize) -> Option<Arc<Vec<u8>>> {
        let frozen = self.frozen.lock().unwrap();
        let still = frozen.iter().find(|s| s.label == label)?;
        still.strips.get(index).map(|s| s.jpeg.clone())
    }

    pub fn cancel(&self, app: &AppHandle) {
        self.hide_all(app);
        logger::log("region selection cancelled");
    }

    fn hide_all(&self, app: &AppHandle) {
        for label in self.labels.lock().unwrap().iter() {
            if let Some(window) = app.get_webview_window(label) {
                crate::win::hide(&window);
                crate::win::set_cloaked(&window, false);
                // Let the page drop its still picture (tens of MB decoded).
                let _ = window.emit_to(label.as_str(), CLEAR_EVENT, ());
            }
        }
        self.painting.lock().unwrap().clear();
        // The overlays had the focus: hand it back to the app the user was in,
        // so keys (Esc for the popup, typing) do not go to a hidden window.
        let was_active = self.active.swap(false, Ordering::SeqCst);
        if was_active {
            crate::win::restore_foreground(std::mem::take(
                &mut *self.previous_focus.lock().unwrap(),
            ));
        }
        crate::hotkey::set_selecting(false);
        self.session.fetch_add(1, Ordering::SeqCst);
        *self.drag_start.lock().unwrap() = None;
        self.frozen.lock().unwrap().clear();
        logger::log(&format!("overlays hidden ({} MB)", logger::private_mb()));
    }

    /// The mouse went down on an overlay, at CSS point (x, y) of that window.
    pub fn drag_begin(&self, window: &WebviewWindow, x: f64, y: f64) {
        if !self.active.load(Ordering::SeqCst) {
            return;
        }
        let start = to_physical(window, x, y);
        *self.drag_start.lock().unwrap() = Some(start);
        self.drag_sent.lock().unwrap().clear();
        watch_release(window.app_handle().clone());
    }

    /// Send each overlay the part of the selection it shows, in its CSS pixels.
    fn show_drag(&self, app: &AppHandle, start: (i32, i32), now: (i32, i32)) {
        let region = Region::from_corners(start.0, start.1, now.0, now.1);
        let labels = self.labels.lock().unwrap().clone();
        for label in labels {
            let Some(window) = app.get_webview_window(&label) else {
                continue;
            };
            let scale = window.scale_factor().unwrap_or(1.0);
            let origin = window.outer_position().unwrap_or_default();
            let size = window.outer_size().unwrap_or_default();
            let inside = region.x < origin.x + size.width as i32
                && region.x + region.width > origin.x
                && region.y < origin.y + size.height as i32
                && region.y + region.height > origin.y;
            // Whether the cursor is on this overlay's monitor: off it, the
            // page gets no pointer events and must draw from this rectangle.
            let here = now.0 >= origin.x
                && now.1 >= origin.y
                && now.0 < origin.x + size.width as i32
                && now.1 < origin.y + size.height as i32;
            let rect = inside.then(|| {
                serde_json::json!({
                    "left": (region.x - origin.x) as f64 / scale,
                    "top": (region.y - origin.y) as f64 / scale,
                    "width": region.width as f64 / scale,
                    "height": region.height as f64 / scale,
                })
            });
            let payload = serde_json::json!({ "rect": rect, "here": here });
            // An overlay the selection is not on needs one null, not one per move.
            let mut sent = self.drag_sent.lock().unwrap();
            let was_inside = sent.contains(&label);
            if !inside && !was_inside {
                continue;
            }
            if inside {
                sent.insert(label.clone());
            } else {
                sent.remove(&label);
            }
            drop(sent);
            let _ = window.emit_to(label.as_str(), DRAG_EVENT, payload);
        }
    }

    /// The button came up but no overlay reported it (a drag that crossed to
    /// another monitor): finish at the real cursor position.
    fn release_without_event(&self, app: &AppHandle) {
        if self.drag_start.lock().unwrap().is_none() {
            return;
        }
        logger::log("region drag ended outside the overlays");
        self.drag_end(app);
    }

    /// The mouse was released: the region ends at the real cursor.
    ///
    /// The page's button-up point is not used: once a drag leaves its monitor
    /// WebView2 reports it pinned or clamped (clientX reads 0 on a monitor at
    /// negative x), and a drag that ends on another monitor may report none.
    pub fn drag_end(&self, app: &AppHandle) {
        let Some((x1, y1)) = self.drag_start.lock().unwrap().take() else {
            return;
        };
        let Some((x2, y2)) = cursor(app) else {
            return;
        };
        let region = Region::from_corners(x1, y1, x2, y2);
        // Cut the region from the still pictures the user selected on.
        let still = {
            let frozen = self.frozen.lock().unwrap();
            let parts: Vec<(Region, &capture::Rgba)> =
                frozen.iter().map(|s| (s.rect, s.image.as_ref())).collect();
            (!parts.is_empty()).then(|| capture::compose(&parts, region))
        };
        self.hide_all(app);
        if region.width < MIN_SIZE || region.height < MIN_SIZE {
            logger::log("region selection too small; ignored");
            return;
        }
        *self.last_region.lock().unwrap() = Some(region);
        match still {
            Some(image) => translate_still(app, region, image),
            None => capture_and_translate(app, region, true),
        }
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
        let mut shown: Option<(i32, i32)> = None;
        while started.elapsed() < Duration::from_secs(120) {
            std::thread::sleep(Duration::from_millis(4));
            if !overlays.active.load(Ordering::SeqCst) {
                return;
            }
            let Some(start) = *overlays.drag_start.lock().unwrap() else {
                return;
            };
            // Draw the rectangle on every monitor from the real cursor: the
            // page's own pointer points go wrong once the drag leaves it.
            if let Some(now) = cursor(&app)
                && shown != Some(now)
            {
                shown = Some(now);
                overlays.show_drag(&app, start, now);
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
        // Opaque: it shows a still picture of its monitor, so nothing behind
        // has to be composited through it.
        .background_color(tauri::window::Color(0, 0, 0, 255))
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

/// Serve `qtshot://<label>`: that overlay's still picture.
pub fn serve_shot(
    app: &AppHandle,
    request: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    // /<label>/<strip>
    let path = request.uri().path().trim_start_matches('/');
    let (label, index) = path.rsplit_once('/').unwrap_or((path, "0"));
    let index = index.parse().unwrap_or(0);
    match app.state::<Overlays>().shot_jpeg(label, index) {
        Some(bytes) => tauri::http::Response::builder()
            .header("Content-Type", "image/jpeg")
            .header("Cache-Control", "no-store")
            .body(bytes.as_ref().clone())
            .unwrap_or_default(),
        None => tauri::http::Response::builder()
            .status(404)
            .body(Vec::new())
            .unwrap_or_default(),
    }
}

/// Hand a monitor's picture to its overlay page through WebView2 shared
/// memory; the page draws it on a canvas and releases the memory.
#[cfg(windows)]
fn post_picture(
    window: &WebviewWindow,
    image: Arc<capture::Rgba>,
    session: u64,
) -> Result<(), String> {
    let (done, result) = std::sync::mpsc::channel();
    window
        .with_webview(move |webview| {
            let _ = done.send(unsafe { post_shared(&webview, &image, session) });
        })
        .map_err(|e| e.to_string())?;
    result
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "no answer from the webview".to_string())?
}

#[cfg(windows)]
unsafe fn post_shared(
    webview: &tauri::webview::PlatformWebview,
    image: &capture::Rgba,
    session: u64,
) -> Result<(), String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_WRITE, ICoreWebView2_17, ICoreWebView2Environment12,
    };
    use windows_core_062::{Interface, PCWSTR};
    let e = |err: windows_core_062::Error| err.to_string();
    unsafe {
        let environment: ICoreWebView2Environment12 = webview.environment().cast().map_err(e)?;
        let buffer = environment
            .CreateSharedBuffer(image.pixels.len() as u64)
            .map_err(e)?;
        let mut memory: *mut u8 = std::ptr::null_mut();
        buffer.Buffer(&mut memory).map_err(e)?;
        if memory.is_null() {
            return Err("no shared memory".into());
        }
        std::ptr::copy_nonoverlapping(image.pixels.as_ptr(), memory, image.pixels.len());
        let core: ICoreWebView2_17 = webview
            .controller()
            .CoreWebView2()
            .map_err(e)?
            .cast()
            .map_err(e)?;
        let json = format!(
            r#"{{"session":{session},"width":{},"height":{}}}"#,
            image.width, image.height
        );
        let wide: Vec<u16> = json.encode_utf16().chain(std::iter::once(0)).collect();
        // Read-write: the page only reads, but a read-only buffer crashes the
        // page process should anything write to it.
        core.PostSharedBufferToScript(
            &buffer,
            COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_WRITE,
            PCWSTR(wide.as_ptr()),
        )
        .map_err(e)?;
        // Our reference goes; the memory lives until the page releases it.
        Ok(())
    }
}

#[cfg(not(windows))]
fn post_picture(
    _window: &WebviewWindow,
    _image: Arc<capture::Rgba>,
    _session: u64,
) -> Result<(), String> {
    Err("shared memory needs WebView2".into())
}

/// Encode a monitor picture as JPEG strips, one thread each.
fn encode_strips(image: &capture::Rgba) -> Result<Vec<Strip>, String> {
    let per = image.height.div_ceil(STRIPS).max(1);
    let bands: Vec<(u32, u32)> = (0..image.height)
        .step_by(per as usize)
        .map(|top| (top, per.min(image.height - top)))
        .collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = bands
            .iter()
            .map(|&(top, rows)| scope.spawn(move || capture::jpeg_rows(image, top, rows, 90)))
            .collect();
        bands
            .iter()
            .zip(handles)
            .map(|(&(top, rows), h)| {
                let jpeg = h.join().map_err(|_| "jpeg panicked".to_string())??;
                Ok(Strip {
                    top,
                    rows,
                    jpeg: Arc::new(jpeg),
                })
            })
            .collect()
    })
}

/// Encode a region cut from the still picture and translate it.
fn translate_still(app: &AppHandle, region: Region, image: capture::Rgba) {
    app.state::<Engine>().warm_up();
    let app = app.clone();
    std::thread::spawn(move || {
        let started = Instant::now();
        match capture::encode(&image) {
            Ok(image) => {
                logger::log(&format!(
                    "region {}x{} at ({},{}) cut from the still screen in {}ms",
                    region.width,
                    region.height,
                    region.x,
                    region.y,
                    started.elapsed().as_millis()
                ));
                dump(&image);
                let handle = app.clone();
                // The popup opens where the mouse was released, as Ctrl+C+C
                // opens it at the mouse.
                let _ =
                    app.run_on_main_thread(move || engine::translate_image(&handle, image, None));
            }
            Err(err) => logger::log(&format!("region encode failed: {err}")),
        }
    });
}

/// Diagnostics: QT_CAPTURE_DUMP=<file.png> keeps the last capture.
fn dump(image: &capture::PngImage) {
    if let Ok(path) = std::env::var("QT_CAPTURE_DUMP") {
        use base64::Engine as _;
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&image.base64) {
            let _ = std::fs::write(path, bytes);
        }
    }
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
                dump(&image);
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
