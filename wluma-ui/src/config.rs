use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Deserialize, Serialize, Debug, Default, Clone, PartialEq, Eq)]
pub enum Capturer {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "wlroots")]
    Wlroots,
    #[serde(rename = "wayland")]
    Wayland,
    #[serde(rename = "wlr-export-dmabuf-unstable-v1")]
    WlrExportDmabufUnstableV1,
    #[serde(rename = "wlr-screencopy-unstable-v1")]
    WlrScreencopyUnstableV1,
    #[serde(rename = "ext-image-copy-capture-v1")]
    ExtImageCopyCaptureV1,
    #[serde(rename = "pipewire")]
    Pipewire,
    #[serde(rename = "xdg-desktop-portal-screencast")]
    XdgDesktopPortalScreencast,
    #[serde(rename = "zkde-screencast-unstable-v1")]
    ZkdeScreencastUnstableV1,
    #[serde(rename = "gnome-mutter-screencast")]
    GnomeMutterScreencast,
    #[serde(rename = "none")]
    None,
}

impl Capturer {
    pub const ALL: &'static [(&'static str, &'static str)] = &[
        ("auto", "Auto"),
        ("wayland", "Wayland"),
        ("pipewire", "PipeWire"),
        ("none", "None (ALS only)"),
        ("ext-image-copy-capture-v1", "ext-image-copy-capture-v1"),
        ("wlr-screencopy-unstable-v1", "wlr-screencopy-unstable-v1"),
        ("wlr-export-dmabuf-unstable-v1", "wlr-export-dmabuf-unstable-v1"),
        ("xdg-desktop-portal-screencast", "xdg-desktop-portal"),
        ("zkde-screencast-unstable-v1", "KWin Screencast"),
        ("gnome-mutter-screencast", "Mutter Screencast"),
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Wlroots => "wlroots",
            Self::Wayland => "wayland",
            Self::WlrExportDmabufUnstableV1 => "wlr-export-dmabuf-unstable-v1",
            Self::WlrScreencopyUnstableV1 => "wlr-screencopy-unstable-v1",
            Self::ExtImageCopyCaptureV1 => "ext-image-copy-capture-v1",
            Self::Pipewire => "pipewire",
            Self::XdgDesktopPortalScreencast => "xdg-desktop-portal-screencast",
            Self::ZkdeScreencastUnstableV1 => "zkde-screencast-unstable-v1",
            Self::GnomeMutterScreencast => "gnome-mutter-screencast",
            Self::None => "none",
        }
    }

    pub fn from_str(value: &str) -> Self {
        match value {
            "wayland" => Self::Wayland,
            "wlroots" => Self::Wlroots,
            "pipewire" => Self::Pipewire,
            "none" => Self::None,
            "ext-image-copy-capture-v1" => Self::ExtImageCopyCaptureV1,
            "wlr-screencopy-unstable-v1" => Self::WlrScreencopyUnstableV1,
            "wlr-export-dmabuf-unstable-v1" => Self::WlrExportDmabufUnstableV1,
            "xdg-desktop-portal-screencast" => Self::XdgDesktopPortalScreencast,
            "zkde-screencast-unstable-v1" => Self::ZkdeScreencastUnstableV1,
            "gnome-mutter-screencast" => Self::GnomeMutterScreencast,
            _ => Self::Auto,
        }
    }
}

#[derive(Deserialize, Serialize, Debug, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AlsScale {
    #[default]
    Lux,
    Linear,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(rename_all = "lowercase")]
pub enum Als {
    External {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default)]
        scale: AlsScale,
    },
    Iio {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thresholds: Option<HashMap<String, String>>,
    },
    Applesmc {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    Time {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        levels: Option<HashMap<String, u64>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thresholds: Option<HashMap<String, String>>,
    },
    Webcam {
        video: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thresholds: Option<HashMap<String, String>>,
    },
    None,
}

#[derive(Deserialize, Serialize, Debug, Default, Clone)]
#[serde(default)]
pub struct OutputByType {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backlight: Vec<BacklightOutput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ddcutil: Vec<DdcUtilOutput>,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct ManualPoint {
    pub als: u64,
    pub luma: u8,
    pub reduction: u64,
}

#[derive(Deserialize, Serialize, Debug, Default, Clone)]
#[serde(rename_all = "lowercase")]
pub enum Predictor {
    #[default]
    Adaptive,
    Manual {
        #[serde(default)]
        points: Vec<ManualPoint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thresholds: Option<HashMap<String, HashMap<String, u64>>>,
    },
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct BacklightOutput {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capturer: Option<Capturer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vulkan_device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predictor: Option<Predictor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gamma: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_brightness: Option<u8>,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct DdcUtilOutput {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capturer: Option<Capturer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vulkan_device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predictor: Option<Predictor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gamma: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_brightness: Option<u8>,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct Keyboard {
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

#[derive(Deserialize, Serialize, Debug, Default, Clone)]
#[serde(default)]
pub struct IdleProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<u8>,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(default)]
pub struct Idle {
    pub enabled: bool,
    pub timeout: u64,
    pub brightness: u8,
    pub ac: IdleProfile,
    pub battery: IdleProfile,
}

impl Default for Idle {
    fn default() -> Self {
        Self {
            enabled: true,
            timeout: 120,
            brightness: 30,
            ac: IdleProfile::default(),
            battery: IdleProfile::default(),
        }
    }
}

#[derive(Deserialize, Serialize, Debug, Default, Clone)]
#[serde(default)]
pub struct Limits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_brightness: Option<u8>,
}

#[derive(Deserialize, Serialize, Debug, Default, Clone)]
#[serde(default)]
pub struct PowerProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reduction: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<i8>,
}

#[derive(Deserialize, Serialize, Debug, Default, Clone)]
#[serde(default)]
pub struct Power {
    pub ac: PowerProfile,
    pub battery: PowerProfile,
}

#[derive(Deserialize, Serialize, Debug, Default, Clone)]
#[serde(default)]
pub struct Transition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hysteresis_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_grace_secs: Option<u64>,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(default)]
pub struct GammaSchedule {
    pub enabled: bool,
    pub day_temperature: u32,
    pub night_temperature: u32,
    pub night_start: String,
    pub night_end: String,
}

impl Default for GammaSchedule {
    fn default() -> Self {
        Self {
            enabled: false,
            day_temperature: 6500,
            night_temperature: 4000,
            night_start: "20:00".to_string(),
            night_end: "06:30".to_string(),
        }
    }
}

#[derive(Deserialize, Serialize, Debug, Default, Clone)]
#[serde(default)]
pub struct CustomProfile {
    pub name: String,
    pub brightness_reduction: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dim: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<u32>,
    pub pause_auto: bool,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(default)]
pub struct Rule {
    pub name: String,
    pub enabled: bool,
    pub match_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_pattern: Option<String>,
    pub action: String,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            name: "Fullscreen Media".to_string(),
            enabled: true,
            match_type: "fullscreen".to_string(),
            app_pattern: None,
            action: "pause".to_string(),
        }
    }
}

#[derive(Deserialize, Serialize, Debug, Default, Clone)]
#[serde(default)]
pub struct Config {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub als: Option<Als>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<Idle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<Limits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power: Option<Power>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<Transition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gamma_schedule: Option<GammaSchedule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<CustomProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub output: OutputByType,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keyboard: Vec<Keyboard>,
}

pub fn config_path() -> Result<PathBuf> {
    let dir = xdg::BaseDirectories::with_prefix("wluma").create_config_directory("")?;
    Ok(dir.join("config.toml"))
}

pub fn load() -> Result<Config> {
    let path = xdg::BaseDirectories::with_prefix("wluma").find_config_file("config.toml");
    let cfg = match path {
        Some(path) => {
            let content = fs::read_to_string(&path)
                .with_context(|| format!("Unable to read {}", path.display()))?;
            toml::from_str(&content)?
        }
        None => Config::default(),
    };
    Ok(cfg)
}

pub fn save(cfg: &Config) -> Result<()> {
    let path = config_path()?;
    let serialized = toml::to_string_pretty(cfg)?;
    let tmp = path.with_file_name(format!(".config.toml.{}.tmp", std::process::id()));
    let res = (|| -> Result<()> {
        fs::write(&tmp, serialized.as_bytes())?;
        fs::rename(&tmp, &path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

pub fn default_presets() -> Vec<CustomProfile> {
    vec![
        CustomProfile {
            name: "Reading / Night".to_string(),
            brightness_reduction: 20,
            min_brightness: Some(5),
            max_brightness: Some(55),
            dim: Some(15),
            temperature: Some(3800),
            pause_auto: false,
        },
        CustomProfile {
            name: "Cinema / Movie".to_string(),
            brightness_reduction: 0,
            min_brightness: Some(30),
            max_brightness: Some(100),
            dim: Some(0),
            temperature: Some(6500),
            pause_auto: true,
        },
        CustomProfile {
            name: "Battery Saver".to_string(),
            brightness_reduction: 35,
            min_brightness: Some(5),
            max_brightness: Some(60),
            dim: None,
            temperature: None,
            pause_auto: false,
        },
    ]
}
