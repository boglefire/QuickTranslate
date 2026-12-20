mod autostart;
mod capture;
mod claude;
mod clipboard;
mod codex;
mod dxgi;
mod engine;
#[cfg(test)]
mod eval;
mod history;
mod hotkey;
mod identity;
mod lang;
mod logger;
mod models;
mod openrouter;
mod overlay;
mod popup;
mod provider;
mod secrets;
mod settings;
mod settings_io;
mod sse;
mod updater;
mod win;
mod windows_ui;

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

/// Translate this popup's source with another model/effort, beside it.
#[tauri::command]
fn compare_run(
    window: WebviewWindow,
    app: AppHandle,
    model: String,
    effort: Option<String>,
) -> Result<(), String> {
    engine::compare(
        &app,
        window.label(),
        settings::ModelChoice::new(&model, effort.as_deref()),
    )
}

/// The tray's update item, relabelled when a newer version is found.
struct UpdateItem(MenuItem<tauri::Wry>);

pub(crate) fn set_update_label(app: &AppHandle, version: Option<&str>) {
    if let Some(item) = app.try_state::<UpdateItem>() {
        let text = match version {
            Some(v) => format!("업데이트 설치 (v{v})"),
            None => "업데이트 확인".to_string(),
        };
        let _ = item.0.set_text(text);
    }
}

#[derive(serde::Serialize)]
struct UpdateStatus {
    current: String,
    available: Option<String>,
}

#[tauri::command]
fn update_status(updates: tauri::State<updater::Updates>) -> UpdateStatus {
    UpdateStatus {
        current: updater::current_version(),
        available: updates
            .available
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.version.clone()),
    }
}

#[tauri::command]
async fn update_check(app: AppHandle) -> Result<UpdateStatus, String> {
    let found = updater::refresh(&app).await?;
    Ok(UpdateStatus {
        current: updater::current_version(),
        available: found.map(|r| r.version),
    })
}

/// Install the update found by the last check, then exit for the new EXE.
#[tauri::command]
async fn update_install(app: AppHandle) -> Result<(), String> {
    let release = app
        .state::<updater::Updates>()
        .available
        .lock()
        .unwrap()
        .clone()
        .ok_or("설치할 업데이트가 없습니다")?;
    updater::install(&app, &release).await?;
    codex::shutdown();
    app.exit(0);
    Ok(())
}

/// Tray "업데이트": check, ask, install.
fn update_from_tray(app: &AppHandle) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let say = |text: String, kind: MessageDialogKind| {
            app.dialog()
                .message(text)
                .title("QuickTranslate 업데이트")
                .kind(kind)
                .show(|_| {});
        };
        let found = match updater::refresh(&app).await {
            Ok(found) => found,
            Err(err) => return say(err, MessageDialogKind::Error),
        };
        let Some(release) = found else {
            return say(
                format!("최신 버전입니다 ({}).", updater::current_version()),
                MessageDialogKind::Info,
            );
        };
        let question = app.clone();
        let text = format!(
            "QuickTranslate {}이(가) 나왔습니다 (지금 {}).\n받은 파일의 크기와 SHA-256을 확인한 뒤 바꾸고 다시 시작합니다.",
            release.version,
            updater::current_version()
        );
        let yes = tauri::async_runtime::spawn_blocking(move || {
            question
                .dialog()
                .message(text)
                .title("QuickTranslate 업데이트")
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "업데이트".into(),
                    "나중에".into(),
                ))
                .blocking_show()
        })
        .await
        .unwrap_or(false);
        if !yes {
            return;
        }
        match updater::install(&app, &release).await {
            Ok(()) => {
                codex::shutdown();
                app.exit(0);
            }
            Err(err) => say(err, MessageDialogKind::Error),
        }
    });
}

#[tauri::command]
fn history_list(history: tauri::State<history::History>) -> Vec<history::Summary> {
    history.list()
}

#[tauri::command]
fn history_open(app: AppHandle, history: tauri::State<history::History>, id: u64) {
    if let Some(entry) = history.get(id) {
        engine::show_saved(&app, &entry);
    }
}

#[tauri::command]
fn history_clear(history: tauri::State<history::History>) {
    history.clear();
}

#[tauri::command]
fn model_info(id: String) -> Option<models::ModelInfo> {
    models::lookup(&id)
}

#[tauri::command]
fn compare_remove(window: WebviewWindow, app: AppHandle, id: u64) {
    engine::remove_column(&app, window.label(), id);
}

#[derive(serde::Serialize)]
struct CompareContext {
    favorites: Vec<settings::ModelChoice>,
    primary: settings::ModelChoice,
    image: bool,
}

#[tauri::command]
fn compare_context(
    window: WebviewWindow,
    engine: tauri::State<Engine>,
    popups: tauri::State<Popups>,
) -> CompareContext {
    let settings = engine.settings.lock().unwrap();
    let image = popups
        .source(window.label())
        .is_some_and(|(_, source, _)| source.is_image());
    CompareContext {
        favorites: settings.favorites.clone(),
        primary: if image {
            settings
                .image_model
                .clone()
                .unwrap_or_else(|| settings.primary.clone())
        } else {
            settings.primary.clone()
        },
        image,
    }
}

/// Make a compared pair the default (the image model for image sources).
#[tauri::command]
fn compare_make_default(
    app: AppHandle,
    model: String,
    effort: Option<String>,
    image: bool,
) -> Result<settings::ModelChoice, String> {
    let choice = settings::ModelChoice::new(&model, effort.as_deref());
    let saved = windows_ui::change_settings(&app, |s| {
        if image {
            s.image_model = Some(choice.clone());
        } else {
            s.primary = choice.clone();
        }
    })?;
    logger::log(&format!(
        "default set from popup: {model} {effort:?} image={image}"
    ));
    Ok(if image {
        saved.image_model.unwrap_or(saved.primary)
    } else {
        saved.primary
    })
}

/// Star or unstar a model/effort pair; returns the favorites.
#[tauri::command]
fn favorite_toggle(
    app: AppHandle,
    model: String,
    effort: Option<String>,
) -> Result<Vec<settings::ModelChoice>, String> {
    let choice = settings::ModelChoice::new(&model, effort.as_deref());
    let saved = windows_ui::change_settings(&app, |s| {
        let before = s.favorites.len();
        s.favorites
            .retain(|f| !(f.model == choice.model && f.effort == choice.effort));
        if s.favorites.len() == before {
            s.favorites.push(choice.clone());
        }
    })?;
    Ok(saved.favorites)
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
fn overlay_down(window: WebviewWindow, overlays: tauri::State<Overlays>, x: f64, y: f64) {
    overlays.drag_begin(&window, x, y);
}

#[tauri::command]
fn overlay_up(app: AppHandle, overlays: tauri::State<Overlays>) {
    overlays.drag_end(&app);
}

#[tauri::command]
fn overlay_ready(window: WebviewWindow, overlays: tauri::State<Overlays>, timing: Option<String>) {
    if let Some(timing) = timing {
        logger::log(&format!("{} painted: {timing}", window.label()));
    }
    overlays.ready(&window);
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
                    hotkey::HotkeyEvent::EscapeSelection => {
                        let handle = app.clone();
                        let _ = app
                            .run_on_main_thread(move || handle.state::<Overlays>().cancel(&handle));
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
                        logger::log("hotkey double copy");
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
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible,
    };
    let window = unsafe { GetForegroundWindow() };
    // A hidden window of ours (a region overlay just closed) gets no keys.
    if !unsafe { IsWindowVisible(window) }.as_bool() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid == std::process::id()
}

#[cfg(not(windows))]
pub(crate) fn foreground_is_ours() -> bool {
    false
}

/// Region and repeat-region hotkeys (RegisterHotKey via the global-shortcut
/// plugin). The handler reads the registered keys, so settings can change them.
fn register_shortcuts(app: &AppHandle) {
    use tauri_plugin_global_shortcut::ShortcutState;
    let plugin = tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, shortcut, event| {
            if event.state() != ShortcutState::Pressed {
                return;
            }
            let keys = app.state::<windows_ui::Shortcuts>();
            let region = *keys.region.lock().unwrap();
            let repeat = *keys.repeat.lock().unwrap();
            if Some(*shortcut) == region {
                app.state::<Engine>().warm_up();
                app.state::<Overlays>().begin(app);
            } else if Some(*shortcut) == repeat {
                app.state::<Overlays>().repeat(app);
            }
        })
        .build();
    if let Err(err) = app.plugin(plugin) {
        logger::log(&format!("global shortcut plugin failed: {err}"));
        return;
    }
    let settings = app.state::<Engine>().settings.lock().unwrap().clone();
    if let Err(err) =
        windows_ui::apply_shortcuts(app, &settings.region_hotkey, &settings.repeat_hotkey)
    {
        logger::log(&format!("hotkeys: {err}"));
    }
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let translate = MenuItem::with_id(app, "translate", "클립보드 번역", true, None::<&str>)?;
    let region = MenuItem::with_id(app, "region", "영역 번역", true, None::<&str>)?;
    let recent = MenuItem::with_id(app, "history", "최근 번역", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "설정", true, None::<&str>)?;
    let update = MenuItem::with_id(app, "update", "업데이트 확인", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "종료", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &translate,
            &region,
            &PredefinedMenuItem::separator(app)?,
            &recent,
            &settings,
            &PredefinedMenuItem::separator(app)?,
            &update,
            &quit,
        ],
    )?;
    app.manage(UpdateItem(update.clone()));
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("QuickTranslate 2")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let tauri::tray::TrayIconEvent::DoubleClick { .. } = event {
                windows_ui::open_settings(tray.app_handle());
            }
        })
        .on_menu_event(|app, event| match event.id.as_ref() {
            "translate" => translate_clipboard_now(app),
            "region" => {
                app.state::<Engine>().warm_up();
                app.state::<Overlays>().begin(app);
            }
            "settings" => windows_ui::open_settings(app),
            "history" => windows_ui::open_history(app),
            "update" => update_from_tray(app),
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
    // Network streaming needs only a couple of workers; the default would
    // start one per CPU core (32 here) and keep them all for the app's life.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("qt-async")
        .enable_all()
        .build()
        .expect("async runtime");
    tauri::async_runtime::set(runtime.handle().clone());
    // Lives as long as the app.
    std::mem::forget(runtime);
    updater::wait_for_previous();
    identity::migrate();
    let settings = settings::load();
    openrouter::set_routing(&settings.routing);
    let run_at_login = settings.run_at_login;
    let interval = settings.trigger_interval_ms;
    tauri::Builder::default()
        .register_uri_scheme_protocol("qtshot", |ctx, request| {
            overlay::serve_shot(ctx.app_handle(), &request)
        })
        .plugin(tauri_plugin_single_instance::init(|_app, _args, _cwd| {}))
        .plugin(tauri_plugin_dialog::init())
        .manage(Engine::new(settings))
        .manage(Popups::default())
        .manage(Overlays::default())
        .manage(models::Models::default())
        .manage(history::History::default())
        .manage(settings_io::PendingImport::default())
        .manage(updater::Updates::default())
        .manage(windows_ui::Shortcuts::default())
        .manage(windows_ui::PickerSlot::default())
        .invoke_handler(tauri::generate_handler![
            debug_log,
            popup_snapshot,
            popup_close,
            popup_set_pinned,
            compare_run,
            compare_remove,
            model_info,
            history_list,
            history_open,
            history_clear,
            update_status,
            update_check,
            update_install,
            settings_io::settings_export,
            settings_io::settings_import_preview,
            settings_io::settings_import_apply,
            compare_context,
            compare_make_default,
            favorite_toggle,
            set_font_size,
            overlay_down,
            overlay_up,
            overlay_ready,
            overlay_cancel,
            windows_ui::settings_get,
            windows_ui::settings_save,
            windows_ui::key_set,
            windows_ui::models_catalog,
            windows_ui::models_speeds,
            windows_ui::picker_open,
            windows_ui::picker_context,
            windows_ui::picker_choose,
            windows_ui::favorite_model,
            windows_ui::shortcuts_pause,
            windows_ui::window_ready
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
            dxgi::warm_up();
            register_shortcuts(&handle);
            handle.state::<Engine>().warm_up();
            start_hotkey(&handle, interval);
            // Keep model facts (prices, efforts, defaults) current without
            // opening the picker: refresh when the list is over 6 hours old.
            let refresher = handle.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    let client = refresher.state::<Engine>().client.clone();
                    refresher
                        .state::<models::Models>()
                        .catalog(&client, false)
                        .await;
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                }
            });
            std::thread::spawn(move || autostart::apply(run_at_login));
            // Look for a new version shortly after start, then every 6 hours.
            let checker = handle.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_secs(20)).await;
                loop {
                    if let Err(err) = updater::refresh(&checker).await {
                        logger::log(&format!("update check failed: {err}"));
                    }
                    tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
                }
            });
            if std::env::var("QT_OPEN_SETTINGS").is_ok() {
                windows_ui::open_settings(&handle);
            }
            if std::env::var("QT_OPEN_HISTORY").is_ok() {
                windows_ui::open_history(&handle);
            }
            if std::env::var("QT_DEBUG_CLIPBOARD").is_ok() {
                let delayed = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(1500));
                    translate_clipboard_now(&delayed);
                });
            }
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
