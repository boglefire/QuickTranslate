//! User settings, stored next to the v1 files in %APPDATA%\QuickTranslate.
//!
//! v2 keeps its own file (settings-v2.json) and never rewrites the v1
//! settings.json, so going back to v1 keeps working.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

pub const DEFAULT_PRIMARY: &str = "openrouter/deepseek/deepseek-v4.1-flash-1017";
pub const DEFAULT_FALLBACK: &str = "openrouter/tencent/hy4-flash";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ModelChoice {
    pub model: String,
    /// Reasoning effort; None lets the provider decide.
    pub effort: Option<String>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
}

impl ModelChoice {
    pub fn new(model: &str, effort: Option<&str>) -> Self {
        Self {
            model: model.to_string(),
            effort: effort.map(str::to_string),
            ..Self::default()
        }
    }
}

/// How OpenRouter picks among the providers that serve a model.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Routing {
    /// "" = OpenRouter's default routing; "price", "throughput" or "latency".
    pub sort: String,
    /// "" = any; "no4bit" = skip 4/6-bit quantized endpoints; "full" = 16-bit or better.
    pub precision: String,
    /// Only providers that do not store prompts or train on them.
    pub no_data_collection: bool,
    /// Keep requests on one provider (OpenRouter session_id) so its prompt cache stays warm.
    pub sticky: bool,
}

impl Default for Routing {
    fn default() -> Self {
        Self {
            sort: String::new(),
            precision: String::new(),
            no_data_collection: false,
            sticky: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub primary: ModelChoice,
    pub fallback: ModelChoice,
    /// Language used when the source text is Korean.
    pub foreign_language: String,
    pub trigger_interval_ms: u64,
    pub first_token_timeout_s: u64,
    pub stall_timeout_s: u64,
    pub max_concurrent: usize,
    /// Every translation opens its own window instead of reusing an unpinned one.
    pub new_window_each_time: bool,
    /// New popups start pinned: only Esc or the close button closes them.
    /// Unpinned popups also close on a click anywhere outside them.
    pub pin_new_popups: bool,
    pub font_size: f64,
    pub line_height: f64,
    /// Model for image translation; None uses the primary model.
    pub image_model: Option<ModelChoice>,
    /// Drag a screen region and translate it.
    pub region_hotkey: String,
    /// Translate the last region again without dragging.
    pub repeat_hotkey: String,
    /// Copy each finished translation to the clipboard.
    pub auto_copy: bool,
    /// "system" (follow Windows), "light" or "dark".
    pub theme: String,
    /// Model + effort pairs starred in the comparison view.
    pub favorites: Vec<ModelChoice>,
    /// Start with Windows (a shortcut in the Startup folder).
    pub run_at_login: bool,
    /// Width a new translation window opens at (logical px).
    pub popup_width: f64,
    /// Tallest a translation window grows on its own (logical px).
    pub popup_max_height: f64,
    /// OpenRouter provider routing.
    pub routing: Routing,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            primary: ModelChoice::new(DEFAULT_PRIMARY, Some("low")),
            fallback: ModelChoice::new(DEFAULT_FALLBACK, Some("none")),
            foreign_language: "en".into(),
            trigger_interval_ms: 800,
            first_token_timeout_s: 10,
            stall_timeout_s: 20,
            max_concurrent: 2,
            new_window_each_time: false,
            pin_new_popups: true,
            font_size: 16.0,
            line_height: 1.6,
            image_model: None,
            region_hotkey: "Ctrl+Shift+X".into(),
            repeat_hotkey: "Ctrl+Shift+R".into(),
            auto_copy: false,
            theme: "system".into(),
            favorites: Vec::new(),
            run_at_login: true,
            popup_width: 620.0,
            popup_max_height: 520.0,
            routing: Routing::default(),
        }
    }
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("QuickTranslate")
}

fn v2_path() -> PathBuf {
    data_dir().join("settings-v2.json")
}

fn v1_path() -> PathBuf {
    data_dir().join("settings.json")
}

/// Load v2 settings; on first run, migrate from v1 and save.
pub fn load() -> Settings {
    if let Ok(text) = std::fs::read_to_string(v2_path()) {
        if let Ok(settings) = serde_json::from_str::<Settings>(&text) {
            return settings;
        }
        crate::logger::log("settings-v2.json unreadable; using defaults");
    }
    let settings = std::fs::read_to_string(v1_path())
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .map(|v1| migrate_v1(&v1))
        .unwrap_or_default();
    if let Err(err) = save(&settings) {
        crate::logger::log(&format!("settings save failed: {err}"));
    }
    settings
}

pub fn save(settings: &Settings) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir())?;
    let tmp = v2_path().with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(settings).unwrap_or_default(),
    )?;
    std::fs::rename(tmp, v2_path())
}

fn slot_from_v1(v1: &Value, slot: &str, default: &ModelChoice) -> ModelChoice {
    if v1.get(format!("{slot}_model")).is_none() {
        return default.clone();
    }
    let model = v1
        .get(format!("{slot}_model"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(&default.model)
        .to_string();
    let manual =
        |key: &str| v1.get(format!("{slot}_{key}_mode")).and_then(Value::as_str) == Some("manual");
    let effort = if manual("reasoning") {
        v1.get(format!("{slot}_reasoning_config"))
            .and_then(|c| c.get("effort"))
            .and_then(Value::as_str)
            .map(str::to_string)
    } else {
        None
    };
    let (temperature, top_p) = if manual("parameter") {
        (
            v1.get(format!("{slot}_temperature"))
                .and_then(Value::as_f64),
            v1.get(format!("{slot}_top_p")).and_then(Value::as_f64),
        )
    } else {
        (None, None)
    };
    ModelChoice {
        model,
        effort,
        temperature,
        top_p,
    }
}

pub fn migrate_v1(v1: &Value) -> Settings {
    let defaults = Settings::default();
    Settings {
        primary: slot_from_v1(v1, "primary", &defaults.primary),
        fallback: slot_from_v1(v1, "fallback", &defaults.fallback),
        trigger_interval_ms: v1
            .get("trigger_interval_ms")
            .and_then(Value::as_u64)
            .filter(|ms| (200..=2000).contains(ms))
            .unwrap_or(defaults.trigger_interval_ms),
        pin_new_popups: v1
            .get("always_pin_new_popups")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.pin_new_popups),
        ..defaults
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn migrates_manual_slots() {
        let v1 = json!({
            "primary_model": "openrouter/deepseek/deepseek-v4.1-flash-1017",
            "primary_reasoning_mode": "manual",
            "primary_reasoning_config": {"effort": "low"},
            "primary_parameter_mode": "manual",
            "primary_temperature": 1.0,
            "primary_top_p": 0.95,
            "fallback_model": "openrouter/tencent/hy4-flash",
            "fallback_reasoning_mode": "auto",
            "fallback_parameter_mode": "auto",
            "fallback_temperature": 0.3,
            "trigger_interval_ms": 650,
            "always_pin_new_popups": true
        });
        let s = migrate_v1(&v1);
        assert_eq!(s.primary.effort.as_deref(), Some("low"));
        assert_eq!(s.primary.temperature, Some(1.0));
        assert_eq!(s.primary.top_p, Some(0.95));
        assert_eq!(s.fallback.model, "openrouter/tencent/hy4-flash");
        assert_eq!(s.fallback.effort, None);
        assert_eq!(s.fallback.temperature, None);
        assert_eq!(s.trigger_interval_ms, 650);
        assert!(s.pin_new_popups);
        assert!(!s.new_window_each_time);
    }

    #[test]
    fn empty_v1_gives_defaults() {
        let s = migrate_v1(&json!({}));
        assert_eq!(s, Settings::default());
    }
}
