use std::path::PathBuf;

use cfrd_protocol::{StreamSettings, VideoCodec};
use serde::{Deserialize, Serialize};

use crate::i18n::Language;

const CURRENT_PROFILE_VERSION: u8 = 4;

fn default_true() -> bool {
    true
}

fn default_dpad() -> bool {
    cfg!(target_os = "android")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ConnectionMode {
    #[default]
    Cloudflare,
    Tailscale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedServerProfile {
    pub id: String,
    pub name: String,
    pub server_url: String,
    #[serde(default)]
    pub connection_mode: ConnectionMode,
    #[serde(default)]
    pub cf_access_client_id: String,
    #[serde(default)]
    pub codec: VideoCodec,
    pub quality: u8,
    pub max_fps: u8,
    pub scale_percent: u8,
}

impl SavedServerProfile {
    pub fn default_primary() -> Self {
        Self {
            id: "default-primary".to_string(),
            name: "Server Ubuntu".to_string(),
            server_url: String::new(),
            connection_mode: ConnectionMode::Cloudflare,
            cf_access_client_id: String::new(),
            codec: VideoCodec::H264,
            quality: 68,
            max_fps: 60,
            scale_percent: 100,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientProfile {
    #[serde(default)]
    pub profile_version: u8,
    pub server_url: String,
    #[serde(default)]
    pub connection_mode: ConnectionMode,
    pub cf_access_client_id: String,
    #[serde(default)]
    pub codec: VideoCodec,
    pub quality: u8,
    pub max_fps: u8,
    pub scale_percent: u8,
    pub fit_to_window: bool,
    #[serde(default = "default_true")]
    pub auto_reconnect: bool,
    #[serde(default = "default_true")]
    pub auto_clipboard_sync: bool,
    #[serde(default)]
    pub language: Language,
    #[serde(default = "default_true")]
    pub auto_resolution: bool,
    #[serde(default = "default_dpad")]
    pub show_dpad: bool,
    #[serde(default)]
    pub saved_profiles: Vec<SavedServerProfile>,
    #[serde(default)]
    pub active_profile_id: Option<String>,
    #[serde(skip)]
    config_dir: Option<PathBuf>,
}

impl Default for ClientProfile {
    fn default() -> Self {
        let primary = SavedServerProfile::default_primary();
        let active_id = primary.id.clone();
        Self {
            profile_version: CURRENT_PROFILE_VERSION,
            server_url: primary.server_url.clone(),
            connection_mode: ConnectionMode::Cloudflare,
            cf_access_client_id: String::new(),
            codec: VideoCodec::H264,
            quality: 68,
            max_fps: 60,
            scale_percent: 100,
            fit_to_window: true,
            auto_reconnect: true,
            auto_clipboard_sync: true,
            language: Language::Id,
            auto_resolution: true,
            show_dpad: default_dpad(),
            saved_profiles: vec![primary],
            active_profile_id: Some(active_id),
            config_dir: None,
        }
    }
}

impl ClientProfile {
    pub fn stream_settings(&self) -> StreamSettings {
        StreamSettings {
            codec: self.codec,
            quality: self.quality,
            max_fps: self.max_fps,
            scale_percent: self.scale_percent,
        }
        .clamped()
    }

    pub fn active_profile_name(&self) -> String {
        if let Some(id) = &self.active_profile_id {
            if let Some(p) = self.saved_profiles.iter().find(|p| &p.id == id) {
                return p.name.clone();
            }
        }
        "Server Kustom".to_string()
    }

    pub fn select_profile(&mut self, id: &str) {
        if let Some(p) = self.saved_profiles.iter().find(|p| p.id == id).cloned() {
            self.server_url = p.server_url;
            self.connection_mode = p.connection_mode;
            self.cf_access_client_id = p.cf_access_client_id;
            self.codec = p.codec;
            self.quality = p.quality;
            self.max_fps = p.max_fps;
            self.scale_percent = p.scale_percent;
            self.active_profile_id = Some(p.id);
            self.save();
        }
    }

    pub fn save_current_as_profile(&mut self, name: &str) -> String {
        let clean_name = name.trim();
        let final_name = if clean_name.is_empty() {
            self.server_url
                .trim()
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_start_matches("wss://")
                .trim_start_matches("ws://")
                .to_string()
        } else {
            clean_name.to_string()
        };

        // Update existing active profile if name matches or active_profile_id exists
        if let Some(active_id) = self.active_profile_id.clone() {
            if let Some(existing) = self
                .saved_profiles
                .iter_mut()
                .find(|p| p.id == active_id)
            {
                existing.name = final_name;
                existing.server_url = self.server_url.trim().to_string();
                existing.connection_mode = self.connection_mode;
                existing.cf_access_client_id = self.cf_access_client_id.trim().to_string();
                existing.codec = self.codec;
                existing.quality = self.quality;
                existing.max_fps = self.max_fps;
                existing.scale_percent = self.scale_percent;
                self.save();
                return active_id;
            }
        }

        let new_id = format!(
            "srv-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(1)
        );
        self.saved_profiles.push(SavedServerProfile {
            id: new_id.clone(),
            name: final_name,
            server_url: self.server_url.trim().to_string(),
            connection_mode: self.connection_mode,
            cf_access_client_id: self.cf_access_client_id.trim().to_string(),
            codec: self.codec,
            quality: self.quality,
            max_fps: self.max_fps,
            scale_percent: self.scale_percent,
        });
        self.active_profile_id = Some(new_id.clone());
        self.save();
        new_id
    }

    pub fn create_blank_profile(&mut self) {
        self.active_profile_id = None;
        self.server_url = match self.connection_mode {
            ConnectionMode::Cloudflare => "https://".to_string(),
            ConnectionMode::Tailscale => String::new(),
        };
        self.cf_access_client_id.clear();
    }

    pub fn delete_active_profile(&mut self) {
        let Some(active_id) = self.active_profile_id.take() else {
            return;
        };
        self.saved_profiles.retain(|p| p.id != active_id);
        if let Some(first_id) = self.saved_profiles.first().map(|p| p.id.clone()) {
            self.select_profile(&first_id);
        } else {
            self.save();
        }
    }

    fn config_path_for(custom_dir: Option<&PathBuf>) -> Option<PathBuf> {
        if let Some(dir) = custom_dir {
            return Some(dir.join("client_profile.json"));
        }
        dirs::config_dir().map(|d| d.join("cfrd").join("client_profile.json"))
    }

    #[allow(dead_code)]
    pub fn load() -> Self {
        Self::load_with_dir(None)
    }

    pub fn load_with_dir(custom_dir: Option<PathBuf>) -> Self {
        let Some(path) = Self::config_path_for(custom_dir.as_ref()) else {
            let mut p = Self::default();
            p.config_dir = custom_dir;
            return p;
        };
        let mut profile: Self = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        profile.config_dir = custom_dir;

        if profile.profile_version < 3 {
            profile.codec = VideoCodec::H264;
            profile.quality = 68;
            profile.max_fps = 60;
        }
        if profile.saved_profiles.is_empty() {
            let seeded = SavedServerProfile {
                id: "default-primary".to_string(),
                name: "Server Ubuntu".to_string(),
                server_url: profile.server_url.clone(),
                connection_mode: profile.connection_mode,
                cf_access_client_id: profile.cf_access_client_id.clone(),
                codec: profile.codec,
                quality: profile.quality,
                max_fps: profile.max_fps,
                scale_percent: profile.scale_percent,
            };
            profile.active_profile_id = Some(seeded.id.clone());
            profile.saved_profiles.push(seeded);
        }
        if profile.profile_version < CURRENT_PROFILE_VERSION {
            profile.profile_version = CURRENT_PROFILE_VERSION;
            profile.save();
        }
        profile
    }

    pub fn save(&self) {
        if let Some(path) = Self::config_path_for(self.config_dir.as_ref()) {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string_pretty(self) {
                let _ = std::fs::write(path, json);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manages_multiple_saved_server_profiles() {
        let mut prof = ClientProfile::default();
        assert_eq!(prof.saved_profiles.len(), 1);
        prof.server_url = "https://remote.example.com".into();
        prof.save_current_as_profile("Server Utama");

        prof.create_blank_profile();
        prof.server_url = "https://lab.example.com".into();
        let lab_id = prof.save_current_as_profile("Server Lab");
        assert_eq!(prof.saved_profiles.len(), 2);
        assert_eq!(prof.active_profile_name(), "Server Lab");

        prof.select_profile("default-primary");
        assert_eq!(prof.server_url, "https://remote.example.com");

        prof.select_profile(&lab_id);
        assert_eq!(prof.server_url, "https://lab.example.com");

        prof.delete_active_profile();
        assert_eq!(prof.saved_profiles.len(), 1);
        assert_eq!(prof.server_url, "https://remote.example.com");
    }
}
