use anyhow::Result;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const SERVICE_TEMPLATE: &str = include_str!("../../wluma.service");

pub fn is_daemon_active() -> bool {
    Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", "wluma.service"])
        .status()
        .is_ok_and(|s| s.success())
}

pub fn is_daemon_enabled() -> bool {
    Command::new("systemctl")
        .args(["--user", "is-enabled", "--quiet", "wluma.service"])
        .status()
        .is_ok_and(|s| s.success())
}

pub fn start_daemon() -> Result<()> {
    ensure_user_service_installed()?;
    let status = Command::new("systemctl")
        .args(["--user", "start", "wluma.service"])
        .status();
    if status.is_ok_and(|s| s.success()) {
        return Ok(());
    }
    // Fallback: spawn wluma binary directly in background if systemd fails
    let bin = find_wluma_bin();
    Command::new(bin).spawn()?;
    Ok(())
}

pub fn stop_daemon() -> Result<()> {
    let status = Command::new("systemctl")
        .args(["--user", "stop", "wluma.service"])
        .status()?;
    anyhow::ensure!(status.success(), "systemctl stop wluma.service failed");
    Ok(())
}

pub fn restart_daemon() -> Result<()> {
    ensure_user_service_installed()?;
    let status = Command::new("systemctl")
        .args(["--user", "restart", "wluma.service"])
        .status()?;
    anyhow::ensure!(status.success(), "systemctl restart wluma.service failed");
    Ok(())
}

pub fn set_daemon_autostart(enabled: bool) -> Result<()> {
    ensure_user_service_installed()?;
    let arg = if enabled { "enable" } else { "disable" };
    let status = Command::new("systemctl")
        .args(["--user", arg, "wluma.service"])
        .status()?;
    anyhow::ensure!(status.success(), "systemctl {arg} wluma.service failed");
    set_tray_autostart(enabled)?;
    Ok(())
}

pub fn is_tray_autostart_enabled() -> bool {
    tray_desktop_path().is_ok_and(|p| p.exists())
}

pub fn set_tray_autostart(enabled: bool) -> Result<()> {
    let path = tray_desktop_path()?;
    if enabled {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "wluma-ui".to_string());
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=wluma Tray & Settings\nExec=\"{exe}\" --tray\nIcon=display-brightness\nTerminal=false\nCategories=Utility;Settings;\nX-GNOME-Autostart-enabled=true\n"
        );
        fs::write(&path, content)?;
    } else if path.exists() {
        fs::remove_file(&path)?;
    }
    Ok(())
}

fn tray_desktop_path() -> Result<PathBuf> {
    let dir = xdg::BaseDirectories::new().create_config_directory("autostart")?;
    Ok(dir.join("wluma-ui.desktop"))
}

fn find_wluma_bin() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name("wluma");
        if sibling.exists() {
            return sibling;
        }
    }
    PathBuf::from("wluma")
}

fn ensure_user_service_installed() -> Result<()> {
    let user_unit = xdg::BaseDirectories::new()
        .create_config_directory("systemd/user")?
        .join("wluma.service");
    if !user_unit.exists() {
        let bin = find_wluma_bin();
        let exec_path = if bin.is_absolute() {
            bin.to_string_lossy().into_owned()
        } else {
            "/usr/bin/wluma".to_string()
        };
        let unit = SERVICE_TEMPLATE.replace("/usr/bin/wluma", &exec_path);
        fs::write(&user_unit, unit)?;
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
    }
    Ok(())
}
