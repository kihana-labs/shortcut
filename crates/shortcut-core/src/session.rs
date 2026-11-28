use shortcut_sdk::{
    Action, ActionTarget, Effect, FilterMode, ListItem, Preview, View,
};

use crate::effects::HostSideEffect;
use crate::matcher::score_list_item;
use crate::registry::{MatchedCommand, PluginRegistry, RegisteredCommand};

/// State when a root command has been promoted to an inline chip with argument slots
/// (e.g. typing `g` then `Space`/`Tab` to fill `[Google] [query]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveCommand {
    pub command: RegisteredCommand,
    /// Values for each argument slot (`len == command.spec.arguments.len()`).
    pub values: Vec<String>,
    /// Index of the argument currently being edited (`0..values.len()`).
    pub active_index: usize,
    /// Original root query before entering argument mode (restored if user backspaces out).
    pub origin_query: String,
}

impl ActiveCommand {
    pub fn current_value(&self) -> &str {
        self.values
            .get(self.active_index)
            .map(String::as_str)
            .unwrap_or("")
    }

    pub fn set_current_value(&mut self, value: String) {
        if let Some(slot) = self.values.get_mut(self.active_index) {
            *slot = value;
        }
    }

    pub fn filled_args(&self) -> &[String] {
        &self.values
    }
}

/// A single pushed plugin view on the navigation stack.
#[derive(Debug, Clone)]
pub struct ViewFrame {
    pub plugin_id: String,
    pub command_id: String,
    pub view: View,
    pub query: String,
    pub selected_index: usize,
}

impl ViewFrame {
    pub fn filtered_items(&self) -> Vec<&ListItem> {
        let View::List(list) = &self.view else {
            return Vec::new();
        };

        if list.filter_mode == FilterMode::PluginManaged || self.query.trim().is_empty() {
            return list.items.iter().collect();
        }

        let mut scored: Vec<(i32, usize, &ListItem)> = list
            .items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                let score = score_list_item(item, &self.query)?;
                Some((score, idx, item))
            })
            .collect();

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, _, item)| item).collect()
    }

    pub fn selected_actions(&self) -> Vec<Action> {
        match &self.view {
            View::List(_) => {
                let items = self.filtered_items();
                items
                    .get(self.selected_index)
                    .map(|item| item.actions.clone())
                    .unwrap_or_default()
            }
            View::Detail(detail) => detail.actions.clone(),
        }
    }
}

/// Overlay Action Panel (`Cmd+K`) listing all actions for the currently focused item/view.
#[derive(Debug, Clone)]
pub struct ActionPanelState {
    pub actions: Vec<Action>,
    pub selected_index: usize,
}

/// UI-agnostic state machine driving the entire launcher experience.
///
/// The GPUI shell simply feeds user input events into `LauncherSession`, renders its
/// state, and performs the returned `HostSideEffect`s.
pub struct LauncherSession {
    registry: PluginRegistry,
    root_query: String,
    root_matches: Vec<MatchedCommand>,
    root_selected: usize,
    /// When `root_query` is empty, the minimalist bar stays collapsed unless the user
    /// presses `Down` to peek at all installed commands.
    browse_all_root: bool,
    active_command: Option<ActiveCommand>,
    live_preview: Option<Preview>,
    view_stack: Vec<ViewFrame>,
    action_panel: Option<ActionPanelState>,
}

impl LauncherSession {
    pub fn new(registry: PluginRegistry) -> Self {
        let mut session = Self {
            registry,
            root_query: String::new(),
            root_matches: Vec::new(),
            root_selected: 0,
            browse_all_root: false,
            active_command: None,
            live_preview: None,
            view_stack: Vec::new(),
            action_panel: None,
        };
        session.refresh_root_matches();
        session
    }

    pub fn registry(&self) -> &PluginRegistry {
        &self.registry
    }

    pub fn registry_mut(&mut self) -> &mut PluginRegistry {
        &mut self.registry
    }

    pub fn reset(&mut self) {
        self.root_query.clear();
        self.root_selected = 0;
        self.browse_all_root = false;
        self.active_command = None;
        self.live_preview = None;
        self.view_stack.clear();
        self.action_panel = None;
        self.refresh_root_matches();
    }

    /// Re-indexes commands across all registered plugins (used by tray "Reload Plugins").
    pub fn reload_plugins(&mut self) {
        self.registry.reload_commands();
        self.refresh_root_matches();
    }

    /// Invokes the quick action declared by whichever plugin is currently reporting a
    /// [`shortcut_sdk::StatusActivity`] (e.g. clicking "Stop Recording" in the menu bar).
    pub fn trigger_active_status_action(&mut self) -> Vec<HostSideEffect> {
        let Some((plugin_id, activity)) = self.registry.active_status_activity() else {
            return Vec::new();
        };
        match self.registry.execute(
            &plugin_id,
            &activity.action_command_id,
            &activity.action_args,
        ) {
            Ok(effects) => self.apply_effects(&plugin_id, &activity.action_command_id, effects),
            Err(err) => vec![HostSideEffect::ShowWarning(err.message().to_string())],
        }
    }

    /// Executes an action on the currently focused `ListItem` or `DetailView` matching a
    /// normalized shortcut string such as `"⌘C"`, `"⌘I"`, or `"⌘E"`.
    pub fn trigger_view_shortcut(&mut self, shortcut_badge: &str) -> Option<Vec<HostSideEffect>> {
        let frame = self.view_stack.last()?;
        let action = frame.selected_actions().into_iter().find(|action| {
            action
                .shortcut
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(shortcut_badge))
        })?;
        self.action_panel = None;
        Some(self.execute_view_action(action))
    }

    /// Current text displayed in the single unified input bar.
    pub fn input_text(&self) -> &str {
        if let Some(frame) = self.view_stack.last() {
            &frame.query
        } else if let Some(active) = &self.active_command {
            active.current_value()
        } else {
            &self.root_query
        }
    }

    pub fn input_placeholder(&self) -> String {
        if let Some(frame) = self.view_stack.last() {
            match &frame.view {
                View::List(list) => list
                    .search_placeholder
                    .clone()
                    .unwrap_or_else(|| format!("Filter {}...", list.title)),
                View::Detail(detail) => detail.title.clone(),
            }
        } else if let Some(active) = &self.active_command {
            active
                .command
                .spec
                .arguments
                .get(active.active_index)
                .map(|arg| arg.placeholder.clone())
                .unwrap_or_else(|| "Argument...".to_string())
        } else {
            "Jump anywhere or run a command...".to_string()
        }
    }

    pub fn active_command(&self) -> Option<&ActiveCommand> {
        self.active_command.as_ref()
    }

    pub fn live_preview(&self) -> Option<&Preview> {
        self.live_preview.as_ref()
    }

    pub fn current_view(&self) -> Option<&ViewFrame> {
        self.view_stack.last()
    }

    pub fn view_depth(&self) -> usize {
        self.view_stack.len()
    }

    pub fn action_panel(&self) -> Option<&ActionPanelState> {
        self.action_panel.as_ref()
    }

    pub fn root_selected(&self) -> usize {
        self.root_selected
    }

    /// Whether the adaptive minimalist bar should expand below the input row.
    pub fn should_expand(&self) -> bool {
        if !self.view_stack.is_empty() || self.action_panel.is_some() {
            return true;
        }
        if self.active_command.is_some() {
            return self.live_preview.is_some();
        }
        if self.browse_all_root && !self.root_matches.is_empty() {
            return true;
        }
        !self.root_query.trim().is_empty()
    }

    /// Root commands visible in the adaptive list (empty when bar is collapsed or in arg mode).
    pub fn visible_root_matches(&self) -> &[MatchedCommand] {
        if !self.view_stack.is_empty() || self.active_command.is_some() {
            return &[];
        }
        if self.root_query.trim().is_empty() && !self.browse_all_root {
            return &[];
        }
        &self.root_matches
    }

    /// Returns true if the current root query has an exact leader-key match at index 0.
    pub fn exact_leader_match(&self) -> Option<&MatchedCommand> {
        if !self.view_stack.is_empty() || self.active_command.is_some() {
            return None;
        }
        self.root_matches.first().filter(|m| m.exact_leader)
    }

    /// Called whenever the user edits the unified input text.
    pub fn set_input(&mut self, text: String) {
        self.action_panel = None;

        if let Some(frame) = self.view_stack.last_mut() {
            let is_plugin_managed = matches!(
                &frame.view,
                View::List(list) if list.filter_mode == FilterMode::PluginManaged
            );
            frame.query = text.clone();
            frame.selected_index = 0;

            if is_plugin_managed {
                let plugin_id = frame.plugin_id.clone();
                let command_id = frame.command_id.clone();
                if let Ok(new_view) = self.registry.query(&plugin_id, &command_id, &text)
                    && let Some(top) = self.view_stack.last_mut()
                {
                    top.view = new_view;
                    top.selected_index = 0;
                }
            }
            return;
        }

        if let Some(active) = self.active_command.as_mut() {
            active.set_current_value(text);
            self.refresh_live_preview();
            return;
        }

        self.root_query = text;
        if self.root_query.trim().is_empty() {
            self.browse_all_root = false;
        }
        self.root_selected = 0;
        self.refresh_root_matches();
    }

    /// Handles `Space` at the root bar: if the selected command has an exact leader match
    /// and accepts inline arguments, enters inline argument mode.
    ///
    /// Returns `true` if `Space` was consumed to enter argument mode.
    pub fn try_enter_args_with_space(&mut self) -> bool {
        if !self.view_stack.is_empty() || self.active_command.is_some() || self.action_panel.is_some()
        {
            return false;
        }

        let Some(matched) = self.root_matches.get(self.root_selected) else {
            return false;
        };

        if matched.exact_leader && !matched.command.spec.arguments.is_empty() {
            self.enter_argument_mode(matched.command.clone());
            return true;
        }
        false
    }

    /// Handles `Tab`:
    /// - In Root Search: enters inline argument mode for the selected command if it accepts args.
    /// - In Inline Argument Mode: advances to the next argument slot (if any).
    ///
    /// Returns `true` if `Tab` was consumed.
    pub fn handle_tab(&mut self) -> bool {
        if !self.view_stack.is_empty() || self.action_panel.is_some() {
            return false;
        }

        if let Some(active) = self.active_command.as_mut() {
            if active.active_index + 1 < active.values.len() {
                active.active_index += 1;
                self.refresh_live_preview();
                return true;
            }
            return false;
        }

        if let Some(matched) = self.root_matches.get(self.root_selected)
            && !matched.command.spec.arguments.is_empty()
        {
            self.enter_argument_mode(matched.command.clone());
            return true;
        }

        false
    }

    /// Jumps directly to a specific inline argument chip index (e.g. clicking an earlier arg chip).
    pub fn focus_argument(&mut self, index: usize) -> bool {
        let Some(active) = self.active_command.as_mut() else {
            return false;
        };
        if index < active.values.len() {
            active.active_index = index;
            self.refresh_live_preview();
            return true;
        }
        false
    }

    /// Exits inline argument mode back to root search, restoring the original query.
    pub fn exit_argument_mode(&mut self) -> bool {
        let Some(active) = self.active_command.take() else {
            return false;
        };
        self.root_query = active.origin_query;
        self.refresh_root_matches();
        true
    }

    /// Handles `Shift+Tab`: steps back to the previous argument chip, or exits argument mode.
    ///
    /// Returns `true` if navigation happened.
    pub fn step_back_argument(&mut self) -> bool {
        let Some(active) = self.active_command.as_mut() else {
            return false;
        };

        if active.active_index > 0 {
            active.active_index -= 1;
            self.refresh_live_preview();
            return true;
        }

        self.exit_argument_mode()
    }

    /// Unified Backspace-on-empty navigation across all launcher states:
    /// 1. Closes Action Panel if open.
    /// 2. Pops top plugin view (`DetailView` or `ListView` with empty filter).
    /// 3. Steps back to previous inline argument chip, or exits argument mode to root search.
    ///
    /// Never hides the launcher window on root search (only `Esc` hides).
    pub fn step_back_on_empty_backspace(&mut self) -> bool {
        if self.action_panel.is_some() {
            self.action_panel = None;
            return true;
        }

        if let Some(frame) = self.view_stack.last() {
            let can_pop = match &frame.view {
                View::Detail(_) => true,
                View::List(_) => frame.query.is_empty(),
            };
            if can_pop {
                self.view_stack.pop();
                return true;
            }
            return false;
        }

        self.step_back_argument()
    }

    /// Moves selection up (`delta = -1`) or down (`delta = 1`) in whichever list is active.
    pub fn move_selection(&mut self, delta: isize) {
        if let Some(panel) = self.action_panel.as_mut() {
            let len = panel.actions.len();
            if len > 0 {
                panel.selected_index = wrap_index(panel.selected_index, delta, len);
            }
            return;
        }

        if let Some(frame) = self.view_stack.last_mut() {
            let len = frame.filtered_items().len();
            if len > 0 {
                frame.selected_index = wrap_index(frame.selected_index, delta, len);
            }
            return;
        }

        if self.active_command.is_some() {
            return;
        }

        // Pressing Down on an empty minimalist bar reveals all installed commands!
        if self.root_query.trim().is_empty() && !self.browse_all_root && delta > 0 {
            self.browse_all_root = true;
            self.root_selected = 0;
            self.refresh_root_matches();
            return;
        }

        let len = self.visible_root_matches().len();
        if len > 0 {
            self.root_selected = wrap_index(self.root_selected, delta, len);
            self.refresh_live_preview();
        }
    }

    /// Directly selects a visible index (for mouse clicks).
    pub fn select_index(&mut self, idx: usize) {
        if let Some(panel) = self.action_panel.as_mut() {
            if idx < panel.actions.len() {
                panel.selected_index = idx;
            }
            return;
        }
        if let Some(frame) = self.view_stack.last_mut() {
            if idx < frame.filtered_items().len() {
                frame.selected_index = idx;
            }
            return;
        }
        if idx < self.visible_root_matches().len() {
            self.root_selected = idx;
            self.refresh_live_preview();
        }
    }

    /// Toggles the minimalist Action Panel (`Cmd+K`) when actions exist.
    pub fn toggle_action_panel(&mut self) -> bool {
        if self.action_panel.is_some() {
            self.action_panel = None;
            return true;
        }

        if let Some(frame) = self.view_stack.last() {
            let actions = frame.selected_actions();
            if !actions.is_empty() {
                self.action_panel = Some(ActionPanelState {
                    actions,
                    selected_index: 0,
                });
                return true;
            }
        }
        false
    }

    /// Handles `Escape`:
    /// 1. Closes Action Panel if open.
    /// 2. Pops top plugin view if on a sub-view.
    /// 3. Exits inline argument mode if active.
    /// 4. Clears non-empty root query or hides the launcher window.
    pub fn handle_escape(&mut self) -> Vec<HostSideEffect> {
        if self.action_panel.is_some() {
            self.action_panel = None;
            return Vec::new();
        }

        if self.view_stack.pop().is_some() {
            return Vec::new();
        }

        if self.active_command.is_some() {
            self.active_command = None;
            self.root_query.clear();
            self.browse_all_root = false;
            self.refresh_root_matches();
            return Vec::new();
        }

        if !self.root_query.is_empty() || self.browse_all_root {
            self.root_query.clear();
            self.browse_all_root = false;
            self.refresh_root_matches();
            return Vec::new();
        }

        vec![HostSideEffect::HideWindow]
    }

    /// Handles `Enter` across all modes (Action Panel, Plugin View, Inline Args, Root Command).
    pub fn submit(&mut self) -> Vec<HostSideEffect> {
        // 1. Action panel execution
        if let Some(panel) = self.action_panel.take() {
            if let Some(action) = panel.actions.get(panel.selected_index).cloned() {
                return self.execute_view_action(action);
            }
            return Vec::new();
        }

        // 2. Active plugin view primary action
        if let Some(frame) = self.view_stack.last() {
            if let Some(primary) = frame.selected_actions().into_iter().next() {
                return self.execute_view_action(primary);
            }
            return Vec::new();
        }

        // 3. Inline argument mode execution
        if let Some(active) = self.active_command.clone() {
            if !active.command.spec.args_ready(active.filled_args()) {
                // If user hits Enter before filling the next required arg, advance to it!
                if let Some(next_missing) = active
                    .command
                    .spec
                    .arguments
                    .iter()
                    .enumerate()
                    .find(|(idx, spec)| {
                        spec.required
                            && active
                                .values
                                .get(*idx)
                                .is_none_or(|v| v.trim().is_empty())
                    })
                    .map(|(idx, _)| idx)
                    && let Some(curr) = self.active_command.as_mut()
                {
                    curr.active_index = next_missing;
                    self.refresh_live_preview();
                }
                return Vec::new();
            }

            let plugin_id = active.command.plugin_id.clone();
            let command_id = active.command.spec.id.clone();
            let args = active.values.clone();
            return self.execute_command(&plugin_id, &command_id, &args);
        }

        // 4. Root command execution
        let Some(matched) = self.visible_root_matches().get(self.root_selected).cloned() else {
            return Vec::new();
        };

        let spec = &matched.command.spec;
        if !spec.args_ready(&[]) && !spec.arguments.is_empty() {
            // Command requires arguments: smoothly enter inline argument chips!
            self.enter_argument_mode(matched.command);
            return Vec::new();
        }

        self.execute_command(&matched.command.plugin_id, &matched.command.spec.id, &[])
    }

    fn enter_argument_mode(&mut self, command: RegisteredCommand) {
        let arg_count = command.spec.arguments.len();
        self.active_command = Some(ActiveCommand {
            command,
            values: vec![String::new(); arg_count],
            active_index: 0,
            origin_query: self.root_query.clone(),
        });
        self.refresh_live_preview();
    }

    fn execute_command(
        &mut self,
        plugin_id: &str,
        command_id: &str,
        args: &[String],
    ) -> Vec<HostSideEffect> {
        match self.registry.execute(plugin_id, command_id, args) {
            Ok(effects) => self.apply_effects(plugin_id, command_id, effects),
            Err(err) => vec![HostSideEffect::ShowWarning(err.message().to_string())],
        }
    }

    fn execute_view_action(&mut self, action: Action) -> Vec<HostSideEffect> {
        let Some((plugin_id, command_id)) = self
            .view_stack
            .last()
            .map(|f| (f.plugin_id.clone(), f.command_id.clone()))
        else {
            return Vec::new();
        };

        match action.target {
            ActionTarget::Direct { effects } => {
                self.apply_effects(&plugin_id, &command_id, effects)
            }
            ActionTarget::Callback {
                command_id: cb_command,
                item_id,
                payload,
            } => {
                match self.registry.action(
                    &plugin_id,
                    &cb_command,
                    &action.id,
                    item_id.as_deref(),
                    payload.as_deref(),
                ) {
                    Ok(effects) => self.apply_effects(&plugin_id, &cb_command, effects),
                    Err(err) => vec![HostSideEffect::ShowWarning(err.message().to_string())],
                }
            }
        }
    }

    fn apply_effects(
        &mut self,
        plugin_id: &str,
        command_id: &str,
        effects: Vec<Effect>,
    ) -> Vec<HostSideEffect> {
        let mut host_effects = Vec::new();

        for effect in effects {
            match effect {
                Effect::OpenUrl { url } => host_effects.push(HostSideEffect::OpenUrl(url)),
                Effect::OpenPath { path } => host_effects.push(HostSideEffect::OpenPath(path)),
                Effect::CopyToClipboard { text } => {
                    host_effects.push(HostSideEffect::CopyToClipboard(text))
                }
                Effect::CopyImageToClipboard { path } => {
                    host_effects.push(HostSideEffect::CopyImageToClipboard(path))
                }
                Effect::ShowHud { message } => host_effects.push(HostSideEffect::ShowHud(message)),
                Effect::PushView { view } => {
                    self.active_command = None;
                    self.live_preview = None;
                    self.action_panel = None;
                    self.view_stack.push(ViewFrame {
                        plugin_id: plugin_id.to_string(),
                        command_id: command_id.to_string(),
                        view,
                        query: String::new(),
                        selected_index: 0,
                    });
                }
                Effect::ReplaceView { view } => {
                    self.action_panel = None;
                    if let Some(top) = self.view_stack.last_mut() {
                        top.view = view;
                        top.selected_index = 0;
                    } else {
                        self.view_stack.push(ViewFrame {
                            plugin_id: plugin_id.to_string(),
                            command_id: command_id.to_string(),
                            view,
                            query: String::new(),
                            selected_index: 0,
                        });
                    }
                }
                Effect::PopView => {
                    self.action_panel = None;
                    self.view_stack.pop();
                }
                Effect::PopToRoot => {
                    self.reset();
                }
                Effect::HideWindow => {
                    self.reset();
                    host_effects.push(HostSideEffect::HideWindow);
                }
                Effect::ReloadCommands => {
                    self.registry.reload_commands();
                    self.refresh_root_matches();
                }
                Effect::OpenSettings { plugin_id } => {
                    self.reset();
                    host_effects.push(HostSideEffect::HideWindow);
                    host_effects.push(HostSideEffect::OpenSettings(plugin_id));
                }
            }
        }

        host_effects
    }

    fn refresh_root_matches(&mut self) {
        self.root_matches = self.registry.search_commands(&self.root_query);
        if self.root_selected >= self.root_matches.len() {
            self.root_selected = 0;
        }
        self.refresh_live_preview();
    }

    fn refresh_live_preview(&mut self) {
        if let Some(active) = &self.active_command {
            let preview = self.registry.preview(
                &active.command.plugin_id,
                &active.command.spec.id,
                active.filled_args(),
            );
            self.live_preview = preview.or_else(|| {
                let ready = active.command.spec.args_ready(active.filled_args());
                let detail = active
                    .values
                    .iter()
                    .enumerate()
                    .map(|(idx, val)| {
                        let name = active
                            .command
                            .spec
                            .arguments
                            .get(idx)
                            .map(|a| a.name.as_str())
                            .unwrap_or("arg");
                        if val.is_empty() {
                            format!("{name}: ...")
                        } else {
                            format!("{name}: {val}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("  ·  ");
                Some(Preview::new(&active.command.spec.title, detail, ready))
            });
            return;
        }

        if self.root_query.trim().is_empty() {
            self.live_preview = None;
            return;
        }

        if let Some(matched) = self.root_matches.get(self.root_selected) {
            self.live_preview =
                self.registry
                    .preview(&matched.command.plugin_id, &matched.command.spec.id, &[]);
        } else {
            self.live_preview = None;
        }
    }
}

fn wrap_index(current: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let next = (current as isize + delta).rem_euclid(len as isize);
    next as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use shortcut_sdk::{
        ArgumentSpec, CommandSpec, ListView, Plugin, PluginContext, PluginMetadata, PluginResult,
    };
    use std::path::PathBuf;

    struct DemoPlugin;

    impl Plugin for DemoPlugin {
        fn metadata(&self) -> PluginMetadata {
            PluginMetadata {
                id: "demo".into(),
                name: "Demo".into(),
                description: "Demo plugin".into(),
                version: "0.1.0".into(),
                author: None,
            }
        }

        fn commands(&self, _ctx: &PluginContext) -> Vec<CommandSpec> {
            vec![
                CommandSpec::new("google", "Google")
                    .leader("g")
                    .argument(ArgumentSpec::required("query", "Search query"))
                    .can_run_without_args(true),
                CommandSpec::new("list", "Browse Items").leader("ls"),
            ]
        }

        fn preview(
            &self,
            command_id: &str,
            args: &[String],
            _ctx: &PluginContext,
        ) -> Option<Preview> {
            if command_id != "google" {
                return None;
            }
            if args.is_empty() {
                Some(Preview::new("Google", "https://www.google.com/", true))
            } else {
                let q = &args[0];
                Some(Preview::new(
                    "Google",
                    format!("https://www.google.com/search?q={q}"),
                    !q.trim().is_empty(),
                ))
            }
        }

        fn execute(
            &self,
            command_id: &str,
            args: &[String],
            _ctx: &PluginContext,
        ) -> PluginResult<Vec<Effect>> {
            match command_id {
                "google" => {
                    let url = if args.is_empty() {
                        "https://www.google.com/".to_string()
                    } else {
                        format!("https://www.google.com/search?q={}", args[0])
                    };
                    Ok(vec![Effect::open_url(url), Effect::HideWindow])
                }
                "list" => {
                    let view = View::List(ListView::new(
                        "Demo Items",
                        vec![
                            ListItem::new("alpha", "Alpha").action(Action::direct(
                                "copy",
                                "Copy Alpha",
                                vec![Effect::copy("alpha"), Effect::HideWindow],
                            )),
                            ListItem::new("beta", "Beta").action(Action::direct(
                                "copy",
                                "Copy Beta",
                                vec![Effect::copy("beta"), Effect::HideWindow],
                            )),
                        ],
                    ));
                    Ok(vec![Effect::push_view(view)])
                }
                _ => unreachable!(),
            }
        }
    }

    fn make_session() -> LauncherSession {
        let mut registry = PluginRegistry::new(PathBuf::from("/tmp/shortcut-test"));
        registry.register(DemoPlugin);
        LauncherSession::new(registry)
    }

    #[test]
    fn minimalist_bar_starts_collapsed_and_expands_on_typing() {
        let mut session = make_session();
        assert!(!session.should_expand());
        assert!(session.visible_root_matches().is_empty());

        session.set_input("g".into());
        assert!(session.should_expand());
        assert_eq!(session.visible_root_matches()[0].command.spec.id, "google");
        assert!(session.exact_leader_match().is_some());
        assert_eq!(
            session.live_preview().unwrap().detail,
            "https://www.google.com/"
        );
    }

    #[test]
    fn leader_space_placeholder_flow() {
        let mut session = make_session();
        session.set_input("g".into());
        assert!(session.try_enter_args_with_space());
        assert!(session.active_command().is_some());
        assert!(!session.live_preview().unwrap().ready);

        session.set_input("gpui".into());
        assert!(session.live_preview().unwrap().ready);
        assert_eq!(
            session.live_preview().unwrap().detail,
            "https://www.google.com/search?q=gpui"
        );

        let effects = session.submit();
        assert_eq!(
            effects,
            vec![
                HostSideEffect::OpenUrl("https://www.google.com/search?q=gpui".into()),
                HostSideEffect::HideWindow,
            ]
        );
    }

    #[test]
    fn backspace_on_empty_steps_back_across_args_and_views() {
        let mut session = make_session();
        session.set_input("g".into());
        assert!(session.handle_tab());
        assert!(session.active_command().is_some());

        // Backspace on empty first arg pops command chip back to root query "g"
        assert!(session.step_back_on_empty_backspace());
        assert!(session.active_command().is_none());
        assert_eq!(session.input_text(), "g");

        // Backspace at root does not trigger step-back
        assert!(!session.step_back_on_empty_backspace());

        // Enter ListView -> open Action Panel -> Backspace closes panel -> Backspace pops ListView
        session.set_input("ls".into());
        assert!(session.submit().is_empty());
        assert_eq!(session.view_depth(), 1);

        assert!(session.toggle_action_panel());
        assert!(session.step_back_on_empty_backspace());
        assert!(session.action_panel().is_none());
        assert_eq!(session.view_depth(), 1);

        assert!(session.step_back_on_empty_backspace());
        assert_eq!(session.view_depth(), 0);
    }

    #[test]
    fn plugin_list_view_filtering_and_action_panel() {
        let mut session = make_session();
        session.set_input("ls".into());
        let effects = session.submit();
        assert!(effects.is_empty());
        assert_eq!(session.view_depth(), 1);

        session.set_input("bet".into());
        assert_eq!(session.current_view().unwrap().filtered_items().len(), 1);
        assert_eq!(
            session.current_view().unwrap().filtered_items()[0].id,
            "beta"
        );

        assert!(session.toggle_action_panel());
        assert!(session.action_panel().is_some());

        let effects = session.submit();
        assert_eq!(
            effects,
            vec![
                HostSideEffect::CopyToClipboard("beta".into()),
                HostSideEffect::HideWindow,
            ]
        );
    }
}
