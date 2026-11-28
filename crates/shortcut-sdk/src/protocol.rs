use serde::{Deserialize, Serialize};

use crate::{CommandSpec, Effect, PluginMetadata, Preview, View};

/// Manifest file (`plugin.json`) for curated out-of-process script/executable plugins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptPluginManifest {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    #[serde(default)]
    pub author: Option<String>,
    /// Executable or interpreter command (e.g. `"python3"`, `"node"`, or `"./run.py"`).
    pub command: String,
    /// Arguments passed before the JSON stdin payload (e.g. `["run.py"]`).
    #[serde(default)]
    pub args: Vec<String>,
}

impl From<&ScriptPluginManifest> for PluginMetadata {
    fn from(manifest: &ScriptPluginManifest) -> Self {
        Self {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            description: manifest.description.clone(),
            version: manifest.version.clone(),
            author: manifest.author.clone(),
        }
    }
}

/// JSON request written to a script plugin's `stdin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum PluginRequest {
    Commands {
        config_dir: String,
        plugin_data_dir: String,
    },
    Preview {
        command_id: String,
        args: Vec<String>,
        config_dir: String,
        plugin_data_dir: String,
    },
    Execute {
        command_id: String,
        args: Vec<String>,
        config_dir: String,
        plugin_data_dir: String,
    },
    Query {
        command_id: String,
        query: String,
        config_dir: String,
        plugin_data_dir: String,
    },
    Action {
        command_id: String,
        action_id: String,
        item_id: Option<String>,
        payload: Option<String>,
        config_dir: String,
        plugin_data_dir: String,
    },
}

/// JSON response printed by a script plugin to `stdout`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PluginResponse {
    Commands { commands: Vec<CommandSpec> },
    Preview { preview: Option<Preview> },
    Effects { effects: Vec<Effect> },
    View { view: View },
    Error { message: String },
}
