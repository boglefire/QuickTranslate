//! OpenRouter chat completions with SSE streaming.

use crate::settings::ModelChoice;
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub const BASE: &str = "https://openrouter.ai/api/v1";

#[derive(Debug, Clone, PartialEq)]
pub enum ProviderError {
    Cancelled,
    NoKey,
    FirstTokenTimeout(u64),
    Stalled(u64),
    Http(u16, String),
    Network(String),
    Stream(String),
    Empty,
}

impl ProviderError {
    /// Short Korean message for the popup footer / error view.
    pub fn user_message(&self) -> String {
        match self {
            Self::Cancelled => "취소됨".into(),
            Self::NoKey => "OpenRouter API 키가 없습니다. 설정에서 키를 입력해 주세요.".into(),
            Self::FirstTokenTimeout(s) => format!("{s}초 안에 응답이 시작되지 않았습니다"),
            Self::Stalled(s) => format!("응답이 {s}초 동안 멈췄습니다"),
            Self::Http(401, _) => "API 키가 올바르지 않습니다 (401)".into(),
            Self::Http(402, _) => "크레딧이 부족합니다 (402)".into(),
            Self::Http(404, _) => "모델을 찾을 수 없습니다 (404)".into(),
            Self::Http(429, _) => "요청 한도를 넘었습니다 (429)".into(),
            Self::Http(code, detail) if detail.is_empty() => format!("서버 오류 ({code})"),
            Self::Http(code, detail) => format!("서버 오류 ({code}): {detail}"),
            Self::Network(_) => "번역 서버에 연결할 수 없습니다".into(),
            Self::Stream(detail) => format!("응답 중 오류: {detail}"),
            Self::Empty => "응답이 비어 있습니다".into(),
        }
    }

    /// Very short reason for the fallback notice.
    pub fn short_reason(&self) -> String {
        match self {
            Self::NoKey => "키 없음".into(),
            Self::FirstTokenTimeout(_) | Self::Stalled(_) => "응답 지연".into(),
            Self::Http(code, _) => format!("오류 {code}"),
            Self::Network(_) => "연결 실패".into(),
            Self::Stream(_) | Self::Empty => "응답 오류".into(),
            Self::Cancelled => "취소".into(),
        }
    }

    /// Log-safe description (no request or response text).
    pub fn log_reason(&self) -> String {
        match self {
            Self::Http(code, _) => format!("http_{code}"),
            Self::Network(e) => format!("network: {e}"),
            other => format!("{other:?}"),
        }
    }
}

pub struct StreamResult {
    pub first_token_ms: u64,
    /// Model the provider reports it ran, when different from the request.
    pub served_model: Option<String>,
}

pub fn model_id(model: &str) -> &str {
    model.strip_prefix("openrouter/").unwrap_or(model)
}

/// User message content for an image: the PNG itself plus a one-line request.
pub fn image_content(base64_png: &str) -> Value {
    json!([
        {"type": "text", "text": "Translate the text in this image."},
        {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{base64_png}")}},
    ])
}

/// `user` is the message content: a string for text, or `image_content(..)`.
pub fn build_body(choice: &ModelChoice, system: &str, user: Value) -> Value {
    let mut body = json!({
        "model": model_id(&choice.model),
        "stream": true,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "provider": {"sort": "latency"},
    });
    if let Some(effort) = choice.effort.as_deref().filter(|e| !e.is_empty()) {
        body["reasoning"] = json!({"effort": effort, "exclude": true});
    }
    if let Some(t) = choice.temperature {
        body["temperature"] = json!(t);
    }
    if let Some(p) = choice.top_p {
        body["top_p"] = json!(p);
    }
    body
}

/// Parse one SSE `data:` payload. Returns content text, served model, or an error.
pub fn parse_event(data: &str) -> Result<(Option<String>, Option<String>), ProviderError> {
    let value: Value =
        serde_json::from_str(data).map_err(|e| ProviderError::Stream(e.to_string()))?;
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return Err(ProviderError::Stream(message.chars().take(160).collect()));
    }
    let content = value
        .pointer("/choices/0/delta/content")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok((content, model))
}

#[allow(clippy::too_many_arguments)]
pub async fn stream(
    client: &reqwest::Client,
    key: &str,
    choice: &ModelChoice,
    system: &str,
    user: Value,
    cancel: &CancellationToken,
    first_token_timeout: Duration,
    stall_timeout: Duration,
    mut on_delta: impl FnMut(&str),
) -> Result<StreamResult, ProviderError> {
    let started = Instant::now();
    let body = build_body(choice, system, user);
    let send = || {
        client
            .post(format!("{BASE}/chat/completions"))
            .bearer_auth(key)
            .header(
                "HTTP-Referer",
                "https://github.com/yoonch9009/QuickTranslate",
            )
            .header("X-Title", "QuickTranslate")
            .json(&body)
            .send()
    };
    let deadline = tokio::time::sleep(first_token_timeout);
    tokio::pin!(deadline);

    // A pooled connection the server already closed fails before the request is
    // sent; retrying that once cannot bill twice.
    let mut retried = false;
    let response = loop {
        let result = tokio::select! {
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            _ = &mut deadline => {
                return Err(ProviderError::FirstTokenTimeout(first_token_timeout.as_secs()))
            }
            r = send() => r,
        };
        match result {
            Ok(response) => break response,
            Err(err) if !retried && (err.is_connect() || err.is_request()) => {
                crate::logger::log(&format!(
                    "send failed, retrying once: {}",
                    error_chain(&err)
                ));
                retried = true;
            }
            Err(err) => return Err(ProviderError::Network(error_chain(&err))),
        }
    };

    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        let detail = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| {
                v.pointer("/error/message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default()
            .chars()
            .take(160)
            .collect();
        return Err(ProviderError::Http(status.as_u16(), detail));
    }

    let mut body = response.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();
    let mut first_token_ms: Option<u64> = None;
    let mut served_model: Option<String> = None;
    let requested = model_id(&choice.model).to_string();

    loop {
        let wait = match first_token_ms {
            None => first_token_timeout.saturating_sub(started.elapsed()),
            Some(_) => stall_timeout,
        };
        let next = tokio::select! {
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            n = tokio::time::timeout(wait, body.next()) => n,
        };
        let chunk = match next {
            Err(_) if first_token_ms.is_none() => {
                return Err(ProviderError::FirstTokenTimeout(
                    first_token_timeout.as_secs(),
                ));
            }
            Err(_) => return Err(ProviderError::Stalled(stall_timeout.as_secs())),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(ProviderError::Network(error_chain(&e))),
            Ok(Some(Ok(bytes))) => bytes,
        };
        buffer.extend_from_slice(&chunk);
        while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buffer.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                return finish(first_token_ms, served_model);
            }
            let (content, model) = parse_event(data)?;
            if served_model.is_none()
                && let Some(m) = model.filter(|m| *m != requested)
            {
                served_model = Some(m);
            }
            if let Some(text) = content {
                if first_token_ms.is_none() {
                    first_token_ms = Some(started.elapsed().as_millis() as u64);
                }
                on_delta(&text);
            }
        }
    }
    finish(first_token_ms, served_model)
}

fn error_chain(err: &dyn std::error::Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(inner) = source {
        text.push_str(": ");
        text.push_str(&inner.to_string());
        source = inner.source();
    }
    text
}

fn finish(first: Option<u64>, served_model: Option<String>) -> Result<StreamResult, ProviderError> {
    match first {
        Some(first_token_ms) => Ok(StreamResult {
            first_token_ms,
            served_model,
        }),
        None => Err(ProviderError::Empty),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_has_effort_params_and_latency_sort() {
        let choice = ModelChoice {
            model: "openrouter/tencent/hy4-flash".into(),
            effort: Some("none".into()),
            temperature: Some(1.0),
            top_p: None,
        };
        let body = build_body(&choice, "sys", json!("hi"));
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
        let body = build_body(&choice, "sys", image_content("AAAA"));
        let parts = &body["messages"][1]["content"];
        assert_eq!(parts[0]["type"], "text");
        assert_eq!(parts[1]["image_url"]["url"], "data:image/png;base64,AAAA");
        assert!(body.get("reasoning").is_none());
    }

    #[test]
    fn parses_content_and_errors() {
        let (c, m) =
            parse_event(r#"{"model":"x/y","choices":[{"delta":{"content":"안녕"}}]}"#).unwrap();
        assert_eq!(c.as_deref(), Some("안녕"));
        assert_eq!(m.as_deref(), Some("x/y"));
        let (c, _) = parse_event(r#"{"choices":[{"delta":{"content":""}}]}"#).unwrap();
        assert!(c.is_none());
        assert!(matches!(
            parse_event(r#"{"error":{"message":"boom"}}"#),
            Err(ProviderError::Stream(m)) if m == "boom"
        ));
    }
}
