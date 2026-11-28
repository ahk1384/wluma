use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct AlsStatus {
    #[serde(rename = "type")]
    pub kind: String,
    pub value: Option<u64>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct IdleStatus {
    pub power_source: Option<String>,
    pub state: String,
    pub enabled: bool,
    pub timeout: Option<u64>,
    pub brightness: Option<u8>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct OutputStatus {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub capturer: Option<String>,
    pub luma: Option<u8>,
    pub brightness: Option<u8>,
    #[serde(default)]
    pub raw_prediction: Option<u8>,
    pub dim: Option<u8>,
    pub temperature: Option<u32>,
    #[serde(default)]
    pub min_percent: u8,
    #[serde(default = "default_max")]
    pub max_percent: u8,
    #[serde(default)]
    pub reduction_percent: u8,
    pub state: String,
    pub paused: bool,
    pub idle: bool,
    #[serde(default)]
    pub manual_pause: bool,
    #[serde(default)]
    pub rule_pause: bool,
    #[serde(default)]
    pub pause_remaining_secs: Option<u64>,
}

fn default_max() -> u8 {
    100
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct StatusSnapshot {
    pub als: AlsStatus,
    #[serde(default = "default_power")]
    pub power_source: String,
    #[serde(default)]
    pub active_profile: Option<String>,
    #[serde(default)]
    pub active_rule: Option<String>,
    #[serde(default)]
    pub profiles: Vec<String>,
    pub idle: IdleStatus,
    pub outputs: Vec<OutputStatus>,
}

fn default_power() -> String {
    "ac".to_string()
}

#[derive(Deserialize, Debug, Clone)]
pub struct LearnedPointSummary {
    pub als: u64,
    pub luma: u8,
    pub value: u64,
    pub max_value: Option<u64>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct LearnedDataSummary {
    #[allow(dead_code)]
    pub output_name: String,
    pub brightness: Vec<LearnedPointSummary>,
    pub dim: Vec<LearnedPointSummary>,
    pub temperature: Vec<LearnedPointSummary>,
}

pub fn socket_path() -> Result<PathBuf> {
    let runtime =
        std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| anyhow!("XDG_RUNTIME_DIR is not set"))?;
    Ok(PathBuf::from(runtime).join("wluma/control.sock"))
}

pub fn send_command(request: &str) -> Result<String> {
    let path = socket_path()?;
    let mut stream = UnixStream::connect(&path)
        .with_context(|| format!("Unable to connect to wluma at {}", path.display()))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(request.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut response = String::new();
    let mut line = String::new();
    while reader.read_line(&mut line)? > 0 {
        let trimmed = line.trim_end();
        if let Some(err) = trimmed.strip_prefix("error\t") {
            return Err(anyhow!("{err}"));
        }
        if !response.is_empty() {
            response.push('\n');
        }
        response.push_str(trimmed);
        line.clear();
    }
    Ok(response)
}

pub fn fetch_status() -> Result<StatusSnapshot> {
    let json = send_command("status-json")?;
    serde_json::from_str(&json).context("Failed to parse status JSON")
}

pub fn fetch_learned(output: &str) -> Result<LearnedDataSummary> {
    let json = send_command(&format!("learn-data\tget\t{output}"))?;
    serde_json::from_str(&json).context("Failed to parse learned data JSON")
}

pub fn spawn_watcher(tx: mpsc::Sender<Option<StatusSnapshot>>) {
    std::thread::spawn(move || loop {
        let Ok(path) = socket_path() else {
            let _ = tx.send(None);
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        match UnixStream::connect(&path) {
            Ok(mut stream) => {
                if stream.write_all(b"watch-json\n").is_ok() && stream.flush().is_ok() {
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                if let Ok(snapshot) =
                                    serde_json::from_str::<StatusSnapshot>(line.trim_end())
                                {
                                    if tx.send(Some(snapshot)).is_err() {
                                        return;
                                    }
                                }
                            }
                        }
                    }
                }
                let _ = tx.send(None);
            }
            Err(_) => {
                if tx.send(None).is_err() {
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_extended_status_snapshot_json() {
        let raw = r#"{"als":{"type":"iio-sensor-proxy","value":240},"power_source":"battery","active_profile":"Reading","active_rule":null,"profiles":["Reading","Movie"],"idle":{"power_source":"battery","state":"active","enabled":true,"timeout":120,"brightness":20},"outputs":[{"name":"eDP-1","type":"backlight","capturer":"wayland","luma":42,"brightness":48,"raw_prediction":60,"dim":0,"temperature":6500,"min_percent":10,"max_percent":85,"reduction_percent":20,"state":"active","paused":false,"idle":false,"manual_pause":false,"rule_pause":false,"pause_remaining_secs":null}]}"#;
        let snap: StatusSnapshot = serde_json::from_str(raw).unwrap();
        assert_eq!(snap.power_source, "battery");
        assert_eq!(snap.active_profile.as_deref(), Some("Reading"));
        assert_eq!(snap.outputs.len(), 1);
        assert_eq!(snap.outputs[0].min_percent, 10);
        assert_eq!(snap.outputs[0].max_percent, 85);
        assert_eq!(snap.outputs[0].reduction_percent, 20);
        assert_eq!(snap.outputs[0].raw_prediction, Some(60));
    }
}
