//! Claude through the Anthropic Messages API (raw HTTP; there is no official
//! Rust SDK). Streams `text_delta` events; thinking is never shown.

use crate::provider::{Content, ProviderError};
use crate::settings::ModelChoice;
use crate::sse::Event;
use serde_json::{Value, json};

pub const URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
/// Room for adaptive thinking plus a long translation.
const MAX_TOKENS: u32 = 16000;

/// Models that may decline a request on safety grounds and take the
/// server-side `fallbacks` parameter: the API then re-runs the same request on
/// a fallback model inside the same call.
fn takes_server_fallback(id: &str) -> bool {
    matches!(
        id,
        "claude-fable-5-2"
            | "claude-fable-5-1"
            | "claude-opus-5-5"
            | "claude-opus-5"
            | "claude-sonnet-5-5"
    )
}

pub fn body(id: &str, choice: &ModelChoice, system: &str, content: Content) -> Value {
    let user = match content {
        Content::Text(text) => json!(text),
        Content::Image(base64_png) => json!([
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": base64_png}},
            {"type": "text", "text": "Translate the text in this image."},
        ]),
    };
    // Sampling parameters (temperature, top_p) are rejected on this API
    // version, so they are never sent.
    let mut body = json!({
        "model": id,
        "max_tokens": MAX_TOKENS,
        "stream": true,
        "system": system,
        "messages": [{"role": "user", "content": user}],
    });
    match choice.effort.as_deref().filter(|e| !e.is_empty()) {
        Some("none") => {
            // Turning thinking off differs by model; where it cannot be turned
            // off, the lowest effort is the closest.
            if id.starts_with("claude-sonnet-5-5") {
                body["thinking"] = json!({"type": "between_tools"});
            } else if id.starts_with("claude-opus-5-5")
                || id.starts_with("claude-fable")
                || id.starts_with("claude-mythos")
            {
                body["output_config"] = json!({"effort": "low"});
            } else {
                body["thinking"] = json!({"type": "disabled"});
            }
        }
        Some(effort) => body["output_config"] = json!({"effort": effort}),
        None => {}
    }
    if takes_server_fallback(id) {
        body["fallbacks"] = json!("default");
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
    let mut request = client
        .post(URL)
        .header("x-api-key", key)
        .header("anthropic-version", API_VERSION);
    if takes_server_fallback(id) {
        request = request.header("anthropic-beta", FALLBACK_BETA);
    }
    request.json(&body(id, choice, system, content))
}

/// Parse one SSE `data:` payload (each carries its own `type`).
pub fn parse_event(data: &str) -> Result<Event, ProviderError> {
    let value: Value =
        serde_json::from_str(data).map_err(|e| ProviderError::Stream(e.to_string()))?;
    let str_at = |pointer: &str| value.pointer(pointer).and_then(Value::as_str);
    let mut event = Event::default();
    match str_at("/type").unwrap_or_default() {
        "message_start" => event.model = str_at("/message/model").map(str::to_string),
        "content_block_delta" if str_at("/delta/type") == Some("text_delta") => {
            event.text = str_at("/delta/text")
                .filter(|t| !t.is_empty())
                .map(str::to_string);
        }
        "message_delta" if str_at("/delta/stop_reason") == Some("refusal") => {
            return Err(ProviderError::Refused);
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
        let b = body("claude-haiku-5-5", &choice, "sys", Content::Text("hi"));
        assert_eq!(b["model"], "claude-haiku-5-5");
        assert_eq!(b["system"], "sys");
        assert_eq!(b["thinking"]["type"], "disabled");
        assert!(b.get("temperature").is_none());
        assert!(b.get("top_p").is_none());
        assert!(b.get("fallbacks").is_none());
    }

    #[test]
    fn opus_body_uses_effort_and_server_fallback() {
        let choice = ModelChoice::new("claude/claude-opus-5-5", Some("high"));
        let b = body("claude-opus-5-5", &choice, "sys", Content::Image("AAAA"));
        assert_eq!(b["output_config"]["effort"], "high");
        assert_eq!(b["fallbacks"], "default");
        let parts = &b["messages"][0]["content"];
        assert_eq!(parts[0]["source"]["media_type"], "image/png");
        assert_eq!(parts[0]["source"]["data"], "AAAA");
        // Opus 5.5 cannot turn thinking off: "none" becomes the lowest effort.
        let none = ModelChoice::new("claude/claude-opus-5-5", Some("none"));
        let b = body("claude-opus-5-5", &none, "sys", Content::Text("hi"));
        assert!(b.get("thinking").is_none());
        assert_eq!(b["output_config"]["effort"], "low");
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
