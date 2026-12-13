//! Runs translation jobs: queueing, provider calls, fallback, cache.

use crate::capture::{PngImage, Region};
use crate::openrouter::{self, ProviderError};
use crate::popup::{PopupView, Popups};
use crate::settings::{ModelChoice, Settings};
use crate::{lang, logger, secrets};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

const CACHE_TTL: Duration = Duration::from_secs(300);
const CACHE_MAX: usize = 200;
const WARM_EVERY: Duration = Duration::from_secs(20);

pub struct Engine {
    pub client: reqwest::Client,
    pub settings: Mutex<Settings>,
    permits: Arc<Semaphore>,
    next_job: AtomicU64,
    cache: Mutex<HashMap<String, (Instant, String, String)>>,
    last_warm: Mutex<Option<Instant>>,
}

impl Engine {
    pub fn new(settings: Settings) -> Self {
        let client = reqwest::Client::builder()
            .pool_idle_timeout(Duration::from_secs(600))
            .tcp_keepalive(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(8))
            .build()
            .expect("http client");
        let permits = Arc::new(Semaphore::new(settings.max_concurrent.max(1)));
        Self {
            client,
            settings: Mutex::new(settings),
            permits,
            next_job: AtomicU64::new(0),
            cache: Mutex::new(HashMap::new()),
            last_warm: Mutex::new(None),
        }
    }

    /// Open the HTTPS connection ahead of the request (cheap HEAD, result ignored).
    pub fn warm_up(&self) {
        {
            let mut last = self.last_warm.lock().unwrap();
            if last.is_some_and(|t| t.elapsed() < WARM_EVERY) {
                return;
            }
            *last = Some(Instant::now());
        }
        let client = self.client.clone();
        tauri::async_runtime::spawn(async move {
            let started = Instant::now();
            let mode = std::env::var("QT_WARM").unwrap_or_else(|_| "head".into());
            let request = match mode.as_str() {
                "off" => return,
                "get" => client.get(format!("{}/models/count", openrouter::BASE)),
                _ => client.head(format!("{}/models", openrouter::BASE)),
            };
            match request.send().await {
                Ok(r) => logger::log(&format!(
                    "warm {mode} status={} version={:?} ms={}",
                    r.status().as_u16(),
                    r.version(),
                    started.elapsed().as_millis()
                )),
                Err(e) => logger::log(&format!("warm {mode} failed: {e}")),
            }
        });
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn system_prompt(target: &str) -> String {
    let lang = lang::language_name(target);
    format!(
        "You are a professional translator. Translate the user's text into {lang}. \
         Preserve the meaning, tone, formatting, line breaks, lists and code blocks. \
         Keep code, URLs, numbers and proper nouns as they are unless {lang} has a standard form. \
         Output only the translation, with no notes, quotes or explanations."
    )
}

/// Instructions for image translation. The model reads the image itself; the
/// source language is unknown, so it picks the direction from what it sees.
pub fn image_system_prompt(foreign: &str) -> String {
    let foreign = lang::language_name(foreign);
    format!(
        "You are a professional translator. Read all the text in the image and translate it into Korean. \
         If the text is already Korean, translate it into {foreign} instead. \
         Japanese may be written vertically (top to bottom, right to left) and may carry ruby, \
         the small reading aids beside kanji: use ruby only to understand the reading and do not translate it separately. \
         Follow the reading order of the original and keep its line breaks. \
         Output only the translation, with no notes, quotes or explanations. \
         If the image has no readable text, output exactly: (텍스트 없음)"
    )
}

pub enum Input {
    Text(String),
    Image(PngImage),
}

/// Show a popup and translate `text` in it.
pub fn translate_text(app: &AppHandle, text: String) {
    start(app, Input::Text(text), None);
}

/// Show a popup (beside `anchor`, when given) and translate the image in it.
pub fn translate_image(app: &AppHandle, image: PngImage, anchor: Option<Region>) {
    start(app, Input::Image(image), anchor);
}

fn start(app: &AppHandle, input: Input, anchor: Option<Region>) {
    let engine = app.state::<Engine>();
    let popups = app.state::<Popups>();
    let mut settings = engine.settings.lock().unwrap().clone();
    let job = engine.next_job.fetch_add(1, Ordering::Relaxed) + 1;
    let cancel = CancellationToken::new();
    let (target, target_label) = match &input {
        Input::Text(text) => {
            let target = lang::target_for(text, &settings.foreign_language);
            let label = lang::language_label(&target).to_string();
            (target, label)
        }
        Input::Image(_) => {
            // Image jobs run on the image model when one is set.
            if let Some(image_model) = settings.image_model.clone() {
                settings.primary = image_model;
            }
            // The model picks the direction from the image, so no target is shown.
            ("ko".to_string(), String::new())
        }
    };
    let base = PopupView {
        status: "waiting".into(),
        target_label,
        image: matches!(input, Input::Image(_)),
        model: settings.primary.model.clone(),
        effort: settings.primary.effort.clone(),
        started_at_ms: now_unix_ms(),
        font_size: settings.font_size,
        line_height: settings.line_height,
        ..PopupView::default()
    };
    let label = match popups.acquire(
        app,
        settings.new_window_each_time,
        job,
        cancel.clone(),
        base,
        anchor,
    ) {
        Ok(label) => label,
        Err(err) => {
            logger::log(&format!("popup acquire failed: {err}"));
            return;
        }
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        run_job(&app, &label, job, &input, &target, &settings, &cancel).await;
        app.state::<Popups>().ensure_spare(&app);
    });
}

pub fn show_message(app: &AppHandle, message: &str) {
    let engine = app.state::<Engine>();
    let settings = engine.settings.lock().unwrap().clone();
    let job = engine.next_job.fetch_add(1, Ordering::Relaxed) + 1;
    let view = PopupView {
        status: "error".into(),
        error: Some(message.into()),
        font_size: settings.font_size,
        line_height: settings.line_height,
        ..PopupView::default()
    };
    let popups = app.state::<Popups>();
    let _ = popups.acquire(
        app,
        settings.new_window_each_time,
        job,
        CancellationToken::new(),
        view,
        None,
    );
}

async fn run_job(
    app: &AppHandle,
    label: &str,
    job: u64,
    input: &Input,
    target: &str,
    settings: &Settings,
    cancel: &CancellationToken,
) {
    let engine = app.state::<Engine>();
    let popups = app.state::<Popups>();
    let started = Instant::now();
    let (system, source_key) = match input {
        Input::Text(text) => {
            logger::log(&format!(
                "job={job} queued chars={} target={target}",
                text.chars().count()
            ));
            (system_prompt(target), format!("text|{target}|{text}"))
        }
        Input::Image(image) => {
            logger::log(&format!(
                "job={job} queued image={}x{} png_b64={}",
                image.width,
                image.height,
                image.base64.len()
            ));
            (
                image_system_prompt(&settings.foreign_language),
                format!(
                    "image|{}|{:x}",
                    settings.foreign_language, image.fingerprint
                ),
            )
        }
    };
    let user_content = || match input {
        Input::Text(text) => serde_json::Value::String(text.clone()),
        Input::Image(image) => openrouter::image_content(&image.base64),
    };

    let cache_key = |c: &ModelChoice| {
        format!(
            "{}|{:?}|{:?}|{:?}|{source_key}",
            c.model, c.effort, c.temperature, c.top_p
        )
    };
    if let Some((model, hit)) = cached(&engine, &cache_key(&settings.primary)) {
        popups.update(app, label, job, |v| {
            v.status = "done".into();
            v.text = hit;
            v.model = model;
            v.first_ms = Some(0);
            v.total_ms = Some(0);
            v.notice = Some("최근 번역을 다시 보여 줍니다".into());
        });
        logger::log(&format!("job={job} cache_hit"));
        return;
    }

    let Some(key) = secrets::read(secrets::OPENROUTER) else {
        fail(app, label, job, &ProviderError::NoKey.user_message());
        return;
    };

    let permit = tokio::select! {
        _ = cancel.cancelled() => return,
        p = engine.permits.clone().acquire_owned() => p,
    };
    let Ok(_permit) = permit else { return };

    let mut attempts = vec![settings.primary.clone()];
    let fallback = &settings.fallback;
    if !fallback.model.trim().is_empty() && fallback.model != settings.primary.model {
        attempts.push(fallback.clone());
    }

    let mut last_error: Option<ProviderError> = None;
    for (index, choice) in attempts.iter().enumerate() {
        if index > 0 {
            let reason = last_error
                .as_ref()
                .map(ProviderError::short_reason)
                .unwrap_or_default();
            popups.update(app, label, job, |v| {
                v.status = "waiting".into();
                v.text.clear();
                v.model = choice.model.clone();
                v.effort = choice.effort.clone();
                v.first_ms = None;
                v.notice = Some(format!("폴백 · {reason}"));
            });
        }
        if !choice.model.starts_with("openrouter/") {
            last_error = Some(ProviderError::Stream("아직 연결되지 않은 제공자".into()));
            continue;
        }
        let attempt_started = Instant::now();
        logger::log(&format!(
            "job={job} attempt model={} effort={:?}",
            choice.model, choice.effort
        ));
        let mut first_seen = false;
        let mut output = String::new();
        let result = openrouter::stream(
            &engine.client,
            &key,
            choice,
            &system,
            user_content(),
            cancel,
            Duration::from_secs(settings.first_token_timeout_s.max(1)),
            Duration::from_secs(settings.stall_timeout_s.max(1)),
            |delta| {
                output.push_str(delta);
                let first = (!first_seen).then(|| attempt_started.elapsed().as_millis() as u64);
                first_seen = true;
                popups.update(app, label, job, |v| {
                    v.status = "streaming".into();
                    v.text.push_str(delta);
                    if let Some(ms) = first {
                        v.first_ms = Some(ms);
                    }
                });
            },
        )
        .await;
        match result {
            Ok(done) => {
                let total = attempt_started.elapsed().as_millis() as u64;
                let shown_model = done
                    .served_model
                    .map(|m| format!("openrouter/{m}"))
                    .unwrap_or_else(|| choice.model.clone());
                popups.update(app, label, job, |v| {
                    v.status = "done".into();
                    v.total_ms = Some(total);
                    v.first_ms = Some(done.first_token_ms);
                });
                store(
                    &engine,
                    cache_key(choice),
                    shown_model,
                    output.trim().to_string(),
                );
                logger::log(&format!(
                    "job={job} completed model={} first_ms={} total_ms={total} job_ms={} out_chars={}",
                    choice.model,
                    done.first_token_ms,
                    started.elapsed().as_millis(),
                    output.chars().count()
                ));
                return;
            }
            Err(ProviderError::Cancelled) => {
                logger::log(&format!("job={job} cancelled"));
                return;
            }
            Err(err) => {
                logger::log(&format!(
                    "job={job} failed model={} reason={}",
                    choice.model,
                    err.log_reason()
                ));
                last_error = Some(err);
            }
        }
    }
    let message = last_error
        .map(|e| e.user_message())
        .unwrap_or_else(|| "번역하지 못했습니다".into());
    fail(app, label, job, &message);
}

fn fail(app: &AppHandle, label: &str, job: u64, message: &str) {
    app.state::<Popups>().update(app, label, job, |v| {
        v.status = "error".into();
        v.error = Some(message.to_string());
    });
}

fn cached(engine: &Engine, key: &str) -> Option<(String, String)> {
    let cache = engine.cache.lock().unwrap();
    cache
        .get(key)
        .filter(|(at, _, _)| at.elapsed() < CACHE_TTL)
        .map(|(_, model, text)| (model.clone(), text.clone()))
}

fn store(engine: &Engine, key: String, model: String, text: String) {
    if text.is_empty() {
        return;
    }
    let mut cache = engine.cache.lock().unwrap();
    cache.retain(|_, (at, _, _)| at.elapsed() < CACHE_TTL);
    if cache.len() >= CACHE_MAX
        && let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, (at, _, _))| *at)
            .map(|(k, _)| k.clone())
    {
        cache.remove(&oldest);
    }
    cache.insert(key, (Instant::now(), model, text));
}
