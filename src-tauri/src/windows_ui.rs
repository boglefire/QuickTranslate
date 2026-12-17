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
pub const HISTORY: &str = "history";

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

/// Bumped whenever the picker opens, so a pending close of an older hide
/// leaves a reopened picker alone.
static PICKER_SHOWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// A hidden picker reopens at once; after this long unused it is closed to
/// give its memory back (its model list is large).
const PICKER_KEEP: std::time::Duration = std::time::Duration::from_secs(180);

fn hide_picker(window: &tauri::WebviewWindow) {
    crate::win::hide(window);
    let shown = PICKER_SHOWN.load(std::sync::atomic::Ordering::SeqCst);
    let window = window.clone();
    std::thread::spawn(move || {
        std::thread::sleep(PICKER_KEEP);
        if PICKER_SHOWN.load(std::sync::atomic::Ordering::SeqCst) == shown
            && !window.is_visible().unwrap_or(true)
        {
            logger::log("model picker closed after idle");
            let _ = window.destroy();
        }
    });
}

fn open_window(app: &AppHandle, label: &str, title: &str, size: (f64, f64)) {
    if label == PICKER {
        PICKER_SHOWN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    if let Some(window) = app.get_webview_window(label) {
        if label == PICKER {
            // The page switches to the new slot while still see-through, then
            // calls window_ready.
            prepare(&window);
            let _ = window.emit("qt://picker-slot", ());
        } else {
            let _ = window.unminimize();
            reveal(&window);
        }
        return;
    }
    // Shown see-through at once and made opaque by the page (window_ready)
    // when its content is drawn: nothing is seen loading, changing or scrolling.
    let theme = crate::popup::theme_setting(app);
    let built = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .title(title)
        .inner_size(size.0, size.1)
        .min_inner_size(420.0, 360.0)
        .center()
        .visible(false)
        .theme(native_theme(&theme))
        .background_color(window_background(&theme))
        .initialization_script(crate::win::theme_script(&theme))
        .additional_browser_args(BROWSER_ARGS)
        .build();
    match built {
        Ok(window) => {
            if label == PICKER {
                // Hide rather than close, so the next open is instant.
                let handle = window.clone();
                window.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        hide_picker(&handle);
                    }
                });
            }
            prepare(&window);
        }
        Err(err) => logger::log(&format!("{label} window failed: {err}")),
    }
}

/// Windows waiting for their page to report in, by label, with a generation
/// so an old timeout does not reveal a newer preparation early.
static PENDING: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Show the window see-through; reveal() makes it opaque.
fn prepare(window: &tauri::WebviewWindow) {
    let generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let label = window.label().to_string();
    {
        let mut pending = PENDING.lock().unwrap();
        pending.retain(|(l, _)| *l != label);
        pending.push((label.clone(), generation));
    }
    crate::win::set_invisible(window, true);
    crate::win::show_plain(window);
    crate::win::raise(window);
    // Never leave it invisible if the page fails to report in.
    let window = window.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        let still = PENDING
            .lock()
            .unwrap()
            .iter()
            .any(|(l, g)| *l == label && *g == generation);
        if still {
            logger::log(&format!("{label} did not report ready; showing it"));
            reveal(&window);
        }
    });
}

fn reveal(window: &tauri::WebviewWindow) {
    let label = window.label().to_string();
    PENDING.lock().unwrap().retain(|(l, _)| *l != label);
    crate::win::set_invisible(window, false);
    crate::win::show_plain(window);
    crate::win::raise(window);
    let _ = window.unminimize();
    let _ = window.set_focus();
}

/// The settings and picker pages call this once their content is drawn.
#[tauri::command]
pub fn window_ready(window: tauri::WebviewWindow) {
    reveal(&window);
}

fn native_theme(setting: &str) -> Option<tauri::Theme> {
    match setting {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    }
}

/// The page background for the theme, so even the first frame matches.
fn window_background(setting: &str) -> tauri::window::Color {
    if crate::win::resolved_theme(setting) == "dark" {
        tauri::window::Color(0x23, 0x23, 0x25, 0xff)
    } else {
        tauri::window::Color(0xfb, 0xfb, 0xfa, 0xff)
    }
}

/// Switch every open window to a new theme setting.
fn apply_theme(app: &AppHandle, setting: &str) {
    let forced = match setting {
        "light" | "dark" => setting,
        _ => "",
    };
    let _ = app.emit("qt://theme", forced);
    for label in [SETTINGS, PICKER] {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.set_theme(native_theme(setting));
            let _ = window.set_background_color(Some(window_background(setting)));
        }
    }
}

pub fn open_history(app: &AppHandle) {
    open_window(app, HISTORY, "최근 번역", (560.0, 640.0));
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

pub fn key_name(provider: &str) -> Result<&'static str, String> {
    match provider {
        "openrouter" => Ok(secrets::OPENROUTER),
        "deepseek" => Ok(secrets::DEEPSEEK),
        "claude" => Ok(secrets::CLAUDE),
        other => Err(format!("unknown provider {other}")),
    }
}

pub fn key_status() -> BTreeMap<String, bool> {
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
pub fn settings_save(app: AppHandle, settings: Settings) -> Result<(), String> {
    apply_settings(&app, settings)
}

/// Check, save and apply settings (also used by import).
pub fn apply_settings(app: &AppHandle, mut settings: Settings) -> Result<(), String> {
    let engine = app.state::<Engine>();
    let popups = app.state::<Popups>();
    let app = app.clone();
    let current = engine.settings.lock().unwrap().clone();
    settings.font_size = settings.font_size.clamp(11.0, 32.0);
    settings.line_height = settings.line_height.clamp(1.0, 2.4);
    settings.trigger_interval_ms = settings.trigger_interval_ms.clamp(200, 2000);
    settings.first_token_timeout_s = settings.first_token_timeout_s.clamp(1, 120);
    settings.popup_width = settings.popup_width.round().clamp(320.0, 1600.0);
    settings.popup_max_height = settings.popup_max_height.round().clamp(160.0, 1400.0);
    settings.stall_timeout_s = settings.stall_timeout_s.clamp(1, 300);
    settings.max_concurrent = settings.max_concurrent.clamp(1, 8);
    if !matches!(settings.theme.as_str(), "system" | "light" | "dark") {
        settings.theme = "system".into();
    }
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
    if !matches!(
        settings.routing.sort.as_str(),
        "" | "price" | "throughput" | "latency"
    ) {
        settings.routing.sort.clear();
    }
    if !matches!(settings.routing.precision.as_str(), "" | "no4bit" | "full") {
        settings.routing.precision.clear();
    }
    settings::save(&settings).map_err(|e| format!("설정을 저장하지 못했습니다: {e}"))?;
    hotkey::set_interval(settings.trigger_interval_ms);
    crate::openrouter::set_routing(&settings.routing);
    if settings.popup_max_height != current.popup_max_height {
        popups.set_max_height(&app, settings.popup_max_height);
    }
    if settings.font_size != current.font_size || settings.line_height != current.line_height {
        popups.set_font(&app, settings.font_size);
    }
    if settings.theme != current.theme {
        apply_theme(&app, &settings.theme);
    }
    if settings.run_at_login != current.run_at_login {
        let enabled = settings.run_at_login;
        std::thread::spawn(move || crate::autostart::apply(enabled));
    }
    engine.apply(settings);
    match hotkey_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// Change settings from outside the settings window (a popup's 기본으로 or
/// ☆): save, apply, and let an open settings window reload.
pub fn change_settings(
    app: &AppHandle,
    change: impl FnOnce(&mut Settings),
) -> Result<Settings, String> {
    let engine = app.state::<Engine>();
    let mut settings = engine.settings.lock().unwrap().clone();
    change(&mut settings);
    settings::save(&settings).map_err(|e| format!("설정을 저장하지 못했습니다: {e}"))?;
    engine.apply(settings.clone());
    let _ = app.emit_to(SETTINGS, "qt://settings-changed", ());
    Ok(settings)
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
    // Popups stay on top; a picker opened from one must not hide behind it.
    let on_top = which.starts_with("compare:");
    *slot.0.lock().unwrap() = which;
    open_window(&app, PICKER, "모델 고르기", (1080.0, 700.0));
    if let Some(window) = app.get_webview_window(PICKER) {
        let _ = window.set_always_on_top(on_top);
    }
    Ok(())
}

#[derive(Serialize)]
pub struct PickerContext {
    slot: String,
    current: Option<String>,
    /// Models the settings use now (primary, fallback, image).
    in_use: Vec<String>,
    /// Models starred for comparison (any effort).
    starred: Vec<String>,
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
        // "compare:<popup label>:<text|image>"
        _ => None,
    };
    let mut in_use = vec![
        settings.primary.model.clone(),
        settings.fallback.model.clone(),
    ];
    in_use.extend(settings.image_model.as_ref().map(|m| m.model.clone()));
    let mut starred: Vec<String> = settings.favorites.iter().map(|f| f.model.clone()).collect();
    starred.dedup();
    PickerContext {
        slot,
        current,
        in_use,
        starred,
    }
}

/// Star or unstar a model from the picker. Starring adds it to the comparison
/// favorites at the model's default effort; unstarring removes every favorite
/// of that model. Returns the starred models.
#[tauri::command]
pub fn favorite_model(app: AppHandle, model: String, on: bool) -> Result<Vec<String>, String> {
    let saved = change_settings(&app, |s| {
        if on {
            if !s.favorites.iter().any(|f| f.model == model) {
                s.favorites
                    .push(crate::settings::ModelChoice::new(&model, None));
            }
        } else {
            s.favorites.retain(|f| f.model != model);
        }
    })?;
    let mut starred: Vec<String> = saved.favorites.iter().map(|f| f.model.clone()).collect();
    starred.dedup();
    Ok(starred)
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
    // A comparison in a popup asked for the model.
    let target = slot
        .strip_prefix("compare:")
        .and_then(|rest| rest.split(':').next())
        .map(str::to_string);
    let to = target.clone().unwrap_or_else(|| SETTINGS.to_string());
    let _ = app.emit_to(to.as_str(), "qt://model-picked", Picked { slot, id });
    if let Some(window) = app.get_webview_window(PICKER) {
        hide_picker(&window);
    }
    if target.is_none()
        && let Some(window) = app.get_webview_window(SETTINGS)
    {
        let _ = window.set_focus();
    }
}
