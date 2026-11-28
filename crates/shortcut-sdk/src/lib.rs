mod effect;
mod manifest;
mod protocol;
mod settings;
mod view;

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

pub use effect::{Effect, Preview};
pub use manifest::{ArgumentSpec, CommandMode, CommandSpec, PluginMetadata};
pub use protocol::{PluginRequest, PluginResponse, ScriptPluginManifest};
pub use settings::{
    CollectionFieldSpec, CollectionItem, CollectionSchema, PluginSettingsSchema, SettingField,
    SettingFieldKind,
};
pub use view::{
    Accessory, Action, ActionStyle, ActionTarget, DetailView, FilterMode, ListItem, ListView,
    MetadataItem, View,
};

/// Result alias used by all plugin operations.
pub type PluginResult<T> = Result<T, PluginError>;

/// Structured error returned by plugins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginError {
    NotFound(String),
    InvalidInput(String),
    Unsupported(String),
    Runtime(String),
}

impl PluginError {
    /// Returns the human-readable error message without the variant prefix.
    pub fn message(&self) -> &str {
        match self {
            Self::NotFound(msg)
            | Self::InvalidInput(msg)
            | Self::Unsupported(msg)
            | Self::Runtime(msg) => msg,
        }
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(msg) => write!(f, "not found: {msg}"),
            Self::InvalidInput(msg) => write!(f, "invalid input: {msg}"),
            Self::Unsupported(msg) => write!(f, "unsupported: {msg}"),
            Self::Runtime(msg) => write!(f, "runtime error: {msg}"),
        }
    }
}

impl std::error::Error for PluginError {}

/// Runtime context supplied by the core to every plugin invocation.
#[derive(Debug, Clone)]
pub struct PluginContext {
    /// Root configuration directory (e.g. `~/.kihana/shortcut`).
    pub config_dir: PathBuf,
    /// Plugin-specific data directory (e.g. `~/.kihana/shortcut/plugins/<plugin-id>`).
    pub plugin_data_dir: PathBuf,
}

impl PluginContext {
    pub fn new(config_dir: PathBuf, plugin_id: &str) -> Self {
        let plugin_data_dir = config_dir.join("plugins").join(plugin_id);
        Self {
            config_dir,
            plugin_data_dir,
        }
    }
}

/// Optional live background activity reported by a plugin (e.g., an active screen recording
/// or timer) so the host shell can show a compact menu bar badge and quick action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusActivity {
    /// Compact label displayed beside the menu bar icon (e.g. `"● 0:12"`).
    pub badge: String,
    /// Menu item label shown in the host tray menu (e.g. `"Stop Recording (0:12)"`).
    pub action_label: String,
    /// Command ID on the reporting plugin to invoke when the tray action is clicked.
    pub action_command_id: String,
    /// Arguments passed to `Plugin::execute` when the tray action is clicked.
    pub action_args: Vec<String>,
}

/// Asynchronous completion or error notice emitted by a plugin's background work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginNotice {
    pub message: String,
    pub is_error: bool,
    pub reload_commands: bool,
}

impl PluginNotice {
    pub fn info(message: impl Into<String>, reload_commands: bool) -> Self {
        Self {
            message: message.into(),
            is_error: false,
            reload_commands,
        }
    }

    pub fn error(message: impl Into<String>, reload_commands: bool) -> Self {
        Self {
            message: message.into(),
            is_error: true,
            reload_commands,
        }
    }
}

/// The core plugin contract.
///
/// Plugins never touch the UI framework directly. They declare commands,
/// optional inline arguments (leader-key + Tab/Space placeholders), live previews,
/// and return pure declarative `View`s and `Effect`s rendered by the host shell.
pub trait Plugin: Send + Sync {
    /// Static metadata identifying the plugin.
    fn metadata(&self) -> PluginMetadata;

    /// Commands currently exposed by this plugin.
    ///
    /// Called at startup and whenever `Effect::ReloadCommands` is emitted.
    fn commands(&self, ctx: &PluginContext) -> Vec<CommandSpec>;

    /// Optional live preview shown while typing a leader key or filling inline arguments.
    fn preview(
        &self,
        _command_id: &str,
        _args: &[String],
        _ctx: &PluginContext,
    ) -> Option<Preview> {
        None
    }

    /// Execute a root command with any inline argument values provided by the user.
    fn execute(
        &self,
        command_id: &str,
        args: &[String],
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>>;

    /// Called when a `FilterMode::PluginManaged` list view's search input changes.
    fn query(
        &self,
        _command_id: &str,
        _query: &str,
        _ctx: &PluginContext,
    ) -> PluginResult<View> {
        Err(PluginError::Unsupported(
            "dynamic query is not implemented for this plugin".into(),
        ))
    }

    /// Called when the user triggers an `ActionTarget::Callback` action inside a view.
    fn action(
        &self,
        _command_id: &str,
        _action_id: &str,
        _item_id: Option<&str>,
        _payload: Option<&str>,
        _ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        Err(PluginError::Unsupported(
            "callback action is not implemented for this plugin".into(),
        ))
    }

    /// Optional declarative settings & collection schema rendered inside the native Settings view.
    fn settings_schema(&self, _ctx: &PluginContext) -> Option<PluginSettingsSchema> {
        None
    }

    /// Updates a scalar setting declared in `settings_schema`.
    fn save_setting(
        &self,
        _key: &str,
        _value: &str,
        _ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        Err(PluginError::Unsupported(
            "settings are not implemented for this plugin".into(),
        ))
    }

    /// Creates (`item_id == None`) or updates (`item_id == Some(id)`) a collection item.
    fn upsert_collection_item(
        &self,
        _item_id: Option<&str>,
        _values: &BTreeMap<String, String>,
        _ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        Err(PluginError::Unsupported(
            "collection editing is not implemented for this plugin".into(),
        ))
    }

    /// Deletes a collection item by ID.
    fn delete_collection_item(
        &self,
        _item_id: &str,
        _ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        Err(PluginError::Unsupported(
            "collection deletion is not implemented for this plugin".into(),
        ))
    }

    /// Optional lifecycle hook called when the user disables this plugin in Settings.
    /// Plugins holding background resources (e.g. power assertions) should release them here.
    fn on_disabled(&self) {}

    /// Optional live background activity to surface in the host menu bar.
    fn status_activity(&self) -> Option<StatusActivity> {
        None
    }

    /// Drains any pending asynchronous notifications produced by background plugin tasks.
    fn take_notices(&self) -> Vec<PluginNotice> {
        Vec::new()
    }
}
