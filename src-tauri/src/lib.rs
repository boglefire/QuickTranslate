mod capture;
mod claude;
mod clipboard;
mod codex;
mod engine;
mod hotkey;
mod lang;
mod logger;
mod openrouter;
mod overlay;
mod popup;
mod provider;
mod secrets;
mod settings;
mod sse;
mod win;

use engine::Engine;
use overlay::Overlays;
use popup::{PopupView, Popups};
use std::time::Duration;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, WebviewWindow};

#[tauri::command]
fn debug_log(message: String) {
    logger::log(&format!("ui: {message}"));
}

#[tauri::command]
fn popup_snapshot(window: WebviewWindow, popups: tauri::State<Popups>) -> Option<PopupView> {
    popups.snapshot(window.label())
}

#[tauri::command]
fn popup_close(window: WebviewWindow, app: AppHandle, popups: tauri::State<Popups>) {
    popups.close(&app, window.label());
}

#[tauri::command]
fn popup_set_pinned(
    window: WebviewWindow,
    app: AppHandle,
    popups: tauri::State<Popups>,
    pinned: bool,
) {
    popups.set_pinned(&app, window.label(), pinned);
}

#[tauri::command]
fn set_font_size(
    app: AppHandle,
    engine: tauri::State<Engine>,
    popups: tauri::State<Popups>,
    size: f64,
) {
    let size = size.clamp(11.0, 32.0);
    let snapshot = {
        let mut settings = engine.settings.lock().unwrap();
        settings.font_size = size;
        settings.clone()
    };
    if let Err(err) = settings::save(&snapshot) {
        logger::log(&format!("settings save failed: {err}"));
    }
    popups.set_font(&app, size);
}

#[tauri::command]
fn overlay_select(
    window: WebviewWindow,
    app: AppHandle,
    overlays: tauri::State<Overlays>,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
) {
    overlays.select(&app, &window, [x1, y1, x2, y2]);
}

#[tauri::command]
fn overlay_cancel(app: AppHandle, overlays: tauri::State<Overlays>) {
    overlays.cancel(&app);
}

fn translate_clipboard_now(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let captured = clipboard::capture_after_copy(Duration::ZERO);
        deliver(&app, captured);
    });
}

fn deliver(app: &AppHandle, captured: clipboard::Captured) {
    let kind = match &captured {
        clipboard::Captured::Text(_) => "text",
        clipboard::Captured::Image(_) => "image",
        clipboard::Captured::Empty => "empty",
    };
    logger::log(&format!("clipboard captured={kind}"));
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || match captured {
        clipboard::Captured::Text(text) => engine::translate_text(&handle, text),
        clipboard::Captured::Image(rgba) => {
            // PNG encoding of a large screenshot takes a moment; keep it off the UI thread.
            std::thread::spawn(move || match capture::encode(&rgba) {
                Ok(image) => {
                    let app = handle.clone();
                    let _ = handle
                        .run_on_main_thread(move || engine::translate_image(&app, image, None));
                }
                Err(err) => logger::log(&format!("clipboard image encode failed: {err}")),
            });
        }
        clipboard::Captured::Empty => {}
    });
}

fn start_hotkey(app: &AppHandle, interval_ms: u64) {
    let (sender, receiver) = std::sync::mpsc::channel();
    hotkey::set_interval(interval_ms);
    hotkey::start(sender);
    let app = app.clone();
    std::thread::Builder::new()
        .name("qt-hotkey-events".into())
        .spawn(move || {
            for event in receiver {
                match event {
                    hotkey::HotkeyEvent::FirstCopy => {
                        logger::log("hotkey first copy");
                        app.state::<Engine>().warm_up();
                    }
                    // Copying inside our own popup must not translate the translation.
                    hotkey::HotkeyEvent::DoubleCopy if foreground_is_ours() => {
                        logger::log("double copy inside popup ignored");
                    }
                    hotkey::HotkeyEvent::EscapePopup => {
                        let handle = app.clone();
                        let _ = app.run_on_main_thread(move || {
                            handle.state::<Popups>().close_last_shown(&handle)
                        });
                    }
                    hotkey::HotkeyEvent::MouseDown(x, y) => {
                        let handle = app.clone();
                        let _ = app.run_on_main_thread(move || {
                            handle
                                .state::<Popups>()
                                .close_unpinned_outside(&handle, x, y)
                        });
                    }
                    hotkey::HotkeyEvent::DoubleCopy => {
                        let captured = clipboard::capture_after_copy(Duration::from_millis(120));
                        deliver(&app, captured);
                    }
                }
            }
        })
        .expect("hotkey event thread");
}

#[cfg(windows)]
pub(crate) fn foreground_is_ours() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    pid == std::process::id()
}

#[cfg(not(windows))]
pub(crate) fn foreground_is_ours() -> bool {
    false
}

/// Region and repeat-region hotkeys (RegisterHotKey via the global-shortcut plugin).
fn register_shortcuts(app: &AppHandle) {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
    let (region, repeat) = {
        let settings = app.state::<Engine>().settings.lock().unwrap().clone();
        (settings.region_hotkey, settings.repeat_hotkey)
    };
    let parse = |text: &str| -> Option<Shortcut> {
        match text.parse::<Shortcut>() {
            Ok(shortcut) => Some(shortcut),
            Err(err) => {
                logger::log(&format!("hotkey '{text}' invalid: {err}"));
                None
            }
        }
    };
    let region_key = parse(&region);
    let repeat_key = parse(&repeat);
    let plugin = tauri_plugin_global_shortcut::Builder::new()
        .with_handler(move |app, shortcut, event| {
            if event.state() != ShortcutState::Pressed {
                return;
            }
            if Some(*shortcut) == region_key {
                app.state::<Engine>().warm_up();
                app.state::<Overlays>().begin(app);
            } else if Some(*shortcut) == repeat_key {
                app.state::<Overlays>().repeat(app);
            }
        })
        .build();
    if let Err(err) = app.plugin(plugin) {
        logger::log(&format!("global shortcut plugin failed: {err}"));
        return;
    }
    for (name, key) in [(region.as_str(), region_key), (repeat.as_str(), repeat_key)] {
        if let Some(key) = key {
            match app.global_shortcut().register(key) {
                Ok(()) => logger::log(&format!("hotkey {name} registered")),
                // Usually another app already owns the combination.
                Err(err) => logger::log(&format!("hotkey {name} not registered: {err}")),
            }
        }
    }
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let translate = MenuItem::with_id(app, "translate", "클립보드 번역", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "종료", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[&translate, &PredefinedMenuItem::separator(app)?, &quit],
    )?;
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("QuickTranslate 2")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "translate" => translate_clipboard_now(app),
            "quit" => {
                codex::shutdown();
                app.exit(0)
            }
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let settings = settings::load();
    let interval = settings.trigger_interval_ms;
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|_app, _args, _cwd| {}))
        .manage(Engine::new(settings))
        .manage(Popups::default())
        .manage(Overlays::default())
        .invoke_handler(tauri::generate_handler![
            debug_log,
            popup_snapshot,
            popup_close,
            popup_set_pinned,
            set_font_size,
            overlay_select,
            overlay_cancel
        ])
        .setup(move |app| {
            logger::log(&format!(
                "QuickTranslate {} starting",
                env!("CARGO_PKG_VERSION")
            ));
            let handle = app.handle().clone();
            build_tray(&handle)?;
            handle.state::<Popups>().ensure_spare(&handle);
            handle.state::<Overlays>().prepare(&handle);
            register_shortcuts(&handle);
            handle.state::<Engine>().warm_up();
            start_hotkey(&handle, interval);
            if let Ok(text) = std::env::var("QT_DEBUG_TEXT") {
                let delayed = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(1500));
                    let _ = delayed
                        .clone()
                        .run_on_main_thread(move || engine::translate_text(&delayed, text));
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building QuickTranslate")
        .run(|_app, event| {
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                // Closing every popup must not quit the tray app.
                if code.is_none() {
                    api.prevent_exit();
                }
            }
        });
}
