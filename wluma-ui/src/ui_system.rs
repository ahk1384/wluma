use crate::config::{self, Als, AlsScale, Config};
use crate::service;
use gtk4::prelude::*;
use gtk4::{
    Adjustment, Box as GtkBox, Button, DropDown, Entry, Label, Orientation, SpinButton, StringList,
    Switch,
};
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub struct SystemView {
    pub root: GtkBox,
    cfg: Rc<RefCell<Config>>,
    toast_cb: Rc<dyn Fn(&str)>,
    service_status_lbl: Label,
    autostart_sw: Switch,
    updating: Rc<RefCell<bool>>,
    // ALS
    als_kind_dd: DropDown,
    als_param_entry: Entry,
    als_param_row: adw::ActionRow,
    als_webcam_spin: SpinButton,
    als_webcam_row: adw::ActionRow,
    als_time_entry: Entry,
    als_time_row: adw::ActionRow,
    // Global Shortcuts
    portal_lbl: Label,
}

impl SystemView {
    pub fn new(
        cfg: Rc<RefCell<Config>>,
        toast_cb: Rc<dyn Fn(&str)>,
        rebind_shortcuts: Rc<dyn Fn()>,
    ) -> Rc<Self> {
        let root = GtkBox::new(Orientation::Vertical, 16);
        root.set_margin_top(16);
        root.set_margin_bottom(24);
        root.set_margin_start(16);
        root.set_margin_end(16);

        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(900);
        let content = GtkBox::new(Orientation::Vertical, 16);
        clamp.set_child(Some(&content));
        root.append(&clamp);

        let updating = Rc::new(RefCell::new(false));

        // Service & Autostart
        let svc_group = adw::PreferencesGroup::new();
        svc_group.set_title("Background Service & Autostart");
        svc_group.set_description(Some(
            "Manage the wluma systemd user service and start the tray icon automatically on login.",
        ));

        let svc_row = adw::ActionRow::new();
        svc_row.set_title("wluma Daemon Service");
        let service_status_lbl = Label::new(Some("Checking..."));
        service_status_lbl.add_css_class("caption");
        service_status_lbl.add_css_class("pill");
        let svc_btns = GtkBox::new(Orientation::Horizontal, 6);
        let start_btn = Button::with_label("Start");
        let restart_btn = Button::with_label("Restart");
        let stop_btn = Button::with_label("Stop");
        svc_btns.set_valign(gtk4::Align::Center);
        svc_btns.append(&service_status_lbl);
        svc_btns.append(&start_btn);
        svc_btns.append(&restart_btn);
        svc_btns.append(&stop_btn);
        svc_row.add_suffix(&svc_btns);
        svc_group.add(&svc_row);

        let autostart_sw = Switch::new();
        autostart_sw.set_valign(gtk4::Align::Center);
        let auto_row = adw::ActionRow::new();
        auto_row.set_title("Start Automatically on Login");
        auto_row.set_subtitle("Enables wluma.service and launches wluma-ui minimized to tray");
        auto_row.add_suffix(&autostart_sw);
        svc_group.add(&auto_row);
        content.append(&svc_group);

        // ALS Source Config
        let als_group = adw::PreferencesGroup::new();
        als_group.set_title("Ambient Light Sensor (ALS)");
        als_group.set_description(Some(
            "Changing ALS source requires restarting the wluma daemon.",
        ));

        let als_kind_dd = DropDown::new(
            Some(StringList::new(&[
                "Auto (IIO -> External -> AppleSMC)",
                "IIO Sensor",
                "AppleSMC",
                "External Socket",
                "Webcam",
                "Time Schedule",
                "None (Screen Luma only)",
            ])),
            None::<gtk4::Expression>,
        );
        als_kind_dd.set_valign(gtk4::Align::Center);
        let als_row = adw::ActionRow::new();
        als_row.set_title("ALS Source");
        als_row.add_suffix(&als_kind_dd);
        als_group.add(&als_row);

        let als_param_entry = Entry::new();
        als_param_entry.set_valign(gtk4::Align::Center);
        let als_param_row = adw::ActionRow::new();
        als_param_row.set_title("Custom Device / Socket Path (optional)");
        als_param_row.add_suffix(&als_param_entry);
        als_group.add(&als_param_row);

        let als_webcam_spin = SpinButton::new(Some(&Adjustment::new(0.0, 0.0, 16.0, 1.0, 1.0, 0.0)), 1.0, 0);
        als_webcam_spin.set_valign(gtk4::Align::Center);
        let als_webcam_row = adw::ActionRow::new();
        als_webcam_row.set_title("Webcam Device Index (/dev/videoN)");
        als_webcam_row.add_suffix(&als_webcam_spin);
        als_group.add(&als_webcam_row);

        let als_time_entry = Entry::new();
        als_time_entry.set_valign(gtk4::Align::Center);
        als_time_entry.set_width_chars(32);
        let als_time_row = adw::ActionRow::new();
        als_time_row.set_title("Hourly Schedule (hour=level, ...)");
        als_time_row.set_subtitle("Example: 0=0, 7=15, 12=75, 19=20, 22=0");
        als_time_row.add_suffix(&als_time_entry);
        als_group.add(&als_time_row);

        let save_als_btn = Button::with_label("Save ALS & Restart Daemon");
        save_als_btn.add_css_class("suggested-action");
        let als_btn_box = GtkBox::new(Orientation::Horizontal, 0);
        let sp = GtkBox::new(Orientation::Horizontal, 0);
        sp.set_hexpand(true);
        als_btn_box.append(&sp);
        als_btn_box.append(&save_als_btn);
        als_group.add(&als_btn_box);
        content.append(&als_group);

        // Global Shortcuts & CLI Commands
        let sc_group = adw::PreferencesGroup::new();
        sc_group.set_title("Global Keyboard Shortcuts");
        sc_group.set_description(Some(
            "Use the Desktop Portal shortcuts dialog or bind any CLI command below in KDE / Hyprland / Sway.",
        ));
        let portal_lbl = Label::new(Some("Portal status: checking..."));
        portal_lbl.add_css_class("caption");
        portal_lbl.add_css_class("pill");
        let portal_btn = Button::with_label("Configure Portal Shortcuts");
        portal_btn.add_css_class("suggested-action");
        portal_btn.set_valign(gtk4::Align::Center);
        portal_btn.connect_clicked(move |_| rebind_shortcuts());
        let portal_row = adw::ActionRow::new();
        portal_row.set_title("XDG Desktop Portal GlobalShortcuts");
        portal_row.set_subtitle("Registers Toggle Pause, Pause 30m, Cycle Profile, Open UI");
        let portal_box = GtkBox::new(Orientation::Horizontal, 8);
        portal_box.set_valign(gtk4::Align::Center);
        portal_box.append(&portal_lbl);
        portal_box.append(&portal_btn);
        portal_row.add_suffix(&portal_box);
        sc_group.add(&portal_row);

        for (title, cmd) in [
            ("Toggle Auto-Brightness Pause", "wluma toggle"),
            ("Pause Auto-Brightness for 30 Minutes", "wluma pause --for 30m"),
            ("Resume Auto-Brightness", "wluma resume"),
            ("Cycle Custom Profiles", "wluma profile next"),
            ("Open Settings UI", "wluma-ui"),
        ] {
            let row = adw::ActionRow::new();
            row.set_title(title);
            row.set_subtitle(cmd);
            let copy_btn = Button::from_icon_name("edit-copy-symbolic");
            copy_btn.set_tooltip_text(Some("Copy command"));
            copy_btn.set_valign(gtk4::Align::Center);
            let cmd_str = cmd.to_string();
            let toast = toast_cb.clone();
            copy_btn.connect_clicked(move |btn| {
                btn.clipboard().set_text(&cmd_str);
                toast(&format!("Copied: {cmd_str}"));
            });
            row.add_suffix(&copy_btn);
            sc_group.add(&row);
        }
        content.append(&sc_group);

        let view = Rc::new(Self {
            root,
            cfg,
            toast_cb,
            service_status_lbl,
            autostart_sw,
            updating,
            als_kind_dd,
            als_param_entry,
            als_param_row,
            als_webcam_spin,
            als_webcam_row,
            als_time_entry,
            als_time_row,
            portal_lbl,
        });

        {
            let v = view.clone();
            start_btn.connect_clicked(move |_| {
                match service::start_daemon() {
                    Ok(()) => (v.toast_cb)("Started wluma daemon"),
                    Err(e) => (v.toast_cb)(&format!("Start failed: {e}")),
                }
                v.refresh_service_state();
            });
        }
        {
            let v = view.clone();
            restart_btn.connect_clicked(move |_| {
                match service::restart_daemon() {
                    Ok(()) => (v.toast_cb)("Restarted wluma daemon"),
                    Err(e) => (v.toast_cb)(&format!("Restart failed: {e}")),
                }
                v.refresh_service_state();
            });
        }
        {
            let v = view.clone();
            stop_btn.connect_clicked(move |_| {
                match service::stop_daemon() {
                    Ok(()) => (v.toast_cb)("Stopped wluma daemon"),
                    Err(e) => (v.toast_cb)(&format!("Stop failed: {e}")),
                }
                v.refresh_service_state();
            });
        }
        {
            let v = view.clone();
            view.autostart_sw.connect_active_notify(move |s| {
                if *v.updating.borrow() {
                    return;
                }
                match service::set_daemon_autostart(s.is_active()) {
                    Ok(()) => (v.toast_cb)(if s.is_active() {
                        "Autostart enabled"
                    } else {
                        "Autostart disabled"
                    }),
                    Err(e) => (v.toast_cb)(&format!("Autostart update failed: {e}")),
                }
            });
        }
        {
            let v = view.clone();
            view.als_kind_dd.connect_selected_notify(move |_| v.update_als_visibility());
        }
        {
            let v = view.clone();
            save_als_btn.connect_clicked(move |_| v.save_als_and_restart());
        }

        view.load_from_config();
        view.refresh_service_state();
        view
    }

    pub fn set_portal_available(&self, available: bool) {
        self.portal_lbl.set_text(if available {
            "Portal: Ready"
        } else {
            "Portal: Unavailable (use CLI)"
        });
    }

    pub fn refresh_service_state(&self) {
        let active = service::is_daemon_active();
        self.service_status_lbl.set_text(if active {
            "Running"
        } else {
            "Stopped"
        });
        *self.updating.borrow_mut() = true;
        self.autostart_sw
            .set_active(service::is_daemon_enabled() || service::is_tray_autostart_enabled());
        *self.updating.borrow_mut() = false;
    }

    pub fn load_from_config(&self) {
        let cfg = self.cfg.borrow();
        let (idx, path, webcam, time_str) = match &cfg.als {
            None => (0, String::new(), 0, default_time_str()),
            Some(Als::Iio { path, .. }) => (1, path.clone().unwrap_or_default(), 0, default_time_str()),
            Some(Als::Applesmc { path }) => (2, path.clone().unwrap_or_default(), 0, default_time_str()),
            Some(Als::External { path, .. }) => (3, path.clone().unwrap_or_default(), 0, default_time_str()),
            Some(Als::Webcam { video, .. }) => (4, String::new(), *video, default_time_str()),
            Some(Als::Time { levels, .. }) => {
                let s = levels
                    .as_ref()
                    .map(|m| {
                        let mut pairs: Vec<(u64, u64)> = m
                            .iter()
                            .filter_map(|(k, v)| Some((k.parse::<u64>().ok()?, *v)))
                            .collect();
                        pairs.sort_by_key(|(h, _)| *h);
                        pairs
                            .into_iter()
                            .map(|(h, v)| format!("{h}={v}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_else(default_time_str);
                (5, String::new(), 0, s)
            }
            Some(Als::None) => (6, String::new(), 0, default_time_str()),
        };
        drop(cfg);

        self.als_kind_dd.set_selected(idx);
        self.als_param_entry.set_text(&path);
        self.als_webcam_spin.set_value(webcam as f64);
        self.als_time_entry.set_text(&time_str);
        self.update_als_visibility();
    }

    fn update_als_visibility(&self) {
        let sel = self.als_kind_dd.selected();
        self.als_param_row.set_visible(matches!(sel, 1 | 2 | 3));
        self.als_webcam_row.set_visible(sel == 4);
        self.als_time_row.set_visible(sel == 5);
    }

    fn save_als_and_restart(&self) {
        let path_val = {
            let t = self.als_param_entry.text().trim().to_string();
            (!t.is_empty()).then_some(t)
        };
        let als = match self.als_kind_dd.selected() {
            0 => None,
            1 => Some(Als::Iio {
                path: path_val,
                thresholds: None,
            }),
            2 => Some(Als::Applesmc { path: path_val }),
            3 => Some(Als::External {
                path: path_val,
                scale: AlsScale::Lux,
            }),
            4 => Some(Als::Webcam {
                video: self.als_webcam_spin.value() as usize,
                thresholds: None,
            }),
            5 => {
                let mut map = HashMap::new();
                for part in self.als_time_entry.text().split(',') {
                    if let Some((h, v)) = part.trim().split_once('=') {
                        if let (Ok(hk), Ok(vv)) = (h.trim().parse::<u64>(), v.trim().parse::<u64>()) {
                            if hk < 24 && vv <= 100 {
                                map.insert(hk.to_string(), vv);
                            }
                        }
                    }
                }
                if map.is_empty() {
                    (self.toast_cb)("Invalid time schedule (use format: 0=0, 8=30, 12=80)");
                    return;
                }
                Some(Als::Time {
                    levels: Some(map),
                    thresholds: None,
                })
            }
            _ => Some(Als::None),
        };

        {
            let mut cfg = self.cfg.borrow_mut();
            cfg.als = als;
            if let Err(e) = config::save(&cfg) {
                (self.toast_cb)(&format!("Save failed: {e}"));
                return;
            }
        }
        match service::restart_daemon() {
            Ok(()) => (self.toast_cb)("Saved ALS configuration & restarted daemon"),
            Err(e) => (self.toast_cb)(&format!("Saved ALS config (restart manually: {e})")),
        }
        self.refresh_service_state();
    }
}

fn default_time_str() -> String {
    "0=0, 7=15, 12=75, 19=20, 22=0".to_string()
}
