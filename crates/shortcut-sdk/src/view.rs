use serde::{Deserialize, Serialize};

use crate::Effect;

/// Controls whether a `ListView`'s search bar filters locally in core or delegates to the plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterMode {
    /// Core performs instant fuzzy filtering across `items`.
    #[default]
    CoreFuzzy,
    /// Typing calls `Plugin::query` so the plugin can return dynamic results.
    PluginManaged,
}

/// Right-aligned minimalist metadata on a `ListItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Accessory {
    Text(String),
    Tag(String),
}

/// Visual emphasis for an action inside the Action Panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStyle {
    #[default]
    Default,
    Destructive,
}

/// What happens when an `Action` is invoked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActionTarget {
    /// Execute pure effects directly in the core with zero plugin round-trip.
    Direct { effects: Vec<Effect> },
    /// Invoke `Plugin::action` for dynamic behavior.
    Callback {
        command_id: String,
        #[serde(default)]
        item_id: Option<String>,
        #[serde(default)]
        payload: Option<String>,
    },
}

/// An invokable action on a `ListItem` or `DetailView`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub shortcut: Option<String>,
    #[serde(default)]
    pub style: ActionStyle,
    pub target: ActionTarget,
}

impl Action {
    pub fn direct(id: impl Into<String>, title: impl Into<String>, effects: Vec<Effect>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            shortcut: None,
            style: ActionStyle::Default,
            target: ActionTarget::Direct { effects },
        }
    }

    pub fn callback(
        id: impl Into<String>,
        title: impl Into<String>,
        command_id: impl Into<String>,
        item_id: Option<String>,
        payload: Option<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            shortcut: None,
            style: ActionStyle::Default,
            target: ActionTarget::Callback {
                command_id: command_id.into(),
                item_id,
                payload,
            },
        }
    }

    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub fn destructive(mut self) -> Self {
        self.style = ActionStyle::Destructive;
        self
    }
}

/// A single row inside a declarative `ListView`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListItem {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    /// Optional local image file path rendered as a crisp thumbnail in place of `icon`.
    #[serde(default)]
    pub thumbnail: Option<String>,
    #[serde(default)]
    pub accessories: Vec<Accessory>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub actions: Vec<Action>,
}

impl ListItem {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: None,
            icon: None,
            thumbnail: None,
            accessories: Vec::new(),
            keywords: Vec::new(),
            actions: Vec::new(),
        }
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn thumbnail(mut self, path: impl Into<String>) -> Self {
        self.thumbnail = Some(path.into());
        self
    }

    pub fn accessory(mut self, accessory: Accessory) -> Self {
        self.accessories.push(accessory);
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

    pub fn action(mut self, action: Action) -> Self {
        self.actions.push(action);
        self
    }

    pub fn actions(mut self, actions: Vec<Action>) -> Self {
        self.actions = actions;
        self
    }
}

/// Declarative list view rendered by the minimalist shell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListView {
    pub title: String,
    #[serde(default)]
    pub search_placeholder: Option<String>,
    #[serde(default)]
    pub filter_mode: FilterMode,
    #[serde(default)]
    pub items: Vec<ListItem>,
    #[serde(default)]
    pub empty_title: Option<String>,
    #[serde(default)]
    pub empty_subtitle: Option<String>,
}

impl ListView {
    pub fn new(title: impl Into<String>, items: Vec<ListItem>) -> Self {
        Self {
            title: title.into(),
            search_placeholder: None,
            filter_mode: FilterMode::CoreFuzzy,
            items,
            empty_title: None,
            empty_subtitle: None,
        }
    }

    pub fn search_placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.search_placeholder = Some(placeholder.into());
        self
    }

    pub fn filter_mode(mut self, mode: FilterMode) -> Self {
        self.filter_mode = mode;
        self
    }

    pub fn empty_state(mut self, title: impl Into<String>, subtitle: impl Into<String>) -> Self {
        self.empty_title = Some(title.into());
        self.empty_subtitle = Some(subtitle.into());
        self
    }
}

/// Key/value metadata row inside a `DetailView`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataItem {
    pub label: String,
    pub value: String,
}

impl MetadataItem {
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
        }
    }
}

/// Declarative detail view rendered by the minimalist shell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetailView {
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    /// Optional local image file path rendered as a framed visual preview above `body`.
    #[serde(default)]
    pub image: Option<String>,
    pub body: String,
    #[serde(default)]
    pub metadata: Vec<MetadataItem>,
    #[serde(default)]
    pub actions: Vec<Action>,
}

impl DetailView {
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            image: None,
            body: body.into(),
            metadata: Vec::new(),
            actions: Vec::new(),
        }
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn image(mut self, path: impl Into<String>) -> Self {
        self.image = Some(path.into());
        self
    }

    pub fn metadata(mut self, metadata: Vec<MetadataItem>) -> Self {
        self.metadata = metadata;
        self
    }

    pub fn actions(mut self, actions: Vec<Action>) -> Self {
        self.actions = actions;
        self
    }
}

/// Declarative view primitives rendered by the host shell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum View {
    List(ListView),
    Detail(DetailView),
}

impl View {
    pub fn title(&self) -> &str {
        match self {
            Self::List(list) => &list.title,
            Self::Detail(detail) => &detail.title,
        }
    }
}
