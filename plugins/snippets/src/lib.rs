use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, RwLock};

use serde::{Deserialize, Serialize};
use shortcut_sdk::{
    Accessory, Action, ArgumentSpec, CollectionFieldSpec, CollectionItem, CollectionSchema,
    CommandMode, CommandSpec, DetailView, Effect, ListItem, ListView, MetadataItem, Plugin,
    PluginContext, PluginError, PluginMetadata, PluginResult, PluginSettingsSchema, Preview, View,
};

const PLUGIN_ID: &str = "snippets";
const EXPAND_PREFIX: &str = "expand:";
const CMD_LIST: &str = "manage";
const CMD_CONFIGURE: &str = "configure";
const CMD_RELOAD: &str = "reload";

/// A reusable text template (single-line or multiline) supporting 0..N placeholders.
///
/// Supported template syntax:
/// - `{}` — positional placeholder (asked in order; labeled `text` if 1, `arg 1`, `arg 2`, ... if multiple)
/// - `{name}` — named placeholder (deduplicated by first appearance; repeating `{name}` reuses the value)
/// - `{clipboard}` — dynamic token substituted with the current OS clipboard contents on execution
/// - `{{` / `}}` — escaped literal braces
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Snippet {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub template: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Literal(String),
    Arg(usize),
    Clipboard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTemplate {
    segments: Vec<Segment>,
    pub arg_names: Vec<String>,
    pub uses_clipboard: bool,
}

impl ParsedTemplate {
    pub fn parse(template: &str) -> Self {
        let mut segments = Vec::new();
        let mut raw_tokens: Vec<(bool, String)> = Vec::new(); // (is_positional, name)
        let mut literal = String::new();
        let mut uses_clipboard = false;

        let chars: Vec<char> = template.chars().collect();
        let mut i = 0;

        while i < chars.len() {
            match chars[i] {
                '{' => {
                    if i + 1 < chars.len() && chars[i + 1] == '{' {
                        literal.push('{');
                        i += 2;
                        continue;
                    }
                    // Look for matching closing brace on the same line without nested '{'
                    let mut j = i + 1;
                    let mut valid = false;
                    while j < chars.len() {
                        let ch = chars[j];
                        if ch == '}' {
                            valid = true;
                            break;
                        }
                        if ch == '{' || ch == '\n' || ch == '\r' {
                            break;
                        }
                        j += 1;
                    }

                    if valid {
                        let inner: String = chars[i + 1..j].iter().collect();
                        let trimmed = inner.trim();
                        if !literal.is_empty() {
                            segments.push(Segment::Literal(std::mem::take(&mut literal)));
                        }

                        if trimmed.eq_ignore_ascii_case("clipboard") {
                            uses_clipboard = true;
                            segments.push(Segment::Clipboard);
                        } else if trimmed.is_empty() {
                            let idx = raw_tokens.len();
                            raw_tokens.push((true, String::new()));
                            segments.push(Segment::Arg(idx));
                        } else if let Some(existing_idx) = raw_tokens
                            .iter()
                            .position(|(is_pos, name)| !*is_pos && name == trimmed)
                        {
                            segments.push(Segment::Arg(existing_idx));
                        } else {
                            let idx = raw_tokens.len();
                            raw_tokens.push((false, trimmed.to_string()));
                            segments.push(Segment::Arg(idx));
                        }
                        i = j + 1;
                    } else {
                        literal.push('{');
                        i += 1;
                    }
                }
                '}' => {
                    if i + 1 < chars.len() && chars[i + 1] == '}' {
                        literal.push('}');
                        i += 2;
                    } else {
                        literal.push('}');
                        i += 1;
                    }
                }
                ch => {
                    literal.push(ch);
                    i += 1;
                }
            }
        }

        if !literal.is_empty() {
            segments.push(Segment::Literal(literal));
        }

        let positional_total = raw_tokens.iter().filter(|(is_pos, _)| *is_pos).count();
        let mut positional_seen = 0usize;
        let arg_names = raw_tokens
            .into_iter()
            .map(|(is_pos, name)| {
                if is_pos {
                    positional_seen += 1;
                    if positional_total == 1 {
                        "text".to_string()
                    } else {
                        format!("arg {positional_seen}")
                    }
                } else {
                    name
                }
            })
            .collect();

        Self {
            segments,
            arg_names,
            uses_clipboard,
        }
    }

    pub fn arg_count(&self) -> usize {
        self.arg_names.len()
    }

    /// Expands the template into its final multiline string, returning `None` if any required
    /// user argument is missing or blank.
    pub fn render(&self, args: &[String], clipboard: Option<&str>) -> Option<String> {
        let count = self.arg_count();
        if count > 0 {
            if args.len() < count {
                return None;
            }
            if args.iter().take(count).any(|a| a.trim().is_empty()) {
                return None;
            }
        }

        let mut out = String::new();
        for seg in &self.segments {
            match seg {
                Segment::Literal(lit) => out.push_str(lit),
                Segment::Arg(idx) => {
                    if let Some(val) = args.get(*idx) {
                        out.push_str(val.trim());
                    }
                }
                Segment::Clipboard => {
                    if let Some(clip) = clipboard {
                        out.push_str(clip);
                    }
                }
            }
        }
        Some(out)
    }

    /// Renders a compact single-line preview with `↵` newline markers and placeholder indicators.
    pub fn preview_single_line(&self, args: &[String]) -> String {
        let mut out = String::new();
        for seg in &self.segments {
            match seg {
                Segment::Literal(lit) => out.push_str(lit),
                Segment::Arg(idx) => {
                    if let Some(val) = args.get(*idx).filter(|v| !v.trim().is_empty()) {
                        out.push_str(val.trim());
                    } else {
                        let label = self.arg_names.get(*idx).map(String::as_str).unwrap_or("");
                        out.push('{');
                        out.push_str(label);
                        out.push('}');
                    }
                }
                Segment::Clipboard => out.push_str("[clipboard]"),
            }
        }
        flatten_for_preview(&out)
    }
}

impl Snippet {
    pub fn parse(&self) -> ParsedTemplate {
        ParsedTemplate::parse(&self.template)
    }

    pub fn display_name<'a>(&'a self, leader: &'a str) -> &'a str {
        if self.name.trim().is_empty() {
            leader
        } else {
            &self.name
        }
    }

    pub fn single_line_summary(&self) -> String {
        if !self.description.trim().is_empty() {
            return self.description.trim().to_string();
        }
        flatten_for_preview(&self.template)
    }
}

fn flatten_for_preview(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ↵ ")
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SnippetsConfig {
    #[serde(default)]
    pub snippets: BTreeMap<String, Snippet>,
}

impl SnippetsConfig {
    fn starter_defaults() -> Self {
        let mut snippets = BTreeMap::new();
        snippets.insert(
            "en".into(),
            Snippet {
                name: "Translate to English".into(),
                description: "AI prompt to translate text into natural English".into(),
                template: "Translate the following text into natural, fluent English. Preserve the original tone and formatting:\n\n{text}".into(),
            },
        );
        snippets.insert(
            "tr".into(),
            Snippet {
                name: "Translate to Language".into(),
                description: "AI prompt to translate into any target language".into(),
                template: "Translate the following text into {language}. Keep it natural and faithful to the original meaning:\n\n{text}".into(),
            },
        );
        snippets.insert(
            "rev".into(),
            Snippet {
                name: "Revise Paragraph (Clipboard)".into(),
                description: "Wrap clipboard text in an AI editing prompt".into(),
                template: "Revise the following text for clarity, flow, and conciseness while keeping my voice. Show the revised version first, followed by brief notes on key changes:\n\n{clipboard}".into(),
            },
        );
        snippets.insert(
            "sum".into(),
            Snippet {
                name: "Summarize Key Points".into(),
                description: "AI prompt for concise bullet takeaways".into(),
                template: "Summarize the following into concise bullet points highlighting the main takeaways and any action items:\n\n{text}".into(),
            },
        );
        Self { snippets }
    }
}

#[derive(Debug, Clone)]
struct LastClipboardExpansion {
    expanded: String,
    original_clipboard: String,
}

/// Curated native plugin for reusable multiline text & AI prompt snippets.
pub struct SnippetsPlugin {
    cache: RwLock<SnippetsConfig>,
    /// Tracks the last `{clipboard}` snippet output so running a `{clipboard}` snippet twice
    /// (or switching snippets without re-copying) reuses the original clipboard text instead of
    /// nesting the previous snippet prompt inside itself.
    last_clipboard_expansion: Mutex<Option<LastClipboardExpansion>>,
}

impl Default for SnippetsPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl SnippetsPlugin {
    pub fn new() -> Self {
        Self {
            cache: RwLock::new(SnippetsConfig::default()),
            last_clipboard_expansion: Mutex::new(None),
        }
    }

    /// Resolves `{clipboard}` text while preventing recursive self-wrapping when a `{clipboard}`
    /// snippet is invoked twice in a row before the user copies something new.
    fn resolve_clipboard_input(&self, current_clipboard: String) -> String {
        let guard = self
            .last_clipboard_expansion
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(last) = guard.as_ref()
            && last.expanded == current_clipboard
        {
            return last.original_clipboard.clone();
        }
        current_clipboard
    }

    fn remember_clipboard_expansion(&self, original_clipboard: String, expanded: String) {
        let mut guard = self
            .last_clipboard_expansion
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = Some(LastClipboardExpansion {
            expanded,
            original_clipboard,
        });
    }

    pub fn config_path(ctx: &PluginContext) -> PathBuf {
        ctx.config_dir.join("snippets.json")
    }

    fn load_and_cache(&self, ctx: &PluginContext) -> SnippetsConfig {
        let path = Self::config_path(ctx);
        let config = load_or_initialize_config(&path);
        if let Ok(mut guard) = self.cache.write() {
            *guard = config.clone();
        }
        config
    }

    fn current_config(&self, ctx: &PluginContext) -> SnippetsConfig {
        if let Ok(guard) = self.cache.read()
            && !guard.snippets.is_empty()
        {
            return guard.clone();
        }
        self.load_and_cache(ctx)
    }

    fn save_config(&self, ctx: &PluginContext, config: &SnippetsConfig) -> PluginResult<()> {
        let path = Self::config_path(ctx);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| PluginError::Runtime(format!("create config dir failed: {err}")))?;
        }
        let json = serde_json::to_string_pretty(config)
            .map_err(|err| PluginError::Runtime(format!("serialize snippets failed: {err}")))?;
        std::fs::write(&path, json)
            .map_err(|err| PluginError::Runtime(format!("write snippets failed: {err}")))?;
        if let Ok(mut guard) = self.cache.write() {
            *guard = config.clone();
        }
        Ok(())
    }

    fn build_list_view(&self, config: &SnippetsConfig) -> View {
        let items = config
            .snippets
            .iter()
            .map(|(leader, snippet)| {
                let parsed = snippet.parse();
                let arg_count = parsed.arg_count();

                let mut item = ListItem::new(leader.clone(), snippet.display_name(leader))
                    .icon("¶")
                    .subtitle(snippet.single_line_summary())
                    .accessory(Accessory::Tag(leader.clone()))
                    .keywords([
                        leader.clone(),
                        snippet.name.clone(),
                        snippet.description.clone(),
                        snippet.template.clone(),
                    ]);

                if arg_count > 0 {
                    item = item.accessory(Accessory::Text(format!(
                        "{arg_count} arg{}",
                        if arg_count == 1 { "" } else { "s" }
                    )));
                } else if parsed.uses_clipboard {
                    item = item.accessory(Accessory::Text("clipboard".into()));
                }

                let mut actions = Vec::new();
                if arg_count == 0 {
                    actions.push(
                        Action::callback(
                            "copy_expanded",
                            "Copy Snippet",
                            CMD_LIST,
                            Some(leader.clone()),
                            None,
                        )
                        .shortcut("Enter"),
                    );
                }

                actions.push(
                    Action::direct(
                        "inspect",
                        "Inspect Snippet",
                        vec![Effect::push_view(build_detail_view(leader, snippet))],
                    )
                    .shortcut(if arg_count == 0 { "⌘I" } else { "Enter" }),
                );

                actions.push(
                    Action::direct(
                        "copy_template",
                        "Copy Raw Template",
                        vec![
                            Effect::copy(snippet.template.clone()),
                            Effect::hud(format!("Copied `{leader}` template")),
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
                        "Delete Snippet",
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
            ListView::new("Snippets", items)
                .search_placeholder("Filter snippets by name, leader, or template...")
                .empty_state(
                    "No snippets yet",
                    "Open Settings (⌘,) → Plugins → Snippets to create your first template",
                ),
        )
    }
}

fn build_detail_view(leader: &str, snippet: &Snippet) -> View {
    let parsed = snippet.parse();
    let line_count = snippet.template.lines().count().max(1);
    let placeholder_summary = if parsed.arg_names.is_empty() && !parsed.uses_clipboard {
        "None (static text)".to_string()
    } else {
        let mut parts: Vec<String> = parsed.arg_names.iter().map(|n| format!("{{{n}}}")).collect();
        if parsed.uses_clipboard {
            parts.push("{clipboard}".to_string());
        }
        parts.join(", ")
    };

    let mut body = String::new();
    if !snippet.description.trim().is_empty() {
        body.push_str(snippet.description.trim());
        body.push_str("\n\n");
    }
    body.push_str(&snippet.template);

    let actions = vec![
        Action::direct(
            "copy_template",
            "Copy Template",
            vec![
                Effect::copy(snippet.template.clone()),
                Effect::hud(format!("Copied `{leader}` template")),
                Effect::HideWindow,
            ],
        )
        .shortcut("Enter"),
        Action::direct(
            "configure",
            "Edit in Settings",
            vec![Effect::open_settings(Some(PLUGIN_ID))],
        )
        .shortcut("⌘E"),
    ];

    View::Detail(
        DetailView::new(snippet.display_name(leader), body)
            .subtitle(format!("Leader key: {leader}"))
            .metadata(vec![
                MetadataItem::new("Leader", leader),
                MetadataItem::new("Placeholders", placeholder_summary),
                MetadataItem::new("Lines", line_count.to_string()),
                MetadataItem::new("Characters", snippet.template.chars().count().to_string()),
            ])
            .actions(actions),
    )
}

fn load_or_initialize_config(path: &Path) -> SnippetsConfig {
    if let Ok(raw) = std::fs::read_to_string(path)
        && let Ok(parsed) = serde_json::from_str::<SnippetsConfig>(&raw)
    {
        return parsed;
    }

    let initial = SnippetsConfig::starter_defaults();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&initial) {
        let _ = std::fs::write(path, json);
    }
    initial
}

fn read_system_clipboard() -> Option<String> {
    #[cfg(target_os = "macos")]
    let output = Command::new("pbpaste")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;

    #[cfg(target_os = "linux")]
    let output = Command::new("wl-paste")
        .arg("--no-newline")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;

    #[cfg(target_os = "windows")]
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", "Get-Clipboard"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;

    if output.status.success() {
        String::from_utf8(output.stdout).ok()
    } else {
        None
    }
}

impl Plugin for SnippetsPlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            id: PLUGIN_ID.into(),
            name: "Snippets".into(),
            description: "Reusable multiline text & AI prompt templates with placeholders".into(),
            version: "0.1.0".into(),
            author: Some("shortcut".into()),
        }
    }

    fn commands(&self, ctx: &PluginContext) -> Vec<CommandSpec> {
        let config = self.load_and_cache(ctx);
        let mut commands = Vec::with_capacity(config.snippets.len() + 3);

        for (leader, snippet) in &config.snippets {
            let parsed = snippet.parse();
            let arguments: Vec<ArgumentSpec> = parsed
                .arg_names
                .iter()
                .map(|name| ArgumentSpec::required(name.clone(), format!("{name}...")))
                .collect();
            let has_args = !arguments.is_empty();

            commands.push(
                CommandSpec::new(
                    format!("{EXPAND_PREFIX}{leader}"),
                    snippet.display_name(leader),
                )
                .leader(leader.clone())
                .subtitle(snippet.single_line_summary())
                .icon("¶")
                .keywords([
                    leader.clone(),
                    snippet.name.clone(),
                    snippet.description.clone(),
                    "snippet".to_string(),
                    "prompt".to_string(),
                ])
                .arguments(arguments)
                .can_run_without_args(!has_args),
            );
        }

        commands.push(
            CommandSpec::new(CMD_LIST, "Snippets")
                .leader("sn")
                .subtitle("Browse saved text & AI prompt snippets")
                .icon("¶")
                .keywords(["templates", "prompts", "text", "ai", "snippets"])
                .mode(CommandMode::View),
        );

        commands.push(
            CommandSpec::new(CMD_CONFIGURE, "Configure Snippets")
                .subtitle("Create, edit, or delete text snippets in Settings")
                .icon("⚙")
                .keywords(["preferences", "settings", "edit", "add", "snippets", "prompt"]),
        );

        commands.push(
            CommandSpec::new(CMD_RELOAD, "Reload Snippets")
                .subtitle("Re-index saved snippets")
                .icon("↻")
                .keywords(["refresh", "sync", "snippets"]),
        );

        commands
    }

    fn preview(
        &self,
        command_id: &str,
        args: &[String],
        ctx: &PluginContext,
    ) -> Option<Preview> {
        let leader = command_id.strip_prefix(EXPAND_PREFIX)?;
        let config = self.current_config(ctx);
        let snippet = config.snippets.get(leader)?;

        let parsed = snippet.parse();
        let count = parsed.arg_count();
        let ready = if count == 0 {
            true
        } else {
            args.len() >= count && args.iter().take(count).all(|a| !a.trim().is_empty())
        };
        let detail = parsed.preview_single_line(args);

        let hint = if args.is_empty() {
            if ready && parsed.uses_clipboard {
                Some("Enter copy (uses clipboard)".to_string())
            } else if ready {
                Some("Enter copy".to_string())
            } else {
                Some("Space/Tab to fill placeholder".to_string())
            }
        } else if ready {
            Some("Enter copy".to_string())
        } else if count <= 1 {
            Some("Type value  ·  Backspace back".to_string())
        } else {
            let filled = args.iter().filter(|a| !a.trim().is_empty()).count();
            let remaining = count.saturating_sub(filled);
            Some(format!("Tab for next ({remaining} left)"))
        };

        let mut preview = Preview::new(snippet.display_name(leader), detail, ready);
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
        if let Some(leader) = command_id.strip_prefix(EXPAND_PREFIX) {
            let config = self.current_config(ctx);
            let snippet = config
                .snippets
                .get(leader)
                .ok_or_else(|| PluginError::NotFound(format!("snippet `{leader}`")))?;

            let parsed = snippet.parse();
            let clipboard = if parsed.uses_clipboard {
                let raw = read_system_clipboard().unwrap_or_default();
                Some(self.resolve_clipboard_input(raw))
            } else {
                None
            };

            let expanded = parsed
                .render(args, clipboard.as_deref())
                .ok_or_else(|| {
                    PluginError::InvalidInput("please fill all required placeholders".into())
                })?;

            if let Some(original_clip) = clipboard {
                self.remember_clipboard_expansion(original_clip, expanded.clone());
            }

            return Ok(vec![
                Effect::copy(expanded),
                Effect::hud(format!("Copied \"{}\"", snippet.display_name(leader))),
                Effect::HideWindow,
            ]);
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
                    Effect::hud("Snippets reloaded"),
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
        if command_id == CMD_LIST {
            let leader = item_id
                .ok_or_else(|| PluginError::InvalidInput("missing snippet key".into()))?;
            match action_id {
                "copy_expanded" => {
                    let config = self.load_and_cache(ctx);
                    let snippet = config
                        .snippets
                        .get(leader)
                        .ok_or_else(|| PluginError::NotFound(format!("snippet `{leader}`")))?;
                    let parsed = snippet.parse();
                    let clipboard = if parsed.uses_clipboard {
                        let raw = read_system_clipboard().unwrap_or_default();
                        Some(self.resolve_clipboard_input(raw))
                    } else {
                        None
                    };
                    let text = parsed
                        .render(&[], clipboard.as_deref())
                        .unwrap_or_else(|| snippet.template.clone());
                    if let Some(original_clip) = clipboard {
                        self.remember_clipboard_expansion(original_clip, text.clone());
                    }
                    return Ok(vec![
                        Effect::copy(text),
                        Effect::hud(format!("Copied \"{}\"", snippet.display_name(leader))),
                        Effect::HideWindow,
                    ]);
                }
                "delete" => {
                    let mut config = self.load_and_cache(ctx);
                    if config.snippets.remove(leader).is_some() {
                        self.save_config(ctx, &config)?;
                        let refreshed = self.build_list_view(&config);
                        return Ok(vec![
                            Effect::ReloadCommands,
                            Effect::replace_view(refreshed),
                            Effect::hud(format!("Deleted snippet `{leader}`")),
                        ]);
                    }
                    return Err(PluginError::NotFound(format!("snippet `{leader}`")));
                }
                _ => {}
            }
        }

        Err(PluginError::Unsupported(format!(
            "unsupported action `{action_id}` on `{command_id}`"
        )))
    }

    fn settings_schema(&self, ctx: &PluginContext) -> Option<PluginSettingsSchema> {
        let config = self.load_and_cache(ctx);
        let items = config
            .snippets
            .into_iter()
            .map(|(leader, snippet)| {
                let mut values = BTreeMap::new();
                values.insert("leader".into(), leader.clone());
                values.insert("name".into(), snippet.name);
                values.insert("description".into(), snippet.description);
                values.insert("template".into(), snippet.template);
                CollectionItem { id: leader, values }
            })
            .collect();

        Some(PluginSettingsSchema {
            fields: Vec::new(),
            collection: Some(CollectionSchema {
                title: "Saved Snippets".into(),
                item_label: "Snippet".into(),
                fields: vec![
                    CollectionFieldSpec::new("leader", "Leader Key", "e.g. en, rev, sum")
                        .required()
                        .badge(),
                    CollectionFieldSpec::new("name", "Name", "e.g. Translate to English").title(),
                    CollectionFieldSpec::new(
                        "description",
                        "Description",
                        "Optional short note",
                    ),
                    CollectionFieldSpec::new(
                        "template",
                        "Template ({}, {name}, or {clipboard})",
                        "Translate the following into {language}:\n\n{text}",
                    )
                    .required()
                    .subtitle()
                    .multiline(),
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
        let template = values.get("template").cloned().unwrap_or_default();
        if template.trim().is_empty() {
            return Err(PluginError::InvalidInput("Template text is required".into()));
        }

        let mut config = self.load_and_cache(ctx);
        if let Some(old_id) = item_id
            && old_id != leader
        {
            config.snippets.remove(old_id);
        }

        config.snippets.insert(
            leader.clone(),
            Snippet {
                name,
                description,
                template,
            },
        );

        self.save_config(ctx, &config)?;
        Ok(vec![
            Effect::ReloadCommands,
            Effect::hud(format!("Saved snippet `{leader}`")),
        ])
    }

    fn delete_collection_item(
        &self,
        item_id: &str,
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        let mut config = self.load_and_cache(ctx);
        if config.snippets.remove(item_id).is_some() {
            self.save_config(ctx, &config)?;
            Ok(vec![
                Effect::ReloadCommands,
                Effect::hud(format!("Deleted snippet `{item_id}`")),
            ])
        } else {
            Err(PluginError::NotFound(format!("snippet `{item_id}`")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_static_multiline_snippet() {
        let parsed = ParsedTemplate::parse("Hello,\n\nThanks for reaching out!\nBest,\nAlex");
        assert_eq!(parsed.arg_count(), 0);
        assert!(!parsed.uses_clipboard);
        assert_eq!(
            parsed.render(&[], None).as_deref(),
            Some("Hello,\n\nThanks for reaching out!\nBest,\nAlex")
        );
    }

    #[test]
    fn renders_positional_placeholders() {
        let single = ParsedTemplate::parse("Translate to English:\n\n{}");
        assert_eq!(single.arg_names, vec!["text"]);
        assert_eq!(single.render(&[], None), None);
        assert_eq!(
            single.render(&["bonjour".into()], None).as_deref(),
            Some("Translate to English:\n\nbonjour")
        );

        let multi = ParsedTemplate::parse("Compare {} and {} in a table.");
        assert_eq!(multi.arg_names, vec!["arg 1", "arg 2"]);
        assert_eq!(multi.render(&["Rust".into()], None), None);
        assert_eq!(
            multi.render(&["Rust".into(), "Go".into()], None).as_deref(),
            Some("Compare Rust and Go in a table.")
        );
    }

    #[test]
    fn deduplicates_named_placeholders_and_preserves_escaped_braces() {
        let parsed = ParsedTemplate::parse(
            "Explain {topic} simply.\nReturn JSON like {{\"summary\": \"...\"}} about {topic} in {language}.",
        );
        assert_eq!(parsed.arg_names, vec!["topic", "language"]);
        assert_eq!(
            parsed
                .render(&["ownership".into(), "English".into()], None)
                .as_deref(),
            Some("Explain ownership simply.\nReturn JSON like {\"summary\": \"...\"} about ownership in English.")
        );
    }

    #[test]
    fn substitutes_clipboard_token() {
        let parsed = ParsedTemplate::parse("Revise this:\n\n{clipboard}");
        assert_eq!(parsed.arg_count(), 0);
        assert!(parsed.uses_clipboard);
        assert_eq!(parsed.preview_single_line(&[]), "Revise this: ↵ [clipboard]");
        assert_eq!(
            parsed.render(&[], Some("Line 1\nLine 2")).as_deref(),
            Some("Revise this:\n\nLine 1\nLine 2")
        );
    }

    #[test]
    fn reusing_clipboard_snippet_does_not_nest_previous_output() {
        let plugin = SnippetsPlugin::new();
        let rev = ParsedTemplate::parse("Revise:\n\n{clipboard}");
        let en = ParsedTemplate::parse("Translate:\n\n{clipboard}");

        // First run wraps original clipboard text
        let clip1 = plugin.resolve_clipboard_input("Hello world".into());
        let out1 = rev.render(&[], Some(&clip1)).unwrap();
        plugin.remember_clipboard_expansion(clip1, out1.clone());
        assert_eq!(out1, "Revise:\n\nHello world");

        // Second run with same clipboard (now containing `out1`) unwraps back to original
        let clip2 = plugin.resolve_clipboard_input(out1);
        let out2 = rev.render(&[], Some(&clip2)).unwrap();
        plugin.remember_clipboard_expansion(clip2, out2.clone());
        assert_eq!(out2, "Revise:\n\nHello world");

        // Switching to another `{clipboard}` snippet also uses the original text cleanly
        let clip3 = plugin.resolve_clipboard_input(out2);
        let out3 = en.render(&[], Some(&clip3)).unwrap();
        plugin.remember_clipboard_expansion(clip3, out3.clone());
        assert_eq!(out3, "Translate:\n\nHello world");

        // Copying new text naturally replaces the original clipboard input
        let clip4 = plugin.resolve_clipboard_input("Brand new text".into());
        let out4 = en.render(&[], Some(&clip4)).unwrap();
        assert_eq!(out4, "Translate:\n\nBrand new text");
    }

    #[test]
    fn settings_schema_and_crud_roundtrip() {
        let temp_dir = std::env::temp_dir().join(format!(
            "shortcut-snippets-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&temp_dir);
        let ctx = PluginContext::new(temp_dir.clone(), PLUGIN_ID);
        let plugin = SnippetsPlugin::new();

        let mut values = BTreeMap::new();
        values.insert("leader".into(), "fix".into());
        values.insert("name".into(), "Fix Grammar".into());
        values.insert(
            "template".into(),
            "Fix grammar and spelling:\n\n{text}".into(),
        );

        let effects = plugin.upsert_collection_item(None, &values, &ctx).unwrap();
        assert!(effects.contains(&Effect::ReloadCommands));

        let schema = plugin.settings_schema(&ctx).unwrap();
        let collection = schema.collection.unwrap();
        assert!(collection.fields.iter().any(|f| f.key == "template" && f.multiline));
        assert!(collection.items.iter().any(|i| i.id == "fix"));

        // Execute with inline argument
        let run_effects = plugin
            .execute("expand:fix", &["helo wrld".into()], &ctx)
            .unwrap();
        assert!(run_effects.contains(&Effect::copy("Fix grammar and spelling:\n\nhelo wrld")));

        plugin.delete_collection_item("fix", &ctx).unwrap();
        let after = plugin.settings_schema(&ctx).unwrap().collection.unwrap().items;
        assert!(!after.iter().any(|i| i.id == "fix"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
