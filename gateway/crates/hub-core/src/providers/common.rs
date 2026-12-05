//! Shared HTTP helpers for OpenAI-compatible upstreams.

use futures_util::StreamExt;
use serde_json::Value;

use crate::error::{network, HubError};
use crate::model::ModelInfo;
use crate::provider::{ByteStream, ChatOutcome, ProviderBase};

const MAX_ERROR_BODY: usize = 1200;

pub async fn get_models(
    base: &ProviderBase,
    bearer: Option<&str>,
) -> Result<Vec<ModelInfo>, HubError> {
    let url = format!("{}/models", base.endpoint());
    let mut request = base.client.get(&url);
    if let Some(token) = bearer {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.map_err(|e| network(base.id(), e))?;
    let status = response.status();
    let text = response.text().await.map_err(|e| network(base.id(), e))?;
    if !status.is_success() {
        return Err(HubError::Upstream {
            provider: base.id().to_string(),
            status: status.as_u16(),
            body: truncate(&text),
        });
    }
    let json: Value = serde_json::from_str(&text).map_err(|e| HubError::Upstream {
        provider: base.id().to_string(),
        status: status.as_u16(),
        body: format!("invalid model catalog JSON: {e}"),
    })?;
    Ok(parse_catalog(&json))
}

pub async fn post_chat(
    base: &ProviderBase,
    bearer: Option<&str>,
    model: &str,
    body: &Value,
) -> Result<ChatOutcome, HubError> {
    let mut payload = body.clone();
    if let Some(object) = payload.as_object_mut() {
        object.insert("model".into(), Value::String(model.to_string()));
    }
    let url = format!("{}/chat/completions", base.endpoint());
    let mut request = base.client.post(&url).json(&payload);
    if let Some(token) = bearer {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.map_err(|e| network(base.id(), e))?;
    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();

    if !status.is_success() {
        let text = response
            .text()
            .await
            .unwrap_or_else(|e| format!("<cannot read error body: {e}>"));
        return Err(HubError::Upstream {
            provider: base.id().to_string(),
            status: status.as_u16(),
            body: truncate(&text),
        });
    }

    let wants_stream = content_type.contains("text/event-stream")
        || payload
            .get("stream")
            .and_then(Value::as_bool)
            .unwrap_or(false);

    if wants_stream {
        let stream: ByteStream = Box::pin(
            response
                .bytes_stream()
                .map(|chunk| chunk.map_err(std::io::Error::other)),
        );
        Ok(ChatOutcome::Stream {
            status: status.as_u16(),
            content_type,
            stream,
        })
    } else {
        let text = response.text().await.map_err(|e| network(base.id(), e))?;
        let json: Value = serde_json::from_str(&text).map_err(|e| HubError::Upstream {
            provider: base.id().to_string(),
            status: status.as_u16(),
            body: format!("invalid JSON response: {e}; {}", truncate(&text)),
        })?;
        Ok(ChatOutcome::Json {
            status: status.as_u16(),
            body: json,
        })
    }
}

fn parse_catalog(json: &Value) -> Vec<ModelInfo> {
    let mut out = Vec::new();
    let Some(items) = json.get("data").and_then(Value::as_array) else {
        return out;
    };
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string();
        let context_window = item
            .get("context_window")
            .or_else(|| item.get("context_length"))
            .or_else(|| item.get("context_window_default"))
            .and_then(Value::as_u64);
        let max_tokens = item
            .get("max_tokens")
            .or_else(|| item.get("max_output_tokens"))
            .and_then(Value::as_u64);
        out.push(ModelInfo {
            id: id.to_string(),
            name,
            context_window,
            max_tokens,
        });
    }
    out
}

fn truncate(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= MAX_ERROR_BODY {
        return trimmed.to_string();
    }
    let cut: String = trimmed.chars().take(MAX_ERROR_BODY).collect();
    format!("{cut}…")
}
