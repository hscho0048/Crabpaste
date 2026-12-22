use crate::types::{InputTuning, ScreenLayout, ShareSettings, TrustedPeer};
use crate::util::{now_epoch_s, sanitize_dns_label};
use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub device_id: String,
    pub device_name: String,
    pub listen_addr: String,
    pub listen_port: u16,
    pub poll_interval_ms: u64,
    pub allow_images: bool,
    /// Scales mouse motion sent to a peer, in percent (100 = 1:1).
    #[serde(default = "default_mouse_speed_percent")]
    pub mouse_speed_percent: u32,
    #[serde(default)]
    pub tuning: InputTuning,
    /// Closing the window keeps sharing alive in the tray.
    #[serde(default = "default_close_to_tray")]
    pub close_to_tray: bool,
    #[serde(default)]
    pub share_settings: ShareSettings,
    #[serde(default)]
    pub share_settings_updated_at_epoch_s: u64,
    #[serde(default)]
    pub screen_layouts: Vec<ScreenLayout>,
    #[serde(default)]
    pub screen_layouts_updated_at_epoch_s: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedState {
    pub config: AppConfig,
    pub trusted_peers: Vec<TrustedPeer>,
    pub created_at_epoch_s: u64,
    pub updated_at_epoch_s: u64,
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root: PathBuf,
    pub state_file: PathBuf,
}

/// Overrides the settings folder, e.g. to run a second instance for testing.
const CONFIG_DIR_ENV: &str = "CRABPASTE_CONFIG_DIR";

pub fn app_paths() -> Result<AppPaths> {
    if let Some(root) = std::env::var_os(CONFIG_DIR_ENV).filter(|dir| !dir.is_empty()) {
        let root = PathBuf::from(root);
        let state_file = root.join("state.json");
        return Ok(AppPaths { root, state_file });
    }
    let dirs = ProjectDirs::from("io", "crabpaste", "crabpaste")
        .context("could not determine platform config directory")?;
    let root = dirs.config_dir().to_path_buf();
    let state_file = root.join("state.json");
    Ok(AppPaths { root, state_file })
}

pub fn ensure_root_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).with_context(|| format!("failed to create {}", path.display()))
}

pub fn load_or_create_state() -> Result<(AppPaths, PersistedState)> {
    let paths = app_paths()?;
    ensure_root_dir(&paths.root)?;

    if paths.state_file.exists() {
        let contents = fs::read_to_string(&paths.state_file)
            .with_context(|| format!("failed to read {}", paths.state_file.display()))?;
        let mut state: PersistedState = serde_json::from_str(&contents)
            .with_context(|| format!("failed to parse {}", paths.state_file.display()))?;
        if state.config.share_settings_updated_at_epoch_s == 0 {
            state.config.share_settings_updated_at_epoch_s =
                state.updated_at_epoch_s.max(state.created_at_epoch_s);
        }
        if state.config.screen_layouts_updated_at_epoch_s == 0 {
            state.config.screen_layouts_updated_at_epoch_s =
                state.updated_at_epoch_s.max(state.created_at_epoch_s);
        }
        return Ok((paths, state));
    }

    let state = default_state();
    save_state(&paths, &state)?;
    Ok((paths, state))
}

pub fn save_state(paths: &AppPaths, state: &PersistedState) -> Result<()> {
    ensure_root_dir(&paths.root)?;
    let json = serde_json::to_string_pretty(state)?;
    let temp_path = paths.root.join(format!(".state-{}.tmp", Uuid::new_v4()));
    fs::write(&temp_path, json)
        .with_context(|| format!("failed to write {}", temp_path.display()))?;
    if let Err(err) = fs::rename(&temp_path, &paths.state_file) {
        let _ = fs::remove_file(&temp_path);
        return Err(err).with_context(|| {
            format!(
                "failed to replace {} atomically",
                paths.state_file.display()
            )
        });
    }
    Ok(())
}

pub const MOUSE_SPEED_PERCENT_RANGE: std::ops::RangeInclusive<u32> = 25..=300;

fn default_mouse_speed_percent() -> u32 {
    100
}

fn default_close_to_tray() -> bool {
    true
}

/// Timestamp of settings nobody has touched yet. Anything a user really set
/// on another machine is newer, so pairing a fresh install never overwrites
/// the established machine's settings with defaults.
const UNTOUCHED_SETTINGS_EPOCH_S: u64 = 1;

pub fn default_state() -> PersistedState {
    let hostname = hostname::get()
        .ok()
        .and_then(|v| v.into_string().ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("crabpaste-{}", &Uuid::new_v4().to_string()[..8]));

    let cleaned = sanitize_dns_label(&hostname);
    let now = now_epoch_s();

    PersistedState {
        config: AppConfig {
            device_id: Uuid::new_v4().to_string(),
            device_name: cleaned,
            listen_addr: "0.0.0.0".to_string(),
            listen_port: 45811,
            poll_interval_ms: 600,
            allow_images: true,
            mouse_speed_percent: default_mouse_speed_percent(),
            tuning: InputTuning::default(),
            close_to_tray: default_close_to_tray(),
            share_settings: ShareSettings::default(),
            share_settings_updated_at_epoch_s: UNTOUCHED_SETTINGS_EPOCH_S,
            screen_layouts: Vec::new(),
            screen_layouts_updated_at_epoch_s: UNTOUCHED_SETTINGS_EPOCH_S,
        },
        trusted_peers: Vec::new(),
        created_at_epoch_s: now,
        updated_at_epoch_s: now,
    }
}
