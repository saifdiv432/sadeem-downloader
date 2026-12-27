use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use uuid::Uuid;

pub const DEFAULT_IPC_PORT: u16 = 17492;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadKind {
    Http,
    Media,
    Torrent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStatus {
    Queued,
    Probing,
    Downloading,
    Merging,
    Seeding,
    Paused,
    Completed,
    Error,
}

impl DownloadStatus {
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Probing | Self::Downloading | Self::Merging | Self::Seeding
        )
    }

    pub fn is_runnable(self) -> bool {
        matches!(self, Self::Queued | Self::Paused | Self::Error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    All,
    Active,
    Completed,
    Queued,
    Video,
    Audio,
    Torrent,
    Programs,
    Archives,
    Documents,
    Images,
    Other,
}

impl Category {
    pub fn from_filename_and_kind(filename: &str, kind: DownloadKind) -> Self {
        if kind == DownloadKind::Torrent {
            return Self::Torrent;
        }
        let ext = std::path::Path::new(filename)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "mp4" | "mkv" | "webm" | "avi" | "mov" | "flv" | "m4v" | "ts" | "wmv" | "mpeg"
            | "mpg" => Self::Video,
            "mp3" | "m4a" | "opus" | "ogg" | "flac" | "wav" | "aac" | "wma" | "alac" => Self::Audio,
            "torrent" => Self::Torrent,
            // Linux, Windows, macOS packages and installers (full Sadeem ecosystem support)
            "rpm" | "deb" | "appimage" | "flatpak" | "flatpakref" | "exe" | "msi" | "dmg"
            | "pkg" | "run" | "sh" | "bin" | "iso" | "img" => Self::Programs,
            "zip" | "tar" | "gz" | "xz" | "bz2" | "zst" | "7z" | "rar" | "lz4" | "tgz" => {
                Self::Archives
            }
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp"
            | "txt" | "md" | "epub" | "csv" | "rtf" => Self::Documents,
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp" | "avif" | "heic" | "ico"
            | "tiff" => Self::Images,
            _ => {
                if kind == DownloadKind::Media {
                    Self::Video
                } else {
                    Self::Other
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SegmentState {
    pub index: usize,
    pub start: u64,
    pub end: u64, // inclusive byte offset
    pub downloaded: u64,
    pub active: bool,
}

impl SegmentState {
    pub fn total_len(&self) -> u64 {
        if self.end >= self.start {
            self.end - self.start + 1
        } else {
            0
        }
    }

    pub fn remaining(&self) -> u64 {
        self.total_len().saturating_sub(self.downloaded)
    }

    pub fn current_offset(&self) -> u64 {
        self.start.saturating_add(self.downloaded)
    }

    pub fn is_complete(&self) -> bool {
        self.downloaded >= self.total_len()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HttpRequestHeaders {
    pub user_agent: Option<String>,
    pub referer: Option<String>,
    pub cookie: Option<String>,
    pub authorization: Option<String>,
    #[serde(default)]
    pub extra: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaFormatOption {
    pub format_id: String,
    pub ext: String,
    pub label: String,
    pub resolution: Option<String>,
    pub height: Option<u32>,
    pub fps: Option<u32>,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub abr_kbps: Option<u32>,
    pub filesize: Option<u64>,
    pub is_audio_only: bool,
    pub has_audio: bool,
    pub has_video: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaProbeResult {
    pub title: String,
    pub uploader: Option<String>,
    pub duration_secs: Option<u64>,
    pub thumbnail: Option<String>,
    pub webpage_url: String,
    pub video_formats: Vec<MediaFormatOption>,
    pub audio_formats: Vec<MediaFormatOption>,
    pub audio_bitrate_presets: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentFileInfo {
    pub index: usize,
    pub name: String,
    pub length: u64,
    pub downloaded: u64,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TorrentLiveInfo {
    pub info_hash: String,
    pub rqbit_id: Option<usize>,
    pub seeders: u32,
    pub leechers: u32,
    pub upload_speed_bps: u64,
    pub uploaded_bytes: u64,
    pub ratio: f64,
    pub sequential: bool,
    pub files: Vec<TorrentFileInfo>,
    pub trackers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentProbeResult {
    pub name: String,
    pub info_hash: String,
    pub total_bytes: u64,
    pub files: Vec<TorrentFileInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PostDownloadAction {
    #[default]
    Notify,
    None,
    Sleep,
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub default_save_dir: String,
    pub default_connections: u8,
    pub max_concurrent_downloads: u8,
    pub global_speed_limit_bps: u64,
    pub torrent_upload_limit_bps: u64,
    pub torrent_seed_ratio_limit: f64,
    pub torrent_sequential_default: bool,
    pub auto_retry_count: u8,
    pub proxy_url: String,
    pub ipc_port: u16,
    pub minimize_to_background: bool,
    pub notify_on_complete: bool,
    pub clipboard_monitor: bool,
    pub post_action: PostDownloadAction,
    pub intercept_extensions: Vec<String>,
    pub min_intercept_size_kb: u64,
    #[serde(default)]
    pub extension_onboarding_done: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        let dl_dir = dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        Self {
            default_save_dir: dl_dir.to_string_lossy().to_string(),
            default_connections: 16,
            max_concurrent_downloads: 4,
            global_speed_limit_bps: 0,
            torrent_upload_limit_bps: 0,
            torrent_seed_ratio_limit: 1.0,
            torrent_sequential_default: false,
            auto_retry_count: 5,
            proxy_url: String::new(),
            ipc_port: DEFAULT_IPC_PORT,
            minimize_to_background: true,
            notify_on_complete: true,
            clipboard_monitor: false,
            post_action: PostDownloadAction::Notify,
            intercept_extensions: vec![
                "zip", "rar", "7z", "tar", "gz", "xz", "zst", "iso", "img", "rpm", "deb",
                "appimage", "flatpak", "flatpakref", "exe", "msi", "dmg", "mp4", "mkv", "webm",
                "mp3", "flac", "pdf", "torrent",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            min_intercept_size_kb: 1024,
            extension_onboarding_done: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadItem {
    pub id: String,
    pub kind: DownloadKind,
    pub url: String,
    pub filename: String,
    pub save_dir: String,
    pub final_path: String,
    pub category: Category,
    pub status: DownloadStatus,
    pub total_bytes: Option<u64>,
    pub downloaded_bytes: u64,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub resumable: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub connections: u8,
    pub segments: Vec<SegmentState>,
    pub headers: HttpRequestHeaders,
    // Media options
    pub media_format_id: Option<String>,
    pub media_audio_only: bool,
    pub media_audio_format: Option<String>,
    pub media_audio_bitrate: Option<u32>,
    pub media_title: Option<String>,
    // Torrent info
    pub torrent_info: Option<TorrentLiveInfo>,
    pub selected_file_indices: Option<Vec<usize>>,
    // Control & integrity
    pub speed_limit_bps: u64,
    pub retry_count: u8,
    pub error_message: Option<String>,
    pub sha256_expected: Option<String>,
    pub sha256_actual: Option<String>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub speed_history: Vec<u64>,
}

impl DownloadItem {
    pub fn progress_fraction(&self) -> f64 {
        if self.status == DownloadStatus::Completed {
            return 1.0;
        }
        match self.total_bytes {
            Some(total) if total > 0 => (self.downloaded_bytes as f64 / total as f64).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }

    pub fn part_file_path(&self) -> PathBuf {
        PathBuf::from(format!("{}.sadeempart", self.final_path))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddDownloadRequest {
    pub url: String,
    pub kind: Option<DownloadKind>,
    pub filename: Option<String>,
    pub save_dir: Option<String>,
    pub connections: Option<u8>,
    #[serde(default)]
    pub headers: HttpRequestHeaders,
    pub media_format_id: Option<String>,
    #[serde(default)]
    pub media_audio_only: bool,
    pub media_audio_format: Option<String>,
    pub media_audio_bitrate: Option<u32>,
    pub media_title: Option<String>,
    pub selected_file_indices: Option<Vec<usize>>,
    #[serde(default)]
    pub sequential: bool,
    pub sha256_expected: Option<String>,
    #[serde(default = "default_true")]
    pub start_immediately: bool,
    #[serde(default)]
    pub open_dialog: bool,
}

fn default_true() -> bool {
    true
}

impl AddDownloadRequest {
    pub fn new_url(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            kind: None,
            filename: None,
            save_dir: None,
            connections: None,
            headers: HttpRequestHeaders::default(),
            media_format_id: None,
            media_audio_only: false,
            media_audio_format: None,
            media_audio_bitrate: None,
            media_title: None,
            selected_file_indices: None,
            sequential: false,
            sha256_expected: None,
            start_immediately: true,
            open_dialog: false,
        }
    }
}

pub fn infer_download_kind(url: &str, media_hint: bool) -> DownloadKind {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("magnet:")
        || lower.ends_with(".torrent")
        || lower.contains(".torrent?")
        || (std::path::Path::new(trimmed).exists() && lower.ends_with(".torrent"))
    {
        return DownloadKind::Torrent;
    }
    if media_hint || is_likely_media_page_url(&lower) {
        return DownloadKind::Media;
    }
    DownloadKind::Http
}

pub fn is_likely_media_page_url(lower_url: &str) -> bool {
    let media_hosts = [
        "youtube.com/watch",
        "youtube.com/shorts",
        "youtube.com/playlist",
        "youtu.be/",
        "music.youtube.com/",
        "vimeo.com/",
        "dailymotion.com/video",
        "twitch.tv/",
        "tiktok.com/",
        "instagram.com/reel",
        "instagram.com/p/",
        "x.com/",
        "twitter.com/",
        "facebook.com/watch",
        "fb.watch/",
        "soundcloud.com/",
        "odysee.com/",
        "rumble.com/",
        "bilibili.com/video",
    ];
    if media_hosts.iter().any(|h| lower_url.contains(h)) {
        return true;
    }
    lower_url.contains(".m3u8") || lower_url.contains(".mpd")
}

pub fn sanitize_filename(raw: &str) -> String {
    let base = raw
        .trim()
        .replace(['/', '\\', '\0'], "_")
        .replace([':', '*', '?', '"', '<', '>', '|'], "_");
    let trimmed = base.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        format!("download_{}", &Uuid::new_v4().to_string()[..8])
    } else {
        trimmed.chars().take(200).collect()
    }
}

pub fn infer_filename_from_url(raw_url: &str) -> String {
    if raw_url.trim().to_ascii_lowercase().starts_with("magnet:") {
        if let Ok(parsed) = url::Url::parse(raw_url) {
            for (k, v) in parsed.query_pairs() {
                if k == "dn" && !v.trim().is_empty() {
                    return sanitize_filename(&v);
                }
            }
        }
        return format!("torrent_{}", &Uuid::new_v4().to_string()[..8]);
    }
    if let Ok(parsed) = url::Url::parse(raw_url) {
        if let Some(segs) = parsed.path_segments() {
            if let Some(last) = segs.rev().find(|s| !s.is_empty()) {
                let decoded = percent_encoding::percent_decode_str(last)
                    .decode_utf8_lossy()
                    .to_string();
                let cleaned = sanitize_filename(&decoded);
                if !cleaned.is_empty() {
                    return cleaned;
                }
            }
        }
    }
    if let Some(name) = std::path::Path::new(raw_url).file_name().and_then(|s| s.to_str()) {
        return sanitize_filename(name);
    }
    format!("download_{}", &Uuid::new_v4().to_string()[..8])
}

pub fn unique_output_path(save_dir: &str, filename: &str) -> PathBuf {
    let dir = PathBuf::from(save_dir);
    let safe_name = sanitize_filename(filename);
    let candidate = dir.join(&safe_name);
    if !candidate.exists() && !PathBuf::from(format!("{}.sadeempart", candidate.display())).exists() {
        return candidate;
    }
    let path = std::path::Path::new(&safe_name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(&safe_name);
    let ext = path.extension().and_then(|s| s.to_str());
    for n in 1..10000 {
        let name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let c = dir.join(&name);
        if !c.exists() && !PathBuf::from(format!("{}.sadeempart", c.display())).exists() {
            return c;
        }
    }
    dir.join(format!("{}_{}", &Uuid::new_v4().to_string()[..6], safe_name))
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if size >= 100.0 {
        format!("{size:.0} {}", UNITS[unit])
    } else if size >= 10.0 {
        format!("{size:.1} {}", UNITS[unit])
    } else {
        format!("{size:.2} {}", UNITS[unit])
    }
}

pub fn format_speed(bps: u64) -> String {
    if bps == 0 {
        "0 B/s".to_string()
    } else {
        format!("{}/s", format_bytes(bps))
    }
}

pub fn format_eta(secs: Option<u64>) -> String {
    match secs {
        None => "—".to_string(),
        Some(s) if s < 60 => format!("{s}s"),
        Some(s) if s < 3600 => format!("{}m {:02}s", s / 60, s % 60),
        Some(s) => format!("{}h {:02}m", s / 3600, (s % 3600) / 60),
    }
}
