use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use shortcut_sdk::{
    Accessory, Action, CommandMode, CommandSpec, DetailView, Effect, ListItem, ListView,
    MetadataItem, Plugin, PluginContext, PluginError, PluginMetadata, PluginResult,
    PluginSettingsSchema, SettingField, SettingFieldKind, View,
};

const PLUGIN_ID: &str = "clipboard";
const CMD_HISTORY: &str = "history";
const CMD_CLEAR: &str = "clear";

const SETTING_RECORD: &str = "record_history";
const SETTING_SAVE_IMAGES: &str = "save_images";
const SETTING_IGNORE_CONCEALED: &str = "ignore_concealed";
const SETTING_MAX_ITEMS: &str = "max_items";

/// Hard safety limits so giant clipboard payloads never stall memory or disk I/O.
const MAX_TEXT_BYTES: usize = 512 * 1024;
const MAX_IMAGE_BYTES: usize = 15 * 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ClipboardConfig {
    #[serde(default = "default_true")]
    record_history: bool,
    #[serde(default = "default_true")]
    save_images: bool,
    #[serde(default = "default_true")]
    ignore_concealed: bool,
    #[serde(default = "default_max_items")]
    max_items: usize,
}

fn default_true() -> bool {
    true
}

fn default_max_items() -> usize {
    50
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            record_history: true,
            save_images: true,
            ignore_concealed: true,
            max_items: default_max_items(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClipboardContent {
    Text {
        text: String,
    },
    Image {
        /// File name inside `<clipboard_dir>/images/`.
        file_name: String,
        width: u32,
        height: u32,
        byte_len: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardEntry {
    pub id: String,
    pub content_hash: String,
    pub copied_at_secs: u64,
    #[serde(default)]
    pub pinned: bool,
    pub content: ClipboardContent,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedStore {
    #[serde(default)]
    config: ClipboardConfig,
    #[serde(default)]
    entries: Vec<ClipboardEntry>,
}

/// Raw item captured from the OS clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapturedItem {
    Text(String),
    Image {
        bytes: Vec<u8>,
        /// File extension without leading dot (`"png"` or `"jpg"`).
        ext: &'static str,
        width: u32,
        height: u32,
    },
}

#[derive(Default)]
struct SharedState {
    initialized: bool,
    storage_dir: Option<PathBuf>,
    config: ClipboardConfig,
    entries: Vec<ClipboardEntry>,
}

/// Minimal, privacy-respecting clipboard history plugin supporting both text & images.
///
/// - Watches macOS `NSPasteboard::changeCount()` on a lightweight 400ms background loop.
/// - Respects password managers (`org.nspasteboard.ConcealedType` / `TransientType`).
/// - Renders image thumbnails directly in `cb` list rows and full previews in `DetailView` (`⌘I`).
/// - Supports pinning (`⌘P`), instant deduplication, and automatic PNG file cleanup.
pub struct ClipboardPlugin {
    state: Arc<Mutex<SharedState>>,
    watcher_started: AtomicBool,
    watcher_paused: Arc<AtomicBool>,
    watcher_shutdown: Arc<AtomicBool>,
    enable_watcher: bool,
}

impl Default for ClipboardPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardPlugin {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(SharedState::default())),
            watcher_started: AtomicBool::new(false),
            watcher_paused: Arc::new(AtomicBool::new(false)),
            watcher_shutdown: Arc::new(AtomicBool::new(false)),
            enable_watcher: cfg!(target_os = "macos"),
        }
    }

    #[cfg(test)]
    fn without_watcher() -> Self {
        Self {
            state: Arc::new(Mutex::new(SharedState::default())),
            watcher_started: AtomicBool::new(false),
            watcher_paused: Arc::new(AtomicBool::new(false)),
            watcher_shutdown: Arc::new(AtomicBool::new(false)),
            enable_watcher: false,
        }
    }

    fn storage_dir(ctx: &PluginContext) -> PathBuf {
        ctx.config_dir.join("clipboard")
    }

    fn store_path(storage_dir: &Path) -> PathBuf {
        storage_dir.join("history.json")
    }

    fn images_dir(storage_dir: &Path) -> PathBuf {
        storage_dir.join("images")
    }

    fn image_path(storage_dir: &Path, file_name: &str) -> PathBuf {
        Self::images_dir(storage_dir).join(file_name)
    }

    fn load_store_from_disk(storage_dir: &Path) -> PersistedStore {
        let Ok(raw) = std::fs::read_to_string(Self::store_path(storage_dir)) else {
            return PersistedStore::default();
        };
        let mut store: PersistedStore = serde_json::from_str(&raw).unwrap_or_default();
        // Drop any image records whose PNG file is missing on disk.
        store.entries.retain(|entry| match &entry.content {
            ClipboardContent::Text { .. } => true,
            ClipboardContent::Image { file_name, .. } => {
                Self::image_path(storage_dir, file_name).is_file()
            }
        });
        sort_entries(&mut store.entries);
        store
    }

    fn persist_locked(state: &SharedState) -> PluginResult<()> {
        let Some(storage_dir) = state.storage_dir.as_deref() else {
            return Ok(());
        };
        std::fs::create_dir_all(storage_dir)
            .map_err(|err| PluginError::Runtime(format!("failed to create clipboard dir: {err}")))?;
        let payload = PersistedStore {
            config: state.config.clone(),
            entries: state.entries.clone(),
        };
        let json = serde_json::to_string_pretty(&payload)
            .map_err(|err| PluginError::Runtime(format!("failed to serialize clipboard: {err}")))?;
        std::fs::write(Self::store_path(storage_dir), json)
            .map_err(|err| PluginError::Runtime(format!("failed to save clipboard history: {err}")))
    }

    fn ensure_initialized(&self, ctx: &PluginContext) {
        self.watcher_paused.store(false, Ordering::Relaxed);
        let storage_dir = Self::storage_dir(ctx);

        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.initialized {
                let store = Self::load_store_from_disk(&storage_dir);
                guard.config = store.config;
                guard.entries = store.entries;
                guard.storage_dir = Some(storage_dir.clone());
                guard.initialized = true;
            }
        }

        if self.enable_watcher
            && self
                .watcher_started
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            self.spawn_watcher();
        }
    }

    #[cfg(target_os = "macos")]
    fn spawn_watcher(&self) {
        let state = Arc::clone(&self.state);
        let paused = Arc::clone(&self.watcher_paused);
        let shutdown = Arc::clone(&self.watcher_shutdown);

        let _ = std::thread::Builder::new()
            .name("shortcut-clipboard-watcher".into())
            .spawn(move || {
                let mut last_change_count = macos_pasteboard::change_count();
                // Capture whatever is currently on the clipboard on startup if history is empty.
                if let Some((record, save_images, ignore_concealed)) = {
                    let guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.entries.is_empty() {
                        Some((
                            guard.config.record_history,
                            guard.config.save_images,
                            guard.config.ignore_concealed,
                        ))
                    } else {
                        None
                    }
                } && record
                    && !paused.load(Ordering::Relaxed)
                    && let Some(captured) =
                        macos_pasteboard::read_current(save_images, ignore_concealed)
                {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = record_captured_item(&mut guard, captured, now_unix_secs());
                }

                while !shutdown.load(Ordering::Relaxed) {
                    std::thread::sleep(POLL_INTERVAL);
                    if shutdown.load(Ordering::Relaxed) {
                        break;
                    }
                    let count = macos_pasteboard::change_count();
                    if count == last_change_count {
                        continue;
                    }
                    last_change_count = count;

                    if paused.load(Ordering::Relaxed) {
                        continue;
                    }

                    let (record, save_images, ignore_concealed) = {
                        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        (
                            guard.config.record_history,
                            guard.config.save_images,
                            guard.config.ignore_concealed,
                        )
                    };
                    if !record {
                        continue;
                    }

                    if let Some(captured) =
                        macos_pasteboard::read_current(save_images, ignore_concealed)
                    {
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        let _ = record_captured_item(&mut guard, captured, now_unix_secs());
                    }
                }
            });
    }

    #[cfg(not(target_os = "macos"))]
    fn spawn_watcher(&self) {}

    /// Records an item directly (used by tests and the background pasteboard watcher).
    #[cfg(test)]
    fn push_captured(&self, item: CapturedItem, now_secs: u64, ctx: &PluginContext) -> bool {
        self.ensure_initialized(ctx);
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        record_captured_item(&mut guard, item, now_secs)
    }

    fn build_history_view(&self, ctx: &PluginContext) -> View {
        self.ensure_initialized(ctx);
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let storage_dir = guard
            .storage_dir
            .clone()
            .unwrap_or_else(|| Self::storage_dir(ctx));
        let now = now_unix_secs();

        let items: Vec<ListItem> = guard
            .entries
            .iter()
            .map(|entry| build_list_item(entry, &storage_dir, now))
            .collect();

        let title = if items.is_empty() {
            "Clipboard History".to_string()
        } else {
            format!("Clipboard History · {}", items.len())
        };

        View::List(
            ListView::new(title, items)
                .search_placeholder("Search copied text or images…")
                .empty_state(
                    "Clipboard history is empty",
                    "Copy any text or image (⌘C) and it will appear here automatically.",
                ),
        )
    }

    fn build_detail_view(&self, item_id: &str, ctx: &PluginContext) -> PluginResult<View> {
        self.ensure_initialized(ctx);
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let storage_dir = guard
            .storage_dir
            .clone()
            .unwrap_or_else(|| Self::storage_dir(ctx));
        let entry = guard
            .entries
            .iter()
            .find(|e| e.id == item_id)
            .ok_or_else(|| PluginError::NotFound(format!("clipboard item `{item_id}`")))?;
        let now = now_unix_secs();

        let pin_label = if entry.pinned { "Unpin" } else { "Pin" };
        let age = format_relative_time(now.saturating_sub(entry.copied_at_secs));

        let view = match &entry.content {
            ClipboardContent::Text { text } => {
                let char_count = text.chars().count();
                let line_count = text.lines().count().max(1);
                DetailView::new("Text Clip", text.clone())
                    .metadata(vec![
                        MetadataItem::new("Type", "Plain Text"),
                        MetadataItem::new("Length", format!("{char_count} chars · {line_count} lines")),
                        MetadataItem::new("Copied", age),
                        MetadataItem::new("Status", if entry.pinned { "Pinned" } else { "Recent" }),
                    ])
                    .actions(vec![
                        Action::callback(
                            "copy",
                            "Copy to Clipboard",
                            CMD_HISTORY,
                            Some(entry.id.clone()),
                            None,
                        ),
                        Action::callback(
                            "toggle-pin-detail",
                            pin_label,
                            CMD_HISTORY,
                            Some(entry.id.clone()),
                            None,
                        )
                        .shortcut("⌘P"),
                        Action::callback(
                            "delete-detail",
                            "Delete Item",
                            CMD_HISTORY,
                            Some(entry.id.clone()),
                            None,
                        )
                        .destructive(),
                    ])
            }
            ClipboardContent::Image {
                file_name,
                width,
                height,
                byte_len,
            } => {
                let full_path = Self::image_path(&storage_dir, file_name);
                let path_str = full_path.to_string_lossy().to_string();
                let dims = if *width > 0 && *height > 0 {
                    format!("{width} × {height} px")
                } else {
                    "Unknown".to_string()
                };
                let format_label = image_format_label(file_name);
                DetailView::new(format!("Image · {dims}"), String::new())
                    .image(path_str.clone())
                    .metadata(vec![
                        MetadataItem::new("Format", format!("{format_label} Image")),
                        MetadataItem::new("Dimensions", dims),
                        MetadataItem::new("Size", format_bytes(*byte_len)),
                        MetadataItem::new("Copied", age),
                        MetadataItem::new("Status", if entry.pinned { "Pinned" } else { "Recent" }),
                    ])
                    .actions(vec![
                        Action::callback(
                            "copy",
                            "Copy Image",
                            CMD_HISTORY,
                            Some(entry.id.clone()),
                            None,
                        ),
                        Action::direct(
                            "open-image",
                            "Open in Preview",
                            vec![Effect::open_path(path_str), Effect::HideWindow],
                        )
                        .shortcut("⌘O"),
                        Action::callback(
                            "toggle-pin-detail",
                            pin_label,
                            CMD_HISTORY,
                            Some(entry.id.clone()),
                            None,
                        )
                        .shortcut("⌘P"),
                        Action::callback(
                            "delete-detail",
                            "Delete Item",
                            CMD_HISTORY,
                            Some(entry.id.clone()),
                            None,
                        )
                        .destructive(),
                    ])
            }
        };

        Ok(View::Detail(view))
    }

    fn clear_unpinned(&self, ctx: &PluginContext) -> PluginResult<usize> {
        self.ensure_initialized(ctx);
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let storage_dir = guard.storage_dir.clone();
        let before = guard.entries.len();
        let mut removed_files = Vec::new();
        guard.entries.retain(|entry| {
            if entry.pinned {
                true
            } else {
                if let ClipboardContent::Image { file_name, .. } = &entry.content {
                    removed_files.push(file_name.clone());
                }
                false
            }
        });
        let removed = before.saturating_sub(guard.entries.len());
        if let Some(dir) = storage_dir.as_deref() {
            for file in removed_files {
                let _ = std::fs::remove_file(Self::image_path(dir, &file));
            }
        }
        Self::persist_locked(&guard)?;
        Ok(removed)
    }
}

impl Drop for ClipboardPlugin {
    fn drop(&mut self) {
        self.watcher_shutdown.store(true, Ordering::SeqCst);
    }
}

impl Plugin for ClipboardPlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            id: PLUGIN_ID.into(),
            name: "Clipboard".into(),
            description: "Minimal text & image clipboard history with instant previews and pins"
                .into(),
            version: "0.1.0".into(),
            author: Some("shortcut".into()),
        }
    }

    fn commands(&self, ctx: &PluginContext) -> Vec<CommandSpec> {
        self.ensure_initialized(ctx);
        vec![
            CommandSpec::new(CMD_HISTORY, "Clipboard History")
                .subtitle("Search, preview, and re-copy recent text & images")
                .leader("cb")
                .icon("clipboard")
                .keywords([
                    "clipboard",
                    "paste",
                    "copy",
                    "history",
                    "image",
                    "screenshot",
                    "cb",
                ])
                .mode(CommandMode::View),
            CommandSpec::new(CMD_CLEAR, "Clear Clipboard History")
                .subtitle("Remove unpinned clipboard items (keeps pinned clips)")
                .leader("cbc")
                .icon("clipboard")
                .keywords(["clear", "clipboard", "history", "wipe", "delete"])
                .mode(CommandMode::Action),
        ]
    }

    fn execute(
        &self,
        command_id: &str,
        _args: &[String],
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        match command_id {
            CMD_HISTORY => Ok(vec![Effect::push_view(self.build_history_view(ctx))]),
            CMD_CLEAR => {
                let removed = self.clear_unpinned(ctx)?;
                let msg = match removed {
                    0 => "No unpinned clipboard items to clear".to_string(),
                    1 => "Cleared 1 clipboard item".to_string(),
                    n => format!("Cleared {n} clipboard items"),
                };
                Ok(vec![Effect::HideWindow, Effect::hud(msg)])
            }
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
        if command_id != CMD_HISTORY {
            return Err(PluginError::Unsupported(format!(
                "action `{action_id}` on `{command_id}`"
            )));
        }

        self.ensure_initialized(ctx);

        match action_id {
            "copy" => {
                let id = item_id
                    .ok_or_else(|| PluginError::InvalidInput("missing item id".into()))?;
                let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let storage_dir = guard
                    .storage_dir
                    .clone()
                    .unwrap_or_else(|| Self::storage_dir(ctx));
                let pos = guard
                    .entries
                    .iter()
                    .position(|e| e.id == id)
                    .ok_or_else(|| PluginError::NotFound(format!("clipboard item `{id}`")))?;
                guard.entries[pos].copied_at_secs = now_unix_secs();
                let entry = guard.entries[pos].clone();
                sort_entries(&mut guard.entries);
                let _ = Self::persist_locked(&guard);

                match entry.content {
                    ClipboardContent::Text { text } => Ok(vec![
                        Effect::copy(text),
                        Effect::HideWindow,
                        Effect::hud("Copied to clipboard"),
                    ]),
                    ClipboardContent::Image {
                        file_name,
                        width,
                        height,
                        ..
                    } => {
                        let path = Self::image_path(&storage_dir, &file_name)
                            .to_string_lossy()
                            .to_string();
                        let hud = if width > 0 && height > 0 {
                            format!("Copied image ({width}×{height})")
                        } else {
                            "Copied image".to_string()
                        };
                        Ok(vec![
                            Effect::copy_image(path),
                            Effect::HideWindow,
                            Effect::hud(hud),
                        ])
                    }
                }
            }
            "preview" => {
                let id = item_id
                    .ok_or_else(|| PluginError::InvalidInput("missing item id".into()))?;
                let detail = self.build_detail_view(id, ctx)?;
                Ok(vec![Effect::push_view(detail)])
            }
            "toggle-pin" | "toggle-pin-detail" => {
                let id = item_id
                    .ok_or_else(|| PluginError::InvalidInput("missing item id".into()))?;
                let pinned = {
                    let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let entry = guard
                        .entries
                        .iter_mut()
                        .find(|e| e.id == id)
                        .ok_or_else(|| PluginError::NotFound(format!("clipboard item `{id}`")))?;
                    entry.pinned = !entry.pinned;
                    let now_pinned = entry.pinned;
                    sort_entries(&mut guard.entries);
                    Self::persist_locked(&guard)?;
                    now_pinned
                };
                let hud = if pinned {
                    "Pinned clip"
                } else {
                    "Unpinned clip"
                };
                let refreshed = if action_id == "toggle-pin-detail" {
                    self.build_detail_view(id, ctx)?
                } else {
                    self.build_history_view(ctx)
                };
                Ok(vec![Effect::replace_view(refreshed), Effect::hud(hud)])
            }
            "delete" | "delete-detail" => {
                let id = item_id
                    .ok_or_else(|| PluginError::InvalidInput("missing item id".into()))?;
                {
                    let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let storage_dir = guard.storage_dir.clone();
                    if let Some(pos) = guard.entries.iter().position(|e| e.id == id) {
                        let removed = guard.entries.remove(pos);
                        if let (
                            Some(dir),
                            ClipboardContent::Image { file_name, .. },
                        ) = (storage_dir.as_deref(), removed.content)
                        {
                            let _ = std::fs::remove_file(Self::image_path(dir, &file_name));
                        }
                        Self::persist_locked(&guard)?;
                    }
                }
                if action_id == "delete-detail" {
                    Ok(vec![
                        Effect::PopView,
                        Effect::replace_view(self.build_history_view(ctx)),
                        Effect::hud("Deleted clip"),
                    ])
                } else {
                    Ok(vec![
                        Effect::replace_view(self.build_history_view(ctx)),
                        Effect::hud("Deleted clip"),
                    ])
                }
            }
            "clear-unpinned" => {
                let removed = self.clear_unpinned(ctx)?;
                let msg = match removed {
                    0 => "No unpinned items to clear".to_string(),
                    1 => "Cleared 1 item".to_string(),
                    n => format!("Cleared {n} items"),
                };
                Ok(vec![
                    Effect::replace_view(self.build_history_view(ctx)),
                    Effect::hud(msg),
                ])
            }
            _ => Err(PluginError::NotFound(format!("action `{action_id}`"))),
        }
    }

    fn settings_schema(&self, ctx: &PluginContext) -> Option<PluginSettingsSchema> {
        self.ensure_initialized(ctx);
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let saved_count = guard.entries.len();
        let pinned_count = guard.entries.iter().filter(|e| e.pinned).count();

        Some(PluginSettingsSchema {
            fields: vec![
                SettingField {
                    key: SETTING_RECORD.into(),
                    label: "Record Clipboard History".into(),
                    description: Some(format!(
                        "Automatically capture copied text & images ({saved_count} saved, {pinned_count} pinned)"
                    )),
                    value: if guard.config.record_history {
                        "true"
                    } else {
                        "false"
                    }
                    .into(),
                    kind: SettingFieldKind::Toggle,
                },
                SettingField {
                    key: SETTING_SAVE_IMAGES.into(),
                    label: "Save Copied Images".into(),
                    description: Some(
                        "Capture screenshots and images with live thumbnails in Clipboard History"
                            .into(),
                    ),
                    value: if guard.config.save_images {
                        "true"
                    } else {
                        "false"
                    }
                    .into(),
                    kind: SettingFieldKind::Toggle,
                },
                SettingField {
                    key: SETTING_IGNORE_CONCEALED.into(),
                    label: "Ignore Passwords".into(),
                    description: Some(
                        "Skip concealed and transient items from 1Password, Keychain, and Bitwarden"
                            .into(),
                    ),
                    value: if guard.config.ignore_concealed {
                        "true"
                    } else {
                        "false"
                    }
                    .into(),
                    kind: SettingFieldKind::Toggle,
                },
                SettingField {
                    key: SETTING_MAX_ITEMS.into(),
                    label: "History Limit".into(),
                    description: Some(
                        "Maximum unpinned items retained (pinned clips are always kept)".into(),
                    ),
                    value: guard.config.max_items.to_string(),
                    kind: SettingFieldKind::Select {
                        options: vec!["25".into(), "50".into(), "100".into(), "200".into()],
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
        self.ensure_initialized(ctx);
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match key {
            SETTING_RECORD => {
                guard.config.record_history = value == "true";
                Self::persist_locked(&guard)?;
                Ok(vec![Effect::hud(if guard.config.record_history {
                    "Clipboard recording resumed"
                } else {
                    "Clipboard recording paused"
                })])
            }
            SETTING_SAVE_IMAGES => {
                guard.config.save_images = value == "true";
                Self::persist_locked(&guard)?;
                Ok(vec![Effect::hud(if guard.config.save_images {
                    "Image capture enabled"
                } else {
                    "Image capture disabled"
                })])
            }
            SETTING_IGNORE_CONCEALED => {
                guard.config.ignore_concealed = value == "true";
                Self::persist_locked(&guard)?;
                Ok(vec![Effect::hud(if guard.config.ignore_concealed {
                    "Password privacy filter enabled"
                } else {
                    "Password privacy filter disabled"
                })])
            }
            SETTING_MAX_ITEMS => {
                let limit: usize = value.trim().parse().map_err(|_| {
                    PluginError::InvalidInput(format!("invalid history limit `{value}`"))
                })?;
                guard.config.max_items = limit.clamp(10, 500);
                trim_unpinned(&mut guard);
                Self::persist_locked(&guard)?;
                Ok(vec![Effect::hud(format!(
                    "History limit set to {}",
                    guard.config.max_items
                ))])
            }
            _ => Err(PluginError::NotFound(format!("setting `{key}`"))),
        }
    }

    fn on_disabled(&self) {
        self.watcher_paused.store(true, Ordering::Relaxed);
    }
}

fn build_list_item(entry: &ClipboardEntry, storage_dir: &Path, now_secs: u64) -> ListItem {
    let age = format_relative_time(now_secs.saturating_sub(entry.copied_at_secs));
    let pin_label = if entry.pinned { "Unpin" } else { "Pin" };

    let mut item = match &entry.content {
        ClipboardContent::Text { text } => {
            let preview = single_line_preview(text, 64);
            let lines = text.lines().count();
            let mut li = ListItem::new(entry.id.clone(), preview)
                .icon("snippet")
                .keywords([text.clone(), "text".to_string()]);
            if entry.pinned {
                li = li.accessory(Accessory::Tag("Pinned".into()));
            }
            if lines > 1 {
                li = li.accessory(Accessory::Text(format!("{lines} lines")));
            }
            li = li.accessory(Accessory::Text(age));
            li.action(Action::callback(
                "copy",
                "Copy to Clipboard",
                CMD_HISTORY,
                Some(entry.id.clone()),
                None,
            ))
            .action(
                Action::callback(
                    "preview",
                    "Preview Text",
                    CMD_HISTORY,
                    Some(entry.id.clone()),
                    None,
                )
                .shortcut("⌘I"),
            )
        }
        ClipboardContent::Image {
            file_name,
            width,
            height,
            byte_len,
        } => {
            let path = ClipboardPlugin::image_path(storage_dir, file_name);
            let path_str = path.to_string_lossy().to_string();
            let title = if *width > 0 && *height > 0 {
                format!("Image · {width}×{height}")
            } else {
                "Image".to_string()
            };
            let format_label = image_format_label(file_name);
            let subtitle = format!("{format_label} · {}", format_bytes(*byte_len));
            let mut li = ListItem::new(entry.id.clone(), title)
                .subtitle(subtitle)
                .thumbnail(path_str.clone())
                .keywords([
                    "image".to_string(),
                    format_label.to_ascii_lowercase(),
                    "picture".to_string(),
                    "screenshot".to_string(),
                    format!("{width}x{height}"),
                ]);
            if entry.pinned {
                li = li.accessory(Accessory::Tag("Pinned".into()));
            }
            li = li.accessory(Accessory::Text(age));
            li.action(Action::callback(
                "copy",
                "Copy Image",
                CMD_HISTORY,
                Some(entry.id.clone()),
                None,
            ))
            .action(
                Action::callback(
                    "preview",
                    "Preview Image",
                    CMD_HISTORY,
                    Some(entry.id.clone()),
                    None,
                )
                .shortcut("⌘I"),
            )
            .action(
                Action::direct(
                    "open-image",
                    "Open in Preview",
                    vec![Effect::open_path(path_str), Effect::HideWindow],
                )
                .shortcut("⌘O"),
            )
        }
    };

    if entry.pinned {
        item.keywords.push("pinned".to_string());
    }

    item.action(
        Action::callback(
            "toggle-pin",
            pin_label,
            CMD_HISTORY,
            Some(entry.id.clone()),
            None,
        )
        .shortcut("⌘P"),
    )
    .action(
        Action::callback(
            "delete",
            "Delete Item",
            CMD_HISTORY,
            Some(entry.id.clone()),
            None,
        )
        .destructive(),
    )
    .action(
        Action::callback(
            "clear-unpinned",
            "Clear Unpinned History",
            CMD_HISTORY,
            None,
            None,
        )
        .destructive(),
    )
}

fn record_captured_item(state: &mut SharedState, item: CapturedItem, now_secs: u64) -> bool {
    match item {
        CapturedItem::Text(text) => {
            if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
                return false;
            }
            let hash = format!("txt-{:016x}", fnv1a_64(text.as_bytes()));
            if let Some(existing) = state.entries.iter_mut().find(|e| e.content_hash == hash) {
                existing.copied_at_secs = now_secs;
            } else {
                state.entries.insert(
                    0,
                    ClipboardEntry {
                        id: hash.clone(),
                        content_hash: hash,
                        copied_at_secs: now_secs,
                        pinned: false,
                        content: ClipboardContent::Text { text },
                    },
                );
            }
            sort_entries(&mut state.entries);
            trim_unpinned(state);
            let _ = ClipboardPlugin::persist_locked(state);
            true
        }
        CapturedItem::Image {
            bytes,
            ext,
            width,
            height,
        } => {
            if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
                return false;
            }
            let hash = format!("img-{:016x}", fnv1a_64(&bytes));
            if let Some(existing) = state.entries.iter_mut().find(|e| e.content_hash == hash) {
                existing.copied_at_secs = now_secs;
            } else {
                let Some(storage_dir) = state.storage_dir.as_deref() else {
                    return false;
                };
                let images_dir = ClipboardPlugin::images_dir(storage_dir);
                if std::fs::create_dir_all(&images_dir).is_err() {
                    return false;
                }
                let file_name = format!("{hash}.{ext}");
                if std::fs::write(images_dir.join(&file_name), &bytes).is_err() {
                    return false;
                }
                state.entries.insert(
                    0,
                    ClipboardEntry {
                        id: hash.clone(),
                        content_hash: hash,
                        copied_at_secs: now_secs,
                        pinned: false,
                        content: ClipboardContent::Image {
                            file_name,
                            width,
                            height,
                            byte_len: bytes.len(),
                        },
                    },
                );
            }
            sort_entries(&mut state.entries);
            trim_unpinned(state);
            let _ = ClipboardPlugin::persist_locked(state);
            true
        }
    }
}

fn sort_entries(entries: &mut [ClipboardEntry]) {
    entries.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.copied_at_secs.cmp(&a.copied_at_secs))
    });
}

fn trim_unpinned(state: &mut SharedState) {
    let limit = state.config.max_items.max(1);
    let mut unpinned_seen = 0usize;
    let mut removed_files = Vec::new();
    state.entries.retain(|entry| {
        if entry.pinned {
            return true;
        }
        unpinned_seen += 1;
        if unpinned_seen <= limit {
            true
        } else {
            if let ClipboardContent::Image { file_name, .. } = &entry.content {
                removed_files.push(file_name.clone());
            }
            false
        }
    });
    if let Some(dir) = state.storage_dir.as_deref() {
        for file in removed_files {
            let _ = std::fs::remove_file(ClipboardPlugin::image_path(dir, &file));
        }
    }
}

fn single_line_preview(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_ws = true;
    let mut count = 0usize;

    for ch in text.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                count += 1;
                prev_ws = true;
            }
        } else {
            out.push(ch);
            count += 1;
            prev_ws = false;
        }
        if count >= max_chars {
            out = out.trim_end().to_string();
            out.push('…');
            return out;
        }
    }

    out.trim_end().to_string()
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

fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        format!("{:.1} MB", (bytes as f64) / (1024.0 * 1024.0))
    }
}

fn image_format_label(file_name: &str) -> &'static str {
    if file_name.ends_with(".jpg") || file_name.ends_with(".jpeg") {
        "JPEG"
    } else {
        "PNG"
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(target_os = "macos")]
mod macos_pasteboard {
    use objc2::rc::autoreleasepool;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{
        NSBitmapImageFileType, NSBitmapImageRep, NSPasteboard, NSPasteboardTypeFileURL,
        NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF,
    };
    use objc2_foundation::{NSDictionary, NSString};

    use super::CapturedItem;

    const CONCEALED_TYPES: [&str; 5] = [
        "org.nspasteboard.TransientType",
        "org.nspasteboard.ConcealedType",
        "org.nspasteboard.AutoGeneratedType",
        "com.agilebits.onepassword",
        "com.typeit4me.clipping",
    ];

    pub fn change_count() -> isize {
        autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount())
    }

    pub fn read_current(save_images: bool, ignore_concealed: bool) -> Option<CapturedItem> {
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            let types = pb.types()?;
            let mut has_jpeg = false;
            let mut has_png = false;
            let mut has_tiff = false;
            let mut has_file_url = false;
            let mut has_string = false;

            for ty in types.iter() {
                let s = ty.to_string();
                if ignore_concealed
                    && CONCEALED_TYPES
                        .iter()
                        .any(|blocked| s.eq_ignore_ascii_case(blocked))
                {
                    return None;
                }
                if s == "public.jpeg" {
                    has_jpeg = true;
                } else if s == "public.png" {
                    has_png = true;
                } else if s == "public.tiff" {
                    has_tiff = true;
                } else if s == "public.file-url" {
                    has_file_url = true;
                } else if s == "public.utf8-plain-text" || s == "NSStringPboardType" {
                    has_string = true;
                }
            }

            // Priority 1: Compressed JPEG image on the pasteboard (e.g. compressed screenshots)
            if save_images && has_jpeg && !has_file_url {
                let jpeg_type = NSString::from_str("public.jpeg");
                if let Some(data) = pb.dataForType(&jpeg_type) {
                    let (width, height) = NSBitmapImageRep::imageRepWithData(&data)
                        .map(|rep| {
                            (
                                rep.pixelsWide().max(0) as u32,
                                rep.pixelsHigh().max(0) as u32,
                            )
                        })
                        .unwrap_or((0, 0));
                    return Some(CapturedItem::Image {
                        bytes: data.to_vec(),
                        ext: "jpg",
                        width,
                        height,
                    });
                }
            }

            // Priority 2: Lossless PNG image on the pasteboard (screenshots, browsers, Figma, etc.)
            if save_images && has_png {
                let png_type = unsafe { NSPasteboardTypePNG };
                if let Some(data) = pb.dataForType(png_type) {
                    let (width, height) = NSBitmapImageRep::imageRepWithData(&data)
                        .map(|rep| {
                            (
                                rep.pixelsWide().max(0) as u32,
                                rep.pixelsHigh().max(0) as u32,
                            )
                        })
                        .unwrap_or((0, 0));
                    return Some(CapturedItem::Image {
                        bytes: data.to_vec(),
                        ext: "png",
                        width,
                        height,
                    });
                }
            }

            // Priority 3: Raw TIFF image (Preview, Photos, Keynote) — skip when FileURL is present
            // so copying a file in Finder doesn't record its generic macOS file icon as an image.
            if save_images && has_tiff && !has_file_url {
                let tiff_type = unsafe { NSPasteboardTypeTIFF };
                if let Some(data) = pb.dataForType(tiff_type)
                    && let Some(rep) = NSBitmapImageRep::imageRepWithData(&data)
                {
                    let width = rep.pixelsWide().max(0) as u32;
                    let height = rep.pixelsHigh().max(0) as u32;
                    let props = NSDictionary::<_, AnyObject>::new();
                    let png_data = unsafe {
                        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props)
                    };
                    if let Some(png_data) = png_data {
                        return Some(CapturedItem::Image {
                            bytes: png_data.to_vec(),
                            ext: "png",
                            width,
                            height,
                        });
                    }
                }
            }

            // Priority 4: Plain UTF-8 text (including file paths when copied)
            if has_string || has_file_url {
                let str_type = unsafe { NSPasteboardTypeString };
                if let Some(ns_str) = pb.stringForType(str_type) {
                    let text = ns_str.to_string();
                    if !text.trim().is_empty() {
                        return Some(CapturedItem::Text(text));
                    }
                }
                let _ = unsafe { NSPasteboardTypeFileURL };
            }

            None
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_ctx(name: &str) -> PluginContext {
        let dir = std::env::temp_dir().join(format!(
            "shortcut-clipboard-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        PluginContext::new(dir, PLUGIN_ID)
    }

    #[test]
    fn deduplicates_text_and_respects_pins_on_trim_and_clear() {
        let plugin = ClipboardPlugin::without_watcher();
        let ctx = temp_ctx("text-pin");

        assert!(plugin.push_captured(CapturedItem::Text("first".into()), 100, &ctx));
        assert!(plugin.push_captured(CapturedItem::Text("second".into()), 200, &ctx));
        // Duplicate bumps `first` to top instead of creating a third entry
        assert!(plugin.push_captured(CapturedItem::Text("first".into()), 300, &ctx));

        let effects = plugin.execute(CMD_HISTORY, &[], &ctx).unwrap();
        let Some(Effect::PushView {
            view: View::List(list),
        }) = effects.first()
        else {
            panic!("expected List view");
        };
        assert_eq!(list.items.len(), 2);
        assert_eq!(list.items[0].title, "first");
        assert_eq!(list.items[1].title, "second");

        // Pin `second`, so it moves to the top ahead of unpinned `first`
        let second_id = list.items[1].id.clone();
        let pin_effects = plugin
            .action(CMD_HISTORY, "toggle-pin", Some(&second_id), None, &ctx)
            .unwrap();
        let Some(Effect::ReplaceView {
            view: View::List(list2),
        }) = pin_effects.first()
        else {
            panic!("expected ReplaceView");
        };
        assert_eq!(list2.items[0].title, "second");

        // Clear unpinned keeps `second` and removes `first`
        let clear_effects = plugin.execute(CMD_CLEAR, &[], &ctx).unwrap();
        assert!(clear_effects.contains(&Effect::hud("Cleared 1 clipboard item")));

        let after_clear = plugin.execute(CMD_HISTORY, &[], &ctx).unwrap();
        let Some(Effect::PushView {
            view: View::List(list3),
        }) = after_clear.first()
        else {
            panic!("expected List view");
        };
        assert_eq!(list3.items.len(), 1);
        assert_eq!(list3.items[0].title, "second");
    }

    #[test]
    fn stores_image_with_thumbnail_detail_and_cleans_up_png_on_delete() {
        let plugin = ClipboardPlugin::without_watcher();
        let ctx = temp_ctx("images");

        let fake_png = b"\x89PNG\r\n\x1a\nfake-image-payload".to_vec();
        assert!(plugin.push_captured(
            CapturedItem::Image {
                bytes: fake_png,
                ext: "png",
                width: 1280,
                height: 720,
            },
            500,
            &ctx,
        ));

        let effects = plugin.execute(CMD_HISTORY, &[], &ctx).unwrap();
        let Some(Effect::PushView {
            view: View::List(list),
        }) = effects.first()
        else {
            panic!("expected List view");
        };
        assert_eq!(list.items.len(), 1);
        let item = &list.items[0];
        assert_eq!(item.title, "Image · 1280×720");
        let thumb_path = item.thumbnail.as_ref().expect("image thumbnail path");
        assert!(Path::new(thumb_path).is_file());

        // Preview opens DetailView with image path
        let detail_effects = plugin
            .action(CMD_HISTORY, "preview", Some(&item.id), None, &ctx)
            .unwrap();
        let Some(Effect::PushView {
            view: View::Detail(detail),
        }) = detail_effects.first()
        else {
            panic!("expected Detail view");
        };
        assert_eq!(detail.image.as_deref(), Some(thumb_path.as_str()));

        // Copy emits CopyImageToClipboard
        let copy_effects = plugin
            .action(CMD_HISTORY, "copy", Some(&item.id), None, &ctx)
            .unwrap();
        assert!(copy_effects.contains(&Effect::copy_image(thumb_path.clone())));

        // Deleting item removes the PNG from disk
        plugin
            .action(CMD_HISTORY, "delete", Some(&item.id), None, &ctx)
            .unwrap();
        assert!(!Path::new(thumb_path).exists());
    }

    #[test]
    fn settings_persist_and_trim_enforces_limit() {
        let plugin = ClipboardPlugin::without_watcher();
        let ctx = temp_ctx("settings");

        for i in 0..15 {
            plugin.push_captured(CapturedItem::Text(format!("clip {i}")), 100 + i as u64, &ctx);
        }

        plugin.save_setting(SETTING_MAX_ITEMS, "10", &ctx).unwrap();
        plugin.save_setting(SETTING_SAVE_IMAGES, "false", &ctx).unwrap();

        let reloaded = ClipboardPlugin::load_store_from_disk(&ClipboardPlugin::storage_dir(&ctx));
        assert_eq!(reloaded.entries.len(), 10);
        assert_eq!(reloaded.config.max_items, 10);
        assert!(!reloaded.config.save_images);
    }

    #[test]
    fn formats_single_line_preview_and_relative_time() {
        assert_eq!(
            single_line_preview("  hello\n   world\t!  ", 30),
            "hello world !"
        );
        assert_eq!(single_line_preview("abcdefghij", 5), "abcde…");
        assert_eq!(format_relative_time(10), "Just now");
        assert_eq!(format_relative_time(180), "3m");
        assert_eq!(format_relative_time(7200), "2h");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
    }
}
