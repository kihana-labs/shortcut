use std::path::PathBuf;

use plugin_caffeinate::CaffeinatePlugin;
use plugin_clipboard::ClipboardPlugin;
use plugin_ports::PortsPlugin;
use plugin_quicklinks::QuicklinksPlugin;
use plugin_screenshots::ScreenshotsPlugin;
use plugin_snippets::SnippetsPlugin;
use plugin_window_manager::WindowManagerPlugin;
use shortcut_core::{CoreConfig, PluginRegistry, ScriptPlugin, Settings};

/// Registers all curated in-repo plugins.
///
/// Security model: plugins are vetted via pull requests and registered explicitly here —
/// the launcher never executes arbitrary unapproved third-party code.
pub fn build_registry(config: &CoreConfig, settings: &Settings) -> PluginRegistry {
    let _ = config.ensure_exists();
    let mut registry = PluginRegistry::new(config.config_dir().to_path_buf());

    // 1. Native Rust plugins (zero-latency, compiled directly into the workspace)
    registry.register(QuicklinksPlugin::new());
    registry.register(SnippetsPlugin::new());
    registry.register(CaffeinatePlugin::new());
    registry.register(ClipboardPlugin::new());
    registry.register(ScreenshotsPlugin::new());
    registry.register(WindowManagerPlugin::new());
    registry.register(PortsPlugin::new());

    // 2. Curated script plugins (using shortcut-sdk's JSON stdio protocol with timeout guard)
    if let Some(utilities_dir) = resolve_curated_plugin_dir("utilities") {
        match ScriptPlugin::from_dir_with_timeout(&utilities_dir, settings.script_timeout()) {
            Ok(plugin) => registry.register(plugin),
            Err(err) => eprintln!("warning: failed to load utilities plugin: {err}"),
        }
    }

    registry.set_disabled_plugins(settings.disabled_plugins.iter().cloned());
    registry
}

/// Locates a curated in-repo script plugin relative to either the workspace root
/// (during development) or the compiled binary's resource directory.
fn resolve_curated_plugin_dir(name: &str) -> Option<PathBuf> {
    let manifest_rel = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins")
        .join(name);
    if manifest_rel.join("plugin.json").is_file() {
        return Some(manifest_rel);
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        for candidate in [
            exe_dir.join("plugins").join(name),
            exe_dir.join("../Resources/plugins").join(name),
        ] {
            if candidate.join("plugin.json").is_file() {
                return Some(candidate);
            }
        }
    }

    None
}
