%global debug_package %{nil}
%{!?pkg_version: %global pkg_version 1.0.4}

Name:           sadeem-downloader
Version:        %{pkg_version}
Release:        1
Summary:        High-speed Rust download manager for files, video, audio & BitTorrent (Sadeem OS)
License:        GPL-3.0-or-later
URL:            https://github.com/saifdiv432/sadeem-downloader
Source0:        %{name}-%{version}.tar.gz

BuildRequires:  rust
BuildRequires:  cargo
BuildRequires:  gcc
BuildRequires:  pkgconf-pkg-config
BuildRequires:  gtk4-devel
BuildRequires:  libadwaita-devel
BuildRequires:  cairo-devel
BuildRequires:  desktop-file-utils

Requires:       gtk4
Requires:       libadwaita
Requires:       yt-dlp
Requires:       /usr/bin/ffmpeg

%description
Sadeem Downloader is a native Rust + GTK4/Libadwaita download manager for Sadeem OS.
Features IDM-class multi-segment HTTP acceleration with dynamic work-stealing,
crash-proof SQLite resume, hybrid video/audio downloading with quality & bitrate picker,
native Rust BitTorrent engine (magnet & .torrent), and universal cross-browser integration
compatible with Flatpak, RPM, DEB, AppImage, and Wine browsers via localhost IPC and
Native Messaging.

%prep
%autosetup -n %{name}-%{version}

%build
cargo build --release --workspace

%install
install -Dm755 target/release/sadeem-downloader %{buildroot}%{_bindir}/sadeem-downloader
install -Dm755 target/release/sadeem-dl-bridge %{buildroot}%{_bindir}/sadeem-dl-bridge

install -Dm644 usr/share/applications/org.sadeem.Downloader.desktop \
    %{buildroot}%{_datadir}/applications/org.sadeem.Downloader.desktop
install -Dm644 usr/share/icons/hicolor/scalable/apps/org.sadeem.Downloader.svg \
    %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/org.sadeem.Downloader.svg
install -Dm644 usr/lib/systemd/user/sadeem-downloader.service \
    %{buildroot}/usr/lib/systemd/user/sadeem-downloader.service

# Native Messaging hosts for Firefox, Chrome, Chromium, Edge
install -Dm644 usr/lib64/mozilla/native-messaging-hosts/org.sadeem.downloader.json \
    %{buildroot}%{_libdir}/mozilla/native-messaging-hosts/org.sadeem.downloader.json
install -Dm644 usr/etc/opt/chrome/native-messaging-hosts/org.sadeem.downloader.json \
    %{buildroot}/etc/opt/chrome/native-messaging-hosts/org.sadeem.downloader.json
install -Dm644 usr/etc/chromium/native-messaging-hosts/org.sadeem.downloader.json \
    %{buildroot}/etc/chromium/native-messaging-hosts/org.sadeem.downloader.json
install -Dm644 usr/etc/opt/edge/native-messaging-hosts/org.sadeem.downloader.json \
    %{buildroot}/etc/opt/edge/native-messaging-hosts/org.sadeem.downloader.json

# Cross-browser extension bundles (Chromium/Edge/Brave + dedicated Firefox bundle + Mozilla-signed XPI)
mkdir -p %{buildroot}%{_datadir}/sadeem-downloader/browser-extension/icons
cp -a browser-extension/* %{buildroot}%{_datadir}/sadeem-downloader/browser-extension/
mkdir -p %{buildroot}%{_datadir}/sadeem-downloader/browser-extension-firefox/icons
cp -a browser-extension-firefox/* %{buildroot}%{_datadir}/sadeem-downloader/browser-extension-firefox/
if [ -f usr/share/sadeem-downloader/sadeem-downloader@sadeem.os.xpi ]; then
    install -Dm644 usr/share/sadeem-downloader/sadeem-downloader@sadeem.os.xpi \
        %{buildroot}%{_datadir}/sadeem-downloader/sadeem-downloader@sadeem.os.xpi
fi

desktop-file-validate %{buildroot}%{_datadir}/applications/org.sadeem.Downloader.desktop

%files
%license LICENSE
%doc README.md
%{_bindir}/sadeem-downloader
%{_bindir}/sadeem-dl-bridge
%{_datadir}/applications/org.sadeem.Downloader.desktop
%{_datadir}/icons/hicolor/scalable/apps/org.sadeem.Downloader.svg
/usr/lib/systemd/user/sadeem-downloader.service
%{_libdir}/mozilla/native-messaging-hosts/org.sadeem.downloader.json
/etc/opt/chrome/native-messaging-hosts/org.sadeem.downloader.json
/etc/chromium/native-messaging-hosts/org.sadeem.downloader.json
/etc/opt/edge/native-messaging-hosts/org.sadeem.downloader.json
%{_datadir}/sadeem-downloader/

%changelog
* Sun Dec 27 2026 Saifeldin Osama <saifdiv432@users.noreply.github.com> - 1.0.0-1
- Initial release of Sadeem Downloader (Rust + GTK4/Libadwaita + Multi-Segment HTTP + yt-dlp/ffmpeg + librqbit BitTorrent + Flatpak/Native Browser Extension)
