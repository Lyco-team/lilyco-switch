//! Wire types shared by the admin API and the OpenAI-compatible endpoint.

use serde::{Deserialize, Serialize};

pub type ProviderId = String;

#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub context_window: Option<u64>,
    pub max_tokens: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct ProviderStats {
    pub ok: u64,
    pub err: u64,
    pub last_ok_ms: Option<u64>,
    pub last_err_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthState {
    Ready,
    Cooling,
    Unconfigured,
    Error,
    Disabled,
}

#[derive(Debug, Clone, Serialize)]
pub struct Availability {
    pub state: HealthState,
    pub detail: String,
    pub stats: ProviderStats,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderView {
    pub id: ProviderId,
    pub label: String,
    pub kind: String,
    pub availability: Availability,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderDetail {
    #[serde(flatten)]
    pub provider: ProviderView,
    pub models: Vec<ModelInfo>,
    pub endpoint: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LogResult {
    pub status: u16,
    pub latency_ms: u64,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub at_ms: u64,
    pub provider: String,
    pub model: String,
    pub result: LogResult,
}

/// The OpenAI request envelope. `rest` is the untouched upstream payload; it is
/// a protocol passthrough, not business data, so it stays dynamic on purpose.
#[derive(Debug, Clone, Deserialize)]
pub struct ChatRequest {
    pub model: String,
    #[serde(default)]
    pub stream: bool,
    /// Raw OpenAI message objects. Kept dynamic because tool calls, images and
    /// provider-specific parts are part of the wire protocol, not business data.
    #[serde(default)]
    pub messages: Vec<serde_json::Value>,
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelListEntry {
    pub id: String,
    pub object: &'static str,
    pub owned_by: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelList {
    pub object: &'static str,
    pub data: Vec<ModelListEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiErrorBody {
    pub error: ApiErrorInner,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiErrorInner {
    pub message: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub code: String,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
