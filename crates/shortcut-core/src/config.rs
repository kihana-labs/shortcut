use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Core filesystem configuration for `shortcut`.
#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub config_dir: PathBuf,
}

impl CoreConfig {
    pub fn from_dir(config_dir: PathBuf) -> Self {
        Self { config_dir }
    }

    /// Resolves `~/.kihana/shortcut` (or `SHORTCUT_CONFIG_DIR` if set).
    ///
    /// If the legacy `~/.shortcut` directory exists and `~/.kihana/shortcut` does not yet exist,
    /// transparently migrates it on first run so existing user config and history are preserved.
    pub fn default_location() -> Self {
        if let Ok(custom) = std::env::var("SHORTCUT_CONFIG_DIR")
            && !custom.trim().is_empty()
        {
            return Self {
                config_dir: PathBuf::from(custom),
            };
        }

        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let target = home.join(".kihana").join("shortcut");
        let legacy = home.join(".shortcut");
        migrate_legacy_dir(&legacy, &target);

        Self { config_dir: target }
    }

    pub fn ensure_exists(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.config_dir)
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn settings_path(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    pub fn load_settings(&self) -> Settings {
        Settings::load_or_create(&self.settings_path())
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<(), String> {
        settings.save(&self.settings_path())
    }
}

/// Appearance mode persisted in `~/.kihana/shortcut/settings.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

    pub const fn label(self) -> &'static str {
        match self {
            ThemeMode::System => "System",
            ThemeMode::Light => "Light",
            ThemeMode::Dark => "Dark",
        }
    }
}

/// Curated Nippon Colors (`日本の伝統色`) theme palettes selectable in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePalette {
    /// 空 (Sora) — Crisp Japanese sky blue & Sumi / Shironeri ink.
    #[default]
    Sora,
    /// 若竹 (Wakatake) — Serene Kyoto young bamboo green.
    Wakatake,
    /// 藤 (Fuji) — Refined twilight wisteria lavender.
    Fuji,
    /// 琥珀 (Kohaku) — Warm golden amber & unbleached silk.
    Kohaku,
}

impl ThemePalette {
    pub const ALL: [ThemePalette; 4] = [
        ThemePalette::Sora,
        ThemePalette::Wakatake,
        ThemePalette::Fuji,
        ThemePalette::Kohaku,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            ThemePalette::Sora => "Sora",
            ThemePalette::Wakatake => "Wakatake",
            ThemePalette::Fuji => "Fuji",
            ThemePalette::Kohaku => "Kohaku",
        }
    }

    pub const fn kanji(self) -> &'static str {
        match self {
            ThemePalette::Sora => "空",
            ThemePalette::Wakatake => "若竹",
            ThemePalette::Fuji => "藤",
            ThemePalette::Kohaku => "琥珀",
        }
    }
}

/// User-configurable core settings persisted at `~/.kihana/shortcut/settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Global shortcut to toggle the launcher (e.g. `"Cmd+Shift+K"`, `"Alt+Space"`, `"Ctrl+Space"`).
    pub hotkey: String,
    /// Appearance preference (`system`, `light`, or `dark`).
    #[serde(default)]
    pub theme: ThemeMode,
    /// Curated Nippon Colors palette (`sora`, `wakatake`, `fuji`, or `kohaku`).
    #[serde(default)]
    pub palette: ThemePalette,
    /// Maximum number of visible list rows before scrolling.
    pub max_visible_results: usize,
    /// Execution timeout for external script plugins in milliseconds.
    pub script_timeout_ms: u64,
    /// Automatically hide the floating panel when focus moves to another application.
    pub hide_on_blur: bool,
    /// IDs of curated plugins disabled by the user in Settings.
    #[serde(default)]
    pub disabled_plugins: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        let default_hotkey = "Cmd+Shift+K".to_string();
        #[cfg(not(target_os = "macos"))]
        let default_hotkey = "Ctrl+Shift+K".to_string();

        Self {
            hotkey: default_hotkey,
            theme: ThemeMode::System,
            palette: ThemePalette::Sora,
            max_visible_results: 7,
            script_timeout_ms: 5_000,
            hide_on_blur: true,
            disabled_plugins: Vec::new(),
        }
    }
}

impl Settings {
    pub fn is_plugin_enabled(&self, plugin_id: &str) -> bool {
        !self.disabled_plugins.iter().any(|id| id == plugin_id)
    }

    pub fn set_plugin_enabled(&mut self, plugin_id: &str, enabled: bool) {
        if enabled {
            self.disabled_plugins.retain(|id| id != plugin_id);
        } else if !self.disabled_plugins.iter().any(|id| id == plugin_id) {
            self.disabled_plugins.push(plugin_id.to_string());
        }
    }
    pub fn script_timeout(&self) -> Duration {
        Duration::from_millis(self.script_timeout_ms.clamp(250, 60_000))
    }

    pub fn max_visible_results(&self) -> usize {
        self.max_visible_results.clamp(3, 12)
    }

    pub fn load_or_create(path: &Path) -> Self {
        if let Ok(raw) = std::fs::read_to_string(path)
            && let Ok(parsed) = serde_json::from_str::<Settings>(&raw)
        {
            return parsed;
        }

        let defaults = Settings::default();
        let _ = defaults.save(path);
        defaults
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create config dir: {err}"))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|err| format!("failed to serialize settings: {err}"))?;
        std::fs::write(path, json).map_err(|err| format!("failed to write settings: {err}"))
    }
}

fn migrate_legacy_dir(legacy: &Path, target: &Path) {
    if target.exists() || !legacy.is_dir() {
        return;
    }
    if let Some(parent) = target.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let _ = std::fs::rename(legacy, target);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_legacy_config_dir_when_target_missing() {
        let root = std::env::temp_dir().join(format!(
            "shortcut-migrate-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let legacy = root.join(".shortcut");
        let target = root.join(".kihana").join("shortcut");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("settings.json"), r#"{"hotkey":"Alt+Space"}"#).unwrap();

        migrate_legacy_dir(&legacy, &target);

        assert!(!legacy.exists());
        assert!(target.join("settings.json").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn settings_roundtrip_and_clamps() {
        let s = Settings {
            hotkey: "Alt+Space".into(),
            theme: ThemeMode::Light,
            palette: ThemePalette::Wakatake,
            max_visible_results: 100,
            script_timeout_ms: 50,
            hide_on_blur: false,
            disabled_plugins: vec!["utilities".into()],
        };
        let raw = serde_json::to_string(&s).unwrap();
        let decoded: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(decoded.hotkey, "Alt+Space");
        assert_eq!(decoded.theme, ThemeMode::Light);
        assert_eq!(decoded.palette, ThemePalette::Wakatake);
        assert_eq!(decoded.max_visible_results(), 12);
        assert_eq!(decoded.script_timeout(), Duration::from_millis(250));
        assert!(!decoded.hide_on_blur);

        // Legacy settings JSON without `theme` or `palette` defaults cleanly.
        let legacy: Settings = serde_json::from_str(r#"{"hotkey":"Option+Space"}"#).unwrap();
        assert_eq!(legacy.theme, ThemeMode::System);
        assert_eq!(legacy.palette, ThemePalette::Sora);
    }
}
