use crate::config::{self, Capturer, Config, Predictor, Rule};
use crate::ipc::{self, StatusSnapshot};
use gtk4::prelude::*;
use gtk4::{
    Adjustment, Box as GtkBox, Button, CheckButton, DropDown, Entry, Label, Orientation,
    SpinButton, StringList, Switch,
};
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

pub struct TuningView {
    pub root: GtkBox,
    cfg: Rc<RefCell<Config>>,
    toast_cb: Rc<dyn Fn(&str)>,
    on_saved: Rc<dyn Fn()>,
    // Transition
    custom_duration_chk: CheckButton,
    duration_spin: SpinButton,
    hysteresis_spin: SpinButton,
    grace_spin: SpinButton,
    // Gamma schedule
    gs_enabled: Switch,
    gs_day_temp: SpinButton,
    gs_night_temp: SpinButton,
    gs_night_start: Entry,
    gs_night_end: Entry,
    // Rules
    rules_list: GtkBox,
    // Per-output advanced
    outputs_list: GtkBox,
    known_outputs: RefCell<Vec<(String, String)>>, // (name, kind)
}

impl TuningView {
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

        // Transition & Sensitivity
        let trans_group = adw::PreferencesGroup::new();
        trans_group.set_title("Transition Speed & Sensitivity");
        trans_group.set_description(Some(
            "Control fade smoothness, ignore minor content flickers, and hold auto-changes after manual brightness keys.",
        ));

        let custom_duration_chk = CheckButton::with_label("Custom Transition Speed (ms)");
        let duration_spin = SpinButton::new(Some(&Adjustment::new(500.0, 50.0, 10000.0, 50.0, 200.0, 0.0)), 50.0, 0);
        let dur_row = adw::ActionRow::new();
        dur_row.set_subtitle("Unchecked uses adaptive hardware I/O timing (200ms–1000ms)");
        custom_duration_chk.set_valign(gtk4::Align::Center);
        duration_spin.set_valign(gtk4::Align::Center);
        dur_row.add_prefix(&custom_duration_chk);
        dur_row.add_suffix(&duration_spin);
        trans_group.add(&dur_row);

        let hysteresis_spin = SpinButton::new(Some(&Adjustment::new(0.0, 0.0, 25.0, 1.0, 2.0, 0.0)), 1.0, 0);
        trans_group.add(&spin_row(
            "Hysteresis / Deadband (%)",
            "Ignore predicted brightness changes smaller than this % (reduces flicker)",
            &hysteresis_spin,
        ));

        let grace_spin = SpinButton::new(Some(&Adjustment::new(0.0, 0.0, 3600.0, 5.0, 30.0, 0.0)), 5.0, 0);
        trans_group.add(&spin_row(
            "Manual Override Grace Period (s)",
            "Hold manual brightness changes for N seconds before resuming automatic updates",
            &grace_spin,
        ));
        content.append(&trans_group);

        // Integrated Night Light / Color Temp Schedule
        let gs_group = adw::PreferencesGroup::new();
        gs_group.set_title("Color Temperature Schedule (Night Light)");
        gs_group.set_description(Some(
            "Optionally override adaptive color temperature with a day/night schedule (requires Wayland/Mutter gamma control).",
        ));
        let gs_enabled = Switch::new();
        gs_enabled.set_valign(gtk4::Align::Center);
        let gs_en_row = adw::ActionRow::new();
        gs_en_row.set_title("Enable Scheduled Color Temperature");
        gs_en_row.add_suffix(&gs_enabled);
        gs_group.add(&gs_en_row);

        let gs_day_temp = SpinButton::new(Some(&Adjustment::new(6500.0, 1500.0, 15000.0, 100.0, 500.0, 0.0)), 100.0, 0);
        gs_group.add(&spin_row("Day Temperature (K)", "6500K is neutral daylight", &gs_day_temp));
        let gs_night_temp = SpinButton::new(Some(&Adjustment::new(4000.0, 1500.0, 15000.0, 100.0, 500.0, 0.0)), 100.0, 0);
        gs_group.add(&spin_row("Night Temperature (K)", "Warmer values (3000K–4500K) reduce blue light", &gs_night_temp));

        let gs_night_start = Entry::new();
        gs_night_start.set_width_chars(7);
        gs_night_start.set_valign(gtk4::Align::Center);
        let start_row = adw::ActionRow::new();
        start_row.set_title("Night Start Time (HH:MM)");
        start_row.add_suffix(&gs_night_start);
        gs_group.add(&start_row);

        let gs_night_end = Entry::new();
        gs_night_end.set_width_chars(7);
        gs_night_end.set_valign(gtk4::Align::Center);
        let end_row = adw::ActionRow::new();
        end_row.set_title("Night End Time (HH:MM)");
        end_row.add_suffix(&gs_night_end);
        gs_group.add(&end_row);
        content.append(&gs_group);

        // App & Fullscreen Rules
        let rules_group = adw::PreferencesGroup::new();
        rules_group.set_title("App & Fullscreen Automation Rules");
        rules_group.set_description(Some(
            "Automatically pause auto-brightness or switch profiles when fullscreen media or specific apps are running.",
        ));
        let add_rule_btn = Button::with_label("Add Rule");
        add_rule_btn.add_css_class("suggested-action");
        rules_group.set_header_suffix(Some(&add_rule_btn));
        let rules_list = GtkBox::new(Orientation::Vertical, 8);
        rules_group.add(&rules_list);
        content.append(&rules_group);

        // Per-output Advanced Config
        let out_group = adw::PreferencesGroup::new();
        out_group.set_title("Per-Output Engine Settings");
        out_group.set_description(Some(
            "Configure capturer, gamma control, and Adaptive vs Manual predictor per output.",
        ));
        let outputs_list = GtkBox::new(Orientation::Vertical, 8);
        out_group.add(&outputs_list);
        content.append(&out_group);

        // Save bar
        let save_row = GtkBox::new(Orientation::Horizontal, 12);
        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let save_btn = Button::with_label("Save & Apply Live");
        save_btn.add_css_class("suggested-action");
        save_btn.add_css_class("pill");
        save_row.append(&spacer);
        save_row.append(&save_btn);
        content.append(&save_row);

        let view = Rc::new(Self {
            root,
            cfg,
            toast_cb,
            on_saved,
            custom_duration_chk,
            duration_spin,
            hysteresis_spin,
            grace_spin,
            gs_enabled,
            gs_day_temp,
            gs_night_temp,
            gs_night_start,
            gs_night_end,
            rules_list,
            outputs_list,
            known_outputs: RefCell::new(Vec::new()),
        });

        {
            let v = view.clone();
            add_rule_btn.connect_clicked(move |_| {
                v.cfg.borrow_mut().rules.push(Rule {
                    name: "Pause on Media / Games".to_string(),
                    enabled: true,
                    match_type: "app".to_string(),
                    app_pattern: Some("mpv|vlc|blender|gimp".to_string()),
                    action: "pause".to_string(),
                });
                v.rebuild_rules_list();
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

    pub fn update_outputs_from_snapshot(&self, snapshot: Option<&StatusSnapshot>) {
        let Some(s) = snapshot else {
            return;
        };
        let detected: Vec<(String, String)> = s
            .outputs
            .iter()
            .map(|o| (o.name.clone(), o.kind.clone()))
            .collect();
        if *self.known_outputs.borrow() != detected {
            *self.known_outputs.borrow_mut() = detected;
            self.rebuild_outputs_list();
        }
    }

    pub fn load_from_config(&self) {
        let cfg = self.cfg.borrow();
        let trans = cfg.transition.clone().unwrap_or_default();
        self.custom_duration_chk.set_active(trans.duration_ms.is_some());
        self.duration_spin.set_value(trans.duration_ms.unwrap_or(500) as f64);
        self.hysteresis_spin.set_value(trans.hysteresis_percent.unwrap_or(0) as f64);
        self.grace_spin.set_value(trans.manual_grace_secs.unwrap_or(0) as f64);

        let gs = cfg.gamma_schedule.clone().unwrap_or_default();
        self.gs_enabled.set_active(gs.enabled);
        self.gs_day_temp.set_value(gs.day_temperature as f64);
        self.gs_night_temp.set_value(gs.night_temperature as f64);
        self.gs_night_start.set_text(&gs.night_start);
        self.gs_night_end.set_text(&gs.night_end);
        drop(cfg);

        self.rebuild_rules_list();
        self.rebuild_outputs_list();
    }

    fn rebuild_rules_list(&self) {
        while let Some(child) = self.rules_list.first_child() {
            self.rules_list.remove(&child);
        }
        let cfg = self.cfg.borrow();
        let rules = cfg.rules.clone();
        let profile_names: Vec<String> = cfg.profiles.iter().map(|p| p.name.clone()).collect();
        drop(cfg);

        if rules.is_empty() {
            let lbl = Label::new(Some("No rules configured. Click 'Add Rule' to auto-pause on fullscreen or specific apps."));
            lbl.add_css_class("dim-label");
            lbl.set_margin_top(6);
            lbl.set_margin_bottom(6);
            self.rules_list.append(&lbl);
            return;
        }

        for (idx, rule) in rules.into_iter().enumerate() {
            let exp = adw::ExpanderRow::new();
            exp.set_title(&rule.name);
            exp.set_subtitle(&format!(
                "{} • {}",
                if rule.match_type == "fullscreen" {
                    "Fullscreen / Media Inhibition"
                } else {
                    rule.app_pattern.as_deref().unwrap_or("App pattern")
                },
                rule.action
            ));

            let en_sw = Switch::new();
            en_sw.set_active(rule.enabled);
            en_sw.set_valign(gtk4::Align::Center);
            {
                let cfg = self.cfg.clone();
                en_sw.connect_active_notify(move |s| {
                    if let Some(r) = cfg.borrow_mut().rules.get_mut(idx) {
                        r.enabled = s.is_active();
                    }
                });
            }
            exp.add_suffix(&en_sw);

            let del_btn = Button::from_icon_name("user-trash-symbolic");
            del_btn.add_css_class("flat");
            del_btn.set_valign(gtk4::Align::Center);
            {
                let cfg = self.cfg.clone();
                let list = self.rules_list.clone();
                del_btn.connect_clicked(move |_| {
                    let mut c = cfg.borrow_mut();
                    if idx < c.rules.len() {
                        c.rules.remove(idx);
                    }
                    if let Some(item) = list.observe_children().item(idx as u32) {
                        if let Ok(w) = item.downcast::<gtk4::Widget>() {
                            w.set_visible(false);
                        }
                    }
                });
            }
            exp.add_suffix(&del_btn);

            let name_entry = Entry::new();
            name_entry.set_text(&rule.name);
            name_entry.set_valign(gtk4::Align::Center);
            {
                let cfg = self.cfg.clone();
                name_entry.connect_changed(move |e| {
                    if let Some(r) = cfg.borrow_mut().rules.get_mut(idx) {
                        r.name = e.text().to_string();
                    }
                });
            }
            let r_name = adw::ActionRow::new();
            r_name.set_title("Rule Name");
            r_name.add_suffix(&name_entry);
            exp.add_row(&r_name);

            let match_dd = DropDown::new(
                Some(StringList::new(&["Fullscreen / Media Inhibition", "Running / Active App Pattern"])),
                None::<gtk4::Expression>,
            );
            match_dd.set_selected(if rule.match_type == "fullscreen" { 0 } else { 1 });
            match_dd.set_valign(gtk4::Align::Center);
            let pat_entry = Entry::new();
            pat_entry.set_text(rule.app_pattern.as_deref().unwrap_or("mpv|vlc"));
            pat_entry.set_valign(gtk4::Align::Center);
            pat_entry.set_sensitive(rule.match_type != "fullscreen");
            {
                let cfg = self.cfg.clone();
                let pat = pat_entry.clone();
                match_dd.connect_selected_notify(move |dd| {
                    let is_fs = dd.selected() == 0;
                    pat.set_sensitive(!is_fs);
                    if let Some(r) = cfg.borrow_mut().rules.get_mut(idx) {
                        r.match_type = if is_fs { "fullscreen" } else { "app" }.to_string();
                    }
                });
            }
            {
                let cfg = self.cfg.clone();
                pat_entry.connect_changed(move |e| {
                    if let Some(r) = cfg.borrow_mut().rules.get_mut(idx) {
                        r.app_pattern = Some(e.text().to_string());
                    }
                });
            }
            let r_match = adw::ActionRow::new();
            r_match.set_title("Trigger Condition");
            r_match.add_suffix(&match_dd);
            exp.add_row(&r_match);

            let r_pat = adw::ActionRow::new();
            r_pat.set_title("App Pattern (| separated)");
            r_pat.set_subtitle("Case-insensitive substring, e.g. mpv|vlc|blender|steam");
            r_pat.add_suffix(&pat_entry);
            exp.add_row(&r_pat);

            let mut action_labels = vec!["Pause Auto-Brightness".to_string()];
            let mut action_values = vec!["pause".to_string()];
            for pname in &profile_names {
                action_labels.push(format!("Switch to Profile: {pname}"));
                action_values.push(format!("profile:{pname}"));
            }
            let label_refs: Vec<&str> = action_labels.iter().map(String::as_str).collect();
            let action_dd = DropDown::new(Some(StringList::new(&label_refs)), None::<gtk4::Expression>);
            let sel_action = action_values
                .iter()
                .position(|a| a == &rule.action)
                .unwrap_or(0);
            action_dd.set_selected(sel_action as u32);
            action_dd.set_valign(gtk4::Align::Center);
            {
                let cfg = self.cfg.clone();
                let vals = action_values.clone();
                action_dd.connect_selected_notify(move |dd| {
                    if let Some(val) = vals.get(dd.selected() as usize) {
                        if let Some(r) = cfg.borrow_mut().rules.get_mut(idx) {
                            r.action = val.clone();
                        }
                    }
                });
            }
            let r_act = adw::ActionRow::new();
            r_act.set_title("Action");
            r_act.add_suffix(&action_dd);
            exp.add_row(&r_act);

            let card = GtkBox::new(Orientation::Vertical, 0);
            card.add_css_class("card");
            card.append(&exp);
            self.rules_list.append(&card);
        }
    }

    fn rebuild_outputs_list(&self) {
        while let Some(child) = self.outputs_list.first_child() {
            self.outputs_list.remove(&child);
        }

        let cfg = self.cfg.borrow();
        let mut items: Vec<(String, String)> = self.known_outputs.borrow().clone();
        for b in &cfg.output.backlight {
            if !items.iter().any(|(n, _)| n == &b.name) {
                items.push((b.name.clone(), "backlight".to_string()));
            }
        }
        for d in &cfg.output.ddcutil {
            if !items.iter().any(|(n, _)| n == &d.name) {
                items.push((d.name.clone(), "ddc".to_string()));
            }
        }
        drop(cfg);

        if items.is_empty() {
            let lbl = Label::new(Some("No outputs detected yet. Start daemon or add outputs in config."));
            lbl.add_css_class("dim-label");
            self.outputs_list.append(&lbl);
            return;
        }

        for (name, kind) in items {
            if kind == "keyboard" {
                continue;
            }
            let cfg_ref = self.cfg.borrow();
            let (enabled, gamma, capturer_str, is_manual) = if kind == "ddc" {
                let d = cfg_ref.output.ddcutil.iter().find(|x| x.name == name);
                (
                    d.and_then(|x| x.enabled).unwrap_or(true),
                    d.and_then(|x| x.gamma).unwrap_or(true),
                    d.and_then(|x| x.capturer.as_ref()).map(|c| c.as_str()).unwrap_or("auto").to_string(),
                    matches!(d.and_then(|x| x.predictor.as_ref()), Some(Predictor::Manual { .. })),
                )
            } else {
                let b = cfg_ref.output.backlight.iter().find(|x| x.name == name);
                (
                    b.and_then(|x| x.enabled).unwrap_or(true),
                    b.and_then(|x| x.gamma).unwrap_or(true),
                    b.and_then(|x| x.capturer.as_ref()).map(|c| c.as_str()).unwrap_or("auto").to_string(),
                    matches!(b.and_then(|x| x.predictor.as_ref()), Some(Predictor::Manual { .. })),
                )
            };
            drop(cfg_ref);

            let exp = adw::ExpanderRow::new();
            exp.set_title(&format!("{name} ({kind})"));
            exp.set_subtitle(&format!(
                "Predictor: {} • Capturer: {}",
                if is_manual { "Manual" } else { "Adaptive" },
                capturer_str
            ));

            let en_sw = Switch::new();
            en_sw.set_active(enabled);
            en_sw.set_valign(gtk4::Align::Center);
            {
                let cfg = self.cfg.clone();
                let n = name.clone();
                let k = kind.clone();
                en_sw.connect_active_notify(move |s| {
                    mutate_output_cfg(&mut cfg.borrow_mut(), &n, &k, |b, d| {
                        if let Some(b) = b {
                            b.enabled = Some(s.is_active());
                        }
                        if let Some(d) = d {
                            d.enabled = Some(s.is_active());
                        }
                    });
                });
            }
            let r_en = adw::ActionRow::new();
            r_en.set_title("Enabled");
            r_en.add_suffix(&en_sw);
            exp.add_row(&r_en);

            let gamma_sw = Switch::new();
            gamma_sw.set_active(gamma);
            gamma_sw.set_valign(gtk4::Align::Center);
            {
                let cfg = self.cfg.clone();
                let n = name.clone();
                let k = kind.clone();
                gamma_sw.connect_active_notify(move |s| {
                    mutate_output_cfg(&mut cfg.borrow_mut(), &n, &k, |b, d| {
                        if let Some(b) = b {
                            b.gamma = Some(s.is_active());
                        }
                        if let Some(d) = d {
                            d.gamma = Some(s.is_active());
                        }
                    });
                });
            }
            let r_gamma = adw::ActionRow::new();
            r_gamma.set_title("Gamma Control (Dim & Color Temp)");
            r_gamma.add_suffix(&gamma_sw);
            exp.add_row(&r_gamma);

            let cap_labels: Vec<&str> = Capturer::ALL.iter().map(|(_, l)| *l).collect();
            let cap_dd = DropDown::new(Some(StringList::new(&cap_labels)), None::<gtk4::Expression>);
            let cap_idx = Capturer::ALL
                .iter()
                .position(|(id, _)| *id == capturer_str)
                .unwrap_or(0);
            cap_dd.set_selected(cap_idx as u32);
            cap_dd.set_valign(gtk4::Align::Center);
            {
                let cfg = self.cfg.clone();
                let n = name.clone();
                let k = kind.clone();
                cap_dd.connect_selected_notify(move |dd| {
                    if let Some((id, _)) = Capturer::ALL.get(dd.selected() as usize) {
                        mutate_output_cfg(&mut cfg.borrow_mut(), &n, &k, |b, d| {
                            if let Some(b) = b {
                                b.capturer = Some(Capturer::from_str(id));
                            }
                            if let Some(d) = d {
                                d.capturer = Some(Capturer::from_str(id));
                            }
                        });
                    }
                });
            }
            let r_cap = adw::ActionRow::new();
            r_cap.set_title("Screen Capturer");
            r_cap.add_suffix(&cap_dd);
            exp.add_row(&r_cap);

            let pred_dd = DropDown::new(
                Some(StringList::new(&["Adaptive (Learns preferences)", "Manual (Interpolation points)"])),
                None::<gtk4::Expression>,
            );
            pred_dd.set_selected(if is_manual { 1 } else { 0 });
            pred_dd.set_valign(gtk4::Align::Center);
            {
                let cfg = self.cfg.clone();
                let n = name.clone();
                let k = kind.clone();
                pred_dd.connect_selected_notify(move |dd| {
                    let manual = dd.selected() == 1;
                    mutate_output_cfg(&mut cfg.borrow_mut(), &n, &k, |b, d| {
                        let new_pred = if manual {
                            Predictor::Manual {
                                points: vec![
                                    config::ManualPoint { als: 0, luma: 0, reduction: 0 },
                                    config::ManualPoint { als: 0, luma: 100, reduction: 50 },
                                    config::ManualPoint { als: 500, luma: 0, reduction: 0 },
                                    config::ManualPoint { als: 500, luma: 100, reduction: 10 },
                                ],
                                thresholds: None,
                            }
                        } else {
                            Predictor::Adaptive
                        };
                        if let Some(b) = b {
                            if manual && matches!(b.predictor, Some(Predictor::Manual { .. })) {
                                return;
                            }
                            b.predictor = Some(new_pred.clone());
                        }
                        if let Some(d) = d {
                            if manual && matches!(d.predictor, Some(Predictor::Manual { .. })) {
                                return;
                            }
                            d.predictor = Some(new_pred);
                        }
                    });
                });
            }
            let r_pred = adw::ActionRow::new();
            r_pred.set_title("Predictor Algorithm");
            r_pred.add_suffix(&pred_dd);
            exp.add_row(&r_pred);

            let card = GtkBox::new(Orientation::Vertical, 0);
            card.add_css_class("card");
            card.append(&exp);
            self.outputs_list.append(&card);
        }
    }

    fn save_and_apply(&self) {
        {
            let mut cfg = self.cfg.borrow_mut();
            cfg.transition = Some(config::Transition {
                duration_ms: self
                    .custom_duration_chk
                    .is_active()
                    .then(|| self.duration_spin.value() as u64),
                hysteresis_percent: Some(self.hysteresis_spin.value() as u8),
                manual_grace_secs: Some(self.grace_spin.value() as u64),
            });
            cfg.gamma_schedule = Some(config::GammaSchedule {
                enabled: self.gs_enabled.is_active(),
                day_temperature: self.gs_day_temp.value() as u32,
                night_temperature: self.gs_night_temp.value() as u32,
                night_start: self.gs_night_start.text().to_string(),
                night_end: self.gs_night_end.text().to_string(),
            });
            if let Err(e) = config::save(&cfg) {
                (self.toast_cb)(&format!("Save failed: {e}"));
                return;
            }
        }
        self.rebuild_rules_list();
        self.rebuild_outputs_list();
        match ipc::send_command("reload") {
            Ok(_) => {
                (self.on_saved)();
                (self.toast_cb)("Saved & applied tuning and rules live");
            }
            Err(e) => (self.toast_cb)(&format!("Saved to config.toml ({e})")),
        }
    }
}

fn mutate_output_cfg(
    cfg: &mut Config,
    name: &str,
    kind: &str,
    f: impl FnOnce(Option<&mut config::BacklightOutput>, Option<&mut config::DdcUtilOutput>),
) {
    if kind == "ddc" {
        let pos = cfg.output.ddcutil.iter().position(|x| x.name == name);
        let idx = match pos {
            Some(i) => i,
            None => {
                cfg.output.ddcutil.push(config::DdcUtilOutput {
                    name: name.to_string(),
                    identifier: None,
                    capturer: None,
                    vulkan_device: None,
                    predictor: None,
                    gamma: None,
                    enabled: None,
                    min_brightness: None,
                    max_brightness: None,
                });
                cfg.output.ddcutil.len() - 1
            }
        };
        f(None, Some(&mut cfg.output.ddcutil[idx]));
    } else {
        let pos = cfg.output.backlight.iter().position(|x| x.name == name);
        let idx = match pos {
            Some(i) => i,
            None => {
                cfg.output.backlight.push(config::BacklightOutput {
                    name: name.to_string(),
                    path: None,
                    capturer: None,
                    vulkan_device: None,
                    predictor: None,
                    gamma: None,
                    enabled: None,
                    min_brightness: None,
                    max_brightness: None,
                });
                cfg.output.backlight.len() - 1
            }
        };
        f(Some(&mut cfg.output.backlight[idx]), None);
    }
}

fn spin_row(title: &str, subtitle: &str, spin: &SpinButton) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.set_subtitle(subtitle);
    spin.set_valign(gtk4::Align::Center);
    row.add_suffix(spin);
    row
}
