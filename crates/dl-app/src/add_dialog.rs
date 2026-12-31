use crate::i18n::Strings;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use sadeem_dl_core::{
    format_bytes, infer_download_kind, infer_filename_from_url, AddDownloadRequest,
    DownloadKind, DownloadManager, MediaFormatOption,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use tokio::runtime::Runtime;

pub fn show_add_dialog(
    parent: &impl IsA<gtk4::Widget>,
    manager: Arc<DownloadManager>,
    rt: Arc<Runtime>,
    tr: &'static Strings,
    prefill: Option<AddDownloadRequest>,
) {
    let dialog = adw::Dialog::builder()
        .title(tr.add_dialog_title)
        .content_width(540)
        .content_height(560)
        .build();

    let toolbar_view = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    toolbar_view.add_top_bar(&header);

    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();

    let content = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(12)
        .margin_top(14)
        .margin_bottom(14)
        .margin_start(16)
        .margin_end(16)
        .build();

    let settings = manager.settings();

    // URL row + Probe + .torrent file chooser
    let url_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let url_entry = gtk4::Entry::builder()
        .placeholder_text(tr.url_placeholder)
        .hexpand(true)
        .build();
    url_entry.set_direction(gtk4::TextDirection::Ltr);
    if let Some(ref pre) = prefill {
        url_entry.set_text(&pre.url);
    }

    let torrent_pick_btn = gtk4::Button::builder()
        .icon_name("document-open-symbolic")
        .tooltip_text(tr.pick_torrent_file)
        .build();
    let probe_btn = gtk4::Button::builder()
        .label(tr.probe_btn)
        .build();

    url_box.append(&url_entry);
    url_box.append(&torrent_pick_btn);
    url_box.append(&probe_btn);
    content.append(&url_box);

    // Mode switcher
    let mode_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .homogeneous(true)
        .build();
    let btn_direct = gtk4::ToggleButton::with_label(tr.mode_direct);
    let btn_video = gtk4::ToggleButton::with_label(tr.mode_video);
    let btn_audio = gtk4::ToggleButton::with_label(tr.mode_audio);
    let btn_torrent = gtk4::ToggleButton::with_label(tr.mode_torrent);
    btn_video.set_group(Some(&btn_direct));
    btn_audio.set_group(Some(&btn_direct));
    btn_torrent.set_group(Some(&btn_direct));

    if let Some(ref pre) = prefill {
        let k = pre.kind.unwrap_or_else(|| infer_download_kind(&pre.url, pre.media_audio_only));
        if pre.media_audio_only {
            btn_audio.set_active(true);
        } else {
            match k {
                DownloadKind::Http => btn_direct.set_active(true),
                DownloadKind::Media => btn_video.set_active(true),
                DownloadKind::Torrent => btn_torrent.set_active(true),
            }
        }
    } else {
        btn_direct.set_active(true);
    }

    mode_box.append(&btn_direct);
    mode_box.append(&btn_video);
    mode_box.append(&btn_audio);
    mode_box.append(&btn_torrent);
    content.append(&mode_box);

    // Status label during probing
    let probe_status = gtk4::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .css_classes(["dim-label"])
        .build();
    content.append(&probe_status);

    // Dynamic options containers
    let video_formats_state: Rc<RefCell<Vec<MediaFormatOption>>> = Rc::new(RefCell::new(Vec::new()));
    let video_box = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    let video_lbl = gtk4::Label::builder()
        .label(tr.video_quality_label)
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    let video_dropdown = gtk4::DropDown::from_strings(&["Best Available (MP4)"]);
    video_box.append(&video_lbl);
    video_box.append(&video_dropdown);
    content.append(&video_box);

    let audio_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    let audio_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    audio_row.set_homogeneous(true);
    let fmt_col = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    fmt_col.append(&gtk4::Label::builder().label(tr.audio_format_label).xalign(0.0).build());
    let audio_fmt_dd = gtk4::DropDown::from_strings(&["MP3", "M4A", "OPUS", "FLAC"]);
    fmt_col.append(&audio_fmt_dd);

    let br_col = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    br_col.append(&gtk4::Label::builder().label(tr.audio_bitrate_label).xalign(0.0).build());
    let audio_br_dd = gtk4::DropDown::from_strings(&["320 kbps", "256 kbps", "192 kbps", "128 kbps", "96 kbps"]);
    br_col.append(&audio_br_dd);
    audio_row.append(&fmt_col);
    audio_row.append(&br_col);
    audio_box.append(&audio_row);
    content.append(&audio_box);

    // Torrent selective file list
    let torrent_files_box = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    let torrent_files_lbl = gtk4::Label::builder()
        .label(tr.torrent_files_title)
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    let torrent_checks_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    let torrent_checks: Rc<RefCell<Vec<(usize, gtk4::CheckButton)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let torrent_scroll = gtk4::ScrolledWindow::builder()
        .min_content_height(120)
        .max_content_height(180)
        .child(&torrent_checks_box)
        .build();
    torrent_files_box.append(&torrent_files_lbl);
    torrent_files_box.append(&torrent_scroll);
    content.append(&torrent_files_box);

    // Filename & Save folder
    let form_group = adw::PreferencesGroup::new();

    let filename_row = adw::EntryRow::builder().title(tr.filename_label).build();
    if let Some(ref pre) = prefill {
        if let Some(ref name) = pre.filename.as_ref().or(pre.media_title.as_ref()) {
            filename_row.set_text(name);
        } else if !pre.url.is_empty() {
            let inferred = infer_filename_from_url(&pre.url);
            if !inferred.is_empty() && inferred != "download.bin" {
                filename_row.set_text(&inferred);
            }
        }
    }
    form_group.add(&filename_row);

    let save_dir_state = Rc::new(RefCell::new(
        prefill
            .as_ref()
            .and_then(|p| p.save_dir.clone())
            .unwrap_or_else(|| settings.default_save_dir.clone()),
    ));
    let save_row = adw::ActionRow::builder()
        .title(tr.save_to_label)
        .subtitle(save_dir_state.borrow().as_str())
        .build();
    let browse_btn = gtk4::Button::builder()
        .label(tr.choose_folder)
        .valign(gtk4::Align::Center)
        .build();
    save_row.add_suffix(&browse_btn);
    form_group.add(&save_row);

    let conn_row = adw::SpinRow::with_range(1.0, 32.0, 1.0);
    conn_row.set_title(tr.connections_label);
    conn_row.set_value(
        prefill
            .as_ref()
            .and_then(|p| p.connections)
            .unwrap_or(settings.default_connections) as f64,
    );
    form_group.add(&conn_row);

    let sha_row = adw::EntryRow::builder().title(tr.sha256_optional).build();
    form_group.add(&sha_row);

    content.append(&form_group);
    scroll.set_child(Some(&content));
    toolbar_view.set_content(Some(&scroll));

    // Bottom action bar
    let bottom_bar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .margin_top(10)
        .margin_bottom(12)
        .margin_start(16)
        .margin_end(16)
        .halign(gtk4::Align::End)
        .build();

    let cancel_btn = gtk4::Button::with_label(tr.cancel);
    let paused_btn = gtk4::Button::with_label(tr.add_paused);
    let start_btn = gtk4::Button::builder()
        .label(tr.start_now)
        .css_classes(["sadeem-primary-btn"])
        .build();
    bottom_bar.append(&cancel_btn);
    bottom_bar.append(&paused_btn);
    bottom_bar.append(&start_btn);
    toolbar_view.add_bottom_bar(&bottom_bar);

    dialog.set_child(Some(&toolbar_view));

    // Sync section visibility based on active mode
    let sync_visibility = {
        let btn_video = btn_video.clone();
        let btn_audio = btn_audio.clone();
        let btn_torrent = btn_torrent.clone();
        let video_box = video_box.clone();
        let audio_box = audio_box.clone();
        let torrent_files_box = torrent_files_box.clone();
        let conn_row = conn_row.clone();
        let sha_row = sha_row.clone();
        move || {
            let is_vid = btn_video.is_active();
            let is_aud = btn_audio.is_active();
            let is_tor = btn_torrent.is_active();
            let is_dir = !is_vid && !is_aud && !is_tor;
            video_box.set_visible(is_vid);
            audio_box.set_visible(is_aud);
            torrent_files_box.set_visible(is_tor);
            conn_row.set_visible(is_dir);
            sha_row.set_visible(is_dir);
        }
    };
    sync_visibility();

    for b in [&btn_direct, &btn_video, &btn_audio, &btn_torrent] {
        let sv = sync_visibility.clone();
        b.connect_toggled(move |_| sv());
    }

    // Auto-switch mode when URL changes
    {
        let btn_direct = btn_direct.clone();
        let btn_video = btn_video.clone();
        let btn_torrent = btn_torrent.clone();
        let filename_row = filename_row.clone();
        url_entry.connect_changed(move |entry| {
            let text = entry.text().to_string();
            if text.trim().is_empty() {
                return;
            }
            match infer_download_kind(&text, false) {
                DownloadKind::Torrent => btn_torrent.set_active(true),
                DownloadKind::Media => btn_video.set_active(true),
                DownloadKind::Http => btn_direct.set_active(true),
            }
            if filename_row.text().trim().is_empty() {
                filename_row.set_text(&infer_filename_from_url(&text));
            }
        });
    }

    // Browse save folder
    {
        let save_dir_state = save_dir_state.clone();
        let save_row = save_row.clone();
        let dialog_weak = dialog.downgrade();
        browse_btn.connect_clicked(move |_| {
            let fd = gtk4::FileDialog::builder().title(tr.save_to_label).build();
            let save_dir_state = save_dir_state.clone();
            let save_row = save_row.clone();
            let win = dialog_weak
                .upgrade()
                .and_then(|d| d.root())
                .and_then(|r| r.downcast::<gtk4::Window>().ok());
            fd.select_folder(win.as_ref(), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(p) = file.path() {
                        let s = p.to_string_lossy().to_string();
                        *save_dir_state.borrow_mut() = s.clone();
                        save_row.set_subtitle(&s);
                    }
                }
            });
        });
    }

    // Pick .torrent file
    {
        let url_entry = url_entry.clone();
        let btn_torrent = btn_torrent.clone();
        let dialog_weak = dialog.downgrade();
        torrent_pick_btn.connect_clicked(move |_| {
            let filter = gtk4::FileFilter::new();
            filter.set_name(Some("BitTorrent (*.torrent)"));
            filter.add_pattern("*.torrent");
            let filters = gtk4::gio::ListStore::new::<gtk4::FileFilter>();
            filters.append(&filter);
            let fd = gtk4::FileDialog::builder()
                .title(tr.pick_torrent_file)
                .filters(&filters)
                .build();
            let url_entry = url_entry.clone();
            let btn_torrent = btn_torrent.clone();
            let win = dialog_weak
                .upgrade()
                .and_then(|d| d.root())
                .and_then(|r| r.downcast::<gtk4::Window>().ok());
            fd.open(win.as_ref(), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(p) = file.path() {
                        url_entry.set_text(&p.to_string_lossy());
                        btn_torrent.set_active(true);
                    }
                }
            });
        });
    }

    // Probe action (Media qualities via yt-dlp OR Torrent file list via librqbit OR HTTP headers)
    {
        let url_entry = url_entry.clone();
        let btn_video = btn_video.clone();
        let btn_audio = btn_audio.clone();
        let btn_torrent = btn_torrent.clone();
        let probe_status = probe_status.clone();
        let video_dropdown = video_dropdown.clone();
        let video_formats_state = video_formats_state.clone();
        let torrent_checks_box = torrent_checks_box.clone();
        let torrent_checks = torrent_checks.clone();
        let filename_row = filename_row.clone();
        let manager = manager.clone();
        let rt = rt.clone();
        let headers = prefill.as_ref().map(|p| p.headers.clone()).unwrap_or_default();

        probe_btn.connect_clicked(move |btn| {
            let target = url_entry.text().trim().to_string();
            if target.is_empty() {
                return;
            }
            btn.set_sensitive(false);
            probe_status.set_text(tr.probing_msg);
            probe_status.set_visible(true);

            let is_tor = btn_torrent.is_active() || infer_download_kind(&target, false) == DownloadKind::Torrent;
            let is_media = btn_video.is_active() || btn_audio.is_active() || infer_download_kind(&target, false) == DownloadKind::Media;

            let btn_c = btn.clone();
            let probe_status_c = probe_status.clone();
            let video_dropdown_c = video_dropdown.clone();
            let video_formats_c = video_formats_state.clone();
            let torrent_checks_box_c = torrent_checks_box.clone();
            let torrent_checks_c = torrent_checks.clone();
            let filename_row_c = filename_row.clone();
            let manager_c = manager.clone();
            let headers_c = headers.clone();
            let rt_c = rt.clone();

            glib_spawn_probe(
                rt_c,
                move || async move {
                    if is_tor {
                        manager_c.probe_torrent(&target).await.map(ProbeOut::Torrent)
                    } else if is_media {
                        manager_c.probe_media(&target, &headers_c).await.map(ProbeOut::Media)
                    } else {
                        let client = sadeem_dl_core::http_engine::build_http_client(&manager_c.settings().proxy_url)?;
                        sadeem_dl_core::http_engine::probe_http(&client, &target, &headers_c)
                            .await
                            .map(ProbeOut::Http)
                    }
                },
                move |res| {
                    btn_c.set_sensitive(true);
                    match res {
                        Ok(ProbeOut::Media(m)) => {
                            if !m.title.is_empty() {
                                filename_row_c.set_text(&m.title);
                            }
                            let labels: Vec<String> = m
                                .video_formats
                                .iter()
                                .map(|f| match f.filesize {
                                    Some(sz) if sz > 0 => format!("{} — {}", f.label, format_bytes(sz)),
                                    _ => f.label.clone(),
                                })
                                .collect();
                            let refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
                            video_dropdown_c.set_model(Some(&gtk4::StringList::new(&refs)));
                            *video_formats_c.borrow_mut() = m.video_formats;
                            probe_status_c.set_text(&format!("✓ {}", m.title));
                        }
                        Ok(ProbeOut::Torrent(t)) => {
                            filename_row_c.set_text(&t.name);
                            while let Some(child) = torrent_checks_box_c.first_child() {
                                torrent_checks_box_c.remove(&child);
                            }
                            let mut checks = Vec::new();
                            for f in &t.files {
                                let cb = gtk4::CheckButton::with_label(&format!(
                                    "{} ({})",
                                    f.name,
                                    format_bytes(f.length)
                                ));
                                cb.set_active(true);
                                torrent_checks_box_c.append(&cb);
                                checks.push((f.index, cb));
                            }
                            *torrent_checks_c.borrow_mut() = checks;
                            probe_status_c.set_text(&format!(
                                "✓ {} — {} ({} files)",
                                t.name,
                                format_bytes(t.total_bytes),
                                t.files.len()
                            ));
                        }
                        Ok(ProbeOut::Http(h)) => {
                            if let Some(name) = h.filename {
                                filename_row_c.set_text(&name);
                            }
                            let sz = h
                                .total_bytes
                                .map(format_bytes)
                                .unwrap_or_else(|| "?".to_string());
                            let res_tag = if h.resumable {
                                tr.resumable_yes
                            } else {
                                tr.resumable_no
                            };
                            probe_status_c.set_text(&format!("✓ {sz} · {res_tag}"));
                        }
                        Err(err) => {
                            probe_status_c.set_text(&format!("⚠ {err}"));
                        }
                    }
                },
            );
        });
    }

    // Submit handler (Download Now / Add Paused)
    let submit = {
        let dialog = dialog.clone();
        let url_entry = url_entry.clone();
        let filename_row = filename_row.clone();
        let save_dir_state = save_dir_state.clone();
        let conn_row = conn_row.clone();
        let sha_row = sha_row.clone();
        let btn_video = btn_video.clone();
        let btn_audio = btn_audio.clone();
        let btn_torrent = btn_torrent.clone();
        let video_dropdown = video_dropdown.clone();
        let video_formats_state = video_formats_state.clone();
        let audio_fmt_dd = audio_fmt_dd.clone();
        let audio_br_dd = audio_br_dd.clone();
        let torrent_checks = torrent_checks.clone();
        let manager = manager.clone();
        let orig_headers = prefill.as_ref().map(|p| p.headers.clone()).unwrap_or_default();

        move |start_immediately: bool| {
            let raw_url = url_entry.text().trim().to_string();
            if raw_url.is_empty() {
                return;
            }
            let mut req = AddDownloadRequest::new_url(raw_url);
            req.headers = orig_headers.clone();
            req.save_dir = Some(save_dir_state.borrow().clone());
            let fname = filename_row.text().trim().to_string();
            if !fname.is_empty() {
                req.filename = Some(fname.clone());
                req.media_title = Some(fname);
            }
            req.connections = Some(conn_row.value().round() as u8);
            let sha = sha_row.text().trim().to_string();
            if !sha.is_empty() {
                req.sha256_expected = Some(sha);
            }
            req.start_immediately = start_immediately;

            if btn_torrent.is_active() {
                req.kind = Some(DownloadKind::Torrent);
                let checks = torrent_checks.borrow();
                if !checks.is_empty() {
                    let selected: Vec<usize> = checks
                        .iter()
                        .filter(|(_, cb)| cb.is_active())
                        .map(|(i, _)| *i)
                        .collect();
                    if !selected.is_empty() && selected.len() < checks.len() {
                        req.selected_file_indices = Some(selected);
                    }
                }
            } else if btn_video.is_active() {
                req.kind = Some(DownloadKind::Media);
                req.media_audio_only = false;
                let idx = video_dropdown.selected() as usize;
                let fmts = video_formats_state.borrow();
                if let Some(f) = fmts.get(idx) {
                    req.media_format_id = Some(f.format_id.clone());
                }
            } else if btn_audio.is_active() {
                req.kind = Some(DownloadKind::Media);
                req.media_audio_only = true;
                const FMTS: [&str; 4] = ["mp3", "m4a", "opus", "flac"];
                const BRS: [u32; 5] = [320, 256, 192, 128, 96];
                req.media_audio_format =
                    Some(FMTS.get(audio_fmt_dd.selected() as usize).copied().unwrap_or("mp3").to_string());
                req.media_audio_bitrate =
                    Some(BRS.get(audio_br_dd.selected() as usize).copied().unwrap_or(192));
            } else {
                req.kind = Some(DownloadKind::Http);
            }

            let _ = manager.add_download(req);
            dialog.close();
        }
    };

    {
        let dialog = dialog.clone();
        cancel_btn.connect_clicked(move |_| {
            dialog.close();
        });
    }
    {
        let submit = submit.clone();
        paused_btn.connect_clicked(move |_| submit(false));
    }
    {
        let submit = submit.clone();
        start_btn.connect_clicked(move |_| submit(true));
    }

    dialog.present(Some(parent));
}

enum ProbeOut {
    Media(sadeem_dl_core::MediaProbeResult),
    Torrent(sadeem_dl_core::TorrentProbeResult),
    Http(sadeem_dl_core::http_engine::HttpProbeResult),
}

fn glib_spawn_probe<Fut, F, Cb>(rt: Arc<Runtime>, work: F, on_done: Cb)
where
    Fut: std::future::Future<Output = anyhow::Result<ProbeOut>> + Send + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Cb: FnOnce(anyhow::Result<ProbeOut>) + 'static,
{
    let (tx, rx) = std::sync::mpsc::channel();
    rt.spawn(async move {
        let res = work().await;
        let _ = tx.send(res);
    });
    let mut cb_opt = Some(on_done);
    gtk4::glib::timeout_add_local(std::time::Duration::from_millis(60), move || {
        match rx.try_recv() {
            Ok(res) => {
                if let Some(cb) = cb_opt.take() {
                    cb(res);
                }
                gtk4::glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => gtk4::glib::ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => gtk4::glib::ControlFlow::Break,
        }
    });
}
