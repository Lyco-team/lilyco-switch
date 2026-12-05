//! Structured error types. Every public boundary returns `HubError`; no
//! production path is allowed to panic or silently swallow an upstream error.

use std::fmt::Display;

/// A failure that can be rendered both as an HTTP response and as a log line.
#[derive(Debug, thiserror::Error)]
pub enum HubError {
    #[error("configuration error: {0}")]
    Config(String),
    #[error("invalid request: {0}")]
    BadRequest(String),
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error("provider '{provider}' is not configured: {detail}")]
    Unconfigured { provider: String, detail: String },
    #[error("provider '{provider}' is cooling down for {retry_after_ms}ms: {detail}")]
    Cooling {
        provider: String,
        retry_after_ms: u64,
        detail: String,
    },
    #[error("upstream '{provider}' returned HTTP {status}: {body}")]
    Upstream {
        provider: String,
        status: u16,
        body: String,
    },
    #[error("network error talking to '{provider}': {detail}")]
    Network { provider: String, detail: String },
    #[error("no provider could serve model '{0}'")]
    NoRoute(String),
    #[error("internal error: {0}")]
    Internal(String),
}

impl HubError {
    /// Stable machine-readable code used by the admin UI and clients.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Config(_) => "config_error",
            Self::BadRequest(_) => "invalid_request",
            Self::Unauthorized(_) => "unauthorized",
            Self::Unconfigured { .. } => "provider_unconfigured",
            Self::Cooling { .. } => "provider_cooling",
            Self::Upstream { .. } => "upstream_error",
            Self::Network { .. } => "network_error",
            Self::NoRoute(_) => "no_route",
            Self::Internal(_) => "internal_error",
        }
    }

    /// HTTP status returned to an OpenAI-compatible client.
    pub fn http_status(&self) -> u16 {
        match self {
            Self::BadRequest(_) => 400,
            Self::Unauthorized(_) => 401,
            Self::NoRoute(_) => 404,
            Self::Unconfigured { .. } => 503,
            Self::Cooling { .. } => 429,
            Self::Upstream { status, .. } => *status,
            Self::Network { .. } => 502,
            Self::Config(_) | Self::Internal(_) => 500,
        }
    }

    /// True when the provider should be put on a cooldown instead of being
    /// retried immediately. Quota, auth and transport failures qualify.
    pub fn is_cooldown_worthy(&self) -> bool {
        match self {
            Self::Upstream { status, .. } => {
                matches!(status, 401 | 402 | 403 | 408 | 429) || *status >= 500
            }
            Self::Network { .. } | Self::Unconfigured { .. } => true,
            Self::Config(_)
            | Self::BadRequest(_)
            | Self::Unauthorized(_)
            | Self::Cooling { .. }
            | Self::NoRoute(_) => false,
            Self::Internal(_) => false,
        }
    }

    pub fn detail(&self) -> String {
        format!("{self}")
    }
}

impl From<std::io::Error> for HubError {
    fn from(value: std::io::Error) -> Self {
        Self::Internal(value.to_string())
    }
}

/// Small helper so provider code can attach a provider id to transport errors.
pub fn network(provider: impl Display, error: impl Display) -> HubError {
    HubError::Network {
        provider: provider.to_string(),
        detail: error.to_string(),
    }
}
