//! Strongly typed configuration loaded from TOML. Secrets never live in this
//! file: API keys are resolved only from explicitly named environment variables.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

use serde::Deserialize;

use crate::error::HubError;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HubConfig {
    pub server: ServerConfig,
    pub routing: RoutingConfig,
    pub providers: BTreeMap<String, ProviderConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    pub bind: IpAddr,
    pub port: u16,
    pub access: AccessConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessConfig {
    /// Bearer key required by `/v1/*` clients (dsh, Claude Code, ...).
    pub api_key_env: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutingConfig {
    /// Provider ids in fallback order.
    pub order: Vec<String>,
    pub cooldown_secs: u64,
    pub max_attempts: usize,
    pub request_timeout_secs: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    pub endpoint: EndpointConfig,
    #[serde(default)]
    pub auth: AuthConfig,
    pub models: ModelConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKind {
    /// Standard OpenAI-compatible API.
    #[serde(rename = "openai")]
    OpenAi,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointConfig {
    pub base_url: String,
    pub label: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthConfig {
    /// API key from an environment variable, never stored in config.
    pub api_key_env: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelConfig {
    /// Optional operator-defined model namespace.
    pub namespace: Option<String>,
    pub default: String,
    #[serde(default)]
    pub fallback: Vec<String>,
    /// Operator-verified zero-cost alternatives. Unknown cost is not free.
    #[serde(default)]
    pub free_models: Vec<String>,
    #[serde(default)]
    pub catalog: Vec<ModelEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelEntry {
    pub id: String,
    pub name: String,
    pub context_window: Option<u64>,
    pub max_tokens: Option<u64>,
}

impl HubConfig {
    pub fn load(path: &Path) -> Result<Self, HubError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| HubError::Config(format!("cannot read {}: {e}", path.display())))?;
        let config: Self = toml::from_str(&text)
            .map_err(|e| HubError::Config(format!("invalid {}: {e}", path.display())))?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), HubError> {
        if !self.server.bind.is_loopback() {
            return Err(HubError::Config(format!(
                "server.bind must be loopback, got {}",
                self.server.bind
            )));
        }
        if self.server.port == 0 {
            return Err(HubError::Config("server.port must be non-zero".into()));
        }
        if self.routing.max_attempts == 0 {
            return Err(HubError::Config(
                "routing.max_attempts must be at least 1".into(),
            ));
        }
        if self.providers.is_empty() {
            return Err(HubError::Config("at least one provider is required".into()));
        }
        for (id, provider) in &self.providers {
            validate_provider(id, provider)?;
        }
        for id in &self.routing.order {
            if !self.providers.contains_key(id) {
                return Err(HubError::Config(format!(
                    "routing.order references unknown provider '{id}'"
                )));
            }
        }
        Ok(())
    }

    pub fn is_loopback(&self) -> bool {
        self.server.bind == IpAddr::V4(Ipv4Addr::LOCALHOST)
    }
}

fn validate_provider(id: &str, provider: &ProviderConfig) -> Result<(), HubError> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(HubError::Config(format!(
            "provider id '{id}' must be ascii alphanumeric, '-' or '_'"
        )));
    }
    let url = reqwest::Url::parse(&provider.endpoint.base_url)
        .map_err(|_| HubError::Config(format!("provider '{id}' invalid base URL")))?;
    let local = url
        .host_str()
        .is_some_and(|h| matches!(h, "localhost" | "127.0.0.1" | "[::1]"));
    if (url.scheme() != "https" && !(local && url.scheme() == "http"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(HubError::Config(format!(
            "provider '{id}' needs HTTPS or loopback HTTP, without embedded credentials"
        )));
    }
    if provider.models.default.trim().is_empty() {
        return Err(HubError::Config(format!(
            "provider '{id}' models.default must not be empty"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(kind: ProviderKind, namespace: Option<&str>) -> ProviderConfig {
        ProviderConfig {
            kind,
            endpoint: EndpointConfig {
                base_url: "http://127.0.0.1:1/v1".into(),
                label: "test".into(),
            },
            auth: AuthConfig::default(),
            models: ModelConfig {
                namespace: namespace.map(str::to_string),
                default: "alpha".into(),
                fallback: Vec::new(),
                free_models: Vec::new(),
                catalog: Vec::new(),
            },
        }
    }

    fn valid_config() -> HubConfig {
        let mut providers = BTreeMap::new();
        providers.insert("a".into(), provider(ProviderKind::OpenAi, Some("na")));
        HubConfig {
            server: ServerConfig {
                bind: "127.0.0.1".parse().unwrap(),
                port: 57900,
                access: AccessConfig { api_key_env: None },
            },
            routing: RoutingConfig {
                order: vec!["a".into()],
                cooldown_secs: 60,
                max_attempts: 2,
                request_timeout_secs: 30,
            },
            providers,
        }
    }

    #[test]
    fn accepts_a_valid_loopback_config() {
        assert!(valid_config().validate().is_ok());
    }

    #[test]
    fn rejects_non_loopback_bind() {
        let mut config = valid_config();
        config.server.bind = "0.0.0.0".parse().unwrap();
        let error = config.validate().unwrap_err();
        assert!(error.detail().contains("loopback"), "{}", error.detail());
    }

    #[test]
    fn rejects_unknown_routing_provider() {
        let mut config = valid_config();
        config.routing.order.push("ghost".into());
        let error = config.validate().unwrap_err();
        assert!(error.detail().contains("ghost"), "{}", error.detail());
    }

    #[test]
    fn rejects_insecure_remote_endpoint() {
        let mut config = valid_config();
        config.providers.get_mut("a").unwrap().endpoint.base_url = "http://example.com/v1".into();
        assert!(config.validate().is_err());
    }

    #[test]
    fn rejects_unsafe_provider_id() {
        let mut config = valid_config();
        config
            .providers
            .insert("bad id".into(), provider(ProviderKind::OpenAi, None));
        let error = config.validate().unwrap_err();
        assert!(error.detail().contains("bad id"), "{}", error.detail());
    }

    #[test]
    fn rejects_zero_attempts() {
        let mut config = valid_config();
        config.routing.max_attempts = 0;
        assert!(config.validate().is_err());
    }
}
