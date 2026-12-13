//! The settings window and the model picker: their windows and commands.

use crate::engine::Engine;
use crate::models::{Catalog, Models, Speed};
use crate::popup::{BROWSER_ARGS, Popups};
use crate::settings::{self, Settings};
use crate::{hotkey, logger, secrets};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

pub const SETTINGS: &str = "settings";
pub const PICKER: &str = "models";

/// The region and repeat-region hotkeys currently registered.
#[derive(Default)]
pub struct Shortcuts {
    pub region: Mutex<Option<Shortcut>>,
    pub repeat: Mutex<Option<Shortcut>>,
}

/// Which model slot the open picker fills ("primary", "fallback", "image").
#[derive(Default)]
pub struct PickerSlot(Mutex<String>);

fn parse_shortcut(text: &str) -> Result<Shortcut, String> {
    text.parse::<Shortcut>()
        .map_err(|_| format!("단축키 '{text}'를 이해하지 못했습니다"))
}

/// Register the two region hotkeys, replacing the current ones. On failure
/// the previous hotkeys stay registered.
pub fn apply_shortcuts(app: &AppHandle, region: &str, repeat: &str) -> Result<(), String> {
    let region_key = parse_shortcut(region)?;
    let repeat_key = parse_shortcut(repeat)?;
    if region_key == repeat_key {
        return Err("영역 번역과 같은 영역 다시 번역에 같은 키를 쓸 수 없습니다".into());
    }
    let state = app.state::<Shortcuts>();
    let old = [*state.region.lock().unwrap(), *state.repeat.lock().unwrap()];
    let shortcuts = app.global_shortcut();
    for key in old.iter().flatten() {
        let _ = shortcuts.unregister(*key);
    }
    let mut registered = Vec::new();
    for (name, key) in [(region, region_key), (repeat, repeat_key)] {
        if let Err(err) = shortcuts.register(key) {
            logger::log(&format!("hotkey {name} not registered: {err}"));
            for key in registered {
                let _ = shortcuts.unregister(key);
            }
            for key in old.iter().flatten() {
                let _ = shortcuts.register(*key);
            }
            // Usually another app already owns the combination.
            return Err(format!(
                "{name}는 다른 프로그램이 쓰고 있어 등록하지 못했습니다"
            ));
        }
        registered.push(key);
    }
    *state.region.lock().unwrap() = Some(region_key);
    *state.repeat.lock().unwrap() = Some(repeat_key);
    logger::log(&format!("hotkeys registered: {region}, {repeat}"));
    Ok(())
}

/// While the settings window records a new hotkey, the registered ones are
/// released so pressing them reaches the window instead of starting a capture.
#[tauri::command]
pub fn shortcuts_pause(app: AppHandle, keys: tauri::State<Shortcuts>, paused: bool) {
    let shortcuts = app.global_shortcut();
    for key in [*keys.region.lock().unwrap(), *keys.repeat.lock().unwrap()]
        .into_iter()
        .flatten()
    {
        let result = if paused {
            shortcuts.unregister(key)
        } else {
            shortcuts.register(key)
        };
        if let Err(err) = result {
            logger::log(&format!("hotkey pause={paused} failed: {err}"));
        }
    }
}

fn open_window(app: &AppHandle, label: &str, title: &str, size: (f64, f64)) {
    if let Some(window) = app.get_webview_window(label) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    // Created hidden and shown once the page has painted: a webview shows a
    // blank white surface until its first frame, which flashes on dark themes.
    let built = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .title(title)
        .inner_size(size.0, size.1)
        .min_inner_size(420.0, 360.0)
        .center()
        .visible(false)
        .background_color(window_background())
        .additional_browser_args(BROWSER_ARGS)
        .on_page_load(|window, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                reveal(&window);
            }
        })
        .build();
    match built {
        Ok(window) => {
            if label == PICKER {
                // Hide rather than close, so the next open is instant.
                let handle = window.clone();
                window.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = handle.hide();
                    }
                });
            }
            // Never leave the window hidden if the load event is missed.
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(1500));
                if !window.is_visible().unwrap_or(true) {
                    reveal(&window);
                }
            });
        }
        Err(err) => logger::log(&format!("{label} window failed: {err}")),
    }
}

fn reveal(window: &tauri::WebviewWindow) {
    let _ = window.show();
    let _ = window.set_focus();
}

/// The page background for the system theme, so even the first frame matches.
fn window_background() -> tauri::window::Color {
    if crate::win::apps_use_dark_theme() {
        tauri::window::Color(0x23, 0x23, 0x25, 0xff)
    } else {
        tauri::window::Color(0xfb, 0xfb, 0xfa, 0xff)
    }
}

pub fn open_settings(app: &AppHandle) {
    open_window(app, SETTINGS, "QuickTranslate 설정", (600.0, 760.0));
}

#[derive(Serialize)]
pub struct SettingsState {
    settings: Settings,
    /// Which providers have a key stored (values never leave Rust).
    keys: BTreeMap<String, bool>,
}

fn key_name(provider: &str) -> Result<&'static str, String> {
    match provider {
        "openrouter" => Ok(secrets::OPENROUTER),
        "deepseek" => Ok(secrets::DEEPSEEK),
        "claude" => Ok(secrets::CLAUDE),
        other => Err(format!("unknown provider {other}")),
    }
}

fn key_status() -> BTreeMap<String, bool> {
    ["openrouter", "deepseek", "claude"]
        .into_iter()
        .map(|p| {
            let stored = key_name(p).ok().and_then(secrets::read).is_some();
            (p.to_string(), stored)
        })
        .collect()
}

#[tauri::command]
pub fn settings_get(engine: tauri::State<Engine>) -> SettingsState {
    SettingsState {
        settings: engine.settings.lock().unwrap().clone(),
        keys: key_status(),
    }
}

/// Save and apply new settings. Hotkeys that cannot be registered are
/// reported and the old ones kept; everything else is saved.
#[tauri::command]
pub fn settings_save(
    app: AppHandle,
    engine: tauri::State<Engine>,
    popups: tauri::State<Popups>,
    mut settings: Settings,
) -> Result<(), String> {
    let current = engine.settings.lock().unwrap().clone();
    settings.font_size = settings.font_size.clamp(11.0, 32.0);
    settings.line_height = settings.line_height.clamp(1.0, 2.4);
    settings.trigger_interval_ms = settings.trigger_interval_ms.clamp(200, 2000);
    settings.first_token_timeout_s = settings.first_token_timeout_s.clamp(1, 120);
    settings.stall_timeout_s = settings.stall_timeout_s.clamp(1, 300);
    settings.max_concurrent = settings.max_concurrent.clamp(1, 8);
    let mut hotkey_error = None;
    let hotkeys_changed = settings.region_hotkey != current.region_hotkey
        || settings.repeat_hotkey != current.repeat_hotkey;
    if hotkeys_changed
        && let Err(err) = apply_shortcuts(&app, &settings.region_hotkey, &settings.repeat_hotkey)
    {
        settings.region_hotkey = current.region_hotkey.clone();
        settings.repeat_hotkey = current.repeat_hotkey.clone();
        hotkey_error = Some(err);
    }
    settings::save(&settings).map_err(|e| format!("설정을 저장하지 못했습니다: {e}"))?;
    hotkey::set_interval(settings.trigger_interval_ms);
    if settings.font_size != current.font_size || settings.line_height != current.line_height {
        popups.set_font(&app, settings.font_size);
    }
    engine.apply(settings);
    match hotkey_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

#[tauri::command]
pub fn key_set(provider: String, value: String) -> Result<BTreeMap<String, bool>, String> {
    secrets::write(key_name(&provider)?, &value)
        .map_err(|e| format!("키를 저장하지 못했습니다: {e}"))?;
    logger::log(&format!(
        "key {provider} {}",
        if value.trim().is_empty() {
            "deleted"
        } else {
            "stored"
        }
    ));
    Ok(key_status())
}

#[tauri::command]
pub async fn models_catalog(
    engine: tauri::State<'_, Engine>,
    models: tauri::State<'_, Models>,
    force: bool,
) -> Result<Catalog, String> {
    Ok(models.catalog(&engine.client, force).await)
}

#[tauri::command]
pub async fn models_speeds(
    engine: tauri::State<'_, Engine>,
    models: tauri::State<'_, Models>,
    ids: Vec<String>,
) -> Result<Vec<Speed>, String> {
    Ok(models.speeds(&engine.client, ids).await)
}

/// Async: creating a webview from a synchronous command deadlocks on Windows.
#[tauri::command]
pub async fn picker_open(
    app: AppHandle,
    slot: tauri::State<'_, PickerSlot>,
    which: String,
) -> Result<(), String> {
    *slot.0.lock().unwrap() = which;
    if let Some(window) = app.get_webview_window(PICKER) {
        // Already open: tell it which slot it now fills.
        let _ = window.emit("qt://picker-slot", ());
    }
    open_window(&app, PICKER, "모델 고르기", (1080.0, 700.0));
    Ok(())
}

#[derive(Serialize)]
pub struct PickerContext {
    slot: String,
    current: Option<String>,
}

#[tauri::command]
pub fn picker_context(
    slot: tauri::State<PickerSlot>,
    engine: tauri::State<Engine>,
) -> PickerContext {
    let slot = slot.0.lock().unwrap().clone();
    let settings = engine.settings.lock().unwrap();
    let current = match slot.as_str() {
        "primary" => Some(settings.primary.model.clone()),
        "fallback" => Some(settings.fallback.model.clone()),
        "image" => settings.image_model.as_ref().map(|m| m.model.clone()),
        _ => None,
    };
    PickerContext { slot, current }
}

#[derive(Clone, Serialize)]
struct Picked {
    slot: String,
    id: String,
}

/// The picker chose a model: hand it to the settings window and close.
#[tauri::command]
pub fn picker_choose(app: AppHandle, slot: tauri::State<PickerSlot>, id: String) {
    let slot = slot.0.lock().unwrap().clone();
    let _ = app.emit_to(SETTINGS, "qt://model-picked", Picked { slot, id });
    if let Some(window) = app.get_webview_window(PICKER) {
        let _ = window.hide();
    }
    if let Some(window) = app.get_webview_window(SETTINGS) {
        let _ = window.set_focus();
    }
}
