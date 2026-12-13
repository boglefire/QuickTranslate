//! The last 24 hours of translations, kept on this PC only and encrypted for
//! the current Windows user (DPAPI). Never written to the log.

use crate::capture::PngImage;
use crate::engine::Input;
use crate::logger;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const KEEP_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_ENTRIES: usize = 500;
/// Larger captures are kept without the picture (text and result only).
const MAX_IMAGE_B64: usize = 6 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub struct SavedImage {
    pub width: u32,
    pub height: u32,
    pub base64: String,
    pub fingerprint: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub at_ms: u64,
    /// Target language code for text (images choose their own direction).
    pub target: String,
    pub model: String,
    pub effort: Option<String>,
    pub source: Option<String>,
    pub image: Option<SavedImage>,
    /// An image whose picture was too large to keep.
    #[serde(default)]
    pub image_dropped: bool,
    pub text: String,
}

impl Entry {
    pub fn input(&self) -> Option<Input> {
        match (&self.source, &self.image) {
            (Some(text), _) => Some(Input::Text(text.clone())),
            (None, Some(image)) => Some(Input::Image(PngImage {
                width: image.width,
                height: image.height,
                base64: image.base64.clone(),
                fingerprint: image.fingerprint,
            })),
            (None, None) => None,
        }
    }
}

/// One line of the history list.
#[derive(Serialize)]
pub struct Summary {
    id: u64,
    at_ms: u64,
    image: bool,
    source: String,
    text: String,
    model: String,
    effort: Option<String>,
    /// data: URL of the captured picture, for the thumbnail.
    thumb: Option<String>,
}

#[derive(Default)]
pub struct History {
    entries: Mutex<Option<Vec<Entry>>>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn path() -> PathBuf {
    crate::settings::data_dir().join("history.dat")
}

fn prune(entries: &mut Vec<Entry>) {
    let cutoff = now_ms().saturating_sub(KEEP_MS);
    entries.retain(|e| e.at_ms >= cutoff);
    if entries.len() > MAX_ENTRIES {
        let drop = entries.len() - MAX_ENTRIES;
        entries.drain(..drop);
    }
}

fn load() -> Vec<Entry> {
    let Ok(sealed) = std::fs::read(path()) else {
        return Vec::new();
    };
    match unprotect(&sealed)
        .and_then(|plain| serde_json::from_slice::<Vec<Entry>>(&plain).map_err(|e| e.to_string()))
    {
        Ok(mut entries) => {
            prune(&mut entries);
            entries
        }
        Err(err) => {
            logger::log(&format!("history unreadable, starting empty: {err}"));
            Vec::new()
        }
    }
}

fn save(entries: &[Entry]) {
    let result = serde_json::to_vec(entries)
        .map_err(|e| e.to_string())
        .and_then(|plain| protect(&plain))
        .and_then(|sealed| {
            let path = path();
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, sealed).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
        });
    if let Err(err) = result {
        logger::log(&format!("history save failed: {err}"));
    }
}

impl History {
    fn with<R>(&self, f: impl FnOnce(&mut Vec<Entry>) -> R) -> R {
        let mut guard = self.entries.lock().unwrap();
        let entries = guard.get_or_insert_with(load);
        prune(entries);
        f(entries)
    }

    pub fn record(
        &self,
        input: &Input,
        target: &str,
        model: &str,
        effort: Option<String>,
        text: &str,
    ) {
        if text.trim().is_empty() {
            return;
        }
        let (source, image, image_dropped) = match input {
            Input::Text(text) => (Some(text.clone()), None, false),
            Input::Image(png) if png.base64.len() <= MAX_IMAGE_B64 => (
                None,
                Some(SavedImage {
                    width: png.width,
                    height: png.height,
                    base64: png.base64.clone(),
                    fingerprint: png.fingerprint,
                }),
                false,
            ),
            Input::Image(_) => (None, None, true),
        };
        self.with(|entries| {
            let id = entries.last().map_or(1, |e| e.id + 1);
            entries.push(Entry {
                id,
                at_ms: now_ms(),
                target: target.to_string(),
                model: model.to_string(),
                effort,
                source,
                image,
                image_dropped,
                text: text.to_string(),
            });
            save(entries);
        });
    }

    pub fn list(&self) -> Vec<Summary> {
        self.with(|entries| {
            entries
                .iter()
                .rev()
                .map(|e| Summary {
                    id: e.id,
                    at_ms: e.at_ms,
                    image: e.image.is_some() || e.image_dropped,
                    source: first_line(e.source.as_deref().unwrap_or_default()),
                    text: first_line(&e.text),
                    model: e.model.clone(),
                    effort: e.effort.clone(),
                    thumb: e
                        .image
                        .as_ref()
                        .map(|i| format!("data:image/png;base64,{}", i.base64)),
                })
                .collect()
        })
    }

    pub fn get(&self, id: u64) -> Option<Entry> {
        self.with(|entries| entries.iter().find(|e| e.id == id).cloned())
    }

    pub fn clear(&self) {
        self.with(|entries| {
            entries.clear();
            save(entries);
        });
        logger::log("history cleared");
    }
}

fn first_line(text: &str) -> String {
    let line = text
        .trim()
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    line.trim().chars().take(160).collect()
}

#[cfg(windows)]
fn protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    dpapi(plain, true)
}

#[cfg(windows)]
fn unprotect(sealed: &[u8]) -> Result<Vec<u8>, String> {
    dpapi(sealed, false)
}

/// DPAPI for the current user: only this Windows account on this PC can
/// open the file.
#[cfg(windows)]
fn dpapi(data: &[u8], seal: bool) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows::core::PCWSTR;
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if seal {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
        .map_err(|e| e.to_string())?;
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData as *mut core::ffi::c_void)));
        Ok(bytes)
    }
}

#[cfg(not(windows))]
fn protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    Ok(plain.to_vec())
}

#[cfg(not(windows))]
fn unprotect(sealed: &[u8]) -> Result<Vec<u8>, String> {
    Ok(sealed.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_round_trip_and_first_line() {
        let sealed = protect(b"hello").unwrap();
        assert_ne!(sealed, b"hello");
        assert_eq!(unprotect(&sealed).unwrap(), b"hello");
        assert_eq!(first_line("\n\n  first \nsecond"), "first");
    }
}
