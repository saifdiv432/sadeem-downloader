use crate::manager::DownloadManager;
use crate::model::{AddDownloadRequest, HttpRequestHeaders};
use anyhow::Result;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, options, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::Arc;

#[derive(Clone)]
struct IpcState {
    manager: Arc<DownloadManager>,
}

/// Checks that cross-origin browser requests originate ONLY from trusted browser extensions
/// (or local native/CLI processes with no Origin header). Arbitrary web pages are rejected!
pub fn is_allowed_origin(origin: Option<&str>) -> bool {
    match origin {
        None | Some("") => true,
        Some(o) => {
            let lower = o.trim().to_ascii_lowercase();
            lower.starts_with("chrome-extension://")
                || lower.starts_with("moz-extension://")
                || lower.starts_with("extension://")
                || lower.starts_with("safari-web-extension://")
        }
    }
}

fn cors_headers(origin: Option<&str>) -> HeaderMap {
    let mut map = HeaderMap::new();
    if let Some(orig) = origin {
        if is_allowed_origin(Some(orig)) {
            if let Ok(val) = HeaderValue::from_str(orig) {
                map.insert("Access-Control-Allow-Origin", val);
            }
        }
    }
    map.insert(
        "Access-Control-Allow-Methods",
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    map.insert(
        "Access-Control-Allow-Headers",
        HeaderValue::from_static("Content-Type, X-Sadeem-DL"),
    );
    map.insert("Access-Control-Max-Age", HeaderValue::from_static("3600"));
    map
}

fn check_request_security(headers: &HeaderMap) -> Result<Option<String>, StatusCode> {
    let origin = headers
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    if !is_allowed_origin(origin.as_deref()) {
        return Err(StatusCode::FORBIDDEN);
    }
    // Require explicit custom header when an Origin is present (enforces CORS preflight, blocks CSRF)
    if origin.is_some() {
        let marker = headers.get("x-sadeem-dl").and_then(|v| v.to_str().ok());
        if marker != Some("1") {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    Ok(origin)
}

#[derive(Serialize)]
struct HealthResp {
    ok: bool,
    app: &'static str,
    version: &'static str,
    active_count: usize,
    total_count: usize,
    download_speed_bps: u64,
    upload_speed_bps: u64,
    intercept_extensions: Vec<String>,
    min_intercept_size_kb: u64,
}

#[derive(Deserialize)]
struct ProbeReq {
    url: String,
    #[serde(default)]
    headers: HttpRequestHeaders,
}

async fn handle_preflight(headers: HeaderMap) -> Response {
    let origin = headers.get("origin").and_then(|v| v.to_str().ok());
    if !is_allowed_origin(origin) {
        return StatusCode::FORBIDDEN.into_response();
    }
    (StatusCode::NO_CONTENT, cors_headers(origin)).into_response()
}

async fn handle_health(State(state): State<IpcState>, headers: HeaderMap) -> Response {
    let origin = match check_request_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let settings = state.manager.settings();
    let (dl_bps, ul_bps) = state.manager.total_speed_bps();
    let payload = HealthResp {
        ok: true,
        app: "sadeem-downloader",
        version: env!("CARGO_PKG_VERSION"),
        active_count: state.manager.active_count(),
        total_count: state.manager.list_downloads().len(),
        download_speed_bps: dl_bps,
        upload_speed_bps: ul_bps,
        intercept_extensions: settings.intercept_extensions,
        min_intercept_size_kb: settings.min_intercept_size_kb,
    };
    (StatusCode::OK, cors_headers(origin.as_deref()), Json(payload)).into_response()
}

async fn handle_list_downloads(State(state): State<IpcState>, headers: HeaderMap) -> Response {
    let origin = match check_request_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let mut items = state.manager.list_downloads();
    items.truncate(20);
    (StatusCode::OK, cors_headers(origin.as_deref()), Json(items)).into_response()
}

async fn handle_add(
    State(state): State<IpcState>,
    headers: HeaderMap,
    Json(req): Json<AddDownloadRequest>,
) -> Response {
    let origin = match check_request_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    if req.url.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            cors_headers(origin.as_deref()),
            Json(serde_json::json!({ "ok": false, "error": "empty url" })),
        )
            .into_response();
    }
    if req.open_dialog {
        state.manager.notify_open_add_dialog(req);
        return (
            StatusCode::OK,
            cors_headers(origin.as_deref()),
            Json(serde_json::json!({ "ok": true, "opened_dialog": true })),
        )
            .into_response();
    }
    match state.manager.add_download(req) {
        Ok(item) => (
            StatusCode::OK,
            cors_headers(origin.as_deref()),
            Json(serde_json::json!({ "ok": true, "id": item.id, "filename": item.filename })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            cors_headers(origin.as_deref()),
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn handle_probe(
    State(state): State<IpcState>,
    headers: HeaderMap,
    Json(req): Json<ProbeReq>,
) -> Response {
    let origin = match check_request_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    match state.manager.probe_media(&req.url, &req.headers).await {
        Ok(result) => (
            StatusCode::OK,
            cors_headers(origin.as_deref()),
            Json(serde_json::json!({ "ok": true, "media": result })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            cors_headers(origin.as_deref()),
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn handle_focus(State(state): State<IpcState>, headers: HeaderMap) -> Response {
    let origin = match check_request_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    state.manager.notify_focus();
    (
        StatusCode::OK,
        cors_headers(origin.as_deref()),
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response()
}

pub fn build_ipc_router(manager: Arc<DownloadManager>) -> Router {
    let state = IpcState { manager };
    Router::new()
        .route("/api/v1/health", get(handle_health).options(handle_preflight))
        .route(
            "/api/v1/downloads",
            get(handle_list_downloads).options(handle_preflight),
        )
        .route("/api/v1/add", post(handle_add).options(handle_preflight))
        .route("/api/v1/probe", post(handle_probe).options(handle_preflight))
        .route("/api/v1/focus", post(handle_focus).options(handle_preflight))
        .fallback(options(handle_preflight))
        .with_state(state)
}

/// Starts the localhost loopback HTTP server (`127.0.0.1:<port>`) so browser extensions running
/// inside Flatpak, Snap, AppImage, RPM, DEB, or Wine/Bottles can communicate directly without
/// sandbox native-messaging issues.
pub async fn spawn_ipc_server(manager: Arc<DownloadManager>, port: u16) -> Result<SocketAddr> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let bound = listener.local_addr()?;
    let app = build_ipc_router(manager);
    let _ = Method::POST; // keep import clean
    tokio::spawn(async move {
        if let Err(err) = axum::serve(listener, app).await {
            tracing::error!("IPC server error: {err}");
        }
    });
    Ok(bound)
}
