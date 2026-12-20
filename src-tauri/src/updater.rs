//! One-click update from the GitHub releases of the QuickTranslate repository.
//!
//! The repository is addressed by its numeric id, not by owner name, so an
//! account rename (yoonch9009 -> boglefire on 2026-12-20 broke 2.0.5 and
//! older) cannot break or redirect the update check.
//!
//! Only `v2.*` releases carrying `QuickTranslate2.exe` count (v1 releases and
//! the v1 updater are left alone). The download must match the size and the
//! SHA-256 digest GitHub reports for the asset; then the running EXE is
//! renamed to `.previous`, the new one takes its name and is started, and
//! this process exits.

use crate::logger;
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager};

const RELEASES: &str = "https://api.github.com/repositories/1208342286/releases?per_page=30";
const REPO: &str = "QuickTranslate";
const ASSET: &str = "QuickTranslate2.exe";
const MAX_SIZE: u64 = 200 * 1024 * 1024;

#[derive(Clone, Debug, Serialize)]
pub struct Release {
    pub version: String,
    url: String,
    size: u64,
    sha256: String,
}

/// The newest release found by the last check, if it is newer than this build.
#[derive(Default)]
pub struct Updates {
    pub available: Mutex<Option<Release>>,
}

pub fn current_version() -> String {
    // A test build can pretend to be older to exercise the update.
    std::env::var("QT_FAKE_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string())
}

fn version_tuple(text: &str) -> Option<(u64, u64, u64)> {
    let core = text.trim_start_matches('v').split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    Some((
        parts.next()??,
        parts.next()??,
        parts.next().flatten().unwrap_or(0),
    ))
}

/// Pick the newest usable v2 release from the GitHub list.
fn pick(list: &[Value], current: &str) -> Option<Release> {
    let current = version_tuple(current)?;
    list.iter()
        .filter(|r| !r.get("draft").and_then(Value::as_bool).unwrap_or(true))
        .filter_map(|r| {
            let tag = r.get("tag_name")?.as_str()?;
            let version = version_tuple(tag)?;
            if version.0 != 2 || version <= current {
                return None;
            }
            let asset = r
                .get("assets")?
                .as_array()?
                .iter()
                .find(|a| a.get("name").and_then(Value::as_str) == Some(ASSET))?;
            if asset.get("state").and_then(Value::as_str) != Some("uploaded") {
                return None;
            }
            let url = asset.get("browser_download_url")?.as_str()?;
            if !is_release_download(url, tag) {
                return None;
            }
            let size = asset
                .get("size")?
                .as_u64()
                .filter(|s| *s > 0 && *s <= MAX_SIZE)?;
            let digest = asset.get("digest")?.as_str()?.strip_prefix("sha256:")?;
            if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            Some((
                version,
                Release {
                    version: tag.trim_start_matches('v').to_string(),
                    url: url.to_string(),
                    size,
                    sha256: digest.to_ascii_lowercase(),
                },
            ))
        })
        .max_by_key(|(version, _)| *version)
        .map(|(_, release)| release)
}

/// `https://github.com/<owner>/QuickTranslate/releases/download/<tag>/QuickTranslate2.exe`
/// for any valid owner name: the list comes from the repository id, and the
/// download is still checked against its size and SHA-256.
fn is_release_download(url: &str, tag: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://github.com/") else {
        return false;
    };
    let Some((owner, path)) = rest.split_once('/') else {
        return false;
    };
    let owner_ok = !owner.is_empty()
        && owner.len() <= 39
        && !owner.starts_with('-')
        && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    owner_ok && path == format!("{REPO}/releases/download/{tag}/{ASSET}")
}

pub async fn check(client: &reqwest::Client) -> Result<Option<Release>, String> {
    let list: Vec<Value> = client
        .get(RELEASES)
        .header("User-Agent", "QuickTranslate")
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("업데이트 정보를 받지 못했습니다: {e}"))?
        .error_for_status()
        .map_err(|e| format!("업데이트 정보를 받지 못했습니다: {e}"))?
        .json()
        .await
        .map_err(|e| format!("업데이트 정보를 읽지 못했습니다: {e}"))?;
    Ok(pick(&list, &current_version()))
}

/// Check and remember the result (for the tray item and the settings window).
pub async fn refresh(app: &AppHandle) -> Result<Option<Release>, String> {
    let client = app.state::<crate::engine::Engine>().client.clone();
    let found = check(&client).await?;
    *app.state::<Updates>().available.lock().unwrap() = found.clone();
    crate::set_update_label(app, found.as_ref().map(|r| r.version.as_str()));
    logger::log(&format!(
        "update check: current={} newest={}",
        current_version(),
        found.as_ref().map_or("none", |r| r.version.as_str())
    ));
    Ok(found)
}

fn exe_path() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| e.to_string())
}

/// Download, verify, swap the EXE and start the new one. On success the
/// caller exits; on failure nothing has changed.
pub async fn install(app: &AppHandle, release: &Release) -> Result<(), String> {
    let client = app.state::<crate::engine::Engine>().client.clone();
    let exe = exe_path()?;
    let download = exe.with_extension("exe.download");
    let previous = exe.with_extension("exe.previous");
    logger::log(&format!("update download {}", release.version));
    let response = client
        .get(&release.url)
        .header("User-Agent", "QuickTranslate")
        .timeout(Duration::from_secs(600))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("내려받지 못했습니다: {e}"))?;
    let mut hasher = Sha256::new();
    let mut bytes: Vec<u8> = Vec::with_capacity(release.size as usize);
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|e| format!("내려받다가 끊겼습니다: {e}"))?;
        if bytes.len() as u64 + chunk.len() as u64 > release.size {
            return Err("받은 파일이 예상보다 큽니다".into());
        }
        hasher.update(&chunk);
        bytes.extend_from_slice(&chunk);
    }
    let digest = format!("{:x}", hasher.finalize());
    if bytes.len() as u64 != release.size || digest != release.sha256 {
        logger::log("update rejected: size or sha256 mismatch");
        return Err("받은 파일이 릴리스 정보(크기·SHA-256)와 맞지 않아 설치하지 않았습니다".into());
    }
    std::fs::write(&download, &bytes).map_err(|e| format!("파일을 쓰지 못했습니다: {e}"))?;
    swap(&exe, &download, &previous)?;
    logger::log(&format!("update installed {}; restarting", release.version));
    start_after_exit(&exe)
}

/// Running EXEs can be renamed but not overwritten: move the current one
/// aside (kept as .previous) and put the new one in its place.
fn swap(exe: &Path, download: &Path, previous: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(previous);
    std::fs::rename(exe, previous).map_err(|e| format!("지금 버전을 옮기지 못했습니다: {e}"))?;
    if let Err(err) = std::fs::rename(download, exe) {
        let _ = std::fs::rename(previous, exe);
        return Err(format!("새 버전을 놓지 못했습니다: {err}"));
    }
    Ok(())
}

/// Start the new EXE; it waits for this process to exit before taking over
/// (the single-instance guard would otherwise send it away).
fn start_after_exit(exe: &Path) -> Result<(), String> {
    std::process::Command::new(exe)
        .env("QT_WAIT_PID", std::process::id().to_string())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("새 버전을 시작하지 못했습니다: {e}"))
}

/// Called first thing at startup: after an update, wait (up to 15 s) for
/// the old process to exit.
pub fn wait_for_previous() {
    let Some(pid) = std::env::var("QT_WAIT_PID")
        .ok()
        .and_then(|p| p.parse::<u32>().ok())
    else {
        return;
    };
    // SAFETY: plain Win32 calls on a handle we own and close.
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
        };
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(handle, 15_000);
            let _ = CloseHandle(handle);
        }
    }
    // SAFETY: still single-threaded at this point of startup.
    unsafe { std::env::remove_var("QT_WAIT_PID") };
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str, prerelease: bool, digest: &str) -> Value {
        release_from(tag, prerelease, digest, "boglefire")
    }

    fn release_from(tag: &str, prerelease: bool, digest: &str, owner: &str) -> Value {
        json!({
            "tag_name": tag, "draft": false, "prerelease": prerelease,
            "assets": [{
                "name": ASSET, "state": "uploaded", "size": 1000,
                "digest": digest,
                "browser_download_url": format!(
                    "https://github.com/{owner}/{REPO}/releases/download/{tag}/{ASSET}"
                ),
            }],
        })
    }

    #[test]
    fn picks_newest_v2_with_a_digest() {
        let good = format!("sha256:{}", "a".repeat(64));
        let list = vec![
            json!({"tag_name": "v1.10.0", "draft": false, "assets": []}),
            release("v2.0.1", true, &good),
            release("v2.1.0", false, "none"),
            release("v2.0.2", false, &good),
            release("v3.0.0", false, &good),
        ];
        assert_eq!(pick(&list, "2.0.0").unwrap().version, "2.0.2");
        assert!(pick(&list, "2.0.2").is_none());
    }

    #[test]
    fn accepts_any_owner_name_after_a_rename() {
        let good = format!("sha256:{}", "a".repeat(64));
        for owner in ["yoonch9009", "boglefire", "b0g1e"] {
            let list = vec![release_from("v2.0.6", false, &good, owner)];
            assert_eq!(pick(&list, "2.0.5").unwrap().version, "2.0.6", "{owner}");
        }
    }

    #[test]
    fn rejects_downloads_outside_the_release_path() {
        let tag = "v2.0.6";
        for url in [
            "https://evil.example/boglefire/QuickTranslate/releases/download/v2.0.6/QuickTranslate2.exe",
            "http://github.com/boglefire/QuickTranslate/releases/download/v2.0.6/QuickTranslate2.exe",
            "https://github.com/boglefire/Other/releases/download/v2.0.6/QuickTranslate2.exe",
            "https://github.com/boglefire/QuickTranslate/releases/download/v2.0.7/QuickTranslate2.exe",
            "https://github.com/boglefire/QuickTranslate/releases/download/v2.0.6/other.exe",
            "https://github.com/a/b/QuickTranslate/releases/download/v2.0.6/QuickTranslate2.exe",
            "https://github.com/-bad/QuickTranslate/releases/download/v2.0.6/QuickTranslate2.exe",
            "https://github.com//QuickTranslate/releases/download/v2.0.6/QuickTranslate2.exe",
        ] {
            assert!(!is_release_download(url, tag), "{url}");
        }
        assert!(is_release_download(
            "https://github.com/boglefire/QuickTranslate/releases/download/v2.0.6/QuickTranslate2.exe",
            tag
        ));
    }

    /// Real GitHub: the id-based feed lists the published releases.
    #[tokio::test]
    #[ignore]
    async fn live_release_feed() {
        let list: Vec<Value> = reqwest::Client::new()
            .get(RELEASES)
            .header("User-Agent", "QuickTranslate")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let found = pick(&list, "2.0.0").expect("a newer v2 release");
        assert!(found.url.contains("/QuickTranslate/releases/download/"));
        println!("newest = {} {}", found.version, found.url);
    }
}
