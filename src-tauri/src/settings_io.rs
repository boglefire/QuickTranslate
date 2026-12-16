//! Settings export and import as one `.qtsettings` file. API keys are
//! included only on request, sealed with a password the user chooses
//! (Argon2id key derivation, AES-256-GCM). The password is never stored.

use crate::settings::{ModelChoice, Settings};
use crate::windows_ui::{self, key_name};
use crate::{logger, secrets};
use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::{Aead, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Mutex;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

const FORMAT: &str = "quicktranslate-settings";
const MIN_PASSWORD: usize = 12;
const PROVIDERS: [&str; 3] = ["openrouter", "deepseek", "claude"];

#[derive(Clone, Serialize, Deserialize)]
struct SealedKeys {
    kdf: String,
    /// Argon2 memory (KiB), iterations, lanes.
    m: u32,
    t: u32,
    p: u32,
    salt: String,
    nonce: String,
    ciphertext: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct SettingsFile {
    format: String,
    version: u32,
    exported_at: String,
    settings: Value,
    keys: Option<SealedKeys>,
}

/// The file chosen for import, waiting for the user to confirm.
#[derive(Default)]
pub struct PendingImport(Mutex<Option<SettingsFile>>);

fn derive(password: &str, salt: &[u8], m: u32, t: u32, p: u32) -> Result<[u8; 32], String> {
    let params = argon2::Params::new(m, t, p, Some(32)).map_err(|e| e.to_string())?;
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut key = [0u8; 32];
    argon
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| e.to_string())?;
    Ok(key)
}

fn seal(keys: &BTreeMap<String, String>, password: &str) -> Result<SealedKeys, String> {
    let (m, t, p) = (64 * 1024, 3, 1);
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let key = derive(password, &salt, m, t, p)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| e.to_string())?;
    let plain = serde_json::to_vec(keys).map_err(|e| e.to_string())?;
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce), plain.as_slice())
        .map_err(|_| "암호화하지 못했습니다".to_string())?;
    Ok(SealedKeys {
        kdf: "argon2id".into(),
        m,
        t,
        p,
        salt: B64.encode(salt),
        nonce: B64.encode(nonce),
        ciphertext: B64.encode(ciphertext),
    })
}

fn open(sealed: &SealedKeys, password: &str) -> Result<BTreeMap<String, String>, String> {
    if sealed.kdf != "argon2id" {
        return Err("알 수 없는 암호화 방식입니다".into());
    }
    let decode = |s: &str| {
        B64.decode(s)
            .map_err(|_| "파일이 손상되었습니다".to_string())
    };
    let (salt, nonce, ciphertext) = (
        decode(&sealed.salt)?,
        decode(&sealed.nonce)?,
        decode(&sealed.ciphertext)?,
    );
    if nonce.len() != 12 {
        return Err("파일이 손상되었습니다".into());
    }
    let key = derive(password, &salt, sealed.m, sealed.t, sealed.p)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| e.to_string())?;
    let plain = cipher
        .decrypt(Nonce::from_slice(&nonce), ciphertext.as_slice())
        .map_err(|_| "비밀번호가 맞지 않습니다".to_string())?;
    serde_json::from_slice(&plain).map_err(|_| "파일이 손상되었습니다".into())
}

fn stored_keys() -> BTreeMap<String, String> {
    PROVIDERS
        .iter()
        .filter_map(|p| Some((p.to_string(), secrets::read(key_name(p).ok()?)?)))
        .collect()
}

/// Save the settings (and, with a password, the keys) to a file the user picks.
/// Returns the path, or None when the dialog was cancelled.
#[tauri::command]
pub async fn settings_export(
    app: AppHandle,
    include_keys: bool,
    password: Option<String>,
) -> Result<Option<String>, String> {
    let keys = if include_keys {
        let password = password.unwrap_or_default();
        if password.chars().count() < MIN_PASSWORD {
            return Err(format!("비밀번호는 {MIN_PASSWORD}자 이상이어야 합니다"));
        }
        let stored = stored_keys();
        if stored.is_empty() {
            return Err("저장된 API 키가 없습니다".into());
        }
        Some(
            tauri::async_runtime::spawn_blocking(move || seal(&stored, &password))
                .await
                .map_err(|e| e.to_string())??,
        )
    } else {
        None
    };
    let settings = app
        .state::<crate::engine::Engine>()
        .settings
        .lock()
        .unwrap()
        .clone();
    let file = SettingsFile {
        format: FORMAT.into(),
        version: 1,
        exported_at: chrono::Local::now().to_rfc3339(),
        settings: serde_json::to_value(&settings).map_err(|e| e.to_string())?,
        keys,
    };
    let name = format!(
        "QuickTranslate-{}.qtsettings",
        chrono::Local::now().format("%Y%m%d")
    );
    let dialog = app.clone();
    let Some(path) = tauri::async_runtime::spawn_blocking(move || {
        dialog
            .dialog()
            .file()
            .set_title("설정 내보내기")
            .set_file_name(&name)
            .add_filter("QuickTranslate 설정", &["qtsettings"])
            .blocking_save_file()
    })
    .await
    .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    let body = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
    std::fs::write(&path, body).map_err(|e| format!("파일을 쓰지 못했습니다: {e}"))?;
    logger::log(&format!("settings exported keys={}", file.keys.is_some()));
    Ok(Some(path.display().to_string()))
}

#[derive(Serialize)]
pub struct Change {
    label: String,
    before: String,
    after: String,
}

#[derive(Serialize)]
pub struct ImportPreview {
    path: String,
    changes: Vec<Change>,
    /// Providers whose keys the file carries (names only; sealed).
    has_keys: bool,
}

fn label_of(key: &str) -> &str {
    match key {
        "primary" => "기본 모델",
        "fallback" => "폴백 모델",
        "image_model" => "이미지 모델",
        "foreign_language" => "한국어를 옮길 언어",
        "trigger_interval_ms" => "Ctrl+C 두 번 간격",
        "first_token_timeout_s" => "첫 글자 제한 시간",
        "stall_timeout_s" => "응답 멈춤 제한 시간",
        "max_concurrent" => "동시 번역 수",
        "new_window_each_time" => "번역마다 새 창",
        "pin_new_popups" => "새 창 고정",
        "font_size" => "글자 크기",
        "line_height" => "줄 간격",
        "popup_width" => "번역 창 너비",
        "popup_max_height" => "번역 창 최대 높이",
        "region_hotkey" => "영역 번역 단축키",
        "repeat_hotkey" => "같은 영역 다시 단축키",
        "auto_copy" => "자동 복사",
        "theme" => "테마",
        "favorites" => "즐겨찾기",
        other => other,
    }
}

fn show(value: &Value) -> String {
    let choice = |v: &Value| {
        serde_json::from_value::<ModelChoice>(v.clone())
            .ok()
            .map(|c| {
                let name = c.model.rsplit('/').next().unwrap_or(&c.model).to_string();
                match c.effort {
                    Some(e) => format!("{name} · {e}"),
                    None => name,
                }
            })
    };
    match value {
        Value::Null => "없음".into(),
        Value::Bool(true) => "켬".into(),
        Value::Bool(false) => "끔".into(),
        Value::String(s) => s.clone(),
        // 16.0 reads as 16.
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 => format!("{}", f as i64),
            _ => n.to_string(),
        },
        Value::Array(items) => {
            let names: Vec<String> = items.iter().filter_map(choice).collect();
            if names.is_empty() {
                "없음".into()
            } else {
                names.join(", ")
            }
        }
        Value::Object(_) => choice(value).unwrap_or_else(|| value.to_string()),
    }
}

/// Pick a file and say what importing it would change.
#[tauri::command]
pub async fn settings_import_preview(
    app: AppHandle,
    pending: tauri::State<'_, PendingImport>,
) -> Result<Option<ImportPreview>, String> {
    let dialog = app.clone();
    let Some(path) = tauri::async_runtime::spawn_blocking(move || {
        dialog
            .dialog()
            .file()
            .set_title("설정 가져오기")
            .add_filter("QuickTranslate 설정", &["qtsettings"])
            .blocking_pick_file()
    })
    .await
    .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    let body = std::fs::read(&path).map_err(|e| format!("파일을 읽지 못했습니다: {e}"))?;
    let file: SettingsFile =
        serde_json::from_slice(&body).map_err(|_| "QuickTranslate 설정 파일이 아닙니다")?;
    if file.format != FORMAT {
        return Err("QuickTranslate 설정 파일이 아닙니다".into());
    }
    // Missing fields take their defaults, as when loading settings.
    let incoming: Settings =
        serde_json::from_value(file.settings.clone()).map_err(|_| "설정 내용을 읽지 못했습니다")?;
    let current = app
        .state::<crate::engine::Engine>()
        .settings
        .lock()
        .unwrap()
        .clone();
    let (before, after) = (
        serde_json::to_value(&current).map_err(|e| e.to_string())?,
        serde_json::to_value(&incoming).map_err(|e| e.to_string())?,
    );
    let mut changes = Vec::new();
    if let (Value::Object(b), Value::Object(a)) = (&before, &after) {
        for (key, new) in a {
            let old = b.get(key).unwrap_or(&Value::Null);
            if old != new {
                changes.push(Change {
                    label: label_of(key).to_string(),
                    before: show(old),
                    after: show(new),
                });
            }
        }
    }
    let preview = ImportPreview {
        path: path.display().to_string(),
        changes,
        has_keys: file.keys.is_some(),
    };
    *pending.0.lock().unwrap() = Some(file);
    Ok(Some(preview))
}

#[derive(Serialize)]
pub struct ImportResult {
    keys_saved: Vec<String>,
}

/// Apply the pending import. With a password, the keys are opened and stored
/// in Credential Manager; a wrong password fails before anything changes, so
/// the user can retry or import without keys.
#[tauri::command]
pub async fn settings_import_apply(
    app: AppHandle,
    pending: tauri::State<'_, PendingImport>,
    password: Option<String>,
) -> Result<ImportResult, String> {
    let file = pending
        .0
        .lock()
        .unwrap()
        .clone()
        .ok_or("가져올 파일을 먼저 고르세요")?;
    let keys = match (&file.keys, password.filter(|p| !p.is_empty())) {
        (Some(sealed), Some(password)) => {
            let sealed = sealed.clone();
            tauri::async_runtime::spawn_blocking(move || open(&sealed, &password))
                .await
                .map_err(|e| e.to_string())??
        }
        _ => BTreeMap::new(),
    };
    let settings: Settings =
        serde_json::from_value(file.settings.clone()).map_err(|_| "설정 내용을 읽지 못했습니다")?;
    let mut keys_saved = Vec::new();
    for (provider, value) in &keys {
        if let Ok(name) = key_name(provider) {
            secrets::write(name, value).map_err(|e| format!("키를 저장하지 못했습니다: {e}"))?;
            keys_saved.push(provider.clone());
        }
    }
    let applied = windows_ui::apply_settings(&app, settings);
    *pending.0.lock().unwrap() = None;
    logger::log(&format!("settings imported keys={}", keys_saved.join(",")));
    applied.map(|()| ImportResult { keys_saved })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_keys_open_only_with_the_password() {
        let keys = BTreeMap::from([("openrouter".to_string(), "sk-test-123".to_string())]);
        let sealed = seal(&keys, "correct horse battery").unwrap();
        assert!(!sealed.ciphertext.contains("sk-test"));
        assert_eq!(open(&sealed, "correct horse battery").unwrap(), keys);
        assert_eq!(
            open(&sealed, "wrong password!!").unwrap_err(),
            "비밀번호가 맞지 않습니다"
        );
    }
}
