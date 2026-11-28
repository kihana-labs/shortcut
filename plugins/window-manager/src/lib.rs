pub mod layout;
#[cfg(target_os = "macos")]
mod macos;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use shortcut_sdk::{
    Accessory, Action, CommandMode, CommandSpec, Effect, ListItem, ListView, Plugin, PluginContext,
    PluginError, PluginMetadata, PluginResult, PluginSettingsSchema, SettingField,
    SettingFieldKind, View,
};

use crate::layout::{Rect, WindowAction, compute_target_rect};

const PLUGIN_ID: &str = "window-manager";
const CMD_LAYOUTS: &str = "layouts";

const SETTING_ACCESSIBILITY: &str = "accessibility_permission";
const SETTING_GAP: &str = "window_gap";
const SETTING_CYCLE_HALVES: &str = "cycle_halves";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WindowManagerConfig {
    #[serde(default = "default_gap_px")]
    gap_px: u32,
    #[serde(default = "default_true")]
    cycle_halves: bool,
}

fn default_gap_px() -> u32 {
    8
}

fn default_true() -> bool {
    true
}

impl Default for WindowManagerConfig {
    fn default() -> Self {
        Self {
            gap_px: default_gap_px(),
            cycle_halves: true,
        }
    }
}

#[derive(Default)]
struct SharedState {
    config_loaded: bool,
    config: WindowManagerConfig,
    /// Remembers each window's pre-snap frame so `Restore` (`wu`) cleanly undoes layouts.
    restore_frames: HashMap<String, Rect>,
}

/// Curated native plugin for fast, Raycast-style macOS window management.
///
/// Combines instant 2-keystroke leader keys (`wl`, `wr`, `wm`, `wa`, `wc`, `wu`, `wn`, `wp`)
/// with a full searchable layout picker (`win`), proportional cycling (`½ → ⅔ → ⅓`),
/// configurable window gaps, multi-display movement, and per-window Restore.
pub struct WindowManagerPlugin {
    state: Mutex<SharedState>,
}

impl Default for WindowManagerPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowManagerPlugin {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(SharedState::default()),
        }
    }

    fn config_path(ctx: &PluginContext) -> PathBuf {
        ctx.config_dir.join("window-manager.json")
    }

    fn load_config_from_disk(path: &Path) -> WindowManagerConfig {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return WindowManagerConfig::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    fn save_config_to_disk(path: &Path, config: &WindowManagerConfig) -> PluginResult<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                PluginError::Runtime(format!("failed to create config dir: {err}"))
            })?;
        }
        let json = serde_json::to_string_pretty(config).map_err(|err| {
            PluginError::Runtime(format!("failed to serialize window-manager.json: {err}"))
        })?;
        std::fs::write(path, json).map_err(|err| {
            PluginError::Runtime(format!("failed to write window-manager.json: {err}"))
        })
    }

    fn ensure_loaded(state: &mut SharedState, ctx: &PluginContext) {
        if !state.config_loaded {
            state.config = Self::load_config_from_disk(&Self::config_path(ctx));
            state.config_loaded = true;
        }
    }

    fn run_window_action(
        &self,
        action: WindowAction,
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        let (gap, cycle_halves) = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            Self::ensure_loaded(&mut guard, ctx);
            (f64::from(guard.config.gap_px), guard.config.cycle_halves)
        };

        #[cfg(target_os = "macos")]
        {
            let target = macos::frontmost_target_window()?;
            let displays = macos::visible_displays();
            if displays.is_empty() {
                return Err(PluginError::Runtime("no displays detected".into()));
            }

            let saved_restore = {
                let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                guard.restore_frames.get(&target.key).copied()
            };

            if action == WindowAction::Restore && saved_restore.is_none() {
                return Ok(vec![
                    Effect::HideWindow,
                    Effect::hud("No previous window frame to restore"),
                ]);
            }

            let Some((next_rect, hud_label)) = compute_target_rect(
                action,
                target.rect,
                &displays,
                gap,
                cycle_halves,
                saved_restore,
            ) else {
                return Err(PluginError::Runtime("unable to compute window layout".into()));
            };

            // Save original floating frame on first snap so cycling Left → Right → Restore
            // returns cleanly to the pre-snap frame.
            {
                let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if action == WindowAction::Restore {
                    guard.restore_frames.remove(&target.key);
                } else {
                    guard
                        .restore_frames
                        .entry(target.key.clone())
                        .or_insert(target.rect);
                    if guard.restore_frames.len() > 64 {
                        guard.restore_frames.clear();
                    }
                }
            }

            target.apply_rect(next_rect)?;

            Ok(vec![Effect::HideWindow, Effect::hud(hud_label)])
        }

        #[cfg(not(target_os = "macos"))]
        {
            let _ = (action, gap, cycle_halves);
            Err(PluginError::Unsupported(
                "Window Management requires macOS Accessibility APIs".into(),
            ))
        }
    }

    fn build_layouts_view(&self, ctx: &PluginContext) -> View {
        let cycle_halves = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            Self::ensure_loaded(&mut guard, ctx);
            guard.config.cycle_halves
        };

        let items: Vec<ListItem> = WindowAction::ALL
            .iter()
            .map(|&action| {
                let (subtitle, icon, leader_tag, extra_keywords): (
                    &str,
                    &str,
                    Option<&str>,
                    &[&str],
                ) = match action {
                    WindowAction::LeftHalf => (
                        if cycle_halves {
                            "Snap to left edge (repeats cycle ½ → ⅔ → ⅓)"
                        } else {
                            "Snap window to the left half"
                        },
                        "window",
                        Some("wl"),
                        &["left", "half", "split", "west"],
                    ),
                    WindowAction::RightHalf => (
                        if cycle_halves {
                            "Snap to right edge (repeats cycle ½ → ⅔ → ⅓)"
                        } else {
                            "Snap window to the right half"
                        },
                        "window",
                        Some("wr"),
                        &["right", "half", "split", "east"],
                    ),
                    WindowAction::TopHalf => (
                        "Snap window to the top half",
                        "window",
                        Some("wt"),
                        &["top", "up", "half", "north"],
                    ),
                    WindowAction::BottomHalf => (
                        "Snap window to the bottom half",
                        "window",
                        Some("wb"),
                        &["bottom", "down", "half", "south"],
                    ),
                    WindowAction::Maximize => (
                        "Fill the active display (respecting gap)",
                        "window",
                        Some("wm"),
                        &["full", "max", "expand", "fill"],
                    ),
                    WindowAction::AlmostMaximize => (
                        "Fill 90% of the screen centered",
                        "window",
                        Some("wa"),
                        &["almost", "90", "large", "margin"],
                    ),
                    WindowAction::Center => (
                        "Center window without changing its size",
                        "window",
                        Some("wc"),
                        &["middle", "center"],
                    ),
                    WindowAction::ReasonableSize => (
                        "Resize to a comfortable centered proportion",
                        "window",
                        None,
                        &["reasonable", "comfort", "medium", "default"],
                    ),
                    WindowAction::FirstThird => (
                        "Snap to the left one-third column",
                        "window",
                        None,
                        &["third", "left", "1/3", "column"],
                    ),
                    WindowAction::CenterThird => (
                        "Snap to the middle one-third column",
                        "window",
                        None,
                        &["third", "middle", "center", "1/3"],
                    ),
                    WindowAction::LastThird => (
                        "Snap to the right one-third column",
                        "window",
                        None,
                        &["third", "right", "1/3", "column"],
                    ),
                    WindowAction::FirstTwoThirds => (
                        "Snap to the left two-thirds",
                        "window",
                        None,
                        &["two thirds", "2/3", "left", "wide"],
                    ),
                    WindowAction::LastTwoThirds => (
                        "Snap to the right two-thirds",
                        "window",
                        None,
                        &["two thirds", "2/3", "right", "wide"],
                    ),
                    WindowAction::TopLeft => (
                        "Snap to the top-left quarter",
                        "window",
                        None,
                        &["quarter", "corner", "top left"],
                    ),
                    WindowAction::TopRight => (
                        "Snap to the top-right quarter",
                        "window",
                        None,
                        &["quarter", "corner", "top right"],
                    ),
                    WindowAction::BottomLeft => (
                        "Snap to the bottom-left quarter",
                        "window",
                        None,
                        &["quarter", "corner", "bottom left"],
                    ),
                    WindowAction::BottomRight => (
                        "Snap to the bottom-right quarter",
                        "window",
                        None,
                        &["quarter", "corner", "bottom right"],
                    ),
                    WindowAction::MakeLarger => (
                        "Grow window by 10% from center",
                        "plus",
                        None,
                        &["bigger", "grow", "increase", "larger"],
                    ),
                    WindowAction::MakeSmaller => (
                        "Shrink window by 10% toward center",
                        "minus",
                        None,
                        &["smaller", "shrink", "decrease"],
                    ),
                    WindowAction::NextDisplay => (
                        "Move window to the next monitor",
                        "display",
                        Some("wn"),
                        &["monitor", "screen", "next", "display"],
                    ),
                    WindowAction::PreviousDisplay => (
                        "Move window to the previous monitor",
                        "display",
                        Some("wp"),
                        &["monitor", "screen", "previous", "prev", "display"],
                    ),
                    WindowAction::Restore => (
                        "Undo back to pre-snap position and size",
                        "reload",
                        Some("wu"),
                        &["undo", "restore", "reset", "back"],
                    ),
                };

                let mut item = ListItem::new(action.id(), action.title())
                    .subtitle(subtitle)
                    .icon(icon)
                    .keywords(extra_keywords.iter().copied())
                    .action(Action::callback(
                        "apply-layout",
                        action.title(),
                        CMD_LAYOUTS,
                        Some(action.id().into()),
                        None,
                    ))
                    .action(Action::direct(
                        "open-settings",
                        "Window Management Settings",
                        vec![Effect::open_settings(Some(PLUGIN_ID))],
                    ));

                if let Some(tag) = leader_tag {
                    item = item.accessory(Accessory::Tag(tag.into()));
                }
                item
            })
            .collect();

        View::List(
            ListView::new("Window Layouts", items)
                .search_placeholder("Search layouts (left, right, third, quarter, display)…"),
        )
    }
}

impl Plugin for WindowManagerPlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            id: PLUGIN_ID.into(),
            name: "Window Management".into(),
            description: "Fast window snapping, cycling, gaps, multi-display & restore".into(),
            version: "0.1.0".into(),
            author: Some("shortcut".into()),
        }
    }

    fn commands(&self, ctx: &PluginContext) -> Vec<CommandSpec> {
        let cycle = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            Self::ensure_loaded(&mut guard, ctx);
            guard.config.cycle_halves
        };
        let half_hint = if cycle { " (cycles ½ → ⅔ → ⅓)" } else { "" };

        vec![
            CommandSpec::new(CMD_LAYOUTS, "Window Layouts")
                .subtitle("Browse all halves, thirds, quarters, sizing & display moves")
                .leader("win")
                .icon("window")
                .keywords([
                    "window", "layout", "tile", "snap", "resize", "move", "quarter", "third",
                ])
                .mode(CommandMode::View),
            CommandSpec::new(WindowAction::LeftHalf.id(), "Left Half")
                .subtitle(format!("Snap active window to the left half{half_hint}"))
                .leader("wl")
                .icon("window")
                .keywords(["window", "left", "half", "snap", "tile"])
                .mode(CommandMode::Action),
            CommandSpec::new(WindowAction::RightHalf.id(), "Right Half")
                .subtitle(format!("Snap active window to the right half{half_hint}"))
                .leader("wr")
                .icon("window")
                .keywords(["window", "right", "half", "snap", "tile"])
                .mode(CommandMode::Action),
            CommandSpec::new(WindowAction::TopHalf.id(), "Top Half")
                .subtitle(format!("Snap active window to the top half{half_hint}"))
                .leader("wt")
                .icon("window")
                .keywords(["window", "top", "half", "snap", "up"])
                .mode(CommandMode::Action),
            CommandSpec::new(WindowAction::BottomHalf.id(), "Bottom Half")
                .subtitle(format!("Snap active window to the bottom half{half_hint}"))
                .leader("wb")
                .icon("window")
                .keywords(["window", "bottom", "half", "snap", "down"])
                .mode(CommandMode::Action),
            CommandSpec::new(WindowAction::Maximize.id(), "Maximize Window")
                .subtitle("Fill the active display")
                .leader("wm")
                .icon("window")
                .keywords(["window", "maximize", "full", "fill", "expand"])
                .mode(CommandMode::Action),
            CommandSpec::new(WindowAction::AlmostMaximize.id(), "Almost Maximize")
                .subtitle("Resize window to 90% centered")
                .leader("wa")
                .icon("window")
                .keywords(["window", "almost", "maximize", "margin"])
                .mode(CommandMode::Action),
            CommandSpec::new(WindowAction::Center.id(), "Center Window")
                .subtitle("Center active window on the display")
                .leader("wc")
                .icon("window")
                .keywords(["window", "center", "middle"])
                .mode(CommandMode::Action),
            CommandSpec::new(WindowAction::NextDisplay.id(), "Next Display")
                .subtitle("Move active window to the next monitor")
                .leader("wn")
                .icon("display")
                .keywords(["window", "display", "monitor", "screen", "next"])
                .mode(CommandMode::Action),
            CommandSpec::new(WindowAction::PreviousDisplay.id(), "Previous Display")
                .subtitle("Move active window to the previous monitor")
                .leader("wp")
                .icon("display")
                .keywords(["window", "display", "monitor", "screen", "previous", "prev"])
                .mode(CommandMode::Action),
            CommandSpec::new(WindowAction::Restore.id(), "Restore Window")
                .subtitle("Undo window back to its pre-snap position and size")
                .leader("wu")
                .icon("reload")
                .keywords(["window", "restore", "undo", "reset"])
                .mode(CommandMode::Action),
        ]
    }

    fn execute(
        &self,
        command_id: &str,
        _args: &[String],
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        if command_id == CMD_LAYOUTS {
            return Ok(vec![Effect::push_view(self.build_layouts_view(ctx))]);
        }
        let action = WindowAction::from_id(command_id)
            .ok_or_else(|| PluginError::NotFound(format!("command `{command_id}`")))?;
        self.run_window_action(action, ctx)
    }

    fn action(
        &self,
        command_id: &str,
        action_id: &str,
        item_id: Option<&str>,
        _payload: Option<&str>,
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        if command_id != CMD_LAYOUTS || action_id != "apply-layout" {
            return Err(PluginError::Unsupported(format!(
                "action `{action_id}` on `{command_id}`"
            )));
        }
        let id = item_id.ok_or_else(|| PluginError::InvalidInput("missing layout id".into()))?;
        let action = WindowAction::from_id(id)
            .ok_or_else(|| PluginError::NotFound(format!("layout `{id}`")))?;
        self.run_window_action(action, ctx)
    }

    fn settings_schema(&self, ctx: &PluginContext) -> Option<PluginSettingsSchema> {
        let config = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            Self::ensure_loaded(&mut guard, ctx);
            guard.config.clone()
        };

        #[cfg(target_os = "macos")]
        let trusted = macos::is_accessibility_trusted();
        #[cfg(not(target_os = "macos"))]
        let trusted = false;

        let access_desc = if trusted {
            "Granted — Shortcut can move and resize windows natively"
        } else {
            "Required by macOS — toggle to prompt Accessibility access in System Settings"
        };

        Some(PluginSettingsSchema {
            fields: vec![
                SettingField {
                    key: SETTING_ACCESSIBILITY.into(),
                    label: "Accessibility Permission".into(),
                    description: Some(access_desc.into()),
                    value: if trusted { "true" } else { "false" }.into(),
                    kind: SettingFieldKind::Toggle,
                },
                SettingField {
                    key: SETTING_GAP.into(),
                    label: "Window Gap".into(),
                    description: Some(
                        "Uniform breathing room around screen edges and between tiled windows"
                            .into(),
                    ),
                    value: format!("{}px", config.gap_px),
                    kind: SettingFieldKind::Select {
                        options: vec!["0px".into(), "8px".into(), "12px".into(), "16px".into()],
                    },
                },
                SettingField {
                    key: SETTING_CYCLE_HALVES.into(),
                    label: "Cycle Half Sizes".into(),
                    description: Some(
                        "Repeating Left / Right / Top / Bottom Half cycles ½ → ⅔ → ⅓".into(),
                    ),
                    value: if config.cycle_halves { "true" } else { "false" }.into(),
                    kind: SettingFieldKind::Toggle,
                },
            ],
            collection: None,
        })
    }

    fn save_setting(
        &self,
        key: &str,
        value: &str,
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        match key {
            SETTING_ACCESSIBILITY => {
                #[cfg(target_os = "macos")]
                {
                    let trusted = macos::prompt_accessibility_permission();
                    let msg = if trusted {
                        "Accessibility permission is granted"
                    } else {
                        "Enable Shortcut in System Settings → Privacy & Security → Accessibility"
                    };
                    Ok(vec![Effect::hud(msg)])
                }
                #[cfg(not(target_os = "macos"))]
                {
                    let _ = value;
                    Err(PluginError::Unsupported(
                        "Accessibility permission is macOS-only".into(),
                    ))
                }
            }
            SETTING_GAP => {
                let cleaned = value.trim().trim_end_matches("px").trim();
                let gap_px: u32 = cleaned
                    .parse()
                    .map_err(|_| PluginError::InvalidInput(format!("invalid gap `{value}`")))?;
                let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                Self::ensure_loaded(&mut guard, ctx);
                guard.config.gap_px = gap_px.min(32);
                Self::save_config_to_disk(&Self::config_path(ctx), &guard.config)?;
                Ok(vec![Effect::hud(format!(
                    "Window gap set to {}px",
                    guard.config.gap_px
                ))])
            }
            SETTING_CYCLE_HALVES => {
                let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                Self::ensure_loaded(&mut guard, ctx);
                guard.config.cycle_halves = value == "true";
                Self::save_config_to_disk(&Self::config_path(ctx), &guard.config)?;
                Ok(vec![
                    Effect::ReloadCommands,
                    Effect::hud(if guard.config.cycle_halves {
                        "Half-size cycling enabled"
                    } else {
                        "Half-size cycling disabled"
                    }),
                ])
            }
            _ => Err(PluginError::NotFound(format!("setting `{key}`"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_ctx(name: &str) -> PluginContext {
        let dir = std::env::temp_dir().join(format!(
            "shortcut-wm-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        PluginContext::new(dir, PLUGIN_ID)
    }

    #[test]
    fn settings_roundtrip_and_layouts_view_lists_all_actions() {
        let plugin = WindowManagerPlugin::new();
        let ctx = temp_ctx("settings");

        plugin.save_setting(SETTING_GAP, "12px", &ctx).unwrap();
        plugin
            .save_setting(SETTING_CYCLE_HALVES, "false", &ctx)
            .unwrap();

        let reloaded =
            WindowManagerPlugin::load_config_from_disk(&WindowManagerPlugin::config_path(&ctx));
        assert_eq!(reloaded.gap_px, 12);
        assert!(!reloaded.cycle_halves);

        let effects = plugin.execute(CMD_LAYOUTS, &[], &ctx).unwrap();
        let Some(Effect::PushView {
            view: View::List(list),
        }) = effects.first()
        else {
            panic!("expected ListView");
        };
        assert_eq!(list.items.len(), WindowAction::ALL.len());
        assert_eq!(list.items[0].id, "left-half");
    }
}
