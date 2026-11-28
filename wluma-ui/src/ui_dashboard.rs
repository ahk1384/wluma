use crate::charts::{build_telemetry_chart, TelemetryHistory};
use crate::ipc::{self, OutputStatus, StatusSnapshot};
use gtk4::prelude::*;
use gtk4::{
    Adjustment, Box as GtkBox, Button, DropDown, Label, Orientation, Scale, SpinButton, StringList,
    Switch, Widget,
};
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub struct DashboardView {
    pub root: GtkBox,
    conn_badge: Label,
    start_daemon_btn: Button,
    power_badge: Label,
    als_label: Label,
    rule_badge: Label,
    profile_dropdown: DropDown,
    profile_list: Rc<RefCell<Vec<Option<String>>>>,
    updating_controls: Rc<RefCell<bool>>,
    pause_all_btn: Button,
    outputs_box: GtkBox,
    output_cards: RefCell<HashMap<String, OutputCardWidgets>>,
    telemetry_history: Rc<RefCell<TelemetryHistory>>,
    telemetry_area: gtk4::DrawingArea,
    toast_cb: Rc<dyn Fn(&str)>,
}

struct OutputCardWidgets {
    status_badge: Label,
    luma_label: Label,
    limits_badge: Label,
    brightness_scale: Scale,
    brightness_value: Label,
    min_spin: SpinButton,
    max_spin: SpinButton,
    dim_row: Option<(Scale, Label)>,
    temp_row: Option<(Scale, Label)>,
    pause_btn: Button,
}

impl DashboardView {
    pub fn new(toast_cb: Rc<dyn Fn(&str)>) -> Self {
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

        let updating_controls = Rc::new(RefCell::new(false));
        let profile_list: Rc<RefCell<Vec<Option<String>>>> = Rc::new(RefCell::new(vec![None]));

        // Status Overview Card
        let status_group = adw::PreferencesGroup::new();
        status_group.set_title("Live Status & Quick Controls");

        let status_row = GtkBox::new(Orientation::Horizontal, 12);
        status_row.set_margin_top(10);
        status_row.set_margin_bottom(10);
        status_row.set_margin_start(12);
        status_row.set_margin_end(12);

        let conn_badge = Label::new(Some("Connecting..."));
        conn_badge.add_css_class("caption");
        conn_badge.add_css_class("pill");

        let power_badge = Label::new(Some("Power: -"));
        power_badge.add_css_class("caption");
        power_badge.add_css_class("pill");

        let als_label = Label::new(Some("ALS: -"));
        als_label.add_css_class("caption");
        als_label.add_css_class("pill");

        let rule_badge = Label::new(Some(""));
        rule_badge.add_css_class("caption");
        rule_badge.add_css_class("accent");
        rule_badge.set_visible(false);

        let start_daemon_btn = Button::with_label("Start Daemon");
        start_daemon_btn.add_css_class("suggested-action");
        start_daemon_btn.set_visible(false);
        let toast_start = toast_cb.clone();
        start_daemon_btn.connect_clicked(move |_| match crate::service::start_daemon() {
            Ok(()) => toast_start("Started wluma daemon"),
            Err(e) => toast_start(&format!("Failed to start daemon: {e}")),
        });

        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        status_row.append(&conn_badge);
        status_row.append(&power_badge);
        status_row.append(&als_label);
        status_row.append(&rule_badge);
        status_row.append(&spacer);
        status_row.append(&start_daemon_btn);

        let status_card = GtkBox::new(Orientation::Vertical, 0);
        status_card.add_css_class("card");
        status_card.append(&status_row);

        // Quick Action Row: Profile selector + Master Pause + Timed Pause
        let action_row = GtkBox::new(Orientation::Horizontal, 8);
        action_row.set_margin_top(6);
        action_row.set_margin_bottom(10);
        action_row.set_margin_start(12);
        action_row.set_margin_end(12);

        let profile_lbl = Label::new(Some("Profile:"));
        let profile_dropdown = DropDown::new(Some(StringList::new(&["Auto (Power-based)"])), None::<gtk4::Expression>);
        {
            let profile_list = profile_list.clone();
            let updating = updating_controls.clone();
            let toast = toast_cb.clone();
            profile_dropdown.connect_selected_notify(move |dd| {
                if *updating.borrow() {
                    return;
                }
                let idx = dd.selected() as usize;
                let selected = profile_list.borrow().get(idx).cloned().flatten();
                let arg = selected.as_deref().unwrap_or("auto");
                if let Err(e) = ipc::send_command(&format!("profile\tset\t{arg}")) {
                    toast(&format!("Profile switch failed: {e}"));
                }
            });
        }

        let pause_all_btn = Button::with_label("Pause All");
        pause_all_btn.add_css_class("pill");
        {
            let toast = toast_cb.clone();
            pause_all_btn.connect_clicked(move |_| {
                if let Err(e) = ipc::send_command("toggle\t*") {
                    toast(&format!("Toggle failed: {e}"));
                }
            });
        }

        let action_spacer = GtkBox::new(Orientation::Horizontal, 0);
        action_spacer.set_hexpand(true);

        action_row.append(&profile_lbl);
        action_row.append(&profile_dropdown);
        action_row.append(&action_spacer);
        action_row.append(&pause_all_btn);

        for (lbl, dur_secs) in [("15m", 900), ("30m", 1800), ("1h", 3600), ("2h", 7200)] {
            let btn = Button::with_label(lbl);
            btn.set_tooltip_text(Some(&format!("Pause auto-brightness for {lbl}")));
            let toast = toast_cb.clone();
            btn.connect_clicked(move |_| {
                match ipc::send_command(&format!("pause\t*\t{dur_secs}")) {
                    Ok(_) => toast(&format!("Paused auto-brightness for {lbl}")),
                    Err(e) => toast(&format!("Pause failed: {e}")),
                }
            });
            action_row.append(&btn);
        }

        status_card.append(&gtk4::Separator::new(Orientation::Horizontal));
        status_card.append(&action_row);
        status_group.add(&status_card);
        content.append(&status_group);

        // Live Telemetry Chart
        let chart_group = adw::PreferencesGroup::new();
        chart_group.set_title("Live Telemetry");
        let telemetry_history = Rc::new(RefCell::new(TelemetryHistory::new()));
        let telemetry_area = build_telemetry_chart(telemetry_history.clone());
        let chart_frame = GtkBox::new(Orientation::Vertical, 0);
        chart_frame.add_css_class("card");
        chart_frame.set_overflow(gtk4::Overflow::Hidden);
        chart_frame.append(&telemetry_area);
        chart_group.add(&chart_frame);
        content.append(&chart_group);

        // Per-Output Control Cards
        let outputs_group = adw::PreferencesGroup::new();
        outputs_group.set_title("Displays & Keyboards");
        outputs_group.set_description(Some(
            "Adjust live brightness, set manual Min/Max limits, or teach the adaptive engine.",
        ));
        let outputs_box = GtkBox::new(Orientation::Vertical, 12);
        outputs_group.add(&outputs_box);
        content.append(&outputs_group);

        Self {
            root,
            conn_badge,
            start_daemon_btn,
            power_badge,
            als_label,
            rule_badge,
            profile_dropdown,
            profile_list,
            updating_controls,
            pause_all_btn,
            outputs_box,
            output_cards: RefCell::new(HashMap::new()),
            telemetry_history,
            telemetry_area,
            toast_cb,
        }
    }

    pub fn update(&self, snapshot: Option<&StatusSnapshot>) {
        let Some(s) = snapshot else {
            self.conn_badge.set_text("Daemon Offline");
            self.start_daemon_btn.set_visible(true);
            self.power_badge.set_text("Power: -");
            self.als_label.set_text("ALS: -");
            self.rule_badge.set_visible(false);
            return;
        };

        self.conn_badge.set_text("Daemon Connected");
        self.start_daemon_btn.set_visible(false);
        self.power_badge.set_text(if s.power_source == "battery" {
            "On Battery"
        } else {
            "AC Power"
        });
        let als_text = match s.als.value {
            Some(v) => format!("ALS ({}): {v}", s.als.kind),
            None => format!("ALS ({}): -", s.als.kind),
        };
        self.als_label.set_text(&als_text);

        if let Some(rule) = &s.active_rule {
            self.rule_badge.set_text(&format!("Rule: {rule}"));
            self.rule_badge.set_visible(true);
        } else {
            self.rule_badge.set_visible(false);
        }

        let any_manual_paused = s.outputs.iter().any(|o| o.manual_pause);
        self.pause_all_btn.set_label(if any_manual_paused {
            "Resume All"
        } else {
            "Pause All"
        });

        // Update profile dropdown if profiles changed
        {
            *self.updating_controls.borrow_mut() = true;
            let mut desired_items: Vec<Option<String>> = vec![None];
            for p in &s.profiles {
                desired_items.push(Some(p.clone()));
            }
            if *self.profile_list.borrow() != desired_items {
                let labels: Vec<&str> = desired_items
                    .iter()
                    .map(|p| p.as_deref().unwrap_or("Auto (Power-based)"))
                    .collect();
                self.profile_dropdown
                    .set_model(Some(&StringList::new(&labels)));
                *self.profile_list.borrow_mut() = desired_items.clone();
            }
            let selected_idx = desired_items
                .iter()
                .position(|p| p.as_deref() == s.active_profile.as_deref())
                .unwrap_or(0);
            self.profile_dropdown.set_selected(selected_idx as u32);
            *self.updating_controls.borrow_mut() = false;
        }

        // Update telemetry chart
        self.telemetry_history.borrow_mut().push_from_snapshot(s, None);
        self.telemetry_area.queue_draw();

        // Sync output cards
        let existing_keys: Vec<String> = self.output_cards.borrow().keys().cloned().collect();
        let new_keys: Vec<String> = s.outputs.iter().map(|o| o.name.clone()).collect();
        if existing_keys != new_keys {
            while let Some(child) = self.outputs_box.first_child() {
                self.outputs_box.remove(&child);
            }
            self.output_cards.borrow_mut().clear();
            for output in &s.outputs {
                let (widget, widgets) = self.build_output_card(output);
                self.outputs_box.append(&widget);
                self.output_cards
                    .borrow_mut()
                    .insert(output.name.clone(), widgets);
            }
        }

        *self.updating_controls.borrow_mut() = true;
        let cards = self.output_cards.borrow();
        for output in &s.outputs {
            if let Some(card) = cards.get(&output.name) {
                let mut state_text = output.state.clone();
                if let Some(secs) = output.pause_remaining_secs {
                    let mins = (secs + 59) / 60;
                    state_text = format!("{state_text} ({mins}m left)");
                }
                card.status_badge.set_text(&state_text);

                let luma_str = match (output.luma, output.raw_prediction) {
                    (Some(l), Some(raw)) => format!("Luma: {l}%  •  Model: {raw}%"),
                    (Some(l), None) => format!("Luma: {l}%"),
                    (None, Some(raw)) => format!("Model: {raw}%"),
                    (None, None) => "ALS-only".to_string(),
                };
                card.luma_label.set_text(&luma_str);

                let policy_str = if output.reduction_percent > 0 {
                    format!(
                        "Limits: {}%–{}%  (-{}%)",
                        output.min_percent, output.max_percent, output.reduction_percent
                    )
                } else {
                    format!("Limits: {}%–{}%", output.min_percent, output.max_percent)
                };
                card.limits_badge.set_text(&policy_str);

                if let Some(b) = output.brightness {
                    if !card.brightness_scale.has_focus() {
                        card.brightness_scale.set_value(b as f64);
                    }
                    card.brightness_value.set_text(&format!("{b}%"));
                }
                if !card.min_spin.has_focus() {
                    card.min_spin.set_value(output.min_percent as f64);
                }
                if !card.max_spin.has_focus() {
                    card.max_spin.set_value(output.max_percent as f64);
                }

                if let (Some((dim_scale, dim_lbl)), Some(dim)) = (&card.dim_row, output.dim) {
                    if !dim_scale.has_focus() {
                        dim_scale.set_value(dim as f64);
                    }
                    dim_lbl.set_text(&format!("{dim}%"));
                }
                if let (Some((temp_scale, temp_lbl)), Some(temp)) =
                    (&card.temp_row, output.temperature)
                {
                    if !temp_scale.has_focus() {
                        temp_scale.set_value(temp as f64);
                    }
                    temp_lbl.set_text(&format!("{temp}K"));
                }
                card.pause_btn.set_label(if output.manual_pause {
                    "Resume"
                } else {
                    "Pause"
                });
            }
        }
        *self.updating_controls.borrow_mut() = false;
    }

    fn build_output_card(&self, output: &OutputStatus) -> (Widget, OutputCardWidgets) {
        let card = GtkBox::new(Orientation::Vertical, 10);
        card.add_css_class("card");
        card.set_margin_top(2);
        card.set_margin_bottom(2);

        let inner = GtkBox::new(Orientation::Vertical, 10);
        inner.set_margin_top(12);
        inner.set_margin_bottom(12);
        inner.set_margin_start(14);
        inner.set_margin_end(14);
        card.append(&inner);

        // Header row
        let header = GtkBox::new(Orientation::Horizontal, 8);
        let title = Label::new(Some(&format!(
            "{} ({})",
            output.name, output.kind
        )));
        title.add_css_class("heading");

        let luma_label = Label::new(Some(""));
        luma_label.add_css_class("caption");
        luma_label.add_css_class("dim-label");

        let limits_badge = Label::new(Some(""));
        limits_badge.add_css_class("caption");
        limits_badge.add_css_class("dim-label");

        let status_badge = Label::new(Some(&output.state));
        status_badge.add_css_class("caption");
        status_badge.add_css_class("pill");

        let h_spacer = GtkBox::new(Orientation::Horizontal, 0);
        h_spacer.set_hexpand(true);

        let pause_btn = Button::with_label(if output.manual_pause { "Resume" } else { "Pause" });
        {
            let name = output.name.clone();
            let toast = self.toast_cb.clone();
            pause_btn.connect_clicked(move |_| {
                if let Err(e) = ipc::send_command(&format!("toggle\t{name}")) {
                    toast(&format!("Toggle failed: {e}"));
                }
            });
        }

        let teach_btn = Button::with_label("Teach");
        teach_btn.set_tooltip_text(Some(
            "Teach Adaptive predictor to remember current brightness for this ambient light & screen luma",
        ));
        {
            let name = output.name.clone();
            let toast = self.toast_cb.clone();
            teach_btn.connect_clicked(move |_| {
                match ipc::send_command(&format!("learn-data\tteach\t{name}")) {
                    Ok(_) => toast(&format!("Learned current state for {name}")),
                    Err(e) => toast(&format!("Teach failed: {e}")),
                }
            });
        }

        header.append(&title);
        header.append(&luma_label);
        header.append(&limits_badge);
        header.append(&h_spacer);
        header.append(&status_badge);
        header.append(&teach_btn);
        header.append(&pause_btn);
        inner.append(&header);

        // Brightness slider
        let b_row = GtkBox::new(Orientation::Horizontal, 10);
        let b_lbl = Label::new(Some("Brightness"));
        b_lbl.set_width_chars(12);
        b_lbl.set_xalign(0.0);
        let brightness_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
        brightness_scale.set_hexpand(true);
        brightness_scale.set_value(output.brightness.unwrap_or(50) as f64);
        let brightness_value = Label::new(Some(&format!("{}%", output.brightness.unwrap_or(0))));
        brightness_value.set_width_chars(5);
        {
            let name = output.name.clone();
            let updating = self.updating_controls.clone();
            let val_lbl = brightness_value.clone();
            brightness_scale.connect_value_changed(move |scale| {
                let pct = scale.value().round() as u8;
                val_lbl.set_text(&format!("{pct}%"));
                if *updating.borrow() {
                    return;
                }
                let _ = ipc::send_command(&format!("set\tbrightness\t{name}\t{pct}%"));
            });
        }
        b_row.append(&b_lbl);
        b_row.append(&brightness_scale);
        b_row.append(&brightness_value);
        inner.append(&b_row);

        // Manual Min / Max Limits row (for display outputs)
        let min_adj = Adjustment::new(output.min_percent as f64, 0.0, 100.0, 1.0, 5.0, 0.0);
        let max_adj = Adjustment::new(output.max_percent as f64, 0.0, 100.0, 1.0, 5.0, 0.0);
        let min_spin = SpinButton::new(Some(&min_adj), 1.0, 0);
        let max_spin = SpinButton::new(Some(&max_adj), 1.0, 0);
        if output.kind != "keyboard" {
            let lim_row = GtkBox::new(Orientation::Horizontal, 8);
            let lim_lbl = Label::new(Some("Min / Max (%)"));
            lim_lbl.set_width_chars(12);
            lim_lbl.set_xalign(0.0);
            let apply_lim_btn = Button::with_label("Apply Limits");
            {
                let name = output.name.clone();
                let min_s = min_spin.clone();
                let max_s = max_spin.clone();
                let toast = self.toast_cb.clone();
                apply_lim_btn.connect_clicked(move |_| {
                    let min_v = min_s.value() as u8;
                    let max_v = max_s.value() as u8;
                    if min_v > max_v {
                        toast("Min brightness cannot exceed Max brightness");
                        return;
                    }
                    match ipc::send_command(&format!("limits\tset\t{name}\t{min_v}%\t{max_v}%")) {
                        Ok(_) => toast(&format!("Applied limits {min_v}%–{max_v}% to {name}")),
                        Err(e) => toast(&format!("Failed to apply limits: {e}")),
                    }
                });
            }
            lim_row.append(&lim_lbl);
            lim_row.append(&Label::new(Some("Min:")));
            lim_row.append(&min_spin);
            lim_row.append(&Label::new(Some("Max:")));
            lim_row.append(&max_spin);
            lim_row.append(&apply_lim_btn);
            inner.append(&lim_row);
        }

        // Gamma Dim & Temperature (if available)
        let dim_row = if output.dim.is_some() {
            let row = GtkBox::new(Orientation::Horizontal, 10);
            let lbl = Label::new(Some("Software Dim"));
            lbl.set_width_chars(12);
            lbl.set_xalign(0.0);
            let scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
            scale.set_hexpand(true);
            scale.set_value(output.dim.unwrap_or(0) as f64);
            let val_lbl = Label::new(Some(&format!("{}%", output.dim.unwrap_or(0))));
            val_lbl.set_width_chars(5);
            {
                let name = output.name.clone();
                let updating = self.updating_controls.clone();
                let vl = val_lbl.clone();
                scale.connect_value_changed(move |s| {
                    let v = s.value().round() as u8;
                    vl.set_text(&format!("{v}%"));
                    if *updating.borrow() {
                        return;
                    }
                    let _ = ipc::send_command(&format!("set\tdim\t{name}\t{v}%"));
                });
            }
            row.append(&lbl);
            row.append(&scale);
            row.append(&val_lbl);
            inner.append(&row);
            Some((scale, val_lbl))
        } else {
            None
        };

        let temp_row = if output.temperature.is_some() {
            let row = GtkBox::new(Orientation::Horizontal, 10);
            let lbl = Label::new(Some("Color Temp"));
            lbl.set_width_chars(12);
            lbl.set_xalign(0.0);
            let scale = Scale::with_range(Orientation::Horizontal, 2000.0, 10000.0, 100.0);
            scale.set_hexpand(true);
            scale.set_value(output.temperature.unwrap_or(6500) as f64);
            let val_lbl = Label::new(Some(&format!("{}K", output.temperature.unwrap_or(6500))));
            val_lbl.set_width_chars(6);
            {
                let name = output.name.clone();
                let updating = self.updating_controls.clone();
                let vl = val_lbl.clone();
                scale.connect_value_changed(move |s| {
                    let v = (s.value() / 50.0).round() as u32 * 50;
                    vl.set_text(&format!("{v}K"));
                    if *updating.borrow() {
                        return;
                    }
                    let _ = ipc::send_command(&format!("set\ttemperature\t{name}\t{v}K"));
                });
            }
            let neutral_btn = Button::with_label("6500K");
            {
                let name = output.name.clone();
                neutral_btn.connect_clicked(move |_| {
                    let _ = ipc::send_command(&format!("set\ttemperature\t{name}\tneutral"));
                });
            }
            row.append(&lbl);
            row.append(&scale);
            row.append(&val_lbl);
            row.append(&neutral_btn);
            inner.append(&row);
            Some((scale, val_lbl))
        } else {
            None
        };

        // Dummy Switch usage suppressed if unused; we keep imports clean
        let _ = Switch::new();

        (
            card.upcast(),
            OutputCardWidgets {
                status_badge,
                luma_label,
                limits_badge,
                brightness_scale,
                brightness_value,
                min_spin,
                max_spin,
                dim_row,
                temp_row,
                pause_btn,
            },
        )
    }
}
