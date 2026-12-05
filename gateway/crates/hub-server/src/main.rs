//! Standalone authenticated OpenAI-compatible gateway.
use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use hub_core::provider::ChatOutcome;
use hub_core::{ChatRequest, Hub, HubConfig, HubError};
use serde_json::json;
use std::{path::PathBuf, sync::Arc, time::Duration};

#[derive(Clone)]
struct App {
    hub: Arc<Hub>,
    key: Arc<str>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("usage: lilyco-switch-gateway <config.toml>")?;
    let config = HubConfig::load(&path)?;
    let name = config
        .server
        .access
        .api_key_env
        .as_deref()
        .ok_or("server.access.api_key_env is required")?;
    let key = std::env::var(name)?;
    if key.trim().is_empty() {
        return Err("gateway API key must not be empty".into());
    }
    let listener = tokio::net::TcpListener::bind((config.server.bind, config.server.port)).await?;
    let hub = Arc::new(Hub::new(config)?);
    hub.refresh().await;
    let refresh = hub.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            refresh.refresh().await;
        }
    });
    let app = Router::new()
        .route("/healthz", get(|| async { Json(json!({"status":"ok"})) }))
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(chat))
        .layer(DefaultBodyLimit::max(8 * 1024 * 1024))
        .with_state(App {
            hub,
            key: Arc::from(key),
        });
    println!(
        "lilyco-switch-gateway listening on {}",
        listener.local_addr()?
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn authorized(app: &App, headers: &HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        == Some(app.key.as_ref())
}

fn err(status: u16, code: &str, message: &str) -> Response {
    (
        StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
        Json(json!({"error":{"type":code,"code":code,"message":message}})),
    )
        .into_response()
}

async fn models(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return err(401, "unauthorized", "Gateway API key required");
    }
    Json(app.hub.models().await).into_response()
}

async fn chat(State(app): State<App>, headers: HeaderMap, body: Bytes) -> Response {
    if !authorized(&app, &headers) {
        return err(401, "unauthorized", "Gateway API key required");
    }
    let request: ChatRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return err(400, "invalid_request", "Invalid request JSON"),
    };
    if request.model.trim().is_empty() || request.messages.is_empty() {
        return err(400, "invalid_request", "model and messages are required");
    }
    match app.hub.chat(request).await {
        Ok(ChatOutcome::Json { status, body }) => (
            StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
            Json(body),
        )
            .into_response(),
        Ok(ChatOutcome::Stream {
            status,
            content_type,
            stream,
        }) => Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from_stream(stream))
            .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response()),
        Err(error) => {
            let message = match &error {
                HubError::NoRoute(_) => "No available configured model",
                HubError::BadRequest(_) => "Invalid request",
                _ => "Upstream request failed",
            };
            err(error.http_status(), error.code(), message)
        }
    }
}
