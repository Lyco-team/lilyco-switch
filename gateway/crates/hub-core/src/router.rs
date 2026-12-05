//! Routing, health, cooldown, fallback and request accounting.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use futures_util::future::join_all;
use serde_json::Value;
use tokio::sync::RwLock;

use crate::config::HubConfig;
use crate::error::HubError;
use crate::model::{
    now_ms, Availability, ChatRequest, HealthState, LogEntry, LogResult, ModelInfo, ModelList,
    ModelListEntry, ProviderDetail, ProviderStats, ProviderView,
};
use crate::provider::{ChatOutcome, Provider};
use crate::providers;

const LOG_CAP: usize = 300;

#[derive(Debug, Clone)]
struct Runtime {
    availability: Availability,
    cooldown_until_ms: u64,
    model_cooldowns: BTreeMap<String, u64>,
    models: Vec<ModelInfo>,
    enabled: bool,
}

#[derive(Debug, Clone)]
struct Candidate {
    provider: String,
    model: String,
}

pub struct Hub {
    config: HubConfig,
    providers: BTreeMap<String, Arc<dyn Provider>>,
    runtime: RwLock<BTreeMap<String, Runtime>>,
    logs: RwLock<VecDeque<LogEntry>>,
}

impl Hub {
    pub fn new(config: HubConfig) -> Result<Self, HubError> {
        let mut providers: BTreeMap<String, Arc<dyn Provider>> = BTreeMap::new();
        let mut runtime = BTreeMap::new();
        for (id, provider_config) in &config.providers {
            let provider = providers::build(&config, id, provider_config)?;
            let availability = if provider.configured() {
                Availability {
                    state: HealthState::Ready,
                    detail: "waiting for first probe".into(),
                    stats: ProviderStats::default(),
                }
            } else {
                Availability {
                    state: HealthState::Unconfigured,
                    detail: provider
                        .unconfigured_reason()
                        .unwrap_or_else(|| "missing credential".into()),
                    stats: ProviderStats::default(),
                }
            };
            runtime.insert(
                id.clone(),
                Runtime {
                    availability,
                    cooldown_until_ms: 0,
                    model_cooldowns: BTreeMap::new(),
                    models: provider.base().configured_models(),
                    enabled: true,
                },
            );
            providers.insert(id.clone(), provider);
        }
        Ok(Self {
            config,
            providers,
            runtime: RwLock::new(runtime),
            logs: RwLock::new(VecDeque::with_capacity(LOG_CAP)),
        })
    }

    pub fn config(&self) -> &HubConfig {
        &self.config
    }

    pub fn display_order(&self) -> Vec<String> {
        let mut out = self.config.routing.order.clone();
        for id in self.providers.keys() {
            if !out.contains(id) {
                out.push(id.clone());
            }
        }
        out
    }

    pub async fn refresh(&self) {
        let order = self.display_order();
        let probes = order.iter().map(|id| {
            let provider = self.providers.get(id).cloned();
            async move {
                let Some(provider) = provider else {
                    return (
                        id.clone(),
                        Err(HubError::Config("provider vanished".into())),
                    );
                };
                if !provider.configured() {
                    return (
                        id.clone(),
                        Err(HubError::Unconfigured {
                            provider: id.clone(),
                            detail: provider
                                .unconfigured_reason()
                                .unwrap_or_else(|| "missing credential".into()),
                        }),
                    );
                }
                (id.clone(), provider.probe().await)
            }
        });
        let results = join_all(probes).await;
        let mut runtime = self.runtime.write().await;
        for (id, result) in results {
            let Some(state) = runtime.get_mut(&id) else {
                continue;
            };
            match result {
                Ok(models) => {
                    if !models.is_empty() {
                        state.models = models;
                    }
                    state.availability.state = HealthState::Ready;
                    state.availability.detail = format!("{} models", state.models.len());
                }
                Err(HubError::Unconfigured { detail, .. }) => {
                    state.availability.state = HealthState::Unconfigured;
                    state.availability.detail = detail;
                }
                Err(error) => {
                    state.availability.state = HealthState::Error;
                    state.availability.detail = error.detail();
                    state.availability.stats.err += 1;
                    state.availability.stats.last_err_ms = Some(now_ms());
                }
            }
        }
    }

    pub async fn views(&self) -> Vec<ProviderView> {
        let runtime = self.runtime.read().await;
        let mut out = Vec::new();
        for id in self.display_order() {
            let Some(state) = runtime.get(&id) else {
                continue;
            };
            let Some(provider) = self.providers.get(&id) else {
                continue;
            };
            out.push(ProviderView {
                id: id.clone(),
                label: provider.base().label().to_string(),
                kind: provider.kind().to_string(),
                availability: state.availability.clone(),
            });
        }
        out
    }

    pub async fn detail(&self, id: &str) -> Option<ProviderDetail> {
        let runtime = self.runtime.read().await;
        let state = runtime.get(id)?;
        let provider = self.providers.get(id)?;
        Some(ProviderDetail {
            provider: ProviderView {
                id: id.to_string(),
                label: provider.base().label().to_string(),
                kind: provider.kind().to_string(),
                availability: state.availability.clone(),
            },
            models: state.models.clone(),
            endpoint: provider.base().endpoint().to_string(),
        })
    }

    pub async fn models(&self) -> ModelList {
        let runtime = self.runtime.read().await;
        let mut data = Vec::new();
        for id in self.display_order() {
            let Some(state) = runtime.get(&id) else {
                continue;
            };
            if !state.enabled || state.availability.state == HealthState::Unconfigured {
                continue;
            }
            for model in &state.models {
                data.push(ModelListEntry {
                    id: format!("{id}/{}", model.id),
                    object: "model",
                    owned_by: id.clone(),
                    context_window: model.context_window,
                    max_tokens: model.max_tokens,
                });
            }
        }
        ModelList {
            object: "list",
            data,
        }
    }

    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<(), HubError> {
        let mut runtime = self.runtime.write().await;
        let Some(state) = runtime.get_mut(id) else {
            return Err(HubError::BadRequest(format!("unknown provider '{id}'")));
        };
        state.enabled = enabled;
        if !enabled {
            state.availability.state = HealthState::Disabled;
            state.availability.detail = "disabled by operator".into();
        } else if self
            .providers
            .get(id)
            .map(|p| p.configured())
            .unwrap_or(false)
        {
            state.availability.state = HealthState::Ready;
            state.availability.detail = "enabled by operator".into();
        } else {
            state.availability.state = HealthState::Unconfigured;
        }
        Ok(())
    }

    pub async fn probe_one(&self, id: &str) -> Result<Vec<ModelInfo>, HubError> {
        let provider = self
            .providers
            .get(id)
            .cloned()
            .ok_or_else(|| HubError::BadRequest(format!("unknown provider '{id}'")))?;
        let result = provider.probe().await;
        let mut runtime = self.runtime.write().await;
        let Some(state) = runtime.get_mut(id) else {
            return result;
        };
        match &result {
            Ok(models) => {
                if !models.is_empty() {
                    state.models = models.clone();
                }
                state.availability.state = HealthState::Ready;
                state.availability.detail = format!("{} models", state.models.len());
            }
            Err(HubError::Unconfigured { detail, .. }) => {
                state.availability.state = HealthState::Unconfigured;
                state.availability.detail = detail.clone();
            }
            Err(error) => {
                state.availability.state = HealthState::Error;
                state.availability.detail = error.detail();
                state.availability.stats.err += 1;
                state.availability.stats.last_err_ms = Some(now_ms());
            }
        }
        result
    }

    pub async fn chat(&self, request: ChatRequest) -> Result<ChatOutcome, HubError> {
        let started = now_ms();
        let candidates = self.candidates(&request.model).await;
        if candidates.is_empty() {
            return Err(HubError::NoRoute(request.model));
        }
        let fallback_error = HubError::NoRoute(request.model.clone());
        let mut first_error = None;
        let mut attempts = 0usize;
        for candidate in candidates {
            if attempts >= self.config.routing.max_attempts {
                break;
            }
            if !self.available(&candidate).await {
                continue;
            }
            attempts += 1;
            let Some(provider) = self.providers.get(&candidate.provider).cloned() else {
                continue;
            };
            let body = request_body(&request);
            match provider.chat(&candidate.model, &body).await {
                Ok(outcome) => {
                    self.mark_ok(&candidate).await;
                    self.push_log(
                        &candidate,
                        outcome_status(&outcome),
                        now_ms().saturating_sub(started),
                        "ok".into(),
                    )
                    .await;
                    return Ok(outcome);
                }
                Err(error) => {
                    if is_terminal_request_error(&error) {
                        self.push_log(
                            &candidate,
                            error.http_status(),
                            now_ms().saturating_sub(started),
                            error.detail(),
                        )
                        .await;
                        return Err(error);
                    }
                    self.mark_error(&candidate, &error).await;
                    self.push_log(
                        &candidate,
                        error.http_status(),
                        now_ms().saturating_sub(started),
                        error.detail(),
                    )
                    .await;
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        Err(first_error.unwrap_or(fallback_error))
    }

    pub async fn recent_logs(&self) -> Vec<LogEntry> {
        self.logs.read().await.iter().rev().cloned().collect()
    }

    async fn candidates(&self, model: &str) -> Vec<Candidate> {
        let runtime = self.runtime.read().await;
        let explicit = self.explicit_route(model);
        let requested = explicit.as_ref().map_or(model, |(_, id)| id.as_str());
        let free_only = requested.ends_with("-free")
            || requested.starts_with("free:")
            || self
                .config
                .providers
                .values()
                .any(|p| p.models.free_models.iter().any(|m| m == requested));
        let order = self.display_order();
        let mut out: Vec<Candidate> = Vec::new();
        let mut push = |provider: &str, model: &str| {
            let Some(config) = self.config.providers.get(provider) else {
                return;
            };
            if free_only && !config.models.free_models.iter().any(|m| m == model) {
                return;
            }
            if !out
                .iter()
                .any(|c| c.provider == provider && c.model == model)
            {
                out.push(Candidate {
                    provider: provider.to_string(),
                    model: model.to_string(),
                });
            }
        };

        if let Some((id, rest)) = &explicit {
            push(id, rest);
            for peer in &order {
                if peer != id
                    && runtime
                        .get(peer)
                        .is_some_and(|state| state.models.iter().any(|m| m.id == *rest))
                {
                    push(peer, rest);
                }
            }
        } else {
            // Keep the established bare-ID ordering while using the actual
            // configured default rather than the first dynamic catalog entry.
            for id in &order {
                let Some(config) = self.config.providers.get(id) else {
                    continue;
                };
                if runtime
                    .get(id)
                    .is_some_and(|state| state.models.iter().any(|m| m.id == model))
                {
                    push(id, model);
                } else {
                    push(id, &config.models.default);
                }
            }
        }

        // Prefer verified free candidates before any non-free defaults.
        for id in &order {
            if let Some(config) = self.config.providers.get(id) {
                for free in &config.models.free_models {
                    push(id, free);
                }
            }
        }
        // First give each provider its configured default; then traverse
        // fallback lists in routing order, preserving deduplication.
        for id in &order {
            if let Some(config) = self.config.providers.get(id) {
                push(id, &config.models.default);
            }
        }
        for id in &order {
            if let Some(config) = self.config.providers.get(id) {
                for fallback in &config.models.fallback {
                    push(id, fallback);
                }
            }
        }
        out
    }

    // Exact configured provider or namespace only, never guessed account identities.
    fn explicit_route(&self, model: &str) -> Option<(String, String)> {
        if let Some((provider, model)) = model.split_once('/') {
            if !model.is_empty() && self.providers.contains_key(provider) {
                return Some((provider.to_owned(), model.to_owned()));
            }
        }
        let (namespace, model) = model.split_once(':')?;
        if model.is_empty() {
            return None;
        }
        self.config.providers.iter().find_map(|(id, provider)| {
            (provider.models.namespace.as_deref() == Some(namespace))
                .then(|| (id.clone(), model.to_owned()))
        })
    }

    async fn available(&self, candidate: &Candidate) -> bool {
        let runtime = self.runtime.read().await;
        let Some(state) = runtime.get(&candidate.provider) else {
            return false;
        };
        if !state.enabled {
            return false;
        }
        if state.availability.state == HealthState::Unconfigured {
            return false;
        }
        let now = now_ms();
        now >= state.cooldown_until_ms
            && state
                .model_cooldowns
                .get(&candidate.model)
                .is_none_or(|until| now >= *until)
    }

    async fn mark_ok(&self, candidate: &Candidate) {
        let mut runtime = self.runtime.write().await;
        let Some(state) = runtime.get_mut(&candidate.provider) else {
            return;
        };
        state.availability.stats.ok += 1;
        state.availability.stats.last_ok_ms = Some(now_ms());
        state.model_cooldowns.remove(&candidate.model);
        // An in-flight success must not clear a newer account-wide limit.
        if state.enabled && now_ms() >= state.cooldown_until_ms {
            state.cooldown_until_ms = 0;
            state.availability.state = HealthState::Ready;
            state.availability.detail = "serving".into();
        }
    }

    async fn mark_error(&self, candidate: &Candidate, error: &HubError) {
        let mut runtime = self.runtime.write().await;
        let Some(state) = runtime.get_mut(&candidate.provider) else {
            return;
        };
        state.availability.stats.err += 1;
        state.availability.stats.last_err_ms = Some(now_ms());
        state.availability.detail = error.detail();
        let now = now_ms();
        state.model_cooldowns.retain(|_, until| *until > now);
        if model_scoped_rate_limit(error) {
            let cooldown = self.config.routing.cooldown_secs.saturating_mul(1000);
            state
                .model_cooldowns
                .insert(candidate.model.clone(), now.saturating_add(cooldown));
            // Never override a provider-wide cooldown with a model-local one.
            if state.enabled && now >= state.cooldown_until_ms {
                state.availability.state = HealthState::Ready;
            }
        } else if error.is_cooldown_worthy() {
            let cooldown = self.config.routing.cooldown_secs.saturating_mul(1000);
            state.cooldown_until_ms = now.saturating_add(cooldown);
            state.availability.state = HealthState::Cooling;
        } else {
            state.availability.state = HealthState::Error;
        }
    }

    async fn push_log(&self, candidate: &Candidate, status: u16, latency_ms: u64, detail: String) {
        let mut logs = self.logs.write().await;
        if logs.len() >= LOG_CAP {
            logs.pop_front();
        }
        logs.push_back(LogEntry {
            at_ms: now_ms(),
            provider: candidate.provider.clone(),
            model: candidate.model.clone(),
            result: LogResult {
                status,
                latency_ms,
                detail,
            },
        });
    }
}

// A generic 429, exhausted account credits, or authentication failure must
// remain provider-wide. Only an explicit structured model scope is local.
fn model_scoped_rate_limit(error: &HubError) -> bool {
    let HubError::Upstream {
        status: 429, body, ..
    } = error
    else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    let detail = value.get("error").unwrap_or(&value);
    detail.get("scope").and_then(Value::as_str) == Some("model")
        && detail.get("code").and_then(Value::as_str) == Some("model_rate_limit_exceeded")
}

fn is_terminal_request_error(error: &HubError) -> bool {
    matches!(error, HubError::BadRequest(_) | HubError::Unauthorized(_))
        || matches!(
            error,
            HubError::Upstream {
                status: 400 | 401 | 402 | 403,
                ..
            }
        )
}

fn request_body(request: &ChatRequest) -> Value {
    let mut object = request.rest.clone();
    object.insert("model".into(), Value::String(request.model.clone()));
    if request.stream {
        object.insert("stream".into(), Value::Bool(true));
    }
    object.insert("messages".into(), Value::Array(request.messages.clone()));
    Value::Object(object)
}

fn outcome_status(outcome: &ChatOutcome) -> u16 {
    match outcome {
        ChatOutcome::Json { status, .. } | ChatOutcome::Stream { status, .. } => *status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        AccessConfig, AuthConfig, EndpointConfig, ModelConfig, ProviderConfig, ProviderKind,
        RoutingConfig, ServerConfig,
    };

    fn fixture_provider(namespace: &str, default: &str) -> ProviderConfig {
        ProviderConfig {
            kind: ProviderKind::OpenAi,
            endpoint: EndpointConfig {
                base_url: "http://127.0.0.1:1/v1".into(),
                label: namespace.to_string(),
            },
            auth: AuthConfig::default(),
            models: ModelConfig {
                namespace: Some(namespace.to_string()),
                default: default.to_string(),
                fallback: Vec::new(),
                free_models: Vec::new(),
                catalog: Vec::new(),
            },
        }
    }

    fn hub() -> Hub {
        let mut providers = BTreeMap::new();
        providers.insert("a".into(), fixture_provider("na", "alpha"));
        providers.insert("b".into(), fixture_provider("nb", "beta"));
        let config = HubConfig {
            server: ServerConfig {
                bind: "127.0.0.1".parse().unwrap(),
                port: 57900,
                access: AccessConfig { api_key_env: None },
            },
            routing: RoutingConfig {
                order: vec!["a".into(), "b".into()],
                cooldown_secs: 60,
                max_attempts: 4,
                request_timeout_secs: 30,
            },
            providers,
        };
        Hub::new(config).expect("hub builds without network access")
    }

    fn pairs(candidates: &[Candidate]) -> Vec<(String, String)> {
        candidates
            .iter()
            .map(|c| (c.provider.clone(), c.model.clone()))
            .collect()
    }

    #[tokio::test]
    async fn explicit_provider_model_keeps_the_requested_model_first() {
        let hub = hub();
        let candidates = hub.candidates("b/only-b").await;
        assert_eq!(
            pairs(&candidates),
            vec![
                ("b".to_string(), "only-b".to_string()),
                ("a".to_string(), "alpha".to_string()),
                ("b".to_string(), "beta".to_string()),
            ]
        );
    }

    #[tokio::test]
    async fn bare_model_matches_any_provider_then_falls_back_to_defaults() {
        let hub = hub();
        let candidates = hub.candidates("beta").await;
        assert_eq!(
            pairs(&candidates),
            vec![
                ("a".to_string(), "alpha".to_string()),
                ("b".to_string(), "beta".to_string()),
            ]
        );
    }

    #[tokio::test]
    async fn unknown_prefix_is_treated_as_a_bare_model() {
        let hub = hub();
        let candidates = hub.candidates("ghost/model").await;
        assert_eq!(
            pairs(&candidates),
            vec![
                ("a".to_string(), "alpha".to_string()),
                ("b".to_string(), "beta".to_string()),
            ]
        );
    }

    #[tokio::test]
    async fn candidates_are_deduplicated() {
        let hub = hub();
        let candidates = hub.candidates("a/alpha").await;
        assert_eq!(
            pairs(&candidates),
            vec![
                ("a".to_string(), "alpha".to_string()),
                ("b".to_string(), "beta".to_string()),
            ]
        );
    }

    #[tokio::test]
    async fn fallback_list_and_verified_free_route_are_used() {
        let mut hub = hub();
        let a = &mut hub.config.providers.get_mut("a").unwrap().models;
        a.fallback = vec!["alpha".into(), "alpha-free".into(), "other".into()];
        a.free_models = vec!["alpha-free".into()];
        let b = &mut hub.config.providers.get_mut("b").unwrap().models;
        b.fallback = vec!["beta-free".into(), "paid".into()];
        b.free_models = vec!["beta-free".into()];
        let free = hub.candidates("b/beta-free").await;
        assert_eq!(
            pairs(&free),
            vec![
                ("b".into(), "beta-free".into()),
                ("a".into(), "alpha-free".into()),
            ]
        );
        let normal = hub.candidates("b/only-b").await;
        assert_eq!(
            pairs(&normal),
            vec![
                ("b".into(), "only-b".into()),
                ("a".into(), "alpha-free".into()),
                ("b".into(), "beta-free".into()),
                ("a".into(), "alpha".into()),
                ("b".into(), "beta".into()),
                ("a".into(), "other".into()),
                ("b".into(), "paid".into()),
            ]
        );
    }

    #[tokio::test]
    async fn model_limit_does_not_clear_account_limit_or_block_other_models() {
        let hub = hub();
        // The test fixture has no real credentials, so mark it ready only in
        // memory to exercise router cooldowns without any network requests.
        hub.runtime
            .write()
            .await
            .get_mut("a")
            .unwrap()
            .availability
            .state = HealthState::Ready;
        let a = Candidate {
            provider: "a".into(),
            model: "alpha".into(),
        };
        let b = Candidate {
            provider: "a".into(),
            model: "other".into(),
        };
        let error = HubError::Upstream {
            provider: "a".into(),
            status: 429,
            body: r#"{"error":{"code":"model_rate_limit_exceeded","scope":"model"}}"#.into(),
        };
        hub.mark_error(&a, &error).await;
        assert!(!hub.available(&a).await);
        assert!(hub.available(&b).await);
        let exhausted = HubError::Upstream {
            provider: "a".into(),
            status: 429,
            body: r#"{"error":{"data":{"code":14018,"msg":"Credits exhausted"}}}"#.into(),
        };
        hub.mark_error(&b, &exhausted).await;
        hub.mark_ok(&a).await;
        assert!(!hub.available(&a).await);
        assert!(!hub.available(&b).await);
    }

    #[test]
    fn explicit_denial_is_not_a_failover_signal() {
        for status in [400, 401, 402, 403] {
            assert!(is_terminal_request_error(&HubError::Upstream {
                provider: "test".into(),
                status,
                body: String::new(),
            }));
        }
        assert!(!is_terminal_request_error(&HubError::Upstream {
            provider: "test".into(),
            status: 429,
            body: String::new(),
        }));
    }

    #[test]
    fn request_body_passes_unknown_fields_through_untouched() {
        let request: ChatRequest = serde_json::from_str(
            r#"{
                "model": "a/alpha",
                "stream": true,
                "temperature": 0.2,
                "tools": [{"type": "function"}],
                "messages": [
                    {"role": "user", "content": "hi", "name": "tester"}
                ]
            }"#,
        )
        .expect("valid chat request");

        let body = request_body(&request);
        assert_eq!(body["temperature"], 0.2);
        assert!(body["tools"].is_array());
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][0]["name"], "tester");
        assert_eq!(body["messages"][0]["content"], "hi");
    }
}
