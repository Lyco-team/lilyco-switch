//! Provider contract. Providers are pure upstream adapters: the router owns
//! health, cooldown, fallback and accounting.

use std::pin::Pin;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::Stream;
use serde_json::Value;

use crate::config::ProviderConfig;
use crate::error::HubError;
use crate::model::ModelInfo;

pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, std::io::Error>> + Send>>;

pub enum ChatOutcome {
    Json {
        status: u16,
        body: Value,
    },
    Stream {
        status: u16,
        content_type: String,
        stream: ByteStream,
    },
}

#[derive(Debug, Clone)]
pub struct Identity {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Default)]
pub struct ResolvedAuth {
    pub api_key: Option<String>,
}

impl ResolvedAuth {
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref().filter(|v| !v.is_empty())
    }

    pub fn is_empty(&self) -> bool {
        self.api_key().is_none()
    }
}

pub struct ProviderBase {
    pub identity: Identity,
    pub config: ProviderConfig,
    pub client: reqwest::Client,
}

impl ProviderBase {
    pub fn id(&self) -> &str {
        &self.identity.id
    }

    pub fn label(&self) -> &str {
        &self.identity.label
    }

    pub fn endpoint(&self) -> &str {
        self.config.endpoint.base_url.trim_end_matches('/')
    }

    pub fn configured_models(&self) -> Vec<ModelInfo> {
        let mut out: Vec<ModelInfo> = self
            .config
            .models
            .catalog
            .iter()
            .map(|m| ModelInfo {
                id: m.id.clone(),
                name: m.name.clone(),
                context_window: m.context_window,
                max_tokens: m.max_tokens,
            })
            .collect();
        if out.is_empty() {
            out.push(ModelInfo {
                id: self.config.models.default.clone(),
                name: self.config.models.default.clone(),
                context_window: None,
                max_tokens: None,
            });
        }
        out
    }
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn base(&self) -> &ProviderBase;

    fn kind(&self) -> &'static str;

    fn configured(&self) -> bool;

    fn unconfigured_reason(&self) -> Option<String>;

    /// Probe the upstream and return its model catalog. Implementations must
    /// return a structured error instead of inventing an empty catalog.
    async fn probe(&self) -> Result<Vec<ModelInfo>, HubError>;

    /// Execute one chat completion. `model` is already stripped of the public
    /// `<provider>/` prefix.
    async fn chat(&self, model: &str, body: &Value) -> Result<ChatOutcome, HubError>;
}
