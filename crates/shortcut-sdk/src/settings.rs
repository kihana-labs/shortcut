use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Declarative settings & collection schema exposed by a plugin so the host Settings
/// window can render a native, self-contained configuration UI without plugin-specific code.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginSettingsSchema {
    /// Optional scalar key-value settings (text inputs, toggles, choices).
    #[serde(default)]
    pub fields: Vec<SettingField>,
    /// Optional managed collection (e.g. Quicklinks, Snippets, Aliases).
    #[serde(default)]
    pub collection: Option<CollectionSchema>,
}

/// Control type for a scalar plugin setting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SettingFieldKind {
    Text {
        #[serde(default)]
        placeholder: Option<String>,
    },
    Toggle,
    Select {
        options: Vec<String>,
    },
}

/// A single scalar setting rendered inside a plugin's Settings pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingField {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    pub value: String,
    pub kind: SettingFieldKind,
}

/// Schema for a single form field of a collection item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionFieldSpec {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub placeholder: String,
    #[serde(default)]
    pub required: bool,
    /// When true, displayed prominently as a badge/pill in the list row.
    #[serde(default)]
    pub is_badge: bool,
    /// When true, used as the primary row title in the collection list.
    #[serde(default)]
    pub is_title: bool,
    /// When true, used as the muted secondary row subtitle.
    #[serde(default)]
    pub is_subtitle: bool,
    /// When true, rendered as a multi-line text area in Settings forms (Enter inserts newline, ⌘Enter saves).
    #[serde(default)]
    pub multiline: bool,
}

impl CollectionFieldSpec {
    pub fn new(
        key: impl Into<String>,
        label: impl Into<String>,
        placeholder: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            placeholder: placeholder.into(),
            required: false,
            is_badge: false,
            is_title: false,
            is_subtitle: false,
            multiline: false,
        }
    }

    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }

    pub fn badge(mut self) -> Self {
        self.is_badge = true;
        self
    }

    pub fn title(mut self) -> Self {
        self.is_title = true;
        self
    }

    pub fn subtitle(mut self) -> Self {
        self.is_subtitle = true;
        self
    }

    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }
}

/// One stored record inside a plugin's managed collection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionItem {
    pub id: String,
    pub values: BTreeMap<String, String>,
}

/// Declarative CRUD collection rendered natively in the plugin's Settings pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionSchema {
    pub title: String,
    pub item_label: String,
    pub fields: Vec<CollectionFieldSpec>,
    #[serde(default)]
    pub items: Vec<CollectionItem>,
}
