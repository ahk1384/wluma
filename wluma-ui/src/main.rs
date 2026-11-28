mod charts;
mod config;
mod ipc;
mod service;
mod shortcuts;
mod tray;
mod ui_dashboard;
mod ui_learning;
mod ui_power;
mod ui_system;
mod ui_tuning;

use gtk4::prelude::*;
use gtk4::{gio, glib, ScrolledWindow};
use libadwaita as adw;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

const APP_ID: &str = "com.github.wluma.ui";

fn main() -> glib::ExitCode {
    let start_in_tray = std::env::args().any(|a| a == "--tray" || a == "--minimized");

    let app = adw::Application::builder().application_id(APP_ID).build();

    app.connect_startup(|_| {
        adw::init().expect("Failed to initialize libadwaita");
    });

    app.connect_activate(move |app| {
        if let Some(win) = app.active_window() {
            if !start_in_tray {
                win.present();
            }
            return;
        }
        build_ui(app, start_in_tray);
    });

    // Pass empty args to GTK so custom --tray flag doesn't trigger GTK unknown-option error
    app.run_with_args::<&str>(&[])
}

fn build_ui(app: &adw::Application, start_in_tray: bool) {
    let toast_overlay = adw::ToastOverlay::new();
    let toast_overlay_ref = toast_overlay.clone();
    let toast_cb: Rc<dyn Fn(&str)> = Rc::new(move |msg: &str| {
        let toast = adw::Toast::new(msg);
        toast.set_timeout(3);
        toast_overlay_ref.add_toast(toast);
    });

    let loaded_cfg = config::load().unwrap_or_else(|err| {
        eprintln!("wluma-ui: failed to load config.toml: {err:#}");
        Default::default()
    });
    let cfg = Rc::new(RefCell::new(loaded_cfg));

    let view_stack = adw::ViewStack::new();
    let dashboard = Rc::new(ui_dashboard::DashboardView::new(toast_cb.clone()));

    let dash_for_reload = dashboard.clone();
    let cfg_for_reload = cfg.clone();
    let on_saved: Rc<dyn Fn()> = Rc::new(move || {
        if let Ok(fresh) = config::load() {
            *cfg_for_reload.borrow_mut() = fresh;
        }
        if let Ok(snap) = ipc::fetch_status() {
            dash_for_reload.update(Some(&snap));
        }
    });

    let power_view = ui_power::PowerView::new(cfg.clone(), toast_cb.clone(), on_saved.clone());
    let tuning_view = ui_tuning::TuningView::new(cfg.clone(), toast_cb.clone(), on_saved.clone());
    let learning_view = ui_learning::LearningView::new(cfg.clone(), toast_cb.clone());

    let (shortcut_tx, shortcut_rx) = mpsc::channel();
    let rebind_tx = shortcuts::spawn_portal_shortcuts(shortcut_tx);
    let toast_sc = toast_cb.clone();
    let rebind_shortcuts: Rc<dyn Fn()> = Rc::new(move || {
        if rebind_tx.send(()).is_err() {
            toast_sc("Portal GlobalShortcuts is unavailable on this session");
        } else {
            toast_sc("Requested desktop shortcut configuration dialog");
        }
    });
    let system_view = ui_system::SystemView::new(cfg.clone(), toast_cb.clone(), rebind_shortcuts);

    let add_tab = |widget: &gtk4::Box, name: &str, title: &str, icon: &str| {
        let scroll = ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .child(widget)
            .build();
        let page = view_stack.add_titled(&scroll, Some(name), title);
        page.set_icon_name(Some(icon));
    };

    add_tab(&dashboard.root, "dashboard", "Dashboard", "display-brightness-symbolic");
    add_tab(&power_view.root, "power", "Power & Profiles", "battery-good-symbolic");
    add_tab(&tuning_view.root, "tuning", "Tuning & Rules", "preferences-other-symbolic");
    add_tab(&learning_view.root, "learning", "Learning", "view-list-symbolic");
    add_tab(&system_view.root, "system", "System", "emblem-system-symbolic");

    let switcher_bar = adw::ViewSwitcher::new();
    switcher_bar.set_stack(Some(&view_stack));
    switcher_bar.set_policy(adw::ViewSwitcherPolicy::Wide);

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&switcher_bar));

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&view_stack));
    toast_overlay.set_child(Some(&toolbar_view));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("wluma")
        .default_width(920)
        .default_height(680)
        .content(&toast_overlay)
        .build();

    // Tray icon
    let (tray_tx, tray_rx) = mpsc::channel();
    let tray_handle = tray::spawn_tray(tray_tx);

    // Hide to tray when closed if tray is active
    let has_tray = tray_handle.is_some();
    window.connect_close_request(move |win| {
        if has_tray {
            win.set_visible(false);
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });

    // Quit action (Ctrl+Q)
    let quit_action = gio::SimpleAction::new("quit", None);
    {
        let app_weak = app.downgrade();
        quit_action.connect_activate(move |_, _| {
            if let Some(a) = app_weak.upgrade() {
                a.quit();
            }
        });
    }
    app.add_action(&quit_action);
    app.set_accels_for_action("app.quit", &["<Primary>q"]);

    // Hold application alive while running in tray
    let _hold_guard = app.hold();
    let _keep_guard = Box::leak(Box::new(_hold_guard));

    // IPC live watcher
    let (watch_tx, watch_rx) = mpsc::channel();
    ipc::spawn_watcher(watch_tx);

    // Initial synchronous snapshot fetch if available
    if let Ok(snap) = ipc::fetch_status() {
        dashboard.update(Some(&snap));
        tuning_view.update_outputs_from_snapshot(Some(&snap));
        learning_view.update_outputs_from_snapshot(Some(&snap));
    } else {
        dashboard.update(None);
    }

    // Main UI event poll loop (processes IPC snapshots, Tray actions, GlobalShortcut events)
    let app_weak = app.downgrade();
    let win_weak = window.downgrade();
    glib::timeout_add_local(Duration::from_millis(120), move || {
        // 1. Live daemon status updates
        let mut latest_snap = None;
        while let Ok(snap) = watch_rx.try_recv() {
            latest_snap = Some(snap);
        }
        if let Some(snap_opt) = latest_snap {
            dashboard.update(snap_opt.as_ref());
            tuning_view.update_outputs_from_snapshot(snap_opt.as_ref());
            learning_view.update_outputs_from_snapshot(snap_opt.as_ref());
            if let Some(handle) = &tray_handle {
                let s_clone = snap_opt.clone();
                handle.update(move |tray| {
                    tray.snapshot = s_clone;
                });
            }
        }

        // 2. Tray actions
        while let Ok(action) = tray_rx.try_recv() {
            match action {
                tray::TrayAction::ShowWindow => {
                    if let Some(w) = win_weak.upgrade() {
                        w.set_visible(true);
                        w.present();
                    }
                }
                tray::TrayAction::TogglePause => {
                    let _ = ipc::send_command("toggle\t*");
                }
                tray::TrayAction::PauseFor(dur) => {
                    let secs = match dur {
                        "15m" => 900,
                        "30m" => 1800,
                        "1h" => 3600,
                        "2h" => 7200,
                        _ => 1800,
                    };
                    let _ = ipc::send_command(&format!("pause\t*\t{secs}"));
                }
                tray::TrayAction::SetProfile(name) => {
                    let arg = name.as_deref().unwrap_or("auto");
                    let _ = ipc::send_command(&format!("profile\tset\t{arg}"));
                }
                tray::TrayAction::Quit => {
                    if let Some(a) = app_weak.upgrade() {
                        a.quit();
                    }
                    return glib::ControlFlow::Break;
                }
            }
        }

        // 3. GlobalShortcuts portal events
        while let Ok(ev) = shortcut_rx.try_recv() {
            match ev {
                shortcuts::ShortcutEvent::PortalAvailable(avail) => {
                    system_view.set_portal_available(avail);
                }
                shortcuts::ShortcutEvent::Activated(id) => match id.as_str() {
                    "toggle-pause" => {
                        let _ = ipc::send_command("toggle\t*");
                    }
                    "pause-30m" => {
                        let _ = ipc::send_command("pause\t*\t1800");
                    }
                    "cycle-profile" => {
                        let _ = ipc::send_command("profile\tnext");
                    }
                    "show-ui" => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_visible(true);
                            w.present();
                        }
                    }
                    _ => {}
                },
            }
        }

        glib::ControlFlow::Continue
    });

    if !start_in_tray {
        window.present();
    }
}
