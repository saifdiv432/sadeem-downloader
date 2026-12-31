mod add_dialog;
mod extensions_dialog;
mod i18n;
mod settings_dialog;
mod style;
mod window;

use gtk4::prelude::*;
use libadwaita as adw;
use sadeem_dl_core::{spawn_ipc_server, AddDownloadRequest, DownloadManager};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use tokio::runtime::Runtime;

const APP_ID: &str = "org.sadeem.Downloader";

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    let raw_args: Vec<String> = std::env::args().collect();
    let daemon_mode = raw_args.iter().any(|a| a == "--daemon");
    let url_args: Vec<String> = raw_args
        .iter()
        .skip(1)
        .filter(|a| !a.starts_with("--"))
        .cloned()
        .collect();

    let lang = i18n::detect_language();
    let tr = i18n::strings_for(lang);

    let rt = Arc::new(
        Runtime::new().expect("failed to start Tokio async runtime for Sadeem Downloader"),
    );
    let _rt_guard = rt.enter();
    let manager = DownloadManager::open_default().expect("failed to open Sadeem Downloader DB");

    // Start the universal localhost IPC server (127.0.0.1:17492) for Flatpak, RPM, DEB, AppImage & Wine browsers!
    let ipc_port = manager.settings().ipc_port;
    {
        let mgr_ipc = manager.clone();
        rt.spawn(async move {
            if let Err(err) = spawn_ipc_server(mgr_ipc, ipc_port).await {
                tracing::warn!("Could not bind IPC server on 127.0.0.1:{ipc_port}: {err}");
            }
        });
    }

    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gtk4::gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    let win_slot: Rc<RefCell<Option<window::MainWindow>>> = Rc::new(RefCell::new(None));
    let hold_guard: Rc<RefCell<Option<gtk4::gio::ApplicationHoldGuard>>> =
        Rc::new(RefCell::new(None));

    // Register real Quit action + Ctrl+Q shortcut so user can cleanly stop background daemon + UI
    {
        let quit_action = gtk4::gio::SimpleAction::new("quit", None);
        let app_weak = app.downgrade();
        let hold_c = hold_guard.clone();
        let win_c = win_slot.clone();
        quit_action.connect_activate(move |_, _| {
            if let Some(mw) = win_c.borrow_mut().take() {
                mw.window.destroy();
            }
            let _ = hold_c.borrow_mut().take();
            if let Some(app_ref) = app_weak.upgrade() {
                app_ref.quit();
            }
        });
        app.add_action(&quit_action);
        app.set_accels_for_action("app.quit", &["<Control>q"]);
    }

    // Load calm Sadeem Libadwaita CSS once on startup
    app.connect_startup(|_| {
        let provider = gtk4::CssProvider::new();
        provider.load_from_string(style::APP_CSS);
        if let Some(display) = gtk4::gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });

    {
        let manager = manager.clone();
        let rt = rt.clone();
        let win_slot = win_slot.clone();
        let hold_guard = hold_guard.clone();

        app.connect_command_line(move |app, cmdline| {
            let args: Vec<String> = cmdline
                .arguments()
                .into_iter()
                .skip(1)
                .filter_map(|os| os.into_string().ok())
                .collect();
            let is_daemon = args.iter().any(|a| a == "--daemon");
            let urls: Vec<String> = args
                .into_iter()
                .filter(|a| !a.starts_with("--"))
                .collect();

            if hold_guard.borrow().is_none() {
                *hold_guard.borrow_mut() = Some(app.hold());
            }

            if win_slot.borrow().is_none() {
                let mw = window::MainWindow::new(app, manager.clone(), rt.clone(), tr, lang);
                *win_slot.borrow_mut() = Some(mw);
            }

            if let Some(ref mw) = *win_slot.borrow() {
                if !is_daemon {
                    mw.window.present();
                    // Show the browser extension onboarding wizard automatically on first run
                    if !manager.settings().extension_onboarding_done && urls.is_empty() {
                        let win_c = mw.window.clone();
                        let mgr_c = manager.clone();
                        gtk4::glib::idle_add_local_once(move || {
                            extensions_dialog::show_extensions_dialog(&win_c, mgr_c, tr, lang, true);
                        });
                    }
                }
                for u in urls {
                    let mut req = AddDownloadRequest::new_url(u);
                    req.open_dialog = true;
                    mw.window.present();
                    add_dialog::show_add_dialog(&mw.window, manager.clone(), rt.clone(), tr, Some(req));
                }
            }
            0.into()
        });
    }

    let _ = (daemon_mode, url_args);
    app.run();
}
