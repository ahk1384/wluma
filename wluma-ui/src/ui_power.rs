use crate::config::{self, Config, CustomProfile};
use crate::ipc;
use gtk4::prelude::*;
use gtk4::{Adjustment, Box as GtkBox, Button, CheckButton, Entry, Label, Orientation, SpinButton};
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

pub struct PowerView {
    pub root: GtkBox,
    cfg: Rc<RefCell<Config>>,
    toast_cb: Rc<dyn Fn(&str)>,
    on_saved: Rc<dyn Fn()>,
    // Global limits
    global_min: SpinButton,
    global_max: SpinButton,
    // AC power
    ac_reduction: SpinButton,
    ac_offset: SpinButton,
    ac_min_enable: CheckButton,
    ac_min: SpinButton,
    ac_max_enable: CheckButton,
    ac_max: SpinButton,
    // Battery power
    bat_reduction: SpinButton,
    bat_offset: SpinButton,
    bat_min_enable: CheckButton,
    bat_min: SpinButton,
    bat_max_enable: CheckButton,
    bat_max: SpinButton,
    // Idle
    idle_enabled: gtk4::Switch,
    idle_ac_enabled: gtk4::Switch,
    idle_ac_timeout: SpinButton,
    idle_ac_brightness: SpinButton,
    idle_bat_enabled: gtk4::Switch,
    idle_bat_timeout: SpinButton,
    idle_bat_brightness: SpinButton,
    // Custom Profiles list
    profiles_list: GtkBox,
}

impl PowerView {
    pub fn new(
        cfg: Rc<RefCell<Config>>,
        toast_cb: Rc<dyn Fn(&str)>,
        on_saved: Rc<dyn Fn()>,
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

        // Global Display Limits
        let lim_group = adw::PreferencesGroup::new();
        lim_group.set_title("Global Display Brightness Limits");
        lim_group.set_description(Some(
            "Default minimum and maximum brightness (%) applied to all displays unless overridden per-output or by a profile.",
        ));
        let global_min = SpinButton::new(Some(&Adjustment::new(1.0, 0.0, 100.0, 1.0, 5.0, 0.0)), 1.0, 0);
        let global_max = SpinButton::new(Some(&Adjustment::new(100.0, 0.0, 100.0, 1.0, 5.0, 0.0)), 1.0, 0);
        lim_group.add(&wrap_spin_row("Global Minimum Brightness (%)", "Never dim below this level automatically", &global_min));
        lim_group.add(&wrap_spin_row("Global Maximum Brightness (%)", "Never brighten above this level automatically", &global_max));
        content.append(&lim_group);

        // Power Source Profiles (AC vs Battery)
        let power_group = adw::PreferencesGroup::new();
        power_group.set_title("Power Source Scaling (AC vs Battery)");
        power_group.set_description(Some(
            "Automatically reduce brightness on battery by a percentage of the predicted level, and restore original values when plugged into AC power.",
        ));

        let ac_reduction = SpinButton::new(Some(&Adjustment::new(0.0, 0.0, 95.0, 1.0, 5.0, 0.0)), 1.0, 0);
        let ac_offset = SpinButton::new(Some(&Adjustment::new(0.0, -50.0, 50.0, 1.0, 5.0, 0.0)), 1.0, 0);
        let ac_min_enable = CheckButton::with_label("Override Min %");
        let ac_min = SpinButton::new(Some(&Adjustment::new(1.0, 0.0, 100.0, 1.0, 5.0, 0.0)), 1.0, 0);
        let ac_max_enable = CheckButton::with_label("Override Max %");
        let ac_max = SpinButton::new(Some(&Adjustment::new(100.0, 0.0, 100.0, 1.0, 5.0, 0.0)), 1.0, 0);

        let bat_reduction = SpinButton::new(Some(&Adjustment::new(20.0, 0.0, 95.0, 1.0, 5.0, 0.0)), 1.0, 0);
        let bat_offset = SpinButton::new(Some(&Adjustment::new(0.0, -50.0, 50.0, 1.0, 5.0, 0.0)), 1.0, 0);
        let bat_min_enable = CheckButton::with_label("Override Min %");
        let bat_min = SpinButton::new(Some(&Adjustment::new(5.0, 0.0, 100.0, 1.0, 5.0, 0.0)), 1.0, 0);
        let bat_max_enable = CheckButton::with_label("Override Max %");
        let bat_max = SpinButton::new(Some(&Adjustment::new(80.0, 0.0, 100.0, 1.0, 5.0, 0.0)), 1.0, 0);

        let ac_expander = adw::ExpanderRow::new();
        ac_expander.set_title("AC Power (Plugged In)");
        ac_expander.set_subtitle("Usually 0% reduction (original learned brightness)");
        ac_expander.set_expanded(true);
        ac_expander.add_row(&wrap_spin_row("Brightness Reduction (%)", "Percentage reduced from prediction on AC", &ac_reduction));
        ac_expander.add_row(&wrap_spin_row("Brightness Offset (%)", "Fixed percentage shift (-50 to +50)", &ac_offset));
        ac_expander.add_row(&wrap_opt_spin_row(&ac_min_enable, &ac_min));
        ac_expander.add_row(&wrap_opt_spin_row(&ac_max_enable, &ac_max));
        power_group.add(&ac_expander);

        let bat_expander = adw::ExpanderRow::new();
        bat_expander.set_title("Battery Power");
        bat_expander.set_subtitle("Automatically scale down brightness while unplugged");
        bat_expander.set_expanded(true);
        bat_expander.add_row(&wrap_spin_row("Brightness Reduction (%)", "Percentage reduced from prediction on battery (e.g. 20%)", &bat_reduction));
        bat_expander.add_row(&wrap_spin_row("Brightness Offset (%)", "Fixed percentage shift (-50 to +50)", &bat_offset));
        bat_expander.add_row(&wrap_opt_spin_row(&bat_min_enable, &bat_min));
        bat_expander.add_row(&wrap_opt_spin_row(&bat_max_enable, &bat_max));
        power_group.add(&bat_expander);
        content.append(&power_group);

        // Idle Dimming Card
        let idle_group = adw::PreferencesGroup::new();
        idle_group.set_title("Idle Dimming");
        idle_group.set_description(Some("Dim displays and turn off keyboard backlights after inactivity."));
        let idle_enabled = gtk4::Switch::new();
        idle_enabled.set_valign(gtk4::Align::Center);
        let idle_master_row = adw::ActionRow::new();
        idle_master_row.set_title("Enable Idle Dimming");
        idle_master_row.add_suffix(&idle_enabled);
        idle_group.add(&idle_master_row);

        let idle_ac_enabled = gtk4::Switch::new();
        idle_ac_enabled.set_valign(gtk4::Align::Center);
        let idle_ac_timeout = SpinButton::new(Some(&Adjustment::new(120.0, 5.0, 86400.0, 5.0, 30.0, 0.0)), 1.0, 0);
        let idle_ac_brightness = SpinButton::new(Some(&Adjustment::new(30.0, 0.0, 100.0, 1.0, 5.0, 0.0)), 1.0, 0);
        let idle_bat_enabled = gtk4::Switch::new();
        idle_bat_enabled.set_valign(gtk4::Align::Center);
        let idle_bat_timeout = SpinButton::new(Some(&Adjustment::new(90.0, 5.0, 86400.0, 5.0, 30.0, 0.0)), 1.0, 0);
        let idle_bat_brightness = SpinButton::new(Some(&Adjustment::new(20.0, 0.0, 100.0, 1.0, 5.0, 0.0)), 1.0, 0);

        let idle_ac_exp = adw::ExpanderRow::new();
        idle_ac_exp.set_title("Idle on AC Power");
        let r1 = adw::ActionRow::new();
        r1.set_title("Enabled on AC");
        r1.add_suffix(&idle_ac_enabled);
        idle_ac_exp.add_row(&r1);
        idle_ac_exp.add_row(&wrap_spin_row("Timeout (seconds)", "Inactivity duration before dimming", &idle_ac_timeout));
        idle_ac_exp.add_row(&wrap_spin_row("Idle Brightness (%)", "Brightness multiplier when idle", &idle_ac_brightness));
        idle_group.add(&idle_ac_exp);

        let idle_bat_exp = adw::ExpanderRow::new();
        idle_bat_exp.set_title("Idle on Battery");
        let r2 = adw::ActionRow::new();
        r2.set_title("Enabled on Battery");
        r2.add_suffix(&idle_bat_enabled);
        idle_bat_exp.add_row(&r2);
        idle_bat_exp.add_row(&wrap_spin_row("Timeout (seconds)", "Inactivity duration before dimming", &idle_bat_timeout));
        idle_bat_exp.add_row(&wrap_spin_row("Idle Brightness (%)", "Brightness multiplier when idle", &idle_bat_brightness));
        idle_group.add(&idle_bat_exp);
        content.append(&idle_group);

        // Custom Profiles Section
        let profiles_group = adw::PreferencesGroup::new();
        profiles_group.set_title("Custom Modes / Presets");
        profiles_group.set_description(Some(
            "Create special modes (Reading, Movie, Power Saver) switchable from Dashboard, Tray, or Shortcuts.",
        ));
        let header_btns = GtkBox::new(Orientation::Horizontal, 8);
        let add_preset_btn = Button::with_label("Add Starter Presets");
        let add_profile_btn = Button::with_label("New Profile");
        add_profile_btn.add_css_class("suggested-action");
        header_btns.append(&add_preset_btn);
        header_btns.append(&add_profile_btn);
        profiles_group.set_header_suffix(Some(&header_btns));

        let profiles_list = GtkBox::new(Orientation::Vertical, 8);
        profiles_group.add(&profiles_list);
        content.append(&profiles_group);

        // Save & Apply Bar
        let save_row = GtkBox::new(Orientation::Horizontal, 12);
        let save_spacer = GtkBox::new(Orientation::Horizontal, 0);
        save_spacer.set_hexpand(true);
        let save_btn = Button::with_label("Save & Apply Live");
        save_btn.add_css_class("suggested-action");
        save_btn.add_css_class("pill");
        save_row.append(&save_spacer);
        save_row.append(&save_btn);
        content.append(&save_row);

        let view = Rc::new(Self {
            root,
            cfg,
            toast_cb,
            on_saved,
            global_min,
            global_max,
            ac_reduction,
            ac_offset,
            ac_min_enable,
            ac_min,
            ac_max_enable,
            ac_max,
            bat_reduction,
            bat_offset,
            bat_min_enable,
            bat_min,
            bat_max_enable,
            bat_max,
            idle_enabled,
            idle_ac_enabled,
            idle_ac_timeout,
            idle_ac_brightness,
            idle_bat_enabled,
            idle_bat_timeout,
            idle_bat_brightness,
            profiles_list,
        });

        {
            let v = view.clone();
            add_profile_btn.connect_clicked(move |_| {
                let mut c = v.cfg.borrow_mut();
                let n = c.profiles.len() + 1;
                c.profiles.push(CustomProfile {
                    name: format!("Custom {n}"),
                    brightness_reduction: 15,
                    min_brightness: Some(10),
                    max_brightness: Some(80),
                    dim: None,
                    temperature: None,
                    pause_auto: false,
                });
                drop(c);
                v.rebuild_profiles_list();
            });
        }
        {
            let v = view.clone();
            add_preset_btn.connect_clicked(move |_| {
                let mut c = v.cfg.borrow_mut();
                for preset in config::default_presets() {
                    if !c.profiles.iter().any(|p| p.name == preset.name) {
                        c.profiles.push(preset);
                    }
                }
                drop(c);
                v.rebuild_profiles_list();
                (v.toast_cb)("Added starter presets — click Save & Apply Live to activate");
            });
        }
        {
            let v = view.clone();
            save_btn.connect_clicked(move |_| {
                v.save_and_apply();
            });
        }

        view.load_from_config();
        view
    }

    pub fn load_from_config(&self) {
        let cfg = self.cfg.borrow();
        let limits = cfg.limits.clone().unwrap_or_default();
        self.global_min.set_value(limits.min_brightness.unwrap_or(1) as f64);
        self.global_max.set_value(limits.max_brightness.unwrap_or(100) as f64);

        let power = cfg.power.clone().unwrap_or_default();
        self.ac_reduction.set_value(power.ac.reduction.unwrap_or(0) as f64);
        self.ac_offset.set_value(power.ac.offset.unwrap_or(0) as f64);
        self.ac_min_enable.set_active(power.ac.min_brightness.is_some());
        self.ac_min.set_value(power.ac.min_brightness.unwrap_or(1) as f64);
        self.ac_max_enable.set_active(power.ac.max_brightness.is_some());
        self.ac_max.set_value(power.ac.max_brightness.unwrap_or(100) as f64);

        self.bat_reduction.set_value(power.battery.reduction.unwrap_or(0) as f64);
        self.bat_offset.set_value(power.battery.offset.unwrap_or(0) as f64);
        self.bat_min_enable.set_active(power.battery.min_brightness.is_some());
        self.bat_min.set_value(power.battery.min_brightness.unwrap_or(5) as f64);
        self.bat_max_enable.set_active(power.battery.max_brightness.is_some());
        self.bat_max.set_value(power.battery.max_brightness.unwrap_or(80) as f64);

        let idle = cfg.idle.clone().unwrap_or_default();
        self.idle_enabled.set_active(idle.enabled);
        self.idle_ac_enabled.set_active(idle.ac.enabled.unwrap_or(idle.enabled));
        self.idle_ac_timeout.set_value(idle.ac.timeout.unwrap_or(idle.timeout) as f64);
        self.idle_ac_brightness.set_value(idle.ac.brightness.unwrap_or(idle.brightness) as f64);
        self.idle_bat_enabled.set_active(idle.battery.enabled.unwrap_or(idle.enabled));
        self.idle_bat_timeout.set_value(idle.battery.timeout.unwrap_or(idle.timeout) as f64);
        self.idle_bat_brightness.set_value(idle.battery.brightness.unwrap_or(idle.brightness) as f64);

        drop(cfg);
        self.rebuild_profiles_list();
    }

    fn rebuild_profiles_list(&self) {
        while let Some(child) = self.profiles_list.first_child() {
            self.profiles_list.remove(&child);
        }
        let profiles = self.cfg.borrow().profiles.clone();
        if profiles.is_empty() {
            let lbl = Label::new(Some("No custom profiles yet. Click 'Add Starter Presets' or 'New Profile'."));
            lbl.add_css_class("dim-label");
            lbl.set_margin_top(8);
            lbl.set_margin_bottom(8);
            self.profiles_list.append(&lbl);
            return;
        }
        for (idx, p) in profiles.into_iter().enumerate() {
            let exp = adw::ExpanderRow::new();
            exp.set_title(&p.name);
            exp.set_subtitle(&format!(
                "Reduction: {}% • Limits: {}%–{}%{}",
                p.brightness_reduction,
                p.min_brightness.unwrap_or(1),
                p.max_brightness.unwrap_or(100),
                if p.pause_auto { " • Freeze Auto" } else { "" }
            ));

            let activate_btn = Button::with_label("Activate");
            activate_btn.set_valign(gtk4::Align::Center);
            {
                let name = p.name.clone();
                let toast = self.toast_cb.clone();
                activate_btn.connect_clicked(move |_| {
                    match ipc::send_command(&format!("profile\tset\t{name}")) {
                        Ok(_) => toast(&format!("Activated profile '{name}'")),
                        Err(e) => toast(&format!("Save config first, or failed: {e}")),
                    }
                });
            }
            exp.add_suffix(&activate_btn);

            let del_btn = Button::from_icon_name("user-trash-symbolic");
            del_btn.add_css_class("flat");
            del_btn.set_valign(gtk4::Align::Center);
            {
                let cfg = self.cfg.clone();
                let list_box = self.profiles_list.clone();
                del_btn.connect_clicked(move |_| {
                    let mut c = cfg.borrow_mut();
                    if idx < c.profiles.len() {
                        c.profiles.remove(idx);
                    }
                    // Hide row immediately; full rebuild happens on next action/save
                    if let Some(row) = list_box.observe_children().item(idx as u32) {
                        if let Ok(w) = row.downcast::<gtk4::Widget>() {
                            w.set_visible(false);
                        }
                    }
                });
            }
            exp.add_suffix(&del_btn);

            // Name entry
            let name_entry = Entry::new();
            name_entry.set_text(&p.name);
            name_entry.set_valign(gtk4::Align::Center);
            {
                let cfg = self.cfg.clone();
                name_entry.connect_changed(move |e| {
                    if let Some(prof) = cfg.borrow_mut().profiles.get_mut(idx) {
                        prof.name = e.text().to_string();
                    }
                });
            }
            let r_name = adw::ActionRow::new();
            r_name.set_title("Profile Name");
            r_name.add_suffix(&name_entry);
            exp.add_row(&r_name);

            let red_spin = SpinButton::new(Some(&Adjustment::new(p.brightness_reduction as f64, 0.0, 95.0, 1.0, 5.0, 0.0)), 1.0, 0);
            {
                let cfg = self.cfg.clone();
                red_spin.connect_value_changed(move |s| {
                    if let Some(prof) = cfg.borrow_mut().profiles.get_mut(idx) {
                        prof.brightness_reduction = s.value() as u8;
                    }
                });
            }
            exp.add_row(&wrap_spin_row("Brightness Reduction (%)", "Reduce predicted brightness by %", &red_spin));

            let min_spin = SpinButton::new(Some(&Adjustment::new(p.min_brightness.unwrap_or(1) as f64, 0.0, 100.0, 1.0, 5.0, 0.0)), 1.0, 0);
            {
                let cfg = self.cfg.clone();
                min_spin.connect_value_changed(move |s| {
                    if let Some(prof) = cfg.borrow_mut().profiles.get_mut(idx) {
                        prof.min_brightness = Some(s.value() as u8);
                    }
                });
            }
            exp.add_row(&wrap_spin_row("Min Brightness (%)", "Minimum % while profile is active", &min_spin));

            let max_spin = SpinButton::new(Some(&Adjustment::new(p.max_brightness.unwrap_or(100) as f64, 0.0, 100.0, 1.0, 5.0, 0.0)), 1.0, 0);
            {
                let cfg = self.cfg.clone();
                max_spin.connect_value_changed(move |s| {
                    if let Some(prof) = cfg.borrow_mut().profiles.get_mut(idx) {
                        prof.max_brightness = Some(s.value() as u8);
                    }
                });
            }
            exp.add_row(&wrap_spin_row("Max Brightness (%)", "Maximum % while profile is active", &max_spin));

            let temp_chk = CheckButton::with_label("Force Color Temp (K)");
            temp_chk.set_active(p.temperature.is_some());
            let temp_spin = SpinButton::new(Some(&Adjustment::new(p.temperature.unwrap_or(4500) as f64, 1500.0, 15000.0, 100.0, 500.0, 0.0)), 100.0, 0);
            {
                let cfg = self.cfg.clone();
                let ts = temp_spin.clone();
                temp_chk.connect_toggled(move |c| {
                    if let Some(prof) = cfg.borrow_mut().profiles.get_mut(idx) {
                        prof.temperature = c.is_active().then(|| ts.value() as u32);
                    }
                });
                let cfg2 = self.cfg.clone();
                let tc = temp_chk.clone();
                temp_spin.connect_value_changed(move |s| {
                    if tc.is_active() {
                        if let Some(prof) = cfg2.borrow_mut().profiles.get_mut(idx) {
                            prof.temperature = Some(s.value() as u32);
                        }
                    }
                });
            }
            exp.add_row(&wrap_opt_spin_row(&temp_chk, &temp_spin));

            let pause_sw = gtk4::Switch::new();
            pause_sw.set_active(p.pause_auto);
            pause_sw.set_valign(gtk4::Align::Center);
            {
                let cfg = self.cfg.clone();
                pause_sw.connect_active_notify(move |s| {
                    if let Some(prof) = cfg.borrow_mut().profiles.get_mut(idx) {
                        prof.pause_auto = s.is_active();
                    }
                });
            }
            let r_pause = adw::ActionRow::new();
            r_pause.set_title("Freeze Auto-Adjustment");
            r_pause.set_subtitle("Pause adaptive changes while this profile is active");
            r_pause.add_suffix(&pause_sw);
            exp.add_row(&r_pause);

            let card = GtkBox::new(Orientation::Vertical, 0);
            card.add_css_class("card");
            card.append(&exp);
            self.profiles_list.append(&card);
        }
    }

    fn save_and_apply(&self) {
        let gmin = self.global_min.value() as u8;
        let gmax = self.global_max.value() as u8;
        if gmin > gmax {
            (self.toast_cb)("Global Min brightness cannot exceed Max brightness");
            return;
        }
        let ac_min = self.ac_min_enable.is_active().then(|| self.ac_min.value() as u8);
        let ac_max = self.ac_max_enable.is_active().then(|| self.ac_max.value() as u8);
        if let (Some(a), Some(b)) = (ac_min, ac_max) {
            if a > b {
                (self.toast_cb)("AC Min cannot exceed AC Max");
                return;
            }
        }
        let bat_min = self.bat_min_enable.is_active().then(|| self.bat_min.value() as u8);
        let bat_max = self.bat_max_enable.is_active().then(|| self.bat_max.value() as u8);
        if let (Some(a), Some(b)) = (bat_min, bat_max) {
            if a > b {
                (self.toast_cb)("Battery Min cannot exceed Battery Max");
                return;
            }
        }

        {
            let mut cfg = self.cfg.borrow_mut();
            cfg.limits = Some(config::Limits {
                min_brightness: Some(gmin),
                max_brightness: Some(gmax),
            });
            cfg.power = Some(config::Power {
                ac: config::PowerProfile {
                    min_brightness: ac_min,
                    max_brightness: ac_max,
                    reduction: Some(self.ac_reduction.value() as u8),
                    offset: Some(self.ac_offset.value() as i8),
                },
                battery: config::PowerProfile {
                    min_brightness: bat_min,
                    max_brightness: bat_max,
                    reduction: Some(self.bat_reduction.value() as u8),
                    offset: Some(self.bat_offset.value() as i8),
                },
            });
            cfg.idle = Some(config::Idle {
                enabled: self.idle_enabled.is_active(),
                timeout: self.idle_ac_timeout.value() as u64,
                brightness: self.idle_ac_brightness.value() as u8,
                ac: config::IdleProfile {
                    enabled: Some(self.idle_ac_enabled.is_active() && self.idle_enabled.is_active()),
                    timeout: Some(self.idle_ac_timeout.value() as u64),
                    brightness: Some(self.idle_ac_brightness.value() as u8),
                },
                battery: config::IdleProfile {
                    enabled: Some(self.idle_bat_enabled.is_active() && self.idle_enabled.is_active()),
                    timeout: Some(self.idle_bat_timeout.value() as u64),
                    brightness: Some(self.idle_bat_brightness.value() as u8),
                },
            });
            if let Err(e) = config::save(&cfg) {
                (self.toast_cb)(&format!("Save failed: {e}"));
                return;
            }
        }
        self.rebuild_profiles_list();
        match ipc::send_command("reload") {
            Ok(_) => {
                (self.on_saved)();
                (self.toast_cb)("Saved & applied power and profile settings live");
            }
            Err(e) => (self.toast_cb)(&format!("Saved to config.toml (reload skipped: {e})")),
        }
    }
}

fn wrap_spin_row(title: &str, subtitle: &str, spin: &SpinButton) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.set_subtitle(subtitle);
    spin.set_valign(gtk4::Align::Center);
    row.add_suffix(spin);
    row
}

fn wrap_opt_spin_row(chk: &CheckButton, spin: &SpinButton) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    chk.set_valign(gtk4::Align::Center);
    spin.set_valign(gtk4::Align::Center);
    row.add_prefix(chk);
    row.add_suffix(spin);
    row
}
