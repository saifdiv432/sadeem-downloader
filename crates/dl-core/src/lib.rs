pub mod db;
pub mod http_engine;
pub mod ipc_server;
pub mod manager;
pub mod media_engine;
pub mod model;
pub mod torrent_engine;

pub use db::Database;
pub use ipc_server::{is_allowed_origin, spawn_ipc_server};
pub use manager::{DownloadManager, ManagerEvent};
pub use model::*;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::extract::State;
    use axum::http::{header, HeaderMap, StatusCode};
    use axum::response::Response;
    use axum::routing::get;
    use axum::Router;
    use std::sync::Arc;
    use tempfile::tempdir;

    #[test]
    fn test_category_detection_covers_sadeem_packages() {
        assert_eq!(
            Category::from_filename_and_kind("app.rpm", DownloadKind::Http),
            Category::Programs
        );
        assert_eq!(
            Category::from_filename_and_kind("app.deb", DownloadKind::Http),
            Category::Programs
        );
        assert_eq!(
            Category::from_filename_and_kind("tool.AppImage", DownloadKind::Http),
            Category::Programs
        );
        assert_eq!(
            Category::from_filename_and_kind("setup.exe", DownloadKind::Http),
            Category::Programs
        );
        assert_eq!(
            Category::from_filename_and_kind("ubuntu.iso", DownloadKind::Http),
            Category::Programs
        );
        assert_eq!(
            Category::from_filename_and_kind("movie.mkv", DownloadKind::Media),
            Category::Video
        );
        assert_eq!(
            Category::from_filename_and_kind("track.mp3", DownloadKind::Media),
            Category::Audio
        );
        assert_eq!(
            Category::from_filename_and_kind("fedora.torrent", DownloadKind::Torrent),
            Category::Torrent
        );
    }

    #[test]
    fn test_content_disposition_parsing() {
        assert_eq!(
            http_engine::parse_content_disposition_filename(
                "attachment; filename=\"Sadeem_45.iso\""
            )
            .as_deref(),
            Some("Sadeem_45.iso")
        );
        assert_eq!(
            http_engine::parse_content_disposition_filename(
                "attachment; filename=\"fallback.bin\"; filename*=UTF-8''%D8%B3%D8%AF%D9%8A%D9%85.pdf"
            )
            .as_deref(),
            Some("سديم.pdf")
        );
    }

    #[test]
    fn test_dynamic_work_stealing_splits_largest_active_segment() {
        let mut segs = vec![
            SegmentState {
                index: 0,
                start: 0,
                end: 1024 * 1024 - 1,
                downloaded: 1024 * 1024,
                active: false,
            },
            SegmentState {
                index: 1,
                start: 1024 * 1024,
                end: 3 * 1024 * 1024 - 1,
                downloaded: 0,
                active: true,
            },
        ];
        let stolen = http_engine::try_steal_segment(&mut segs);
        assert_eq!(stolen, Some(2));
        assert_eq!(segs.len(), 3);
        assert_eq!(segs[1].start, 1024 * 1024);
        assert_eq!(segs[1].end, 2 * 1024 * 1024 - 1);
        assert_eq!(segs[2].start, 2 * 1024 * 1024);
        assert_eq!(segs[2].end, 3 * 1024 * 1024 - 1);
        assert_eq!(
            segs[0].total_len() + segs[1].total_len() + segs[2].total_len(),
            3 * 1024 * 1024
        );
    }

    #[test]
    fn test_ipc_origin_security() {
        assert!(is_allowed_origin(None));
        assert!(is_allowed_origin(Some("chrome-extension://abcdef123456")));
        assert!(is_allowed_origin(Some("moz-extension://1234-5678")));
        assert!(!is_allowed_origin(Some("https://evil.example.com")));
        assert!(!is_allowed_origin(Some("http://localhost:3000")));
    }

    #[tokio::test]
    async fn test_multi_segment_http_download_and_checksum() {
        let payload: Arc<Vec<u8>> = Arc::new((0..(1_500_000usize)).map(|i| (i % 251) as u8).collect());
        let expected_sha = {
            use sha2::{Digest, Sha256};
            let mut h = Sha256::new();
            h.update(payload.as_slice());
            format!("{:x}", h.finalize())
        };

        async fn serve_file(State(data): State<Arc<Vec<u8>>>, headers: HeaderMap) -> Response {
            let total = data.len();
            if let Some(range_hdr) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
                if let Some(spec) = range_hdr.strip_prefix("bytes=") {
                    let parts: Vec<&str> = spec.split('-').collect();
                    let start: usize = parts[0].parse().unwrap_or(0);
                    let end: usize = parts
                        .get(1)
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(total - 1)
                        .min(total - 1);
                    let slice = data[start..=end].to_vec();
                    return Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(header::ACCEPT_RANGES, "bytes")
                        .header(header::CONTENT_LENGTH, slice.len().to_string())
                        .header(
                            header::CONTENT_RANGE,
                            format!("bytes {start}-{end}/{total}"),
                        )
                        .header(header::ETAG, "\"test-etag-1\"")
                        .body(Body::from(slice))
                        .unwrap();
                }
            }
            Response::builder()
                .status(StatusCode::OK)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, total.to_string())
                .header(header::ETAG, "\"test-etag-1\"")
                .body(Body::from((*data).clone()))
                .unwrap()
        }

        let app = Router::new()
            .route("/test.bin", get(serve_file).head(serve_file))
            .with_state(payload.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = tempdir().unwrap();
        let db = Arc::new(Database::open(&dir.path().join("test.sqlite3")).unwrap());
        let mgr = DownloadManager::with_db(db, dir.path().join("torrents")).unwrap();

        let mut req = AddDownloadRequest::new_url(format!("http://{addr}/test.bin"));
        req.save_dir = Some(dir.path().to_string_lossy().to_string());
        req.connections = Some(4);
        req.sha256_expected = Some(expected_sha.clone());
        let item = mgr.add_download(req).unwrap();

        // Wait up to 10s for multi-segment download to complete
        let mut finished = false;
        for _ in 0..100 {
            if let Some(cur) = mgr.get_download(&item.id) {
                if cur.status == DownloadStatus::Completed {
                    assert_eq!(cur.downloaded_bytes, payload.len() as u64);
                    assert_eq!(cur.sha256_actual.as_deref(), Some(expected_sha.as_str()));
                    assert!(cur.resumable);
                    let disk = std::fs::read(&cur.final_path).unwrap();
                    assert_eq!(disk.len(), payload.len());
                    assert_eq!(disk, *payload);
                    finished = true;
                    break;
                }
                if cur.status == DownloadStatus::Error {
                    panic!("Download failed: {:?}", cur.error_message);
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(finished, "Multi-segment download did not finish in time");
    }

    #[tokio::test]
    async fn test_sqlite_crash_recovery_and_ipc_health() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("recover.sqlite3");
        {
            let db = Database::open(&db_path).unwrap();
            let mut req = AddDownloadRequest::new_url("https://example.com/archive.tar.xz");
            req.save_dir = Some(dir.path().to_string_lossy().to_string());
            req.start_immediately = false;
            let mgr = DownloadManager::with_db(Arc::new(db), dir.path().join("t")).unwrap();
            let mut item = mgr.add_download(req).unwrap();
            item.status = DownloadStatus::Downloading;
            item.downloaded_bytes = 512_000;
            item.total_bytes = Some(1_024_000);
            Database::open(&db_path).unwrap().upsert_download(&item).unwrap();
        }

        // Reopen database as if recovering after a sudden crash
        let db2 = Arc::new(Database::open(&db_path).unwrap());
        let mgr2 = DownloadManager::with_db(db2, dir.path().join("t2")).unwrap();
        let items = mgr2.list_downloads();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].status, DownloadStatus::Paused);
        assert_eq!(items[0].downloaded_bytes, 512_000);

        // Test IPC server health & origin rejection
        let bound = spawn_ipc_server(mgr2.clone(), 0).await.unwrap();
        let client = reqwest::Client::new();
        let ok_resp = client
            .get(format!("http://{bound}/api/v1/health"))
            .header("Origin", "moz-extension://test-ext-id")
            .header("X-Sadeem-DL", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        let body: serde_json::Value = ok_resp.json().await.unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["total_count"], 1);

        let blocked = client
            .get(format!("http://{bound}/api/v1/health"))
            .header("Origin", "https://malicious.site")
            .header("X-Sadeem-DL", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(blocked.status(), StatusCode::FORBIDDEN);
    }

    #[test]
    fn test_add_and_resume_from_non_tokio_ui_thread_does_not_panic() {
        // Reproduces the GTK main-thread crash: a Tokio Runtime exists in the process,
        // DownloadManager is created while entered (or with runtime context), and UI buttons
        // invoke add_download / resume_download from an OS thread without a Tokio EnterGuard.
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempdir().unwrap();
        let db = Arc::new(Database::open(&dir.path().join("ui_thread.sqlite3")).unwrap());
        let mgr = {
            let _guard = rt.enter();
            DownloadManager::with_db(db, dir.path().join("torrents")).unwrap()
        };

        // Call from a plain OS thread (NOT inside Tokio), matching GTK button callbacks
        let mgr_ui = mgr.clone();
        let save_dir = dir.path().to_string_lossy().to_string();
        let handle = std::thread::spawn(move || {
            let mut req = AddDownloadRequest::new_url("http://127.0.0.1:9/nonexistent.bin");
            req.save_dir = Some(save_dir);
            req.start_immediately = true;
            let item = mgr_ui.add_download(req).unwrap();
            mgr_ui.pause_download(&item.id);
            mgr_ui.resume_download(&item.id);
            mgr_ui.pause_download(&item.id);
            item.id
        });

        let id = handle
            .join()
            .expect("UI thread panicked while starting/resuming download (missing Tokio runtime handle)");
        assert!(mgr.get_download(&id).is_some());
    }
}
