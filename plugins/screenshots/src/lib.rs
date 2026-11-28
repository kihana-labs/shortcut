use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use shortcut_sdk::{
    Accessory, Action, ArgumentSpec, CommandMode, CommandSpec, DetailView, Effect, ListItem,
    ListView, MetadataItem, Plugin, PluginContext, PluginError, PluginMetadata, PluginNotice,
    PluginResult, PluginSettingsSchema, Preview, SettingField, SettingFieldKind, StatusActivity,
    View,
};

const PLUGIN_ID: &str = "screenshots";
const CMD_AREA: &str = "area";
const CMD_FULLSCREEN: &str = "fullscreen";
const CMD_RECORD: &str = "record";
const CMD_RECORD_WINDOW: &str = "record-window";
const CMD_RECENT: &str = "recent";

const SETTING_AUTO_COPY: &str = "auto_copy";
const SETTING_IMAGE_COMPRESSION: &str = "image_compression";
const SETTING_VIDEO_COMPRESSION: &str = "video_compression";
const SETTING_RECORD_LIMIT: &str = "record_limit";
const SETTING_SHOW_CLICKS: &str = "show_clicks";

/// Maximum recording duration enforced by the plugin (1 minute).
pub const MAX_RECORDING_SECS: u64 = 60;
const MAX_SAVED_CAPTURES: usize = 50;
/// Short delay so Shortcut's floating launcher card finishes hiding before capturing.
const HIDE_SETTLE_DELAY: Duration = Duration::from_millis(180);

/// Automatic compression preset for both images (`sips`) and screen recordings (`avconvert`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompressionLevel {
    /// Keep original lossless PNG / raw MOV without re-encoding.
    Off,
    /// High-quality compression: JPEG 82% for images, 720p H.264 MP4 for recordings.
    #[default]
    Balanced,
    /// Smallest shareable files: max 1600px JPEG 68% for images, 540p H.264 MP4 for recordings.
    Compact,
}

impl CompressionLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Balanced => "Balanced",
            Self::Compact => "Compact",
        }
    }

    pub fn from_setting(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "lossless" => Some(Self::Off),
            "balanced" | "medium" | "default" => Some(Self::Balanced),
            "compact" | "small" | "high" => Some(Self::Compact),
            _ => None,
        }
    }

    pub fn avconvert_preset(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Balanced => Some("Preset1280x720"),
            Self::Compact => Some("Preset960x540"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ScreenshotsConfig {
    #[serde(default = "default_true")]
    auto_copy: bool,
    #[serde(default)]
    image_compression: CompressionLevel,
    #[serde(default)]
    video_compression: CompressionLevel,
    #[serde(default = "default_record_limit")]
    record_limit_secs: u64,
    #[serde(default = "default_true")]
    show_clicks: bool,
}

fn default_true() -> bool {
    true
}

fn default_record_limit() -> u64 {
    MAX_RECORDING_SECS
}

impl Default for ScreenshotsConfig {
    fn default() -> Self {
        Self {
            auto_copy: true,
            image_compression: CompressionLevel::Balanced,
            video_compression: CompressionLevel::Balanced,
            record_limit_secs: MAX_RECORDING_SECS,
            show_clicks: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptureKind {
    Image {
        width: u32,
        height: u32,
        format: String,
    },
    Video {
        duration_secs: u64,
        format: String,
        #[serde(default)]
        thumbnail_file: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureEntry {
    pub id: String,
    pub file_name: String,
    pub captured_at_secs: u64,
    pub original_bytes: u64,
    pub final_bytes: u64,
    pub compression: CompressionLevel,
    pub kind: CaptureKind,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedStore {
    #[serde(default)]
    config: ScreenshotsConfig,
    #[serde(default)]
    entries: Vec<CaptureEntry>,
}

/// Target region passed to macOS `/usr/sbin/screencapture -v`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordTarget {
    /// Record the active display (`-D <display_index>`, 1-based).
    Display(u32),
    /// Record a specific screen rectangle (`-R x,y,width,height`) with even dimensions.
    Rect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        label: String,
    },
}

impl RecordTarget {
    fn label(&self) -> String {
        match self {
            Self::Display(1) => "Screen".to_string(),
            Self::Display(n) => format!("Display {n}"),
            Self::Rect { label, .. } => label.clone(),
        }
    }
}

enum RecordingPhase {
    Starting {
        limit_secs: u64,
        cancel_requested: bool,
        target_label: String,
    },
    Recording {
        pid: u32,
        stdin: Option<ChildStdin>,
        started_at: Instant,
        limit_secs: u64,
        stopping: bool,
        target_label: String,
    },
    Processing,
}

#[derive(Default)]
struct SharedState {
    initialized: bool,
    storage_dir: Option<PathBuf>,
    config: ScreenshotsConfig,
    entries: Vec<CaptureEntry>,
    active_recording: Option<RecordingPhase>,
    pending_notices: Vec<PluginNotice>,
}

/// Parsed user input for `rec <duration>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordInput {
    Stop,
    DurationSecs(u64),
}

/// Parses screen recording duration arguments (capped to 1..=60 seconds):
/// - `stop` / `off` / `0` → `RecordInput::Stop`
/// - `15`, `15s`, `30s`, `1m`, `60s` → `RecordInput::DurationSecs(secs)`
/// - Values above 60 seconds return `Err` with a helpful message.
pub fn parse_record_duration(raw: &str) -> Result<RecordInput, String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Err("enter seconds (e.g. 15s, 30s, 1m) or stop".into());
    }

    if matches!(trimmed.as_str(), "stop" | "off" | "end" | "cancel" | "0" | "0s") {
        return Ok(RecordInput::Stop);
    }

    let secs: u64 = if let Some(num) = trimmed
        .strip_suffix("seconds")
        .or_else(|| trimmed.strip_suffix("second"))
        .or_else(|| trimmed.strip_suffix("secs"))
        .or_else(|| trimmed.strip_suffix("sec"))
        .or_else(|| trimmed.strip_suffix('s'))
    {
        num.trim()
            .parse::<u64>()
            .map_err(|_| format!("unrecognized duration `{raw}`"))?
    } else if let Some(num) = trimmed
        .strip_suffix("minutes")
        .or_else(|| trimmed.strip_suffix("minute"))
        .or_else(|| trimmed.strip_suffix("mins"))
        .or_else(|| trimmed.strip_suffix("min"))
        .or_else(|| trimmed.strip_suffix('m'))
    {
        let mins: f64 = num
            .trim()
            .parse()
            .map_err(|_| format!("unrecognized duration `{raw}`"))?;
        if !mins.is_finite() || mins <= 0.0 {
            return Ok(RecordInput::Stop);
        }
        (mins * 60.0).round() as u64
    } else if trimmed.chars().all(|c| c.is_ascii_digit()) {
        trimmed
            .parse::<u64>()
            .map_err(|_| format!("unrecognized duration `{raw}`"))?
    } else {
        return Err(format!(
            "unrecognized duration `{raw}` — try 15s, 30s, 60s, 1m, or stop"
        ));
    };

    if secs == 0 {
        return Ok(RecordInput::Stop);
    }
    if secs > MAX_RECORDING_SECS {
        return Err(format!(
            "recordings are limited to {MAX_RECORDING_SECS}s (1 minute max)"
        ));
    }
    Ok(RecordInput::DurationSecs(secs))
}

/// Curated native plugin for macOS screenshots & <=60s screen recordings with automatic
/// compression and seamless pasteboard integration with the Clipboard plugin.
pub struct ScreenshotsPlugin {
    state: Arc<Mutex<SharedState>>,
}

impl Default for ScreenshotsPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl ScreenshotsPlugin {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(SharedState::default())),
        }
    }

    fn storage_dir(ctx: &PluginContext) -> PathBuf {
        ctx.config_dir.join("screenshots")
    }

    fn store_path(storage_dir: &Path) -> PathBuf {
        storage_dir.join("history.json")
    }

    fn capture_path(storage_dir: &Path, file_name: &str) -> PathBuf {
        storage_dir.join(file_name)
    }

    fn load_store_from_disk(storage_dir: &Path) -> PersistedStore {
        let Ok(raw) = std::fs::read_to_string(Self::store_path(storage_dir)) else {
            return PersistedStore::default();
        };
        let mut store: PersistedStore = serde_json::from_str(&raw).unwrap_or_default();
        store.config.record_limit_secs = store.config.record_limit_secs.clamp(5, MAX_RECORDING_SECS);
        store
            .entries
            .retain(|entry| Self::capture_path(storage_dir, &entry.file_name).is_file());
        store
            .entries
            .sort_by_key(|a| std::cmp::Reverse(a.captured_at_secs));
        store
    }

    fn persist_locked(state: &SharedState) -> PluginResult<()> {
        let Some(storage_dir) = state.storage_dir.as_deref() else {
            return Ok(());
        };
        std::fs::create_dir_all(storage_dir).map_err(|err| {
            PluginError::Runtime(format!("failed to create screenshots dir: {err}"))
        })?;
        let payload = PersistedStore {
            config: state.config.clone(),
            entries: state.entries.clone(),
        };
        let json = serde_json::to_string_pretty(&payload).map_err(|err| {
            PluginError::Runtime(format!("failed to serialize screenshots history: {err}"))
        })?;
        std::fs::write(Self::store_path(storage_dir), json).map_err(|err| {
            PluginError::Runtime(format!("failed to write screenshots history: {err}"))
        })
    }

    fn ensure_initialized(&self, ctx: &PluginContext) -> PathBuf {
        let storage_dir = Self::storage_dir(ctx);
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.initialized {
            let store = Self::load_store_from_disk(&storage_dir);
            guard.config = store.config;
            guard.entries = store.entries;
            guard.storage_dir = Some(storage_dir.clone());
            guard.initialized = true;
        }
        storage_dir
    }

    fn remove_entry_files(storage_dir: &Path, entry: &CaptureEntry) {
        let _ = std::fs::remove_file(Self::capture_path(storage_dir, &entry.file_name));
        if let CaptureKind::Video {
            thumbnail_file: Some(thumb),
            ..
        } = &entry.kind
        {
            let _ = std::fs::remove_file(Self::capture_path(storage_dir, thumb));
        }
    }

    fn push_notice(state: &Arc<Mutex<SharedState>>, notice: PluginNotice) {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending_notices.push(notice);
    }

    fn record_entry(state: &Arc<Mutex<SharedState>>, entry: CaptureEntry) {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.insert(0, entry);
        let storage_dir = guard.storage_dir.clone();
        while guard.entries.len() > MAX_SAVED_CAPTURES {
            if let Some(old) = guard.entries.pop()
                && let Some(dir) = storage_dir.as_deref()
            {
                Self::remove_entry_files(dir, &old);
            }
        }
        let _ = Self::persist_locked(&guard);
    }

    fn spawn_image_capture(&self, interactive: bool, ctx: &PluginContext) -> PluginResult<()> {
        if !cfg!(target_os = "macos") {
            return Err(PluginError::Unsupported(
                "Screenshots require macOS (/usr/sbin/screencapture)".into(),
            ));
        }
        // Interactive `screencapture -i` runs via Apple's system UI and does not require the
        // parent app to hold Screen Recording permission; non-interactive fullscreen capture does.
        #[cfg(target_os = "macos")]
        if !interactive {
            macos_capture::ensure_screen_recording_permission()?;
        }

        let storage_dir = self.ensure_initialized(ctx);
        let config = {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.config.clone()
        };
        let state = Arc::clone(&self.state);

        let _ = std::thread::Builder::new()
            .name("shortcut-screenshot-capture".into())
            .spawn(move || {
                std::thread::sleep(HIDE_SETTLE_DELAY);
                let _ = std::fs::create_dir_all(&storage_dir);

                let ts = now_unix_secs();
                let id = format!("shot-{ts}-{}", unique_suffix());
                let raw_path = storage_dir.join(format!("{id}.raw.png"));

                let mut cmd = Command::new("/usr/sbin/screencapture");
                if interactive {
                    cmd.arg("-i");
                }
                cmd.arg("-x")
                    .arg("-t")
                    .arg("png")
                    .arg(&raw_path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped());

                let Ok(output) = cmd.output() else {
                    let _ = std::fs::remove_file(&raw_path);
                    Self::push_notice(
                        &state,
                        PluginNotice::error("Failed to run macOS screencapture", false),
                    );
                    return;
                };
                if !output.status.success() || !raw_path.is_file() {
                    let _ = std::fs::remove_file(&raw_path);
                    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                    if !stderr.is_empty() {
                        Self::push_notice(&state, PluginNotice::error(stderr, false));
                    }
                    return;
                }

                let original_bytes = std::fs::metadata(&raw_path).map(|m| m.len()).unwrap_or(0);
                if original_bytes == 0 {
                    let _ = std::fs::remove_file(&raw_path);
                    return;
                }

                let (final_file_name, format_label) = compress_image(
                    &raw_path,
                    &storage_dir,
                    &id,
                    config.image_compression,
                );
                let final_path = storage_dir.join(&final_file_name);
                let final_bytes = std::fs::metadata(&final_path)
                    .map(|m| m.len())
                    .unwrap_or(original_bytes);
                let (width, height) = read_image_dimensions(&final_path);

                if config.auto_copy {
                    #[cfg(target_os = "macos")]
                    macos_pasteboard::copy_image_file(&final_path, format_label == "JPEG");
                }

                Self::record_entry(
                    &state,
                    CaptureEntry {
                        id,
                        file_name: final_file_name,
                        captured_at_secs: ts,
                        original_bytes,
                        final_bytes,
                        compression: config.image_compression,
                        kind: CaptureKind::Image {
                            width,
                            height,
                            format: format_label.to_string(),
                        },
                    },
                );

                let copy_suffix = if config.auto_copy { " · Copied" } else { "" };
                let size_text = if let Some(pct) = savings_percent(original_bytes, final_bytes) {
                    format!("{}, -{pct}%", format_bytes(final_bytes))
                } else {
                    format_bytes(final_bytes)
                };
                Self::push_notice(
                    &state,
                    PluginNotice::info(format!("Screenshot saved ({size_text}){copy_suffix}"), false),
                );
            });

        Ok(())
    }

    fn start_recording(
        &self,
        duration_secs: u64,
        target: RecordTarget,
        ctx: &PluginContext,
    ) -> PluginResult<String> {
        if !cfg!(target_os = "macos") {
            return Err(PluginError::Unsupported(
                "Screen recording requires macOS (/usr/sbin/screencapture)".into(),
            ));
        }
        #[cfg(target_os = "macos")]
        macos_capture::ensure_screen_recording_permission()?;

        let storage_dir = self.ensure_initialized(ctx);
        let limit_secs = duration_secs.clamp(1, MAX_RECORDING_SECS);
        let target_label = target.label();
        let config = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.active_recording.is_some() {
                return Err(PluginError::Runtime(
                    "A screen recording is already in progress — run `rec` to stop it".into(),
                ));
            }
            // Mark recording active synchronously so menu bar & launcher update with zero race.
            guard.active_recording = Some(RecordingPhase::Starting {
                limit_secs,
                cancel_requested: false,
                target_label: target_label.clone(),
            });
            guard.config.clone()
        };

        let state = Arc::clone(&self.state);
        let thread_target_label = target_label.clone();
        let _ = std::thread::Builder::new()
            .name("shortcut-screen-record".into())
            .spawn(move || {
                std::thread::sleep(HIDE_SETTLE_DELAY);

                // Abort cleanly if the user cancelled during the hide settle window.
                {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    if matches!(
                        guard.active_recording,
                        Some(RecordingPhase::Starting {
                            cancel_requested: true,
                            ..
                        }) | None
                    ) {
                        guard.active_recording = None;
                        guard
                            .pending_notices
                            .push(PluginNotice::info("Recording cancelled", true));
                        return;
                    }
                }

                let _ = std::fs::create_dir_all(&storage_dir);

                let ts = now_unix_secs();
                let id = format!("rec-{ts}-{}", unique_suffix());
                let raw_path = storage_dir.join(format!("{id}.raw.mov"));

                let args = build_record_args(&target, limit_secs, config.show_clicks, &raw_path);
                let mut cmd = Command::new("/usr/sbin/screencapture");
                cmd.args(&args)
                    // Keep stdin piped and open: `screencapture -v` monitors stdin for
                    // "type any character (or ctrl-c) to stop" and exits immediately on EOF.
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped());

                let mut child = match cmd.spawn() {
                    Ok(child) => child,
                    Err(err) => {
                        let _ = std::fs::remove_file(&raw_path);
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        guard.active_recording = None;
                        guard.pending_notices.push(PluginNotice::error(
                            format!("Failed to start recording: {err}"),
                            true,
                        ));
                        return;
                    }
                };

                let child_stdin = child.stdin.take();
                let mut child_stderr = child.stderr.take();
                let started_at = Instant::now();
                {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.active_recording = Some(RecordingPhase::Recording {
                        pid: child.id(),
                        stdin: child_stdin,
                        started_at,
                        limit_secs,
                        stopping: false,
                        target_label: thread_target_label.clone(),
                    });
                }

                let status = child.wait();
                let elapsed_secs = started_at.elapsed().as_secs().clamp(1, limit_secs);

                let mut stderr_text = String::new();
                if let Some(mut err_pipe) = child_stderr.take() {
                    let _ = err_pipe.read_to_string(&mut stderr_text);
                }
                let stderr_trimmed = stderr_text.trim().to_string();

                let original_bytes = std::fs::metadata(&raw_path).map(|m| m.len()).unwrap_or(0);
                if !raw_path.is_file() || original_bytes == 0 {
                    let _ = std::fs::remove_file(&raw_path);
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.active_recording = None;
                    let exit_failed = status.map(|s| !s.success()).unwrap_or(true);
                    if !stderr_trimmed.is_empty() {
                        guard
                            .pending_notices
                            .push(PluginNotice::error(stderr_trimmed, true));
                    } else if exit_failed {
                        guard.pending_notices.push(PluginNotice::error(
                            "Screen recording failed — check Screen Recording permission",
                            true,
                        ));
                    } else {
                        guard
                            .pending_notices
                            .push(PluginNotice::info("Recording cancelled", true));
                    }
                    return;
                }

                // Transition to Processing so the menu bar shows "Saving…" while avconvert runs.
                {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.active_recording = Some(RecordingPhase::Processing);
                }

                let (final_file_name, format_label) = compress_video(
                    &raw_path,
                    &storage_dir,
                    &id,
                    config.video_compression,
                );
                let final_path = storage_dir.join(&final_file_name);
                let final_bytes = std::fs::metadata(&final_path)
                    .map(|m| m.len())
                    .unwrap_or(original_bytes);
                let thumbnail_file = generate_video_thumbnail(&final_path, &storage_dir, &id);

                if config.auto_copy {
                    #[cfg(target_os = "macos")]
                    macos_pasteboard::copy_file_url(&final_path);
                }

                Self::record_entry(
                    &state,
                    CaptureEntry {
                        id,
                        file_name: final_file_name,
                        captured_at_secs: ts,
                        original_bytes,
                        final_bytes,
                        compression: config.video_compression,
                        kind: CaptureKind::Video {
                            duration_secs: elapsed_secs,
                            format: format_label.to_string(),
                            thumbnail_file,
                        },
                    },
                );

                let copy_suffix = if config.auto_copy { " · Copied" } else { "" };
                let size_summary = if let Some(pct) = savings_percent(original_bytes, final_bytes) {
                    format!("{}, -{pct}%", format_bytes(final_bytes))
                } else {
                    format_bytes(final_bytes)
                };

                {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.active_recording = None;
                    guard.pending_notices.push(PluginNotice::info(
                        format!(
                            "Recording saved ({elapsed_secs}s · {size_summary}){copy_suffix}"
                        ),
                        true,
                    ));
                }
            });

        Ok(format!(
            "Recording {target_label} (up to {limit_secs}s · click ● in menu bar to stop)"
        ))
    }

    fn stop_active_recording(&self) -> bool {
        let stop_info = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match guard.active_recording.as_mut() {
                Some(RecordingPhase::Starting {
                    cancel_requested, ..
                }) => {
                    *cancel_requested = true;
                    return true;
                }
                Some(RecordingPhase::Recording {
                    pid,
                    stdin,
                    stopping,
                    ..
                }) => {
                    *stopping = true;
                    Some((*pid, stdin.take()))
                }
                Some(RecordingPhase::Processing) => return true,
                None => None,
            }
        };

        let Some((pid, mut stdin)) = stop_info else {
            return false;
        };

        // macOS `screencapture -v` stops cleanly on stdin input or SIGINT, flushing the movie
        // header cleanly before exiting.
        if let Some(ref mut pipe) = stdin {
            let _ = pipe.write_all(b"\n");
            let _ = pipe.flush();
        }
        drop(stdin);

        let _ = Command::new("/bin/kill")
            .args(["-INT", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        true
    }

    fn build_recent_view(&self, ctx: &PluginContext) -> View {
        let storage_dir = self.ensure_initialized(ctx);
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let now = now_unix_secs();

        let items: Vec<ListItem> = guard
            .entries
            .iter()
            .map(|entry| build_capture_list_item(entry, &storage_dir, now))
            .collect();

        let title = if items.is_empty() {
            "Recent Captures".to_string()
        } else {
            format!("Recent Captures · {}", items.len())
        };

        View::List(
            ListView::new(title, items)
                .search_placeholder("Search screenshots & recordings…")
                .empty_state(
                    "No captures yet",
                    "Run `ss` for a screenshot or `rec` for a screen recording (up to 60s).",
                ),
        )
    }

    fn build_detail_view(&self, item_id: &str, ctx: &PluginContext) -> PluginResult<View> {
        let storage_dir = self.ensure_initialized(ctx);
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard
            .entries
            .iter()
            .find(|e| e.id == item_id)
            .ok_or_else(|| PluginError::NotFound(format!("capture `{item_id}`")))?;

        let full_path = Self::capture_path(&storage_dir, &entry.file_name);
        let path_str = full_path.to_string_lossy().to_string();
        let age = format_relative_time(now_unix_secs().saturating_sub(entry.captured_at_secs));
        let size_summary = format_size_savings(entry.original_bytes, entry.final_bytes);

        let view = match &entry.kind {
            CaptureKind::Image {
                width,
                height,
                format,
            } => {
                let dims = if *width > 0 && *height > 0 {
                    format!("{width} × {height} px")
                } else {
                    "Unknown".to_string()
                };
                DetailView::new(format!("Screenshot · {dims}"), String::new())
                    .image(path_str.clone())
                    .metadata(vec![
                        MetadataItem::new("Format", format.clone()),
                        MetadataItem::new("Dimensions", dims),
                        MetadataItem::new("Size", size_summary),
                        MetadataItem::new("Compression", entry.compression.label()),
                        MetadataItem::new("Captured", age),
                    ])
                    .actions(vec![
                        Action::direct(
                            "copy-image",
                            "Copy to Clipboard",
                            vec![
                                Effect::copy_image(path_str.clone()),
                                Effect::HideWindow,
                                Effect::hud("Copied screenshot to clipboard"),
                            ],
                        ),
                        Action::direct(
                            "open-capture",
                            "Open in Preview",
                            vec![Effect::open_path(path_str), Effect::HideWindow],
                        )
                        .shortcut("⌘O"),
                        Action::callback(
                            "delete-detail",
                            "Delete Capture",
                            CMD_RECENT,
                            Some(entry.id.clone()),
                            None,
                        )
                        .destructive(),
                    ])
            }
            CaptureKind::Video {
                duration_secs,
                format,
                thumbnail_file,
            } => {
                let mut detail = DetailView::new(
                    format!("Recording · {duration_secs}s"),
                    if thumbnail_file.is_some() {
                        String::new()
                    } else {
                        format!("Saved at {path_str}")
                    },
                );
                if let Some(thumb) = thumbnail_file {
                    let thumb_path = Self::capture_path(&storage_dir, thumb);
                    if thumb_path.is_file() {
                        detail = detail.image(thumb_path.to_string_lossy().to_string());
                    }
                }
                detail
                    .metadata(vec![
                        MetadataItem::new("Format", format.clone()),
                        MetadataItem::new("Duration", format!("{duration_secs}s")),
                        MetadataItem::new("Size", size_summary),
                        MetadataItem::new("Compression", entry.compression.label()),
                        MetadataItem::new("Captured", age),
                    ])
                    .actions(vec![
                        Action::direct(
                            "open-capture",
                            "Open Recording",
                            vec![Effect::open_path(path_str), Effect::HideWindow],
                        ),
                        Action::callback(
                            "copy-file",
                            "Copy File to Clipboard",
                            CMD_RECENT,
                            Some(entry.id.clone()),
                            None,
                        )
                        .shortcut("⌘C"),
                        Action::callback(
                            "delete-detail",
                            "Delete Capture",
                            CMD_RECENT,
                            Some(entry.id.clone()),
                            None,
                        )
                        .destructive(),
                    ])
            }
        };

        Ok(View::Detail(view))
    }
}

impl Drop for ScreenshotsPlugin {
    fn drop(&mut self) {
        self.stop_active_recording();
    }
}

impl Plugin for ScreenshotsPlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            id: PLUGIN_ID.into(),
            name: "Screenshots".into(),
            description:
                "Capture screenshots & <=60s recordings with auto-compression and clipboard sync"
                    .into(),
            version: "0.1.0".into(),
            author: Some("shortcut".into()),
        }
    }

    fn commands(&self, ctx: &PluginContext) -> Vec<CommandSpec> {
        self.ensure_initialized(ctx);
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let img_comp = guard.config.image_compression.label();
        let vid_comp = guard.config.video_compression.label();
        let rec_limit = guard.config.record_limit_secs;

        let record_subtitle = match &guard.active_recording {
            Some(RecordingPhase::Starting {
                limit_secs,
                target_label,
                ..
            }) => format!("Starting {target_label} recording (up to {limit_secs}s)…"),
            Some(RecordingPhase::Recording {
                started_at,
                limit_secs,
                stopping: false,
                target_label,
                ..
            }) => format!(
                "Recording {target_label} ({}s / {}s) · press Enter to stop & save",
                started_at.elapsed().as_secs().min(*limit_secs),
                limit_secs
            ),
            Some(RecordingPhase::Recording { stopping: true, .. })
            | Some(RecordingPhase::Processing) => {
                "Saving & compressing recording…".to_string()
            }
            None => format!("Record active display up to {rec_limit}s · Compression: {vid_comp}"),
        };

        let record_window_subtitle = if guard.active_recording.is_some() {
            record_subtitle.clone()
        } else {
            format!("Record frontmost window up to {rec_limit}s · Compression: {vid_comp}")
        };

        vec![
            CommandSpec::new(CMD_AREA, "Screenshot")
                .subtitle(format!(
                    "Capture area or window (Space switches) · Compression: {img_comp}"
                ))
                .leader("ss")
                .icon("camera")
                .keywords([
                    "screenshot",
                    "capture",
                    "snap",
                    "screen",
                    "area",
                    "window",
                    "image",
                    "ss",
                ])
                .mode(CommandMode::Action),
            CommandSpec::new(CMD_FULLSCREEN, "Screenshot Full Screen")
                .subtitle(format!(
                    "Capture entire display · Compression: {img_comp}"
                ))
                .leader("ssf")
                .icon("camera")
                .keywords(["screenshot", "fullscreen", "display", "screen", "capture"])
                .mode(CommandMode::Action),
            CommandSpec::new(CMD_RECORD, "Record Screen")
                .subtitle(record_subtitle)
                .leader("rec")
                .icon("video")
                .keywords([
                    "record",
                    "recording",
                    "video",
                    "screen",
                    "screencast",
                    "capture",
                    "mp4",
                    "rec",
                ])
                .argument(ArgumentSpec::optional("duration", "15s, 30s, 60s, stop"))
                .can_run_without_args(true)
                .mode(CommandMode::Action),
            CommandSpec::new(CMD_RECORD_WINDOW, "Record Window")
                .subtitle(record_window_subtitle)
                .leader("recw")
                .icon("video")
                .keywords([
                    "record",
                    "recording",
                    "window",
                    "video",
                    "app",
                    "screencast",
                    "mp4",
                    "recw",
                ])
                .argument(ArgumentSpec::optional("duration", "15s, 30s, 60s, stop"))
                .can_run_without_args(true)
                .mode(CommandMode::Action),
            CommandSpec::new(CMD_RECENT, "Recent Captures")
                .subtitle("Browse, preview, and copy recent screenshots & recordings")
                .leader("ssh")
                .icon("camera")
                .keywords([
                    "screenshots",
                    "recordings",
                    "captures",
                    "history",
                    "recent",
                    "ssh",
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
        self.ensure_initialized(ctx);
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let copy_note = if guard.config.auto_copy {
            "auto-copies to clipboard"
        } else {
            "saves to disk"
        };

        match command_id {
            CMD_AREA => Some(
                Preview::new(
                    "Screenshot · Interactive",
                    format!(
                        "Compression: {} · {copy_note}",
                        guard.config.image_compression.label()
                    ),
                    true,
                )
                .hint("Enter to capture"),
            ),
            CMD_FULLSCREEN => Some(
                Preview::new(
                    "Screenshot · Full Screen",
                    format!(
                        "Compression: {} · {copy_note}",
                        guard.config.image_compression.label()
                    ),
                    true,
                )
                .hint("Enter to capture"),
            ),
            CMD_RECORD | CMD_RECORD_WINDOW => {
                let raw = args.first().map(|s| s.trim()).unwrap_or("");
                let mode_title = if command_id == CMD_RECORD_WINDOW {
                    "Record Window"
                } else {
                    "Record Screen"
                };

                if raw.is_empty() {
                    if let Some(active) = &guard.active_recording {
                        return Some(match active {
                            RecordingPhase::Starting { limit_secs, .. } => Preview::new(
                                format!("Starting recording · up to {limit_secs}s"),
                                "Cancel before capture begins",
                                true,
                            )
                            .hint("Enter to cancel"),
                            RecordingPhase::Recording {
                                started_at,
                                limit_secs,
                                stopping: false,
                                target_label,
                                ..
                            } => Preview::new(
                                format!(
                                    "Recording {target_label} · {} / {}",
                                    format_mm_ss(started_at.elapsed().as_secs().min(*limit_secs)),
                                    format_mm_ss(*limit_secs),
                                ),
                                "Stop now and save compressed MP4",
                                true,
                            )
                            .hint("Enter to stop"),
                            RecordingPhase::Recording { stopping: true, .. }
                            | RecordingPhase::Processing => Preview::new(
                                "Saving Recording…",
                                "Compressing with Apple avconvert",
                                true,
                            )
                            .hint("Working"),
                        });
                    }
                    return Some(
                        Preview::new(
                            format!("{mode_title} · up to {}s", guard.config.record_limit_secs),
                            format!(
                                "Compression: {} · {copy_note}",
                                guard.config.video_compression.label()
                            ),
                            true,
                        )
                        .hint("Enter to record · Tab for seconds"),
                    );
                }

                match parse_record_duration(raw) {
                    Ok(RecordInput::Stop) => Some(
                        Preview::new(
                            format!("{mode_title} · Stop"),
                            if guard.active_recording.is_some() {
                                "Finalize active recording and compress"
                            } else {
                                "No recording currently active"
                            },
                            true,
                        )
                        .hint("Enter to stop"),
                    ),
                    Ok(RecordInput::DurationSecs(secs)) => Some(
                        Preview::new(
                            format!("{mode_title} · {secs}s"),
                            format!(
                                "Compression: {} · {copy_note}",
                                guard.config.video_compression.label()
                            ),
                            true,
                        )
                        .hint("Enter to start"),
                    ),
                    Err(msg) => Some(Preview::new(mode_title, msg, false).hint("Max 60s")),
                }
            }
            _ => None,
        }
    }

    fn execute(
        &self,
        command_id: &str,
        args: &[String],
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        match command_id {
            CMD_AREA => {
                self.spawn_image_capture(true, ctx)?;
                Ok(vec![Effect::HideWindow])
            }
            CMD_FULLSCREEN => {
                self.spawn_image_capture(false, ctx)?;
                Ok(vec![Effect::HideWindow])
            }
            CMD_RECORD | CMD_RECORD_WINDOW => {
                self.ensure_initialized(ctx);
                let raw = args.first().map(|s| s.trim()).unwrap_or("");
                let (default_limit, is_recording) = {
                    let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    (
                        guard.config.record_limit_secs,
                        guard.active_recording.is_some(),
                    )
                };

                let resolve_target = || -> PluginResult<RecordTarget> {
                    if command_id == CMD_RECORD_WINDOW {
                        #[cfg(target_os = "macos")]
                        {
                            macos_capture::frontmost_window_rect().ok_or_else(|| {
                                PluginError::Runtime(
                                    "No visible application window found to record".into(),
                                )
                            })
                        }
                        #[cfg(not(target_os = "macos"))]
                        {
                            Err(PluginError::Unsupported(
                                "Window recording requires macOS".into(),
                            ))
                        }
                    } else {
                        #[cfg(target_os = "macos")]
                        let display = macos_capture::active_display_index();
                        #[cfg(not(target_os = "macos"))]
                        let display = 1;
                        Ok(RecordTarget::Display(display))
                    }
                };

                if raw.is_empty() {
                    if is_recording {
                        self.stop_active_recording();
                        return Ok(vec![
                            Effect::ReloadCommands,
                            Effect::HideWindow,
                            Effect::hud("Stopping & saving recording…"),
                        ]);
                    }
                    let target = resolve_target()?;
                    let msg = self.start_recording(default_limit, target, ctx)?;
                    return Ok(vec![
                        Effect::ReloadCommands,
                        Effect::HideWindow,
                        Effect::hud(msg),
                    ]);
                }

                match parse_record_duration(raw).map_err(PluginError::InvalidInput)? {
                    RecordInput::Stop => {
                        let stopped = self.stop_active_recording();
                        let hud = if stopped {
                            "Stopping & saving recording…"
                        } else {
                            "No active recording"
                        };
                        Ok(vec![
                            Effect::ReloadCommands,
                            Effect::HideWindow,
                            Effect::hud(hud),
                        ])
                    }
                    RecordInput::DurationSecs(secs) => {
                        let target = resolve_target()?;
                        let msg = self.start_recording(secs, target, ctx)?;
                        Ok(vec![
                            Effect::ReloadCommands,
                            Effect::HideWindow,
                            Effect::hud(msg),
                        ])
                    }
                }
            }
            CMD_RECENT => Ok(vec![Effect::push_view(self.build_recent_view(ctx))]),
            _ => Err(PluginError::NotFound(format!("command `{command_id}`"))),
        }
    }

    fn action(
        &self,
        command_id: &str,
        action_id: &str,
        item_id: Option<&str>,
        _payload: Option<&str>,
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        if command_id != CMD_RECENT {
            return Err(PluginError::Unsupported(format!(
                "action `{action_id}` on `{command_id}`"
            )));
        }

        let storage_dir = self.ensure_initialized(ctx);
        let id = item_id.ok_or_else(|| PluginError::InvalidInput("missing capture id".into()))?;

        match action_id {
            "preview" => Ok(vec![Effect::push_view(self.build_detail_view(id, ctx)?)]),
            "copy-file" => {
                let path = {
                    let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let entry = guard
                        .entries
                        .iter()
                        .find(|e| e.id == id)
                        .ok_or_else(|| PluginError::NotFound(format!("capture `{id}`")))?;
                    Self::capture_path(&storage_dir, &entry.file_name)
                };
                #[cfg(target_os = "macos")]
                macos_pasteboard::copy_file_url(&path);
                Ok(vec![
                    Effect::HideWindow,
                    Effect::hud("Copied recording file to clipboard"),
                ])
            }
            "delete" | "delete-detail" => {
                {
                    let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(pos) = guard.entries.iter().position(|e| e.id == id) {
                        let removed = guard.entries.remove(pos);
                        Self::remove_entry_files(&storage_dir, &removed);
                        Self::persist_locked(&guard)?;
                    }
                }
                if action_id == "delete-detail" {
                    Ok(vec![
                        Effect::PopView,
                        Effect::replace_view(self.build_recent_view(ctx)),
                        Effect::hud("Deleted capture"),
                    ])
                } else {
                    Ok(vec![
                        Effect::replace_view(self.build_recent_view(ctx)),
                        Effect::hud("Deleted capture"),
                    ])
                }
            }
            _ => Err(PluginError::NotFound(format!("action `{action_id}`"))),
        }
    }

    fn settings_schema(&self, ctx: &PluginContext) -> Option<PluginSettingsSchema> {
        self.ensure_initialized(ctx);
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let saved = guard.entries.len();

        Some(PluginSettingsSchema {
            fields: vec![
                SettingField {
                    key: SETTING_AUTO_COPY.into(),
                    label: "Auto-Copy to Clipboard".into(),
                    description: Some(format!(
                        "Copy captures straight to macOS clipboard & Clipboard History ({saved} saved)"
                    )),
                    value: if guard.config.auto_copy {
                        "true"
                    } else {
                        "false"
                    }
                    .into(),
                    kind: SettingFieldKind::Toggle,
                },
                SettingField {
                    key: SETTING_IMAGE_COMPRESSION.into(),
                    label: "Image Compression".into(),
                    description: Some(
                        "Off (lossless PNG), Balanced (JPEG 82%), or Compact (max 1600px JPEG 68%)"
                            .into(),
                    ),
                    value: guard.config.image_compression.label().into(),
                    kind: SettingFieldKind::Select {
                        options: vec!["Off".into(), "Balanced".into(), "Compact".into()],
                    },
                },
                SettingField {
                    key: SETTING_VIDEO_COMPRESSION.into(),
                    label: "Video Compression".into(),
                    description: Some(
                        "Off (raw MOV), Balanced (720p MP4), or Compact (540p MP4 via avconvert)"
                            .into(),
                    ),
                    value: guard.config.video_compression.label().into(),
                    kind: SettingFieldKind::Select {
                        options: vec!["Off".into(), "Balanced".into(), "Compact".into()],
                    },
                },
                SettingField {
                    key: SETTING_RECORD_LIMIT.into(),
                    label: "Default Recording Limit".into(),
                    description: Some(
                        "Default maximum duration when running `rec` (hard cap: 60s)".into(),
                    ),
                    value: format!("{}s", guard.config.record_limit_secs),
                    kind: SettingFieldKind::Select {
                        options: vec!["15s".into(), "30s".into(), "60s".into()],
                    },
                },
                SettingField {
                    key: SETTING_SHOW_CLICKS.into(),
                    label: "Highlight Mouse Clicks".into(),
                    description: Some("Show click rings during screen recordings".into()),
                    value: if guard.config.show_clicks {
                        "true"
                    } else {
                        "false"
                    }
                    .into(),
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
        self.ensure_initialized(ctx);
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match key {
            SETTING_AUTO_COPY => {
                guard.config.auto_copy = value == "true";
                Self::persist_locked(&guard)?;
                Ok(vec![Effect::hud(if guard.config.auto_copy {
                    "Auto-copy to clipboard enabled"
                } else {
                    "Auto-copy to clipboard disabled"
                })])
            }
            SETTING_IMAGE_COMPRESSION => {
                let level = CompressionLevel::from_setting(value).ok_or_else(|| {
                    PluginError::InvalidInput(format!("unknown compression level `{value}`"))
                })?;
                guard.config.image_compression = level;
                Self::persist_locked(&guard)?;
                Ok(vec![
                    Effect::ReloadCommands,
                    Effect::hud(format!("Image compression set to {}", level.label())),
                ])
            }
            SETTING_VIDEO_COMPRESSION => {
                let level = CompressionLevel::from_setting(value).ok_or_else(|| {
                    PluginError::InvalidInput(format!("unknown compression level `{value}`"))
                })?;
                guard.config.video_compression = level;
                Self::persist_locked(&guard)?;
                Ok(vec![
                    Effect::ReloadCommands,
                    Effect::hud(format!("Video compression set to {}", level.label())),
                ])
            }
            SETTING_RECORD_LIMIT => {
                let secs = match parse_record_duration(value).map_err(PluginError::InvalidInput)? {
                    RecordInput::DurationSecs(s) => s,
                    RecordInput::Stop => 15,
                };
                guard.config.record_limit_secs = secs.clamp(5, MAX_RECORDING_SECS);
                Self::persist_locked(&guard)?;
                Ok(vec![
                    Effect::ReloadCommands,
                    Effect::hud(format!(
                        "Default recording limit set to {}s",
                        guard.config.record_limit_secs
                    )),
                ])
            }
            SETTING_SHOW_CLICKS => {
                guard.config.show_clicks = value == "true";
                Self::persist_locked(&guard)?;
                Ok(vec![Effect::hud(if guard.config.show_clicks {
                    "Click highlights enabled"
                } else {
                    "Click highlights disabled"
                })])
            }
            _ => Err(PluginError::NotFound(format!("setting `{key}`"))),
        }
    }

    fn on_disabled(&self) {
        self.stop_active_recording();
    }

    fn status_activity(&self) -> Option<StatusActivity> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match guard.active_recording.as_ref()? {
            RecordingPhase::Starting { target_label, .. } => Some(StatusActivity {
                badge: "● 0:00".into(),
                action_label: format!("Cancel {target_label} Recording"),
                action_command_id: CMD_RECORD.into(),
                action_args: vec!["stop".into()],
            }),
            RecordingPhase::Recording {
                started_at,
                limit_secs,
                stopping: false,
                target_label,
                ..
            } => {
                let elapsed = started_at.elapsed().as_secs().min(*limit_secs);
                let timer = format_mm_ss(elapsed);
                Some(StatusActivity {
                    badge: format!("● {timer}"),
                    action_label: format!("Stop {target_label} Recording ({timer})"),
                    action_command_id: CMD_RECORD.into(),
                    action_args: vec!["stop".into()],
                })
            }
            RecordingPhase::Recording { stopping: true, .. } | RecordingPhase::Processing => {
                Some(StatusActivity {
                    badge: "Saving…".into(),
                    action_label: "Saving Recording…".into(),
                    action_command_id: CMD_RECORD.into(),
                    action_args: vec!["stop".into()],
                })
            }
        }
    }

    fn take_notices(&self) -> Vec<PluginNotice> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut guard.pending_notices)
    }
}

fn build_capture_list_item(entry: &CaptureEntry, storage_dir: &Path, now_secs: u64) -> ListItem {
    let full_path = ScreenshotsPlugin::capture_path(storage_dir, &entry.file_name);
    let path_str = full_path.to_string_lossy().to_string();
    let age = format_relative_time(now_secs.saturating_sub(entry.captured_at_secs));
    let savings = savings_percent(entry.original_bytes, entry.final_bytes);

    match &entry.kind {
        CaptureKind::Image {
            width,
            height,
            format,
        } => {
            let title = if *width > 0 && *height > 0 {
                format!("Screenshot · {width}×{height}")
            } else {
                "Screenshot".to_string()
            };
            let subtitle = format!("{format} · {}", format_bytes(entry.final_bytes));
            let mut item = ListItem::new(entry.id.clone(), title)
                .subtitle(subtitle)
                .thumbnail(path_str.clone())
                .keywords([
                    "screenshot".to_string(),
                    "image".to_string(),
                    format.to_ascii_lowercase(),
                    format!("{width}x{height}"),
                ]);
            if let Some(pct) = savings {
                item = item.accessory(Accessory::Tag(format!("-{pct}%")));
            }
            item.accessory(Accessory::Text(age))
                .action(Action::direct(
                    "copy-image",
                    "Copy to Clipboard",
                    vec![
                        Effect::copy_image(path_str.clone()),
                        Effect::HideWindow,
                        Effect::hud("Copied screenshot to clipboard"),
                    ],
                ))
                .action(
                    Action::callback(
                        "preview",
                        "Preview Screenshot",
                        CMD_RECENT,
                        Some(entry.id.clone()),
                        None,
                    )
                    .shortcut("⌘I"),
                )
                .action(
                    Action::direct(
                        "open-capture",
                        "Open in Preview",
                        vec![Effect::open_path(path_str), Effect::HideWindow],
                    )
                    .shortcut("⌘O"),
                )
                .action(
                    Action::callback(
                        "delete",
                        "Delete Capture",
                        CMD_RECENT,
                        Some(entry.id.clone()),
                        None,
                    )
                    .destructive(),
                )
        }
        CaptureKind::Video {
            duration_secs,
            format,
            thumbnail_file,
        } => {
            let title = format!("Recording · {duration_secs}s");
            let subtitle = format!("{format} · {}", format_bytes(entry.final_bytes));
            let mut item = ListItem::new(entry.id.clone(), title)
                .subtitle(subtitle)
                .keywords([
                    "recording".to_string(),
                    "video".to_string(),
                    format.to_ascii_lowercase(),
                    format!("{duration_secs}s"),
                ]);
            if let Some(thumb) = thumbnail_file {
                let thumb_path = ScreenshotsPlugin::capture_path(storage_dir, thumb);
                if thumb_path.is_file() {
                    item = item.thumbnail(thumb_path.to_string_lossy().to_string());
                } else {
                    item = item.icon("video");
                }
            } else {
                item = item.icon("video");
            }
            if let Some(pct) = savings {
                item = item.accessory(Accessory::Tag(format!("-{pct}%")));
            }
            item.accessory(Accessory::Text(age))
                .action(Action::direct(
                    "open-capture",
                    "Open Recording",
                    vec![Effect::open_path(path_str), Effect::HideWindow],
                ))
                .action(
                    Action::callback(
                        "copy-file",
                        "Copy File to Clipboard",
                        CMD_RECENT,
                        Some(entry.id.clone()),
                        None,
                    )
                    .shortcut("⌘C"),
                )
                .action(
                    Action::callback(
                        "preview",
                        "Details",
                        CMD_RECENT,
                        Some(entry.id.clone()),
                        None,
                    )
                    .shortcut("⌘I"),
                )
                .action(
                    Action::callback(
                        "delete",
                        "Delete Capture",
                        CMD_RECENT,
                        Some(entry.id.clone()),
                        None,
                    )
                    .destructive(),
                )
        }
    }
}

/// Compresses a raw PNG screenshot using built-in macOS `sips`, falling back cleanly to the
/// original PNG if `sips` is unavailable or fails.
fn compress_image(
    raw_path: &Path,
    storage_dir: &Path,
    id: &str,
    level: CompressionLevel,
) -> (String, &'static str) {
    let fallback_name = format!("{id}.png");
    let fallback_path = storage_dir.join(&fallback_name);

    if level == CompressionLevel::Off {
        let _ = std::fs::rename(raw_path, &fallback_path);
        return (fallback_name, "PNG");
    }

    let out_name = format!("{id}.jpg");
    let out_path = storage_dir.join(&out_name);
    let (quality, max_dim) = match level {
        CompressionLevel::Balanced => ("82", None),
        CompressionLevel::Compact => ("68", Some("1600")),
        CompressionLevel::Off => unreachable!(),
    };

    let mut cmd = Command::new("/usr/bin/sips");
    if let Some(dim) = max_dim {
        cmd.args(["-Z", dim]);
    }
    cmd.args(["-s", "format", "jpeg", "-s", "formatOptions", quality])
        .arg(raw_path)
        .arg("--out")
        .arg(&out_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let ok = cmd.status().is_ok_and(|s| s.success()) && out_path.is_file();
    if ok {
        let _ = std::fs::remove_file(raw_path);
        (out_name, "JPEG")
    } else {
        let _ = std::fs::remove_file(&out_path);
        let _ = std::fs::rename(raw_path, &fallback_path);
        (fallback_name, "PNG")
    }
}

/// Builds valid macOS `/usr/sbin/screencapture` arguments for video recording.
///
/// Important: macOS `screencapture` rejects `-i` alongside `-v` (`video not valid with -i`),
/// so video recording always uses `-v -C -V <secs>` paired with either `-D <display>` or
/// `-R <x,y,width,height>` (clamped to even dimensions for H.264 compatibility).
pub fn build_record_args(
    target: &RecordTarget,
    limit_secs: u64,
    show_clicks: bool,
    output_path: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-v".to_string(),
        "-C".to_string(),
        "-V".to_string(),
        limit_secs.clamp(1, MAX_RECORDING_SECS).to_string(),
        "-x".to_string(),
    ];
    if show_clicks {
        args.push("-k".to_string());
    }
    match target {
        RecordTarget::Display(display_idx) => {
            args.push("-D".to_string());
            args.push((*display_idx).max(1).to_string());
        }
        RecordTarget::Rect {
            x,
            y,
            width,
            height,
            ..
        } => {
            let even_w = (*width).max(64) & !1;
            let even_h = (*height).max(64) & !1;
            args.push("-R".to_string());
            args.push(format!("{x},{y},{even_w},{even_h}"));
        }
    }
    args.push(output_path.to_string_lossy().to_string());
    args
}

/// Extracts a lightweight JPEG poster thumbnail from a finished recording via macOS QuickLook
/// (`/usr/bin/qlmanage`) + `/usr/bin/sips`, returning `None` gracefully if unavailable.
fn generate_video_thumbnail(video_path: &Path, storage_dir: &Path, id: &str) -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let video_file_name = video_path.file_name()?.to_str()?;
    let tmp_dir = std::env::temp_dir().join(format!("shortcut-vthumb-{id}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).ok()?;

    let ok = Command::new("/usr/bin/qlmanage")
        .args(["-t", "-s", "640", "-o"])
        .arg(&tmp_dir)
        .arg(video_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());

    let generated_png = tmp_dir.join(format!("{video_file_name}.png"));
    let result = if ok && generated_png.is_file() {
        let thumb_name = format!("{id}.thumb.jpg");
        let thumb_path = storage_dir.join(&thumb_name);
        let converted = Command::new("/usr/bin/sips")
            .args(["-s", "format", "jpeg", "-s", "formatOptions", "78"])
            .arg(&generated_png)
            .arg("--out")
            .arg(&thumb_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
            && thumb_path.is_file();
        if converted {
            Some(thumb_name)
        } else {
            let _ = std::fs::remove_file(&thumb_path);
            None
        }
    } else {
        None
    };

    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
}

fn format_mm_ss(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Compresses a raw `.mov` screen recording into a sleek H.264 `.mp4` via Apple's native
/// hardware-accelerated `/usr/bin/avconvert`, falling back cleanly to `.mov` if unavailable.
fn compress_video(
    raw_path: &Path,
    storage_dir: &Path,
    id: &str,
    level: CompressionLevel,
) -> (String, &'static str) {
    let fallback_name = format!("{id}.mov");
    let fallback_path = storage_dir.join(&fallback_name);

    let Some(preset) = level.avconvert_preset() else {
        let _ = std::fs::rename(raw_path, &fallback_path);
        return (fallback_name, "MOV");
    };

    let out_name = format!("{id}.mp4");
    let out_path = storage_dir.join(&out_name);

    let ok = Command::new("/usr/bin/avconvert")
        .arg("--source")
        .arg(raw_path)
        .arg("--output")
        .arg(&out_path)
        .arg("--preset")
        .arg(preset)
        .arg("--replace")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
        && out_path.is_file();

    if ok {
        let _ = std::fs::remove_file(raw_path);
        (out_name, "MP4")
    } else {
        let _ = std::fs::remove_file(&out_path);
        let _ = std::fs::rename(raw_path, &fallback_path);
        (fallback_name, "MOV")
    }
}

fn read_image_dimensions(path: &Path) -> (u32, u32) {
    #[cfg(target_os = "macos")]
    {
        if let Some(dims) = macos_pasteboard::image_dimensions(path) {
            return dims;
        }
    }
    let _ = path;
    (0, 0)
}

fn savings_percent(original_bytes: u64, final_bytes: u64) -> Option<u64> {
    if original_bytes == 0 || final_bytes >= original_bytes {
        return None;
    }
    let pct = ((original_bytes - final_bytes) * 100) / original_bytes;
    (pct >= 5).then_some(pct)
}

fn format_size_savings(original_bytes: u64, final_bytes: u64) -> String {
    if let Some(pct) = savings_percent(original_bytes, final_bytes) {
        format!(
            "{} (was {}, -{pct}%)",
            format_bytes(final_bytes),
            format_bytes(original_bytes)
        )
    } else {
        format_bytes(final_bytes)
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        format!("{:.1} MB", (bytes as f64) / (1024.0 * 1024.0))
    }
}

fn format_relative_time(elapsed_secs: u64) -> String {
    if elapsed_secs < 45 {
        "Just now".to_string()
    } else if elapsed_secs < 3600 {
        format!("{}m", elapsed_secs / 60)
    } else if elapsed_secs < 86_400 {
        format!("{}h", elapsed_secs / 3600)
    } else {
        format!("{}d", elapsed_secs / 86_400)
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn unique_suffix() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_millis())
        .unwrap_or(0)
}

#[cfg(target_os = "macos")]
mod macos_pasteboard {
    use std::path::Path;

    use objc2::rc::autoreleasepool;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{
        NSBitmapImageFileType, NSBitmapImageRep, NSPasteboard, NSPasteboardTypeFileURL,
        NSPasteboardTypePNG,
    };
    use objc2_foundation::{NSData, NSDictionary, NSString};

    pub fn image_dimensions(path: &Path) -> Option<(u32, u32)> {
        let bytes = std::fs::read(path).ok()?;
        autoreleasepool(|_| {
            let data = NSData::with_bytes(&bytes);
            let rep = NSBitmapImageRep::imageRepWithData(&data)?;
            Some((
                rep.pixelsWide().max(0) as u32,
                rep.pixelsHigh().max(0) as u32,
            ))
        })
    }

    /// Writes a compressed screenshot onto the macOS pasteboard:
    /// - For compressed JPEGs: writes `public.jpeg` (so Shortcut's Clipboard plugin preserves the
    ///   compact compressed bytes) AND `public.png` (so every macOS app can paste immediately).
    /// - For lossless PNGs: writes `public.png`.
    pub fn copy_image_file(path: &Path, is_jpeg: bool) {
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            pb.clearContents();
            let raw_data = NSData::with_bytes(&bytes);

            if is_jpeg {
                let jpeg_type = NSString::from_str("public.jpeg");
                pb.setData_forType(Some(&raw_data), &jpeg_type);

                // Also provide PNG representation for apps that only inspect `public.png`.
                if let Some(rep) = NSBitmapImageRep::imageRepWithData(&raw_data) {
                    let props = NSDictionary::<_, AnyObject>::new();
                    let png_data = unsafe {
                        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props)
                    };
                    if let Some(png_data) = png_data {
                        let png_type = unsafe { NSPasteboardTypePNG };
                        pb.setData_forType(Some(&png_data), png_type);
                    }
                }
            } else {
                let png_type = unsafe { NSPasteboardTypePNG };
                pb.setData_forType(Some(&raw_data), png_type);
            }
        });
    }

    /// Writes only `NSPasteboardTypeFileURL` to `NSPasteboard` so `⌘V` attaches the `.mp4`
    /// recording file cleanly in Slack, Discord, Messages, GitHub, and Finder instead of pasting
    /// a raw file path string.
    pub fn copy_file_url(path: &Path) {
        let path_str = path.to_string_lossy();
        let file_url = format!("file://{}", percent_encode_file_path(&path_str));
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            pb.clearContents();
            let url_type = unsafe { NSPasteboardTypeFileURL };
            pb.setString_forType(&NSString::from_str(&file_url), url_type);
        });
    }

    fn percent_encode_file_path(path: &str) -> String {
        let mut out = String::with_capacity(path.len());
        for byte in path.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                    out.push(byte as char);
                }
                _ => out.push_str(&format!("%{byte:02X}")),
            }
        }
        out
    }
}

#[cfg(target_os = "macos")]
mod macos_capture {
    use std::ffi::{CStr, c_char, c_void};
    use std::ptr;

    use shortcut_sdk::{PluginError, PluginResult};

    use super::RecordTarget;

    type CFTypeRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFNumberRef = *const c_void;
    type CGEventRef = *const c_void;
    type CGDirectDisplayID = u32;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT32_TYPE: isize = 3;
    const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
    const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
        fn CGGetActiveDisplayList(
            max_displays: u32,
            active_displays: *mut CGDirectDisplayID,
            display_count: *mut u32,
        ) -> i32;
        fn CGDisplayBounds(display: CGDirectDisplayID) -> CGRect;
        fn CGEventCreate(source: CFTypeRef) -> CGEventRef;
        fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
        fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> CFArrayRef;
        fn CGRectMakeWithDictionaryRepresentation(
            dict: CFDictionaryRef,
            rect: *mut CGRect,
        ) -> bool;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: CFTypeRef);
        fn CFArrayGetCount(the_array: CFArrayRef) -> isize;
        fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: isize) -> *const c_void;
        fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
        fn CFNumberGetValue(
            number: CFNumberRef,
            the_type: isize,
            value_ptr: *mut c_void,
        ) -> bool;
        fn CFStringCreateWithBytes(
            alloc: CFTypeRef,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external_representation: bool,
        ) -> CFStringRef;
        fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> bool;
    }

    /// Ensures macOS Screen Recording permission is granted, triggering the OS prompt when absent.
    pub fn ensure_screen_recording_permission() -> PluginResult<()> {
        if unsafe { CGPreflightScreenCaptureAccess() } {
            return Ok(());
        }
        unsafe {
            let _ = CGRequestScreenCaptureAccess();
        }
        Err(PluginError::Runtime(
            "Grant Screen Recording access in System Settings → Privacy & Security".into(),
        ))
    }

    /// Returns the 1-based `screencapture -D <n>` index for whichever display currently contains
    /// the mouse pointer, falling back to display 1 (main display).
    pub fn active_display_index() -> u32 {
        unsafe {
            let mut displays = [0 as CGDirectDisplayID; 16];
            let mut count: u32 = 0;
            if CGGetActiveDisplayList(displays.len() as u32, displays.as_mut_ptr(), &mut count) != 0
                || count == 0
            {
                return 1;
            }
            let event = CGEventCreate(ptr::null());
            if event.is_null() {
                return 1;
            }
            let cursor = CGEventGetLocation(event);
            CFRelease(event);

            for (idx, &display_id) in displays[..(count as usize)].iter().enumerate() {
                let bounds = CGDisplayBounds(display_id);
                let in_x =
                    cursor.x >= bounds.origin.x && cursor.x < bounds.origin.x + bounds.size.width;
                let in_y =
                    cursor.y >= bounds.origin.y && cursor.y < bounds.origin.y + bounds.size.height;
                if in_x && in_y {
                    return (idx as u32) + 1;
                }
            }
            1
        }
    }

    /// Finds the topmost visible normal-layer application window (excluding Shortcut itself)
    /// and returns its even-dimension screen rectangle for `screencapture -v -R x,y,w,h`.
    pub fn frontmost_window_rect() -> Option<RecordTarget> {
        unsafe {
            let list = CGWindowListCopyWindowInfo(
                K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
                0,
            );
            if list.is_null() {
                return None;
            }

            let key_layer = cf_string("kCGWindowLayer");
            let key_pid = cf_string("kCGWindowOwnerPID");
            let key_owner = cf_string("kCGWindowOwnerName");
            let key_bounds = cf_string("kCGWindowBounds");
            let self_pid = std::process::id() as i32;

            let mut found = None;
            let count = CFArrayGetCount(list);
            for i in 0..count {
                let dict = CFArrayGetValueAtIndex(list, i) as CFDictionaryRef;
                if dict.is_null() {
                    continue;
                }
                if cf_dict_i32(dict, key_layer) != Some(0) {
                    continue;
                }
                if cf_dict_i32(dict, key_pid) == Some(self_pid) {
                    continue;
                }
                let bounds_dict = CFDictionaryGetValue(dict, key_bounds) as CFDictionaryRef;
                if bounds_dict.is_null() {
                    continue;
                }
                let mut rect = CGRect::default();
                if !CGRectMakeWithDictionaryRepresentation(bounds_dict, &mut rect) {
                    continue;
                }
                if rect.size.width < 120.0 || rect.size.height < 120.0 {
                    continue;
                }

                let owner = cf_dict_string(dict, key_owner)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "Window".to_string());
                let width = (rect.size.width.round() as i32).max(64) & !1;
                let height = (rect.size.height.round() as i32).max(64) & !1;
                found = Some(RecordTarget::Rect {
                    x: rect.origin.x.round() as i32,
                    y: rect.origin.y.round() as i32,
                    width,
                    height,
                    label: owner,
                });
                break;
            }

            CFRelease(key_layer);
            CFRelease(key_pid);
            CFRelease(key_owner);
            CFRelease(key_bounds);
            CFRelease(list);
            found
        }
    }

    unsafe fn cf_string(s: &str) -> CFStringRef {
        unsafe {
            CFStringCreateWithBytes(
                ptr::null(),
                s.as_ptr(),
                s.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
                false,
            )
        }
    }

    unsafe fn cf_dict_i32(dict: CFDictionaryRef, key: CFStringRef) -> Option<i32> {
        let val = unsafe { CFDictionaryGetValue(dict, key) } as CFNumberRef;
        if val.is_null() {
            return None;
        }
        let mut out: i32 = 0;
        let ok = unsafe {
            CFNumberGetValue(
                val,
                K_CF_NUMBER_SINT32_TYPE,
                (&mut out as *mut i32).cast::<c_void>(),
            )
        };
        ok.then_some(out)
    }

    unsafe fn cf_dict_string(dict: CFDictionaryRef, key: CFStringRef) -> Option<String> {
        let val = unsafe { CFDictionaryGetValue(dict, key) } as CFStringRef;
        if val.is_null() {
            return None;
        }
        let mut buf = [0 as c_char; 256];
        let ok = unsafe {
            CFStringGetCString(
                val,
                buf.as_mut_ptr(),
                buf.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            )
        };
        if !ok {
            return None;
        }
        let cstr = unsafe { CStr::from_ptr(buf.as_ptr()) };
        Some(cstr.to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_ctx(name: &str) -> PluginContext {
        let dir = std::env::temp_dir().join(format!(
            "shortcut-screenshots-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        PluginContext::new(dir, PLUGIN_ID)
    }

    #[test]
    fn parses_recording_durations_and_enforces_one_minute_cap() {
        assert_eq!(parse_record_duration("stop"), Ok(RecordInput::Stop));
        assert_eq!(parse_record_duration("off"), Ok(RecordInput::Stop));
        assert_eq!(parse_record_duration("15"), Ok(RecordInput::DurationSecs(15)));
        assert_eq!(parse_record_duration("30s"), Ok(RecordInput::DurationSecs(30)));
        assert_eq!(parse_record_duration("1m"), Ok(RecordInput::DurationSecs(60)));
        assert_eq!(parse_record_duration("60s"), Ok(RecordInput::DurationSecs(60)));
        assert!(parse_record_duration("61s").is_err());
        assert!(parse_record_duration("2m").is_err());
        assert!(parse_record_duration("abc").is_err());
    }

    #[test]
    fn computes_compression_savings_cleanly() {
        assert_eq!(savings_percent(2_000_000, 200_000), Some(90));
        assert_eq!(savings_percent(1000, 990), None);
        assert_eq!(savings_percent(1000, 1200), None);
        assert!(format_size_savings(2_000_000, 200_000).contains("-90%"));
    }

    #[test]
    fn settings_persist_and_enforce_limit() {
        let plugin = ScreenshotsPlugin::new();
        let ctx = temp_ctx("settings");

        plugin
            .save_setting(SETTING_IMAGE_COMPRESSION, "Compact", &ctx)
            .unwrap();
        plugin
            .save_setting(SETTING_VIDEO_COMPRESSION, "Off", &ctx)
            .unwrap();
        plugin
            .save_setting(SETTING_RECORD_LIMIT, "30s", &ctx)
            .unwrap();
        plugin
            .save_setting(SETTING_AUTO_COPY, "false", &ctx)
            .unwrap();

        let reloaded =
            ScreenshotsPlugin::load_store_from_disk(&ScreenshotsPlugin::storage_dir(&ctx));
        assert_eq!(reloaded.config.image_compression, CompressionLevel::Compact);
        assert_eq!(reloaded.config.video_compression, CompressionLevel::Off);
        assert_eq!(reloaded.config.record_limit_secs, 30);
        assert!(!reloaded.config.auto_copy);
    }

    #[test]
    fn recent_captures_view_supports_image_and_video_entries_and_deletion() {
        let plugin = ScreenshotsPlugin::new();
        let ctx = temp_ctx("recent");
        let dir = plugin.ensure_initialized(&ctx);
        std::fs::create_dir_all(&dir).unwrap();

        let img_path = dir.join("shot-1.jpg");
        let vid_path = dir.join("rec-1.mp4");
        std::fs::write(&img_path, b"fake-jpeg").unwrap();
        std::fs::write(&vid_path, b"fake-mp4").unwrap();

        ScreenshotsPlugin::record_entry(
            &plugin.state,
            CaptureEntry {
                id: "shot-1".into(),
                file_name: "shot-1.jpg".into(),
                captured_at_secs: 100,
                original_bytes: 2_000_000,
                final_bytes: 200_000,
                compression: CompressionLevel::Balanced,
                kind: CaptureKind::Image {
                    width: 1440,
                    height: 900,
                    format: "JPEG".into(),
                },
            },
        );
        ScreenshotsPlugin::record_entry(
            &plugin.state,
            CaptureEntry {
                id: "rec-1".into(),
                file_name: "rec-1.mp4".into(),
                captured_at_secs: 200,
                original_bytes: 20_000_000,
                final_bytes: 2_000_000,
                compression: CompressionLevel::Balanced,
                kind: CaptureKind::Video {
                    duration_secs: 12,
                    format: "MP4".into(),
                    thumbnail_file: None,
                },
            },
        );

        let effects = plugin.execute(CMD_RECENT, &[], &ctx).unwrap();
        let Some(Effect::PushView {
            view: View::List(list),
        }) = effects.first()
        else {
            panic!("expected ListView");
        };
        assert_eq!(list.items.len(), 2);
        assert_eq!(list.items[0].title, "Recording · 12s");
        assert_eq!(list.items[1].title, "Screenshot · 1440×900");
        assert_eq!(
            list.items[1].thumbnail.as_deref(),
            Some(img_path.to_string_lossy().as_ref())
        );

        // Deleting screenshot removes the file from disk
        plugin
            .action(CMD_RECENT, "delete", Some("shot-1"), None, &ctx)
            .unwrap();
        assert!(!img_path.exists());
    }

    #[test]
    fn builds_valid_screencapture_video_args_without_interactive_flag() {
        let out = Path::new("/tmp/rec-1.raw.mov");
        let display_args = build_record_args(&RecordTarget::Display(2), 30, true, out);
        assert!(!display_args.iter().any(|a| a == "-i"));
        assert!(display_args.contains(&"-v".to_string()));
        assert!(display_args.contains(&"-C".to_string()));
        assert!(display_args.contains(&"-k".to_string()));
        assert_eq!(
            display_args,
            vec!["-v", "-C", "-V", "30", "-x", "-k", "-D", "2", "/tmp/rec-1.raw.mov"]
        );

        // Odd window dimensions are clamped down to even values for H.264 encoders.
        let rect_args = build_record_args(
            &RecordTarget::Rect {
                x: 100,
                y: 80,
                width: 901,
                height: 605,
                label: "Safari".into(),
            },
            90, // clamped to MAX_RECORDING_SECS (60)
            false,
            out,
        );
        assert!(!rect_args.iter().any(|a| a == "-i"));
        assert!(!rect_args.iter().any(|a| a == "-k"));
        assert_eq!(
            rect_args,
            vec![
                "-v",
                "-C",
                "-V",
                "60",
                "-x",
                "-R",
                "100,80,900,604",
                "/tmp/rec-1.raw.mov"
            ]
        );
    }

    #[test]
    fn status_activity_reflects_recording_phases_and_drains_notices() {
        let plugin = ScreenshotsPlugin::new();
        assert!(plugin.status_activity().is_none());

        {
            let mut guard = plugin.state.lock().unwrap();
            guard.active_recording = Some(RecordingPhase::Recording {
                pid: 99999,
                stdin: None,
                started_at: Instant::now(),
                limit_secs: 30,
                stopping: false,
                target_label: "Safari".into(),
            });
            guard
                .pending_notices
                .push(PluginNotice::info("Recording saved", true));
        }

        let activity = plugin.status_activity().expect("expected active badge");
        assert!(activity.badge.starts_with("● "));
        assert!(activity.action_label.contains("Stop Safari Recording"));
        assert_eq!(activity.action_command_id, CMD_RECORD);
        assert_eq!(activity.action_args, vec!["stop"]);

        let notices = plugin.take_notices();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].message, "Recording saved");
        assert!(plugin.take_notices().is_empty());

        // Clear synthetic pid so Drop does not signal an arbitrary process.
        plugin.state.lock().unwrap().active_recording = None;
    }
}
