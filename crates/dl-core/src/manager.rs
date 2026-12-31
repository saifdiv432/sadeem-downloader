use crate::db::Database;
use crate::http_engine::{compute_sha256, run_http_download, HttpDownloadParams};
use crate::media_engine::{run_media_download, MediaDownloadParams};
use crate::model::{
    infer_download_kind, infer_filename_from_url, unique_output_path, AddDownloadRequest,
    AppSettings, Category, DownloadItem, DownloadKind, DownloadStatus, MediaProbeResult,
    PostDownloadAction, TorrentProbeResult,
};
use crate::torrent_engine::TorrentEngine;
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::broadcast;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum ManagerEvent {
    Changed,
    Completed { id: String, filename: String, final_path: String },
    OpenAddDialog(AddDownloadRequest),
    FocusWindow,
}

struct ActiveTask {
    cancel_flag: Arc<AtomicBool>,
    speed_limit_bps: Arc<AtomicU64>,
    rqbit_id: Option<usize>,
}

pub struct DownloadManager {
    db: Arc<Database>,
    items: Arc<RwLock<HashMap<String, DownloadItem>>>,
    settings: Arc<RwLock<AppSettings>>,
    global_speed_limit: Arc<AtomicU64>,
    active_tasks: Arc<RwLock<HashMap<String, ActiveTask>>>,
    torrent_engine: Arc<TorrentEngine>,
    events_tx: broadcast::Sender<ManagerEvent>,
    last_extension_ping_epoch: Arc<AtomicU64>,
    rt_handle: Option<tokio::runtime::Handle>,
}

impl DownloadManager {
    pub fn open_default() -> Result<Arc<Self>> {
        let db = Arc::new(Database::open_default()?);
        let state_dir = dirs::data_local_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("sadeem-downloader")
            .join("torrents-state");
        Self::with_db(db, state_dir)
    }

    pub fn with_db(db: Arc<Database>, torrent_state_dir: PathBuf) -> Result<Arc<Self>> {
        let settings = db.load_settings()?;
        let global_speed_limit = Arc::new(AtomicU64::new(settings.global_speed_limit_bps));
        let loaded = db.load_all_downloads()?;
        let mut map = HashMap::new();
        for item in loaded {
            map.insert(item.id.clone(), item);
        }
        let (events_tx, _) = broadcast::channel(256);

        Ok(Arc::new(Self {
            db,
            items: Arc::new(RwLock::new(map)),
            settings: Arc::new(RwLock::new(settings)),
            global_speed_limit,
            active_tasks: Arc::new(RwLock::new(HashMap::new())),
            torrent_engine: Arc::new(TorrentEngine::new(torrent_state_dir)),
            events_tx,
            last_extension_ping_epoch: Arc::new(AtomicU64::new(0)),
            rt_handle: tokio::runtime::Handle::try_current().ok(),
        }))
    }

    fn spawn_task<F>(&self, fut: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        if let Some(ref handle) = self.rt_handle {
            handle.spawn(fut);
        } else {
            tokio::spawn(fut);
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ManagerEvent> {
        self.events_tx.subscribe()
    }

    pub fn notify_focus(&self) {
        let _ = self.events_tx.send(ManagerEvent::FocusWindow);
    }

    pub fn notify_open_add_dialog(&self, req: AddDownloadRequest) {
        let _ = self.events_tx.send(ManagerEvent::OpenAddDialog(req));
    }

    pub fn record_extension_ping(&self) {
        let now = Utc::now().timestamp().max(0) as u64;
        self.last_extension_ping_epoch.store(now, Ordering::Relaxed);
    }

    pub fn is_extension_connected(&self) -> bool {
        let last = self.last_extension_ping_epoch.load(Ordering::Relaxed);
        if last == 0 {
            return false;
        }
        let now = Utc::now().timestamp().max(0) as u64;
        now.saturating_sub(last) <= 120
    }

    pub fn settings(&self) -> AppSettings {
        self.settings.read().unwrap().clone()
    }

    pub fn update_settings(&self, new_settings: AppSettings) -> Result<()> {
        self.global_speed_limit
            .store(new_settings.global_speed_limit_bps, Ordering::Relaxed);
        self.db.save_settings(&new_settings)?;
        *self.settings.write().unwrap() = new_settings;
        let _ = self.events_tx.send(ManagerEvent::Changed);
        Ok(())
    }

    pub fn list_downloads(&self) -> Vec<DownloadItem> {
        let mut list: Vec<DownloadItem> = self.items.read().unwrap().values().cloned().collect();
        list.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        list
    }

    pub fn get_download(&self, id: &str) -> Option<DownloadItem> {
        self.items.read().unwrap().get(id).cloned()
    }

    pub fn active_count(&self) -> usize {
        self.items
            .read()
            .unwrap()
            .values()
            .filter(|i| i.status.is_active())
            .count()
    }

    pub fn total_speed_bps(&self) -> (u64, u64) {
        let items = self.items.read().unwrap();
        let dl: u64 = items.values().map(|i| i.speed_bps).sum();
        let ul: u64 = items
            .values()
            .filter_map(|i| i.torrent_info.as_ref().map(|t| t.upload_speed_bps))
            .sum();
        (dl, ul)
    }

    pub async fn probe_media(&self, url: &str, headers: &crate::model::HttpRequestHeaders) -> Result<MediaProbeResult> {
        let proxy = self.settings().proxy_url;
        crate::media_engine::probe_media(url, headers, &proxy).await
    }

    pub async fn probe_torrent(&self, source: &str) -> Result<TorrentProbeResult> {
        let dir = PathBuf::from(self.settings().default_save_dir);
        self.torrent_engine.probe_torrent(source, &dir).await
    }

    pub fn add_download(self: &Arc<Self>, req: AddDownloadRequest) -> Result<DownloadItem> {
        let settings = self.settings();
        let kind = req.kind.unwrap_or_else(|| {
            infer_download_kind(
                &req.url,
                req.media_audio_only || req.media_format_id.is_some(),
            )
        });
        let save_dir = req
            .save_dir
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| settings.default_save_dir.clone());
        let filename = req
            .filename
            .filter(|s| !s.trim().is_empty())
            .or_else(|| req.media_title.clone())
            .unwrap_or_else(|| infer_filename_from_url(&req.url));

        let final_path = if kind == DownloadKind::Torrent {
            PathBuf::from(&save_dir).join(&filename)
        } else {
            unique_output_path(&save_dir, &filename)
        };
        let actual_filename = final_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&filename)
            .to_string();

        let category = if req.media_audio_only {
            Category::Audio
        } else {
            Category::from_filename_and_kind(&actual_filename, kind)
        };

        let item = DownloadItem {
            id: Uuid::new_v4().to_string(),
            kind,
            url: req.url.trim().to_string(),
            filename: actual_filename,
            save_dir,
            final_path: final_path.to_string_lossy().to_string(),
            category,
            status: if req.start_immediately {
                DownloadStatus::Queued
            } else {
                DownloadStatus::Paused
            },
            total_bytes: None,
            downloaded_bytes: 0,
            speed_bps: 0,
            eta_secs: None,
            resumable: kind != DownloadKind::Http,
            etag: None,
            last_modified: None,
            connections: req.connections.unwrap_or(settings.default_connections).clamp(1, 32),
            segments: Vec::new(),
            headers: req.headers,
            media_format_id: req.media_format_id,
            media_audio_only: req.media_audio_only,
            media_audio_format: req.media_audio_format,
            media_audio_bitrate: req.media_audio_bitrate,
            media_title: req.media_title,
            torrent_info: None,
            selected_file_indices: req.selected_file_indices,
            speed_limit_bps: 0,
            retry_count: 0,
            error_message: None,
            sha256_expected: req.sha256_expected,
            sha256_actual: None,
            created_at: Utc::now(),
            completed_at: None,
            speed_history: Vec::new(),
        };

        self.db.upsert_download(&item)?;
        self.items.write().unwrap().insert(item.id.clone(), item.clone());
        let _ = self.events_tx.send(ManagerEvent::Changed);

        if req.start_immediately {
            self.schedule_queue();
        }

        Ok(item)
    }

    pub fn schedule_queue(self: &Arc<Self>) {
        let max_conc = self.settings().max_concurrent_downloads.max(1) as usize;
        let running = self
            .items
            .read()
            .unwrap()
            .values()
            .filter(|i| {
                matches!(
                    i.status,
                    DownloadStatus::Probing | DownloadStatus::Downloading | DownloadStatus::Merging
                )
            })
            .count();

        if running >= max_conc {
            return;
        }
        let slots = max_conc - running;

        let queued_ids: Vec<String> = {
            let mut list: Vec<DownloadItem> = self
                .items
                .read()
                .unwrap()
                .values()
                .filter(|i| i.status == DownloadStatus::Queued)
                .cloned()
                .collect();
            list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
            list.into_iter().take(slots).map(|i| i.id).collect()
        };

        for id in queued_ids {
            self.start_download_now(&id);
        }
    }

    pub fn resume_download(self: &Arc<Self>, id: &str) {
        {
            let mut items = self.items.write().unwrap();
            if let Some(item) = items.get_mut(id) {
                if item.status == DownloadStatus::Completed {
                    return;
                }
                item.status = DownloadStatus::Queued;
                item.error_message = None;
                let _ = self.db.upsert_download(item);
            }
        }
        let _ = self.events_tx.send(ManagerEvent::Changed);
        self.schedule_queue();
    }

    pub fn pause_download(self: &Arc<Self>, id: &str) {
        let rqbit_id = {
            let tasks = self.active_tasks.read().unwrap();
            if let Some(t) = tasks.get(id) {
                t.cancel_flag.store(true, Ordering::Relaxed);
                t.rqbit_id
            } else {
                None
            }
        };

        if let Some(rid) = rqbit_id {
            let engine = self.torrent_engine.clone();
            self.spawn_task(async move {
                let _ = engine.pause_torrent(rid).await;
            });
        }

        {
            let mut items = self.items.write().unwrap();
            if let Some(item) = items.get_mut(id) {
                if item.status != DownloadStatus::Completed {
                    item.status = DownloadStatus::Paused;
                    item.speed_bps = 0;
                    item.eta_secs = None;
                    for s in &mut item.segments {
                        s.active = false;
                    }
                    let _ = self.db.upsert_download(item);
                }
            }
        }
        let _ = self.events_tx.send(ManagerEvent::Changed);
        self.schedule_queue();
    }

    pub fn pause_all(self: &Arc<Self>) {
        let ids: Vec<String> = self
            .items
            .read()
            .unwrap()
            .values()
            .filter(|i| i.status.is_active() || i.status == DownloadStatus::Queued)
            .map(|i| i.id.clone())
            .collect();
        for id in ids {
            self.pause_download(&id);
        }
    }

    pub fn resume_all(self: &Arc<Self>) {
        let ids: Vec<String> = self
            .items
            .read()
            .unwrap()
            .values()
            .filter(|i| matches!(i.status, DownloadStatus::Paused | DownloadStatus::Error))
            .map(|i| i.id.clone())
            .collect();
        for id in ids {
            self.resume_download(&id);
        }
    }

    /// Refreshes an expired signed URL while keeping downloaded .sadeempart bytes intact (IDM-style).
    pub fn refresh_download_url(self: &Arc<Self>, id: &str, new_url: String) -> Result<()> {
        let trimmed = new_url.trim().to_string();
        if trimmed.is_empty() {
            return Err(anyhow!("URL cannot be empty"));
        }
        self.pause_download(id);
        {
            let mut items = self.items.write().unwrap();
            let item = items
                .get_mut(id)
                .ok_or_else(|| anyhow!("Download not found"))?;
            item.url = trimmed;
            item.error_message = None;
            item.etag = None; // Allow resuming against refreshed mirror/token
            let _ = self.db.upsert_download(item);
        }
        let _ = self.events_tx.send(ManagerEvent::Changed);
        self.resume_download(id);
        Ok(())
    }

    pub fn set_item_speed_limit(&self, id: &str, limit_bps: u64) {
        if let Some(t) = self.active_tasks.read().unwrap().get(id) {
            t.speed_limit_bps.store(limit_bps, Ordering::Relaxed);
        }
        if let Some(item) = self.items.write().unwrap().get_mut(id) {
            item.speed_limit_bps = limit_bps;
            let _ = self.db.upsert_download(item);
        }
        let _ = self.events_tx.send(ManagerEvent::Changed);
    }

    pub fn remove_download(self: &Arc<Self>, id: &str, delete_files: bool) {
        self.pause_download(id);
        let removed = self.items.write().unwrap().remove(id);
        let rqbit_id = self
            .active_tasks
            .write()
            .unwrap()
            .remove(id)
            .and_then(|t| t.rqbit_id)
            .or_else(|| {
                removed
                    .as_ref()
                    .and_then(|i| i.torrent_info.as_ref().and_then(|t| t.rqbit_id))
            });

        let _ = self.db.delete_download(id);

        if let Some(rid) = rqbit_id {
            let engine = self.torrent_engine.clone();
            self.spawn_task(async move {
                let _ = engine.delete_torrent(rid, delete_files).await;
            });
        }

        if let Some(item) = removed {
            let part = item.part_file_path();
            if part.exists() {
                let _ = std::fs::remove_file(&part);
            }
            if delete_files && item.kind != DownloadKind::Torrent {
                let fp = Path::new(&item.final_path);
                if fp.exists() {
                    let _ = std::fs::remove_file(fp);
                }
            }
        }
        let _ = self.events_tx.send(ManagerEvent::Changed);
        self.schedule_queue();
    }

    pub fn clear_completed(&self) {
        let ids: Vec<String> = self
            .items
            .read()
            .unwrap()
            .values()
            .filter(|i| i.status == DownloadStatus::Completed)
            .map(|i| i.id.clone())
            .collect();
        let mut map = self.items.write().unwrap();
        for id in ids {
            map.remove(&id);
            let _ = self.db.delete_download(&id);
        }
        let _ = self.events_tx.send(ManagerEvent::Changed);
    }

    fn start_download_now(self: &Arc<Self>, id: &str) {
        let Some(item) = self.get_download(id) else {
            return;
        };
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let speed_limit = Arc::new(AtomicU64::new(item.speed_limit_bps));
        self.active_tasks.write().unwrap().insert(
            id.to_string(),
            ActiveTask {
                cancel_flag: cancel_flag.clone(),
                speed_limit_bps: speed_limit.clone(),
                rqbit_id: item.torrent_info.as_ref().and_then(|t| t.rqbit_id),
            },
        );

        {
            let mut map = self.items.write().unwrap();
            if let Some(it) = map.get_mut(id) {
                it.status = DownloadStatus::Probing;
                it.error_message = None;
                let _ = self.db.upsert_download(it);
            }
        }
        let _ = self.events_tx.send(ManagerEvent::Changed);

        let mgr = Arc::clone(self);
        let id_owned = id.to_string();

        match item.kind {
            DownloadKind::Http => {
                self.spawn_task(async move {
                    mgr.run_http_task(id_owned, item, cancel_flag, speed_limit)
                        .await;
                });
            }
            DownloadKind::Media => {
                self.spawn_task(async move {
                    mgr.run_media_task(id_owned, item, cancel_flag).await;
                });
            }
            DownloadKind::Torrent => {
                self.spawn_task(async move {
                    mgr.run_torrent_task(id_owned, item, cancel_flag).await;
                });
            }
        }
    }

    async fn run_http_task(
        self: Arc<Self>,
        id: String,
        item: DownloadItem,
        cancel_flag: Arc<AtomicBool>,
        speed_limit: Arc<AtomicU64>,
    ) {
        let settings = self.settings();
        let params = HttpDownloadParams {
            url: item.url.clone(),
            part_path: item.part_file_path(),
            final_path: PathBuf::from(&item.final_path),
            headers: item.headers.clone(),
            connections: item.connections,
            existing_segments: item.segments.clone(),
            existing_total_bytes: item.total_bytes,
            existing_etag: item.etag.clone(),
            proxy_url: settings.proxy_url.clone(),
            max_retries: settings.auto_retry_count,
            speed_limit_bps: speed_limit,
            global_speed_limit_bps: self.global_speed_limit.clone(),
            cancel_flag: cancel_flag.clone(),
        };

        let mgr_cb = Arc::clone(&self);
        let id_cb = id.clone();
        let last_db_save = Arc::new(std::sync::Mutex::new(std::time::Instant::now()));

        let res = run_http_download(params, move |snap| {
            let mut should_save = false;
            {
                let mut map = mgr_cb.items.write().unwrap();
                if let Some(it) = map.get_mut(&id_cb) {
                    if it.status != DownloadStatus::Paused {
                        it.status = DownloadStatus::Downloading;
                    }
                    it.downloaded_bytes = snap.downloaded_bytes;
                    it.total_bytes = snap.total_bytes;
                    it.speed_bps = snap.speed_bps;
                    it.eta_secs = snap.eta_secs;
                    it.segments = snap.segments;
                    it.resumable = snap.resumable;
                    if snap.etag.is_some() {
                        it.etag = snap.etag;
                    }
                    if snap.last_modified.is_some() {
                        it.last_modified = snap.last_modified;
                    }
                    it.speed_history.push(snap.speed_bps);
                    if it.speed_history.len() > 60 {
                        it.speed_history.remove(0);
                    }

                    let mut last = last_db_save.lock().unwrap();
                    if last.elapsed() >= std::time::Duration::from_millis(600) {
                        *last = std::time::Instant::now();
                        should_save = true;
                    }
                    if should_save {
                        let _ = mgr_cb.db.upsert_download(it);
                    }
                }
            }
            let _ = mgr_cb.events_tx.send(ManagerEvent::Changed);
        })
        .await;

        self.active_tasks.write().unwrap().remove(&id);

        if cancel_flag.load(Ordering::Relaxed) {
            self.schedule_queue();
            return;
        }

        match res {
            Ok(_) => {
                // Verify optional SHA-256 checksum
                let mut hash_err = None;
                let mut actual_hash = None;
                if let Some(expected) = item.sha256_expected.as_ref().filter(|s| !s.trim().is_empty()) {
                    let fp = PathBuf::from(&item.final_path);
                    if let Ok(computed) = tokio::task::spawn_blocking(move || compute_sha256(&fp)).await.unwrap_or_else(|e| Err(anyhow!("{e}"))) {
                        if !computed.eq_ignore_ascii_case(expected.trim()) {
                            hash_err = Some(format!(
                                "SHA-256 mismatch (expected {}, got {})",
                                expected.trim(),
                                computed
                            ));
                        }
                        actual_hash = Some(computed);
                    }
                }
                self.finish_item(&id, actual_hash, hash_err, None);
            }
            Err(err) => {
                self.fail_item(&id, err.to_string());
            }
        }
    }

    async fn run_media_task(
        self: Arc<Self>,
        id: String,
        item: DownloadItem,
        cancel_flag: Arc<AtomicBool>,
    ) {
        let settings = self.settings();
        let limit = match (item.speed_limit_bps, settings.global_speed_limit_bps) {
            (0, g) => g,
            (i, 0) => i,
            (i, g) => i.min(g),
        };
        let params = MediaDownloadParams {
            url: item.url.clone(),
            save_dir: PathBuf::from(&item.save_dir),
            preferred_filename: item.media_title.clone(),
            format_id: item.media_format_id.clone(),
            audio_only: item.media_audio_only,
            audio_format: item.media_audio_format.clone(),
            audio_bitrate_kbps: item.media_audio_bitrate,
            headers: item.headers.clone(),
            proxy_url: settings.proxy_url.clone(),
            speed_limit_bps: limit,
            cancel_flag: cancel_flag.clone(),
        };

        let mgr_cb = Arc::clone(&self);
        let id_cb = id.clone();

        let res = run_media_download(params, move |prog| {
            {
                let mut map = mgr_cb.items.write().unwrap();
                if let Some(it) = map.get_mut(&id_cb) {
                    if it.status != DownloadStatus::Paused {
                        it.status = if prog.merging {
                            DownloadStatus::Merging
                        } else {
                            DownloadStatus::Downloading
                        };
                    }
                    it.downloaded_bytes = prog.downloaded_bytes;
                    if prog.total_bytes.is_some() {
                        it.total_bytes = prog.total_bytes;
                    }
                    it.speed_bps = prog.speed_bps;
                    it.eta_secs = prog.eta_secs;
                    it.speed_history.push(prog.speed_bps);
                    if it.speed_history.len() > 60 {
                        it.speed_history.remove(0);
                    }
                    let _ = mgr_cb.db.upsert_download(it);
                }
            }
            let _ = mgr_cb.events_tx.send(ManagerEvent::Changed);
        })
        .await;

        self.active_tasks.write().unwrap().remove(&id);

        if cancel_flag.load(Ordering::Relaxed) {
            self.schedule_queue();
            return;
        }

        match res {
            Ok(prog) => {
                self.finish_item(&id, None, None, prog.final_path);
            }
            Err(err) => {
                self.fail_item(&id, err.to_string());
            }
        }
    }

    async fn run_torrent_task(
        self: Arc<Self>,
        id: String,
        item: DownloadItem,
        cancel_flag: Arc<AtomicBool>,
    ) {
        let settings = self.settings();
        let dl_limit = match (item.speed_limit_bps, settings.global_speed_limit_bps) {
            (0, g) => g,
            (i, 0) => i,
            (i, g) => i.min(g),
        };
        let ul_limit = settings.torrent_upload_limit_bps;
        let out_dir = PathBuf::from(&item.save_dir);

        let started = self
            .torrent_engine
            .start_or_resume_torrent(
                &item.url,
                &out_dir,
                item.selected_file_indices.clone(),
                dl_limit,
                ul_limit,
            )
            .await;

        let (rqbit_id, handle) = match started {
            Ok(v) => v,
            Err(err) => {
                self.active_tasks.write().unwrap().remove(&id);
                self.fail_item(&id, err.to_string());
                return;
            }
        };

        if let Some(t) = self.active_tasks.write().unwrap().get_mut(&id) {
            t.rqbit_id = Some(rqbit_id);
        }

        let sequential = settings.torrent_sequential_default;
        let mut notified_done = false;

        loop {
            if cancel_flag.load(Ordering::Relaxed) {
                let _ = self.torrent_engine.pause_torrent(rqbit_id).await;
                break;
            }

            let (downloaded, total, dl_bps, eta_secs, finished, paused, live_info) =
                TorrentEngine::snapshot_handle(rqbit_id, &handle, sequential);

            let ratio_limit = self.settings().torrent_seed_ratio_limit;
            let name_opt = handle.name();
            let should_stop_seeding = finished && (ratio_limit <= 0.0 || live_info.ratio >= ratio_limit);

            {
                let mut map = self.items.write().unwrap();
                if let Some(it) = map.get_mut(&id) {
                    if let Some(ref n) = name_opt {
                        if !n.is_empty() {
                            it.filename = n.clone();
                            it.final_path = PathBuf::from(&it.save_dir)
                                .join(n)
                                .to_string_lossy()
                                .to_string();
                        }
                    }
                    it.downloaded_bytes = downloaded;
                    if total > 0 {
                        it.total_bytes = Some(total);
                    }
                    it.speed_bps = dl_bps;
                    it.eta_secs = eta_secs;
                    it.resumable = true;
                    it.torrent_info = Some(live_info.clone());
                    it.speed_history.push(dl_bps);
                    if it.speed_history.len() > 60 {
                        it.speed_history.remove(0);
                    }

                    if should_stop_seeding {
                        it.status = DownloadStatus::Completed;
                        it.speed_bps = 0;
                        it.eta_secs = Some(0);
                        if it.completed_at.is_none() {
                            it.completed_at = Some(Utc::now());
                        }
                    } else if finished {
                        it.status = DownloadStatus::Seeding;
                        if it.completed_at.is_none() {
                            it.completed_at = Some(Utc::now());
                        }
                    } else if paused {
                        it.status = DownloadStatus::Paused;
                    } else {
                        it.status = DownloadStatus::Downloading;
                    }
                    let _ = self.db.upsert_download(it);
                }
            }
            let _ = self.events_tx.send(ManagerEvent::Changed);

            if finished && !notified_done {
                notified_done = true;
                if let Some(it) = self.get_download(&id) {
                    let _ = self.events_tx.send(ManagerEvent::Completed {
                        id: it.id,
                        filename: it.filename,
                        final_path: it.final_path,
                    });
                }
                self.schedule_queue();
            }

            if should_stop_seeding {
                let _ = self.torrent_engine.pause_torrent(rqbit_id).await;
                break;
            }

            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }

        self.active_tasks.write().unwrap().remove(&id);
        self.schedule_queue();
    }

    fn finish_item(
        self: &Arc<Self>,
        id: &str,
        sha256_actual: Option<String>,
        hash_error: Option<String>,
        override_final_path: Option<String>,
    ) {
        let mut completed_event = None;
        {
            let mut map = self.items.write().unwrap();
            if let Some(it) = map.get_mut(id) {
                if let Some(path) = override_final_path {
                    if let Some(name) = Path::new(&path).file_name().and_then(|s| s.to_str()) {
                        it.filename = name.to_string();
                    }
                    it.final_path = path;
                    it.category = if it.media_audio_only {
                        Category::Audio
                    } else {
                        Category::from_filename_and_kind(&it.filename, it.kind)
                    };
                }
                it.sha256_actual = sha256_actual;
                it.speed_bps = 0;
                it.eta_secs = Some(0);
                for s in &mut it.segments {
                    s.active = false;
                }
                if let Some(err) = hash_error {
                    it.status = DownloadStatus::Error;
                    it.error_message = Some(err);
                } else {
                    it.status = DownloadStatus::Completed;
                    it.completed_at = Some(Utc::now());
                    if let Some(tot) = it.total_bytes {
                        it.downloaded_bytes = tot;
                    }
                    completed_event = Some(ManagerEvent::Completed {
                        id: it.id.clone(),
                        filename: it.filename.clone(),
                        final_path: it.final_path.clone(),
                    });
                }
                let _ = self.db.upsert_download(it);
            }
        }
        if let Some(ev) = completed_event {
            let _ = self.events_tx.send(ev);
            self.maybe_run_post_action();
        }
        let _ = self.events_tx.send(ManagerEvent::Changed);
        self.schedule_queue();
    }

    fn fail_item(self: &Arc<Self>, id: &str, error_message: String) {
        {
            let mut map = self.items.write().unwrap();
            if let Some(it) = map.get_mut(id) {
                it.status = DownloadStatus::Error;
                it.speed_bps = 0;
                it.eta_secs = None;
                it.error_message = Some(error_message);
                for s in &mut it.segments {
                    s.active = false;
                }
                let _ = self.db.upsert_download(it);
            }
        }
        let _ = self.events_tx.send(ManagerEvent::Changed);
        self.schedule_queue();
    }

    fn maybe_run_post_action(&self) {
        let remaining_active = self
            .items
            .read()
            .unwrap()
            .values()
            .any(|i| i.status.is_active() || i.status == DownloadStatus::Queued);
        if remaining_active {
            return;
        }
        match self.settings().post_action {
            PostDownloadAction::Sleep => {
                let _ = std::process::Command::new("systemctl").arg("suspend").spawn();
            }
            PostDownloadAction::Shutdown => {
                let _ = std::process::Command::new("systemctl").arg("poweroff").spawn();
            }
            PostDownloadAction::Notify | PostDownloadAction::None => {}
        }
    }
}
