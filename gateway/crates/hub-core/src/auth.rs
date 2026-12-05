//! Explicit API-key configuration. No account-store or session-token access.
use crate::{config::AuthConfig, provider::ResolvedAuth};

#[derive(Clone, Default)]
pub struct AuthState {
    pub value: ResolvedAuth,
    pub problem: Option<String>,
}
impl AuthState {
    pub fn usable(&self) -> bool {
        self.problem.is_none() && !self.value.is_empty()
    }
    pub fn reason(&self) -> Option<String> {
        self.problem.clone()
    }
}
pub fn resolve(auth: &AuthConfig) -> AuthState {
    let Some(name) = auth.api_key_env.as_deref() else {
        return AuthState::default();
    };
    match std::env::var(name) {
        Ok(key) if !key.trim().is_empty() => AuthState {
            value: ResolvedAuth { api_key: Some(key) },
            problem: None,
        },
        _ => AuthState {
            value: ResolvedAuth::default(),
            problem: Some(format!("API key environment variable {name} is not set")),
        },
    }
}
