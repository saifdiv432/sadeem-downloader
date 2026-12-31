use crate::add_dialog::show_add_dialog;
use crate::extensions_dialog::show_extensions_dialog;
use crate::i18n::{is_rtl, Strings};
use crate::settings_dialog::show_settings_dialog;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use sadeem_dl_core::{
    format_bytes, format_eta, format_speed, AddDownloadRequest, Category, DownloadItem,
    DownloadKind, DownloadManager, DownloadStatus, ManagerEvent,
};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use tokio::runtime::Runtime;

pub struct MainWindow {
    pub window: adw::ApplicationWindow,
}

impl MainWindow {
    pub fn new(
        app: &adw::Application,
        manager: Arc<DownloadManager>,
        rt: Arc<Runtime>,
        tr: &'static Strings,
        lang: &'static str,
    ) -> Self {
        let ui_dir = if is_rtl(lang) {
            gtk4::TextDirection::Rtl
        } else {
            gtk4::TextDirection::Ltr
        };
        gtk4::Widget::set_default_direction(ui_dir);

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title(tr.app_name)
            .default_width(1140)
            .default_height(720)
            .icon_name("org.sadeem.Downloader")
            .build();
        window.set_direction(gtk4::TextDirection::Ltr);

        let selected_category: Rc<RefCell<Category>> = Rc::new(RefCell::new(Category::All));
        let selected_download_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let search_query: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));

        let split_view = adw::NavigationSplitView::new();
        split_view.set_direction(ui_dir);
        split_view.set_min_sidebar_width(220.0);
        split_view.set_max_sidebar_width(270.0);
        let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            740.0,
            adw::LengthUnit::Sp,
        ));
        bp.add_setter(&split_view, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(bp);

        // --- Sidebar ---
        let sidebar_toolbar = adw::ToolbarView::new();
        let sidebar_header = adw::HeaderBar::new();
        sidebar_header.set_title_widget(Some(&adw::WindowTitle::new(tr.app_name, tr.subtitle)));
        sidebar_toolbar.add_top_bar(&sidebar_header);

        let cat_list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::Single)
            .css_classes(["navigation-sidebar"])
            .build();

        let categories: [(Category, &str, &str); 11] = [
            (Category::All, "folder-download-symbolic", tr.cat_all),
            (Category::Active, "media-playback-start-symbolic", tr.cat_active),
            (Category::Completed, "emblem-ok-symbolic", tr.cat_completed),
            (Category::Queued, "alarm-symbolic", tr.cat_queued),
            (Category::Video, "video-x-generic-symbolic", tr.cat_video),
            (Category::Audio, "audio-x-generic-symbolic", tr.cat_audio),
            (Category::Torrent, "network-transmit-receive-symbolic", tr.cat_torrent),
            (Category::Programs, "application-x-executable-symbolic", tr.cat_programs),
            (Category::Archives, "package-x-generic-symbolic", tr.cat_archives),
            (Category::Documents, "x-office-document-symbolic", tr.cat_documents),
            (Category::Images, "image-x-generic-symbolic", tr.cat_images),
        ];

        let mut cat_badges: Vec<(Category, gtk4::Label)> = Vec::new();
        for (idx, (cat, icon_name, label)) in categories.iter().enumerate() {
            let row_box = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Horizontal)
                .spacing(10)
                .margin_top(6)
                .margin_bottom(6)
                .margin_start(6)
                .margin_end(6)
                .build();
            let icon = gtk4::Image::from_icon_name(icon_name);
            let lbl = gtk4::Label::builder()
                .label(*label)
                .xalign(0.0)
                .hexpand(true)
                .build();
            let badge = gtk4::Label::builder()
                .label("0")
                .css_classes(["sadeem-badge"])
                .build();
            row_box.append(&icon);
            row_box.append(&lbl);
            row_box.append(&badge);
            let row = gtk4::ListBoxRow::new();
            row.set_child(Some(&row_box));
            cat_list.append(&row);
            if idx == 0 {
                cat_list.select_row(Some(&row));
            }
            cat_badges.push((*cat, badge));
        }

        let cat_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .child(&cat_list)
            .build();
        sidebar_toolbar.set_content(Some(&cat_scroll));
        let sidebar_page = adw::NavigationPage::new(&sidebar_toolbar, tr.app_name);
        split_view.set_sidebar(Some(&sidebar_page));

        // --- Content Pane ---
        let content_toolbar = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();

        let add_btn = gtk4::Button::builder()
            .css_classes(["sadeem-primary-btn"])
            .build();
        let add_btn_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        add_btn_box.append(&gtk4::Image::from_icon_name("list-add-symbolic"));
        add_btn_box.append(&gtk4::Label::new(Some(tr.add_download)));
        add_btn.set_child(Some(&add_btn_box));
        header.pack_start(&add_btn);

        let torrent_btn = gtk4::Button::builder()
            .icon_name("document-open-symbolic")
            .tooltip_text(tr.add_torrent)
            .build();
        let resume_all_btn = gtk4::Button::builder()
            .icon_name("media-playback-start-symbolic")
            .tooltip_text(tr.resume_all)
            .build();
        let pause_all_btn = gtk4::Button::builder()
            .icon_name("media-playback-pause-symbolic")
            .tooltip_text(tr.pause_all)
            .build();
        let clear_btn = gtk4::Button::builder()
            .icon_name("edit-clear-all-symbolic")
            .tooltip_text(tr.clear_completed)
            .build();
        header.pack_start(&torrent_btn);
        header.pack_start(&resume_all_btn);
        header.pack_start(&pause_all_btn);
        header.pack_start(&clear_btn);

        let search_toggle = gtk4::ToggleButton::builder()
            .icon_name("system-search-symbolic")
            .tooltip_text(tr.search_placeholder)
            .build();
        let extensions_btn = gtk4::Button::builder()
            .tooltip_text(tr.extensions_dialog_title)
            .build();
        let ext_btn_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        ext_btn_box.append(&gtk4::Image::from_icon_name("application-x-addon-symbolic"));
        ext_btn_box.append(&gtk4::Label::new(Some(tr.extensions_btn)));
        extensions_btn.set_child(Some(&ext_btn_box));
        let settings_btn = gtk4::Button::builder()
            .icon_name("emblem-system-symbolic")
            .tooltip_text(tr.settings)
            .build();
        let quit_btn = gtk4::Button::builder()
            .icon_name("application-exit-symbolic")
            .tooltip_text(format!("{} (Ctrl+Q)", tr.quit_app))
            .action_name("app.quit")
            .build();
        header.pack_end(&quit_btn);
        header.pack_end(&settings_btn);
        header.pack_end(&extensions_btn);
        header.pack_end(&search_toggle);
        content_toolbar.add_top_bar(&header);

        let search_bar = gtk4::SearchBar::new();
        let search_entry = gtk4::SearchEntry::builder()
            .placeholder_text(tr.search_placeholder)
            .width_chars(32)
            .build();
        search_bar.set_child(Some(&search_entry));
        search_bar.connect_entry(&search_entry);
        search_toggle
            .bind_property("active", &search_bar, "search-mode-enabled")
            .bidirectional()
            .build();

        let main_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        main_vbox.append(&search_bar);

        // Downloads stack (List vs Empty State)
        let list_stack = gtk4::Stack::new();
        list_stack.set_vexpand(true);

        let empty_page = adw::StatusPage::builder()
            .icon_name("folder-download-symbolic")
            .title(tr.empty_title)
            .description(tr.empty_subtitle)
            .build();
        let empty_add_btn = gtk4::Button::builder()
            .label(tr.add_download)
            .halign(gtk4::Align::Center)
            .css_classes(["pill", "sadeem-primary-btn"])
            .build();
        empty_page.set_child(Some(&empty_add_btn));
        list_stack.add_named(&empty_page, Some("empty"));

        let downloads_list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::Single)
            .css_classes(["boxed-list"])
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(14)
            .margin_end(14)
            .build();
        let list_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vexpand(true)
            .child(&downloads_list)
            .build();
        list_stack.add_named(&list_scroll, Some("list"));
        main_vbox.append(&list_stack);

        // --- Live Inspector Panel (Segment Bars + Speed Sparkline + Torrent Info) ---
        let inspector_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .margin_top(6)
            .margin_bottom(8)
            .margin_start(14)
            .margin_end(14)
            .css_classes(["sadeem-inspector-card"])
            .visible(false)
            .build();

        let insp_head = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let insp_title = gtk4::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        let insp_meta = gtk4::Label::builder()
            .css_classes(["sadeem-dl-meta"])
            .build();
        insp_head.append(&insp_title);
        insp_head.append(&insp_meta);
        inspector_box.append(&insp_head);

        let insp_graphs_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(12)
            .homogeneous(true)
            .build();

        let seg_col = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        seg_col.append(
            &gtk4::Label::builder()
                .label(tr.segments_title)
                .xalign(0.0)
                .css_classes(["sadeem-dl-meta"])
                .build(),
        );
        let seg_drawing = gtk4::DrawingArea::builder()
            .content_height(34)
            .hexpand(true)
            .build();
        seg_col.append(&seg_drawing);

        let spd_col = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        spd_col.append(
            &gtk4::Label::builder()
                .label(tr.speed_graph_title)
                .xalign(0.0)
                .css_classes(["sadeem-dl-meta"])
                .build(),
        );
        let spd_drawing = gtk4::DrawingArea::builder()
            .content_height(34)
            .hexpand(true)
            .build();
        spd_col.append(&spd_drawing);

        insp_graphs_row.append(&seg_col);
        insp_graphs_row.append(&spd_col);
        inspector_box.append(&insp_graphs_row);

        let insp_torrent_lbl = gtk4::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .visible(false)
            .css_classes(["sadeem-dl-meta"])
            .build();
        inspector_box.append(&insp_torrent_lbl);
        main_vbox.append(&inspector_box);

        // --- Bottom Status Bar (calm and clean — no technical IP/Flatpak clutter) ---
        let status_bar = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(14)
            .css_classes(["sadeem-status-bar"])
            .build();
        let status_speed_lbl = gtk4::Label::new(Some("↓ 0 B/s  ·  ↑ 0 B/s"));
        let status_active_lbl = gtk4::Label::builder().hexpand(true).xalign(0.0).build();
        status_bar.append(&status_speed_lbl);
        status_bar.append(&status_active_lbl);
        main_vbox.append(&status_bar);

        content_toolbar.set_content(Some(&main_vbox));
        let content_page = adw::NavigationPage::new(&content_toolbar, tr.app_name);
        split_view.set_content(Some(&content_page));
        window.set_content(Some(&split_view));

        // Shared item cache for Cairo drawing areas
        let inspected_item: Rc<RefCell<Option<DownloadItem>>> = Rc::new(RefCell::new(None));

        // Draw parallel segment progress bars (IDM style, calm Libadwaita palette + #7a1c33 fill)
        {
            let inspected_item = inspected_item.clone();
            seg_drawing.set_draw_func(move |_area, cr, w, h| {
                let w = w as f64;
                let h = h as f64;
                cr.set_source_rgba(0.5, 0.5, 0.55, 0.16);
                let _ = cr.rectangle(0.0, 4.0, w, h - 8.0);
                let _ = cr.fill();

                if let Some(ref item) = *inspected_item.borrow() {
                    if !item.segments.is_empty() {
                        let total = item.total_bytes.unwrap_or(1).max(1) as f64;
                        for seg in &item.segments {
                            let sx = (seg.start as f64 / total) * w;
                            let sw = (seg.downloaded as f64 / total) * w;
                            if sw > 0.5 {
                                cr.set_source_rgba(0.478, 0.110, 0.200, if seg.active { 0.95 } else { 0.72 });
                                let _ = cr.rectangle(sx, 4.0, sw.max(1.5), h - 8.0);
                                let _ = cr.fill();
                            }
                            // Subtle segment divider
                            cr.set_source_rgba(0.0, 0.0, 0.0, 0.25);
                            cr.set_line_width(1.0);
                            cr.move_to(sx, 4.0);
                            cr.line_to(sx, h - 4.0);
                            let _ = cr.stroke();
                        }
                    } else {
                        let frac = item.progress_fraction();
                        cr.set_source_rgba(0.478, 0.110, 0.200, 0.85);
                        let _ = cr.rectangle(0.0, 4.0, w * frac, h - 8.0);
                        let _ = cr.fill();
                    }
                }
            });
        }

        // Draw smooth speed sparkline graph
        {
            let inspected_item = inspected_item.clone();
            spd_drawing.set_draw_func(move |_area, cr, w, h| {
                let w = w as f64;
                let h = h as f64;
                cr.set_source_rgba(0.5, 0.5, 0.55, 0.12);
                let _ = cr.rectangle(0.0, 2.0, w, h - 4.0);
                let _ = cr.fill();

                if let Some(ref item) = *inspected_item.borrow() {
                    let hist = &item.speed_history;
                    if hist.len() >= 2 {
                        let max_v = hist.iter().copied().max().unwrap_or(1).max(1) as f64;
                        let step = w / (hist.len() - 1) as f64;
                        cr.new_path();
                        for (i, &v) in hist.iter().enumerate() {
                            let x = i as f64 * step;
                            let y = h - 4.0 - ((v as f64 / max_v) * (h - 8.0));
                            if i == 0 {
                                cr.move_to(x, y);
                            } else {
                                cr.line_to(x, y);
                            }
                        }
                        cr.set_source_rgba(0.62, 0.16, 0.28, 0.95);
                        cr.set_line_width(2.0);
                        let _ = cr.stroke();
                    }
                }
            });
        }

        // Row widget map to avoid full ListBox rebuild flicker on 250ms ticks
        let rendered_order: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let row_widgets: Rc<RefCell<std::collections::HashMap<String, RowHandles>>> =
            Rc::new(RefCell::new(std::collections::HashMap::new()));

        let refresh_ui = {
            let manager = manager.clone();
            let selected_category = selected_category.clone();
            let selected_download_id = selected_download_id.clone();
            let search_query = search_query.clone();
            let downloads_list = downloads_list.clone();
            let list_stack = list_stack.clone();
            let rendered_order = rendered_order.clone();
            let row_widgets = row_widgets.clone();
            let cat_badges = cat_badges.clone();
            let status_speed_lbl = status_speed_lbl.clone();
            let status_active_lbl = status_active_lbl.clone();
            let inspector_box = inspector_box.clone();
            let insp_title = insp_title.clone();
            let insp_meta = insp_meta.clone();
            let insp_torrent_lbl = insp_torrent_lbl.clone();
            let inspected_item = inspected_item.clone();
            let seg_drawing = seg_drawing.clone();
            let spd_drawing = spd_drawing.clone();
            let window_ref = window.clone();

            Rc::new(move || {
                let all_items = manager.list_downloads();
                let (dl_bps, ul_bps) = manager.total_speed_bps();
                let active_n = manager.active_count();
                status_speed_lbl.set_text(&format!(
                    "↓ {}  ·  ↑ {}",
                    format_speed(dl_bps),
                    format_speed(ul_bps)
                ));
                status_active_lbl.set_text(&format!("{}: {active_n} / {}", tr.cat_active, all_items.len()));

                // Update sidebar counts (hide zero badges to keep sidebar uncluttered)
                for (cat, badge) in &cat_badges {
                    let count = all_items.iter().filter(|i| matches_category(i, *cat)).count();
                    badge.set_text(&count.to_string());
                    badge.set_visible(count > 0);
                }

                let cur_cat = *selected_category.borrow();
                let q = search_query.borrow().to_lowercase();
                let filtered: Vec<DownloadItem> = all_items
                    .iter()
                    .filter(|i| matches_category(i, cur_cat))
                    .filter(|i| {
                        q.is_empty()
                            || i.filename.to_lowercase().contains(&q)
                            || i.url.to_lowercase().contains(&q)
                    })
                    .cloned()
                    .collect();

                if filtered.is_empty() {
                    list_stack.set_visible_child_name("empty");
                } else {
                    list_stack.set_visible_child_name("list");
                }

                let new_ids: Vec<String> = filtered.iter().map(|i| i.id.clone()).collect();
                let structure_changed = *rendered_order.borrow() != new_ids;

                if structure_changed {
                    while let Some(child) = downloads_list.first_child() {
                        downloads_list.remove(&child);
                    }
                    row_widgets.borrow_mut().clear();
                    for item in &filtered {
                        let handles = build_download_row(
                            item,
                            manager.clone(),
                            &window_ref,
                            tr,
                        );
                        downloads_list.append(&handles.row);
                        row_widgets.borrow_mut().insert(item.id.clone(), handles);
                    }
                    *rendered_order.borrow_mut() = new_ids;
                } else {
                    let map = row_widgets.borrow();
                    for item in &filtered {
                        if let Some(h) = map.get(&item.id) {
                            update_download_row(h, item, tr);
                        }
                    }
                }

                // Show live segment/speed inspector only for actively transferring items
                let sel_id = selected_download_id.borrow().clone();
                let is_active_status = |s: DownloadStatus| {
                    matches!(
                        s,
                        DownloadStatus::Downloading
                            | DownloadStatus::Probing
                            | DownloadStatus::Merging
                            | DownloadStatus::Seeding
                    )
                };
                let insp_target = sel_id
                    .as_deref()
                    .and_then(|id| all_items.iter().find(|i| i.id == id && is_active_status(i.status)))
                    .or_else(|| filtered.iter().find(|i| is_active_status(i.status)))
                    .cloned();

                if let Some(ref item) = insp_target {
                    inspector_box.set_visible(true);
                    insp_title.set_text(&item.filename);
                    let res_str = if item.resumable {
                        tr.resumable_yes
                    } else {
                        tr.resumable_no
                    };
                    let conn_active = item.segments.iter().filter(|s| s.active).count();
                    let meta_str = match item.kind {
                        DownloadKind::Torrent => {
                            if let Some(ref ti) = item.torrent_info {
                                format!(
                                    "{}: {} · {}: {:.2} · ↑ {}",
                                    tr.torrent_peers_label,
                                    ti.seeders + ti.leechers,
                                    tr.torrent_ratio_label,
                                    ti.ratio,
                                    format_speed(ti.upload_speed_bps)
                                )
                            } else {
                                res_str.to_string()
                            }
                        }
                        _ => format!(
                            "{} · {}: {}/{}",
                            res_str,
                            tr.connections_label,
                            conn_active.max(if item.status == DownloadStatus::Downloading { 1 } else { 0 }),
                            item.connections
                        ),
                    };
                    insp_meta.set_text(&meta_str);

                    if let Some(ref ti) = item.torrent_info {
                        insp_torrent_lbl.set_visible(true);
                        let files_summary = ti
                            .files
                            .iter()
                            .take(4)
                            .map(|f| {
                                let pct = if f.length > 0 {
                                    (f.downloaded as f64 / f.length as f64 * 100.0).min(100.0)
                                } else {
                                    0.0
                                };
                                format!("• {} ({:.0}%)", f.name, pct)
                            })
                            .collect::<Vec<_>>()
                            .join("   ");
                        insp_torrent_lbl.set_text(&format!(
                            "Hash: {}  {}",
                            &ti.info_hash[..ti.info_hash.len().min(16)],
                            files_summary
                        ));
                    } else {
                        insp_torrent_lbl.set_visible(false);
                    }
                    *inspected_item.borrow_mut() = Some(item.clone());
                    seg_drawing.queue_draw();
                    spd_drawing.queue_draw();
                } else {
                    inspector_box.set_visible(false);
                    *inspected_item.borrow_mut() = None;
                }
            })
        };

        // Category selection
        {
            let selected_category = selected_category.clone();
            let refresh_ui = refresh_ui.clone();
            let cats_vec: Vec<Category> = categories.iter().map(|c| c.0).collect();
            cat_list.connect_row_selected(move |_, row_opt| {
                if let Some(row) = row_opt {
                    let idx = row.index() as usize;
                    if let Some(&cat) = cats_vec.get(idx) {
                        *selected_category.borrow_mut() = cat;
                        refresh_ui();
                    }
                }
            });
        }

        // Download row selection -> update inspector
        {
            let selected_download_id = selected_download_id.clone();
            let rendered_order = rendered_order.clone();
            let refresh_ui = refresh_ui.clone();
            downloads_list.connect_row_selected(move |_, row_opt| {
                if let Some(row) = row_opt {
                    let idx = row.index() as usize;
                    let id = rendered_order.borrow().get(idx).cloned();
                    *selected_download_id.borrow_mut() = id;
                    refresh_ui();
                }
            });
        }

        // Search filter
        {
            let search_query = search_query.clone();
            let refresh_ui = refresh_ui.clone();
            search_entry.connect_search_changed(move |entry| {
                *search_query.borrow_mut() = entry.text().to_string();
                refresh_ui();
            });
        }

        // Header button callbacks
        for btn in [&add_btn, &empty_add_btn] {
            let win = window.clone();
            let manager = manager.clone();
            let rt = rt.clone();
            btn.connect_clicked(move |_| {
                show_add_dialog(&win, manager.clone(), rt.clone(), tr, None);
            });
        }

        {
            let win = window.clone();
            let manager = manager.clone();
            let rt = rt.clone();
            torrent_btn.connect_clicked(move |_| {
                let mut pre = AddDownloadRequest::new_url("");
                pre.kind = Some(DownloadKind::Torrent);
                show_add_dialog(&win, manager.clone(), rt.clone(), tr, Some(pre));
            });
        }

        {
            let manager = manager.clone();
            resume_all_btn.connect_clicked(move |_| manager.resume_all());
        }
        {
            let manager = manager.clone();
            pause_all_btn.connect_clicked(move |_| manager.pause_all());
        }
        {
            let manager = manager.clone();
            clear_btn.connect_clicked(move |_| manager.clear_completed());
        }
        {
            let win = window.clone();
            let manager = manager.clone();
            extensions_btn.connect_clicked(move |_| {
                show_extensions_dialog(&win, manager.clone(), tr, lang, true);
            });
        }
        {
            let win = window.clone();
            let manager = manager.clone();
            let rt = rt.clone();
            settings_btn.connect_clicked(move |_| {
                show_settings_dialog(&win, manager.clone(), rt.clone(), tr);
            });
        }

        // Keyboard shortcuts
        {
            let key_ctrl = gtk4::EventControllerKey::new();
            let win = window.clone();
            let manager = manager.clone();
            let rt = rt.clone();
            let search_toggle = search_toggle.clone();
            key_ctrl.connect_key_pressed(move |_, key, _, mods| {
                if mods.contains(gtk4::gdk::ModifierType::CONTROL_MASK) {
                    match key {
                        gtk4::gdk::Key::n | gtk4::gdk::Key::N => {
                            show_add_dialog(&win, manager.clone(), rt.clone(), tr, None);
                            return gtk4::glib::Propagation::Stop;
                        }
                        gtk4::gdk::Key::f | gtk4::gdk::Key::F => {
                            search_toggle.set_active(!search_toggle.is_active());
                            return gtk4::glib::Propagation::Stop;
                        }
                        gtk4::gdk::Key::comma => {
                            show_settings_dialog(&win, manager.clone(), rt.clone(), tr);
                            return gtk4::glib::Propagation::Stop;
                        }
                        _ => {}
                    }
                }
                gtk4::glib::Propagation::Proceed
            });
            window.add_controller(key_ctrl);
        }

        // Hide to background instead of quitting when minimize_to_background is enabled
        {
            let manager = manager.clone();
            window.connect_close_request(move |win| {
                if manager.settings().minimize_to_background {
                    win.set_visible(false);
                    gtk4::glib::Propagation::Stop
                } else {
                    gtk4::glib::Propagation::Proceed
                }
            });
        }

        // Subscribe to manager events and drive smooth UI updates
        {
            let mut rx = manager.subscribe();
            let refresh_ui = refresh_ui.clone();
            let win = window.clone();
            let app_c = app.clone();
            let manager_c = manager.clone();
            let rt_c = rt.clone();

            gtk4::glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
                let mut need_refresh = false;
                loop {
                    match rx.try_recv() {
                        Ok(ManagerEvent::Changed) => {
                            need_refresh = true;
                        }
                        Ok(ManagerEvent::FocusWindow) => {
                            win.present();
                        }
                        Ok(ManagerEvent::OpenAddDialog(req)) => {
                            win.present();
                            show_add_dialog(&win, manager_c.clone(), rt_c.clone(), tr, Some(req));
                        }
                        Ok(ManagerEvent::Completed { filename, .. }) => {
                            need_refresh = true;
                            if manager_c.settings().notify_on_complete {
                                let notif = gtk4::gio::Notification::new(tr.download_complete_notif);
                                notif.set_body(Some(&filename));
                                app_c.send_notification(Some("dl-complete"), &notif);
                            }
                        }
                        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                            need_refresh = true;
                        }
                        Err(_) => break,
                    }
                }
                if need_refresh {
                    refresh_ui();
                }
                gtk4::glib::ControlFlow::Continue
            });
        }

        refresh_ui();
        Self { window }
    }
}

struct RowHandles {
    row: gtk4::ListBoxRow,
    title: gtk4::Label,
    meta: gtk4::Label,
    status_badge: gtk4::Label,
    progress: gtk4::ProgressBar,
    toggle_btn: gtk4::Button,
    open_btn: gtk4::Button,
}

fn build_download_row(
    item: &DownloadItem,
    manager: Arc<DownloadManager>,
    window: &adw::ApplicationWindow,
    tr: &'static Strings,
) -> RowHandles {
    let row = gtk4::ListBoxRow::new();
    let outer = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .css_classes(["sadeem-dl-row"])
        .build();

    let icon_name = match item.category {
        Category::Video => "video-x-generic-symbolic",
        Category::Audio => "audio-x-generic-symbolic",
        Category::Torrent => "network-transmit-receive-symbolic",
        Category::Programs => "application-x-executable-symbolic",
        Category::Archives => "package-x-generic-symbolic",
        Category::Documents => "x-office-document-symbolic",
        Category::Images => "image-x-generic-symbolic",
        _ => "folder-download-symbolic",
    };
    let icon = gtk4::Image::builder()
        .icon_name(icon_name)
        .pixel_size(26)
        .valign(gtk4::Align::Center)
        .build();
    outer.append(&icon);

    let mid = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(5)
        .hexpand(true)
        .build();

    let top_line = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let title = gtk4::Label::builder()
        .label(&item.filename)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::Middle)
        .css_classes(["sadeem-dl-title"])
        .build();
    let status_badge = gtk4::Label::builder()
        .css_classes(["sadeem-badge"])
        .build();
    top_line.append(&title);
    top_line.append(&status_badge);
    mid.append(&top_line);

    let progress = gtk4::ProgressBar::builder()
        .css_classes(["sadeem-dl-progress"])
        .build();
    mid.append(&progress);

    let meta = gtk4::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .css_classes(["sadeem-dl-meta"])
        .build();
    mid.append(&meta);
    outer.append(&mid);

    let actions = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk4::Align::Center)
        .build();

    let toggle_btn = gtk4::Button::builder().css_classes(["flat"]).build();
    let open_btn = gtk4::Button::builder()
        .icon_name("folder-open-symbolic")
        .tooltip_text(tr.open_folder)
        .css_classes(["flat"])
        .build();

    // Clean overflow menu for Copy URL, Refresh Expired URL, Remove from List, Delete with File
    let pop_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(2)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(4)
        .margin_end(4)
        .build();
    let popover = gtk4::Popover::builder().child(&pop_box).build();

    let show_folder_btn = gtk4::Button::builder()
        .label(tr.open_folder)
        .css_classes(["flat"])
        .build();
    let copy_btn = gtk4::Button::builder()
        .label(tr.copy_url)
        .css_classes(["flat"])
        .build();
    let refresh_btn = gtk4::Button::builder()
        .label(tr.refresh_url)
        .css_classes(["flat"])
        .build();
    let del_btn = gtk4::Button::builder()
        .label(tr.remove)
        .css_classes(["flat"])
        .build();
    let del_files_btn = gtk4::Button::builder()
        .label(tr.remove_with_files)
        .css_classes(["flat", "destructive-action"])
        .build();

    pop_box.append(&show_folder_btn);
    pop_box.append(&copy_btn);
    if item.kind == DownloadKind::Http {
        pop_box.append(&refresh_btn);
    }
    pop_box.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
    pop_box.append(&del_btn);
    pop_box.append(&del_files_btn);

    let more_btn = gtk4::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .popover(&popover)
        .css_classes(["flat"])
        .build();

    actions.append(&toggle_btn);
    actions.append(&open_btn);
    actions.append(&more_btn);
    outer.append(&actions);
    row.set_child(Some(&outer));

    let id = item.id.clone();
    {
        let manager = manager.clone();
        let id = id.clone();
        toggle_btn.connect_clicked(move |_| {
            if let Some(cur) = manager.get_download(&id) {
                if cur.status.is_active() || cur.status == DownloadStatus::Queued {
                    manager.pause_download(&id);
                } else {
                    manager.resume_download(&id);
                }
            }
        });
    }

    {
        let manager = manager.clone();
        let id = id.clone();
        open_btn.connect_clicked(move |_| {
            if let Some(cur) = manager.get_download(&id) {
                let target = if cur.status == DownloadStatus::Completed && Path::new(&cur.final_path).exists() {
                    cur.final_path.clone()
                } else {
                    cur.save_dir.clone()
                };
                let _ = std::process::Command::new("xdg-open").arg(&target).spawn();
            }
        });
    }

    {
        let manager = manager.clone();
        let id = id.clone();
        let popover = popover.clone();
        show_folder_btn.connect_clicked(move |_| {
            popover.popdown();
            if let Some(cur) = manager.get_download(&id) {
                let _ = std::process::Command::new("xdg-open").arg(&cur.save_dir).spawn();
            }
        });
    }

    {
        let manager = manager.clone();
        let id = id.clone();
        let popover = popover.clone();
        copy_btn.connect_clicked(move |_| {
            popover.popdown();
            if let Some(cur) = manager.get_download(&id) {
                if let Some(display) = gtk4::gdk::Display::default() {
                    display.clipboard().set_text(&cur.url);
                }
            }
        });
    }

    {
        let manager = manager.clone();
        let id = id.clone();
        let win = window.clone();
        let popover = popover.clone();
        refresh_btn.connect_clicked(move |_| {
            popover.popdown();
            show_refresh_url_dialog(&win, manager.clone(), &id, tr);
        });
    }

    {
        let manager = manager.clone();
        let id = id.clone();
        let popover = popover.clone();
        del_btn.connect_clicked(move |_| {
            popover.popdown();
            manager.remove_download(&id, false);
        });
    }

    {
        let manager = manager.clone();
        let id = id.clone();
        let popover = popover.clone();
        del_files_btn.connect_clicked(move |_| {
            popover.popdown();
            manager.remove_download(&id, true);
        });
    }

    let handles = RowHandles {
        row,
        title,
        meta,
        status_badge,
        progress,
        toggle_btn,
        open_btn,
    };
    update_download_row(&handles, item, tr);
    handles
}

fn update_download_row(h: &RowHandles, item: &DownloadItem, tr: &'static Strings) {
    h.title.set_text(&item.filename);
    h.progress.set_fraction(item.progress_fraction());

    let status_text = match item.status {
        DownloadStatus::Queued => tr.status_queued,
        DownloadStatus::Probing => tr.status_probing,
        DownloadStatus::Downloading => tr.status_downloading,
        DownloadStatus::Merging => tr.status_merging,
        DownloadStatus::Seeding => tr.status_seeding,
        DownloadStatus::Paused => tr.status_paused,
        DownloadStatus::Completed => tr.status_completed,
        DownloadStatus::Error => tr.status_error,
    };
    h.status_badge.set_text(status_text);

    if item.status == DownloadStatus::Completed {
        h.toggle_btn.set_visible(false);
        h.open_btn.set_icon_name("document-open-symbolic");
        h.open_btn.set_tooltip_text(Some(tr.open_file));
    } else {
        h.toggle_btn.set_visible(true);
        if item.status.is_active() || item.status == DownloadStatus::Queued {
            h.toggle_btn.set_icon_name("media-playback-pause-symbolic");
            h.toggle_btn.set_tooltip_text(Some(tr.pause));
        } else {
            h.toggle_btn.set_icon_name("media-playback-start-symbolic");
            h.toggle_btn.set_tooltip_text(Some(tr.resume));
        }
        h.open_btn.set_icon_name("folder-open-symbolic");
        h.open_btn.set_tooltip_text(Some(tr.open_folder));
    }

    if let Some(ref err) = item.error_message {
        h.meta.set_text(err);
        h.meta.add_css_class("sadeem-dl-error");
    } else {
        h.meta.remove_css_class("sadeem-dl-error");
        let total_str = item
            .total_bytes
            .map(format_bytes)
            .unwrap_or_else(|| "?".to_string());
        let pct = (item.progress_fraction() * 100.0).round() as u32;
        if item.status == DownloadStatus::Downloading || item.status == DownloadStatus::Seeding {
            h.meta.set_text(&format!(
                "{} / {} ({pct}%) · {} · ETA {}",
                format_bytes(item.downloaded_bytes),
                total_str,
                format_speed(item.speed_bps),
                format_eta(item.eta_secs)
            ));
        } else {
            h.meta.set_text(&format!(
                "{} / {} ({pct}%)",
                format_bytes(item.downloaded_bytes),
                total_str
            ));
        }
    }
}

fn show_refresh_url_dialog(
    parent: &adw::ApplicationWindow,
    manager: Arc<DownloadManager>,
    id: &str,
    tr: &'static Strings,
) {
    let dialog = adw::AlertDialog::builder()
        .heading(tr.refresh_url_title)
        .body(tr.refresh_url_desc)
        .build();
    let entry = gtk4::Entry::builder()
        .placeholder_text(tr.url_placeholder)
        .build();
    if let Some(it) = manager.get_download(id) {
        entry.set_text(&it.url);
    }
    dialog.set_extra_child(Some(&entry));
    dialog.add_response("cancel", tr.cancel);
    dialog.add_response("apply", tr.apply);
    dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);

    let id_owned = id.to_string();
    dialog.connect_response(None, move |_, resp| {
        if resp == "apply" {
            let new_url = entry.text().to_string();
            let _ = manager.refresh_download_url(&id_owned, new_url);
        }
    });
    dialog.present(Some(parent));
}

fn matches_category(item: &DownloadItem, cat: Category) -> bool {
    match cat {
        Category::All => true,
        Category::Active => item.status.is_active(),
        Category::Completed => item.status == DownloadStatus::Completed,
        Category::Queued => item.status == DownloadStatus::Queued || item.status == DownloadStatus::Paused,
        other => item.category == other,
    }
}
