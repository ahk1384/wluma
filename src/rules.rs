use crate::config::{Rule, RuleAction, RuleMatch};
use dbus::blocking::Connection as DbusConnection;
use smol::channel::Sender;
use std::collections::HashMap;
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
};

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const DBUS_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveMatch {
    pub rule_name: String,
    pub action: RuleAction,
}

#[derive(Default)]
struct ToplevelInfo {
    app_id: String,
    title: String,
    activated: bool,
    fullscreen: bool,
}

#[derive(Default)]
struct WaylandToplevelState {
    manager: Option<ZwlrForeignToplevelManagerV1>,
    toplevels: HashMap<u32, ToplevelInfo>,
}

impl Dispatch<WlRegistry, ()> for WaylandToplevelState {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: <WlRegistry as Proxy>::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        use wayland_client::protocol::wl_registry::Event;
        if let Event::Global {
            name,
            interface,
            version,
        } = event
        {
            if interface == ZwlrForeignToplevelManagerV1::interface().name {
                state.manager = Some(registry.bind::<ZwlrForeignToplevelManagerV1, _, _>(
                    name,
                    version.min(3),
                    qh,
                    (),
                ));
            }
        }
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for WaylandToplevelState {
    fn event(
        state: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } = event {
            state
                .toplevels
                .insert(toplevel.id().protocol_id(), ToplevelInfo::default());
        }
    }

    wayland_client::event_created_child!(WaylandToplevelState, ZwlrForeignToplevelManagerV1, [
        zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for WaylandToplevelState {
    fn event(
        state: &mut Self,
        proxy: &ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let id = proxy.id().protocol_id();
        match event {
            zwlr_foreign_toplevel_handle_v1::Event::Title { title } => {
                if let Some(info) = state.toplevels.get_mut(&id) {
                    info.title = title;
                }
            }
            zwlr_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                if let Some(info) = state.toplevels.get_mut(&id) {
                    info.app_id = app_id;
                }
            }
            zwlr_foreign_toplevel_handle_v1::Event::State { state: bytes } => {
                if let Some(info) = state.toplevels.get_mut(&id) {
                    let mut activated = false;
                    let mut fullscreen = false;
                    for chunk in bytes.chunks_exact(4) {
                        let val = u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                        if val == zwlr_foreign_toplevel_handle_v1::State::Activated as u32 {
                            activated = true;
                        } else if val == zwlr_foreign_toplevel_handle_v1::State::Fullscreen as u32 {
                            fullscreen = true;
                        }
                    }
                    info.activated = activated;
                    info.fullscreen = fullscreen;
                }
            }
            zwlr_foreign_toplevel_handle_v1::Event::Closed => {
                state.toplevels.remove(&id);
                proxy.destroy();
            }
            _ => {}
        }
    }
}

#[derive(Clone, Default)]
struct WaylandSnapshot {
    available: bool,
    any_fullscreen: bool,
    active_app: String,
    active_title: String,
}

fn spawn_wayland_toplevel_listener(snapshot: Arc<Mutex<WaylandSnapshot>>) {
    std::thread::spawn(move || {
        let Ok(connection) = Connection::connect_to_env() else {
            return;
        };
        let display = connection.display();
        let mut queue = connection.new_event_queue();
        let qh = queue.handle();
        let mut state = WaylandToplevelState::default();
        display.get_registry(&qh, ());
        if queue.roundtrip(&mut state).is_err() || state.manager.is_none() {
            return;
        }
        snapshot.lock().unwrap().available = true;
        loop {
            if queue.blocking_dispatch(&mut state).is_err() {
                break;
            }
            let any_fullscreen = state
                .toplevels
                .values()
                .any(|t| t.fullscreen && t.activated);
            let active = state.toplevels.values().find(|t| t.activated);
            let mut guard = snapshot.lock().unwrap();
            guard.any_fullscreen = any_fullscreen;
            guard.active_app = active.map(|t| t.app_id.clone()).unwrap_or_default();
            guard.active_title = active.map(|t| t.title.clone()).unwrap_or_default();
        }
    });
}

fn check_dbus_inhibition(conn: Option<&DbusConnection>) -> (bool, Vec<String>) {
    let Some(conn) = conn else {
        return (false, Vec::new());
    };
    let proxy = conn.with_proxy(
        "org.kde.Solid.PowerManagement.PolicyAgent",
        "/org/kde/Solid/PowerManagement/PolicyAgent",
        DBUS_TIMEOUT,
    );
    if let Ok((list,)) = proxy.method_call::<(Vec<(String, String)>,), _, _, _>(
        "org.kde.Solid.PowerManagement.PolicyAgent",
        "ListInhibitions",
        (),
    ) {
        let inhibited = !list.is_empty();
        let apps = list.into_iter().map(|(app, _)| app).collect();
        return (inhibited, apps);
    }
    let ss_proxy = conn.with_proxy(
        "org.freedesktop.ScreenSaver",
        "/org/freedesktop/ScreenSaver",
        DBUS_TIMEOUT,
    );
    if let Ok((active,)) = ss_proxy.method_call::<(bool,), _, _, _>(
        "org.freedesktop.ScreenSaver",
        "GetActive",
        (),
    ) {
        let _ = active;
    }
    (false, Vec::new())
}

fn scan_proc_names() -> Vec<String> {
    let mut names = Vec::new();
    let uid = unsafe { libc::getuid() };
    let Ok(entries) = fs::read_dir("/proc") else {
        return names;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(pid_str) = file_name.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let path = entry.path();
        if let Ok(meta) = fs::metadata(&path) {
            use std::os::unix::fs::MetadataExt;
            if meta.uid() != uid {
                continue;
            }
        }
        if let Ok(comm) = fs::read_to_string(path.join("comm")) {
            let trimmed = comm.trim();
            if !trimmed.is_empty() {
                names.push(trimmed.to_ascii_lowercase());
            }
        }
    }
    names
}

fn matches_pattern(pattern: &str, candidates: &[&str]) -> bool {
    let patterns: Vec<String> = pattern
        .split('|')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if patterns.is_empty() {
        return false;
    }
    candidates.iter().any(|candidate| {
        let lower = candidate.to_ascii_lowercase();
        patterns.iter().any(|pat| lower.contains(pat))
    })
}

fn evaluate_rules(
    rules: &[Rule],
    wayland: &WaylandSnapshot,
    inhibited: bool,
    inhibit_apps: &[String],
    proc_names: &[String],
) -> Option<ActiveMatch> {
    for rule in rules.iter().filter(|r| r.enabled) {
        let matched = match &rule.matcher {
            RuleMatch::Fullscreen => {
                if wayland.available {
                    wayland.any_fullscreen || inhibited
                } else {
                    inhibited
                }
            }
            RuleMatch::App(pattern) => {
                let mut candidates: Vec<&str> = Vec::new();
                if wayland.available {
                    candidates.push(&wayland.active_app);
                    candidates.push(&wayland.active_title);
                }
                for app in inhibit_apps {
                    candidates.push(app);
                }
                for p in proc_names {
                    candidates.push(p);
                }
                matches_pattern(pattern, &candidates)
            }
        };
        if matched {
            return Some(ActiveMatch {
                rule_name: rule.name.clone(),
                action: rule.action.clone(),
            });
        }
    }
    None
}

pub fn run(rules: Arc<Mutex<Vec<Rule>>>, tx: Sender<Option<ActiveMatch>>) {
    let wayland_snapshot = Arc::new(Mutex::new(WaylandSnapshot::default()));
    spawn_wayland_toplevel_listener(wayland_snapshot.clone());

    std::thread::spawn(move || {
        let dbus_conn = DbusConnection::new_session().ok();
        let mut last_match: Option<ActiveMatch> = None;
        loop {
            let active_rules = rules.lock().unwrap().clone();
            let next_match = if active_rules.iter().any(|r| r.enabled) {
                let wayland = wayland_snapshot.lock().unwrap().clone();
                let need_inhibit = active_rules
                    .iter()
                    .any(|r| r.enabled && matches!(r.matcher, RuleMatch::Fullscreen));
                let need_proc = active_rules
                    .iter()
                    .any(|r| r.enabled && matches!(r.matcher, RuleMatch::App(_)));
                let (inhibited, inhibit_apps) = if need_inhibit || need_proc {
                    check_dbus_inhibition(dbus_conn.as_ref())
                } else {
                    (false, Vec::new())
                };
                let proc_names = if need_proc && !wayland.available {
                    scan_proc_names()
                } else {
                    Vec::new()
                };
                evaluate_rules(&active_rules, &wayland, inhibited, &inhibit_apps, &proc_names)
            } else {
                None
            };
            if next_match != last_match {
                last_match = next_match.clone();
                if tx.send_blocking(next_match).is_err() {
                    break;
                }
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_fullscreen_and_app_rules() {
        let rules = vec![
            Rule {
                name: "Pause on Video".into(),
                enabled: true,
                matcher: RuleMatch::App("mpv|vlc".into()),
                action: RuleAction::Pause,
            },
            Rule {
                name: "Fullscreen Movie".into(),
                enabled: true,
                matcher: RuleMatch::Fullscreen,
                action: RuleAction::Profile("Movie".into()),
            },
        ];

        let wayland = WaylandSnapshot {
            available: true,
            any_fullscreen: true,
            active_app: "firefox".into(),
            active_title: "Browser".into(),
        };
        let matched = evaluate_rules(&rules, &wayland, false, &[], &[]).unwrap();
        assert_eq!(matched.rule_name, "Fullscreen Movie");
        assert_eq!(matched.action, RuleAction::Profile("Movie".into()));

        let wayland_mpv = WaylandSnapshot {
            available: true,
            any_fullscreen: true,
            active_app: "mpv".into(),
            active_title: "video.mkv".into(),
        };
        let matched = evaluate_rules(&rules, &wayland_mpv, false, &[], &[]).unwrap();
        assert_eq!(matched.rule_name, "Pause on Video");
        assert_eq!(matched.action, RuleAction::Pause);
    }
}
