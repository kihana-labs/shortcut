use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use shortcut_sdk::{
    Accessory, Action, ArgumentSpec, CommandMode, CommandSpec, Effect, ListItem, ListView, Plugin,
    PluginContext, PluginError, PluginMetadata, PluginResult, PluginSettingsSchema, Preview,
    SettingField, SettingFieldKind, View,
};

const PLUGIN_ID: &str = "caffeinate";
const CMD_TOGGLE: &str = "toggle";
const CMD_TIMER: &str = "timer";

const SETTING_ACTIVE: &str = "active";
const SETTING_MODE: &str = "mode";
const SETTING_DEFAULT_DURATION: &str = "default_duration";

/// Cap timed sessions at 7 days so `caffeinate -t` and `Instant` arithmetic never overflow.
const MAX_DURATION_SECS: u64 = 7 * 24 * 60 * 60;

/// Which macOS sleep assertion(s) `caffeinate` holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeMode {
    /// `caffeinate -d`: prevent display from sleeping or dimming.
    #[default]
    Display,
    /// `caffeinate -d -i`: prevent both display and system idle sleep.
    Both,
    /// `caffeinate -i`: allow display sleep while keeping system & background tasks awake.
    System,
}

impl WakeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Display => "Display",
            Self::Both => "Both",
            Self::System => "System",
        }
    }

    pub fn descriptive_label(self) -> &'static str {
        match self {
            Self::Display => "Display (-d)",
            Self::Both => "Display & System (-di)",
            Self::System => "System Only (-i)",
        }
    }

    pub fn short_flags(self) -> &'static str {
        match self {
            Self::Display => "-d",
            Self::Both => "-di",
            Self::System => "-i",
        }
    }

    pub fn cli_args(self) -> &'static [&'static str] {
        match self {
            Self::Display => &["-d"],
            Self::Both => &["-d", "-i"],
            Self::System => &["-i"],
        }
    }

    pub fn from_setting(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "display" | "display_only" | "-d" => Some(Self::Display),
            "both" | "display_and_system" | "display & system" | "-di" => Some(Self::Both),
            "system" | "system_only" | "-i" => Some(Self::System),
            _ => None,
        }
    }
}

/// Default duration applied when toggling Keep Awake with no explicit duration argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultDuration {
    #[default]
    Forever,
    Mins30,
    Hour1,
    Hours2,
}

impl DefaultDuration {
    pub fn label(self) -> &'static str {
        match self {
            Self::Forever => "Forever",
            Self::Mins30 => "30m",
            Self::Hour1 => "1h",
            Self::Hours2 => "2h",
        }
    }

    pub fn duration(self) -> Option<Duration> {
        match self {
            Self::Forever => None,
            Self::Mins30 => Some(Duration::from_secs(30 * 60)),
            Self::Hour1 => Some(Duration::from_secs(60 * 60)),
            Self::Hours2 => Some(Duration::from_secs(2 * 60 * 60)),
        }
    }

    pub fn from_setting(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "forever" | "indefinite" | "inf" => Some(Self::Forever),
            "30m" | "mins30" => Some(Self::Mins30),
            "1h" | "hour1" => Some(Self::Hour1),
            "2h" | "hours2" => Some(Self::Hours2),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
struct CaffeinateConfig {
    #[serde(default)]
    mode: WakeMode,
    #[serde(default)]
    default_duration: DefaultDuration,
}

/// Parsed user duration input from `caf <duration>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurationInput {
    Off,
    Indefinite,
    Timed(Duration),
}

/// Parses human-friendly durations:
/// - `off`, `stop`, `cancel`, `0`, `0m` → `DurationInput::Off`
/// - `forever`, `inf`, `infinity`, `indefinite`, `on`, `∞` → `DurationInput::Indefinite`
/// - Plain integer `30` or `90` → minutes (`30m`, `90m`)
/// - Suffixed units `45s`, `30m`, `2h`, `1d`, decimals `1.5h`, compounds `1h30m`, `1h 30m`
pub fn parse_duration_input(raw: &str) -> Option<DurationInput> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return None;
    }

    match trimmed.as_str() {
        "off" | "stop" | "cancel" | "sleep" | "disable" | "0" | "0s" | "0m" | "0h" => {
            return Some(DurationInput::Off);
        }
        "forever" | "inf" | "infinity" | "indefinite" | "on" | "∞" => {
            return Some(DurationInput::Indefinite);
        }
        _ => {}
    }

    // Plain positive number -> interpret as minutes (e.g. `caf 45` -> 45m).
    if trimmed
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.')
        && trimmed.chars().any(|c| c.is_ascii_digit())
    {
        let mins: f64 = trimmed.parse().ok()?;
        if !mins.is_finite() || mins <= 0.0 {
            return Some(DurationInput::Off);
        }
        let secs = (mins * 60.0).round() as u64;
        return Some(DurationInput::Timed(Duration::from_secs(
            secs.clamp(1, MAX_DURATION_SECS),
        )));
    }

    // Parse compound unit tokens like `1h30m`, `1h 30m`, `1.5h`, `45s`, `2d`.
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = compact.as_bytes();
    let mut i = 0;
    let mut total_secs: f64 = 0.0;
    let mut saw_part = false;

    while i < bytes.len() {
        let num_start = i;
        let mut saw_dot = false;
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_digit() {
                i += 1;
            } else if b == b'.' && !saw_dot {
                saw_dot = true;
                i += 1;
            } else {
                break;
            }
        }
        if i == num_start {
            return None;
        }
        let value: f64 = compact[num_start..i].parse().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }

        let unit_start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        if i == unit_start {
            return None;
        }
        let multiplier = match &compact[unit_start..i] {
            "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
            "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
            "d" | "day" | "days" => 86_400.0,
            _ => return None,
        };

        total_secs += value * multiplier;
        saw_part = true;
    }

    if !saw_part {
        return None;
    }
    let rounded = total_secs.round() as u64;
    if rounded == 0 {
        return Some(DurationInput::Off);
    }
    Some(DurationInput::Timed(Duration::from_secs(
        rounded.min(MAX_DURATION_SECS),
    )))
}

/// Formats a duration concisely (e.g. `45s`, `30m`, `1h`, `1h 30m`, `2d 4h`).
pub fn format_duration(duration: Duration) -> String {
    let total_secs = duration.as_secs();
    if total_secs < 60 {
        return format!("{}s", total_secs.max(1));
    }
    let total_mins = total_secs.div_ceil(60);
    let days = total_mins / (24 * 60);
    let hours = (total_mins % (24 * 60)) / 60;
    let mins = total_mins % 60;

    if days > 0 {
        if hours > 0 {
            format!("{days}d {hours}h")
        } else {
            format!("{days}d")
        }
    } else if hours > 0 {
        if mins > 0 {
            format!("{hours}h {mins}m")
        } else {
            format!("{hours}h")
        }
    } else {
        format!("{mins}m")
    }
}

/// Handle representing a live OS power assertion.
trait WakeAssertion: Send {
    /// Returns `true` if the underlying assertion is still active.
    fn is_alive(&mut self) -> bool;
    /// Explicitly terminates the assertion and reaps any OS process.
    fn stop(&mut self);
}

trait WakeBackend: Send + Sync {
    fn start(
        &self,
        mode: WakeMode,
        duration: Option<Duration>,
    ) -> PluginResult<Box<dyn WakeAssertion>>;
}

/// Production macOS backend backed by `/usr/bin/caffeinate`.
///
/// Passes `-w <pid>` so macOS automatically releases the assertion if Shortcut exits
/// or crashes, and explicitly kills + waits on `Drop` during normal teardown.
struct SystemCaffeinateBackend;

struct CaffeinateProcess {
    child: Option<Child>,
}

impl WakeAssertion for CaffeinateProcess {
    fn is_alive(&mut self) -> bool {
        let Some(child) = self.child.as_mut() else {
            return false;
        };
        match child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) | Err(_) => {
                self.child = None;
                false
            }
        }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for CaffeinateProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

impl WakeBackend for SystemCaffeinateBackend {
    fn start(
        &self,
        mode: WakeMode,
        duration: Option<Duration>,
    ) -> PluginResult<Box<dyn WakeAssertion>> {
        if !cfg!(target_os = "macos") {
            return Err(PluginError::Unsupported(
                "Caffeinate requires macOS (/usr/bin/caffeinate)".into(),
            ));
        }

        let mut cmd = Command::new("/usr/bin/caffeinate");
        cmd.args(mode.cli_args());
        cmd.arg("-w").arg(std::process::id().to_string());
        if let Some(dur) = duration {
            cmd.arg("-t").arg(dur.as_secs().max(1).to_string());
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        let child = cmd
            .spawn()
            .map_err(|err| PluginError::Runtime(format!("failed to start caffeinate: {err}")))?;

        Ok(Box::new(CaffeinateProcess { child: Some(child) }))
    }
}

struct ActiveSession {
    mode: WakeMode,
    expires_at: Option<Instant>,
    assertion: Box<dyn WakeAssertion>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StatusSnapshot {
    mode: WakeMode,
    remaining: Option<Duration>,
}

#[derive(Default)]
struct PluginState {
    config_loaded: bool,
    config: CaffeinateConfig,
    active: Option<ActiveSession>,
}

struct TimerPreset {
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    secs: Option<u64>,
    keywords: &'static [&'static str],
}

const TIMER_PRESETS: [TimerPreset; 6] = [
    TimerPreset {
        id: "forever",
        title: "Keep Awake Indefinitely",
        subtitle: "Stay awake until turned off",
        secs: None,
        keywords: &["forever", "indefinite", "inf", "always", "on"],
    },
    TimerPreset {
        id: "15m",
        title: "15 Minutes",
        subtitle: "Short focus session or quick download",
        secs: Some(15 * 60),
        keywords: &["15m", "15", "quarter"],
    },
    TimerPreset {
        id: "30m",
        title: "30 Minutes",
        subtitle: "Half-hour meeting or presentation",
        secs: Some(30 * 60),
        keywords: &["30m", "30", "half"],
    },
    TimerPreset {
        id: "1h",
        title: "1 Hour",
        subtitle: "One-hour build, call, or video",
        secs: Some(60 * 60),
        keywords: &["1h", "60m", "hour"],
    },
    TimerPreset {
        id: "2h",
        title: "2 Hours",
        subtitle: "Longer work block or movie",
        secs: Some(2 * 60 * 60),
        keywords: &["2h", "120m"],
    },
    TimerPreset {
        id: "4h",
        title: "4 Hours",
        subtitle: "Half-day continuous session",
        secs: Some(4 * 60 * 60),
        keywords: &["4h", "240m"],
    },
];

/// Curated native plugin that keeps your Mac awake via macOS `caffeinate`.
///
/// Inspired by Caffeinated's minimal ergonomics:
/// - `caf` + `Enter` toggles Keep Awake on/off instantly.
/// - `caf` + `Space`/`Tab` + `30m` / `1h` / `1h30m` / `forever` / `off` starts a timed session.
/// - `awake` opens a clean preset timer picker with per-mode overrides (`⌘K`).
pub struct CaffeinatePlugin {
    state: Mutex<PluginState>,
    backend: Box<dyn WakeBackend>,
}

impl Default for CaffeinatePlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl CaffeinatePlugin {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(PluginState::default()),
            backend: Box::new(SystemCaffeinateBackend),
        }
    }

    #[cfg(test)]
    fn with_backend(backend: Box<dyn WakeBackend>) -> Self {
        Self {
            state: Mutex::new(PluginState::default()),
            backend,
        }
    }

    fn config_path(ctx: &PluginContext) -> PathBuf {
        ctx.config_dir.join("caffeinate.json")
    }

    fn load_config_from_disk(path: &Path) -> CaffeinateConfig {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return CaffeinateConfig::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    fn save_config_to_disk(path: &Path, config: &CaffeinateConfig) -> PluginResult<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                PluginError::Runtime(format!("failed to create config dir: {err}"))
            })?;
        }
        let body = serde_json::to_string_pretty(config)
            .map_err(|err| PluginError::Runtime(format!("failed to serialize config: {err}")))?;
        std::fs::write(path, body)
            .map_err(|err| PluginError::Runtime(format!("failed to write caffeinate.json: {err}")))
    }

    fn ensure_loaded(state: &mut PluginState, ctx: &PluginContext) {
        if !state.config_loaded {
            state.config = Self::load_config_from_disk(&Self::config_path(ctx));
            state.config_loaded = true;
        }
    }

    /// Reconciles active session state with wall-clock expiry and OS process liveness.
    fn sync_active(state: &mut PluginState) -> Option<StatusSnapshot> {
        let now = Instant::now();
        let expired = {
            let session = state.active.as_mut()?;
            if let Some(deadline) = session.expires_at
                && now >= deadline
            {
                true
            } else {
                !session.assertion.is_alive()
            }
        };

        if expired {
            if let Some(mut session) = state.active.take() {
                session.assertion.stop();
            }
            return None;
        }

        state.active.as_ref().map(|session| StatusSnapshot {
            mode: session.mode,
            remaining: session
                .expires_at
                .map(|deadline| deadline.saturating_duration_since(now)),
        })
    }

    fn start_session(
        &self,
        mode: WakeMode,
        duration: Option<Duration>,
        ctx: &PluginContext,
    ) -> PluginResult<String> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::ensure_loaded(&mut guard, ctx);

        // Stop any previous assertion cleanly before starting a new one.
        if let Some(mut prev) = guard.active.take() {
            prev.assertion.stop();
        }

        let assertion = self.backend.start(mode, duration)?;
        let expires_at = duration.map(|dur| Instant::now() + dur);
        guard.active = Some(ActiveSession {
            mode,
            expires_at,
            assertion,
        });

        let msg = match duration {
            Some(dur) => format!("Awake for {} ({})", format_duration(dur), mode.short_flags()),
            None => format!("Awake indefinitely ({})", mode.short_flags()),
        };
        Ok(msg)
    }

    fn stop_session(&self) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let was_active = Self::sync_active(&mut guard).is_some();
        if let Some(mut session) = guard.active.take() {
            session.assertion.stop();
        }
        was_active
    }

    fn snapshot(&self, ctx: &PluginContext) -> (CaffeinateConfig, Option<StatusSnapshot>) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::ensure_loaded(&mut guard, ctx);
        let status = Self::sync_active(&mut guard);
        (guard.config.clone(), status)
    }

    fn build_timer_view(&self, ctx: &PluginContext) -> View {
        let (config, status) = self.snapshot(ctx);
        let mut items = Vec::new();

        if let Some(active) = status {
            let status_desc = match active.remaining {
                Some(rem) => format!(
                    "{} remaining · {}",
                    format_duration(rem),
                    active.mode.descriptive_label()
                ),
                None => format!("Running indefinitely · {}", active.mode.descriptive_label()),
            };
            items.push(
                ListItem::new("stop", "Turn Off Keep Awake")
                    .subtitle(status_desc)
                    .icon("coffee")
                    .accessory(Accessory::Tag("Active".into()))
                    .keywords(["off", "stop", "sleep", "disable", "cancel"])
                    .action(Action::callback(
                        "stop-now",
                        "Turn Off Keep Awake",
                        CMD_TIMER,
                        Some("stop".into()),
                        None,
                    ))
                    .action(Action::direct(
                        "open-settings",
                        "Caffeinate Settings",
                        vec![Effect::open_settings(Some(PLUGIN_ID))],
                    )),
            );
        }

        for preset in TIMER_PRESETS {
            let duration_payload = preset
                .secs
                .map(|s| s.to_string())
                .unwrap_or_else(|| "inf".into());
            let mut item = ListItem::new(preset.id, preset.title)
                .subtitle(preset.subtitle)
                .icon(if preset.secs.is_none() {
                    "coffee"
                } else {
                    "clock"
                })
                .accessory(Accessory::Text(config.mode.short_flags().into()))
                .keywords(preset.keywords.iter().copied())
                .action(Action::callback(
                    "start-default",
                    format!("Start ({})", config.mode.descriptive_label()),
                    CMD_TIMER,
                    Some(preset.id.into()),
                    Some(format!("{}:{}", config.mode.label(), duration_payload)),
                ));

            // Allow one-off mode overrides from ⌘K Action Panel without changing defaults.
            for alt_mode in [WakeMode::Display, WakeMode::Both, WakeMode::System] {
                if alt_mode == config.mode {
                    continue;
                }
                item = item.action(Action::callback(
                    format!("start-{}", alt_mode.label().to_ascii_lowercase()),
                    format!("Start with {}", alt_mode.descriptive_label()),
                    CMD_TIMER,
                    Some(preset.id.into()),
                    Some(format!("{}:{}", alt_mode.label(), duration_payload)),
                ));
            }

            item = item.action(Action::direct(
                "open-settings",
                "Caffeinate Settings",
                vec![Effect::open_settings(Some(PLUGIN_ID))],
            ));

            items.push(item);
        }

        let title = match status {
            Some(StatusSnapshot {
                remaining: Some(rem),
                ..
            }) => format!("Keep Awake · {} left", format_duration(rem)),
            Some(_) => "Keep Awake · Active".to_string(),
            None => "Keep Awake".to_string(),
        };

        View::List(
            ListView::new(title, items)
                .search_placeholder("Pick a duration (15m, 30m, 1h, forever)…"),
        )
    }
}

impl Drop for CaffeinatePlugin {
    fn drop(&mut self) {
        self.stop_session();
    }
}

impl Plugin for CaffeinatePlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            id: PLUGIN_ID.into(),
            name: "Caffeinate".into(),
            description: "Keep your Mac awake on demand with optional timers".into(),
            version: "0.1.0".into(),
            author: Some("shortcut".into()),
        }
    }

    fn commands(&self, ctx: &PluginContext) -> Vec<CommandSpec> {
        let (config, status) = self.snapshot(ctx);
        let toggle_subtitle = match status {
            Some(StatusSnapshot {
                mode,
                remaining: Some(rem),
            }) => format!(
                "Active · {} left · {}",
                format_duration(rem),
                mode.descriptive_label()
            ),
            Some(StatusSnapshot {
                mode,
                remaining: None,
            }) => format!("Active · Indefinite · {}", mode.descriptive_label()),
            None => format!(
                "Toggle Keep Awake · {} (caffeinate {})",
                config.default_duration.label(),
                config.mode.short_flags()
            ),
        };

        let timer_subtitle = match status {
            Some(StatusSnapshot {
                remaining: Some(rem),
                ..
            }) => format!("Active ({} left) · pick a preset or turn off", format_duration(rem)),
            Some(_) => "Active (indefinite) · pick a preset or turn off".to_string(),
            None => "Choose a duration preset (15m, 30m, 1h, 2h, 4h, forever)".to_string(),
        };

        vec![
            CommandSpec::new(CMD_TOGGLE, "Caffeinate")
                .subtitle(toggle_subtitle)
                .leader("caf")
                .icon("coffee")
                .keywords([
                    "caffeinate",
                    "awake",
                    "sleep",
                    "nosleep",
                    "coffee",
                    "display",
                    "screen",
                    "keep awake",
                ])
                .argument(ArgumentSpec::optional(
                    "duration",
                    "30m, 1h, 1h30m, forever, off",
                ))
                .can_run_without_args(true)
                .mode(CommandMode::Action),
            CommandSpec::new(CMD_TIMER, "Keep Awake Timer")
                .subtitle(timer_subtitle)
                .leader("awake")
                .icon("clock")
                .keywords([
                    "awake",
                    "caffeinate",
                    "timer",
                    "coffee",
                    "sleep",
                    "keep awake",
                ])
                .mode(CommandMode::View),
        ]
    }

    fn preview(
        &self,
        command_id: &str,
        args: &[String],
        ctx: &PluginContext,
    ) -> Option<Preview> {
        if command_id != CMD_TOGGLE {
            return None;
        }
        let (config, status) = self.snapshot(ctx);
        let raw_arg = args.first().map(|s| s.trim()).unwrap_or("");

        if raw_arg.is_empty() {
            return Some(match status {
                Some(StatusSnapshot {
                    mode,
                    remaining: Some(rem),
                }) => Preview::new(
                    format!("Caffeinate · Active ({} left)", format_duration(rem)),
                    format!("Holding caffeinate {}", mode.short_flags()),
                    true,
                )
                .hint("Enter to stop · Tab for new timer"),
                Some(StatusSnapshot {
                    mode,
                    remaining: None,
                }) => Preview::new(
                    "Caffeinate · Active (Indefinite)",
                    format!("Holding caffeinate {}", mode.short_flags()),
                    true,
                )
                .hint("Enter to stop · Tab for timer"),
                None => {
                    let dur_label = match config.default_duration.duration() {
                        Some(d) => format!("for {}", format_duration(d)),
                        None => "indefinitely".to_string(),
                    };
                    Preview::new(
                        "Caffeinate · Off",
                        format!(
                            "Start {dur_label} via caffeinate {}",
                            config.mode.short_flags()
                        ),
                        true,
                    )
                    .hint("Enter to wake · Tab for timer")
                }
            });
        }

        match parse_duration_input(raw_arg) {
            Some(DurationInput::Off) => Some(
                Preview::new(
                    "Caffeinate · Turn Off",
                    if status.is_some() {
                        "Release power assertion and restore normal sleep"
                    } else {
                        "Already inactive"
                    },
                    true,
                )
                .hint("Enter to stop"),
            ),
            Some(DurationInput::Indefinite) => Some(
                Preview::new(
                    "Caffeinate · Indefinite",
                    format!("caffeinate {} (until turned off)", config.mode.short_flags()),
                    true,
                )
                .hint("Enter to start"),
            ),
            Some(DurationInput::Timed(dur)) => Some(
                Preview::new(
                    format!("Caffeinate · {}", format_duration(dur)),
                    format!(
                        "caffeinate {} -t {} ({})",
                        config.mode.short_flags(),
                        dur.as_secs(),
                        config.mode.descriptive_label()
                    ),
                    true,
                )
                .hint("Enter to start"),
            ),
            None => Some(
                Preview::new(
                    "Caffeinate",
                    "Try 30m, 1h, 1h30m, 90, forever, or off",
                    false,
                )
                .hint("Invalid duration"),
            ),
        }
    }

    fn execute(
        &self,
        command_id: &str,
        args: &[String],
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        match command_id {
            CMD_TIMER => Ok(vec![Effect::push_view(self.build_timer_view(ctx))]),
            CMD_TOGGLE => {
                let (config, status) = self.snapshot(ctx);
                let raw_arg = args.first().map(|s| s.trim()).unwrap_or("");

                if raw_arg.is_empty() {
                    if status.is_some() {
                        self.stop_session();
                        return Ok(vec![
                            Effect::ReloadCommands,
                            Effect::HideWindow,
                            Effect::hud("Sleep restored"),
                        ]);
                    }
                    let msg = self.start_session(
                        config.mode,
                        config.default_duration.duration(),
                        ctx,
                    )?;
                    return Ok(vec![
                        Effect::ReloadCommands,
                        Effect::HideWindow,
                        Effect::hud(msg),
                    ]);
                }

                let Some(parsed) = parse_duration_input(raw_arg) else {
                    return Err(PluginError::InvalidInput(format!(
                        "unrecognized duration `{raw_arg}` — try 30m, 1h, 1h30m, forever, or off"
                    )));
                };

                match parsed {
                    DurationInput::Off => {
                        let was_active = self.stop_session();
                        let hud = if was_active {
                            "Sleep restored"
                        } else {
                            "Already asleep"
                        };
                        Ok(vec![
                            Effect::ReloadCommands,
                            Effect::HideWindow,
                            Effect::hud(hud),
                        ])
                    }
                    DurationInput::Indefinite => {
                        let msg = self.start_session(config.mode, None, ctx)?;
                        Ok(vec![
                            Effect::ReloadCommands,
                            Effect::HideWindow,
                            Effect::hud(msg),
                        ])
                    }
                    DurationInput::Timed(dur) => {
                        let msg = self.start_session(config.mode, Some(dur), ctx)?;
                        Ok(vec![
                            Effect::ReloadCommands,
                            Effect::HideWindow,
                            Effect::hud(msg),
                        ])
                    }
                }
            }
            _ => Err(PluginError::NotFound(format!("command `{command_id}`"))),
        }
    }

    fn action(
        &self,
        command_id: &str,
        action_id: &str,
        _item_id: Option<&str>,
        payload: Option<&str>,
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        if command_id != CMD_TIMER {
            return Err(PluginError::Unsupported(format!(
                "action `{action_id}` on `{command_id}`"
            )));
        }

        if action_id == "stop-now" {
            self.stop_session();
            return Ok(vec![
                Effect::ReloadCommands,
                Effect::HideWindow,
                Effect::hud("Sleep restored"),
            ]);
        }

        let (config, _) = self.snapshot(ctx);
        let raw_payload = payload.unwrap_or("Display:inf");
        let (mode_str, dur_str) = raw_payload
            .split_once(':')
            .unwrap_or((config.mode.label(), raw_payload));
        let mode = WakeMode::from_setting(mode_str).unwrap_or(config.mode);
        let duration = if dur_str == "inf" {
            None
        } else {
            let secs: u64 = dur_str.parse().map_err(|_| {
                PluginError::InvalidInput(format!("invalid duration payload `{dur_str}`"))
            })?;
            Some(Duration::from_secs(secs.clamp(1, MAX_DURATION_SECS)))
        };

        let msg = self.start_session(mode, duration, ctx)?;
        Ok(vec![
            Effect::ReloadCommands,
            Effect::HideWindow,
            Effect::hud(msg),
        ])
    }

    fn settings_schema(&self, ctx: &PluginContext) -> Option<PluginSettingsSchema> {
        let (config, status) = self.snapshot(ctx);
        let active_desc = match status {
            Some(StatusSnapshot {
                mode,
                remaining: Some(rem),
            }) => format!(
                "Active · {} left (caffeinate {})",
                format_duration(rem),
                mode.short_flags()
            ),
            Some(StatusSnapshot {
                mode,
                remaining: None,
            }) => format!("Active · Indefinite (caffeinate {})", mode.short_flags()),
            None => "Inactive — your Mac sleeps normally".to_string(),
        };

        Some(PluginSettingsSchema {
            fields: vec![
                SettingField {
                    key: SETTING_ACTIVE.into(),
                    label: "Keep Awake Now".into(),
                    description: Some(active_desc),
                    value: if status.is_some() { "true" } else { "false" }.into(),
                    kind: SettingFieldKind::Toggle,
                },
                SettingField {
                    key: SETTING_MODE.into(),
                    label: "Assertion Mode".into(),
                    description: Some(
                        "Display (-d), Both (-di), or System only (-i, lets display sleep)".into(),
                    ),
                    value: config.mode.label().into(),
                    kind: SettingFieldKind::Select {
                        options: vec!["Display".into(), "Both".into(), "System".into()],
                    },
                },
                SettingField {
                    key: SETTING_DEFAULT_DURATION.into(),
                    label: "Default Duration".into(),
                    description: Some(
                        "Used when toggling Caffeinate without a duration argument".into(),
                    ),
                    value: config.default_duration.label().into(),
                    kind: SettingFieldKind::Select {
                        options: vec!["Forever".into(), "30m".into(), "1h".into(), "2h".into()],
                    },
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
            SETTING_ACTIVE => {
                let enable = value == "true";
                if enable {
                    let (config, _) = self.snapshot(ctx);
                    let msg = self.start_session(
                        config.mode,
                        config.default_duration.duration(),
                        ctx,
                    )?;
                    Ok(vec![Effect::ReloadCommands, Effect::hud(msg)])
                } else {
                    self.stop_session();
                    Ok(vec![Effect::ReloadCommands, Effect::hud("Sleep restored")])
                }
            }
            SETTING_MODE => {
                let mode = WakeMode::from_setting(value).ok_or_else(|| {
                    PluginError::InvalidInput(format!("unknown assertion mode `{value}`"))
                })?;
                let active_remaining = {
                    let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    Self::ensure_loaded(&mut guard, ctx);
                    guard.config.mode = mode;
                    Self::save_config_to_disk(&Self::config_path(ctx), &guard.config)?;
                    Self::sync_active(&mut guard).map(|s| s.remaining)
                };
                // If currently awake, immediately re-apply the new mode flag seamlessly.
                if let Some(remaining) = active_remaining {
                    let _ = self.start_session(mode, remaining, ctx)?;
                }
                Ok(vec![
                    Effect::ReloadCommands,
                    Effect::hud(format!("Mode set to {}", mode.descriptive_label())),
                ])
            }
            SETTING_DEFAULT_DURATION => {
                let default_duration = DefaultDuration::from_setting(value).ok_or_else(|| {
                    PluginError::InvalidInput(format!("unknown default duration `{value}`"))
                })?;
                let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                Self::ensure_loaded(&mut guard, ctx);
                guard.config.default_duration = default_duration;
                Self::save_config_to_disk(&Self::config_path(ctx), &guard.config)?;
                Ok(vec![
                    Effect::ReloadCommands,
                    Effect::hud(format!("Default duration set to {}", default_duration.label())),
                ])
            }
            _ => Err(PluginError::NotFound(format!("setting `{key}`"))),
        }
    }

    fn on_disabled(&self) {
        self.stop_session();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    #[derive(Default)]
    struct MockStats {
        starts: AtomicUsize,
        stops: AtomicUsize,
        last_mode: Mutex<Option<WakeMode>>,
        last_duration: Mutex<Option<Option<Duration>>>,
        alive_flag: AtomicBool,
    }

    struct MockBackend {
        stats: Arc<MockStats>,
    }

    struct MockAssertion {
        stats: Arc<MockStats>,
        stopped: bool,
    }

    impl WakeAssertion for MockAssertion {
        fn is_alive(&mut self) -> bool {
            !self.stopped && self.stats.alive_flag.load(Ordering::SeqCst)
        }

        fn stop(&mut self) {
            if !self.stopped {
                self.stopped = true;
                self.stats.alive_flag.store(false, Ordering::SeqCst);
                self.stats.stops.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    impl Drop for MockAssertion {
        fn drop(&mut self) {
            self.stop();
        }
    }

    impl WakeBackend for MockBackend {
        fn start(
            &self,
            mode: WakeMode,
            duration: Option<Duration>,
        ) -> PluginResult<Box<dyn WakeAssertion>> {
            self.stats.starts.fetch_add(1, Ordering::SeqCst);
            *self.stats.last_mode.lock().unwrap() = Some(mode);
            *self.stats.last_duration.lock().unwrap() = Some(duration);
            self.stats.alive_flag.store(true, Ordering::SeqCst);
            Ok(Box::new(MockAssertion {
                stats: Arc::clone(&self.stats),
                stopped: false,
            }))
        }
    }

    fn temp_ctx(name: &str) -> PluginContext {
        let dir = std::env::temp_dir().join(format!(
            "shortcut-caffeinate-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        PluginContext::new(dir, PLUGIN_ID)
    }

    #[test]
    fn parses_human_durations_and_control_keywords() {
        assert_eq!(parse_duration_input("off"), Some(DurationInput::Off));
        assert_eq!(parse_duration_input("0"), Some(DurationInput::Off));
        assert_eq!(parse_duration_input("stop"), Some(DurationInput::Off));

        assert_eq!(
            parse_duration_input("forever"),
            Some(DurationInput::Indefinite)
        );
        assert_eq!(parse_duration_input("inf"), Some(DurationInput::Indefinite));
        assert_eq!(parse_duration_input("on"), Some(DurationInput::Indefinite));

        assert_eq!(
            parse_duration_input("30"),
            Some(DurationInput::Timed(Duration::from_secs(30 * 60)))
        );
        assert_eq!(
            parse_duration_input("45m"),
            Some(DurationInput::Timed(Duration::from_secs(45 * 60)))
        );
        assert_eq!(
            parse_duration_input("1h30m"),
            Some(DurationInput::Timed(Duration::from_secs(90 * 60)))
        );
        assert_eq!(
            parse_duration_input("1h 15m"),
            Some(DurationInput::Timed(Duration::from_secs(75 * 60)))
        );
        assert_eq!(
            parse_duration_input("1.5h"),
            Some(DurationInput::Timed(Duration::from_secs(90 * 60)))
        );
        assert_eq!(
            parse_duration_input("20s"),
            Some(DurationInput::Timed(Duration::from_secs(20)))
        );
        assert_eq!(parse_duration_input("invalid"), None);
    }

    #[test]
    fn formats_durations_cleanly() {
        assert_eq!(format_duration(Duration::from_secs(42)), "42s");
        assert_eq!(format_duration(Duration::from_secs(30 * 60)), "30m");
        assert_eq!(format_duration(Duration::from_secs(60 * 60)), "1h");
        assert_eq!(format_duration(Duration::from_secs(90 * 60)), "1h 30m");
        assert_eq!(format_duration(Duration::from_secs(26 * 3600)), "1d 2h");
    }

    #[test]
    fn toggle_and_timed_sessions_lifecycle() {
        let stats = Arc::new(MockStats::default());
        let plugin = CaffeinatePlugin::with_backend(Box::new(MockBackend {
            stats: Arc::clone(&stats),
        }));
        let ctx = temp_ctx("toggle");

        // Initial preview shows Off
        let p0 = plugin.preview(CMD_TOGGLE, &[], &ctx).unwrap();
        assert!(p0.title.contains("Off"));
        assert!(p0.ready);

        // `caf` with no args toggles ON indefinitely with Display (-d)
        let effects = plugin.execute(CMD_TOGGLE, &[], &ctx).unwrap();
        assert!(effects.contains(&Effect::ReloadCommands));
        assert!(effects.contains(&Effect::HideWindow));
        assert_eq!(stats.starts.load(Ordering::SeqCst), 1);
        assert_eq!(*stats.last_mode.lock().unwrap(), Some(WakeMode::Display));
        assert_eq!(*stats.last_duration.lock().unwrap(), Some(None));

        // Preview now shows Active
        let p1 = plugin.preview(CMD_TOGGLE, &[], &ctx).unwrap();
        assert!(p1.title.contains("Active"));

        // `caf 30m` replaces active session with a 30m timer
        let effects = plugin
            .execute(CMD_TOGGLE, &["30m".to_string()], &ctx)
            .unwrap();
        assert!(effects.iter().any(|e| matches!(e, Effect::ShowHud { message } if message.contains("30m"))));
        assert_eq!(stats.starts.load(Ordering::SeqCst), 2);
        assert_eq!(stats.stops.load(Ordering::SeqCst), 1);
        assert_eq!(
            *stats.last_duration.lock().unwrap(),
            Some(Some(Duration::from_secs(30 * 60)))
        );

        // `caf` with no args toggles OFF
        let effects = plugin.execute(CMD_TOGGLE, &[], &ctx).unwrap();
        assert!(effects.contains(&Effect::hud("Sleep restored")));
        assert_eq!(stats.stops.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn settings_persist_and_on_disabled_releases_assertion() {
        let stats = Arc::new(MockStats::default());
        let plugin = CaffeinatePlugin::with_backend(Box::new(MockBackend {
            stats: Arc::clone(&stats),
        }));
        let ctx = temp_ctx("settings");

        // Change mode to Both (-di) and default duration to 1h
        plugin.save_setting(SETTING_MODE, "Both", &ctx).unwrap();
        plugin
            .save_setting(SETTING_DEFAULT_DURATION, "1h", &ctx)
            .unwrap();

        // Toggle on from Settings
        plugin.save_setting(SETTING_ACTIVE, "true", &ctx).unwrap();
        assert_eq!(*stats.last_mode.lock().unwrap(), Some(WakeMode::Both));
        assert_eq!(
            *stats.last_duration.lock().unwrap(),
            Some(Some(Duration::from_secs(3600)))
        );

        // Disabling plugin immediately stops the active assertion
        plugin.on_disabled();
        assert_eq!(stats.stops.load(Ordering::SeqCst), 1);

        // Reloading config from disk preserves saved mode & default duration
        let reloaded = CaffeinatePlugin::load_config_from_disk(&CaffeinatePlugin::config_path(&ctx));
        assert_eq!(reloaded.mode, WakeMode::Both);
        assert_eq!(reloaded.default_duration, DefaultDuration::Hour1);
    }

    #[test]
    fn timer_view_exposes_presets_and_executes_mode_override() {
        let stats = Arc::new(MockStats::default());
        let plugin = CaffeinatePlugin::with_backend(Box::new(MockBackend {
            stats: Arc::clone(&stats),
        }));
        let ctx = temp_ctx("timer-view");

        let effects = plugin.execute(CMD_TIMER, &[], &ctx).unwrap();
        let Some(Effect::PushView {
            view: View::List(list),
        }) = effects.first()
        else {
            panic!("expected PushView(List)");
        };
        assert_eq!(list.items.len(), 6);
        assert_eq!(list.items[0].id, "forever");
        assert_eq!(list.items[2].id, "30m");

        // Run callback with System (-i) override for 1800s
        let res = plugin
            .action(CMD_TIMER, "start-system", Some("30m"), Some("System:1800"), &ctx)
            .unwrap();
        assert!(res.contains(&Effect::HideWindow));
        assert_eq!(*stats.last_mode.lock().unwrap(), Some(WakeMode::System));
        assert_eq!(
            *stats.last_duration.lock().unwrap(),
            Some(Some(Duration::from_secs(1800)))
        );

        // Opening timer view while active places Turn Off at the top
        let effects2 = plugin.execute(CMD_TIMER, &[], &ctx).unwrap();
        let Some(Effect::PushView {
            view: View::List(list2),
        }) = effects2.first()
        else {
            panic!("expected PushView(List)");
        };
        assert_eq!(list2.items[0].id, "stop");
    }
}
