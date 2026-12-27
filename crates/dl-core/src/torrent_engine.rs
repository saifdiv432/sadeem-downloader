use crate::model::{TorrentFileInfo, TorrentLiveInfo, TorrentProbeResult};
use anyhow::{anyhow, Context, Result};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session, SessionOptions,
    SessionPersistenceConfig, TorrentStatsState,
};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;

pub struct TorrentEngine {
    session: Mutex<Option<Arc<Session>>>,
    state_dir: PathBuf,
}

impl TorrentEngine {
    pub fn new(state_dir: PathBuf) -> Self {
        Self {
            session: Mutex::new(None),
            state_dir,
        }
    }

    async fn get_or_init_session(&self, default_output_dir: &Path) -> Result<Arc<Session>> {
        let mut guard = self.session.lock().await;
        if let Some(ref s) = *guard {
            return Ok(s.clone());
        }

        std::fs::create_dir_all(&self.state_dir)?;
        std::fs::create_dir_all(default_output_dir)?;

        let mut opts = SessionOptions::default();
        opts.persistence = Some(SessionPersistenceConfig::Json {
            folder: Some(self.state_dir.clone()),
        });
        opts.fastresume = true;

        let session = Session::new_with_opts(default_output_dir.to_path_buf(), opts)
            .await
            .context("failed to initialize librqbit BitTorrent session")?;
        *guard = Some(session.clone());
        Ok(session)
    }

    fn source_to_add_torrent(source: &str) -> Result<AddTorrent<'static>> {
        let trimmed = source.trim();
        if trimmed.to_ascii_lowercase().starts_with("magnet:")
            || trimmed.to_ascii_lowercase().starts_with("http://")
            || trimmed.to_ascii_lowercase().starts_with("https://")
        {
            Ok(AddTorrent::from_url(trimmed.to_string()))
        } else {
            let p = Path::new(trimmed);
            if p.exists() {
                let bytes = std::fs::read(p)
                    .with_context(|| format!("failed to read torrent file {}", p.display()))?;
                Ok(AddTorrent::from_bytes(bytes))
            } else {
                Err(anyhow!("Torrent source not found: {trimmed}"))
            }
        }
    }

    pub async fn probe_torrent(
        &self,
        source: &str,
        default_output_dir: &Path,
    ) -> Result<TorrentProbeResult> {
        let session = self.get_or_init_session(default_output_dir).await?;
        let add = Self::source_to_add_torrent(source)?;
        let opts = AddTorrentOptions {
            list_only: true,
            ..Default::default()
        };
        let resp = session
            .add_torrent(add, Some(opts))
            .await
            .context("failed to probe torrent metadata")?;

        match resp {
            AddTorrentResponse::ListOnly(list_resp) => {
                let info_hash = list_resp.info_hash.as_string();
                let name = list_resp
                    .info
                    .name()
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| format!("torrent_{}", &info_hash[..8.min(info_hash.len())]));

                let mut files = Vec::new();
                let mut total_bytes: u64 = 0;
                for (idx, details) in list_resp.info.iter_file_details().enumerate() {
                    let fname = details.filename.to_string();
                    total_bytes += details.len;
                    files.push(TorrentFileInfo {
                        index: idx,
                        name: fname,
                        length: details.len,
                        downloaded: 0,
                        selected: true,
                    });
                }
                Ok(TorrentProbeResult {
                    name,
                    info_hash,
                    total_bytes,
                    files,
                })
            }
            AddTorrentResponse::Added(_, handle) | AddTorrentResponse::AlreadyManaged(_, handle) => {
                Ok(Self::probe_from_handle(&handle))
            }
        }
    }

    fn probe_from_handle(handle: &Arc<ManagedTorrent>) -> TorrentProbeResult {
        let info_hash = handle.info_hash().as_string();
        let name = handle
            .name()
            .unwrap_or_else(|| format!("torrent_{}", &info_hash[..8.min(info_hash.len())]));
        let mut files = Vec::new();
        let mut total_bytes = 0u64;
        let _ = handle.with_metadata(|meta| {
            for (idx, details) in meta.file_infos.iter().enumerate() {
                total_bytes += details.len;
                files.push(TorrentFileInfo {
                    index: idx,
                    name: details.relative_filename.to_string_lossy().to_string(),
                    length: details.len,
                    downloaded: 0,
                    selected: true,
                });
            }
        });
        TorrentProbeResult {
            name,
            info_hash,
            total_bytes,
            files,
        }
    }

    pub async fn start_or_resume_torrent(
        &self,
        source: &str,
        output_dir: &Path,
        selected_files: Option<Vec<usize>>,
        download_limit_bps: u64,
        upload_limit_bps: u64,
    ) -> Result<(usize, Arc<ManagedTorrent>)> {
        let session = self.get_or_init_session(output_dir).await?;
        let add = Self::source_to_add_torrent(source)?;

        let mut opts = AddTorrentOptions {
            overwrite: true,
            output_folder: Some(output_dir.to_string_lossy().to_string()),
            only_files: selected_files,
            paused: false,
            ..Default::default()
        };
        if download_limit_bps > 0 {
            opts.ratelimits.download_bps =
                NonZeroU32::new(download_limit_bps.min(u32::MAX as u64) as u32);
        }
        if upload_limit_bps > 0 {
            opts.ratelimits.upload_bps =
                NonZeroU32::new(upload_limit_bps.min(u32::MAX as u64) as u32);
        }

        let resp = session
            .add_torrent(add, Some(opts))
            .await
            .context("failed to add torrent to librqbit")?;

        let (id, handle) = match resp {
            AddTorrentResponse::Added(id, h) => (id, h),
            AddTorrentResponse::AlreadyManaged(id, h) => {
                let _ = session.unpause(&h).await;
                (id, h)
            }
            AddTorrentResponse::ListOnly(_) => {
                return Err(anyhow!("Unexpected list-only response when starting torrent"));
            }
        };
        Ok((id, handle))
    }

    pub async fn pause_torrent(&self, rqbit_id: usize) -> Result<()> {
        let guard = self.session.lock().await;
        if let Some(ref session) = *guard {
            if let Some(handle) = session.get(rqbit_id.into()) {
                session.pause(&handle).await?;
            }
        }
        Ok(())
    }

    pub async fn unpause_torrent(&self, rqbit_id: usize) -> Result<()> {
        let guard = self.session.lock().await;
        if let Some(ref session) = *guard {
            if let Some(handle) = session.get(rqbit_id.into()) {
                session.unpause(&handle).await?;
            }
        }
        Ok(())
    }

    pub async fn delete_torrent(&self, rqbit_id: usize, delete_files: bool) -> Result<()> {
        let guard = self.session.lock().await;
        if let Some(ref session) = *guard {
            let _ = session.delete(rqbit_id.into(), delete_files).await;
        }
        Ok(())
    }

    pub async fn update_selected_files(
        &self,
        rqbit_id: usize,
        selected: std::collections::HashSet<usize>,
    ) -> Result<()> {
        let guard = self.session.lock().await;
        if let Some(ref session) = *guard {
            if let Some(handle) = session.get(rqbit_id.into()) {
                session.update_only_files(&handle, &selected).await?;
            }
        }
        Ok(())
    }

    pub fn snapshot_handle(
        rqbit_id: usize,
        handle: &Arc<ManagedTorrent>,
        sequential: bool,
    ) -> (u64, u64, u64, Option<u64>, bool, bool, TorrentLiveInfo) {
        let stats = handle.stats();
        let downloaded = stats.progress_bytes;
        let total = stats.total_bytes;
        let finished = stats.finished;
        let paused = matches!(stats.state, TorrentStatsState::Paused);

        let (dl_bps, ul_bps, seeders, leechers, eta_secs) = if let Some(ref live) = stats.live {
            let dl = (live.download_speed.mbps * 1_000_000.0 / 8.0).max(0.0).round() as u64;
            let ul = (live.upload_speed.mbps * 1_000_000.0 / 8.0).max(0.0).round() as u64;
            let live_peers = live.snapshot.peer_stats.live as u32;
            let queued_peers = live.snapshot.peer_stats.queued as u32;
            let eta = if dl > 0 && total > downloaded {
                Some((total - downloaded) / dl)
            } else {
                None
            };
            (dl, ul, live_peers, queued_peers, eta)
        } else {
            (0, 0, 0, 0, None)
        };

        let uploaded = stats.uploaded_bytes;
        let ratio = if downloaded > 0 {
            uploaded as f64 / downloaded as f64
        } else {
            0.0
        };

        let mut files = Vec::new();
        let file_prog = &stats.file_progress;
        let _ = handle.with_metadata(|meta| {
            for (idx, details) in meta.file_infos.iter().enumerate() {
                files.push(TorrentFileInfo {
                    index: idx,
                    name: details.relative_filename.to_string_lossy().to_string(),
                    length: details.len,
                    downloaded: file_prog.get(idx).copied().unwrap_or(0),
                    selected: true,
                });
            }
        });

        let trackers: Vec<String> = handle
            .shared()
            .trackers
            .iter()
            .map(|u| u.to_string())
            .collect();

        let info = TorrentLiveInfo {
            info_hash: handle.info_hash().as_string(),
            rqbit_id: Some(rqbit_id),
            seeders,
            leechers,
            upload_speed_bps: ul_bps,
            uploaded_bytes: uploaded,
            ratio,
            sequential,
            files,
            trackers,
        };

        (downloaded, total, dl_bps, eta_secs, finished, paused, info)
    }
}
