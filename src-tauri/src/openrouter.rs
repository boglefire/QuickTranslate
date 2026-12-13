//! OpenAI-compatible chat completions: OpenRouter and DeepSeek's own API.

use crate::provider::{Content, ProviderError};
use crate::settings::ModelChoice;
use crate::sse::Event;
use serde_json::{Value, json};

pub const OPENROUTER_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
pub const DEEPSEEK_URL: &str = "https://api.deepseek.com/chat/completions";

/// User message content: a string for text, or the PNG plus a one-line request.
pub fn user_content(content: Content) -> Value {
    match content {
        Content::Text(text) => json!(text),
        Content::Image(base64_png) => json!([
            {"type": "text", "text": "Translate the text in this image."},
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

pub fn openrouter_body(id: &str, choice: &ModelChoice, system: &str, content: Content) -> Value {
    let mut body = base_body(id, choice, system, content);
    body["provider"] = json!({"sort": "latency"});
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
        .json(&openrouter_body(id, choice, system, content))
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openrouter_body_has_effort_params_and_latency_sort() {
        let choice = ModelChoice {
            model: "openrouter/tencent/hy4-flash".into(),
            effort: Some("none".into()),
            temperature: Some(1.0),
            top_p: None,
        };
        let body = openrouter_body("tencent/hy4-flash", &choice, "sys", Content::Text("hi"));
        assert_eq!(body["model"], "tencent/hy4-flash");
        assert_eq!(body["reasoning"]["effort"], "none");
        assert_eq!(body["reasoning"]["exclude"], true);
        assert_eq!(body["temperature"], 1.0);
        assert!(body.get("top_p").is_none());
        assert_eq!(body["provider"]["sort"], "latency");
    }

    #[test]
    fn image_body_sends_png_data_url() {
        let choice = ModelChoice::new("openrouter/x/y", None);
        let body = openrouter_body("x/y", &choice, "sys", Content::Image("AAAA"));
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
        assert!(matches!(
            parse_event(r#"{"error":{"message":"boom"}}"#),
            Err(ProviderError::Stream(m)) if m == "boom"
        ));
    }
}
