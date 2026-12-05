//! Generic OpenAI-compatible adapter used by Doubao/Volcengine Ark, OpenCode Zen
//! and any future endpoint that speaks `/v1/chat/completions`.

use async_trait::async_trait;
use serde_json::Value;

use crate::auth::AuthState;
use crate::error::HubError;
use crate::model::ModelInfo;
use crate::provider::{ChatOutcome, Provider, ProviderBase};
use crate::providers::common;

pub struct OpenAiProvider {
    base: ProviderBase,
    auth: AuthState,
}

impl OpenAiProvider {
    pub fn new(base: ProviderBase, auth: AuthState) -> Self {
        Self { base, auth }
    }
}

#[async_trait]
impl Provider for OpenAiProvider {
    fn base(&self) -> &ProviderBase {
        &self.base
    }

    fn kind(&self) -> &'static str {
        "openai"
    }

    fn configured(&self) -> bool {
        // Anonymous endpoints (OpenCode Zen free tier) are valid: no auth
        // section means "no credential needed", not "broken".
        self.auth.usable() || (self.auth.value.is_empty() && self.auth.problem.is_none())
    }

    fn unconfigured_reason(&self) -> Option<String> {
        if self.auth.value.is_empty() && self.auth.problem.is_none() {
            return None;
        }
        self.auth.reason()
    }

    async fn probe(&self) -> Result<Vec<ModelInfo>, HubError> {
        let models = common::get_models(&self.base, self.auth.value.api_key()).await?;
        if models.is_empty() {
            return Ok(self.base.configured_models());
        }
        Ok(models)
    }

    async fn chat(&self, model: &str, body: &Value) -> Result<ChatOutcome, HubError> {
        common::post_chat(&self.base, self.auth.value.api_key(), model, body).await
    }
}
