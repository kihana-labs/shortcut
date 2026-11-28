use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use shortcut_sdk::{
    CommandSpec, Effect, Plugin, PluginContext, PluginError, PluginMetadata, PluginNotice,
    PluginResult, PluginSettingsSchema, Preview, StatusActivity, View,
};

use crate::matcher::score_command;

/// A command indexed in the registry along with its owning plugin metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredCommand {
    pub plugin_id: String,
    pub plugin_name: String,
    pub spec: CommandSpec,
}

/// A command matched against a search query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedCommand {
    pub command: RegisteredCommand,
    pub score: i32,
    pub exact_leader: bool,
}

struct PluginEntry {
    metadata: PluginMetadata,
    plugin: Box<dyn Plugin>,
}

/// Central registry holding all curated plugins and their indexed command catalog.
pub struct PluginRegistry {
    config_dir: PathBuf,
    plugins: HashMap<String, PluginEntry>,
    plugin_order: Vec<String>,
    disabled_plugins: HashSet<String>,
    commands: Vec<RegisteredCommand>,
}

impl PluginRegistry {
    pub fn new(config_dir: PathBuf) -> Self {
        Self {
            config_dir,
            plugins: HashMap::new(),
            plugin_order: Vec::new(),
            disabled_plugins: HashSet::new(),
            commands: Vec::new(),
        }
    }

    pub fn config_dir(&self) -> &PathBuf {
        &self.config_dir
    }

    pub fn set_disabled_plugins<I, S>(&mut self, disabled: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let next: HashSet<String> = disabled.into_iter().map(Into::into).collect();
        for id in next.difference(&self.disabled_plugins) {
            if let Some(entry) = self.plugins.get(id) {
                entry.plugin.on_disabled();
            }
        }
        self.disabled_plugins = next;
        self.reload_commands();
    }

    pub fn is_plugin_enabled(&self, plugin_id: &str) -> bool {
        !self.disabled_plugins.contains(plugin_id)
    }

    pub fn register<P: Plugin + 'static>(&mut self, plugin: P) {
        self.register_boxed(Box::new(plugin));
    }

    pub fn register_boxed(&mut self, plugin: Box<dyn Plugin>) {
        let metadata = plugin.metadata();
        let id = metadata.id.clone();
        if !self.plugins.contains_key(&id) {
            self.plugin_order.push(id.clone());
        }
        self.plugins.insert(id, PluginEntry { metadata, plugin });
        self.reload_commands();
    }

    pub fn plugins(&self) -> Vec<&PluginMetadata> {
        self.plugin_order
            .iter()
            .filter_map(|id| self.plugins.get(id).map(|entry| &entry.metadata))
            .collect()
    }

    pub fn reload_commands(&mut self) {
        let mut indexed = Vec::new();
        for plugin_id in &self.plugin_order {
            if self.disabled_plugins.contains(plugin_id) {
                continue;
            }
            if let Some(entry) = self.plugins.get(plugin_id) {
                let ctx = PluginContext::new(self.config_dir.clone(), plugin_id);
                for spec in entry.plugin.commands(&ctx) {
                    indexed.push(RegisteredCommand {
                        plugin_id: plugin_id.clone(),
                        plugin_name: entry.metadata.name.clone(),
                        spec,
                    });
                }
            }
        }
        self.commands = indexed;
    }

    pub fn plugin_commands(&self, plugin_id: &str) -> Vec<CommandSpec> {
        let Some(entry) = self.plugins.get(plugin_id) else {
            return Vec::new();
        };
        let ctx = PluginContext::new(self.config_dir.clone(), plugin_id);
        entry.plugin.commands(&ctx)
    }

    pub fn settings_schema(&self, plugin_id: &str) -> Option<PluginSettingsSchema> {
        let entry = self.plugins.get(plugin_id)?;
        let ctx = PluginContext::new(self.config_dir.clone(), plugin_id);
        entry.plugin.settings_schema(&ctx)
    }

    pub fn save_setting(
        &mut self,
        plugin_id: &str,
        key: &str,
        value: &str,
    ) -> PluginResult<Vec<Effect>> {
        let entry = self
            .plugins
            .get(plugin_id)
            .ok_or_else(|| PluginError::NotFound(format!("plugin `{plugin_id}`")))?;
        let ctx = PluginContext::new(self.config_dir.clone(), plugin_id);
        let effects = entry.plugin.save_setting(key, value, &ctx)?;
        if effects.iter().any(|e| matches!(e, Effect::ReloadCommands)) {
            self.reload_commands();
        }
        Ok(effects)
    }

    pub fn upsert_collection_item(
        &mut self,
        plugin_id: &str,
        item_id: Option<&str>,
        values: &BTreeMap<String, String>,
    ) -> PluginResult<Vec<Effect>> {
        let entry = self
            .plugins
            .get(plugin_id)
            .ok_or_else(|| PluginError::NotFound(format!("plugin `{plugin_id}`")))?;
        let ctx = PluginContext::new(self.config_dir.clone(), plugin_id);
        let effects = entry.plugin.upsert_collection_item(item_id, values, &ctx)?;
        if effects.iter().any(|e| matches!(e, Effect::ReloadCommands)) {
            self.reload_commands();
        }
        Ok(effects)
    }

    pub fn delete_collection_item(
        &mut self,
        plugin_id: &str,
        item_id: &str,
    ) -> PluginResult<Vec<Effect>> {
        let entry = self
            .plugins
            .get(plugin_id)
            .ok_or_else(|| PluginError::NotFound(format!("plugin `{plugin_id}`")))?;
        let ctx = PluginContext::new(self.config_dir.clone(), plugin_id);
        let effects = entry.plugin.delete_collection_item(item_id, &ctx)?;
        if effects.iter().any(|e| matches!(e, Effect::ReloadCommands)) {
            self.reload_commands();
        }
        Ok(effects)
    }

    pub fn all_commands(&self) -> &[RegisteredCommand] {
        &self.commands
    }

    pub fn search_commands(&self, query: &str) -> Vec<MatchedCommand> {
        let mut results: Vec<MatchedCommand> = self
            .commands
            .iter()
            .filter_map(|cmd| {
                let match_score = score_command(&cmd.spec, query)?;
                Some(MatchedCommand {
                    command: cmd.clone(),
                    score: match_score.score,
                    exact_leader: match_score.exact_leader,
                })
            })
            .collect();

        results.sort_by(|a, b| {
            b.exact_leader
                .cmp(&a.exact_leader)
                .then_with(|| b.score.cmp(&a.score))
                .then_with(|| a.command.spec.title.cmp(&b.command.spec.title))
        });

        results
    }

    pub fn preview(&self, plugin_id: &str, command_id: &str, args: &[String]) -> Option<Preview> {
        let entry = self.plugins.get(plugin_id)?;
        let ctx = PluginContext::new(self.config_dir.clone(), plugin_id);
        entry.plugin.preview(command_id, args, &ctx)
    }

    pub fn execute(
        &self,
        plugin_id: &str,
        command_id: &str,
        args: &[String],
    ) -> PluginResult<Vec<Effect>> {
        let entry = self
            .plugins
            .get(plugin_id)
            .ok_or_else(|| PluginError::NotFound(format!("plugin `{plugin_id}`")))?;
        let ctx = PluginContext::new(self.config_dir.clone(), plugin_id);
        entry.plugin.execute(command_id, args, &ctx)
    }

    pub fn query(&self, plugin_id: &str, command_id: &str, query: &str) -> PluginResult<View> {
        let entry = self
            .plugins
            .get(plugin_id)
            .ok_or_else(|| PluginError::NotFound(format!("plugin `{plugin_id}`")))?;
        let ctx = PluginContext::new(self.config_dir.clone(), plugin_id);
        entry.plugin.query(command_id, query, &ctx)
    }

    pub fn action(
        &self,
        plugin_id: &str,
        command_id: &str,
        action_id: &str,
        item_id: Option<&str>,
        payload: Option<&str>,
    ) -> PluginResult<Vec<Effect>> {
        let entry = self
            .plugins
            .get(plugin_id)
            .ok_or_else(|| PluginError::NotFound(format!("plugin `{plugin_id}`")))?;
        let ctx = PluginContext::new(self.config_dir.clone(), plugin_id);
        entry
            .plugin
            .action(command_id, action_id, item_id, payload, &ctx)
    }

    /// Returns the first active background status indicator reported by an enabled plugin,
    /// paired with the reporting plugin's ID.
    pub fn active_status_activity(&self) -> Option<(String, StatusActivity)> {
        for plugin_id in &self.plugin_order {
            if self.disabled_plugins.contains(plugin_id) {
                continue;
            }
            if let Some(entry) = self.plugins.get(plugin_id)
                && let Some(activity) = entry.plugin.status_activity()
            {
                return Some((plugin_id.clone(), activity));
            }
        }
        None
    }

    /// Drains asynchronous background notices emitted by all enabled plugins.
    pub fn drain_notices(&self) -> Vec<PluginNotice> {
        let mut notices = Vec::new();
        for plugin_id in &self.plugin_order {
            if self.disabled_plugins.contains(plugin_id) {
                continue;
            }
            if let Some(entry) = self.plugins.get(plugin_id) {
                notices.extend(entry.plugin.take_notices());
            }
        }
        notices
    }
}
