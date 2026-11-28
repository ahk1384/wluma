use dbus::arg::{PropMap, Variant};
use dbus::blocking::Connection;
use dbus::message::MatchRule;
use std::collections::HashMap;
use std::sync::mpsc;
use std::time::Duration;

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub enum ShortcutEvent {
    Activated(String),
    PortalAvailable(bool),
}

pub fn spawn_portal_shortcuts(tx: mpsc::Sender<ShortcutEvent>) -> mpsc::Sender<()> {
    let (rebind_tx, rebind_rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let Ok(conn) = Connection::new_session() else {
            let _ = tx.send(ShortcutEvent::PortalAvailable(false));
            return;
        };
        let session_handle = match create_and_bind(&conn, false) {
            Ok(handle) => {
                let _ = tx.send(ShortcutEvent::PortalAvailable(true));
                handle
            }
            Err(_) => {
                let _ = tx.send(ShortcutEvent::PortalAvailable(false));
                return;
            }
        };

        let tx_activated = tx.clone();
        let rule = MatchRule::new_signal(PORTAL_IFACE, "Activated").with_path(PORTAL_PATH);
        let _ = conn.add_match(
            rule,
            move |(_session, shortcut_id, _timestamp, _opts): (
                dbus::Path<'static>,
                String,
                u64,
                PropMap,
            ),
                  _,
                  _| {
                let _ = tx_activated.send(ShortcutEvent::Activated(shortcut_id));
                true
            },
        );

        loop {
            let _ = conn.process(Duration::from_millis(250));
            if rebind_rx.try_recv().is_ok() {
                let _ = bind_shortcuts(&conn, &session_handle);
            }
        }
    });
    rebind_tx
}

fn create_and_bind(conn: &Connection, _interactive: bool) -> anyhow::Result<dbus::Path<'static>> {
    let proxy = conn.with_proxy(PORTAL_DEST, PORTAL_PATH, TIMEOUT);
    let mut opts: PropMap = HashMap::new();
    let token = format!("wluma_{}", std::process::id());
    opts.insert("handle_token".to_string(), Variant(Box::new(token.clone())));
    opts.insert(
        "session_handle_token".to_string(),
        Variant(Box::new(format!("wluma_session_{}", std::process::id()))),
    );
    let (request_path,): (dbus::Path<'static>,) =
        proxy.method_call(PORTAL_IFACE, "CreateSession", (opts,))?;

    // Wait briefly for Response signal on request_path
    let (resp_tx, resp_rx) = mpsc::channel::<String>();
    let rule = MatchRule::new_signal("org.freedesktop.portal.Request", "Response")
        .with_path(request_path.clone());
    let token_id = conn.add_match(
        rule,
        move |(code, results): (u32, PropMap), _, _| {
            if code == 0 {
                if let Some(handle) = results.get("session_handle").and_then(|v| v.0.as_str()) {
                    let _ = resp_tx.send(handle.to_string());
                }
            }
            true
        },
    )?;

    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let mut session_handle = None;
    while std::time::Instant::now() < deadline {
        let _ = conn.process(Duration::from_millis(50));
        if let Ok(handle) = resp_rx.try_recv() {
            session_handle = Some(dbus::Path::new(handle).unwrap().into_static());
            break;
        }
    }
    let _ = conn.remove_match(token_id);

    let session_handle =
        session_handle.ok_or_else(|| anyhow::anyhow!("Timed out creating shortcuts session"))?;
    bind_shortcuts(conn, &session_handle)?;
    Ok(session_handle)
}

fn bind_shortcuts(conn: &Connection, session_handle: &dbus::Path<'static>) -> anyhow::Result<()> {
    let proxy = conn.with_proxy(PORTAL_DEST, PORTAL_PATH, TIMEOUT);
    let shortcuts: Vec<(String, PropMap)> = vec![
        shortcut_spec("toggle-pause", "Toggle Auto-Brightness Pause"),
        shortcut_spec("pause-30m", "Pause Auto-Brightness for 30 Minutes"),
        shortcut_spec("cycle-profile", "Cycle Brightness Profile"),
        shortcut_spec("show-ui", "Open wluma Settings"),
    ];
    let mut opts: PropMap = HashMap::new();
    opts.insert(
        "handle_token".to_string(),
        Variant(Box::new(format!("wluma_bind_{}", std::process::id()))),
    );
    let _res: (dbus::Path<'static>,) = proxy.method_call(
        PORTAL_IFACE,
        "BindShortcuts",
        (session_handle.clone(), shortcuts, "", opts),
    )?;
    Ok(())
}

fn shortcut_spec(id: &str, desc: &str) -> (String, PropMap) {
    let mut map: PropMap = HashMap::new();
    map.insert("description".to_string(), Variant(Box::new(desc.to_string())));
    (id.to_string(), map)
}
