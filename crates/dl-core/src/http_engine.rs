use crate::model::{
    sanitize_filename, HttpRequestHeaders, SegmentState,
};
use anyhow::{anyhow, Context, Result};
use futures_util::StreamExt;
use md5::{Digest as Md5Digest, Md5};
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT_RANGES, AUTHORIZATION, CONTENT_DISPOSITION,
    CONTENT_LENGTH, CONTENT_RANGE, COOKIE, ETAG, LAST_MODIFIED, RANGE, REFERER, USER_AGENT,
};
use reqwest::Client;
use sha2::Sha256;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

pub const MIN_SEGMENT_BYTES: u64 = 256 * 1024; // 256 KiB
pub const MIN_STEAL_REMAINING_BYTES: u64 = 512 * 1024; // 512 KiB

#[derive(Debug, Clone)]
pub struct HttpProbeResult {
    pub final_url: String,
    pub total_bytes: Option<u64>,
    pub resumable: bool,
    pub filename: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ProgressSnapshot {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub segments: Vec<SegmentState>,
    pub resumable: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

pub fn build_http_client(proxy_url: &str) -> Result<Client> {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(25))
        .pool_max_idle_per_host(32)
        .tcp_keepalive(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::limited(12));

    if !proxy_url.trim().is_empty() {
        let proxy = reqwest::Proxy::all(proxy_url.trim())
            .with_context(|| format!("invalid proxy url: {}", proxy_url.trim()))?;
        builder = builder.proxy(proxy);
    }

    builder.build().context("failed to build reqwest client")
}

pub fn build_header_map(headers: &HttpRequestHeaders) -> HeaderMap {
    let mut map = HeaderMap::new();
    let ua = headers
        .user_agent
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Mozilla/5.0 (X11; Linux x86_64; rv:136.0) Gecko/20100101 Firefox/136.0");
    if let Ok(v) = HeaderValue::from_str(ua) {
        map.insert(USER_AGENT, v);
    }
    if let Some(ref r) = headers.referer {
        if let Ok(v) = HeaderValue::from_str(r.trim()) {
            map.insert(REFERER, v);
        }
    }
    if let Some(ref c) = headers.cookie {
        if let Ok(v) = HeaderValue::from_str(c.trim()) {
            map.insert(COOKIE, v);
        }
    }
    if let Some(ref a) = headers.authorization {
        if let Ok(v) = HeaderValue::from_str(a.trim()) {
            map.insert(AUTHORIZATION, v);
        }
    }
    for (k, v) in &headers.extra {
        if let (Ok(hn), Ok(hv)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            map.insert(hn, hv);
        }
    }
    map
}

pub fn parse_content_disposition_filename(header_val: &str) -> Option<String> {
    // Prefer RFC 5987 filename*=UTF-8''...
    for part in header_val.split(';') {
        let trimmed = part.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("filename*=") {
            let val = trimmed[10..].trim().trim_matches('"');
            let encoded = if let Some(idx) = val.find("''") {
                &val[idx + 2..]
            } else {
                val
            };
            let decoded = percent_encoding::percent_decode_str(encoded)
                .decode_utf8_lossy()
                .to_string();
            let clean = sanitize_filename(&decoded);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    for part in header_val.split(';') {
        let trimmed = part.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("filename=") {
            let val = trimmed[9..].trim().trim_matches('"').trim_matches('\'');
            let clean = sanitize_filename(val);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    None
}

fn parse_content_range_total(header_val: &str) -> Option<u64> {
    // e.g. "bytes 0-0/123456"
    let slash = header_val.rfind('/')?;
    let total_str = header_val[slash + 1..].trim();
    if total_str == "*" {
        return None;
    }
    total_str.parse::<u64>().ok()
}

pub async fn probe_http(
    client: &Client,
    url: &str,
    headers: &HttpRequestHeaders,
) -> Result<HttpProbeResult> {
    let hdrs = build_header_map(headers);

    // 1) Try HEAD first
    let head_res = client.head(url).headers(hdrs.clone()).send().await;
    if let Ok(resp) = head_res {
        if resp.status().is_success() {
            let final_url = resp.url().to_string();
            let resp_headers = resp.headers();
            let total_bytes = resp_headers
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok());
            let accept_ranges = resp_headers
                .get(ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_ascii_lowercase().contains("bytes"))
                .unwrap_or(false);
            let filename = resp_headers
                .get(CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_disposition_filename);
            let etag = resp_headers
                .get(ETAG)
                .and_then(|v| v.to_str().ok())
                .map(String::from);
            let last_modified = resp_headers
                .get(LAST_MODIFIED)
                .and_then(|v| v.to_str().ok())
                .map(String::from);

            // If HEAD gave size and accept-ranges, return right away
            if total_bytes.is_some() && accept_ranges {
                return Ok(HttpProbeResult {
                    final_url,
                    total_bytes,
                    resumable: true,
                    filename,
                    etag,
                    last_modified,
                });
            }
        }
    }

    // 2) Fallback / confirmation: GET Range: bytes=0-0 (handles S3/CDNs that reject HEAD or omit Accept-Ranges)
    let mut range_hdrs = hdrs;
    range_hdrs.insert(RANGE, HeaderValue::from_static("bytes=0-0"));
    let resp = client
        .get(url)
        .headers(range_hdrs)
        .send()
        .await
        .with_context(|| format!("HTTP probe failed for {url}"))?;

    if !resp.status().is_success() && resp.status().as_u16() != 206 {
        return Err(anyhow!("HTTP server returned status {}", resp.status()));
    }

    let final_url = resp.url().to_string();
    let status = resp.status().as_u16();
    let resp_headers = resp.headers();
    let resumable = status == 206
        || resp_headers
            .get(ACCEPT_RANGES)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_ascii_lowercase().contains("bytes"))
            .unwrap_or(false);

    let total_bytes = resp_headers
        .get(CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range_total)
        .or_else(|| {
            resp_headers
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
        });

    let filename = resp_headers
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_disposition_filename);
    let etag = resp_headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let last_modified = resp_headers
        .get(LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(String::from);

    Ok(HttpProbeResult {
        final_url,
        total_bytes,
        resumable,
        filename,
        etag,
        last_modified,
    })
}

pub fn build_initial_segments(total_bytes: u64, requested_connections: u8) -> Vec<SegmentState> {
    if total_bytes == 0 {
        return Vec::new();
    }
    let max_by_size = (total_bytes / MIN_SEGMENT_BYTES).max(1) as u8;
    let count = requested_connections.clamp(1, 32).min(max_by_size).max(1) as u64;
    let chunk = total_bytes / count;
    let mut segs = Vec::with_capacity(count as usize);
    for i in 0..count {
        let start = i * chunk;
        let end = if i == count - 1 {
            total_bytes - 1
        } else {
            (i + 1) * chunk - 1
        };
        segs.push(SegmentState {
            index: i as usize,
            start,
            end,
            downloaded: 0,
            active: false,
        });
    }
    segs
}

/// Dynamic Work-Stealing: splits the largest active segment with >= MIN_STEAL_REMAINING_BYTES
/// in half so idle workers immediately accelerate the tail of the download (like IDM).
pub fn try_steal_segment(segments: &mut Vec<SegmentState>) -> Option<usize> {
    // First pick any incomplete, inactive segment (e.g. after pause/retry)
    if let Some(pos) = segments.iter().position(|s| !s.active && !s.is_complete()) {
        segments[pos].active = true;
        return Some(pos);
    }

    // Otherwise steal half of the active segment with the most remaining bytes
    let (best_idx, best_rem) = segments
        .iter()
        .enumerate()
        .filter(|(_, s)| s.active && !s.is_complete())
        .map(|(i, s)| (i, s.remaining()))
        .max_by_key(|(_, rem)| *rem)?;

    if best_rem < MIN_STEAL_REMAINING_BYTES {
        return None;
    }

    let donor = &mut segments[best_idx];
    let cur = donor.current_offset();
    let split_len = best_rem / 2;
    let old_end = donor.end;
    let new_donor_end = cur + split_len - 1;
    let stolen_start = new_donor_end + 1;
    if stolen_start > old_end {
        return None;
    }
    donor.end = new_donor_end;

    let new_idx = segments.len();
    segments.push(SegmentState {
        index: new_idx,
        start: stolen_start,
        end: old_end,
        downloaded: 0,
        active: true,
    });
    Some(new_idx)
}

#[derive(Debug)]
struct SharedDownloadState {
    segments: Vec<SegmentState>,
    error: Option<String>,
}

pub struct HttpDownloadParams {
    pub url: String,
    pub part_path: std::path::PathBuf,
    pub final_path: std::path::PathBuf,
    pub headers: HttpRequestHeaders,
    pub connections: u8,
    pub existing_segments: Vec<SegmentState>,
    pub existing_total_bytes: Option<u64>,
    pub existing_etag: Option<String>,
    pub proxy_url: String,
    pub max_retries: u8,
    pub speed_limit_bps: Arc<AtomicU64>,
    pub global_speed_limit_bps: Arc<AtomicU64>,
    pub cancel_flag: Arc<AtomicBool>,
}

pub async fn run_http_download<F>(
    params: HttpDownloadParams,
    on_progress: F,
) -> Result<ProgressSnapshot>
where
    F: Fn(ProgressSnapshot) + Send + Sync + 'static,
{
    let client = build_http_client(&params.proxy_url)?;
    let probe = probe_http(&client, &params.url, &params.headers).await?;

    if let Some(parent) = params.part_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let can_resume_existing = probe.resumable
        && !params.existing_segments.is_empty()
        && params.part_path.exists()
        && params.existing_total_bytes == probe.total_bytes
        && (params.existing_etag.is_none()
            || probe.etag.is_none()
            || params.existing_etag == probe.etag);

    // If total size is unknown or server doesn't support ranges -> single stream download
    if !probe.resumable || probe.total_bytes.is_none() || probe.total_bytes == Some(0) {
        return run_single_stream_download(client, params, probe, on_progress).await;
    }

    let total_bytes = probe.total_bytes.unwrap();
    let initial_segments = if can_resume_existing {
        let mut segs = params.existing_segments.clone();
        for s in &mut segs {
            s.active = false;
        }
        segs
    } else {
        build_initial_segments(total_bytes, params.connections)
    };

    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .read(true)
        .open(&params.part_path)
        .with_context(|| format!("failed to open part file {}", params.part_path.display()))?;
    file.set_len(total_bytes)
        .context("failed to pre-allocate part file")?;
    let file = Arc::new(file);

    let already_done: u64 = initial_segments.iter().map(|s| s.downloaded).sum();
    let downloaded_atomic = Arc::new(AtomicU64::new(already_done));
    let shared = Arc::new(Mutex::new(SharedDownloadState {
        segments: initial_segments,
        error: None,
    }));
    let work_notify = Arc::new(Notify::new());
    let on_progress = Arc::new(on_progress);

    // Progress reporter task (fires every 250ms)
    let reporter_done = Arc::new(AtomicBool::new(false));
    let reporter_handle = {
        let shared = shared.clone();
        let downloaded_atomic = downloaded_atomic.clone();
        let on_progress = on_progress.clone();
        let reporter_done = reporter_done.clone();
        let probe_etag = probe.etag.clone();
        let probe_lm = probe.last_modified.clone();
        tokio::spawn(async move {
            let mut last_bytes = downloaded_atomic.load(Ordering::Relaxed);
            let mut last_tick = Instant::now();
            let mut smooth_speed: f64 = 0.0;
            while !reporter_done.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(250)).await;
                let now = Instant::now();
                let dt = now.duration_since(last_tick).as_secs_f64().max(0.05);
                let cur = downloaded_atomic.load(Ordering::Relaxed);
                let inst_speed = cur.saturating_sub(last_bytes) as f64 / dt;
                smooth_speed = if smooth_speed == 0.0 {
                    inst_speed
                } else {
                    smooth_speed * 0.65 + inst_speed * 0.35
                };
                last_bytes = cur;
                last_tick = now;
                let speed_bps = smooth_speed.round() as u64;
                let eta_secs = if speed_bps > 0 && total_bytes > cur {
                    Some((total_bytes - cur) / speed_bps)
                } else {
                    None
                };
                let segs = shared.lock().unwrap().segments.clone();
                on_progress(ProgressSnapshot {
                    downloaded_bytes: cur.min(total_bytes),
                    total_bytes: Some(total_bytes),
                    speed_bps,
                    eta_secs,
                    segments: segs,
                    resumable: true,
                    etag: probe_etag.clone(),
                    last_modified: probe_lm.clone(),
                });
            }
        })
    };

    let worker_count = params.connections.clamp(1, 32) as usize;
    let active_workers = Arc::new(AtomicU64::new(worker_count as u64));
    let mut handles = Vec::with_capacity(worker_count);

    for _worker_id in 0..worker_count {
        let client = client.clone();
        let url = probe.final_url.clone();
        let base_headers = build_header_map(&params.headers);
        let file = file.clone();
        let shared = shared.clone();
        let downloaded_atomic = downloaded_atomic.clone();
        let cancel_flag = params.cancel_flag.clone();
        let speed_limit_bps = params.speed_limit_bps.clone();
        let global_speed_limit_bps = params.global_speed_limit_bps.clone();
        let max_retries = params.max_retries;
        let active_workers = active_workers.clone();
        let work_notify = work_notify.clone();

        handles.push(tokio::spawn(async move {
            loop {
                if cancel_flag.load(Ordering::Relaxed) {
                    break;
                }
                let seg_idx = {
                    let mut st = shared.lock().unwrap();
                    if st.error.is_some() {
                        break;
                    }
                    try_steal_segment(&mut st.segments)
                };

                let Some(idx) = seg_idx else {
                    break;
                };

                let mut attempt: u8 = 0;
                loop {
                    if cancel_flag.load(Ordering::Relaxed) {
                        let mut st = shared.lock().unwrap();
                        if let Some(s) = st.segments.get_mut(idx) {
                            s.active = false;
                        }
                        break;
                    }

                    let (range_start, range_end) = {
                        let st = shared.lock().unwrap();
                        let s = &st.segments[idx];
                        if s.is_complete() {
                            break;
                        }
                        (s.current_offset(), s.end)
                    };

                    let mut req_headers = base_headers.clone();
                    let range_val = format!("bytes={range_start}-{range_end}");
                    if let Ok(hv) = HeaderValue::from_str(&range_val) {
                        req_headers.insert(RANGE, hv);
                    }

                    let send_res = client.get(&url).headers(req_headers).send().await;
                    let resp = match send_res {
                        Ok(r) if r.status().as_u16() == 206 || r.status().is_success() => r,
                        Ok(r) => {
                            attempt += 1;
                            if attempt > max_retries {
                                let mut st = shared.lock().unwrap();
                                st.segments[idx].active = false;
                                st.error = Some(format!("HTTP error {} on segment {}", r.status(), idx));
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(500 * (1u64 << attempt.min(5)))).await;
                            continue;
                        }
                        Err(err) => {
                            attempt += 1;
                            if attempt > max_retries {
                                let mut st = shared.lock().unwrap();
                                st.segments[idx].active = false;
                                st.error = Some(format!("Network error: {err}"));
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(500 * (1u64 << attempt.min(5)))).await;
                            continue;
                        }
                    };

                    let mut stream = resp.bytes_stream();
                    let mut stream_err: Option<String> = None;
                    let mut window_start = Instant::now();
                    let mut window_bytes: u64 = 0;

                    while let Some(chunk_res) = stream.next().await {
                        if cancel_flag.load(Ordering::Relaxed) {
                            break;
                        }
                        match chunk_res {
                            Ok(chunk) => {
                                if chunk.is_empty() {
                                    continue;
                                }
                                // Check how many bytes still belong to this segment (another worker may have stolen the tail!)
                                let (write_offset, allowed) = {
                                    let st = shared.lock().unwrap();
                                    let s = &st.segments[idx];
                                    (s.current_offset(), s.remaining())
                                };
                                if allowed == 0 {
                                    break;
                                }
                                let to_write = (chunk.len() as u64).min(allowed) as usize;
                                let write_res = file.write_all_at(&chunk[..to_write], write_offset);
                                if let Err(e) = write_res {
                                    let mut st = shared.lock().unwrap();
                                    st.segments[idx].active = false;
                                    st.error = Some(format!("Disk write error: {e}"));
                                    stream_err = Some(e.to_string());
                                    break;
                                }

                                let reached_end = {
                                    let mut st = shared.lock().unwrap();
                                    let s = &mut st.segments[idx];
                                    s.downloaded += to_write as u64;
                                    s.is_complete()
                                };
                                downloaded_atomic.fetch_add(to_write as u64, Ordering::Relaxed);
                                window_bytes += to_write as u64;

                                // Cooperative per-worker speed throttling
                                let eff_limit = effective_limit(
                                    speed_limit_bps.load(Ordering::Relaxed),
                                    global_speed_limit_bps.load(Ordering::Relaxed),
                                );
                                if eff_limit > 0 {
                                    let workers = active_workers.load(Ordering::Relaxed).max(1);
                                    let my_limit = (eff_limit / workers).max(8 * 1024);
                                    let expected_secs = window_bytes as f64 / my_limit as f64;
                                    let elapsed = window_start.elapsed().as_secs_f64();
                                    if expected_secs > elapsed + 0.01 {
                                        let sleep_ms = ((expected_secs - elapsed) * 1000.0).min(500.0) as u64;
                                        tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
                                    }
                                    if window_start.elapsed() >= Duration::from_secs(1) {
                                        window_start = Instant::now();
                                        window_bytes = 0;
                                    }
                                }

                                if reached_end {
                                    break;
                                }
                            }
                            Err(err) => {
                                stream_err = Some(err.to_string());
                                break;
                            }
                        }
                    }

                    let done_now = {
                        let st = shared.lock().unwrap();
                        st.segments[idx].is_complete()
                    };
                    if done_now || cancel_flag.load(Ordering::Relaxed) {
                        let mut st = shared.lock().unwrap();
                        st.segments[idx].active = false;
                        break;
                    }
                    if let Some(err_msg) = stream_err {
                        if shared.lock().unwrap().error.is_some() {
                            break;
                        }
                        attempt += 1;
                        if attempt > max_retries {
                            let mut st = shared.lock().unwrap();
                            st.segments[idx].active = false;
                            st.error = Some(format!("Stream interrupted: {err_msg}"));
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(500 * (1u64 << attempt.min(5)))).await;
                    } else {
                        // Server closed connection early -> retry remaining bytes
                        attempt += 1;
                        if attempt > max_retries {
                            let mut st = shared.lock().unwrap();
                            st.segments[idx].active = false;
                            st.error = Some("Server closed connection before segment finished".to_string());
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(400)).await;
                    }
                }
                work_notify.notify_one();
            }
            active_workers.fetch_sub(1, Ordering::Relaxed);
        }));
    }

    for h in handles {
        let _ = h.await;
    }

    reporter_done.store(true, Ordering::Relaxed);
    let _ = reporter_handle.await;

    let (final_segments, maybe_err) = {
        let mut st = shared.lock().unwrap();
        for s in &mut st.segments {
            s.active = false;
        }
        (st.segments.clone(), st.error.clone())
    };
    let final_downloaded: u64 = final_segments.iter().map(|s| s.downloaded).sum();

    let snapshot = ProgressSnapshot {
        downloaded_bytes: final_downloaded.min(total_bytes),
        total_bytes: Some(total_bytes),
        speed_bps: 0,
        eta_secs: None,
        segments: final_segments.clone(),
        resumable: true,
        etag: probe.etag.clone(),
        last_modified: probe.last_modified.clone(),
    };
    on_progress(snapshot.clone());

    if params.cancel_flag.load(Ordering::Relaxed) {
        return Ok(snapshot);
    }

    if let Some(err) = maybe_err {
        return Err(anyhow!(err));
    }

    if final_segments.iter().all(|s| s.is_complete()) {
        file.sync_all().ok();
        drop(file);
        std::fs::rename(&params.part_path, &params.final_path).with_context(|| {
            format!(
                "failed to finalize {} -> {}",
                params.part_path.display(),
                params.final_path.display()
            )
        })?;
        Ok(snapshot)
    } else {
        Err(anyhow!("Download stopped before all segments completed"))
    }
}

async fn run_single_stream_download<F>(
    client: Client,
    params: HttpDownloadParams,
    probe: HttpProbeResult,
    on_progress: F,
) -> Result<ProgressSnapshot>
where
    F: Fn(ProgressSnapshot) + Send + Sync + 'static,
{
    let headers = build_header_map(&params.headers);
    let resp = client
        .get(&probe.final_url)
        .headers(headers)
        .send()
        .await
        .context("HTTP GET failed")?;
    if !resp.status().is_success() {
        return Err(anyhow!("HTTP server returned {}", resp.status()));
    }
    let total_bytes = probe.total_bytes.or(resp.content_length());
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&params.part_path)?;
    let mut stream = resp.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut last_report = Instant::now();
    let mut last_bytes: u64 = 0;

    while let Some(chunk_res) = stream.next().await {
        if params.cancel_flag.load(Ordering::Relaxed) {
            return Ok(ProgressSnapshot {
                downloaded_bytes: downloaded,
                total_bytes,
                speed_bps: 0,
                eta_secs: None,
                segments: vec![],
                resumable: false,
                etag: probe.etag.clone(),
                last_modified: probe.last_modified.clone(),
            });
        }
        let chunk = chunk_res?;
        std::io::Write::write_all(&mut file, &chunk)?;
        downloaded += chunk.len() as u64;

        let eff_limit = effective_limit(
            params.speed_limit_bps.load(Ordering::Relaxed),
            params.global_speed_limit_bps.load(Ordering::Relaxed),
        );
        if eff_limit > 0 {
            let sleep_ms = ((chunk.len() as f64 / eff_limit as f64) * 1000.0).min(250.0) as u64;
            if sleep_ms > 5 {
                tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
            }
        }

        if last_report.elapsed() >= Duration::from_millis(250) {
            let dt = last_report.elapsed().as_secs_f64().max(0.05);
            let speed = (downloaded.saturating_sub(last_bytes) as f64 / dt).round() as u64;
            let eta = total_bytes.and_then(|t| {
                if speed > 0 && t > downloaded {
                    Some((t - downloaded) / speed)
                } else {
                    None
                }
            });
            last_report = Instant::now();
            last_bytes = downloaded;
            on_progress(ProgressSnapshot {
                downloaded_bytes: downloaded,
                total_bytes,
                speed_bps: speed,
                eta_secs: eta,
                segments: vec![SegmentState {
                    index: 0,
                    start: 0,
                    end: total_bytes.unwrap_or(downloaded).saturating_sub(1),
                    downloaded,
                    active: true,
                }],
                resumable: false,
                etag: probe.etag.clone(),
                last_modified: probe.last_modified.clone(),
            });
        }
    }

    file.sync_all().ok();
    drop(file);
    std::fs::rename(&params.part_path, &params.final_path)?;

    let snap = ProgressSnapshot {
        downloaded_bytes: downloaded,
        total_bytes: total_bytes.or(Some(downloaded)),
        speed_bps: 0,
        eta_secs: None,
        segments: vec![SegmentState {
            index: 0,
            start: 0,
            end: downloaded.saturating_sub(1),
            downloaded,
            active: false,
        }],
        resumable: false,
        etag: probe.etag,
        last_modified: probe.last_modified,
    };
    on_progress(snap.clone());
    Ok(snap)
}

fn effective_limit(per_item: u64, global: u64) -> u64 {
    match (per_item, global) {
        (0, 0) => 0,
        (a, 0) => a,
        (0, b) => b,
        (a, b) => a.min(b),
    }
}

pub fn compute_sha256(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn compute_md5(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Md5::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}
