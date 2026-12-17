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
/// Longest side of a history thumbnail, in pixels.
const THUMB_SIZE: u32 = 240;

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

/// One line of the history list. Each entry keeps one of these in a small
/// file of its own beside the full entry, so the list never reads pictures.
#[derive(Clone, Serialize, Deserialize)]
pub struct Summary {
    id: u64,
    at_ms: u64,
    image: bool,
    source: String,
    text: String,
    model: String,
    effort: Option<String>,
    /// data: URL of a small copy of the captured picture.
    thumb: Option<String>,
}

/// The history keeps one encrypted file per translation (and a small one
/// with its list line), so recording one writes only that translation, off
/// the translation's own path, and nothing large stays in memory.
#[derive(Default)]
pub struct History {
    index: Mutex<Option<Vec<Summary>>>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn dir() -> PathBuf {
    crate::settings::data_dir().join("history")
}

fn entry_path(id: u64) -> PathBuf {
    dir().join(format!("{id}.entry"))
}

fn summary_path(id: u64) -> PathBuf {
    dir().join(format!("{id}.line"))
}

/// The single-file history of earlier versions.
fn legacy_path() -> PathBuf {
    crate::settings::data_dir().join("history.dat")
}

fn write_sealed(path: &PathBuf, value: &impl Serialize) -> Result<(), String> {
    let plain = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    let sealed = protect(&plain)?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, sealed).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn read_sealed<T: for<'de> Deserialize<'de>>(path: &PathBuf) -> Result<T, String> {
    let sealed = std::fs::read(path).map_err(|e| e.to_string())?;
    let plain = unprotect(&sealed)?;
    serde_json::from_slice(&plain).map_err(|e| e.to_string())
}

fn remove(id: u64) {
    let _ = std::fs::remove_file(entry_path(id));
    let _ = std::fs::remove_file(summary_path(id));
}

/// Drop what is older than a day or past the most kept, files included.
fn prune(index: &mut Vec<Summary>) {
    let cutoff = now_ms().saturating_sub(KEEP_MS);
    let excess = index.len().saturating_sub(MAX_ENTRIES);
    let mut position = 0;
    index.retain(|s| {
        position += 1;
        let keep = s.at_ms >= cutoff && position > excess;
        if !keep {
            remove(s.id);
        }
        keep
    });
}

fn summary_of(entry: &Entry) -> Summary {
    Summary {
        id: entry.id,
        at_ms: entry.at_ms,
        image: entry.image.is_some() || entry.image_dropped,
        source: first_line(entry.source.as_deref().unwrap_or_default()),
        text: first_line(&entry.text),
        model: entry.model.clone(),
        effort: entry.effort.clone(),
        thumb: entry.image.as_ref().and_then(thumbnail),
    }
}

/// Read the list lines; on first run, split the old single file.
fn load() -> Vec<Summary> {
    let _ = std::fs::create_dir_all(dir());
    if legacy_path().exists() {
        migrate();
    }
    let mut index: Vec<Summary> = std::fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "line"))
        .filter_map(|f| match read_sealed::<Summary>(&f.path()) {
            Ok(summary) => Some(summary),
            Err(err) => {
                logger::log(&format!("history line unreadable, dropped: {err}"));
                let _ = std::fs::remove_file(f.path());
                None
            }
        })
        .collect();
    index.sort_by_key(|s| s.id);
    prune(&mut index);
    index
}

fn migrate() {
    let old: Result<Vec<Entry>, String> = read_sealed(&legacy_path());
    match old {
        Ok(entries) => {
            let cutoff = now_ms().saturating_sub(KEEP_MS);
            for entry in entries.iter().filter(|e| e.at_ms >= cutoff) {
                let _ = write_sealed(&entry_path(entry.id), entry);
                let _ = write_sealed(&summary_path(entry.id), &summary_of(entry));
            }
            logger::log(&format!("history split into {} files", entries.len()));
        }
        Err(err) => logger::log(&format!("old history unreadable, dropped: {err}")),
    }
    let _ = std::fs::remove_file(legacy_path());
}

impl History {
    fn with<R>(&self, f: impl FnOnce(&mut Vec<Summary>) -> R) -> R {
        let mut guard = self.index.lock().unwrap();
        let index = guard.get_or_insert_with(load);
        prune(index);
        f(index)
    }

    /// Keep a finished translation. Writing (encryption, a thumbnail) runs
    /// on its own thread: the translation never waits for it.
    pub fn record(
        app: &tauri::AppHandle,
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
        let mut entry = Entry {
            id: 0,
            at_ms: now_ms(),
            target: target.to_string(),
            model: model.to_string(),
            effort,
            source,
            image,
            image_dropped,
            text: text.to_string(),
        };
        let app = app.clone();
        std::thread::spawn(move || {
            use tauri::Manager;
            app.state::<History>().with(|index| {
                entry.id = index.last().map_or(1, |s| s.id + 1).max(entry.at_ms);
                let summary = summary_of(&entry);
                let written = write_sealed(&entry_path(entry.id), &entry)
                    .and_then(|()| write_sealed(&summary_path(entry.id), &summary));
                match written {
                    Ok(()) => index.push(summary),
                    Err(err) => {
                        remove(entry.id);
                        logger::log(&format!("history save failed: {err}"));
                    }
                }
            });
        });
    }

    pub fn list(&self) -> Vec<Summary> {
        self.with(|index| index.iter().rev().cloned().collect())
    }

    pub fn get(&self, id: u64) -> Option<Entry> {
        self.with(|index| {
            if !index.iter().any(|s| s.id == id) {
                return None;
            }
            read_sealed(&entry_path(id))
                .map_err(|err| logger::log(&format!("history entry unreadable: {err}")))
                .ok()
        })
    }

    pub fn clear(&self) {
        self.with(|index| {
            for summary in index.drain(..) {
                remove(summary.id);
            }
        });
        logger::log("history cleared");
    }
}

/// A small PNG of the captured picture for the list, as a data: URL.
fn thumbnail(image: &SavedImage) -> Option<String> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&image.base64)
        .ok()?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut buffer).ok()?;
    let channels = match frame.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Grayscale => 1,
        png::ColorType::Indexed => return None,
    };
    let (w, h) = (frame.width, frame.height);
    let scale = (THUMB_SIZE as f64 / w.max(h) as f64).min(1.0);
    let (tw, th) = (
        ((w as f64 * scale).round() as u32).max(1),
        ((h as f64 * scale).round() as u32).max(1),
    );
    let mut pixels = Vec::with_capacity((tw * th * 4) as usize);
    // Box filter: average the source pixels each thumbnail pixel covers.
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1));
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1));
            let mut sum = [0u32; 4];
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    let p = &buffer[((y * w + x) as usize) * channels..][..channels];
                    let rgba = match channels {
                        4 => [p[0], p[1], p[2], p[3]],
                        3 => [p[0], p[1], p[2], 255],
                        2 => [p[0], p[0], p[0], p[1]],
                        _ => [p[0], p[0], p[0], 255],
                    };
                    for (s, v) in sum.iter_mut().zip(rgba) {
                        *s += v as u32;
                    }
                }
            }
            let n = ((y1.min(h) - y0) * (x1.min(w) - x0)).max(1);
            pixels.extend(sum.map(|s| (s / n) as u8));
        }
    }
    let small = crate::capture::encode(&crate::capture::Rgba {
        width: tw,
        height: th,
        pixels,
    })
    .ok()?;
    Some(format!("data:image/png;base64,{}", small.base64))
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
