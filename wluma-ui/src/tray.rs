use crate::ipc::{self, StatusSnapshot};
use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem, SubMenu};
use ksni::{Category, Status, ToolTip, Tray};
use std::sync::mpsc;

#[derive(Debug, Clone)]
pub enum TrayAction {
    ShowWindow,
    TogglePause,
    PauseFor(&'static str),
    SetProfile(Option<String>),
    Quit,
}

pub struct WlumaTray {
    pub snapshot: Option<StatusSnapshot>,
    pub tx: mpsc::Sender<TrayAction>,
}

impl WlumaTray {
    fn is_any_paused(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|s| s.outputs.iter().any(|o| o.paused))
    }

    fn summary_line(&self) -> String {
        let Some(s) = &self.snapshot else {
            return "wluma daemon not connected".to_string();
        };
        let power = if s.power_source == "battery" {
            "Battery"
        } else {
            "AC"
        };
        let als = s
            .als
            .value
            .map(|v| format!("ALS {v}"))
            .unwrap_or_else(|| "ALS -".to_string());
        let first_out = s
            .outputs
            .iter()
            .find(|o| o.kind != "keyboard")
            .or_else(|| s.outputs.first());
        let out_str = first_out
            .map(|o| {
                let b = o
                    .brightness
                    .map(|v| format!("{v}%"))
                    .unwrap_or_else(|| "-".to_string());
                format!("{}: {b}", o.name)
            })
            .unwrap_or_else(|| "No outputs".to_string());
        format!("{power} • {als} • {out_str}")
    }
}

impl Tray for WlumaTray {
    fn id(&self) -> String {
        "wluma-ui".to_string()
    }

    fn category(&self) -> Category {
        Category::Hardware
    }

    fn title(&self) -> String {
        "wluma".to_string()
    }

    fn status(&self) -> Status {
        if self.snapshot.is_none() {
            Status::Passive
        } else {
            Status::Active
        }
    }

    fn icon_name(&self) -> String {
        if self.snapshot.is_none() {
            "display-brightness-off-symbolic".to_string()
        } else if self.is_any_paused() {
            "media-playback-pause-symbolic".to_string()
        } else {
            "display-brightness-symbolic".to_string()
        }
    }

    fn tool_tip(&self) -> ToolTip {
        let status_label = if self.snapshot.is_none() {
            "Disconnected"
        } else if self.is_any_paused() {
            "Paused"
        } else {
            "Active"
        };
        let profile = self
            .snapshot
            .as_ref()
            .and_then(|s| s.active_profile.as_deref())
            .unwrap_or("Auto");
        ToolTip {
            icon_name: self.icon_name(),
            title: format!("wluma ({status_label} • {profile})"),
            description: self.summary_line(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(TrayAction::ShowWindow);
    }

    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(TrayAction::TogglePause);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let paused = self.is_any_paused();
        let mut items: Vec<MenuItem<Self>> = vec![
            StandardItem {
                label: self.summary_line(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Open Settings & Dashboard".to_string(),
                icon_name: "preferences-system-symbolic".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayAction::ShowWindow);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: if paused {
                    "Resume Auto-Brightness".to_string()
                } else {
                    "Pause Auto-Brightness".to_string()
                },
                icon_name: if paused {
                    "media-playback-start-symbolic".to_string()
                } else {
                    "media-playback-pause-symbolic".to_string()
                },
                enabled: self.snapshot.is_some(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayAction::TogglePause);
                }),
                ..Default::default()
            }
            .into(),
            SubMenu {
                label: "Pause For...".to_string(),
                enabled: self.snapshot.is_some(),
                submenu: vec![
                    pause_item("15 Minutes", "15m"),
                    pause_item("30 Minutes", "30m"),
                    pause_item("1 Hour", "1h"),
                    pause_item("2 Hours", "2h"),
                ],
                ..Default::default()
            }
            .into(),
        ];

        if let Some(snapshot) = &self.snapshot {
            let active_profile = snapshot.active_profile.clone();
            let mut profile_items: Vec<MenuItem<Self>> = vec![CheckmarkItem {
                label: "Auto (Power-based)".to_string(),
                checked: active_profile.is_none(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayAction::SetProfile(None));
                }),
                ..Default::default()
            }
            .into()];
            for name in &snapshot.profiles {
                let target = name.clone();
                profile_items.push(
                    CheckmarkItem {
                        label: name.clone(),
                        checked: active_profile.as_deref() == Some(name.as_str()),
                        activate: Box::new(move |this: &mut Self| {
                            let _ = this.tx.send(TrayAction::SetProfile(Some(target.clone())));
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            items.push(
                SubMenu {
                    label: "Profile".to_string(),
                    submenu: profile_items,
                    ..Default::default()
                }
                .into(),
            );
        }

        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Quit wluma-ui".to_string(),
                icon_name: "application-exit-symbolic".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayAction::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

fn pause_item(label: &str, dur: &'static str) -> MenuItem<WlumaTray> {
    StandardItem {
        label: label.to_string(),
        activate: Box::new(move |this: &mut WlumaTray| {
            let _ = this.tx.send(TrayAction::PauseFor(dur));
        }),
        ..Default::default()
    }
    .into()
}

pub fn spawn_tray(tx: mpsc::Sender<TrayAction>) -> Option<ksni::blocking::Handle<WlumaTray>> {
    let tray = WlumaTray {
        snapshot: ipc::fetch_status().ok(),
        tx,
    };
    tray.assume_sni_available(true).spawn().ok()
}
