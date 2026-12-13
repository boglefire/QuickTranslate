//! Model catalog for the settings and model-picker screens.
//!
//! - OpenRouter: the public `/models` list (text-output models only); speed
//!   per model from `/models/{id}/endpoints`, fetched on demand.
//! - Claude: the Models API when a key is stored, else the current lineup.
//! - DeepSeek: the two models on its pricing page (no capability API).
//! - Codex: the app-server's `model/list` for the signed-in plan.

use crate::provider::{Provider, ProviderError};
use crate::{codex, secrets};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;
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
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub fetched_at: u64,
    pub models: Vec<ModelInfo>,
    /// Providers that could not be read this time (their last list is kept).
    #[serde(default)]
    pub errors: Vec<String>,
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
    (value >= 0.0).then_some(value * 1_000_000.0)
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

fn claude_price(id: &str) -> (Option<f64>, Option<f64>) {
    let table: [(&str, f64, f64); 9] = [
        ("claude-haiku-5-5", 0.10, 0.50),
        ("claude-sonnet-5-5", 2.0, 10.0),
        ("claude-opus-5-5", 4.0, 20.0),
        ("claude-fable-5-2", 8.0, 40.0),
        ("claude-fable-5-1", 10.0, 50.0),
        ("claude-opus-5", 5.0, 25.0),
        ("claude-sonnet-5", 2.0, 10.0),
        ("claude-opus-4-8", 5.0, 25.0),
        ("claude-haiku-4-5", 1.0, 5.0),
    ];
    table
        .iter()
        .find(|(model, _, _)| *model == id)
        .map(|(_, i, o)| (Some(*i), Some(*o)))
        .unwrap_or((None, None))
}

/// Opus 5.5 and the Fable/Mythos models cannot turn thinking off.
fn claude_can_disable_thinking(id: &str) -> bool {
    !(id.starts_with("claude-opus-5-5")
        || id.starts_with("claude-fable")
        || id.starts_with("claude-mythos"))
}

pub fn from_claude(item: &Value) -> Option<ModelInfo> {
    let id = item.get("id")?.as_str()?;
    let supported = |pointer: &str| item.pointer(pointer).and_then(Value::as_bool) == Some(true);
    let mut efforts: Vec<String> = ["low", "medium", "high", "xhigh", "max"]
        .iter()
        .filter(|e| supported(&format!("/capabilities/effort/{e}/supported")))
        .map(|e| e.to_string())
        .collect();
    if !efforts.is_empty() && claude_can_disable_thinking(id) {
        efforts.insert(0, "none".into());
    }
    let (price_in, price_out) = claude_price(id);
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
        price_in,
        price_out,
        default_effort: (!efforts.is_empty()).then(|| claude_default_effort(id).to_string()),
        efforts,
        ..ModelInfo::default()
    })
}

/// The effort a Claude model uses when none is sent (Anthropic's model docs):
/// medium on Opus 5.5 and Haiku 5.5, high elsewhere.
fn claude_default_effort(id: &str) -> &'static str {
    if id.starts_with("claude-opus-5-5") || id.starts_with("claude-haiku-5-5") {
        "medium"
    } else {
        "high"
    }
}

/// The current Claude lineup, used until a Claude key is stored.
fn claude_known() -> Vec<ModelInfo> {
    [
        ("claude-haiku-5-5", "Claude Haiku 5.5", "medium"),
        ("claude-sonnet-5-5", "Claude Sonnet 5.5", "high"),
        ("claude-opus-5-5", "Claude Opus 5.5", "medium"),
        ("claude-fable-5-2", "Claude Fable 5.2", "high"),
    ]
    .iter()
    .map(|(id, name, default)| {
        let mut efforts: Vec<String> = ["low", "medium", "high", "xhigh", "max"]
            .iter()
            .map(|e| e.to_string())
            .collect();
        if claude_can_disable_thinking(id) {
            efforts.insert(0, "none".into());
        }
        let (price_in, price_out) = claude_price(id);
        ModelInfo {
            id: format!("claude/{id}"),
            name: name.to_string(),
            provider: "Claude".into(),
            context: Some(1_000_000),
            image_input: true,
            price_in,
            price_out,
            efforts,
            default_effort: Some(default.to_string()),
            ..ModelInfo::default()
        }
    })
    .collect()
}

/// DeepSeek's own API (api-docs.deepseek.com, Models & Pricing, read
/// 2026-12-13). Prices are the peak rates; off-peak is half.
fn deepseek_known() -> Vec<ModelInfo> {
    let efforts = sort_efforts(["none", "low", "high", "max"].map(String::from));
    vec![
        ModelInfo {
            id: "deepseek/deepseek-flash".into(),
            name: "DeepSeek V4.1 Flash".into(),
            provider: "DeepSeek".into(),
            context: Some(1_000_000),
            image_input: true,
            price_in: Some(0.3),
            price_out: Some(1.2),
            efforts: efforts.clone(),
            default_effort: Some("high".into()),
            params: vec!["temperature".into(), "top_p".into()],
            ..ModelInfo::default()
        },
        ModelInfo {
            id: "deepseek/deepseek-v4-pro".into(),
            name: "DeepSeek V4 Pro".into(),
            provider: "DeepSeek".into(),
            context: Some(1_000_000),
            image_input: false,
            price_in: Some(1.32),
            price_out: Some(3.96),
            efforts,
            default_effort: Some("high".into()),
            params: vec!["temperature".into(), "top_p".into()],
            ..ModelInfo::default()
        },
    ]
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

async fn fetch_claude(client: &reqwest::Client) -> Result<Vec<ModelInfo>, String> {
    let Some(key) = secrets::read(secrets::CLAUDE) else {
        return Ok(claude_known());
    };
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
        let (openrouter, claude, codex) = tokio::join!(
            fetch_openrouter(client),
            fetch_claude(client),
            fetch_codex()
        );
        let mut models = Vec::new();
        let mut errors = Vec::new();
        for (provider, result) in [
            ("OpenRouter", openrouter),
            ("Claude", claude),
            ("Codex", codex),
        ] {
            match result {
                Ok(list) => models.extend(list),
                Err(err) => {
                    crate::logger::log(&format!("models {provider} failed: {err}"));
                    errors.push(format!("{provider}: {err}"));
                    let kept: Vec<ModelInfo> = previous
                        .models
                        .iter()
                        .filter(|m| m.provider == provider)
                        .cloned()
                        .collect();
                    if kept.is_empty() && provider == "Claude" {
                        models.extend(claude_known());
                    } else {
                        models.extend(kept);
                    }
                }
            }
        }
        models.extend(deepseek_known());
        let catalog = Catalog {
            fetched_at: now_s(),
            models,
            errors,
        };
        if let Ok(bytes) = serde_json::to_vec(&catalog) {
            let _ = std::fs::write(cache_path(), bytes);
        }
        crate::logger::log(&format!(
            "models catalog refreshed: {}",
            catalog.models.len()
        ));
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
        assert_eq!(m.price_in, Some(4.0));
        assert!(m.created.is_some());

        let codex = json!({"model": "gpt-6-luna", "displayName": "GPT-6-Luna", "hidden": false,
            "inputModalities": ["text", "image"], "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [{"reasoningEffort": "high"}, {"reasoningEffort": "low"}, {"reasoningEffort": "ultra"}]});
        let m = from_codex(&codex).unwrap();
        assert_eq!(m.id, "codex/gpt-6-luna");
        assert_eq!(m.efforts, ["low", "high"]);
        assert!(m.price_in.is_none());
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
