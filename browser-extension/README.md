# Sadeem Downloader Browser Extension

Works seamlessly on **Flatpak, RPM, DEB, AppImage, and Wine/Bottles** browsers (Firefox, Chrome, Chromium, Edge, Brave, Vivaldi, Opera) using Sadeem Downloader's authenticated local loopback bridge (`http://127.0.0.1:17492`) with automatic Native Messaging wake-up on native browsers.

## Install on Chrome / Chromium / Edge / Brave / Vivaldi (including Flatpak!)
1. Open `chrome://extensions` (or `edge://extensions` / `brave://extensions`).
2. Enable **Developer mode**.
3. Click **Load unpacked** and select this folder (`/usr/share/sadeem-downloader/browser-extension`).

## Install on Firefox (RPM or Flatpak)
1. Copy `manifest.firefox.json` over `manifest.json` in a writable copy (or package as `.xpi` for permanent signed installation via Mozilla AMO).
2. In Firefox, open `about:debugging#/runtime/this-firefox` -> **Load Temporary Add-on** -> select `manifest.firefox.json`.
3. Once signed as `.xpi`, install permanently via `about:addons` -> **Install Add-on From File**.
