//! OpenAI-compatible chat completions: OpenRouter and DeepSeek's own API.

use crate::provider::{Content, ProviderError};
use crate::settings::{ModelChoice, Routing};
use crate::sse::Event;
use serde_json::{Value, json};
use std::sync::{LazyLock, RwLock};

/// Routing the app uses, set from the settings at start and on every save.
/// Code that never sets it (tests, eval) gets OpenRouter's default routing.
static ROUTING: LazyLock<RwLock<Routing>> = LazyLock::new(|| {
    RwLock::new(Routing {
        sticky: false,
        ..Routing::default()
    })
});

pub fn set_routing(routing: &Routing) {
    *ROUTING.write().unwrap() = routing.clone();
}

/// One stable id per Windows user and PC, hashed so nothing personal is sent.
/// OpenRouter uses it as the sticky-routing key: requests stay on the same
/// provider while its prompt cache is warm (60 minutes after the last one).
fn session_id() -> &'static str {
    static ID: LazyLock<String> = LazyLock::new(|| {
        use sha2::{Digest, Sha256};
        let who = format!(
            "QuickTranslate|{}|{}",
            std::env::var("COMPUTERNAME").unwrap_or_default(),
            std::env::var("USERNAME").unwrap_or_default()
        );
        let hash = Sha256::digest(who.as_bytes());
        let hex: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
        format!("qt-{hex}")
    });
    &ID
}

/// The `provider` object for the request, or None for default routing.
fn provider_prefs(routing: &Routing) -> Option<Value> {
    let mut prefs = serde_json::Map::new();
    if matches!(routing.sort.as_str(), "price" | "throughput" | "latency") {
        prefs.insert("sort".into(), json!(routing.sort));
    }
    // `quantizations` is an allow-list; "unknown" stays in so closed models
    // (whose hosts do not say) still have a provider.
    let allowed: &[&str] = match routing.precision.as_str() {
        "no4bit" => &["int8", "fp8", "mxfp8", "fp16", "bf16", "fp32", "unknown"],
        "full" => &["fp16", "bf16", "fp32", "unknown"],
        _ => &[],
    };
    if !allowed.is_empty() {
        prefs.insert("quantizations".into(), json!(allowed));
    }
    if routing.no_data_collection {
        prefs.insert("data_collection".into(), json!("deny"));
    }
    (!prefs.is_empty()).then_some(Value::Object(prefs))
}

pub const OPENROUTER_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
pub const DEEPSEEK_URL: &str = "https://api.deepseek.com/chat/completions";

/// User message content: a string for text, or the PNG plus a one-line request.
pub fn user_content(content: Content) -> Value {
    match content {
        Content::Text(text) => json!(text),
        Content::Image(base64_png, text) => json!([
            {"type": "text", "text": text},
            {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{base64_png}")}},
        ]),
    }
}

fn base_body(id: &str, choice: &ModelChoice, system: &str, content: Content) -> Value {
    let mut body = json!({
        "model": id,
        "stream": true,
        // The last chunk then carries the tokens billed (for the cost shown).
        "stream_options": {"include_usage": true},
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user_content(content)},
        ],
    });
    if let Some(t) = choice.temperature {
        body["temperature"] = json!(t);
    }
    if let Some(p) = choice.top_p {
        body["top_p"] = json!(p);
    }
    body
}

fn effort(choice: &ModelChoice) -> Option<&str> {
    choice.effort.as_deref().filter(|e| !e.is_empty())
}

pub fn openrouter_body(
    id: &str,
    choice: &ModelChoice,
    system: &str,
    content: Content,
    routing: &Routing,
) -> Value {
    let mut body = base_body(id, choice, system, content);
    if let Some(prefs) = provider_prefs(routing) {
        body["provider"] = prefs;
    }
    if routing.sticky {
        body["session_id"] = json!(session_id());
    }
    // Anthropic models cache only where asked: mark the fixed instructions.
    if id.starts_with("anthropic/") {
        body["messages"][0]["content"] = json!([
            {"type": "text", "text": system, "cache_control": {"type": "ephemeral"}},
        ]);
    }
    if let Some(effort) = effort(choice) {
        body["reasoning"] = json!({"effort": effort, "exclude": true});
    }
    body
}

/// DeepSeek takes `reasoning_effort` directly: none turns thinking off,
/// low/high/max turn it on.
pub fn deepseek_body(id: &str, choice: &ModelChoice, system: &str, content: Content) -> Value {
    let mut body = base_body(id, choice, system, content);
    if let Some(effort) = effort(choice) {
        body["reasoning_effort"] = json!(effort);
    }
    body
}

pub fn openrouter_call(
    client: &reqwest::Client,
    key: &str,
    id: &str,
    choice: &ModelChoice,
    system: &str,
    content: Content,
) -> reqwest::RequestBuilder {
    client
        .post(OPENROUTER_URL)
        .bearer_auth(key)
        .header(
            "HTTP-Referer",
            "https://github.com/yoonch9009/QuickTranslate",
        )
        .header("X-Title", "QuickTranslate")
        .json(&openrouter_body(
            id,
            choice,
            system,
            content,
            &ROUTING.read().unwrap(),
        ))
}

pub fn deepseek_call(
    client: &reqwest::Client,
    key: &str,
    id: &str,
    choice: &ModelChoice,
    system: &str,
    content: Content,
) -> reqwest::RequestBuilder {
    client
        .post(DEEPSEEK_URL)
        .bearer_auth(key)
        .json(&deepseek_body(id, choice, system, content))
}

/// Parse one SSE `data:` payload. Reasoning text (`reasoning_content`) is not
/// shown; only the answer is.
pub fn parse_event(data: &str) -> Result<Event, ProviderError> {
    let value: Value =
        serde_json::from_str(data).map_err(|e| ProviderError::Stream(e.to_string()))?;
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return Err(ProviderError::Stream(message.chars().take(160).collect()));
    }
    Ok(Event {
        text: value
            .pointer("/choices/0/delta/content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        model: value
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string),
        done: false,
        input_tokens: value
            .pointer("/usage/prompt_tokens")
            .and_then(Value::as_u64),
        output_tokens: value
            .pointer("/usage/completion_tokens")
            .and_then(Value::as_u64),
        // OpenRouter: prompt_tokens_details; DeepSeek: prompt_cache_hit_tokens.
        cache_read: value
            .pointer("/usage/prompt_tokens_details/cached_tokens")
            .or_else(|| value.pointer("/usage/prompt_cache_hit_tokens"))
            .and_then(Value::as_u64),
        cache_write: value
            .pointer("/usage/prompt_tokens_details/cache_write_tokens")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0),
        // Streamed usage can carry cost 0 even when billed; then the app's own
        // estimate from the token counts is used instead.
        cost: value
            .pointer("/usage/cost")
            .and_then(Value::as_f64)
            .filter(|c| *c > 0.0),
        provider: value
            .get("provider")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openrouter_body_has_effort_params_and_default_routing() {
        let choice = ModelChoice {
            model: "openrouter/tencent/hy4-flash".into(),
            effort: Some("none".into()),
            temperature: Some(1.0),
            top_p: None,
        };
        let routing = Routing::default();
        let body = openrouter_body(
            "tencent/hy4-flash",
            &choice,
            "sys",
            Content::Text("hi"),
            &routing,
        );
        assert_eq!(body["model"], "tencent/hy4-flash");
        assert_eq!(body["reasoning"]["effort"], "none");
        assert_eq!(body["reasoning"]["exclude"], true);
        assert_eq!(body["temperature"], 1.0);
        assert!(body.get("top_p").is_none());
        assert!(body.get("provider").is_none(), "default routing");
        assert!(body["session_id"].as_str().unwrap().starts_with("qt-"));
        assert_eq!(body["messages"][0]["content"], "sys");
    }

    #[test]
    fn routing_options_become_provider_prefs() {
        let choice = ModelChoice::new("openrouter/x/y", None);
        let routing = Routing {
            sort: "price".into(),
            precision: "full".into(),
            no_data_collection: true,
            sticky: false,
        };
        let body = openrouter_body("x/y", &choice, "sys", Content::Text("hi"), &routing);
        assert_eq!(body["provider"]["sort"], "price");
        assert_eq!(
            body["provider"]["quantizations"],
            json!(["fp16", "bf16", "fp32", "unknown"])
        );
        assert_eq!(body["provider"]["data_collection"], "deny");
        assert!(body.get("session_id").is_none());
    }

    #[test]
    fn anthropic_models_mark_the_system_prompt_for_caching() {
        let choice = ModelChoice::new("openrouter/anthropic/claude-haiku-5.5", None);
        let body = openrouter_body(
            "anthropic/claude-haiku-5.5",
            &choice,
            "sys",
            Content::Text("hi"),
            &Routing::default(),
        );
        let system = &body["messages"][0]["content"][0];
        assert_eq!(system["text"], "sys");
        assert_eq!(system["cache_control"]["type"], "ephemeral");
    }

    #[test]
    fn image_body_sends_png_data_url() {
        let choice = ModelChoice::new("openrouter/x/y", None);
        let body = openrouter_body(
            "x/y",
            &choice,
            "sys",
            Content::Image("AAAA", "t"),
            &Routing::default(),
        );
        let parts = &body["messages"][1]["content"];
        assert_eq!(parts[0]["type"], "text");
        assert_eq!(parts[1]["image_url"]["url"], "data:image/png;base64,AAAA");
        assert!(body.get("reasoning").is_none());
    }

    #[test]
    fn deepseek_body_uses_reasoning_effort() {
        let choice = ModelChoice::new("deepseek/deepseek-flash", Some("none"));
        let body = deepseek_body("deepseek-flash", &choice, "sys", Content::Text("hi"));
        assert_eq!(body["model"], "deepseek-flash");
        assert_eq!(body["reasoning_effort"], "none");
        assert!(body.get("reasoning").is_none());
        assert!(body.get("provider").is_none());
    }

    #[test]
    fn parses_content_and_errors() {
        let e = parse_event(r#"{"model":"x/y","choices":[{"delta":{"content":"안녕"}}]}"#).unwrap();
        assert_eq!(e.text.as_deref(), Some("안녕"));
        assert_eq!(e.model.as_deref(), Some("x/y"));
        let e = parse_event(r#"{"choices":[{"delta":{"content":"","reasoning_content":"hmm"}}]}"#)
            .unwrap();
        assert!(e.text.is_none());
        let e = parse_event(
            r#"{"provider":"DeepInfra","choices":[],"usage":{"prompt_tokens":900,"completion_tokens":40,"cost":0.00012,"prompt_tokens_details":{"cached_tokens":640}}}"#,
        )
        .unwrap();
        assert_eq!(e.provider.as_deref(), Some("DeepInfra"));
        assert_eq!(e.cache_read, Some(640));
        assert_eq!(e.cost, Some(0.00012));
        assert!(matches!(
            parse_event(r#"{"error":{"message":"boom"}}"#),
            Err(ProviderError::Stream(m)) if m == "boom"
        ));
    }
}
