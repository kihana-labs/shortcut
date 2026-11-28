use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use shortcut_sdk::{
    Accessory, Action, ArgumentSpec, CollectionFieldSpec, CollectionItem, CollectionSchema,
    CommandMode, CommandSpec, DetailView, Effect, ListItem, ListView, MetadataItem, Plugin,
    PluginContext, PluginError, PluginMetadata, PluginResult, PluginSettingsSchema, Preview, View,
};

const PLUGIN_ID: &str = "quicklinks";
const OPEN_PREFIX: &str = "open:";
const CMD_LIST: &str = "manage";
const CMD_CONFIGURE: &str = "configure";
const CMD_RELOAD: &str = "reload";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Quicklink {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, rename = "urlWithPlaceholders")]
    pub url_with_placeholders: String,
}

impl Quicklink {
    pub fn placeholder_count(&self) -> usize {
        self.url_with_placeholders.matches("{}").count()
    }

    pub fn display_name<'a>(&'a self, leader: &'a str) -> &'a str {
        if self.name.trim().is_empty() {
            leader
        } else {
            &self.name
        }
    }

    pub fn resolve_url(&self, args: &[String]) -> Option<String> {
        let count = self.placeholder_count();
        if args.is_empty() {
            return (!self.url.trim().is_empty()).then(|| self.url.clone());
        }
        if count == 0 || args.len() < count {
            return None;
        }
        if args.iter().take(count).any(|v| v.trim().is_empty()) {
            return None;
        }

        let mut resolved = self.url_with_placeholders.clone();
        for arg in args.iter().take(count) {
            let encoded = encode_placeholder(arg, is_in_query(&resolved));
            resolved = resolved.replacen("{}", &encoded, 1);
        }
        Some(resolved)
    }

    pub fn preview_url(&self, args: &[String]) -> String {
        if args.is_empty() {
            if !self.url.trim().is_empty() {
                return self.url.clone();
            }
            return self.url_with_placeholders.clone();
        }

        let mut rendered = self.url_with_placeholders.clone();
        for arg in args {
            let replacement = if arg.trim().is_empty() {
                "{}".to_string()
            } else {
                encode_placeholder(arg, is_in_query(&rendered))
            };
            rendered = rendered.replacen("{}", &replacement, 1);
        }
        rendered
    }
}

fn is_in_query(url_with_placeholder: &str) -> bool {
    let Some(placeholder_pos) = url_with_placeholder.find("{}") else {
        return false;
    };
    url_with_placeholder[..placeholder_pos].contains('?')
}

fn encode_placeholder(value: &str, in_query: bool) -> String {
    if !in_query {
        return value.trim().replace(' ', "%20");
    }
    let mut out = String::with_capacity(value.len());
    for byte in value.trim().bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push_str("%20"),
            other => {
                out.push('%');
                out.push_str(&format!("{other:02X}"));
            }
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct QuicklinksConfig {
    #[serde(default)]
    pub shortcuts: BTreeMap<String, Quicklink>,
}

impl QuicklinksConfig {
    fn starter_defaults() -> Self {
        let mut shortcuts = BTreeMap::new();
        shortcuts.insert(
            "g".into(),
            Quicklink {
                name: "Google".into(),
                description: "Search the web".into(),
                url: "https://www.google.com/".into(),
                url_with_placeholders: "https://www.google.com/search?q={}".into(),
            },
        );
        shortcuts.insert(
            "y".into(),
            Quicklink {
                name: "YouTube".into(),
                description: "Watch or search videos".into(),
                url: "https://www.youtube.com/".into(),
                url_with_placeholders: "https://www.youtube.com/results?search_query={}".into(),
            },
        );
        shortcuts.insert(
            "gh".into(),
            Quicklink {
                name: "GitHub".into(),
                description: "Open GitHub or jump to owner/repo".into(),
                url: "https://github.com/".into(),
                url_with_placeholders: "https://github.com/{}/{}".into(),
            },
        );
        shortcuts.insert(
            "chat".into(),
            Quicklink {
                name: "ChatGPT".into(),
                description: "Open ChatGPT".into(),
                url: "https://chatgpt.com/".into(),
                url_with_placeholders: String::new(),
            },
        );
        Self { shortcuts }
    }
}

/// Native curated plugin implementing leader-key URL & placeholder shortcuts.
pub struct QuicklinksPlugin {
    cache: RwLock<QuicklinksConfig>,
}

impl Default for QuicklinksPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl QuicklinksPlugin {
    pub fn new() -> Self {
        Self {
            cache: RwLock::new(QuicklinksConfig::default()),
        }
    }

    pub fn config_path(ctx: &PluginContext) -> PathBuf {
        ctx.config_dir.join("quicklinks.json")
    }

    fn load_and_cache(&self, ctx: &PluginContext) -> QuicklinksConfig {
        let path = Self::config_path(ctx);
        let config = load_or_initialize_config(&path);
        if let Ok(mut guard) = self.cache.write() {
            *guard = config.clone();
        }
        config
    }

    fn current_config(&self, ctx: &PluginContext) -> QuicklinksConfig {
        if let Ok(guard) = self.cache.read()
            && !guard.shortcuts.is_empty()
        {
            return guard.clone();
        }
        self.load_and_cache(ctx)
    }

    fn save_config(&self, ctx: &PluginContext, config: &QuicklinksConfig) -> PluginResult<()> {
        let path = Self::config_path(ctx);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| PluginError::Runtime(format!("create config dir failed: {err}")))?;
        }
        let json = serde_json::to_string_pretty(config)
            .map_err(|err| PluginError::Runtime(format!("serialize quicklinks failed: {err}")))?;
        std::fs::write(&path, json)
            .map_err(|err| PluginError::Runtime(format!("write quicklinks failed: {err}")))?;
        if let Ok(mut guard) = self.cache.write() {
            *guard = config.clone();
        }
        Ok(())
    }

    fn build_list_view(&self, config: &QuicklinksConfig) -> View {
        let items = config
            .shortcuts
            .iter()
            .map(|(leader, link)| {
                let target = if !link.url.is_empty() {
                    link.url.clone()
                } else {
                    link.url_with_placeholders.clone()
                };

                let mut item = ListItem::new(leader.clone(), link.display_name(leader))
                    .icon("↗")
                    .subtitle(target.clone())
                    .accessory(Accessory::Tag(leader.clone()))
                    .keywords([
                        leader.clone(),
                        link.description.clone(),
                        link.url.clone(),
                        link.url_with_placeholders.clone(),
                    ]);

                if link.placeholder_count() > 0 {
                    item = item.accessory(Accessory::Text(format!(
                        "{} arg{}",
                        link.placeholder_count(),
                        if link.placeholder_count() == 1 { "" } else { "s" }
                    )));
                }

                let mut actions = Vec::new();
                if !link.url.is_empty() {
                    actions.push(
                        Action::direct(
                            "open",
                            "Open URL",
                            vec![Effect::open_url(link.url.clone()), Effect::HideWindow],
                        )
                        .shortcut("Enter"),
                    );
                }

                actions.push(
                    Action::direct(
                        "inspect",
                        "Inspect Quicklink",
                        vec![Effect::push_view(build_detail_view(leader, link))],
                    )
                    .shortcut("⌘I"),
                );

                actions.push(
                    Action::direct(
                        "copy_url",
                        "Copy URL Template",
                        vec![
                            Effect::copy(target),
                            Effect::hud(format!("Copied `{leader}` URL")),
                        ],
                    )
                    .shortcut("⌘C"),
                );

                actions.push(
                    Action::direct(
                        "configure",
                        "Configure in Settings",
                        vec![Effect::open_settings(Some(PLUGIN_ID))],
                    )
                    .shortcut("⌘E"),
                );

                actions.push(
                    Action::callback(
                        "delete",
                        "Delete Quicklink",
                        CMD_LIST,
                        Some(leader.clone()),
                        None,
                    )
                    .destructive(),
                );

                item.actions(actions)
            })
            .collect();

        View::List(
            ListView::new("Quicklinks", items)
                .search_placeholder("Filter quicklinks by name, leader, or URL...")
                .empty_state(
                    "No quicklinks yet",
                    "Open Settings (⌘,) → Plugins → Quicklinks to add your first shortcut",
                ),
        )
    }
}

fn build_detail_view(leader: &str, link: &Quicklink) -> View {
    let mut lines = Vec::new();
    if !link.description.trim().is_empty() {
        lines.push(link.description.clone());
        lines.push(String::new());
    }
    if !link.url.trim().is_empty() {
        lines.push(format!("Base URL\n{}", link.url));
        lines.push(String::new());
    }
    if !link.url_with_placeholders.trim().is_empty() {
        lines.push(format!(
            "Template URL ({} placeholder{})\n{}",
            link.placeholder_count(),
            if link.placeholder_count() == 1 { "" } else { "s" },
            link.url_with_placeholders
        ));
    }

    let mut actions = Vec::new();
    if !link.url.trim().is_empty() {
        actions.push(
            Action::direct(
                "open",
                "Open Base URL",
                vec![Effect::open_url(link.url.clone()), Effect::HideWindow],
            )
            .shortcut("↵"),
        );
    }
    actions.push(
        Action::direct(
            "configure",
            "Configure in Settings",
            vec![Effect::open_settings(Some(PLUGIN_ID))],
        )
        .shortcut("⌘E"),
    );

    View::Detail(
        DetailView::new(link.display_name(leader), lines.join("\n"))
            .subtitle(format!("Leader key: {leader}"))
            .metadata(vec![
                MetadataItem::new("Leader", leader),
                MetadataItem::new("Placeholders", link.placeholder_count().to_string()),
            ])
            .actions(actions),
    )
}

fn load_or_initialize_config(path: &Path) -> QuicklinksConfig {
    if let Ok(raw) = std::fs::read_to_string(path)
        && let Ok(parsed) = serde_json::from_str::<QuicklinksConfig>(&raw)
    {
        return parsed;
    }

    let initial = QuicklinksConfig::starter_defaults();

    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&initial) {
        let _ = std::fs::write(path, json);
    }

    initial
}

impl Plugin for QuicklinksPlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            id: PLUGIN_ID.into(),
            name: "Quicklinks".into(),
            description: "Instant leader-key URL shortcuts with inline placeholders".into(),
            version: "0.1.0".into(),
            author: Some("shortcut".into()),
        }
    }

    fn commands(&self, ctx: &PluginContext) -> Vec<CommandSpec> {
        let config = self.load_and_cache(ctx);
        let mut commands = Vec::with_capacity(config.shortcuts.len() + 3);

        for (leader, link) in &config.shortcuts {
            let count = link.placeholder_count();
            let arguments = (0..count)
                .map(|idx| {
                    let label = if count == 1 {
                        "query".to_string()
                    } else {
                        format!("arg {}", idx + 1)
                    };
                    ArgumentSpec::required(label.clone(), format!("{label}..."))
                })
                .collect();

            let subtitle = if !link.description.trim().is_empty() {
                link.description.clone()
            } else if !link.url.trim().is_empty() {
                link.url.clone()
            } else {
                link.url_with_placeholders.clone()
            };

            commands.push(
                CommandSpec::new(
                    format!("{OPEN_PREFIX}{leader}"),
                    link.display_name(leader),
                )
                .leader(leader.clone())
                .subtitle(subtitle)
                .icon("↗")
                .keywords([
                    leader.clone(),
                    link.url.clone(),
                    link.url_with_placeholders.clone(),
                ])
                .arguments(arguments)
                .can_run_without_args(!link.url.trim().is_empty()),
            );
        }

        commands.push(
            CommandSpec::new(CMD_LIST, "Quicklinks")
                .leader("ql")
                .subtitle("Browse saved quicklinks")
                .icon("⌘")
                .keywords(["shortcuts", "bookmarks", "links", "urls"])
                .mode(CommandMode::View),
        );

        commands.push(
            CommandSpec::new(CMD_CONFIGURE, "Configure Quicklinks")
                .subtitle("Add, edit, or delete quicklinks in Settings")
                .icon("⚙")
                .keywords(["preferences", "settings", "edit", "add", "quicklinks"]),
        );

        commands.push(
            CommandSpec::new(CMD_RELOAD, "Reload Quicklinks")
                .subtitle("Re-index saved quicklinks")
                .icon("↻")
                .keywords(["refresh", "sync"]),
        );

        commands
    }

    fn preview(
        &self,
        command_id: &str,
        args: &[String],
        ctx: &PluginContext,
    ) -> Option<Preview> {
        let leader = command_id.strip_prefix(OPEN_PREFIX)?;
        let config = self.current_config(ctx);
        let link = config.shortcuts.get(leader)?;

        let count = link.placeholder_count();
        let ready = link.resolve_url(args).is_some();
        let detail = link.preview_url(args);

        let hint = if args.is_empty() {
            if ready && count > 0 {
                Some("Enter open  ·  Space/Tab for args".to_string())
            } else if ready {
                Some("Enter open".to_string())
            } else {
                Some("Space/Tab to fill placeholder".to_string())
            }
        } else if ready {
            Some("Enter open".to_string())
        } else if count <= 1 {
            Some("Type value  ·  Backspace back".to_string())
        } else {
            let filled = args.iter().filter(|a| !a.trim().is_empty()).count();
            let remaining = count.saturating_sub(filled);
            Some(format!("Tab for next ({remaining} left)"))
        };

        let mut preview = Preview::new(link.display_name(leader), detail, ready);
        if let Some(h) = hint {
            preview = preview.hint(h);
        }
        Some(preview)
    }

    fn execute(
        &self,
        command_id: &str,
        args: &[String],
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        if let Some(leader) = command_id.strip_prefix(OPEN_PREFIX) {
            let config = self.current_config(ctx);
            let link = config
                .shortcuts
                .get(leader)
                .ok_or_else(|| PluginError::NotFound(format!("quicklink `{leader}`")))?;

            let url = link.resolve_url(args).ok_or_else(|| {
                PluginError::InvalidInput("please fill all required placeholders".into())
            })?;

            return Ok(vec![Effect::open_url(url), Effect::HideWindow]);
        }

        match command_id {
            CMD_LIST => {
                let config = self.load_and_cache(ctx);
                Ok(vec![Effect::push_view(self.build_list_view(&config))])
            }
            CMD_CONFIGURE => Ok(vec![Effect::open_settings(Some(PLUGIN_ID))]),
            CMD_RELOAD => {
                let _ = self.load_and_cache(ctx);
                Ok(vec![
                    Effect::ReloadCommands,
                    Effect::hud("Quicklinks reloaded"),
                    Effect::PopToRoot,
                ])
            }
            other => Err(PluginError::NotFound(format!("unknown command `{other}`"))),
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
        if command_id == CMD_LIST && action_id == "delete" {
            let leader = item_id
                .ok_or_else(|| PluginError::InvalidInput("missing quicklink key".into()))?;
            let mut config = self.load_and_cache(ctx);
            if config.shortcuts.remove(leader).is_some() {
                self.save_config(ctx, &config)?;
                let refreshed = self.build_list_view(&config);
                return Ok(vec![
                    Effect::ReloadCommands,
                    Effect::replace_view(refreshed),
                    Effect::hud(format!("Deleted quicklink `{leader}`")),
                ]);
            }
            return Err(PluginError::NotFound(format!("quicklink `{leader}`")));
        }

        Err(PluginError::Unsupported(format!(
            "unsupported action `{action_id}` on `{command_id}`"
        )))
    }

    fn settings_schema(&self, ctx: &PluginContext) -> Option<PluginSettingsSchema> {
        let config = self.load_and_cache(ctx);
        let items = config
            .shortcuts
            .into_iter()
            .map(|(leader, link)| {
                let mut values = BTreeMap::new();
                values.insert("leader".into(), leader.clone());
                values.insert("name".into(), link.name);
                values.insert("description".into(), link.description);
                values.insert("url".into(), link.url);
                values.insert("url_with_placeholders".into(), link.url_with_placeholders);
                CollectionItem { id: leader, values }
            })
            .collect();

        Some(PluginSettingsSchema {
            fields: Vec::new(),
            collection: Some(CollectionSchema {
                title: "Saved Quicklinks".into(),
                item_label: "Quicklink".into(),
                fields: vec![
                    CollectionFieldSpec::new("leader", "Leader Key", "e.g. g, gh, docs")
                        .required()
                        .badge(),
                    CollectionFieldSpec::new("name", "Name", "e.g. Google").title(),
                    CollectionFieldSpec::new(
                        "description",
                        "Description",
                        "Optional short note",
                    ),
                    CollectionFieldSpec::new("url", "Base URL", "https://example.com/")
                        .subtitle(),
                    CollectionFieldSpec::new(
                        "url_with_placeholders",
                        "Template URL ({} placeholders)",
                        "https://example.com/search?q={}",
                    ),
                ],
                items,
            }),
        })
    }

    fn upsert_collection_item(
        &self,
        item_id: Option<&str>,
        values: &BTreeMap<String, String>,
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        let leader = values
            .get("leader")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if leader.is_empty() {
            return Err(PluginError::InvalidInput("Leader key is required".into()));
        }
        if leader.chars().any(char::is_whitespace) {
            return Err(PluginError::InvalidInput(
                "Leader key cannot contain spaces".into(),
            ));
        }

        let name = values
            .get("name")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let description = values
            .get("description")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let url = values
            .get("url")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let url_with_placeholders = values
            .get("url_with_placeholders")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();

        if url.is_empty() && url_with_placeholders.is_empty() {
            return Err(PluginError::InvalidInput(
                "Enter a Base URL or a Template URL with {} placeholders".into(),
            ));
        }

        let mut config = self.load_and_cache(ctx);
        if let Some(old_id) = item_id
            && old_id != leader
        {
            config.shortcuts.remove(old_id);
        }

        config.shortcuts.insert(
            leader.clone(),
            Quicklink {
                name,
                description,
                url,
                url_with_placeholders,
            },
        );

        self.save_config(ctx, &config)?;
        Ok(vec![
            Effect::ReloadCommands,
            Effect::hud(format!("Saved quicklink `{leader}`")),
        ])
    }

    fn delete_collection_item(
        &self,
        item_id: &str,
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        let mut config = self.load_and_cache(ctx);
        if config.shortcuts.remove(item_id).is_some() {
            self.save_config(ctx, &config)?;
            Ok(vec![
                Effect::ReloadCommands,
                Effect::hud(format!("Deleted quicklink `{item_id}`")),
            ])
        } else {
            Err(PluginError::NotFound(format!("quicklink `{item_id}`")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_base_and_placeholder_urls() {
        let link = Quicklink {
            name: "Google".into(),
            description: String::new(),
            url: "https://www.google.com/".into(),
            url_with_placeholders: "https://www.google.com/search?q={}".into(),
        };

        assert_eq!(
            link.resolve_url(&[]),
            Some("https://www.google.com/".into())
        );
        assert_eq!(
            link.resolve_url(&["rust gpui".into()]),
            Some("https://www.google.com/search?q=rust%20gpui".into())
        );
        assert_eq!(link.resolve_url(&["".into()]), None);
    }

    #[test]
    fn resolves_multi_placeholder_path_urls() {
        let link = Quicklink {
            name: "GitHub".into(),
            description: String::new(),
            url: "https://github.com/".into(),
            url_with_placeholders: "https://github.com/{}/{}".into(),
        };

        assert_eq!(link.placeholder_count(), 2);
        assert_eq!(link.resolve_url(&["gpui-ce".into()]), None);
        assert_eq!(
            link.resolve_url(&["gpui-ce".into(), "gpui-ce".into()]),
            Some("https://github.com/gpui-ce/gpui-ce".into())
        );
    }

    #[test]
    fn settings_schema_and_crud_roundtrip() {
        let temp_dir = std::env::temp_dir().join(format!(
            "shortcut-ql-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&temp_dir);
        let ctx = PluginContext::new(temp_dir.clone(), PLUGIN_ID);
        let plugin = QuicklinksPlugin::new();

        let mut values = BTreeMap::new();
        values.insert("leader".into(), "rs".into());
        values.insert("name".into(), "Rust Docs".into());
        values.insert("url".into(), "https://docs.rs/".into());
        values.insert(
            "url_with_placeholders".into(),
            "https://docs.rs/releases/search?query={}".into(),
        );

        let effects = plugin.upsert_collection_item(None, &values, &ctx).unwrap();
        assert!(effects.contains(&Effect::ReloadCommands));

        let schema = plugin.settings_schema(&ctx).unwrap();
        let items = schema.collection.unwrap().items;
        assert!(items.iter().any(|i| i.id == "rs"));

        plugin.delete_collection_item("rs", &ctx).unwrap();
        let items_after = plugin.settings_schema(&ctx).unwrap().collection.unwrap().items;
        assert!(!items_after.iter().any(|i| i.id == "rs"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
