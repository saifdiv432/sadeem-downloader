use crate::model::{
    sanitize_filename, HttpRequestHeaders, MediaFormatOption, MediaProbeResult,
};
use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

pub const AUDIO_BITRATE_PRESETS: [u32; 5] = [320, 256, 192, 128, 96];

#[derive(Debug, Clone)]
pub struct MediaProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub merging: bool,
    pub final_path: Option<String>,
}

pub fn user_yt_dlp_path() -> PathBuf {
    dirs::data_local_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("sadeem-downloader")
        .join("bin")
        .join("yt-dlp")
}

pub fn resolve_yt_dlp_binary() -> PathBuf {
    let user_bin = user_yt_dlp_path();
    if user_bin.exists() {
        return user_bin;
    }
    PathBuf::from("yt-dlp")
}

pub async fn get_yt_dlp_version() -> Option<String> {
    let bin = resolve_yt_dlp_binary();
    let out = Command::new(&bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    if out.status.success() {
        let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !v.is_empty() {
            return Some(v);
        }
    }
    None
}

/// Self-updates yt-dlp into the user's local data directory so site changes (e.g. YouTube)
/// never break video downloading between OS updates.
pub async fn update_yt_dlp(proxy_url: &str) -> Result<String> {
    let client = crate::http_engine::build_http_client(proxy_url)?;
    let url = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux";
    let resp = client
        .get(url)
        .header("User-Agent", "SadeemDownloader/1.0")
        .send()
        .await
        .context("failed to download yt-dlp release")?;
    if !resp.status().is_success() {
        return Err(anyhow!("GitHub returned HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.context("failed reading yt-dlp binary")?;
    if bytes.len() < 1024 * 1024 {
        return Err(anyhow!("Downloaded yt-dlp binary looks truncated ({} bytes)", bytes.len()));
    }

    let target = user_yt_dlp_path();
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = target.with_extension("tmp");
    std::fs::write(&tmp, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&tmp, &target)?;

    let ver = get_yt_dlp_version()
        .await
        .ok_or_else(|| anyhow!("Updated yt-dlp failed version check"))?;
    Ok(ver)
}

fn append_common_yt_args(cmd: &mut Command, headers: &HttpRequestHeaders, proxy_url: &str) {
    cmd.arg("--no-warnings").arg("--no-color");
    if let Some(ref ua) = headers.user_agent {
        if !ua.trim().is_empty() {
            cmd.arg("--user-agent").arg(ua.trim());
        }
    }
    if let Some(ref referer) = headers.referer {
        if !referer.trim().is_empty() {
            cmd.arg("--referer").arg(referer.trim());
        }
    }
    if let Some(ref cookie) = headers.cookie {
        if !cookie.trim().is_empty() {
            cmd.arg("--add-header").arg(format!("Cookie: {}", cookie.trim()));
        }
    }
    if !proxy_url.trim().is_empty() {
        cmd.arg("--proxy").arg(proxy_url.trim());
    }
}

pub async fn probe_media(
    url: &str,
    headers: &HttpRequestHeaders,
    proxy_url: &str,
) -> Result<MediaProbeResult> {
    let bin = resolve_yt_dlp_binary();
    let mut cmd = Command::new(&bin);
    cmd.arg("--dump-single-json")
        .arg("--no-playlist")
        .arg("--skip-download");
    append_common_yt_args(&mut cmd, headers, proxy_url);
    cmd.arg("--").arg(url);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = cmd
        .output()
        .await
        .with_context(|| format!("failed to launch {}", bin.display()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("yt-dlp probe failed");
        return Err(anyhow!("{msg}"));
    }

    let v: Value = serde_json::from_slice(&output.stdout).context("invalid yt-dlp JSON")?;
    let title = v
        .get("title")
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| sanitize_filename(url));
    let uploader = v
        .get("uploader")
        .or_else(|| v.get("channel"))
        .and_then(|x| x.as_str())
        .map(String::from);
    let duration_secs = v.get("duration").and_then(|x| x.as_f64()).map(|d| d.max(0.0) as u64);
    let thumbnail = v.get("thumbnail").and_then(|x| x.as_str()).map(String::from);
    let webpage_url = v
        .get("webpage_url")
        .and_then(|x| x.as_str())
        .unwrap_or(url)
        .to_string();

    let mut best_video_by_height: BTreeMap<u32, MediaFormatOption> = BTreeMap::new();
    let mut audio_formats: Vec<MediaFormatOption> = Vec::new();
    let mut best_audio_size: u64 = 0;

    if let Some(formats) = v.get("formats").and_then(|f| f.as_array()) {
        for f in formats {
            let format_id = match f.get("format_id").and_then(|x| x.as_str()) {
                Some(id) if !id.is_empty() => id.to_string(),
                _ => continue,
            };
            let ext = f.get("ext").and_then(|x| x.as_str()).unwrap_or("mp4").to_string();
            let vcodec = f
                .get("vcodec")
                .and_then(|x| x.as_str())
                .filter(|s| *s != "none")
                .map(String::from);
            let acodec = f
                .get("acodec")
                .and_then(|x| x.as_str())
                .filter(|s| *s != "none")
                .map(String::from);
            let has_video = vcodec.is_some();
            let has_audio = acodec.is_some();
            let height = f.get("height").and_then(|x| x.as_u64()).map(|h| h as u32);
            let fps = f.get("fps").and_then(|x| x.as_f64()).map(|x| x.round() as u32);
            let abr = f.get("abr").and_then(|x| x.as_f64()).map(|x| x.round() as u32);
            let filesize = f
                .get("filesize")
                .or_else(|| f.get("filesize_approx"))
                .and_then(|x| x.as_u64());

            if !has_video && has_audio {
                if let Some(sz) = filesize {
                    best_audio_size = best_audio_size.max(sz);
                }
                let abr_label = abr.map(|a| format!("{a} kbps")).unwrap_or_else(|| "Audio".into());
                audio_formats.push(MediaFormatOption {
                    format_id,
                    ext: ext.clone(),
                    label: format!("{} · {}", ext.to_uppercase(), abr_label),
                    resolution: None,
                    height: None,
                    fps: None,
                    vcodec: None,
                    acodec,
                    abr_kbps: abr,
                    filesize,
                    is_audio_only: true,
                    has_audio: true,
                    has_video: false,
                });
            } else if has_video {
                let h = height.unwrap_or(0);
                if h == 0 {
                    continue;
                }
                let fps_tag = fps.filter(|&r| r >= 50).map(|r| format!("{r}fps")).unwrap_or_default();
                let res_tag = match h {
                    2160.. => format!("{h}p 4K"),
                    1440..=2159 => format!("{h}p 2K"),
                    1080..=1439 => format!("{h}p Full HD"),
                    720..=1079 => format!("{h}p HD"),
                    _ => format!("{h}p"),
                };
                let label = if fps_tag.is_empty() {
                    format!("{res_tag} ({})", ext.to_uppercase())
                } else {
                    format!("{res_tag} {fps_tag} ({})", ext.to_uppercase())
                };

                // Prefer MP4/H.264 or higher fps or larger estimated quality for each resolution tier
                let replace = match best_video_by_height.get(&h) {
                    None => true,
                    Some(prev) => {
                        let new_mp4 = ext == "mp4";
                        let old_mp4 = prev.ext == "mp4";
                        let new_fps = fps.unwrap_or(0);
                        let old_fps = prev.fps.unwrap_or(0);
                        (new_mp4 && !old_mp4)
                            || (new_mp4 == old_mp4 && new_fps > old_fps)
                            || (new_mp4 == old_mp4 && new_fps == old_fps && has_audio && !prev.has_audio)
                    }
                };
                if replace {
                    // Combine video-only format with bestaudio automatically during download
                    let effective_selector = if has_audio {
                        format_id.clone()
                    } else {
                        format!("{format_id}+bestaudio/best[height<={h}]")
                    };
                    let est_size = filesize.map(|s| if has_audio { s } else { s + best_audio_size });
                    best_video_by_height.insert(
                        h,
                        MediaFormatOption {
                            format_id: effective_selector,
                            ext,
                            label,
                            resolution: Some(format!("{h}p")),
                            height: Some(h),
                            fps,
                            vcodec,
                            acodec,
                            abr_kbps: abr,
                            filesize: est_size,
                            is_audio_only: false,
                            has_audio,
                            has_video: true,
                        },
                    );
                }
            }
        }
    }

    let mut video_formats: Vec<MediaFormatOption> = best_video_by_height.into_values().rev().collect();
    if video_formats.is_empty() {
        video_formats.push(MediaFormatOption {
            format_id: "bestvideo+bestaudio/best".to_string(),
            ext: "mp4".to_string(),
            label: "Best Available (MP4)".to_string(),
            resolution: None,
            height: None,
            fps: None,
            vcodec: None,
            acodec: None,
            abr_kbps: None,
            filesize: None,
            is_audio_only: false,
            has_audio: true,
            has_video: true,
        });
    }

    audio_formats.sort_by(|a, b| b.abr_kbps.unwrap_or(0).cmp(&a.abr_kbps.unwrap_or(0)));
    audio_formats.truncate(8);

    Ok(MediaProbeResult {
        title,
        uploader,
        duration_secs,
        thumbnail,
        webpage_url,
        video_formats,
        audio_formats,
        audio_bitrate_presets: AUDIO_BITRATE_PRESETS.to_vec(),
    })
}

pub struct MediaDownloadParams {
    pub url: String,
    pub save_dir: PathBuf,
    pub preferred_filename: Option<String>,
    pub format_id: Option<String>,
    pub audio_only: bool,
    pub audio_format: Option<String>,
    pub audio_bitrate_kbps: Option<u32>,
    pub headers: HttpRequestHeaders,
    pub proxy_url: String,
    pub speed_limit_bps: u64,
    pub cancel_flag: Arc<AtomicBool>,
}

pub async fn run_media_download<F>(
    params: MediaDownloadParams,
    on_progress: F,
) -> Result<MediaProgress>
where
    F: Fn(MediaProgress) + Send + Sync + 'static,
{
    std::fs::create_dir_all(&params.save_dir)?;
    let bin = resolve_yt_dlp_binary();
    let mut cmd = Command::new(&bin);
    append_common_yt_args(&mut cmd, &params.headers, &params.proxy_url);

    cmd.arg("--newline")
        .arg("--continue")
        .arg("--part")
        .arg("--no-playlist")
        .arg("--concurrent-fragments")
        .arg("8")
        .arg("--progress-template")
        .arg("download:SADEEM_PROG|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s")
        .arg("--print")
        .arg("after_move:SADEEM_FILE|%(filepath)s");

    if params.speed_limit_bps > 0 {
        cmd.arg("--limit-rate").arg(params.speed_limit_bps.to_string());
    }

    if params.audio_only {
        let fmt = params
            .audio_format
            .as_deref()
            .unwrap_or("mp3")
            .to_ascii_lowercase();
        let bitrate = params.audio_bitrate_kbps.unwrap_or(192);
        cmd.arg("-f")
            .arg(params.format_id.as_deref().unwrap_or("bestaudio/best"))
            .arg("-x")
            .arg("--audio-format")
            .arg(&fmt);
        if fmt != "flac" && fmt != "wav" {
            cmd.arg("--audio-quality").arg(format!("{bitrate}K"));
        }
    } else {
        let selector = params
            .format_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("bestvideo[ext=mp4]+bestaudio[ext=m4a]/bestvideo+bestaudio/best");
        cmd.arg("-f")
            .arg(selector)
            .arg("--merge-output-format")
            .arg("mp4");
    }

    let out_tmpl = if let Some(ref name) = params.preferred_filename {
        let stem = Path::new(name)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(sanitize_filename)
            .unwrap_or_else(|| "%(title).180B".to_string());
        params.save_dir.join(format!("{stem}.%(ext)s"))
    } else {
        params.save_dir.join("%(title).180B.%(ext)s")
    };
    cmd.arg("-o").arg(&out_tmpl);
    cmd.arg("--").arg(&params.url);

    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn {}", bin.display()))?;

    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
    let stderr = child.stderr.take().ok_or_else(|| anyhow!("no stderr"))?;

    let mut out_reader = BufReader::new(stdout).lines();
    let stderr_task = tokio::spawn(async move {
        let mut r = BufReader::new(stderr).lines();
        let mut last_lines = Vec::new();
        while let Ok(Some(line)) = r.next_line().await {
            if !line.trim().is_empty() {
                last_lines.push(line);
                if last_lines.len() > 8 {
                    last_lines.remove(0);
                }
            }
        }
        last_lines.join("\n")
    });

    let mut latest = MediaProgress {
        downloaded_bytes: 0,
        total_bytes: None,
        speed_bps: 0,
        eta_secs: None,
        merging: false,
        final_path: None,
    };

    loop {
        if params.cancel_flag.load(Ordering::Relaxed) {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Ok(latest);
        }

        let line_res = tokio::select! {
            res = out_reader.next_line() => res,
            _ = tokio::time::sleep(Duration::from_millis(150)) => {
                continue;
            }
        };

        match line_res {
            Ok(Some(line)) => {
                if let Some(rest) = line.strip_prefix("SADEEM_PROG|") {
                    let parts: Vec<&str> = rest.split('|').collect();
                    if parts.len() >= 5 {
                        let dl = parse_opt_u64(parts[0]).unwrap_or(latest.downloaded_bytes);
                        let tot = parse_opt_u64(parts[1]).or_else(|| parse_opt_u64(parts[2]));
                        let spd = parse_opt_u64(parts[3]).unwrap_or(0);
                        let eta = parse_opt_u64(parts[4]);
                        latest.downloaded_bytes = dl;
                        if tot.is_some() {
                            latest.total_bytes = tot;
                        }
                        latest.speed_bps = spd;
                        latest.eta_secs = eta;
                        latest.merging = false;
                        on_progress(latest.clone());
                    }
                } else if let Some(path_str) = line.strip_prefix("SADEEM_FILE|") {
                    let trimmed = path_str.trim();
                    if !trimmed.is_empty() {
                        latest.final_path = Some(trimmed.to_string());
                        if let Ok(meta) = std::fs::metadata(trimmed) {
                            latest.total_bytes = Some(meta.len());
                            latest.downloaded_bytes = meta.len();
                        }
                    }
                } else if line.contains("[Merger]")
                    || line.contains("[ExtractAudio]")
                    || line.contains("[Fixup")
                {
                    latest.merging = true;
                    latest.speed_bps = 0;
                    on_progress(latest.clone());
                }
            }
            Ok(None) => break,
            Err(_) => break,
        }
    }

    let status = child.wait().await?;
    let err_tail = stderr_task.await.unwrap_or_default();

    if params.cancel_flag.load(Ordering::Relaxed) {
        return Ok(latest);
    }

    if !status.success() {
        let msg = if err_tail.trim().is_empty() {
            format!("yt-dlp exited with status {status}")
        } else {
            err_tail
        };
        return Err(anyhow!(msg));
    }

    latest.merging = false;
    latest.speed_bps = 0;
    latest.eta_secs = Some(0);
    on_progress(latest.clone());
    Ok(latest)
}

fn parse_opt_u64(s: &str) -> Option<u64> {
    let t = s.trim();
    if t.is_empty() || t == "NA" || t == "None" {
        return None;
    }
    t.parse::<f64>().ok().map(|v| v.max(0.0).round() as u64)
}

use std::time::Duration;
