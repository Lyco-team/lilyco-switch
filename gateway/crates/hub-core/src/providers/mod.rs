pub mod common;
pub mod openai;

use std::sync::Arc;

use crate::auth;
use crate::config::{HubConfig, ProviderConfig, ProviderKind};
use crate::error::HubError;
use crate::provider::{Identity, Provider, ProviderBase};

pub fn build(
    config: &HubConfig,
    id: &str,
    provider: &ProviderConfig,
) -> Result<Arc<dyn Provider>, HubError> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(8))
        .timeout(std::time::Duration::from_secs(
            config.routing.request_timeout_secs.max(1),
        ))
        .build()
        .map_err(|e| HubError::Config(format!("cannot build HTTP client: {e}")))?;

    let base = ProviderBase {
        identity: Identity {
            id: id.to_string(),
            label: provider.endpoint.label.clone(),
        },
        config: provider.clone(),
        client,
    };
    let auth = auth::resolve(&provider.auth);

    let provider: Arc<dyn Provider> = match provider.kind {
        ProviderKind::OpenAi => Arc::new(openai::OpenAiProvider::new(base, auth)),
    };
    Ok(provider)
}
