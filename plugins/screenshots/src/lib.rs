use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use shortcut_sdk::{
    Accessory, Action, ArgumentSpec, CommandMode, CommandSpec, DetailView, Effect, ListItem,
    ListView, MetadataItem, Plugin, PluginContext, PluginError, PluginMetadata, PluginResult,
    PluginSettingsSchema, Preview, SettingField, SettingFieldKind, View,
};

const PLUGIN_ID: &str = "screenshots";
const CMD_AREA: &str = "area";
const CMD_FULLSCREEN: &str = "fullscreen";
const CMD_RECORD: &str = "record";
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

struct ActiveRecording {
    pid: u32,
    started_at: Instant,
    limit_secs: u64,
}

#[derive(Default)]
struct SharedState {
    initialized: bool,
    storage_dir: Option<PathBuf>,
    config: ScreenshotsConfig,
    entries: Vec<CaptureEntry>,
    active_recording: Option<ActiveRecording>,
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

    fn record_entry(state: &Arc<Mutex<SharedState>>, entry: CaptureEntry) {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.insert(0, entry);
        let storage_dir = guard.storage_dir.clone();
        while guard.entries.len() > MAX_SAVED_CAPTURES {
            if let Some(old) = guard.entries.pop()
                && let Some(dir) = storage_dir.as_deref()
            {
                let _ = std::fs::remove_file(Self::capture_path(dir, &old.file_name));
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
                    .stderr(Stdio::null());

                let Ok(status) = cmd.status() else {
                    let _ = std::fs::remove_file(&raw_path);
                    return;
                };
                if !status.success() || !raw_path.is_file() {
                    let _ = std::fs::remove_file(&raw_path);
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
            });

        Ok(())
    }

    fn start_recording(&self, duration_secs: u64, ctx: &PluginContext) -> PluginResult<String> {
        if !cfg!(target_os = "macos") {
            return Err(PluginError::Unsupported(
                "Screen recording requires macOS (/usr/sbin/screencapture)".into(),
            ));
        }

        let storage_dir = self.ensure_initialized(ctx);
        let limit_secs = duration_secs.clamp(1, MAX_RECORDING_SECS);
        let config = {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.active_recording.is_some() {
                return Err(PluginError::Runtime(
                    "a screen recording is already in progress".into(),
                ));
            }
            guard.config.clone()
        };

        let state = Arc::clone(&self.state);
        let _ = std::thread::Builder::new()
            .name("shortcut-screen-record".into())
            .spawn(move || {
                std::thread::sleep(HIDE_SETTLE_DELAY);
                let _ = std::fs::create_dir_all(&storage_dir);

                let ts = now_unix_secs();
                let id = format!("rec-{ts}-{}", unique_suffix());
                let raw_path = storage_dir.join(format!("{id}.raw.mov"));

                let mut cmd = Command::new("/usr/sbin/screencapture");
                cmd.arg("-v")
                    .arg("-i")
                    .arg("-V")
                    .arg(limit_secs.to_string())
                    .arg("-x");
                if config.show_clicks {
                    cmd.arg("-k");
                }
                cmd.arg(&raw_path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());

                let Ok(mut child) = cmd.spawn() else {
                    let _ = std::fs::remove_file(&raw_path);
                    return;
                };

                let started_at = Instant::now();
                {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.active_recording = Some(ActiveRecording {
                        pid: child.id(),
                        started_at,
                        limit_secs,
                    });
                }

                let _ = child.wait();
                let elapsed_secs = started_at.elapsed().as_secs().clamp(1, limit_secs);

                {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.active_recording = None;
                }

                if !raw_path.is_file() {
                    return;
                }
                let original_bytes = std::fs::metadata(&raw_path).map(|m| m.len()).unwrap_or(0);
                if original_bytes == 0 {
                    let _ = std::fs::remove_file(&raw_path);
                    return;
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
                        },
                    },
                );
            });

        Ok(format!(
            "Select area to record (up to {limit_secs}s · run `rec` again to stop)"
        ))
    }

    fn stop_active_recording(&self) -> bool {
        let pid = {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.active_recording.as_ref().map(|r| r.pid)
        };
        let Some(pid) = pid else {
            return false;
        };
        // `screencapture -v` handles SIGINT gracefully by flushing and finalizing the movie file.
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
            } => DetailView::new(
                format!("Recording · {duration_secs}s"),
                format!("Saved at {path_str}"),
            )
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
            ]),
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

        let record_subtitle = if let Some(active) = &guard.active_recording {
            format!(
                "Recording ({}s / {}s) · press Enter to stop & compress",
                active.started_at.elapsed().as_secs(),
                active.limit_secs
            )
        } else {
            format!("Record screen up to {rec_limit}s · Compression: {vid_comp}")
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
            CMD_RECORD => {
                let raw = args.first().map(|s| s.trim()).unwrap_or("");
                if raw.is_empty() {
                    if let Some(active) = &guard.active_recording {
                        return Some(
                            Preview::new(
                                format!(
                                    "Recording · {}s / {}s",
                                    active.started_at.elapsed().as_secs(),
                                    active.limit_secs
                                ),
                                "Stop now and compress to MP4",
                                true,
                            )
                            .hint("Enter to stop"),
                        );
                    }
                    return Some(
                        Preview::new(
                            format!("Record Screen · up to {}s", guard.config.record_limit_secs),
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
                            "Record Screen · Stop",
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
                            format!("Record Screen · {secs}s"),
                            format!(
                                "Compression: {} · {copy_note}",
                                guard.config.video_compression.label()
                            ),
                            true,
                        )
                        .hint("Enter to start"),
                    ),
                    Err(msg) => Some(Preview::new("Record Screen", msg, false).hint("Max 60s")),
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
                Ok(vec![Effect::HideWindow, Effect::hud("Captured full screen")])
            }
            CMD_RECORD => {
                self.ensure_initialized(ctx);
                let raw = args.first().map(|s| s.trim()).unwrap_or("");
                let (default_limit, is_recording) = {
                    let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    (
                        guard.config.record_limit_secs,
                        guard.active_recording.is_some(),
                    )
                };

                if raw.is_empty() {
                    if is_recording {
                        self.stop_active_recording();
                        return Ok(vec![
                            Effect::ReloadCommands,
                            Effect::HideWindow,
                            Effect::hud("Stopping & compressing recording…"),
                        ]);
                    }
                    let msg = self.start_recording(default_limit, ctx)?;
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
                            "Stopping & compressing recording…"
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
                        let msg = self.start_recording(secs, ctx)?;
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
                        let _ = std::fs::remove_file(Self::capture_path(
                            &storage_dir,
                            &removed.file_name,
                        ));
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
        } => {
            let title = format!("Recording · {duration_secs}s");
            let subtitle = format!("{format} · {}", format_bytes(entry.final_bytes));
            let mut item = ListItem::new(entry.id.clone(), title)
                .subtitle(subtitle)
                .icon("video")
                .keywords([
                    "recording".to_string(),
                    "video".to_string(),
                    format.to_ascii_lowercase(),
                    format!("{duration_secs}s"),
                ]);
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
        NSPasteboardTypePNG, NSPasteboardTypeString,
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

    /// Writes a file URL + path string to `NSPasteboard` so `⌘V` pastes the `.mp4` recording
    /// directly into Slack, Discord, Messages, GitHub, or Finder.
    pub fn copy_file_url(path: &Path) {
        let path_str = path.to_string_lossy();
        let file_url = format!("file://{}", percent_encode_file_path(&path_str));
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            pb.clearContents();
            let url_type = unsafe { NSPasteboardTypeFileURL };
            let str_type = unsafe { NSPasteboardTypeString };
            pb.setString_forType(&NSString::from_str(&file_url), url_type);
            pb.setString_forType(&NSString::from_str(&path_str), str_type);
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
}
