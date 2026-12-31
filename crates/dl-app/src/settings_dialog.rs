use crate::i18n::Strings;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use sadeem_dl_core::{media_engine, DownloadManager};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use tokio::runtime::Runtime;

pub fn show_settings_dialog(
    parent: &impl IsA<gtk4::Widget>,
    manager: Arc<DownloadManager>,
    rt: Arc<Runtime>,
    tr: &'static Strings,
) {
    let dialog = adw::PreferencesDialog::builder()
        .title(tr.settings_title)
        .content_width(580)
        .content_height(600)
        .build();

    let page = adw::PreferencesPage::new();
    let settings = manager.settings();

    // 1. General & Connections
    let gen_group = adw::PreferencesGroup::builder()
        .title(tr.group_general)
        .build();

    let save_dir_state = Rc::new(RefCell::new(settings.default_save_dir.clone()));
    let dir_row = adw::ActionRow::builder()
        .title(tr.save_to_label)
        .subtitle(settings.default_save_dir.as_str())
        .build();
    let dir_btn = gtk4::Button::builder()
        .label(tr.choose_folder)
        .valign(gtk4::Align::Center)
        .build();
    dir_row.add_suffix(&dir_btn);
    gen_group.add(&dir_row);

    let conn_row = adw::SpinRow::with_range(1.0, 32.0, 1.0);
    conn_row.set_title(tr.default_connections);
    conn_row.set_value(settings.default_connections as f64);
    gen_group.add(&conn_row);

    let conc_row = adw::SpinRow::with_range(1.0, 16.0, 1.0);
    conc_row.set_title(tr.max_concurrent);
    conc_row.set_value(settings.max_concurrent_downloads as f64);
    gen_group.add(&conc_row);
    page.add(&gen_group);

    // 2. Speed & Network
    let spd_group = adw::PreferencesGroup::builder()
        .title(tr.group_speed)
        .build();
    let limit_row = adw::SpinRow::with_range(0.0, 500_000.0, 128.0);
    limit_row.set_title(tr.global_speed_limit);
    limit_row.set_value((settings.global_speed_limit_bps / 1024) as f64);
    spd_group.add(&limit_row);

    let proxy_row = adw::EntryRow::builder()
        .title(tr.proxy_url_label)
        .text(&settings.proxy_url)
        .build();
    proxy_row.set_direction(gtk4::TextDirection::Ltr);
    spd_group.add(&proxy_row);
    page.add(&spd_group);

    // 3. BitTorrent Engine
    let tor_group = adw::PreferencesGroup::builder()
        .title(tr.group_torrent)
        .build();
    let ul_row = adw::SpinRow::with_range(0.0, 500_000.0, 64.0);
    ul_row.set_title(tr.torrent_upload_limit);
    ul_row.set_value((settings.torrent_upload_limit_bps / 1024) as f64);
    tor_group.add(&ul_row);

    let ratio_row = adw::SpinRow::with_range(0.0, 10.0, 0.25);
    ratio_row.set_digits(2);
    ratio_row.set_title(tr.torrent_seed_ratio);
    ratio_row.set_value(settings.torrent_seed_ratio_limit);
    tor_group.add(&ratio_row);

    let seq_row = adw::SwitchRow::builder()
        .title(tr.torrent_sequential)
        .active(settings.torrent_sequential_default)
        .build();
    tor_group.add(&seq_row);
    page.add(&tor_group);

    // 4. Browser Integration (Flatpak, RPM, DEB & AppImage)
    let br_group = adw::PreferencesGroup::builder()
        .title(tr.group_browser)
        .build();
    let ipc_row = adw::ActionRow::builder()
        .title(tr.browser_ipc_status)
        .subtitle(&format!("http://127.0.0.1:{} ({})", settings.ipc_port, tr.flatpak_ready_badge))
        .build();
    br_group.add(&ipc_row);

    let ext_path = resolve_extension_dir();
    let ext_path_str = ext_path.to_string_lossy().to_string();
    let ext_row = adw::ActionRow::builder()
        .title(tr.browser_ext_folder)
        .subtitle(ext_path_str.as_str())
        .build();
    let open_ext_btn = gtk4::Button::builder()
        .label(tr.open_ext_folder)
        .valign(gtk4::Align::Center)
        .build();
    {
        let p = ext_path.clone();
        open_ext_btn.connect_clicked(move |_| {
            let _ = std::process::Command::new("xdg-open").arg(&p).spawn();
        });
    }
    ext_row.add_suffix(&open_ext_btn);
    br_group.add(&ext_row);
    page.add(&br_group);

    // 5. Video & Audio Engine (yt-dlp)
    let media_group = adw::PreferencesGroup::builder()
        .title(tr.group_media)
        .build();
    let ytdlp_row = adw::ActionRow::builder()
        .title("yt-dlp")
        .subtitle("...")
        .build();
    let update_yt_btn = gtk4::Button::builder()
        .label(tr.update_ytdlp_btn)
        .valign(gtk4::Align::Center)
        .build();
    ytdlp_row.add_suffix(&update_yt_btn);
    media_group.add(&ytdlp_row);
    page.add(&media_group);

    // Query installed yt-dlp version asynchronously
    {
        let (tx, rx) = std::sync::mpsc::channel();
        rt.spawn(async move {
            let ver = media_engine::get_yt_dlp_version().await;
            let _ = tx.send(ver);
        });
        let row_c = ytdlp_row.clone();
        gtk4::glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
            match rx.try_recv() {
                Ok(ver) => {
                    row_c.set_subtitle(ver.as_deref().unwrap_or("Not found"));
                    gtk4::glib::ControlFlow::Break
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => gtk4::glib::ControlFlow::Continue,
                Err(_) => gtk4::glib::ControlFlow::Break,
            }
        });
    }

    // One-click yt-dlp self-updater
    {
        let row_c = ytdlp_row.clone();
        let proxy_row_c = proxy_row.clone();
        let rt_c = rt.clone();
        update_yt_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            row_c.set_subtitle(tr.ytdlp_updating);
            let proxy = proxy_row_c.text().to_string();
            let (tx, rx) = std::sync::mpsc::channel();
            rt_c.spawn(async move {
                let res = media_engine::update_yt_dlp(&proxy).await;
                let _ = tx.send(res);
            });
            let btn_c = btn.clone();
            let row_cc = row_c.clone();
            gtk4::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
                match rx.try_recv() {
                    Ok(Ok(ver)) => {
                        btn_c.set_sensitive(true);
                        row_cc.set_subtitle(&format!("{} ({ver})", tr.ytdlp_updated));
                        gtk4::glib::ControlFlow::Break
                    }
                    Ok(Err(err)) => {
                        btn_c.set_sensitive(true);
                        row_cc.set_subtitle(&format!("⚠ {err}"));
                        gtk4::glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => gtk4::glib::ControlFlow::Continue,
                    Err(_) => gtk4::glib::ControlFlow::Break,
                }
            });
        });
    }

    // Browse default folder
    {
        let save_dir_state = save_dir_state.clone();
        let dir_row = dir_row.clone();
        let dialog_weak = dialog.downgrade();
        dir_btn.connect_clicked(move |_| {
            let fd = gtk4::FileDialog::builder().title(tr.save_to_label).build();
            let save_dir_state = save_dir_state.clone();
            let dir_row = dir_row.clone();
            let win = dialog_weak
                .upgrade()
                .and_then(|d| d.root())
                .and_then(|r| r.downcast::<gtk4::Window>().ok());
            fd.select_folder(win.as_ref(), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(p) = file.path() {
                        let s = p.to_string_lossy().to_string();
                        *save_dir_state.borrow_mut() = s.clone();
                        dir_row.set_subtitle(&s);
                    }
                }
            });
        });
    }

    dialog.add(&page);

    // Save automatically on close
    {
        let manager = manager.clone();
        let save_dir_state = save_dir_state.clone();
        let conn_row = conn_row.clone();
        let conc_row = conc_row.clone();
        let limit_row = limit_row.clone();
        let ul_row = ul_row.clone();
        let ratio_row = ratio_row.clone();
        let seq_row = seq_row.clone();
        let proxy_row = proxy_row.clone();

        dialog.connect_closed(move |_| {
            let mut st = manager.settings();
            st.default_save_dir = save_dir_state.borrow().clone();
            st.default_connections = (conn_row.value().round() as u8).clamp(1, 32);
            st.max_concurrent_downloads = (conc_row.value().round() as u8).clamp(1, 16);
            st.global_speed_limit_bps = (limit_row.value().round() as u64) * 1024;
            st.torrent_upload_limit_bps = (ul_row.value().round() as u64) * 1024;
            st.torrent_seed_ratio_limit = ratio_row.value();
            st.torrent_sequential_default = seq_row.is_active();
            st.proxy_url = proxy_row.text().trim().to_string();
            let _ = manager.update_settings(st);
        });
    }

    dialog.present(Some(parent));
}

fn resolve_extension_dir() -> PathBuf {
    let sys = PathBuf::from("/usr/share/sadeem-downloader/browser-extension");
    if sys.exists() {
        return sys;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.join("browser-extension"))
        .unwrap_or(sys)
}
