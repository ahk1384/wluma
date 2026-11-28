use crate::charts::build_learned_scatter_chart;
use crate::config::{self, Config, ManualPoint, Predictor};
use crate::ipc::{self, LearnedPointSummary, StatusSnapshot};
use gtk4::prelude::*;
use gtk4::{Adjustment, Box as GtkBox, Button, DropDown, Label, Orientation, SpinButton, StringList};
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

pub struct LearningView {
    pub root: GtkBox,
    cfg: Rc<RefCell<Config>>,
    toast_cb: Rc<dyn Fn(&str)>,
    output_dd: DropDown,
    output_names: RefCell<Vec<String>>,
    kind_dd: DropDown,
    scatter_points: Rc<RefCell<Vec<LearnedPointSummary>>>,
    scatter_area: gtk4::DrawingArea,
    entries_list: GtkBox,
    manual_output_lbl: Label,
    manual_list: GtkBox,
}

impl LearningView {
    pub fn new(cfg: Rc<RefCell<Config>>, toast_cb: Rc<dyn Fn(&str)>) -> Rc<Self> {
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

        // Adaptive Data Inspector
        let adaptive_group = adw::PreferencesGroup::new();
        adaptive_group.set_title("Adaptive Learning Inspector");
        adaptive_group.set_description(Some(
            "View, teach, or clean up learned observations saved by the Adaptive predictor.",
        ));

        let controls_row = GtkBox::new(Orientation::Horizontal, 8);
        controls_row.set_margin_bottom(8);
        let output_dd = DropDown::new(Some(StringList::new(&["(No output)"])), None::<gtk4::Expression>);
        let kind_dd = DropDown::new(
            Some(StringList::new(&["brightness", "dim", "temperature"])),
            None::<gtk4::Expression>,
        );
        let refresh_btn = Button::with_label("Refresh");
        let teach_btn = Button::with_label("Teach Current");
        teach_btn.add_css_class("suggested-action");
        let clear_btn = Button::with_label("Reset Channel");
        clear_btn.add_css_class("destructive-action");

        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        controls_row.append(&output_dd);
        controls_row.append(&kind_dd);
        controls_row.append(&refresh_btn);
        controls_row.append(&spacer);
        controls_row.append(&teach_btn);
        controls_row.append(&clear_btn);
        adaptive_group.add(&controls_row);

        let scatter_points = Rc::new(RefCell::new(Vec::new()));
        let scatter_area = build_learned_scatter_chart(scatter_points.clone());
        let chart_card = GtkBox::new(Orientation::Vertical, 0);
        chart_card.add_css_class("card");
        chart_card.set_overflow(gtk4::Overflow::Hidden);
        chart_card.set_margin_bottom(10);
        chart_card.append(&scatter_area);
        adaptive_group.add(&chart_card);

        let entries_list = GtkBox::new(Orientation::Vertical, 4);
        adaptive_group.add(&entries_list);
        content.append(&adaptive_group);

        // Manual Predictor Curve Editor
        let manual_group = adw::PreferencesGroup::new();
        manual_group.set_title("Manual Predictor Curve Editor");
        manual_group.set_description(Some(
            "Edit (ALS, Luma -> Reduction %) interpolation points for outputs configured to use the Manual predictor.",
        ));
        let manual_btns = GtkBox::new(Orientation::Horizontal, 8);
        let add_pt_btn = Button::with_label("Add Point");
        let save_manual_btn = Button::with_label("Save & Apply Manual Points");
        save_manual_btn.add_css_class("suggested-action");
        manual_btns.append(&add_pt_btn);
        manual_btns.append(&save_manual_btn);
        manual_group.set_header_suffix(Some(&manual_btns));

        let manual_output_lbl = Label::new(Some("Select an output above"));
        manual_output_lbl.set_xalign(0.0);
        manual_output_lbl.add_css_class("caption");
        manual_output_lbl.add_css_class("dim-label");
        manual_group.add(&manual_output_lbl);

        let manual_list = GtkBox::new(Orientation::Vertical, 6);
        manual_group.add(&manual_list);
        content.append(&manual_group);

        let view = Rc::new(Self {
            root,
            cfg,
            toast_cb,
            output_dd,
            output_names: RefCell::new(Vec::new()),
            kind_dd,
            scatter_points,
            scatter_area,
            entries_list,
            manual_output_lbl,
            manual_list,
        });

        {
            let v = view.clone();
            view.output_dd.connect_selected_notify(move |_| {
                v.refresh_learned();
                v.rebuild_manual_points();
            });
        }
        {
            let v = view.clone();
            view.kind_dd.connect_selected_notify(move |_| v.refresh_learned());
        }
        {
            let v = view.clone();
            refresh_btn.connect_clicked(move |_| v.refresh_learned());
        }
        {
            let v = view.clone();
            teach_btn.connect_clicked(move |_| {
                if let Some(out) = v.selected_output() {
                    match ipc::send_command(&format!("learn-data\tteach\t{out}")) {
                        Ok(_) => {
                            (v.toast_cb)(&format!("Taught current state for {out} (takes ~1.5s to commit)"));
                        }
                        Err(e) => (v.toast_cb)(&format!("Teach failed: {e}")),
                    }
                }
            });
        }
        {
            let v = view.clone();
            clear_btn.connect_clicked(move |_| {
                if let (Some(out), kind) = (v.selected_output(), v.selected_kind()) {
                    match ipc::send_command(&format!("learn-data\tclear\t{out}\t{kind}")) {
                        Ok(_) => {
                            (v.toast_cb)(&format!("Cleared {kind} learned points for {out}"));
                            v.refresh_learned();
                        }
                        Err(e) => (v.toast_cb)(&format!("Clear failed: {e}")),
                    }
                }
            });
        }
        {
            let v = view.clone();
            add_pt_btn.connect_clicked(move |_| {
                v.add_manual_point();
            });
        }
        {
            let v = view.clone();
            save_manual_btn.connect_clicked(move |_| {
                v.save_manual_points();
            });
        }

        view
    }

    pub fn update_outputs_from_snapshot(&self, snapshot: Option<&StatusSnapshot>) {
        let Some(s) = snapshot else {
            return;
        };
        let names: Vec<String> = s.outputs.iter().map(|o| o.name.clone()).collect();
        if *self.output_names.borrow() != names && !names.is_empty() {
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            self.output_dd.set_model(Some(&StringList::new(&refs)));
            *self.output_names.borrow_mut() = names;
            self.output_dd.set_selected(0);
            self.refresh_learned();
            self.rebuild_manual_points();
        }
    }

    fn selected_output(&self) -> Option<String> {
        self.output_names
            .borrow()
            .get(self.output_dd.selected() as usize)
            .cloned()
    }

    fn selected_kind(&self) -> &'static str {
        match self.kind_dd.selected() {
            1 => "dim",
            2 => "temperature",
            _ => "brightness",
        }
    }

    pub fn refresh_learned(&self) {
        while let Some(child) = self.entries_list.first_child() {
            self.entries_list.remove(&child);
        }
        let Some(out) = self.selected_output() else {
            return;
        };
        let kind = self.selected_kind();
        let summary = match ipc::fetch_learned(&out) {
            Ok(s) => s,
            Err(_) => {
                self.scatter_points.borrow_mut().clear();
                self.scatter_area.queue_draw();
                return;
            }
        };

        let pts = match kind {
            "dim" => summary.dim,
            "temperature" => summary.temperature,
            _ => summary.brightness,
        };
        *self.scatter_points.borrow_mut() = pts.clone();
        self.scatter_area.queue_draw();

        if pts.is_empty() {
            let lbl = Label::new(Some("No learned observations stored for this channel yet."));
            lbl.add_css_class("dim-label");
            lbl.set_margin_top(6);
            self.entries_list.append(&lbl);
            return;
        }

        for (idx, pt) in pts.iter().enumerate() {
            let row = adw::ActionRow::new();
            let val_str = if let Some(max_v) = pt.max_value.filter(|&m| m > 0) {
                let pct = (pt.value as f64 / max_v as f64 * 100.0).round() as u64;
                format!("{pct}% ({}/{max_v})", pt.value)
            } else if kind == "temperature" {
                format!("{}K", pt.value)
            } else {
                format!("{}%", pt.value)
            };
            row.set_title(&format!("ALS: {}  •  Screen Luma: {}%", pt.als, pt.luma));
            row.set_subtitle(&format!("Learned {kind}: {val_str}"));

            let del_btn = Button::from_icon_name("user-trash-symbolic");
            del_btn.add_css_class("flat");
            del_btn.set_valign(gtk4::Align::Center);
            {
                let out_name = out.clone();
                let toast = self.toast_cb.clone();
                let list = self.entries_list.clone();
                del_btn.connect_clicked(move |btn| {
                    match ipc::send_command(&format!("learn-data\tdelete\t{out_name}\t{kind}\t{idx}")) {
                        Ok(_) => {
                            toast("Deleted learned point and reloaded predictor");
                            if let Some(parent) = btn.ancestor(adw::ActionRow::static_type()) {
                                parent.set_visible(false);
                            }
                            let _ = &list;
                        }
                        Err(e) => toast(&format!("Delete failed: {e}")),
                    }
                });
            }
            row.add_suffix(&del_btn);

            let card = GtkBox::new(Orientation::Vertical, 0);
            card.add_css_class("card");
            card.append(&row);
            self.entries_list.append(&card);
        }
    }

    pub fn rebuild_manual_points(&self) {
        while let Some(child) = self.manual_list.first_child() {
            self.manual_list.remove(&child);
        }
        let Some(out) = self.selected_output() else {
            return;
        };

        let cfg = self.cfg.borrow();
        let points = find_manual_points(&cfg, &out);
        drop(cfg);

        match points {
            None => {
                self.manual_output_lbl.set_text(&format!(
                    "'{out}' is using Adaptive predictor. Switch it to Manual in Tuning & Rules to edit points."
                ));
            }
            Some(pts) => {
                self.manual_output_lbl
                    .set_text(&format!("Editing Manual points for '{out}':"));
                for (idx, pt) in pts.into_iter().enumerate() {
                    let row = GtkBox::new(Orientation::Horizontal, 8);
                    row.set_margin_top(6);
                    row.set_margin_bottom(6);
                    row.set_margin_start(10);
                    row.set_margin_end(10);

                    let als_spin = SpinButton::new(Some(&Adjustment::new(pt.als as f64, 0.0, 100000.0, 10.0, 50.0, 0.0)), 1.0, 0);
                    let luma_spin = SpinButton::new(Some(&Adjustment::new(pt.luma as f64, 0.0, 100.0, 5.0, 10.0, 0.0)), 1.0, 0);
                    let red_spin = SpinButton::new(Some(&Adjustment::new(pt.reduction as f64, 0.0, 100.0, 5.0, 10.0, 0.0)), 1.0, 0);

                    {
                        let cfg = self.cfg.clone();
                        let o = out.clone();
                        als_spin.connect_value_changed(move |s| {
                            update_manual_point(&mut cfg.borrow_mut(), &o, idx, |p| {
                                p.als = s.value() as u64;
                            });
                        });
                    }
                    {
                        let cfg = self.cfg.clone();
                        let o = out.clone();
                        luma_spin.connect_value_changed(move |s| {
                            update_manual_point(&mut cfg.borrow_mut(), &o, idx, |p| {
                                p.luma = s.value() as u8;
                            });
                        });
                    }
                    {
                        let cfg = self.cfg.clone();
                        let o = out.clone();
                        red_spin.connect_value_changed(move |s| {
                            update_manual_point(&mut cfg.borrow_mut(), &o, idx, |p| {
                                p.reduction = s.value() as u64;
                            });
                        });
                    }

                    let del_btn = Button::from_icon_name("user-trash-symbolic");
                    del_btn.add_css_class("flat");
                    {
                        let cfg = self.cfg.clone();
                        let o = out.clone();
                        let r_box = row.clone();
                        del_btn.connect_clicked(move |_| {
                            remove_manual_point(&mut cfg.borrow_mut(), &o, idx);
                            if let Some(parent) = r_box.parent() {
                                parent.set_visible(false);
                            }
                        });
                    }

                    row.append(&Label::new(Some("ALS:")));
                    row.append(&als_spin);
                    row.append(&Label::new(Some("Luma %:")));
                    row.append(&luma_spin);
                    row.append(&Label::new(Some("Reduction %:")));
                    row.append(&red_spin);
                    let sp = GtkBox::new(Orientation::Horizontal, 0);
                    sp.set_hexpand(true);
                    row.append(&sp);
                    row.append(&del_btn);

                    let card = GtkBox::new(Orientation::Vertical, 0);
                    card.add_css_class("card");
                    card.append(&row);
                    self.manual_list.append(&card);
                }
            }
        }
    }

    fn add_manual_point(&self) {
        let Some(out) = self.selected_output() else {
            return;
        };
        let mut cfg = self.cfg.borrow_mut();
        let added = mutate_manual_points(&mut cfg, &out, |pts| {
            pts.push(ManualPoint {
                als: 100,
                luma: 50,
                reduction: 20,
            });
        });
        drop(cfg);
        if added {
            self.rebuild_manual_points();
        } else {
            (self.toast_cb)("Switch this output to Manual predictor in Tuning & Rules first");
        }
    }

    fn save_manual_points(&self) {
        let cfg = self.cfg.borrow();
        if let Err(e) = config::save(&cfg) {
            (self.toast_cb)(&format!("Save failed: {e}"));
            return;
        }
        drop(cfg);
        self.rebuild_manual_points();
        match ipc::send_command("reload") {
            Ok(_) => (self.toast_cb)("Saved & applied Manual predictor points"),
            Err(e) => (self.toast_cb)(&format!("Saved to config.toml ({e})")),
        }
    }
}

fn find_manual_points(cfg: &Config, name: &str) -> Option<Vec<ManualPoint>> {
    if let Some(b) = cfg.output.backlight.iter().find(|x| x.name == name) {
        if let Some(Predictor::Manual { points, .. }) = &b.predictor {
            return Some(points.clone());
        }
    }
    if let Some(d) = cfg.output.ddcutil.iter().find(|x| x.name == name) {
        if let Some(Predictor::Manual { points, .. }) = &d.predictor {
            return Some(points.clone());
        }
    }
    None
}

fn mutate_manual_points(
    cfg: &mut Config,
    name: &str,
    f: impl FnOnce(&mut Vec<ManualPoint>),
) -> bool {
    if let Some(b) = cfg.output.backlight.iter_mut().find(|x| x.name == name) {
        if let Some(Predictor::Manual { points, .. }) = &mut b.predictor {
            f(points);
            return true;
        }
    }
    if let Some(d) = cfg.output.ddcutil.iter_mut().find(|x| x.name == name) {
        if let Some(Predictor::Manual { points, .. }) = &mut d.predictor {
            f(points);
            return true;
        }
    }
    false
}

fn update_manual_point(
    cfg: &mut Config,
    name: &str,
    idx: usize,
    f: impl FnOnce(&mut ManualPoint),
) {
    mutate_manual_points(cfg, name, |pts| {
        if let Some(p) = pts.get_mut(idx) {
            f(p);
        }
    });
}

fn remove_manual_point(cfg: &mut Config, name: &str, idx: usize) {
    mutate_manual_points(cfg, name, |pts| {
        if idx < pts.len() {
            pts.remove(idx);
        }
    });
}
