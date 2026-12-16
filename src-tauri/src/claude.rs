//! Claude through the Anthropic Messages API (raw HTTP; there is no official
//! Rust SDK). Streams `text_delta` events; thinking is never shown.

use crate::provider::{Content, ProviderError};
use crate::settings::ModelChoice;
use crate::sse::Event;
use serde_json::{Value, json};

pub const URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2026-10-21";
/// Room for adaptive thinking plus a long translation.
const MAX_TOKENS: u32 = 16000;

pub fn body(id: &str, choice: &ModelChoice, system: &str, content: Content) -> Value {
    let info = crate::models::lookup(&format!("claude/{id}"));
    body_for(id, choice, system, content, info.as_ref())
}

/// The request body, given what the Models API said about the model.
fn body_for(
    id: &str,
    choice: &ModelChoice,
    system: &str,
    content: Content,
    info: Option<&crate::models::ModelInfo>,
) -> Value {
    let user = match content {
        Content::Text(text) => json!(text),
        Content::Image(base64_png, text) => json!([
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": base64_png}},
            {"type": "text", "text": text},
        ]),
    };
    // Sampling parameters (temperature, top_p) are rejected on this API
    // version, so they are never sent.
    let mut body = json!({
        "model": id,
        "max_tokens": MAX_TOKENS,
        "stream": true,
        // The fixed instructions are cached (5 minutes, refreshed on each hit);
        // the text to translate after them changes every time.
        "system": [{"type": "text", "text": system, "cache_control": {"type": "ephemeral"}}],
        "messages": [{"role": "user", "content": user}],
    });
    match choice.effort.as_deref().filter(|e| !e.is_empty()) {
        Some("none") => {
            // How thinking is turned off comes from the Models API; where it
            // cannot be, the lowest effort is the closest.
            match info {
                Some(info) => match &info.thinking_off {
                    Some(kind) => body["thinking"] = json!({"type": kind}),
                    None => {
                        if let Some(low) = info.efforts.iter().find(|e| *e != "none") {
                            body["output_config"] = json!({"effort": low});
                        }
                    }
                },
                None => body["thinking"] = json!({"type": "disabled"}),
            }
        }
        Some(effort) => body["output_config"] = json!({"effort": effort}),
        None => {}
    }
    body
}

pub fn call(
    client: &reqwest::Client,
    key: &str,
    id: &str,
    choice: &ModelChoice,
    system: &str,
    content: Content,
) -> reqwest::RequestBuilder {
    // A refusal (stop_reason "refusal") fails this attempt, so the app's own
    // fallback model takes over.
    client
        .post(URL)
        .header("x-api-key", key)
        .header("anthropic-version", API_VERSION)
        .json(&body(id, choice, system, content))
}

/// Parse one SSE `data:` payload (each carries its own `type`).
pub fn parse_event(data: &str) -> Result<Event, ProviderError> {
    let value: Value =
        serde_json::from_str(data).map_err(|e| ProviderError::Stream(e.to_string()))?;
    let str_at = |pointer: &str| value.pointer(pointer).and_then(Value::as_str);
    let mut event = Event::default();
    match str_at("/type").unwrap_or_default() {
        "message_start" => {
            event.model = str_at("/message/model").map(str::to_string);
            let count = |key: &str| {
                value
                    .pointer(&format!("/message/usage/{key}"))
                    .and_then(Value::as_u64)
            };
            event.cache_read = count("cache_read_input_tokens").filter(|n| *n > 0);
            event.cache_write = count("cache_creation_input_tokens").filter(|n| *n > 0);
            // input_tokens leaves out the cached part; count every input token.
            event.input_tokens = count("input_tokens")
                .map(|n| n + event.cache_read.unwrap_or(0) + event.cache_write.unwrap_or(0));
        }
        "content_block_delta" if str_at("/delta/type") == Some("text_delta") => {
            event.text = str_at("/delta/text")
                .filter(|t| !t.is_empty())
                .map(str::to_string);
        }
        "message_delta" if str_at("/delta/stop_reason") == Some("refusal") => {
            return Err(ProviderError::Refused);
        }
        "message_delta" => {
            event.output_tokens = value
                .pointer("/usage/output_tokens")
                .and_then(Value::as_u64);
        }
        "message_stop" => event.done = true,
        "error" => {
            let message = str_at("/error/message").unwrap_or("unknown error");
            return Err(ProviderError::Stream(message.chars().take(160).collect()));
        }
        _ => {}
    }
    Ok(event)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haiku_body_turns_thinking_off_and_never_sends_sampling() {
        let choice = ModelChoice {
            model: "claude/claude-haiku-5-5".into(),
            effort: Some("none".into()),
            temperature: Some(1.0),
            top_p: Some(0.9),
        };
        let b = body_for(
            "claude-haiku-5-5",
            &choice,
            "sys",
            Content::Text("hi"),
            None,
        );
        assert_eq!(b["model"], "claude-haiku-5-5");
        assert_eq!(b["system"][0]["text"], "sys");
        assert_eq!(b["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(b["thinking"]["type"], "disabled");
        assert!(b.get("temperature").is_none());
        assert!(b.get("top_p").is_none());
        assert!(b.get("fallbacks").is_none());
    }

    #[test]
    fn opus_body_uses_effort_and_turns_none_into_lowest_effort() {
        let opus = crate::models::ModelInfo {
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            thinking_off: None,
            ..Default::default()
        };
        let choice = ModelChoice::new("claude/claude-opus-5-5", Some("high"));
        let b = body_for(
            "claude-opus-5-5",
            &choice,
            "sys",
            Content::Image("AAAA", "t"),
            Some(&opus),
        );
        assert_eq!(b["output_config"]["effort"], "high");
        assert!(b.get("fallbacks").is_none());
        let parts = &b["messages"][0]["content"];
        assert_eq!(parts[0]["source"]["media_type"], "image/png");
        assert_eq!(parts[0]["source"]["data"], "AAAA");
        // Opus 5.5 cannot turn thinking off: "none" becomes the lowest effort.
        let none = ModelChoice::new("claude/claude-opus-5-5", Some("none"));
        let b = body_for(
            "claude-opus-5-5",
            &none,
            "sys",
            Content::Text("hi"),
            Some(&opus),
        );
        assert!(b.get("thinking").is_none());
        assert_eq!(b["output_config"]["effort"], "low");
        // Sonnet 5.5 turns it off with between_tools.
        let sonnet = crate::models::ModelInfo {
            thinking_off: Some("between_tools".into()),
            ..Default::default()
        };
        let b = body_for(
            "claude-sonnet-5-5",
            &none,
            "sys",
            Content::Text("hi"),
            Some(&sonnet),
        );
        assert_eq!(b["thinking"]["type"], "between_tools");
    }

    #[test]
    fn parses_stream_events() {
        let e = parse_event(r#"{"type":"message_start","message":{"model":"claude-haiku-5-5"}}"#)
            .unwrap();
        assert_eq!(e.model.as_deref(), Some("claude-haiku-5-5"));
        let e = parse_event(
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"안녕"}}"#,
        )
        .unwrap();
        assert_eq!(e.text.as_deref(), Some("안녕"));
        let e = parse_event(
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"x"}}"#,
        )
        .unwrap();
        assert!(e.text.is_none());
        assert!(parse_event(r#"{"type":"message_stop"}"#).unwrap().done);
        assert_eq!(
            parse_event(r#"{"type":"message_delta","delta":{"stop_reason":"refusal"}}"#),
            Err(ProviderError::Refused)
        );
        assert!(matches!(
            parse_event(r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#),
            Err(ProviderError::Stream(m)) if m == "Overloaded"
        ));
    }
}
