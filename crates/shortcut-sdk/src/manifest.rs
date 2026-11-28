use serde::{Deserialize, Serialize};

/// Static metadata describing a curated plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginMetadata {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    #[serde(default)]
    pub author: Option<String>,
}

/// Whether a command runs immediately or pushes an interactive plugin view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandMode {
    /// Executes immediately (may still emit `Effect::PushView`).
    #[default]
    Action,
    /// Opens an interactive declarative view (`List` or `Detail`).
    View,
}

/// An inline placeholder argument filled sequentially via `Space` / `Tab` chips.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArgumentSpec {
    pub name: String,
    pub placeholder: String,
    #[serde(default = "default_true")]
    pub required: bool,
}

fn default_true() -> bool {
    true
}

impl ArgumentSpec {
    pub fn required(name: impl Into<String>, placeholder: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            placeholder: placeholder.into(),
            required: true,
        }
    }

    pub fn optional(name: impl Into<String>, placeholder: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            placeholder: placeholder.into(),
            required: false,
        }
    }
}

/// A single invokable command exposed by a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSpec {
    /// Stable identifier unique within the owning plugin.
    pub id: String,
    /// Human-readable command title.
    pub title: String,
    /// Optional concise secondary label.
    #[serde(default)]
    pub subtitle: Option<String>,
    /// Optional short leader key (e.g. `"g"`, `"y"`, `"uuid"`).
    /// Typing the exact leader key pins this command to the top and enables instant
    /// `Space`/`Tab` entry into inline argument chips.
    #[serde(default)]
    pub leader: Option<String>,
    /// Extra search terms used by core fuzzy matching.
    #[serde(default)]
    pub keywords: Vec<String>,
    /// Short minimalist icon glyph or monogram (1-2 chars).
    #[serde(default)]
    pub icon: Option<String>,
    /// Inline argument slots filled sequentially with `Space`/`Tab`.
    #[serde(default)]
    pub arguments: Vec<ArgumentSpec>,
    /// Whether hitting `Enter` immediately (with 0 arguments) is valid even when
    /// `arguments` is non-empty (e.g. `g` -> google.com, `g <Tab> rust` -> search).
    #[serde(default = "default_true")]
    pub can_run_without_args: bool,
    /// Hint for presentation and default behavior.
    #[serde(default)]
    pub mode: CommandMode,
}

impl CommandSpec {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: None,
            leader: None,
            keywords: Vec::new(),
            icon: None,
            arguments: Vec::new(),
            can_run_without_args: true,
            mode: CommandMode::Action,
        }
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn leader(mut self, leader: impl Into<String>) -> Self {
        self.leader = Some(leader.into());
        self
    }

    pub fn keywords<I, S>(mut self, keywords: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.keywords = keywords.into_iter().map(Into::into).collect();
        self
    }

    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn argument(mut self, arg: ArgumentSpec) -> Self {
        self.arguments.push(arg);
        self
    }

    pub fn arguments(mut self, args: Vec<ArgumentSpec>) -> Self {
        self.arguments = args;
        self
    }

    pub fn can_run_without_args(mut self, value: bool) -> Self {
        self.can_run_without_args = value;
        self
    }

    pub fn mode(mut self, mode: CommandMode) -> Self {
        self.mode = mode;
        self
    }

    /// Returns `true` if `args` satisfy this command's execution requirements.
    pub fn args_ready(&self, args: &[String]) -> bool {
        if self.arguments.is_empty() {
            return true;
        }
        if args.is_empty() {
            return self.can_run_without_args;
        }
        self.arguments.iter().enumerate().all(|(idx, spec)| {
            if !spec.required {
                true
            } else {
                args.get(idx).is_some_and(|val| !val.trim().is_empty())
            }
        })
    }
}
