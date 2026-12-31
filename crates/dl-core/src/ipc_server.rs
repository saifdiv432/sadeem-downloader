use crate::manager::DownloadManager;
use crate::model::{AddDownloadRequest, HttpRequestHeaders};
use anyhow::Result;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{Html, IntoResponse, Response};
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
    if origin.is_some() {
        state.manager.record_extension_ping();
    }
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

#[derive(Deserialize)]
struct SetupQuery {
    #[serde(default)]
    browser: String,
    #[serde(default)]
    lang: String,
    #[serde(default)]
    path: String,
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Interactive localized browser extension setup page served locally on 127.0.0.1.
/// Opens cleanly inside ANY browser (Flatpak, RPM, DEB, AppImage, or Wine) to guide
/// the user through installing the Sadeem Downloader extension in 3 quick clicks.
async fn handle_setup_page(Query(q): Query<SetupQuery>) -> Response {
    let lang = q.lang.to_ascii_lowercase();
    let is_rtl = matches!(lang.as_str(), "ar" | "ur" | "fa" | "ps");
    let is_ar = lang == "ar";
    let b = q.browser.to_ascii_lowercase();
    let is_firefox = b.contains("firefox") || b.contains("librewolf") || b.contains("zen") || b.contains("floorp");

    let ext_url = if is_firefox {
        "about:debugging#/runtime/this-firefox"
    } else if b.contains("edge") {
        "edge://extensions"
    } else if b.contains("brave") {
        "brave://extensions"
    } else if b.contains("vivaldi") {
        "vivaldi://extensions"
    } else if b.contains("opera") {
        "opera://extensions"
    } else {
        "chrome://extensions"
    };

    let ext_path = if q.path.trim().is_empty() {
        if is_firefox {
            "/usr/share/sadeem-downloader/browser-extension-firefox/manifest.json".to_string()
        } else {
            "/usr/share/sadeem-downloader/browser-extension".to_string()
        }
    } else {
        q.path.clone()
    };

    let (title, subtitle, step1, step2, step3, copy_url_lbl, copy_path_lbl, copied_lbl, note) = if is_ar {
        if is_firefox {
            (
                "تثبيت إضافة مدير تنزيلات سديم في Firefox",
                "اتبع هذه الخطوات الثلاث السريعة (تعمل على نسخة النظام وFlatpak بدون أي إعدادات إضافية):",
                "انسخ العنوان أدناه والصقه في شريط عنوان المتصفح واضغط Enter:",
                "اضغط على زر «تحميل إضافة مؤقتة...» (Load Temporary Add-on).",
                "اختر ملف manifest.json من المسار التالي (تم نسخه للحافظة تلقائياً):",
                "نسخ عنوان الصفحة",
                "نسخ مسار الملف",
                "تم النسخ ✓",
                "ملاحظة: لتثبيت دائم بلا انتهاء بعد إعادة تشغيل فايرفوكس، يمكنك توقيع الإضافة مجاناً كملف .xpi عبر Mozilla Add-ons.",
            )
        } else {
            (
                "تثبيت إضافة مدير تنزيلات سديم في المتصفح",
                "اتبع هذه الخطوات الثلاث السريعة (تعمل على نسخة النظام وFlatpak وAppImage):",
                "انسخ العنوان أدناه والصقه في شريط عنوان المتصفح واضغط Enter:",
                "فعّل «وضع المطوّر» (Developer mode) في الزاوية العلوية، ثم اضغط «تحميل إضافة غير مضغوطة» (Load unpacked).",
                "اختر المجلد التالي (تم نسخه للحافظة تلقائياً):",
                "نسخ عنوان الإضافات",
                "نسخ مسار المجلد",
                "تم النسخ ✓",
                "ستظهر أيقونة مدير تنزيلات سديم والزر العائم فوق الفيديوهات فوراً بعد التثبيت.",
            )
        }
    } else if is_firefox {
        (
            "Install Sadeem Downloader Extension in Firefox",
            "Follow these 3 quick steps (works identically on both System and Flatpak Firefox):",
            "Copy the address below, paste it into the Firefox address bar, and press Enter:",
            "Click \"Load Temporary Add-on...\".",
            "Select manifest.json at the path below (already copied to your clipboard):",
            "Copy Address",
            "Copy File Path",
            "Copied ✓",
            "Tip: For permanent installation across restarts on Release Firefox, sign the extension as an .xpi on Mozilla AMO.",
        )
    } else {
        (
            "Install Sadeem Downloader Browser Extension",
            "Follow these 3 quick steps (works on System, Flatpak, DEB & AppImage browsers):",
            "Copy the address below, paste it into the address bar, and press Enter:",
            "Enable \"Developer mode\" in the top corner, then click \"Load unpacked\".",
            "Select the extension folder below (already copied to your clipboard):",
            "Copy Extensions URL",
            "Copy Folder Path",
            "Copied ✓",
            "The floating Video/Audio download button and high-speed download interception activate immediately.",
        )
    };

    let dir = if is_rtl { "rtl" } else { "ltr" };
    let safe_url = html_escape(ext_url);
    let safe_path = html_escape(&ext_path);

    let html = format!(
        r#"<!doctype html>
<html lang="{lang}" dir="{dir}">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>{title}</title>
<style>
  body {{
    margin: 0; min-height: 100vh; display: flex; align-items: center; justify-content: center;
    background: #1a1a1f; color: #f2f2f5;
    font-family: system-ui, -apple-system, "Cantarell", "Noto Sans Arabic", sans-serif;
    padding: 24px;
  }}
  .card {{
    max-width: 620px; width: 100%; background: #24242b; border-radius: 16px;
    border: 1px solid rgba(255,255,255,0.10); padding: 28px;
    box-shadow: 0 18px 48px rgba(0,0,0,0.45);
  }}
  .head {{ display: flex; align-items: center; gap: 14px; margin-bottom: 14px; }}
  .logo {{
    width: 44px; height: 44px; border-radius: 12px; background: #7a1c33; color: #fff;
    display: flex; align-items: center; justify-content: center; font-size: 22px; flex-shrink: 0;
  }}
  h1 {{ margin: 0; font-size: 20px; }}
  .sub {{ margin: 6px 0 20px; color: #b5b5c2; font-size: 14px; line-height: 1.6; }}
  .step {{
    background: rgba(255,255,255,0.04); border: 1px solid rgba(255,255,255,0.08);
    border-radius: 12px; padding: 14px 16px; margin-bottom: 12px;
  }}
  .step-num {{
    display: inline-flex; width: 22px; height: 22px; border-radius: 99px;
    background: #7a1c33; color: #fff; align-items: center; justify-content: center;
    font-size: 12px; font-weight: 700; margin-inline-end: 8px;
  }}
  .step-txt {{ font-size: 14px; line-height: 1.5; }}
  .code-row {{
    display: flex; align-items: center; gap: 8px; margin-top: 10px;
    background: #16161b; border: 1px solid rgba(255,255,255,0.10);
    border-radius: 9px; padding: 8px 10px; direction: ltr;
  }}
  code {{ flex: 1; font-size: 13px; color: #e8e8ee; word-break: break-all; }}
  button {{
    border: none; border-radius: 8px; padding: 7px 14px; background: #7a1c33; color: #fff;
    font-weight: 600; font-size: 12.5px; cursor: pointer; white-space: nowrap;
  }}
  button:hover {{ background: #92233e; }}
  .note {{ margin-top: 16px; font-size: 12.5px; color: #9c9caa; line-height: 1.6; }}
</style>
</head>
<body>
  <div class="card">
    <div class="head">
      <div class="logo">⬇</div>
      <h1>{title}</h1>
    </div>
    <p class="sub">{subtitle}</p>
    <div class="step">
      <div class="step-txt"><span class="step-num">1</span>{step1}</div>
      <div class="code-row">
        <code id="ext-url">{safe_url}</code>
        <button onclick="copyEl('ext-url', this)">{copy_url_lbl}</button>
      </div>
    </div>
    <div class="step">
      <div class="step-txt"><span class="step-num">2</span>{step2}</div>
    </div>
    <div class="step">
      <div class="step-txt"><span class="step-num">3</span>{step3}</div>
      <div class="code-row">
        <code id="ext-path">{safe_path}</code>
        <button onclick="copyEl('ext-path', this)">{copy_path_lbl}</button>
      </div>
    </div>
    <p class="note">{note}</p>
  </div>
<script>
function copyEl(id, btn) {{
  const text = document.getElementById(id).textContent;
  navigator.clipboard.writeText(text).then(() => {{
    const prev = btn.textContent;
    btn.textContent = {copied_json};
    setTimeout(() => btn.textContent = prev, 1500);
  }});
}}
</script>
</body>
</html>"#,
        copied_json = serde_json::to_string(copied_lbl).unwrap_or_else(|_| "\"Copied\"".to_string()),
    );

    Html(html).into_response()
}

async fn handle_firefox_xpi() -> Response {
    let candidates = [
        std::path::PathBuf::from("/usr/share/sadeem-downloader/sadeem-downloader@sadeem.os.xpi"),
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .map(|p| p.join("usr/share/sadeem-downloader/sadeem-downloader@sadeem.os.xpi"))
            .unwrap_or_default(),
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            let mut headers = HeaderMap::new();
            headers.insert(
                "Content-Type",
                HeaderValue::from_static("application/x-xpinstall"),
            );
            headers.insert(
                "Content-Disposition",
                HeaderValue::from_static("inline; filename=\"sadeem-downloader@sadeem.os.xpi\""),
            );
            return (StatusCode::OK, headers, bytes).into_response();
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

pub fn build_ipc_router(manager: Arc<DownloadManager>) -> Router {
    let state = IpcState { manager };
    Router::new()
        .route("/setup", get(handle_setup_page))
        .route("/sadeem-downloader.xpi", get(handle_firefox_xpi))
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
