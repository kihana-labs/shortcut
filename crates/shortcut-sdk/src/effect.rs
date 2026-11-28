use serde::{Deserialize, Serialize};

use crate::View;

/// Live preview displayed below the minimalist input bar while typing a leader key
/// or filling inline argument placeholders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preview {
    /// Primary title (e.g. `"Google"`).
    pub title: String,
    /// Live computed output (e.g. `"https://www.google.com/search?q=gpui"`).
    pub detail: String,
    /// Whether pressing `Enter` right now will execute cleanly.
    pub ready: bool,
    /// Optional minimalist right-side hint (e.g. `"Tab for query"`, `"Enter to open"`).
    #[serde(default)]
    pub hint: Option<String>,
}

impl Preview {
    pub fn new(title: impl Into<String>, detail: impl Into<String>, ready: bool) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            ready,
            hint: None,
        }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

/// Declarative side effects emitted by plugins and executed by the core / UI shell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Effect {
    /// Open a URL in the system default browser.
    OpenUrl { url: String },
    /// Open a file or directory in the OS shell (e.g. Finder on macOS).
    OpenPath { path: String },
    /// Copy text to the system clipboard.
    CopyToClipboard { text: String },
    /// Copy an image file (e.g. PNG) to the system clipboard.
    CopyImageToClipboard { path: String },
    /// Show a brief, minimalist status HUD message.
    ShowHud { message: String },
    /// Push a declarative view onto the launcher navigation stack.
    PushView { view: View },
    /// Replace the top view on the navigation stack.
    ReplaceView { view: View },
    /// Pop the top view from the navigation stack.
    PopView,
    /// Return to the root command bar.
    PopToRoot,
    /// Dismiss/hide the floating launcher panel.
    HideWindow,
    /// Re-index commands across plugins (e.g. after config changes).
    ReloadCommands,
    /// Open the native in-app Settings window, optionally focused on a specific plugin ID.
    OpenSettings {
        #[serde(default)]
        plugin_id: Option<String>,
    },
}

impl Effect {
    pub fn open_url(url: impl Into<String>) -> Self {
        Self::OpenUrl { url: url.into() }
    }

    pub fn open_path(path: impl Into<String>) -> Self {
        Self::OpenPath { path: path.into() }
    }

    pub fn copy(text: impl Into<String>) -> Self {
        Self::CopyToClipboard { text: text.into() }
    }

    pub fn copy_image(path: impl Into<String>) -> Self {
        Self::CopyImageToClipboard { path: path.into() }
    }

    pub fn hud(message: impl Into<String>) -> Self {
        Self::ShowHud {
            message: message.into(),
        }
    }

    pub fn push_view(view: View) -> Self {
        Self::PushView { view }
    }

    pub fn replace_view(view: View) -> Self {
        Self::ReplaceView { view }
    }

    pub fn open_settings(plugin_id: Option<impl Into<String>>) -> Self {
        Self::OpenSettings {
            plugin_id: plugin_id.map(Into::into),
        }
    }
}
