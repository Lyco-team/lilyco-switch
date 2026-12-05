//! `hub-core` — provider-neutral routing core for Lilyco Hub.
//!
//! The crate is deliberately free of HTTP/UI concerns: it owns configuration,
//! typed domain values, provider adapters and the failover router.

pub mod auth;
pub mod config;
pub mod error;
pub mod model;
pub mod provider;
pub mod providers;
pub mod router;

pub use config::HubConfig;
pub use error::HubError;
pub use model::{ChatRequest, HealthState, LogEntry, ModelInfo, ProviderDetail, ProviderView};
pub use router::Hub;
