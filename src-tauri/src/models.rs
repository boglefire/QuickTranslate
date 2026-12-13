//! Model catalog for the settings and model-picker screens.
//!
//! - OpenRouter: the public `/models` list (text-output models only); speed
//!   per model from `/models/{id}/endpoints`, fetched on demand.
//! - Claude: the Models API (needs the Claude key).
//! - DeepSeek: its `/models` API (needs the DeepSeek key).
//! - Codex: the app-server's `model/list` for the signed-in plan.
//!
//! Nothing about a model is typed in here. What a vendor's own list lacks
//! (Claude and DeepSeek give no prices; Claude gives no default effort) comes
//! from the same model on OpenRouter: its default effort and recommended
//! values, and the price of the vendor's own endpoint there.

use crate::provider::{Provider, ProviderError};
use crate::{codex, secrets};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CATALOG_MAX_AGE_S: u64 = 6 * 3600;
const STATS_MAX_AGE: Duration = Duration::from_secs(30 * 60);
const EFFORT_ORDER: [&str; 8] = [
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ModelInfo {
    /// Full id with the provider prefix, as stored in settings.
    pub id: String,
    pub name: String,
    pub provider: String,
    /// Unix seconds.
    pub created: Option<i64>,
    pub context: Option<u64>,
    pub image_input: bool,
    /// USD per 1M tokens; None when not billed per token (Codex plan).
    pub price_in: Option<f64>,
    pub price_out: Option<f64>,
    /// Efforts the model takes, weakest first. Empty: no reasoning control.
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    /// Reasoning can only be switched on or off ("none" / "low").
    pub effort_toggle: bool,
    /// Sampling parameters the model takes (temperature, top_p).
    pub params: Vec<String>,
    /// The model maker's defaults for those parameters.
    pub param_defaults: Map<String, Value>,
    /// Claude: how thinking is turned off ("disabled" or "between_tools");
    /// None where it cannot be.
    pub thinking_off: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub fetched_at: u64,
    pub models: Vec<ModelInfo>,
    /// Providers that could not be read this time (their last list is kept).
    #[serde(default)]
    pub errors: Vec<String>,
    /// Providers left out because their key is not stored.
    #[serde(default)]
    pub missing_keys: Vec<String>,
}

/// The last catalog by model id, for building requests.
static INDEX: RwLock<Option<HashMap<String, ModelInfo>>> = RwLock::new(None);

fn set_index(models: &[ModelInfo]) {
    let map = models.iter().map(|m| (m.id.clone(), m.clone())).collect();
    *INDEX.write().unwrap() = Some(map);
}

/// What the last catalog says about a model (loaded from disk at first use).
pub fn lookup(id: &str) -> Option<ModelInfo> {
    if INDEX.read().unwrap().is_none() {
        let cached = std::fs::read(cache_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Catalog>(&bytes).ok())
            .map(|c| c.models)
            .unwrap_or_default();
        set_index(&cached);
    }
    INDEX.read().unwrap().as_ref()?.get(id).cloned()
}

/// The choice as sent, so that what the settings show is what is used:
/// - "기본" effort sends the default shown next to it (for Claude that value
///   comes from OpenRouter, so leaving it unsent could differ);
/// - an empty temperature/top_p takes the model maker's published value when
///   there is one (otherwise it stays unsent).
pub fn effective(choice: &crate::settings::ModelChoice) -> crate::settings::ModelChoice {
    let mut out = choice.clone();
    if let Some(info) = lookup(&choice.model) {
        let default = |param: &str| {
            info.params
                .iter()
                .any(|p| p == param)
                .then(|| info.param_defaults.get(param).and_then(Value::as_f64))
                .flatten()
        };
        if out.effort.as_deref().is_none_or(str::is_empty)
            && let Some(effort) = &info.default_effort
            && info.efforts.contains(effort)
        {
            out.effort = Some(effort.clone());
        }
        if out.temperature.is_none() {
            out.temperature = default("temperature");
        }
        if out.top_p.is_none() {
            out.top_p = default("top_p");
        }
    }
    out
}

#[derive(Clone, Debug, Serialize)]
pub struct Speed {
    pub id: String,
    /// Best p50 time to first token among healthy endpoints, last 30 minutes.
    pub latency_ms: Option<f64>,
    /// Best p50 tokens per second.
    pub throughput: Option<f64>,
}

#[derive(Default)]
pub struct Models {
    catalog: tokio::sync::Mutex<Option<Catalog>>,
    speeds: Mutex<HashMap<String, (Instant, Speed)>>,
}

fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn cache_path() -> std::path::PathBuf {
    crate::settings::data_dir().join("models-v2b.json")
}

pub fn sort_efforts(efforts: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut list: Vec<String> = efforts.into_iter().filter(|e| !e.is_empty()).collect();
    list.sort_by_key(|e| {
        EFFORT_ORDER
            .iter()
            .position(|o| o == e)
            .unwrap_or(EFFORT_ORDER.len())
    });
    list.dedup();
    list
}

fn per_million(price: Option<&Value>) -> Option<f64> {
    let value = match price? {
        Value::String(s) => s.parse::<f64>().ok()?,
        Value::Number(n) => n.as_f64()?,
        _ => return None,
    };
    // Rounded so 1e-7 per token reads 0.1, not 0.09999999999999999.
    (value >= 0.0).then_some((value * 1_000_000.0 * 1e6).round() / 1e6)
}

/// One entry of OpenRouter's `/models`; None for models that output anything
/// besides text (image, audio, video generators).
pub fn from_openrouter(item: &Value) -> Option<ModelInfo> {
    let outputs = item
        .pointer("/architecture/output_modalities")?
        .as_array()?;
    if outputs.len() != 1 || outputs[0] != "text" {
        return None;
    }
    let id = item.get("id")?.as_str()?;
    // Batch variants answer hours later; they cannot translate live.
    if id.ends_with(":batch") {
        return None;
    }
    let inputs = item
        .pointer("/architecture/input_modalities")
        .and_then(Value::as_array);
    let supported: Vec<&str> = item
        .get("supported_parameters")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut info = ModelInfo {
        id: format!("openrouter/{id}"),
        name: item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string(),
        provider: "OpenRouter".into(),
        created: item.get("created").and_then(Value::as_i64),
        context: item.get("context_length").and_then(Value::as_u64),
        image_input: inputs.is_some_and(|a| a.iter().any(|v| v == "image")),
        price_in: per_million(item.pointer("/pricing/prompt")),
        price_out: per_million(item.pointer("/pricing/completion")),
        ..ModelInfo::default()
    };
    if let Some(reasoning) = item.get("reasoning").filter(|r| r.is_object()) {
        let mandatory = reasoning.get("mandatory").and_then(Value::as_bool) == Some(true);
        let listed: Vec<String> = reasoning
            .get("supported_efforts")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if listed.is_empty() {
            // Reasoning that can only be switched on or off.
            info.efforts = if mandatory {
                vec![]
            } else {
                vec!["none".into(), "low".into()]
            };
            info.effort_toggle = !mandatory;
        } else {
            info.efforts = sort_efforts(listed.into_iter().filter(|e| !(mandatory && e == "none")));
        }
        info.default_effort = reasoning
            .get("default_effort")
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    for param in ["temperature", "top_p"] {
        if supported.contains(&param) {
            info.params.push(param.into());
            if let Some(value) = item
                .pointer(&format!("/default_parameters/{param}"))
                .filter(|v| v.is_number())
            {
                info.param_defaults.insert(param.into(), value.clone());
            }
        }
    }
    Some(info)
}

pub fn from_claude(item: &Value) -> Option<ModelInfo> {
    let id = item.get("id")?.as_str()?;
    let supported = |pointer: &str| item.pointer(pointer).and_then(Value::as_bool) == Some(true);
    let thinking_off = ["disabled", "between_tools"]
        .into_iter()
        .find(|kind| supported(&format!("/capabilities/thinking/types/{kind}/supported")))
        .map(str::to_string);
    let mut efforts: Vec<String> = ["low", "medium", "high", "xhigh", "max"]
        .iter()
        .filter(|e| supported(&format!("/capabilities/effort/{e}/supported")))
        .map(|e| e.to_string())
        .collect();
    if !efforts.is_empty() && thinking_off.is_some() {
        efforts.insert(0, "none".into());
    }
    Some(ModelInfo {
        id: format!("claude/{id}"),
        name: item
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string(),
        provider: "Claude".into(),
        created: item
            .get("created_at")
            .and_then(Value::as_str)
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.timestamp()),
        context: item.get("max_input_tokens").and_then(Value::as_u64),
        image_input: supported("/capabilities/image_input/supported"),
        efforts,
        thinking_off,
        ..ModelInfo::default()
    })
}

/// One entry of DeepSeek's `/models`.
pub fn from_deepseek(item: &Value) -> Option<ModelInfo> {
    let id = item.get("id")?.as_str()?;
    let list = |key: &str| -> Vec<String> {
        item.get(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let outputs = list("output_modalities");
    if !outputs.is_empty() && outputs != ["text"] {
        return None;
    }
    let levels = item
        .pointer("/effort/supported_levels")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Some(ModelInfo {
        id: format!("deepseek/{id}"),
        name: item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string(),
        provider: "DeepSeek".into(),
        context: item.get("context_window").and_then(Value::as_u64),
        image_input: list("input_modalities").iter().any(|m| m == "image"),
        efforts: sort_efforts(levels),
        default_effort: item
            .pointer("/effort/default_level")
            .and_then(Value::as_str)
            .map(str::to_string),
        ..ModelInfo::default()
    })
}

/// A model name without the "Vendor: " prefix, letters and digits only.
fn name_key(name: &str) -> String {
    name.rsplit(": ")
        .next()
        .unwrap_or(name)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// The same model on OpenRouter: the exact name, else the newest whose name
/// only adds a date or version suffix ("DeepSeek V4 Pro 0813").
fn openrouter_twin<'a>(
    model: &ModelInfo,
    vendor: &str,
    openrouter: &'a [ModelInfo],
) -> Option<&'a ModelInfo> {
    let key = name_key(&model.name);
    let prefix = format!("openrouter/{vendor}/");
    let candidates: Vec<&ModelInfo> = openrouter
        .iter()
        .filter(|m| m.id.starts_with(&prefix) && !m.id.contains(':'))
        .collect();
    candidates
        .iter()
        .find(|m| name_key(&m.name) == key)
        .or_else(|| {
            candidates
                .iter()
                .filter(|m| {
                    name_key(&m.name).strip_prefix(&key).is_some_and(|rest| {
                        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
                    })
                })
                .max_by_key(|m| m.created.unwrap_or(0))
        })
        .copied()
}

/// The price and sampling parameters of the vendor's own endpoint for an
/// OpenRouter model (e.g. the "DeepSeek" endpoint of a DeepSeek model).
async fn vendor_endpoint(
    client: &reqwest::Client,
    openrouter_id: &str,
    vendor: &str,
) -> Option<(Option<f64>, Option<f64>, Vec<String>)> {
    let path = openrouter_id.strip_prefix("openrouter/")?;
    let body: Value = client
        .get(format!(
            "https://openrouter.ai/api/v1/models/{path}/endpoints"
        ))
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    let endpoint = body
        .pointer("/data/endpoints")?
        .as_array()?
        .iter()
        .find(|e| {
            e.get("provider_name")
                .and_then(Value::as_str)
                .is_some_and(|p| p.eq_ignore_ascii_case(vendor))
        })?;
    let params = endpoint
        .get("supported_parameters")
        .and_then(Value::as_array)
        .map(|a| {
            ["temperature", "top_p"]
                .into_iter()
                .filter(|p| a.iter().any(|v| v == p))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Some((
        per_million(endpoint.pointer("/pricing/prompt")),
        per_million(endpoint.pointer("/pricing/completion")),
        params,
    ))
}

/// Fill what Claude's and DeepSeek's own lists lack from their OpenRouter twins.
async fn fill_from_openrouter(
    client: &reqwest::Client,
    models: &mut [ModelInfo],
    openrouter: &[ModelInfo],
) {
    let vendor_of = |m: &ModelInfo| match m.provider.as_str() {
        "Claude" => Some(("anthropic", "Anthropic")),
        "DeepSeek" => Some(("deepseek", "DeepSeek")),
        _ => None,
    };
    let twins: Vec<Option<ModelInfo>> = models
        .iter()
        .map(|m| {
            vendor_of(m).and_then(|(prefix, _)| openrouter_twin(m, prefix, openrouter).cloned())
        })
        .collect();
    let endpoints = futures_util::future::join_all(models.iter().zip(&twins).map(|(m, twin)| {
        let vendor = vendor_of(m).map(|(_, name)| name);
        async move {
            match (twin, vendor) {
                (Some(twin), Some(vendor)) => vendor_endpoint(client, &twin.id, vendor).await,
                _ => None,
            }
        }
    }))
    .await;
    for ((model, twin), endpoint) in models.iter_mut().zip(twins).zip(endpoints) {
        let Some(twin) = twin else { continue };
        if model.default_effort.is_none() {
            model.default_effort = twin.default_effort.clone();
        }
        // DeepSeek's list leaves out "none"; its OpenRouter twin shows
        // whether thinking can be turned off.
        if model.provider == "DeepSeek"
            && !model.efforts.is_empty()
            && !model.efforts.iter().any(|e| e == "none")
            && twin.efforts.iter().any(|e| e == "none")
        {
            model.efforts.insert(0, "none".into());
        }
        let (price_in, price_out, params) =
            endpoint.unwrap_or((twin.price_in, twin.price_out, twin.params.clone()));
        model.price_in = price_in;
        model.price_out = price_out;
        // Claude's API version rejects sampling parameters.
        if model.provider != "Claude" {
            model.param_defaults = twin
                .param_defaults
                .iter()
                .filter(|(k, _)| params.contains(k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            model.params = params;
        }
    }
}

pub fn from_codex(item: &Value) -> Option<ModelInfo> {
    if item.get("hidden").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let id = item
        .get("model")
        .or_else(|| item.get("id"))
        .and_then(Value::as_str)?;
    let efforts = item
        .get("supportedReasoningEfforts")
        .and_then(Value::as_array)
        .map(|a| {
            sort_efforts(
                a.iter()
                    .filter_map(|e| e.get("reasoningEffort").and_then(Value::as_str))
                    // "ultra" hands the task to several agents: not for translating.
                    .filter(|e| *e != "ultra")
                    .map(str::to_string),
            )
        })
        .unwrap_or_default();
    Some(ModelInfo {
        id: format!("codex/{id}"),
        name: item
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string(),
        provider: "Codex".into(),
        image_input: item
            .get("inputModalities")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|v| v == "image")),
        efforts,
        default_effort: item
            .get("defaultReasoningEffort")
            .and_then(Value::as_str)
            .map(str::to_string),
        ..ModelInfo::default()
    })
}

async fn fetch_openrouter(client: &reqwest::Client) -> Result<Vec<ModelInfo>, String> {
    let body: Value = client
        .get("https://openrouter.ai/api/v1/models")
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let list = body
        .get("data")
        .and_then(Value::as_array)
        .ok_or("no data")?;
    Ok(list.iter().filter_map(from_openrouter).collect())
}

async fn fetch_claude(client: &reqwest::Client, key: &str) -> Result<Vec<ModelInfo>, String> {
    let body: Value = client
        .get("https://api.anthropic.com/v1/models?limit=100")
        .header("x-api-key", key)
        .header("anthropic-version", "2026-10-21")
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let list = body
        .get("data")
        .and_then(Value::as_array)
        .ok_or("no data")?;
    Ok(list.iter().filter_map(from_claude).collect())
}

async fn fetch_deepseek(client: &reqwest::Client, key: &str) -> Result<Vec<ModelInfo>, String> {
    let body: Value = client
        .get("https://api.deepseek.com/models")
        .bearer_auth(key)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let list = body
        .get("data")
        .and_then(Value::as_array)
        .ok_or("no data")?;
    Ok(list.iter().filter_map(from_deepseek).collect())
}

/// A provider's list, or why there is none.
enum Listed {
    Models(Vec<ModelInfo>),
    NoKey,
    Failed(String),
}

async fn keyed<F, Fut>(key_name: &str, fetch: F) -> Listed
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<ModelInfo>, String>>,
{
    match secrets::read(key_name) {
        None => Listed::NoKey,
        Some(key) => match fetch(key).await {
            Ok(list) => Listed::Models(list),
            Err(err) => Listed::Failed(err),
        },
    }
}

async fn fetch_codex() -> Result<Vec<ModelInfo>, String> {
    let list = codex::list_models()
        .await
        .map_err(|e: ProviderError| e.user_message())?;
    Ok(list.iter().filter_map(from_codex).collect())
}

impl Models {
    /// The catalog: from memory, else from disk, refreshed when old or `force`d.
    pub async fn catalog(&self, client: &reqwest::Client, force: bool) -> Catalog {
        let mut slot = self.catalog.lock().await;
        if slot.is_none() {
            *slot = std::fs::read(cache_path())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Catalog>(&bytes).ok());
        }
        let fresh = slot
            .as_ref()
            .is_some_and(|c| now_s().saturating_sub(c.fetched_at) < CATALOG_MAX_AGE_S);
        if fresh && !force {
            return slot.clone().unwrap_or_default();
        }
        let previous = slot.clone().unwrap_or_default();
        let (openrouter, claude, deepseek, codex) = tokio::join!(
            fetch_openrouter(client),
            keyed(secrets::CLAUDE, |key| async move {
                fetch_claude(client, &key).await
            }),
            keyed(secrets::DEEPSEEK, |key| async move {
                fetch_deepseek(client, &key).await
            }),
            fetch_codex()
        );
        let to_listed = |r: Result<Vec<ModelInfo>, String>| match r {
            Ok(list) => Listed::Models(list),
            Err(err) => Listed::Failed(err),
        };
        let mut models = Vec::new();
        let mut errors = Vec::new();
        let mut missing_keys = Vec::new();
        for (provider, listed) in [
            ("OpenRouter", to_listed(openrouter)),
            ("Claude", claude),
            ("DeepSeek", deepseek),
            ("Codex", to_listed(codex)),
        ] {
            match listed {
                Listed::Models(list) => models.extend(list),
                Listed::NoKey => missing_keys.push(provider.to_string()),
                Listed::Failed(err) => {
                    crate::logger::log(&format!("models {provider} failed: {err}"));
                    errors.push(format!("{provider}: {err}"));
                    models.extend(
                        previous
                            .models
                            .iter()
                            .filter(|m| m.provider == provider)
                            .cloned(),
                    );
                }
            }
        }
        let openrouter_models: Vec<ModelInfo> = models
            .iter()
            .filter(|m| m.provider == "OpenRouter")
            .cloned()
            .collect();
        fill_from_openrouter(client, &mut models, &openrouter_models).await;
        let catalog = Catalog {
            fetched_at: now_s(),
            models,
            errors,
            missing_keys,
        };
        if let Ok(bytes) = serde_json::to_vec(&catalog) {
            let _ = std::fs::write(cache_path(), bytes);
        }
        crate::logger::log(&format!(
            "models catalog refreshed: {}",
            catalog.models.len()
        ));
        set_index(&catalog.models);
        *slot = Some(catalog.clone());
        catalog
    }

    /// Speeds for OpenRouter models, a few at a time; cached for 30 minutes.
    pub async fn speeds(&self, client: &reqwest::Client, ids: Vec<String>) -> Vec<Speed> {
        let mut known = Vec::new();
        let mut missing = Vec::new();
        {
            let cache = self.speeds.lock().unwrap();
            for id in ids {
                match cache
                    .get(&id)
                    .filter(|(at, _)| at.elapsed() < STATS_MAX_AGE)
                {
                    Some((_, speed)) => known.push(speed.clone()),
                    None if Provider::of(&id).0 == Provider::OpenRouter => missing.push(id),
                    None => {}
                }
            }
        }
        let fetched: Vec<Speed> = futures_util::stream::iter(missing)
            .map(|id| async move { fetch_speed(client, &id).await })
            .buffer_unordered(6)
            .filter_map(|s| async move { s })
            .collect()
            .await;
        {
            let mut cache = self.speeds.lock().unwrap();
            for speed in &fetched {
                cache.insert(speed.id.clone(), (Instant::now(), speed.clone()));
            }
        }
        known.extend(fetched);
        known
    }
}

async fn fetch_speed(client: &reqwest::Client, id: &str) -> Option<Speed> {
    let (_, model) = Provider::of(id);
    let url = format!("https://openrouter.ai/api/v1/models/{model}/endpoints");
    let mut request = client.get(url).timeout(Duration::from_secs(15));
    // The public answer can leave the live stats empty; ask as the user when we can.
    if let Some(key) = crate::secrets::read(crate::secrets::OPENROUTER) {
        request = request.bearer_auth(key);
    }
    let body: Value = request.send().await.ok()?.json().await.ok()?;
    Some(summarize_endpoints(id, &body))
}

/// Best p50 latency and throughput among endpoints that are up.
pub fn summarize_endpoints(id: &str, body: &Value) -> Speed {
    let endpoints = body
        .pointer("/data/endpoints")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let healthy = endpoints
        .iter()
        .filter(|e| e.get("status").and_then(Value::as_i64).unwrap_or(0) == 0);
    let p50 = |e: &Value, key: &str| e.pointer(&format!("/{key}/p50")).and_then(Value::as_f64);
    let mut latency: Option<f64> = None;
    let mut throughput: Option<f64> = None;
    for e in healthy {
        if let Some(v) = p50(e, "latency_last_30m") {
            latency = Some(latency.map_or(v, |l| l.min(v)));
        }
        if let Some(v) = p50(e, "throughput_last_30m") {
            throughput = Some(throughput.map_or(v, |t| t.max(v)));
        }
    }
    Speed {
        id: id.to_string(),
        latency_ms: latency,
        throughput,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn openrouter_text_models_only_with_efforts_and_params() {
        let item = json!({
            "id": "x/y", "name": "X: Y", "created": 100, "context_length": 1000,
            "architecture": {"input_modalities": ["text", "image"], "output_modalities": ["text"]},
            "pricing": {"prompt": "0.00000015", "completion": "0.0000006"},
            "supported_parameters": ["reasoning", "temperature", "top_k"],
            "default_parameters": {"temperature": 0.7},
            "reasoning": {"mandatory": true, "supported_efforts": ["max", "high", "low", "none"], "default_effort": "high"}
        });
        let m = from_openrouter(&item).unwrap();
        assert_eq!(m.id, "openrouter/x/y");
        assert!(m.image_input);
        assert!((m.price_in.unwrap() - 0.15).abs() < 1e-9);
        assert!((m.price_out.unwrap() - 0.6).abs() < 1e-9);
        assert_eq!(m.efforts, ["low", "high", "max"]);
        assert_eq!(m.params, ["temperature"]);
        assert_eq!(m.param_defaults["temperature"], 0.7);

        let mut image_gen = item.clone();
        image_gen["architecture"]["output_modalities"] = json!(["image", "text"]);
        assert!(from_openrouter(&image_gen).is_none());

        let mut toggle = item.clone();
        toggle["reasoning"] = json!({"mandatory": false});
        let m = from_openrouter(&toggle).unwrap();
        assert_eq!(m.efforts, ["none", "low"]);
        assert!(m.effort_toggle);
    }

    #[test]
    fn claude_and_codex_entries() {
        let item = json!({
            "id": "claude-opus-5-5", "display_name": "Claude Opus 5.5",
            "created_at": "2026-10-01T00:00:00Z", "max_input_tokens": 1000000,
            "capabilities": {"image_input": {"supported": true},
                "effort": {"supported": true, "low": {"supported": true}, "medium": {"supported": true},
                           "high": {"supported": true}, "xhigh": {"supported": false}, "max": {"supported": true}}}
        });
        let m = from_claude(&item).unwrap();
        assert_eq!(m.efforts, ["low", "medium", "high", "max"]);
        assert!(m.thinking_off.is_none());
        assert!(m.created.is_some());

        let haiku = json!({"id": "claude-haiku-5-5", "display_name": "Claude Haiku 5.5",
            "capabilities": {"effort": {"low": {"supported": true}},
                "thinking": {"types": {"disabled": {"supported": true}, "between_tools": {"supported": false}}}}});
        let m = from_claude(&haiku).unwrap();
        assert_eq!(m.efforts, ["none", "low"]);
        assert_eq!(m.thinking_off.as_deref(), Some("disabled"));

        let ds = json!({"id": "deepseek-flash", "name": "DeepSeek-V4.1-Flash", "context_window": 1048576,
            "input_modalities": ["text", "image"], "output_modalities": ["text"],
            "effort": {"default_level": "high", "supported_levels": ["max", "low", "high"]}});
        let m = from_deepseek(&ds).unwrap();
        assert_eq!(m.id, "deepseek/deepseek-flash");
        assert_eq!(m.efforts, ["low", "high", "max"]);
        assert_eq!(m.default_effort.as_deref(), Some("high"));
        assert!(m.image_input);

        let codex = json!({"model": "gpt-6-luna", "displayName": "GPT-6-Luna", "hidden": false,
            "inputModalities": ["text", "image"], "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [{"reasoningEffort": "high"}, {"reasoningEffort": "low"}, {"reasoningEffort": "ultra"}]});
        let m = from_codex(&codex).unwrap();
        assert_eq!(m.id, "codex/gpt-6-luna");
        assert_eq!(m.efforts, ["low", "high"]);
        assert!(m.price_in.is_none());
    }

    #[test]
    fn effective_fills_default_effort_and_published_sampling_values() {
        let mut defaults = Map::new();
        defaults.insert("temperature".into(), json!(1));
        defaults.insert("top_p".into(), json!(0.95));
        set_index(&[ModelInfo {
            id: "openrouter/test/qwen".into(),
            efforts: vec!["none".into(), "high".into()],
            default_effort: Some("high".into()),
            params: vec!["temperature".into(), "top_p".into()],
            param_defaults: defaults,
            ..ModelInfo::default()
        }]);
        let choice = crate::settings::ModelChoice::new("openrouter/test/qwen", None);
        let sent = effective(&choice);
        assert_eq!(sent.effort.as_deref(), Some("high"));
        assert_eq!(sent.temperature, Some(1.0));
        assert_eq!(sent.top_p, Some(0.95));
        // What the user set wins.
        let mut mine = crate::settings::ModelChoice::new("openrouter/test/qwen", Some("none"));
        mine.temperature = Some(0.3);
        let sent = effective(&mine);
        assert_eq!(sent.effort.as_deref(), Some("none"));
        assert_eq!(sent.temperature, Some(0.3));
        assert_eq!(sent.top_p, Some(0.95));
    }

    #[test]
    fn openrouter_twin_matches_by_name_then_newest_dated() {
        let or = |id: &str, name: &str, created: i64| ModelInfo {
            id: format!("openrouter/{id}"),
            name: name.into(),
            created: Some(created),
            ..ModelInfo::default()
        };
        let list = vec![
            or(
                "deepseek/deepseek-v4.1-flash",
                "DeepSeek: DeepSeek V4.1 Flash",
                1,
            ),
            or(
                "deepseek/deepseek-v4.1-flash-1017",
                "DeepSeek: DeepSeek V4.1 Flash 1017",
                2,
            ),
            or(
                "deepseek/deepseek-v4-pro",
                "DeepSeek: DeepSeek V4 Pro 0423",
                3,
            ),
            or(
                "deepseek/deepseek-v4-pro-0813",
                "DeepSeek: DeepSeek V4 Pro 0813",
                4,
            ),
            or(
                "anthropic/claude-haiku-5.5",
                "Anthropic: Claude Haiku 5.5",
                5,
            ),
        ];
        let model = |name: &str| ModelInfo {
            name: name.into(),
            ..ModelInfo::default()
        };
        let twin = |name: &str, vendor: &str| {
            openrouter_twin(&model(name), vendor, &list).map(|m| m.id.clone())
        };
        assert_eq!(
            twin("DeepSeek-V4.1-Flash", "deepseek").as_deref(),
            Some("openrouter/deepseek/deepseek-v4.1-flash")
        );
        assert_eq!(
            twin("DeepSeek-V4-Pro", "deepseek").as_deref(),
            Some("openrouter/deepseek/deepseek-v4-pro-0813")
        );
        assert_eq!(
            twin("Claude Haiku 5.5", "anthropic").as_deref(),
            Some("openrouter/anthropic/claude-haiku-5.5")
        );
        assert_eq!(twin("Claude Haiku 5.5", "deepseek"), None);
    }

    #[test]
    fn endpoint_speed_uses_best_healthy_endpoint() {
        let body = json!({"data": {"endpoints": [
            {"status": 0, "latency_last_30m": {"p50": 900.0}, "throughput_last_30m": {"p50": 40.0}},
            {"status": 0, "latency_last_30m": {"p50": 400.0}, "throughput_last_30m": {"p50": 25.0}},
            {"status": -2, "latency_last_30m": {"p50": 100.0}, "throughput_last_30m": {"p50": 300.0}}
        ]}});
        let s = summarize_endpoints("openrouter/x/y", &body);
        assert_eq!(s.latency_ms, Some(400.0));
        assert_eq!(s.throughput, Some(40.0));
    }

    #[tokio::test]
    #[ignore]
    async fn live_catalog_fills_claude_and_deepseek() {
        // Codex is left out: its app-server needs a multi-thread runtime.
        let client = reqwest::Client::new();
        let mut models = fetch_openrouter(&client).await.unwrap();
        let openrouter = models.clone();
        let key = |name| secrets::read(name).expect("key");
        models.extend(fetch_claude(&client, &key(secrets::CLAUDE)).await.unwrap());
        models.extend(
            fetch_deepseek(&client, &key(secrets::DEEPSEEK))
                .await
                .unwrap(),
        );
        fill_from_openrouter(&client, &mut models, &openrouter).await;
        for m in models
            .iter()
            .filter(|m| m.provider == "Claude" || m.provider == "DeepSeek")
        {
            println!(
                "{} price={:?}/{:?} efforts={:?} default={:?} off={:?} params={:?} defaults={:?}",
                m.id,
                m.price_in,
                m.price_out,
                m.efforts,
                m.default_effort,
                m.thinking_off,
                m.params,
                m.param_defaults
            );
        }
    }

    #[tokio::test]
    #[ignore]
    async fn live_speed() {
        let client = reqwest::Client::new();
        for id in [
            "openrouter/tencent/hy4-flash",
            "openrouter/deepseek/deepseek-v4.1-flash-1017",
        ] {
            println!("{:?}", fetch_speed(&client, id).await);
        }
    }
}
