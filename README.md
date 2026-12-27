# Sadeem Downloader (مدير تنزيلات سديم)

Native Rust + GTK4/Libadwaita download manager for **Sadeem OS 45**, combining:

- **Multi-Segment HTTP/HTTPS Acceleration** (up to 32 parallel connections with dynamic work-stealing, crash-proof SQLite resume, expired-URL refresh, speed limits, proxy, and SHA-256 verification).
- **Video & Audio Downloader** (hybrid browser stream sniffer + `yt-dlp` + `ffmpeg` with video resolution chooser, audio-only format & bitrate picker `320/256/192/128/96 kbps`, and 1-click `yt-dlp` self-updater).
- **Native Rust BitTorrent Engine (`librqbit`)** (`.torrent` files & `magnet:` links, DHT, selective file download, pause/resume, upload/download speed limits, and seed-ratio auto-stop).
- **Universal Cross-Browser Extension** (Chrome, Edge, Brave, Vivaldi, Firefox — works seamlessly inside **Flatpak, RPM, DEB, AppImage, and Wine/Bottles** browsers via authenticated localhost IPC `127.0.0.1:17492` + Native Messaging fallback, featuring a calm floating Video/Audio quality button over web video players).
- **18 Official Sadeem OS Languages** including full RTL support (`ar, ur, fa, ps`).
