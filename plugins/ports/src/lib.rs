//! Ports: see every server listening on your Mac, what project it belongs to, and open,
//! copy, or stop it in a keystroke.
//!
//! - `port` lists listeners grouped dev-first, with framework detection, project + git branch,
//!   uptime, memory, and a `LAN` tag for anything reachable from your network.
//! - `kp <port>` stops whatever holds a port, with a live preview of what will be stopped.
//! - `lh <port>` opens `http://localhost:<port>` and previews what is serving it.

mod detect;
mod scan;
mod signal;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use shortcut_sdk::{
    Accessory, Action, ArgumentSpec, CommandMode, CommandSpec, DetailView, Effect, ListItem,
    ListView, MetadataItem, Plugin, PluginContext, PluginError, PluginMetadata, PluginNotice,
    PluginResult, PluginSettingsSchema, Preview, SettingField, SettingFieldKind, View,
};

pub use detect::Kind;
pub use scan::PortEntry;

const PLUGIN_ID: &str = "ports";
const CMD_LIST: &str = "ports";
const CMD_STOP_PORT: &str = "stop-port";
const CMD_OPEN_PORT: &str = "open-port";

const SETTING_SHOW_APPS: &str = "show_apps";
const SETTING_SHOW_SYSTEM: &str = "show_system";
const SETTING_HOST: &str = "host";

const HIDDEN_ROW_ID: &str = "__hidden";
const DETAIL_PAYLOAD: &str = "detail";

/// How long a graceful stop may block the launcher before finishing in the background.
const TERM_WAIT: Duration = Duration::from_millis(700);
/// Total grace period before a stubborn process is escalated to `SIGKILL`.
const TERM_GRACE: Duration = Duration::from_secs(5);
const KILL_WAIT: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PortsConfig {
    #[serde(default)]
    show_apps: bool,
    #[serde(default)]
    show_system: bool,
    #[serde(default = "default_host")]
    host: String,
}

fn default_host() -> String {
    "localhost".into()
}

impl Default for PortsConfig {
    fn default() -> Self {
        Self {
            show_apps: false,
            show_system: false,
            host: default_host(),
        }
    }
}

impl PortsConfig {
    fn shows(&self, kind: Kind) -> bool {
        match kind {
            Kind::App => self.show_apps,
            Kind::System => self.show_system,
            _ => true,
        }
    }
}

#[derive(Default)]
struct State {
    loaded: bool,
    config: PortsConfig,
}

pub struct PortsPlugin {
    state: Mutex<State>,
    /// Temporarily reveals hidden app & system ports for the current list session.
    show_all: AtomicBool,
    notices: Arc<Mutex<Vec<PluginNotice>>>,
}

impl Default for PortsPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl PortsPlugin {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State::default()),
            show_all: AtomicBool::new(false),
            notices: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn config_path(ctx: &PluginContext) -> PathBuf {
        ctx.config_dir.join("ports.json")
    }

    fn config(&self, ctx: &PluginContext) -> PortsConfig {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.loaded {
            state.config = std::fs::read_to_string(Self::config_path(ctx))
                .ok()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_default();
            state.loaded = true;
        }
        state.config.clone()
    }

    fn update_config(
        &self,
        ctx: &PluginContext,
        apply: impl FnOnce(&mut PortsConfig),
    ) -> PluginResult<PortsConfig> {
        let mut config = self.config(ctx);
        apply(&mut config);
        let path = Self::config_path(ctx);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| PluginError::Runtime(format!("failed to create config dir: {e}")))?;
        }
        let body = serde_json::to_string_pretty(&config)
            .map_err(|e| PluginError::Runtime(format!("failed to serialize config: {e}")))?;
        std::fs::write(&path, body)
            .map_err(|e| PluginError::Runtime(format!("failed to write ports.json: {e}")))?;
        self.state.lock().unwrap_or_else(|e| e.into_inner()).config = config.clone();
        Ok(config)
    }

    fn list_view(&self, ctx: &PluginContext) -> PluginResult<View> {
        let entries = scan::snapshot().map_err(PluginError::Runtime)?;
        Ok(build_list_view(
            &entries,
            &self.config(ctx),
            self.show_all.load(Ordering::Relaxed),
        ))
    }

    fn find_entry(id: &str) -> PluginResult<Option<PortEntry>> {
        let (_, port) = parse_entry_id(id)?;
        let entries = scan::snapshot_port(port).map_err(PluginError::Runtime)?;
        Ok(entries.into_iter().find(|e| e.id() == id))
    }

    /// Signals the process behind `entry`, waiting briefly so the HUD can report the outcome.
    fn stop(&self, entry: &PortEntry, force: bool) -> PluginResult<String> {
        if entry.kind() == Kind::System {
            return Err(PluginError::Unsupported(format!(
                "{} is a macOS service and can't be stopped here",
                entry.detection.label
            )));
        }
        if entry.pid == std::process::id() {
            return Err(PluginError::Unsupported(
                "Shortcut can't stop itself".into(),
            ));
        }
        if !scan::still_listening(entry.pid, entry.port) {
            return Ok(format!("Nothing is listening on :{} anymore", entry.port));
        }

        let name = format!("{} on :{}", entry.detection.label, entry.port);
        let sig = if force {
            signal::SIGKILL
        } else {
            signal::SIGTERM
        };
        signal::send(entry.pid, sig).map_err(|err| {
            if err.kind() == std::io::ErrorKind::PermissionDenied {
                PluginError::Runtime(format!("Not allowed to stop {name}"))
            } else {
                PluginError::Runtime(format!("Failed to stop {name}: {err}"))
            }
        })?;

        if signal::wait_for_exit(entry.pid, if force { KILL_WAIT } else { TERM_WAIT }) {
            return Ok(if force {
                format!("Killed {name}")
            } else {
                format!("Stopped {name}")
            });
        }
        if force {
            return Ok(format!("Sent SIGKILL to {name}"));
        }

        // Still shutting down: finish in the background and escalate if it ignores SIGTERM.
        let pid = entry.pid;
        let pending = format!("Stopping {name}…");
        let notices = Arc::clone(&self.notices);
        std::thread::spawn(move || {
            let notice = if signal::wait_for_exit(pid, TERM_GRACE.saturating_sub(TERM_WAIT)) {
                PluginNotice::info(format!("Stopped {name}"), false)
            } else if signal::send(pid, signal::SIGKILL).is_ok()
                && signal::wait_for_exit(pid, KILL_WAIT)
            {
                PluginNotice::info(format!("Force-killed {name}"), false)
            } else {
                PluginNotice::error(format!("{name} is still running"), false)
            };
            notices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(notice);
        });
        Ok(pending)
    }

    fn port_preview(&self, command_id: &str, args: &[String], host: &str) -> Option<Preview> {
        let raw = args.first().map(|s| s.trim()).unwrap_or_default();
        let stopping = command_id == CMD_STOP_PORT;
        let Some(port) = parse_port(raw) else {
            let (title, hint) = if stopping {
                ("Stop Port", "Tab for port")
            } else {
                ("Open localhost", "Tab for port")
            };
            let detail = if raw.is_empty() {
                "Type a port number, e.g. 3000".to_string()
            } else {
                format!("`{raw}` isn't a valid port")
            };
            return Some(Preview::new(title, detail, false).hint(hint));
        };

        let entries = scan::snapshot_port(port).unwrap_or_default();
        let stoppable: Vec<&PortEntry> = entries
            .iter()
            .filter(|e| e.kind() != Kind::System)
            .collect();

        if stopping {
            let preview = match (stoppable.first(), entries.first()) {
                (Some(first), _) => {
                    let mut detail = describe_owner(first);
                    if stoppable.len() > 1 {
                        detail.push_str(&format!(" · +{} more", stoppable.len() - 1));
                    }
                    Preview::new(
                        format!("Stop {} on :{port}", first.detection.label),
                        detail,
                        true,
                    )
                    .hint("Enter to stop")
                }
                (None, Some(system)) => Preview::new(
                    format!("{} on :{port}", system.detection.label),
                    "macOS services can't be stopped from here",
                    false,
                ),
                (None, None) => Preview::new(
                    format!("Nothing on :{port}"),
                    "No process is listening on this port",
                    false,
                ),
            };
            return Some(preview);
        }

        let detail = match entries.first() {
            Some(entry) => describe_owner(entry),
            None => "Nothing is listening here yet".to_string(),
        };
        Some(Preview::new(format!("Open {host}:{port}"), detail, true).hint("Enter to open"))
    }
}

impl Plugin for PortsPlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            id: PLUGIN_ID.into(),
            name: "Ports".into(),
            description: "See, open, and stop the servers listening on your Mac".into(),
            version: "0.1.0".into(),
            author: Some("shortcut".into()),
        }
    }

    fn commands(&self, _ctx: &PluginContext) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(CMD_LIST, "Ports")
                .subtitle("Listening servers with project, uptime, and memory")
                .leader("port")
                .icon("plug")
                .keywords([
                    "ports",
                    "port",
                    "localhost",
                    "server",
                    "dev server",
                    "listening",
                    "lsof",
                    "network",
                ])
                .mode(CommandMode::View),
            CommandSpec::new(CMD_STOP_PORT, "Stop Port")
                .subtitle("Stop whatever is listening on a port")
                .leader("kp")
                .icon("plug")
                .keywords([
                    "kill",
                    "port",
                    "stop",
                    "free",
                    "address in use",
                    "eaddrinuse",
                ])
                .argument(ArgumentSpec::required("port", "Port"))
                .can_run_without_args(false),
            CommandSpec::new(CMD_OPEN_PORT, "Open localhost")
                .subtitle("Open a local port in your browser")
                .leader("lh")
                .icon("globe")
                .keywords(["localhost", "open", "port", "browser", "dev server"])
                .argument(ArgumentSpec::required("port", "Port"))
                .can_run_without_args(false),
        ]
    }

    fn preview(&self, command_id: &str, args: &[String], ctx: &PluginContext) -> Option<Preview> {
        match command_id {
            CMD_STOP_PORT | CMD_OPEN_PORT => {
                self.port_preview(command_id, args, &self.config(ctx).host)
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
            CMD_LIST => {
                self.show_all.store(false, Ordering::Relaxed);
                Ok(vec![Effect::push_view(self.list_view(ctx)?)])
            }
            CMD_STOP_PORT => {
                let port = required_port(args)?;
                let entries = scan::snapshot_port(port).map_err(PluginError::Runtime)?;
                let targets: Vec<&PortEntry> = entries
                    .iter()
                    .filter(|e| e.kind() != Kind::System)
                    .collect();
                if targets.is_empty() {
                    let message = if entries.is_empty() {
                        format!("Nothing is listening on :{port}")
                    } else {
                        format!("Only macOS services are listening on :{port}")
                    };
                    return Ok(vec![Effect::hud(message)]);
                }
                let mut messages = Vec::new();
                for entry in targets {
                    messages.push(self.stop(entry, false)?);
                }
                Ok(vec![Effect::HideWindow, Effect::hud(messages.join(" · "))])
            }
            CMD_OPEN_PORT => {
                let port = required_port(args)?;
                let host = self.config(ctx).host;
                Ok(vec![
                    Effect::open_url(format!("http://{host}:{port}")),
                    Effect::HideWindow,
                ])
            }
            _ => Err(PluginError::NotFound(format!("command `{command_id}`"))),
        }
    }

    fn action(
        &self,
        command_id: &str,
        action_id: &str,
        item_id: Option<&str>,
        payload: Option<&str>,
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        if command_id != CMD_LIST {
            return Err(PluginError::Unsupported(format!(
                "action `{action_id}` on `{command_id}`"
            )));
        }
        let from_detail = payload == Some(DETAIL_PAYLOAD);
        let config = self.config(ctx);

        match action_id {
            "refresh" => {
                if from_detail && let Some(id) = item_id {
                    return match Self::find_entry(id)? {
                        Some(entry) => Ok(vec![Effect::replace_view(build_detail_view(
                            &entry, &config,
                        ))]),
                        None => Ok(vec![
                            Effect::PopView,
                            Effect::replace_view(self.list_view(ctx)?),
                            Effect::hud("No longer listening"),
                        ]),
                    };
                }
                Ok(vec![Effect::replace_view(self.list_view(ctx)?)])
            }
            "show-all" => {
                self.show_all.store(true, Ordering::Relaxed);
                Ok(vec![Effect::replace_view(self.list_view(ctx)?)])
            }
            "details" => {
                let id = require_id(item_id)?;
                match Self::find_entry(id)? {
                    Some(entry) => Ok(vec![Effect::push_view(build_detail_view(&entry, &config))]),
                    None => Ok(vec![
                        Effect::replace_view(self.list_view(ctx)?),
                        Effect::hud("No longer listening"),
                    ]),
                }
            }
            "copy-lan" => {
                let id = require_id(item_id)?;
                let (_, port) = parse_entry_id(id)?;
                let host = scan::lan_host().ok_or_else(|| {
                    PluginError::Runtime("Couldn't find this Mac's network address".into())
                })?;
                let url = format!("http://{host}:{port}");
                Ok(vec![
                    Effect::copy(url.clone()),
                    Effect::HideWindow,
                    Effect::hud(format!("Copied {url}")),
                ])
            }
            "stop" | "kill" => {
                let id = require_id(item_id)?;
                let Some(entry) = Self::find_entry(id)? else {
                    return Ok(vec![
                        Effect::replace_view(self.list_view(ctx)?),
                        Effect::hud("Already stopped"),
                    ]);
                };
                let message = self.stop(&entry, action_id == "kill")?;
                let mut effects = Vec::new();
                if from_detail {
                    effects.push(Effect::PopView);
                }
                effects.push(Effect::replace_view(self.list_view(ctx)?));
                effects.push(Effect::hud(message));
                Ok(effects)
            }
            _ => Err(PluginError::NotFound(format!("action `{action_id}`"))),
        }
    }

    fn settings_schema(&self, ctx: &PluginContext) -> Option<PluginSettingsSchema> {
        let config = self.config(ctx);
        let toggle = |on: bool| if on { "true" } else { "false" }.to_string();
        Some(PluginSettingsSchema {
            fields: vec![
                SettingField {
                    key: SETTING_SHOW_APPS.into(),
                    label: "Show App Ports".into(),
                    description: Some(
                        "List servers run by regular apps, like Figma or Spotify".into(),
                    ),
                    value: toggle(config.show_apps),
                    kind: SettingFieldKind::Toggle,
                },
                SettingField {
                    key: SETTING_SHOW_SYSTEM.into(),
                    label: "Show macOS Services".into(),
                    description: Some(
                        "List built-in services, like AirPlay Receiver and Continuity".into(),
                    ),
                    value: toggle(config.show_system),
                    kind: SettingFieldKind::Toggle,
                },
                SettingField {
                    key: SETTING_HOST.into(),
                    label: "Browser Host".into(),
                    description: Some("Hostname used when opening or copying local URLs".into()),
                    value: config.host,
                    kind: SettingFieldKind::Select {
                        options: vec!["localhost".into(), "127.0.0.1".into()],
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
        let on = value == "true";
        match key {
            SETTING_SHOW_APPS => {
                self.update_config(ctx, |c| c.show_apps = on)?;
                Ok(vec![Effect::hud(if on {
                    "App ports are now listed"
                } else {
                    "App ports are now hidden"
                })])
            }
            SETTING_SHOW_SYSTEM => {
                self.update_config(ctx, |c| c.show_system = on)?;
                Ok(vec![Effect::hud(if on {
                    "macOS services are now listed"
                } else {
                    "macOS services are now hidden"
                })])
            }
            SETTING_HOST => {
                let host = match value.trim() {
                    "127.0.0.1" => "127.0.0.1",
                    _ => "localhost",
                };
                self.update_config(ctx, |c| c.host = host.into())?;
                Ok(vec![Effect::hud(format!("Opening ports on {host}"))])
            }
            _ => Err(PluginError::NotFound(format!("setting `{key}`"))),
        }
    }

    fn take_notices(&self) -> Vec<PluginNotice> {
        std::mem::take(&mut *self.notices.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

// ---------------------------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------------------------

fn build_list_view(entries: &[PortEntry], config: &PortsConfig, show_all: bool) -> View {
    let (visible, hidden): (Vec<&PortEntry>, Vec<&PortEntry>) = entries
        .iter()
        .partition(|e| show_all || config.shows(e.kind()));

    let mut items: Vec<ListItem> = visible.iter().map(|e| build_list_item(e, config)).collect();

    if !hidden.is_empty() {
        let apps = hidden.iter().filter(|e| e.kind() == Kind::App).count();
        let system = hidden.len() - apps;
        let what = match (apps, system) {
            (0, _) => "macOS services",
            (_, 0) => "app servers",
            _ => "app servers & macOS services",
        };
        let noun = if hidden.len() == 1 { "port" } else { "ports" };
        items.push(
            ListItem::new(HIDDEN_ROW_ID, format!("Show {} more {noun}", hidden.len()))
                .subtitle(format!("Hidden {what}"))
                .icon("plus")
                .keywords(["hidden", "more", "apps", "system", "all"])
                .action(Action::callback(
                    "show-all",
                    "Show Hidden Ports",
                    CMD_LIST,
                    None,
                    None,
                ))
                .action(refresh_action(None, None)),
        );
    }

    let mut list =
        ListView::new("Ports", items).search_placeholder("Filter by port, project, or framework…");
    list = if entries.is_empty() {
        list.empty_state(
            "Nothing is listening",
            "Start a dev server and it will show up here",
        )
    } else {
        list.empty_state(
            "No matching ports",
            "Try a port number, project, or framework",
        )
    };
    View::List(list)
}

fn build_list_item(entry: &PortEntry, config: &PortsConfig) -> ListItem {
    let mut item = ListItem::new(entry.id(), format!(":{}", entry.port))
        .subtitle(row_subtitle(entry))
        .icon(entry.kind().icon())
        .keywords(entry_keywords(entry))
        .actions(entry_actions(entry, config, false));

    if entry.exposed && entry.kind() != Kind::System {
        item = item.accessory(Accessory::Tag("LAN".into()));
    }
    let stats: Vec<String> = [
        entry.uptime_secs.map(format_uptime),
        (entry.rss_kb > 0).then(|| format_memory(entry.rss_kb)),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !stats.is_empty() {
        item = item.accessory(Accessory::Text(stats.join(" · ")));
    }
    item
}

/// `"Vite · @acme/web (main)"`, `"Spotify"`, `"ControlCenter · AirPlay Receiver"`.
fn row_subtitle(entry: &PortEntry) -> String {
    let mut parts = vec![entry.detection.label.clone()];
    if let Some(project) = &entry.project {
        let mut name = project.name.clone();
        if let Some(branch) = &project.branch {
            name.push_str(&format!(" ({branch})"));
        }
        parts.push(name);
    } else if let Some(note) = entry.detection.note {
        parts.push(note.to_string());
    } else if entry.kind() == Kind::Service
        && !entry.process.eq_ignore_ascii_case(&entry.detection.label)
    {
        parts.push(entry.process.clone());
    }
    parts.join(" · ")
}

fn entry_keywords(entry: &PortEntry) -> Vec<String> {
    let mut keywords = vec![
        entry.port.to_string(),
        format!(":{}", entry.port),
        entry.detection.label.clone(),
        entry.process.clone(),
        entry.pid.to_string(),
        entry.kind().label().to_string(),
    ];
    if let Some(project) = &entry.project {
        keywords.push(project.name.clone());
        keywords.extend(project.branch.clone());
    }
    keywords.extend(entry.detection.note.map(str::to_string));
    keywords.extend(entry.launched_from.clone());
    if entry.exposed {
        keywords.extend(["lan".to_string(), "network".to_string()]);
    }
    keywords
}

fn build_detail_view(entry: &PortEntry, config: &PortsConfig) -> View {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut metadata = vec![MetadataItem::new("Address", format_addresses(entry))];
    metadata.push(MetadataItem::new(
        "Reachable from",
        if entry.exposed {
            "Your network (LAN)"
        } else {
            "This Mac only"
        },
    ));
    metadata.push(MetadataItem::new(
        "Process",
        format!("{} · PID {}", entry.process, entry.pid),
    ));
    if let Some(project) = &entry.project {
        metadata.push(MetadataItem::new("Project", project.name.clone()));
        if let Some(branch) = &project.branch {
            metadata.push(MetadataItem::new("Branch", branch.clone()));
        }
    }
    if let Some(cwd) = &entry.cwd {
        metadata.push(MetadataItem::new("Directory", tilde(cwd, home.as_deref())));
    }
    if let Some(uptime) = entry.uptime_secs {
        metadata.push(MetadataItem::new("Uptime", format_uptime(uptime)));
    }
    if entry.rss_kb > 0 {
        metadata.push(MetadataItem::new("Memory", format_memory(entry.rss_kb)));
    }
    metadata.push(MetadataItem::new("CPU", format!("{:.1}%", entry.cpu)));
    if !entry.ancestors.is_empty() {
        metadata.push(MetadataItem::new("Started by", entry.ancestors.join(" ← ")));
    }

    let subtitle = match (&entry.project, entry.detection.note) {
        (Some(project), _) => project.name.clone(),
        (None, Some(note)) => note.to_string(),
        (None, None) => entry.kind().label().to_string(),
    };
    let body = if entry.args.is_empty() {
        entry.exe.clone()
    } else {
        truncate_chars(&entry.args, 480)
    };

    View::Detail(
        DetailView::new(format!(":{} · {}", entry.port, entry.detection.label), body)
            .subtitle(subtitle)
            .metadata(metadata)
            .actions(entry_actions(entry, config, true)),
    )
}

/// Actions for a port, primary first. `in_detail` omits "Show Details" and routes refreshes
/// back to the detail view.
fn entry_actions(entry: &PortEntry, config: &PortsConfig, in_detail: bool) -> Vec<Action> {
    let id = entry.id();
    let host = &config.host;
    let web_url = format!("http://{host}:{}", entry.port);
    let address = format!("{host}:{}", entry.port);
    let payload = in_detail.then(|| DETAIL_PAYLOAD.to_string());

    let open = |title: &str| {
        Action::direct(
            "open",
            title,
            vec![Effect::open_url(web_url.clone()), Effect::HideWindow],
        )
    };
    let copy = |action_id: &str, title: &str, text: &str| {
        Action::direct(
            action_id,
            title,
            vec![
                Effect::copy(text),
                Effect::HideWindow,
                Effect::hud(format!("Copied {text}")),
            ],
        )
    };

    let connection_url = entry
        .detection
        .scheme
        .filter(|scheme| !matches!(*scheme, "http" | "ws"))
        .map(|scheme| format!("{scheme}://{host}:{}", entry.port));

    let mut actions = Vec::new();
    match (entry.kind(), &connection_url) {
        (Kind::Database, Some(url)) => {
            actions.push(copy("copy-url", "Copy Connection URL", url).shortcut("⌘C"));
        }
        (Kind::App | Kind::System, _) => {
            actions.push(copy("copy-url", "Copy Address", &address).shortcut("⌘C"));
            actions.push(open("Open in Browser"));
        }
        _ => {
            actions.push(open("Open in Browser"));
            actions.push(copy("copy-url", "Copy URL", &web_url).shortcut("⌘C"));
        }
    }

    if entry.exposed {
        actions.push(
            Action::callback(
                "copy-lan",
                "Copy Network URL",
                CMD_LIST,
                Some(id.clone()),
                payload.clone(),
            )
            .shortcut("⌘L"),
        );
    }
    if !in_detail {
        actions.push(
            Action::callback("details", "Show Details", CMD_LIST, Some(id.clone()), None)
                .shortcut("⌘I"),
        );
    }
    let folder = entry
        .project
        .as_ref()
        .map(|p| p.root.clone())
        .or_else(|| entry.cwd.clone());
    if let Some(folder) = folder {
        actions.push(
            Action::direct(
                "open-folder",
                "Open Project Folder",
                vec![
                    Effect::open_path(folder.to_string_lossy()),
                    Effect::HideWindow,
                ],
            )
            .shortcut("⌘O"),
        );
    }
    actions.push(copy("copy-pid", "Copy PID", &entry.pid.to_string()).shortcut("⌘P"));

    if entry.kind() != Kind::System {
        actions.push(
            Action::callback(
                "stop",
                "Stop Process",
                CMD_LIST,
                Some(id.clone()),
                payload.clone(),
            )
            .shortcut("⌘T")
            .destructive(),
        );
        actions.push(
            Action::callback(
                "kill",
                "Force Kill (SIGKILL)",
                CMD_LIST,
                Some(id.clone()),
                payload.clone(),
            )
            .destructive(),
        );
    }
    actions.push(refresh_action(Some(id), payload));
    actions
}

fn refresh_action(item_id: Option<String>, payload: Option<String>) -> Action {
    Action::callback("refresh", "Refresh", CMD_LIST, item_id, payload).shortcut("⌘R")
}

// ---------------------------------------------------------------------------------------------
// Formatting & parsing helpers
// ---------------------------------------------------------------------------------------------

/// `"Vite · @acme/web · PID 4242"` for previews.
fn describe_owner(entry: &PortEntry) -> String {
    let mut parts = vec![entry.detection.label.clone()];
    match (&entry.project, entry.detection.note) {
        (Some(project), _) => parts.push(project.name.clone()),
        (None, Some(note)) => parts.push(note.to_string()),
        _ => {}
    }
    parts.push(format!("PID {}", entry.pid));
    parts.join(" · ")
}

fn format_addresses(entry: &PortEntry) -> String {
    entry
        .addresses
        .iter()
        .map(|addr| match addr.as_str() {
            "*" | "0.0.0.0" | "::" => format!("*:{} (all interfaces)", entry.port),
            a if a.contains(':') => format!("[{a}]:{}", entry.port),
            a => format!("{a}:{}", entry.port),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, (secs % 86_400) / 3_600, (secs % 3_600) / 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{secs}s"),
        (0, 0, m) => format!("{m}m"),
        (0, h, 0) => format!("{h}h"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, 0, _) => format!("{d}d"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

fn format_memory(kb: u64) -> String {
    let mb = kb as f64 / 1024.0;
    if mb < 1.0 {
        format!("{kb} KB")
    } else if mb < 1024.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{:.1} GB", mb / 1024.0)
    }
}

fn tilde(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

/// Accepts `3000`, `:3000`, `localhost:3000`, and `http://localhost:3000/`.
fn parse_port(raw: &str) -> Option<u16> {
    let trimmed = raw.trim().trim_end_matches('/');
    let digits = trimmed.rsplit(':').next().unwrap_or(trimmed);
    digits.parse::<u16>().ok().filter(|p| *p > 0)
}

fn required_port(args: &[String]) -> PluginResult<u16> {
    let raw = args.first().map(String::as_str).unwrap_or_default();
    parse_port(raw).ok_or_else(|| PluginError::InvalidInput(format!("`{raw}` isn't a valid port")))
}

fn require_id(item_id: Option<&str>) -> PluginResult<&str> {
    item_id.ok_or_else(|| PluginError::InvalidInput("missing port id".into()))
}

fn parse_entry_id(id: &str) -> PluginResult<(u32, u16)> {
    id.split_once(':')
        .and_then(|(pid, port)| Some((pid.parse().ok()?, port.parse().ok()?)))
        .ok_or_else(|| PluginError::InvalidInput(format!("invalid port id `{id}`")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Detection;
    use shortcut_sdk::ActionTarget;

    fn entry(port: u16, label: &str, kind: Kind) -> PortEntry {
        PortEntry {
            port,
            pid: 4242,
            process: "node".into(),
            detection: Detection {
                label: label.into(),
                kind,
                scheme: (kind == Kind::Database).then_some("postgresql"),
                note: None,
            },
            addresses: vec!["127.0.0.1".into()],
            exposed: false,
            exe: "/opt/homebrew/bin/node".into(),
            args: "node vite".into(),
            cwd: Some(PathBuf::from("/Users/me/dev/web")),
            project: Some(scan::Project {
                name: "web".into(),
                root: PathBuf::from("/Users/me/dev/web"),
                branch: Some("main".into()),
            }),
            uptime_secs: Some(2 * 3600 + 13 * 60),
            rss_kb: 145_000,
            cpu: 0.4,
            ancestors: vec!["zsh".into(), "Ghostty".into()],
            launched_from: Some("Ghostty".into()),
        }
    }

    fn list_items(view: View) -> Vec<ListItem> {
        match view {
            View::List(list) => list.items,
            View::Detail(_) => panic!("expected list"),
        }
    }

    #[test]
    fn builds_rich_rows_for_dev_servers() {
        let mut vite = entry(5173, "Vite", Kind::Web);
        vite.exposed = true;
        let item = build_list_item(&vite, &PortsConfig::default());
        assert_eq!(item.title, ":5173");
        assert_eq!(item.subtitle.as_deref(), Some("Vite · web (main)"));
        assert_eq!(item.icon.as_deref(), Some("globe"));
        assert_eq!(
            item.accessories,
            vec![
                Accessory::Tag("LAN".into()),
                Accessory::Text("2h 13m · 142 MB".into())
            ]
        );
        assert!(item.keywords.contains(&"5173".to_string()));

        let ids: Vec<&str> = item.actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "open",
                "copy-url",
                "copy-lan",
                "details",
                "open-folder",
                "copy-pid",
                "stop",
                "kill",
                "refresh"
            ]
        );
        let ActionTarget::Direct { effects } = &item.actions[0].target else {
            panic!("open should be direct");
        };
        assert_eq!(effects[0], Effect::open_url("http://localhost:5173"));
    }

    #[test]
    fn databases_copy_connection_urls_and_system_services_cannot_be_stopped() {
        let config = PortsConfig {
            host: "127.0.0.1".into(),
            ..PortsConfig::default()
        };
        let pg = build_list_item(&entry(5432, "PostgreSQL", Kind::Database), &config);
        assert_eq!(pg.actions[0].title, "Copy Connection URL");
        let ActionTarget::Direct { effects } = &pg.actions[0].target else {
            panic!("copy should be direct");
        };
        assert_eq!(effects[0], Effect::copy("postgresql://127.0.0.1:5432"));

        let mut airplay = entry(5000, "ControlCenter", Kind::System);
        airplay.project = None;
        airplay.cwd = None;
        airplay.detection.note = Some("AirPlay Receiver");
        let item = build_list_item(&airplay, &config);
        assert_eq!(
            item.subtitle.as_deref(),
            Some("ControlCenter · AirPlay Receiver")
        );
        assert!(
            item.actions
                .iter()
                .all(|a| a.id != "stop" && a.id != "kill")
        );
        assert_eq!(item.actions[0].title, "Copy Address");
    }

    #[test]
    fn hides_app_and_system_ports_behind_a_reveal_row() {
        let entries = vec![
            entry(3000, "Next.js", Kind::Web),
            entry(7000, "ControlCenter", Kind::System),
            entry(8080, "Figma", Kind::App),
        ];
        let config = PortsConfig::default();

        let items = list_items(build_list_view(&entries, &config, false));
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].id, HIDDEN_ROW_ID);
        assert_eq!(items[1].title, "Show 2 more ports");
        assert_eq!(
            items[1].subtitle.as_deref(),
            Some("Hidden app servers & macOS services")
        );

        assert_eq!(
            list_items(build_list_view(&entries, &config, true)).len(),
            3
        );

        let all = PortsConfig {
            show_apps: true,
            show_system: true,
            ..PortsConfig::default()
        };
        assert_eq!(list_items(build_list_view(&entries, &all, false)).len(), 3);
    }

    #[test]
    fn detail_view_omits_details_action_and_targets_detail_refresh() {
        let View::Detail(detail) =
            build_detail_view(&entry(5173, "Vite", Kind::Web), &PortsConfig::default())
        else {
            panic!("expected detail");
        };
        assert_eq!(detail.title, ":5173 · Vite");
        assert_eq!(detail.subtitle.as_deref(), Some("web"));
        assert!(detail.actions.iter().all(|a| a.id != "details"));
        let stop = detail.actions.iter().find(|a| a.id == "stop").unwrap();
        assert_eq!(
            stop.target,
            ActionTarget::Callback {
                command_id: CMD_LIST.into(),
                item_id: Some("4242:5173".into()),
                payload: Some(DETAIL_PAYLOAD.into()),
            }
        );
        let labels: Vec<&str> = detail.metadata.iter().map(|m| m.label.as_str()).collect();
        assert!(labels.contains(&"Branch"));
        assert!(labels.contains(&"Started by"));
    }

    #[test]
    fn formats_uptime_memory_and_paths() {
        assert_eq!(format_uptime(12), "12s");
        assert_eq!(format_uptime(47 * 60), "47m");
        assert_eq!(format_uptime(2 * 3600), "2h");
        assert_eq!(format_uptime(2 * 3600 + 13 * 60), "2h 13m");
        assert_eq!(format_uptime(3 * 86_400 + 4 * 3600), "3d 4h");
        assert_eq!(format_memory(512), "512 KB");
        assert_eq!(format_memory(145_000), "142 MB");
        assert_eq!(format_memory(3 * 1024 * 1024), "3.0 GB");
        assert_eq!(
            tilde(Path::new("/Users/me/dev/web"), Some(Path::new("/Users/me"))),
            "~/dev/web"
        );
    }

    #[test]
    fn parses_ports_and_entry_ids() {
        assert_eq!(parse_port("3000"), Some(3000));
        assert_eq!(parse_port(" :8080 "), Some(8080));
        assert_eq!(parse_port("http://localhost:5173/"), Some(5173));
        assert_eq!(parse_port("0"), None);
        assert_eq!(parse_port("70000"), None);
        assert_eq!(parse_port("abc"), None);
        assert_eq!(parse_entry_id("4242:3000").unwrap(), (4242, 3000));
        assert!(parse_entry_id("nope").is_err());
    }

    #[test]
    fn persists_settings() {
        let dir = std::env::temp_dir().join(format!("ports-settings-{}", std::process::id()));
        let ctx = PluginContext::new(dir.clone(), PLUGIN_ID);
        let plugin = PortsPlugin::new();
        plugin
            .save_setting(SETTING_SHOW_APPS, "true", &ctx)
            .unwrap();
        plugin
            .save_setting(SETTING_HOST, "127.0.0.1", &ctx)
            .unwrap();

        let reloaded = PortsPlugin::new();
        let config = reloaded.config(&ctx);
        assert!(config.show_apps);
        assert!(!config.show_system);
        assert_eq!(config.host, "127.0.0.1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn previews_require_a_valid_port() {
        let plugin = PortsPlugin::new();
        let preview = plugin
            .port_preview(CMD_STOP_PORT, &["abc".into()], "localhost")
            .unwrap();
        assert!(!preview.ready);
        assert_eq!(preview.detail, "`abc` isn't a valid port");
    }
}
