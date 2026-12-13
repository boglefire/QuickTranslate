mod clipboard;
mod engine;
mod hotkey;
mod lang;
mod logger;
mod openrouter;
mod popup;
mod secrets;
mod settings;

use engine::Engine;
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
        clipboard::Captured::Image => "image",
        clipboard::Captured::Empty => "empty",
    };
    logger::log(&format!("clipboard captured={kind}"));
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || match captured {
        clipboard::Captured::Text(text) => engine::translate_text(&handle, text),
        clipboard::Captured::Image => {
            engine::show_message(&handle, "이미지 번역은 다음 단계에서 연결됩니다.")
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
fn foreground_is_ours() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    pid == std::process::id()
}

#[cfg(not(windows))]
fn foreground_is_ours() -> bool {
    false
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
            "quit" => app.exit(0),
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
        .invoke_handler(tauri::generate_handler![
            debug_log,
            popup_snapshot,
            popup_close,
            popup_set_pinned,
            set_font_size
        ])
        .setup(move |app| {
            logger::log(&format!(
                "QuickTranslate {} starting",
                env!("CARGO_PKG_VERSION")
            ));
            let handle = app.handle().clone();
            build_tray(&handle)?;
            handle.state::<Popups>().ensure_spare(&handle);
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
