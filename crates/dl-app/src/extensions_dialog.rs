use crate::i18n::Strings;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use sadeem_dl_core::DownloadManager;
use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct DetectedBrowser {
    pub id: String,
    pub display_name: String,
    pub is_firefox_family: bool,
    pub is_flatpak: bool,
    pub launch_cmd: Vec<String>,
}

pub fn resolve_extension_dir(is_firefox_family: bool) -> PathBuf {
    let folder = if is_firefox_family {
        "browser-extension-firefox"
    } else {
        "browser-extension"
    };
    let sys = PathBuf::from("/usr/share/sadeem-downloader").join(folder);
    if sys.exists() {
        return sys;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.join(folder))
        .unwrap_or(sys)
}

fn binary_exists(bin: &str) -> bool {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in path_var.split(':') {
            if PathBuf::from(dir).join(bin).is_file() {
                return true;
            }
        }
    }
    PathBuf::from("/usr/bin").join(bin).is_file()
}

fn list_installed_flatpaks() -> HashSet<String> {
    let mut set = HashSet::new();
    if let Ok(out) = Command::new("flatpak")
        .args(["list", "--app", "--columns=application"])
        .output()
    {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let id = line.trim();
                if !id.is_empty() {
                    set.insert(id.to_string());
                }
            }
        }
    }
    set
}

pub fn detect_installed_browsers() -> Vec<DetectedBrowser> {
    let mut found = Vec::new();
    let flatpaks = list_installed_flatpaks();

    // Native RPM / System browsers
    let native_specs: [(&str, &str, &str, bool); 9] = [
        ("firefox", "Firefox", "firefox", true),
        ("chrome", "Google Chrome", "google-chrome", false),
        ("chrome", "Google Chrome", "google-chrome-stable", false),
        ("chromium", "Chromium", "chromium", false),
        ("brave", "Brave", "brave-browser", false),
        ("edge", "Microsoft Edge", "microsoft-edge", false),
        ("vivaldi", "Vivaldi", "vivaldi", false),
        ("opera", "Opera", "opera", false),
        ("librewolf", "LibreWolf", "librewolf", true),
    ];

    let mut seen_native: HashSet<&str> = HashSet::new();
    for (id, name, bin, is_ff) in native_specs {
        if !seen_native.contains(id) && binary_exists(bin) {
            seen_native.insert(id);
            found.push(DetectedBrowser {
                id: id.to_string(),
                display_name: name.to_string(),
                is_firefox_family: is_ff,
                is_flatpak: false,
                launch_cmd: vec![bin.to_string()],
            });
        }
    }

    // Flatpak browsers
    let flatpak_specs: [(&str, &str, &str, bool); 9] = [
        ("firefox", "Firefox", "org.mozilla.firefox", true),
        ("chrome", "Google Chrome", "com.google.Chrome", false),
        ("chromium", "Chromium", "org.chromium.Chromium", false),
        ("brave", "Brave", "com.brave.Browser", false),
        ("edge", "Microsoft Edge", "com.microsoft.Edge", false),
        ("vivaldi", "Vivaldi", "com.vivaldi.Vivaldi", false),
        ("opera", "Opera", "com.opera.Opera", false),
        ("zen", "Zen Browser", "app.zen_browser.zen", true),
        ("librewolf", "LibreWolf", "io.gitlab.librewolf-community", true),
    ];

    for (id, name, app_id, is_ff) in flatpak_specs {
        if flatpaks.contains(app_id) {
            found.push(DetectedBrowser {
                id: id.to_string(),
                display_name: name.to_string(),
                is_firefox_family: is_ff,
                is_flatpak: true,
                launch_cmd: vec!["flatpak".to_string(), "run".to_string(), app_id.to_string()],
            });
        }
    }

    found
}

fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn resolve_signed_firefox_xpi() -> Option<PathBuf> {
    let sys = PathBuf::from("/usr/share/sadeem-downloader/sadeem-downloader@sadeem.os.xpi");
    if sys.is_file() {
        return Some(sys);
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.join("usr/share/sadeem-downloader/sadeem-downloader@sadeem.os.xpi"));
    dev.filter(|p| p.is_file())
}

fn launch_browser_setup(browser: &DetectedBrowser, port: u16, lang: &str) {
    let setup_url = if browser.is_firefox_family && resolve_signed_firefox_xpi().is_some() {
        format!("http://127.0.0.1:{port}/sadeem-downloader.xpi")
    } else {
        let ext_dir = resolve_extension_dir(browser.is_firefox_family);
        let target_path = if browser.is_firefox_family {
            ext_dir.join("manifest.json")
        } else {
            ext_dir
        };
        let path_str = target_path.to_string_lossy().to_string();

        // Copy exact path to clipboard so Step 3 takes a single Ctrl+V
        if let Some(display) = gtk4::gdk::Display::default() {
            display.clipboard().set_text(&path_str);
        }

        format!(
            "http://127.0.0.1:{port}/setup?browser={}&lang={}&path={}",
            percent_encode_query(&browser.id),
            percent_encode_query(lang),
            percent_encode_query(&path_str)
        )
    };

    if let Some((bin, rest)) = browser.launch_cmd.split_first() {
        let mut cmd = Command::new(bin);
        for arg in rest {
            cmd.arg(arg);
        }
        cmd.arg(&setup_url);
        let _ = cmd.spawn();
    } else {
        let _ = Command::new("xdg-open").arg(&setup_url).spawn();
    }
}

pub fn show_extensions_dialog(
    parent: &impl IsA<gtk4::Widget>,
    manager: Arc<DownloadManager>,
    tr: &'static Strings,
    lang: &'static str,
    mark_onboarding_done: bool,
) {
    let dialog = adw::Dialog::builder()
        .title(tr.extensions_dialog_title)
        .content_width(540)
        .content_height(520)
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
        .spacing(14)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(18)
        .margin_end(18)
        .build();

    // Hero description
    let hero_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .build();
    let hero_icon = gtk4::Image::builder()
        .icon_name("application-x-addon-symbolic")
        .pixel_size(36)
        .valign(gtk4::Align::Start)
        .build();
    let hero_text = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    hero_text.append(
        &gtk4::Label::builder()
            .label(tr.extensions_dialog_heading)
            .xalign(0.0)
            .wrap(true)
            .css_classes(["title-3"])
            .build(),
    );
    hero_text.append(
        &gtk4::Label::builder()
            .label(tr.extensions_dialog_desc)
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label"])
            .build(),
    );
    hero_box.append(&hero_icon);
    hero_box.append(&hero_text);
    content.append(&hero_box);

    // Live connection status banner
    let status_group = adw::PreferencesGroup::new();
    let conn_row = adw::ActionRow::builder()
        .title(tr.ext_connection_title)
        .subtitle(if manager.is_extension_connected() {
            tr.ext_status_connected
        } else {
            tr.ext_status_waiting
        })
        .build();
    let conn_badge = gtk4::Label::builder()
        .valign(gtk4::Align::Center)
        .label(if manager.is_extension_connected() { "✓" } else { "…" })
        .css_classes(if manager.is_extension_connected() {
            vec!["sadeem-badge", "sadeem-badge-ok"]
        } else {
            vec!["sadeem-badge"]
        })
        .build();
    conn_row.add_suffix(&conn_badge);
    status_group.add(&conn_row);
    content.append(&status_group);

    // Detected browsers list
    let browsers_group = adw::PreferencesGroup::builder()
        .title(tr.detected_browsers_title)
        .build();

    let port = manager.settings().ipc_port;
    let browsers = detect_installed_browsers();
    if browsers.is_empty() {
        let row = adw::ActionRow::builder()
            .title(tr.no_browser_detected)
            .subtitle(tr.open_ext_folder_hint)
            .build();
        browsers_group.add(&row);
    } else {
        for browser in browsers {
            let sub = if browser.is_flatpak {
                "Flatpak"
            } else {
                tr.browser_source_system
            };
            let row = adw::ActionRow::builder()
                .title(&browser.display_name)
                .subtitle(sub)
                .build();
            let install_btn = gtk4::Button::builder()
                .label(tr.install_in_browser_btn)
                .valign(gtk4::Align::Center)
                .css_classes(["sadeem-primary-btn"])
                .build();
            let b_clone = browser.clone();
            install_btn.connect_clicked(move |_| {
                launch_browser_setup(&b_clone, port, lang);
            });
            row.add_suffix(&install_btn);
            browsers_group.add(&row);
        }
    }
    content.append(&browsers_group);

    // Manual / Other browsers folder shortcuts (AppImage, Wine, custom browsers)
    let other_group = adw::PreferencesGroup::builder()
        .title(tr.other_browsers_title)
        .build();

    let chromium_row = adw::ActionRow::builder()
        .title("Chrome / Edge / Brave / Chromium / Vivaldi")
        .subtitle(tr.open_ext_folder_hint)
        .build();
    let open_cr_btn = gtk4::Button::builder()
        .label(tr.open_ext_folder)
        .valign(gtk4::Align::Center)
        .build();
    open_cr_btn.connect_clicked(move |_| {
        let p = resolve_extension_dir(false);
        let _ = Command::new("xdg-open").arg(&p).spawn();
    });
    chromium_row.add_suffix(&open_cr_btn);
    other_group.add(&chromium_row);

    let ff_row = adw::ActionRow::builder()
        .title("Firefox / Zen / LibreWolf")
        .subtitle(tr.open_ext_folder_hint)
        .build();
    let open_ff_btn = gtk4::Button::builder()
        .label(tr.open_ext_folder)
        .valign(gtk4::Align::Center)
        .build();
    open_ff_btn.connect_clicked(move |_| {
        let p = resolve_extension_dir(true);
        let _ = Command::new("xdg-open").arg(&p).spawn();
    });
    ff_row.add_suffix(&open_ff_btn);
    other_group.add(&ff_row);
    content.append(&other_group);

    scroll.set_child(Some(&content));
    toolbar_view.set_content(Some(&scroll));

    // Bottom Done button
    let bottom_bar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .halign(gtk4::Align::End)
        .margin_top(10)
        .margin_bottom(12)
        .margin_start(16)
        .margin_end(16)
        .build();
    let done_btn = gtk4::Button::builder()
        .label(tr.done_btn)
        .build();
    bottom_bar.append(&done_btn);
    toolbar_view.add_bottom_bar(&bottom_bar);
    dialog.set_child(Some(&toolbar_view));

    {
        let dialog_c = dialog.clone();
        done_btn.connect_clicked(move |_| {
            dialog_c.close();
        });
    }

    if mark_onboarding_done {
        let manager_c = manager.clone();
        dialog.connect_closed(move |_| {
            let mut st = manager_c.settings();
            if !st.extension_onboarding_done {
                st.extension_onboarding_done = true;
                let _ = manager_c.update_settings(st);
            }
        });
    }

    // Live-poll extension connection state while dialog is open
    {
        let dialog_weak = dialog.downgrade();
        let manager_c = manager.clone();
        let conn_row_c = conn_row.clone();
        let conn_badge_c = conn_badge.clone();
        gtk4::glib::timeout_add_local(std::time::Duration::from_millis(1000), move || {
            if dialog_weak.upgrade().is_none() {
                return gtk4::glib::ControlFlow::Break;
            }
            if manager_c.is_extension_connected() {
                conn_row_c.set_subtitle(tr.ext_status_connected);
                conn_badge_c.set_text("✓");
                conn_badge_c.add_css_class("sadeem-badge-ok");
            } else {
                conn_row_c.set_subtitle(tr.ext_status_waiting);
                conn_badge_c.set_text("…");
                conn_badge_c.remove_css_class("sadeem-badge-ok");
            }
            gtk4::glib::ControlFlow::Continue
        });
    }

    dialog.present(Some(parent));
}
