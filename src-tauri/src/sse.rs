//! Shared HTTP + server-sent-events loop for the API providers.
//!
//! Each provider builds its own request and parses its own `data:` payloads;
//! this module sends the request, enforces the first-token and stall limits,
//! honours cancellation and maps HTTP failures to `ProviderError`.

use crate::provider::{Limits, ProviderError};
use futures_util::StreamExt;
use serde_json::Value;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

/// One parsed `data:` payload.
#[derive(Debug, Default, PartialEq)]
pub struct Event {
    /// Visible output text.
    pub text: Option<String>,
    /// Model the provider says it is running.
    pub model: Option<String>,
    /// The provider marked the end of the answer.
    pub done: bool,
    /// Tokens billed, when the provider reports them (usually near the end).
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    /// Input tokens read from / written to the provider's prompt cache.
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    /// What the request cost in USD, when the provider says (OpenRouter).
    pub cost: Option<f64>,
    /// Which upstream provider served it (OpenRouter).
    pub provider: Option<String>,
}

/// Turns one `data:` payload into an `Event`.
pub type Parser = fn(&str) -> Result<Event, ProviderError>;

pub struct Outcome {
    pub first_token_ms: u64,
    pub served_model: Option<String>,
    pub provider: Option<String>,
    pub usage: Usage,
}

/// Tokens billed for one answer, as far as the provider said.
#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    /// All input tokens, cached ones included.
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    /// USD as billed, when the provider reports it.
    pub cost: Option<f64>,
}

pub async fn run(
    request: reqwest::RequestBuilder,
    cancel: &CancellationToken,
    limits: Limits,
    parse: Parser,
    mut on_delta: impl FnMut(&str),
) -> Result<Outcome, ProviderError> {
    let started = Instant::now();
    let deadline = tokio::time::sleep(limits.first_token);
    tokio::pin!(deadline);

    // A pooled connection the server already closed fails before the request is
    // sent; retrying that once cannot bill twice.
    let mut retried = false;
    let response = loop {
        let attempt = request
            .try_clone()
            .ok_or_else(|| ProviderError::Network("request is not cloneable".into()))?;
        let result = tokio::select! {
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            _ = &mut deadline => {
                return Err(ProviderError::FirstTokenTimeout(limits.first_token.as_secs()))
            }
            r = attempt.send() => r,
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
        return Err(ProviderError::Http(status.as_u16(), error_detail(&text)));
    }

    let mut body = response.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();
    let mut first_token_ms: Option<u64> = None;
    let mut served_model: Option<String> = None;
    let mut provider: Option<String> = None;
    let mut usage = Usage::default();

    loop {
        let wait = match first_token_ms {
            None => limits.first_token.saturating_sub(started.elapsed()),
            Some(_) => limits.stall,
        };
        let next = tokio::select! {
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            n = tokio::time::timeout(wait, body.next()) => n,
        };
        let chunk = match next {
            Err(_) if first_token_ms.is_none() => {
                return Err(ProviderError::FirstTokenTimeout(
                    limits.first_token.as_secs(),
                ));
            }
            Err(_) => return Err(ProviderError::Stalled(limits.stall.as_secs())),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(ProviderError::Network(error_chain(&e))),
            Ok(Some(Ok(bytes))) => bytes,
        };
        buffer.extend_from_slice(&chunk);
        while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buffer.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim().strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                return finish(first_token_ms, served_model, provider, usage);
            }
            let event = parse(data)?;
            usage.input = event.input_tokens.or(usage.input);
            usage.output = event.output_tokens.or(usage.output);
            usage.cache_read = event.cache_read.or(usage.cache_read);
            usage.cache_write = event.cache_write.or(usage.cache_write);
            usage.cost = event.cost.or(usage.cost);
            if provider.is_none() {
                provider = event.provider;
            }
            if served_model.is_none() {
                served_model = event.model;
            }
            if let Some(text) = event.text {
                if first_token_ms.is_none() {
                    first_token_ms = Some(started.elapsed().as_millis() as u64);
                }
                on_delta(&text);
            }
            if event.done {
                return finish(first_token_ms, served_model, provider, usage);
            }
        }
    }
    finish(first_token_ms, served_model, provider, usage)
}

/// The `error.message` of a JSON error body (OpenRouter, DeepSeek and
/// Anthropic all use this shape), cut short for the popup.
pub fn error_detail(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
        .chars()
        .take(160)
        .collect()
}

pub fn error_chain(err: &dyn std::error::Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(inner) = source {
        text.push_str(": ");
        text.push_str(&inner.to_string());
        source = inner.source();
    }
    text
}

fn finish(
    first: Option<u64>,
    served_model: Option<String>,
    provider: Option<String>,
    usage: Usage,
) -> Result<Outcome, ProviderError> {
    match first {
        Some(first_token_ms) => Ok(Outcome {
            first_token_ms,
            served_model,
            provider,
            usage,
        }),
        None => Err(ProviderError::Empty),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_error_message() {
        assert_eq!(
            error_detail(r#"{"type":"error","error":{"type":"x","message":"bad model"}}"#),
            "bad model"
        );
        assert_eq!(error_detail("not json"), "");
    }
}
