use std::collections::BTreeMap;

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    Render, Subscription, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions, div,
    prelude::*, px, rgba, size,
};
use gpui_ce_elements::editable_text::{
    EditableTextState, StringStorage,
    actions::{Enter, Escape, Tab},
    text_area, text_input,
};
use shortcut_core::{CoreConfig, HostSideEffect, Settings, ThemeMode, ThemePalette};
use shortcut_sdk::{CollectionFieldSpec, CollectionItem, SettingFieldKind};

use crate::focus_ring::{
    FOCUS_RING_CONTEXT, FocusNext, FocusPrev, FocusRing, cycle_focus_or_window,
};
use crate::hotkey::{HotkeyController, parse_hotkey, spec_from_gpui_keystroke};
use crate::icons::{self, VectorIcon};
use crate::launcher_view::{LauncherView, PluginDetail};
use crate::theme::Theme;
use crate::tray::TrayHandle;
use crate::ui;
use crate::updater::{self, CURRENT_VERSION, CheckOutcome, ReleaseUpdate, UpdateState};

const SETTINGS_WIDTH: f32 = 820.0;
const SETTINGS_HEIGHT: f32 = 600.0;
const PANE_FOOTER_HEIGHT: f32 = 48.0;
const SIDEBAR_WIDTH: f32 = 184.0;
const TABLE_KEY_COL_WIDTH: f32 = 96.0;
const TABLE_NAME_COL_WIDTH: f32 = 128.0;
const TABLE_CMD_COL_WIDTH: f32 = 152.0;
const TABLE_ACTIONS_COL_WIDTH: f32 = 88.0;

const HOTKEY_PRESETS: [(&str, &str); 4] = [
    ("Cmd+Shift+K", "⇧⌘K"),
    ("Option+Space", "⌥Space"),
    ("Ctrl+Space", "⌃Space"),
    ("Cmd+Shift+Space", "⇧⌘Space"),
];

const TIMEOUT_OPTIONS: [(u64, &str); 4] = [
    (2_000, "2s"),
    (5_000, "5s"),
    (10_000, "10s"),
    (15_000, "15s"),
];

/// Shared application handle stored in GPUI global state so any entry point (menu bar tray,
/// launcher `⌘,`, or plugin `Effect::OpenSettings`) can coordinate cleanly.
pub struct AppController {
    pub config: CoreConfig,
    pub settings: Settings,
    pub launcher_window: WindowHandle<LauncherView>,
    pub settings_window: Option<WindowHandle<SettingsView>>,
    pub update_state: UpdateState,
}

impl gpui::Global for AppController {}

/// Updates the shared self-updater state, refreshes the menu bar tray item label,
/// and notifies the Settings window if it is currently open.
pub fn set_update_state(state: UpdateState, cx: &mut App) {
    if let Some(tray) = cx.try_global::<TrayHandle>() {
        let available_version = match &state {
            UpdateState::Available(rel) => Some(rel.version.as_str()),
            _ => None,
        };
        tray.set_update_available(available_version);
    }

    let settings_window = if cx.has_global::<AppController>() {
        let app = cx.global_mut::<AppController>();
        app.update_state = state;
        app.settings_window
    } else {
        None
    };

    if let Some(handle) = settings_window {
        let _ = handle.update(cx, |_, _, cx| {
            cx.notify();
        });
    }
}

/// Checks GitHub Releases on a background thread. When `silent` is true (used for the
/// quiet startup check), network errors and up-to-date results are ignored without changing UI.
pub fn start_update_check(silent: bool, cx: &mut App) {
    let busy = cx.try_global::<AppController>().is_some_and(|app| {
        matches!(
            app.update_state,
            UpdateState::Checking | UpdateState::Installing { .. }
        )
    });
    if busy {
        return;
    }

    if !silent {
        set_update_state(UpdateState::Checking, cx);
    }

    cx.spawn(async move |async_cx| {
        let outcome = async_cx
            .background_executor()
            .spawn(async { updater::check_for_update() })
            .await;

        async_cx.update(|cx| match outcome {
            Ok(CheckOutcome::UpdateAvailable(rel)) => {
                set_update_state(UpdateState::Available(rel), cx);
            }
            Ok(CheckOutcome::UpToDate) => {
                if !silent {
                    set_update_state(UpdateState::UpToDate, cx);
                }
            }
            Err(err) => {
                if !silent {
                    set_update_state(UpdateState::Error(err), cx);
                }
            }
        });
    })
    .detach();
}

/// Downloads, SHA-256 verifies, stages, and schedules an atomic bundle swap for `update`,
/// then quits Shortcut cleanly so the detached helper replaces `Shortcut.app` and relaunches.
pub fn start_update_install(update: ReleaseUpdate, cx: &mut App) {
    let already_installing = cx
        .try_global::<AppController>()
        .is_some_and(|app| matches!(app.update_state, UpdateState::Installing { .. }));
    if already_installing {
        return;
    }

    let version = update.version.clone();
    set_update_state(
        UpdateState::Installing {
            version: version.clone(),
            stage: format!("Downloading & verifying v{version}…"),
        },
        cx,
    );

    cx.spawn(async move |async_cx| {
        let result = async_cx
            .background_executor()
            .spawn(async move { updater::download_and_schedule_install(&update) })
            .await;

        match result {
            Ok(()) => {
                async_cx.update(|cx| {
                    set_update_state(
                        UpdateState::Installing {
                            version,
                            stage: "Installing & restarting…".to_string(),
                        },
                        cx,
                    );
                });
                async_cx
                    .background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
                async_cx.update(|cx| cx.quit());
            }
            Err(err) => {
                async_cx.update(|cx| {
                    set_update_state(UpdateState::Error(err), cx);
                });
            }
        }
    })
    .detach();
}

/// Opens Settings on the General tab and initiates an update check if one isn't already active
/// or waiting for user confirmation to install.
pub fn open_settings_for_updates(cx: &mut App) {
    open_or_focus_settings(None, cx);

    if let Some(handle) = cx
        .try_global::<AppController>()
        .and_then(|app| app.settings_window)
    {
        let _ = handle.update(cx, |view, window, cx| {
            view.tab = SettingsTab::General;
            view.collection_editor = None;
            window.focus(&view.focus_handle, cx);
            cx.notify();
        });
    }

    let should_check = cx.try_global::<AppController>().is_none_or(|app| {
        matches!(
            app.update_state,
            UpdateState::Idle | UpdateState::UpToDate | UpdateState::Error(_)
        )
    });
    if should_check {
        start_update_check(false, cx);
    }
}

/// Opens the self-contained native Settings window, or focuses it if already open.
/// When `target_plugin` is `Some(id)`, switches directly to the Plugins tab with `id` selected.
pub fn open_or_focus_settings(target_plugin: Option<String>, cx: &mut App) {
    let existing = cx
        .try_global::<AppController>()
        .and_then(|app| app.settings_window);

    if let Some(handle) = existing {
        let focused = handle
            .update(cx, |view, window, cx| {
                view.refresh_from_globals(target_plugin.clone(), window, cx);
                crate::platform::focus_normal_window(window, cx);
                cx.notify();
            })
            .is_ok();
        if focused {
            return;
        }
    }

    let bounds = Bounds::centered(None, size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)), cx);
    let options = WindowOptions::default()
        .window_bounds(WindowBounds::Windowed(bounds))
        .titlebar(Some(TitlebarOptions {
            title: Some("Shortcut Settings".into()),
            appears_transparent: true,
            ..Default::default()
        }))
        .is_resizable(false)
        .is_minimizable(true);

    let Ok(window_handle) = cx.open_window(options, move |window, cx| {
        crate::platform::focus_normal_window(window, cx);
        cx.new(|cx| SettingsView::new(target_plugin, window, cx))
    }) else {
        return;
    };

    if cx.has_global::<AppController>() {
        cx.global_mut::<AppController>().settings_window = Some(window_handle);
    }
}

/// Pushes a fresh plugin snapshot into an already-open Settings window (if any)
/// so live plugin state — e.g. Caffeinate toggles, Clipboard counts, or Snippets — stays in sync
/// whenever commands execute from the launcher or tray.
pub fn notify_settings_plugins_changed(details: Vec<PluginDetail>, cx: &mut App) {
    let Some(handle) = cx
        .try_global::<AppController>()
        .and_then(|app| app.settings_window)
    else {
        return;
    };
    let _ = handle.update(cx, |view, window, cx| {
        view.refresh_plugin_state_live(details, window, cx);
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Plugins,
}

/// Active dedicated form state for adding or editing a collection item inside a plugin's schema.
struct CollectionEditorState {
    plugin_id: String,
    item_label: String,
    /// `None` when adding a new item; `Some(id)` when editing an existing item.
    editing_id: Option<String>,
    fields: Vec<CollectionFieldSpec>,
    inputs: Vec<Entity<EditableTextState>>,
    focus_ring: FocusRing,
    _focus_subs: Vec<Subscription>,
}

/// Ordered focus handles for interactive controls on the General tab so `Tab` / `Shift+Tab`
/// and `Space` / `Enter` / `←` / `→` work across the entire Settings window.
struct GeneralFocusHandles {
    record_hotkey: FocusHandle,
    theme_mode: FocusHandle,
    theme_palette: FocusHandle,
    hide_on_blur: FocusHandle,
    max_results: FocusHandle,
    script_timeout: FocusHandle,
    copy_path: FocusHandle,
    open_folder: FocusHandle,
    check_updates: FocusHandle,
    ring: FocusRing,
    _subs: Vec<Subscription>,
}

impl GeneralFocusHandles {
    fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let record_hotkey = cx.focus_handle().tab_stop(true).tab_index(0);
        let theme_mode = cx.focus_handle().tab_stop(true).tab_index(1);
        let theme_palette = cx.focus_handle().tab_stop(true).tab_index(2);
        let hide_on_blur = cx.focus_handle().tab_stop(true).tab_index(3);
        let max_results = cx.focus_handle().tab_stop(true).tab_index(4);
        let script_timeout = cx.focus_handle().tab_stop(true).tab_index(5);
        let copy_path = cx.focus_handle().tab_stop(true).tab_index(6);
        let open_folder = cx.focus_handle().tab_stop(true).tab_index(7);
        let check_updates = cx.focus_handle().tab_stop(true).tab_index(8);
        let ring = FocusRing::new(vec![
            record_hotkey.clone(),
            theme_mode.clone(),
            theme_palette.clone(),
            hide_on_blur.clone(),
            max_results.clone(),
            script_timeout.clone(),
            copy_path.clone(),
            open_folder.clone(),
            check_updates.clone(),
        ]);
        let subs = ring.observe_focus(window, cx);
        Self {
            record_hotkey,
            theme_mode,
            theme_palette,
            hide_on_blur,
            max_results,
            script_timeout,
            copy_path,
            open_folder,
            check_updates,
            ring,
            _subs: subs,
        }
    }
}

pub struct SettingsView {
    tab: SettingsTab,
    focus_handle: FocusHandle,
    general_focus: GeneralFocusHandles,
    recording_hotkey: bool,
    status_notice: Option<(String, bool)>,
    plugins: Vec<PluginDetail>,
    selected_plugin_id: Option<String>,
    collection_editor: Option<CollectionEditorState>,
    scalar_inputs: BTreeMap<String, Entity<EditableTextState>>,
    scalar_focus_ring: FocusRing,
    scalar_focus_subs: Vec<Subscription>,
    _appearance_sub: Subscription,
    _activation_sub: Subscription,
    theme: Theme,
}

impl SettingsView {
    pub fn new(
        target_plugin: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let general_focus = GeneralFocusHandles::new(window, cx);
        window.focus(&focus_handle, cx);

        let appearance_sub = cx.observe_window_appearance(window, |this, window, cx| {
            let s = Self::current_settings(cx);
            this.theme = Theme::resolve(s.palette, s.theme, window.appearance());
            cx.notify();
        });

        let activation_sub = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                let details = Self::read_plugin_details(cx);
                this.refresh_plugin_state_live(details, window, cx);
            }
        });

        let initial_settings = Self::current_settings(cx);
        let initial_theme = Theme::resolve(
            initial_settings.palette,
            initial_settings.theme,
            window.appearance(),
        );

        let plugins = Self::read_plugin_details(cx);
        let (tab, selected_plugin_id) = match target_plugin {
            Some(id) => (SettingsTab::Plugins, Some(id)),
            None => (
                SettingsTab::General,
                plugins.first().map(|p| p.id.clone()),
            ),
        };

        let mut view = Self {
            tab,
            focus_handle,
            general_focus,
            recording_hotkey: false,
            status_notice: None,
            plugins,
            selected_plugin_id,
            collection_editor: None,
            scalar_inputs: BTreeMap::new(),
            scalar_focus_ring: FocusRing::default(),
            scalar_focus_subs: Vec::new(),
            _appearance_sub: appearance_sub,
            _activation_sub: activation_sub,
            theme: initial_theme,
        };
        view.sync_scalar_inputs(window, cx);
        view
    }

    /// Updates plugin state in-place without disrupting an open collection editor or active text input.
    pub fn refresh_plugin_state_live(
        &mut self,
        details: Vec<PluginDetail>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.plugins = details;
        if self.selected_plugin_id.is_none()
            || !self
                .plugins
                .iter()
                .any(|p| Some(p.id.as_str()) == self.selected_plugin_id.as_deref())
        {
            self.selected_plugin_id = self.plugins.first().map(|p| p.id.clone());
        }
        let editing_scalar_text = self
            .scalar_inputs
            .values()
            .any(|input| input.read(cx).focus_handle(cx).is_focused(window));
        if self.collection_editor.is_none() && !editing_scalar_text {
            self.sync_scalar_inputs(window, cx);
        }
        cx.notify();
    }

    pub fn refresh_from_globals(
        &mut self,
        target_plugin: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.plugins = Self::read_plugin_details(cx);
        self.recording_hotkey = false;
        self.collection_editor = None;
        if let Some(id) = target_plugin {
            self.tab = SettingsTab::Plugins;
            self.selected_plugin_id = Some(id);
        } else if self.selected_plugin_id.is_none() {
            self.selected_plugin_id = self.plugins.first().map(|p| p.id.clone());
        }
        self.sync_scalar_inputs(window, cx);
    }

    fn read_plugin_details(cx: &App) -> Vec<PluginDetail> {
        let Some(launcher_window) = cx
            .try_global::<AppController>()
            .map(|app| app.launcher_window)
        else {
            return Vec::new();
        };
        launcher_window
            .read_with(cx, |launcher, _| launcher.plugin_details())
            .unwrap_or_default()
    }

    fn current_settings(cx: &App) -> Settings {
        cx.try_global::<AppController>()
            .map(|app| app.settings.clone())
            .unwrap_or_default()
    }

    fn current_update_state(cx: &App) -> UpdateState {
        cx.try_global::<AppController>()
            .map(|app| app.update_state.clone())
            .unwrap_or_default()
    }

    fn config_dir_string(cx: &App) -> String {
        cx.try_global::<AppController>()
            .map(|app| app.config.config_dir().display().to_string())
            .unwrap_or_else(|| "~/.kihana/shortcut".to_string())
    }

    fn selected_plugin(&self) -> Option<&PluginDetail> {
        let id = self.selected_plugin_id.as_deref()?;
        self.plugins.iter().find(|p| p.id == id)
    }

    fn sync_scalar_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scalar_inputs.clear();
        self.scalar_focus_subs.clear();
        let mut handles = Vec::new();
        let fields = self
            .selected_plugin()
            .and_then(|p| p.settings_schema.as_ref())
            .map(|s| s.fields.clone())
            .unwrap_or_default();

        for field in fields {
            if matches!(field.kind, SettingFieldKind::Text { .. }) {
                let initial = field.value.clone();
                let end = initial.chars().count();
                let entity = cx.new(|cx| {
                    let mut state = EditableTextState::new(StringStorage::default(), cx);
                    state.emplace(&initial, cx);
                    state.move_to(end, cx);
                    state
                });
                handles.push(entity.read(cx).focus_handle(cx));
                self.scalar_inputs.insert(field.key, entity);
            }
        }
        self.scalar_focus_ring = FocusRing::new(handles);
        self.scalar_focus_subs = self.scalar_focus_ring.observe_focus(window, cx);
    }

    fn active_focus_ring(&self) -> Option<&FocusRing> {
        if let Some(editor) = &self.collection_editor {
            return Some(&editor.focus_ring);
        }
        match self.tab {
            SettingsTab::General => Some(&self.general_focus.ring),
            SettingsTab::Plugins if !self.scalar_focus_ring.is_empty() => {
                Some(&self.scalar_focus_ring)
            }
            SettingsTab::Plugins => None,
        }
    }

    fn cycle_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let moved = cycle_focus_or_window(self.active_focus_ring(), forward, window, cx);
        if moved {
            cx.notify();
        }
        moved
    }

    fn submit_focused_scalar_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(plugin_id) = self.selected_plugin_id.clone() else {
            return false;
        };
        let focused = self
            .scalar_inputs
            .iter()
            .find(|(_, input)| input.read(cx).focus_handle(cx).is_focused(window))
            .map(|(key, input)| (key.clone(), input.read(cx).as_str().to_string()));
        if let Some((key, value)) = focused {
            self.save_scalar_setting(&plugin_id, &key, &value, window, cx);
            true
        } else {
            false
        }
    }

    fn move_selected_plugin(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.plugins.is_empty() {
            return;
        }
        let current = self
            .selected_plugin_id
            .as_deref()
            .and_then(|id| self.plugins.iter().position(|p| p.id == id))
            .unwrap_or(0);
        let next = (current as isize + delta).rem_euclid(self.plugins.len() as isize) as usize;
        self.selected_plugin_id = Some(self.plugins[next].id.clone());
        self.collection_editor = None;
        self.status_notice = None;
        self.sync_scalar_inputs(window, cx);
        cx.notify();
    }

    fn persist_and_propagate(&mut self, updated: Settings, cx: &mut Context<Self>) {
        let save_result = cx
            .try_global::<AppController>()
            .map(|app| app.config.save_settings(&updated))
            .unwrap_or(Ok(()));

        if cx.has_global::<AppController>() {
            cx.global_mut::<AppController>().settings = updated.clone();
        }

        let hotkey_display = cx
            .try_global::<HotkeyController>()
            .map(HotkeyController::display)
            .unwrap_or_else(|| {
                parse_hotkey(&updated.hotkey)
                    .map(|p| p.display)
                    .unwrap_or_else(|| updated.hotkey.clone())
            });

        if let Some(tray) = cx.try_global::<TrayHandle>() {
            tray.update_hotkey_display(&hotkey_display);
        }

        if let Some(launcher_window) = cx
            .try_global::<AppController>()
            .map(|app| app.launcher_window)
        {
            let _ = launcher_window.update(cx, |launcher, window, cx| {
                launcher.apply_settings(updated, hotkey_display, window, cx);
            });
        }

        if let Err(err) = save_result {
            self.status_notice = Some((err, false));
        }
        self.plugins = Self::read_plugin_details(cx);
        cx.notify();
    }

    fn apply_hotkey_spec(&mut self, spec: &str, cx: &mut Context<Self>) {
        let rebind_result = cx
            .has_global::<HotkeyController>()
            .then(|| cx.global_mut::<HotkeyController>().rebind(spec));

        match rebind_result {
            Some(Ok(parsed)) => {
                self.recording_hotkey = false;
                let mut updated = Self::current_settings(cx);
                updated.hotkey = parsed.spec;
                self.status_notice = Some((format!("Shortcut updated to {}", parsed.display), true));
                self.persist_and_propagate(updated, cx);
            }
            Some(Err(err)) => {
                self.recording_hotkey = false;
                self.status_notice = Some((err, false));
                cx.notify();
            }
            None => {
                self.recording_hotkey = false;
                self.status_notice = Some(("Hotkey controller unavailable".into(), false));
                cx.notify();
            }
        }
    }

    fn reload_all_plugins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(launcher_window) = cx
            .try_global::<AppController>()
            .map(|app| app.launcher_window)
        {
            let _ = launcher_window.update(cx, |launcher, window, cx| {
                launcher.reload_plugins(window, cx);
            });
        }
        self.plugins = Self::read_plugin_details(cx);
        self.sync_scalar_inputs(window, cx);
        self.status_notice = Some(("Plugins reloaded".into(), true));
        cx.notify();
    }

    fn start_collection_editor(
        &mut self,
        plugin_id: String,
        item_label: String,
        fields: Vec<CollectionFieldSpec>,
        existing: Option<&CollectionItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inputs: Vec<Entity<EditableTextState>> = fields
            .iter()
            .map(|field| {
                let initial = existing
                    .and_then(|item| item.values.get(&field.key))
                    .cloned()
                    .unwrap_or_default();
                let end = initial.chars().count();
                cx.new(|cx| {
                    let mut state = EditableTextState::new(StringStorage::default(), cx);
                    state.emplace(&initial, cx);
                    state.move_to(end, cx);
                    state
                })
            })
            .collect();

        let focus_handles: Vec<FocusHandle> = inputs
            .iter()
            .map(|input| input.read(cx).focus_handle(cx))
            .collect();
        let focus_ring = FocusRing::new(focus_handles);
        let focus_subs = focus_ring.observe_focus(window, cx);
        focus_ring.focus_first(window, cx);

        self.collection_editor = Some(CollectionEditorState {
            plugin_id,
            item_label,
            editing_id: existing.map(|i| i.id.clone()),
            fields,
            inputs,
            focus_ring,
            _focus_subs: focus_subs,
        });
        self.status_notice = None;
        cx.notify();
    }

    fn focused_editor_field_is_multiline(&self, window: &Window) -> bool {
        let Some(editor) = &self.collection_editor else {
            return false;
        };
        editor
            .focus_ring
            .focused_index(window)
            .and_then(|idx| editor.fields.get(idx))
            .is_some_and(|spec| spec.multiline)
    }

    fn close_collection_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.collection_editor = None;
        self.status_notice = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn submit_collection_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.collection_editor.as_ref() else {
            return;
        };

        let plugin_id = editor.plugin_id.clone();
        let editing_id = editor.editing_id.clone();
        let mut values = BTreeMap::new();
        for (spec, input) in editor.fields.iter().zip(editor.inputs.iter()) {
            values.insert(spec.key.clone(), input.read(cx).as_str().to_string());
        }

        let Some(launcher_window) = cx
            .try_global::<AppController>()
            .map(|app| app.launcher_window)
        else {
            return;
        };

        let result = launcher_window
            .update(cx, |launcher, _window, cx| {
                launcher.upsert_plugin_collection_item(
                    &plugin_id,
                    editing_id.as_deref(),
                    &values,
                    cx,
                )
            })
            .unwrap_or_else(|e| Err(e.to_string()));

        match result {
            Ok(hud) => {
                self.collection_editor = None;
                self.plugins = Self::read_plugin_details(cx);
                self.status_notice = Some((hud.unwrap_or_else(|| "Saved".into()), true));
                window.focus(&self.focus_handle, cx);
            }
            Err(err) => {
                self.status_notice = Some((err, false));
            }
        }
        cx.notify();
    }

    fn delete_collection_item(
        &mut self,
        plugin_id: &str,
        item_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(launcher_window) = cx
            .try_global::<AppController>()
            .map(|app| app.launcher_window)
        else {
            return;
        };

        let result = launcher_window
            .update(cx, |launcher, _window, cx| {
                launcher.delete_plugin_collection_item(plugin_id, item_id, cx)
            })
            .unwrap_or_else(|e| Err(e.to_string()));

        match result {
            Ok(hud) => {
                if self
                    .collection_editor
                    .as_ref()
                    .and_then(|e| e.editing_id.as_deref())
                    == Some(item_id)
                {
                    self.collection_editor = None;
                }
                self.plugins = Self::read_plugin_details(cx);
                self.status_notice = Some((hud.unwrap_or_else(|| "Deleted".into()), true));
            }
            Err(err) => {
                self.status_notice = Some((err, false));
            }
        }
        cx.notify();
    }

    fn save_scalar_setting(
        &mut self,
        plugin_id: &str,
        key: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(launcher_window) = cx
            .try_global::<AppController>()
            .map(|app| app.launcher_window)
        else {
            return;
        };

        let result = launcher_window
            .update(cx, |launcher, _window, cx| {
                launcher.save_plugin_setting(plugin_id, key, value, cx)
            })
            .unwrap_or_else(|e| Err(e.to_string()));

        match result {
            Ok(hud) => {
                self.plugins = Self::read_plugin_details(cx);
                self.sync_scalar_inputs(window, cx);
                self.status_notice = Some((hud.unwrap_or_else(|| "Setting saved".into()), true));
            }
            Err(err) => {
                self.status_notice = Some((err, false));
            }
        }
        cx.notify();
    }

    fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;

        if self.recording_hotkey {
            if key == "escape" {
                self.recording_hotkey = false;
                self.status_notice = None;
                cx.notify();
                window.prevent_default();
                cx.stop_propagation();
                return;
            }

            if let Some(spec) = spec_from_gpui_keystroke(&event.keystroke) {
                self.apply_hotkey_spec(&spec, cx);
                window.prevent_default();
                cx.stop_propagation();
            } else {
                self.status_notice = Some((
                    "Hold ⌘, ⌥, or ⌃ together with a key (Esc to cancel)".into(),
                    false,
                ));
                cx.notify();
                window.prevent_default();
                cx.stop_propagation();
            }
            return;
        }

        // Standard window / tab shortcuts
        if mods.platform {
            match key.to_ascii_lowercase().as_str() {
                "w" => {
                    window.remove_window();
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                "1" => {
                    self.tab = SettingsTab::General;
                    self.collection_editor = None;
                    window.focus(&self.focus_handle, cx);
                    cx.notify();
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                "2" => {
                    self.tab = SettingsTab::Plugins;
                    self.plugins = Self::read_plugin_details(cx);
                    if self.selected_plugin_id.is_none() {
                        self.selected_plugin_id = self.plugins.first().map(|p| p.id.clone());
                    }
                    self.sync_scalar_inputs(window, cx);
                    window.focus(&self.focus_handle, cx);
                    cx.notify();
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                "r" if self.tab == SettingsTab::Plugins && self.collection_editor.is_none() => {
                    self.reload_all_plugins(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                "n" if self.tab == SettingsTab::Plugins && self.collection_editor.is_none() => {
                    if let Some(plugin) = self.selected_plugin().cloned()
                        && let Some(collection) =
                            plugin.settings_schema.as_ref().and_then(|s| s.collection.as_ref())
                    {
                        self.start_collection_editor(
                            plugin.id,
                            collection.item_label.clone(),
                            collection.fields.clone(),
                            None,
                            window,
                            cx,
                        );
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    return;
                }
                _ => {}
            }
        }

        // Collection form keyboard navigation fallback (⌘Enter / Enter / Esc / Tab)
        if self.collection_editor.is_some() {
            match key {
                "escape" => {
                    self.close_collection_editor(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
                "enter" if mods.platform => {
                    self.submit_collection_editor(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
                "enter" if !mods.shift && !self.focused_editor_field_is_multiline(window) => {
                    self.submit_collection_editor(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
                "tab" if self.cycle_focus(!mods.shift, window, cx) => {
                    window.prevent_default();
                    cx.stop_propagation();
                }
                _ => {}
            }
            return;
        }

        // General tab keyboard activation for focused controls (Space / Enter / ← / →)
        if self.tab == SettingsTab::General {
            if self.general_focus.record_hotkey.is_focused(window)
                && matches!(key, "enter" | "space")
            {
                self.recording_hotkey = true;
                self.status_notice = None;
                window.focus(&self.focus_handle, cx);
                cx.notify();
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            if self.general_focus.theme_mode.is_focused(window) && matches!(key, "left" | "right") {
                let mut next = Self::current_settings(cx);
                let cur_idx = ThemeMode::ALL
                    .iter()
                    .position(|m| *m == next.theme)
                    .unwrap_or(0);
                let delta: isize = if key == "right" { 1 } else { -1 };
                let next_idx = (cur_idx as isize + delta)
                    .clamp(0, (ThemeMode::ALL.len() - 1) as isize)
                    as usize;
                let mode = ThemeMode::ALL[next_idx];
                next.theme = mode;
                self.theme = Theme::resolve(next.palette, mode, window.appearance());
                self.status_notice = Some((format!("Appearance set to {}", mode.label()), true));
                self.persist_and_propagate(next, cx);
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            if self.general_focus.theme_palette.is_focused(window)
                && matches!(key, "left" | "right")
            {
                let mut next = Self::current_settings(cx);
                let cur_idx = ThemePalette::ALL
                    .iter()
                    .position(|p| *p == next.palette)
                    .unwrap_or(0);
                let delta: isize = if key == "right" { 1 } else { -1 };
                let next_idx = (cur_idx as isize + delta)
                    .clamp(0, (ThemePalette::ALL.len() - 1) as isize)
                    as usize;
                let palette = ThemePalette::ALL[next_idx];
                next.palette = palette;
                self.theme = Theme::resolve(palette, next.theme, window.appearance());
                self.status_notice = Some((
                    format!("Theme set to {} ({})", palette.label(), palette.kanji()),
                    true,
                ));
                self.persist_and_propagate(next, cx);
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            if self.general_focus.hide_on_blur.is_focused(window)
                && matches!(key, "enter" | "space")
            {
                let mut next = Self::current_settings(cx);
                next.hide_on_blur = !next.hide_on_blur;
                self.persist_and_propagate(next, cx);
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            if self.general_focus.max_results.is_focused(window) {
                if matches!(key, "left" | "-") {
                    let mut next = Self::current_settings(cx);
                    next.max_visible_results = next.max_visible_results().saturating_sub(1).max(3);
                    self.persist_and_propagate(next, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if matches!(key, "right" | "+" | "=") {
                    let mut next = Self::current_settings(cx);
                    next.max_visible_results = (next.max_visible_results() + 1).min(12);
                    self.persist_and_propagate(next, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
            }
            if self.general_focus.script_timeout.is_focused(window)
                && matches!(key, "left" | "right")
            {
                let mut next = Self::current_settings(cx);
                let cur_idx = TIMEOUT_OPTIONS
                    .iter()
                    .position(|(ms, _)| *ms == next.script_timeout_ms)
                    .unwrap_or(1);
                let delta: isize = if key == "right" { 1 } else { -1 };
                let next_idx =
                    (cur_idx as isize + delta).clamp(0, (TIMEOUT_OPTIONS.len() - 1) as isize)
                        as usize;
                let (ms, label) = TIMEOUT_OPTIONS[next_idx];
                next.script_timeout_ms = ms;
                self.status_notice = Some((format!("Script timeout set to {label}"), true));
                self.persist_and_propagate(next, cx);
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            if self.general_focus.copy_path.is_focused(window) && matches!(key, "enter" | "space") {
                let config_dir = Self::config_dir_string(cx);
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(config_dir));
                self.status_notice = Some(("Copied storage path to clipboard".into(), true));
                cx.notify();
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            if self.general_focus.open_folder.is_focused(window)
                && matches!(key, "enter" | "space")
            {
                let config_dir = Self::config_dir_string(cx);
                let _ = std::fs::create_dir_all(&config_dir);
                if let Err(err) =
                    shortcut_core::execute_os_effect(&HostSideEffect::OpenPath(config_dir))
                {
                    self.status_notice = Some((err, false));
                    cx.notify();
                }
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            if self.general_focus.check_updates.is_focused(window)
                && matches!(key, "enter" | "space")
            {
                match Self::current_update_state(cx) {
                    UpdateState::Available(rel) => start_update_install(rel, cx),
                    UpdateState::Idle | UpdateState::UpToDate | UpdateState::Error(_) => {
                        start_update_check(false, cx);
                    }
                    UpdateState::Checking | UpdateState::Installing { .. } => {}
                }
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
        }

        // Plugins sidebar keyboard navigation when browsing
        if self.tab == SettingsTab::Plugins {
            match key {
                "down" => {
                    self.move_selected_plugin(1, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
                "up" => {
                    self.move_selected_plugin(-1, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
                "n" if mods.control => {
                    self.move_selected_plugin(1, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
                "p" if mods.control => {
                    self.move_selected_plugin(-1, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
                _ => {}
            }
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;

        let active_tab = match self.tab {
            SettingsTab::General => 0,
            SettingsTab::Plugins => 1,
        };
        let tab_control = ui::segmented_control(
            "settings-tab-pill",
            vec![
                ui::SegmentOption::new(
                    "tab-general",
                    "General",
                    cx.listener(|this, _, window, cx| {
                        this.tab = SettingsTab::General;
                        this.recording_hotkey = false;
                        this.collection_editor = None;
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }),
                ),
                ui::SegmentOption::new(
                    "tab-plugins",
                    "Plugins",
                    cx.listener(|this, _, window, cx| {
                        this.tab = SettingsTab::Plugins;
                        this.recording_hotkey = false;
                        this.plugins = Self::read_plugin_details(cx);
                        if this.selected_plugin_id.is_none() {
                            this.selected_plugin_id = this.plugins.first().map(|p| p.id.clone());
                        }
                        this.sync_scalar_inputs(window, cx);
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }),
                ),
            ],
            Some(active_tab),
            ui::SegmentedStyle::tabs(),
            t,
        );

        div()
            .w_full()
            .flex_shrink_0()
            .pt_8()
            .pb_3()
            .px_5()
            .bg(t.chrome)
            .border_b_1()
            .border_color(t.divider)
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(ui::kiana_mark(22.0, t))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_sm()
                                    .line_height(px(16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text)
                                    .child("Shortcut"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .line_height(px(13.0))
                                    .text_color(t.text_subtle)
                                    .child("Preferences"),
                            ),
                    ),
            )
            .child(tab_control)
    }

    fn render_general_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let settings = Self::current_settings(cx);
        let (hotkey_display, is_registered, hotkey_error) = cx
            .try_global::<HotkeyController>()
            .map(|ctrl| {
                (
                    ctrl.display(),
                    ctrl.is_registered(),
                    ctrl.last_error().map(str::to_string),
                )
            })
            .unwrap_or_else(|| (settings.hotkey.clone(), false, None));

        let config_dir = Self::config_dir_string(cx);

        let max_results = settings.max_visible_results();
        let hide_on_blur = settings.hide_on_blur;
        let record_focused = self.general_focus.record_hotkey.is_focused(window);
        let theme_focused = self.general_focus.theme_mode.is_focused(window);
        let palette_focused = self.general_focus.theme_palette.is_focused(window);
        let hide_focused = self.general_focus.hide_on_blur.is_focused(window);
        let results_focused = self.general_focus.max_results.is_focused(window);
        let timeout_focused = self.general_focus.script_timeout.is_focused(window);
        let copy_focused = self.general_focus.copy_path.is_focused(window);
        let open_folder_focused = self.general_focus.open_folder.is_focused(window);
        let update_focused = self.general_focus.check_updates.is_focused(window);
        let update_state = Self::current_update_state(cx);
        let config_dir_for_open = config_dir.clone();

        let active_theme_idx = ThemeMode::ALL.iter().position(|m| *m == settings.theme);
        let theme_options: Vec<ui::SegmentOption> = ThemeMode::ALL
            .into_iter()
            .enumerate()
            .map(|(idx, mode)| {
                ui::SegmentOption::new(
                    ("theme-mode", idx),
                    mode.label(),
                    cx.listener(move |this, _, window, cx| {
                        let mut next = Self::current_settings(cx);
                        next.theme = mode;
                        this.theme = Theme::resolve(next.palette, mode, window.appearance());
                        this.status_notice =
                            Some((format!("Appearance set to {}", mode.label()), true));
                        this.persist_and_propagate(next, cx);
                    }),
                )
            })
            .collect();
        let theme_control = ui::segmented_control(
            "theme-mode-pill",
            theme_options,
            active_theme_idx,
            ui::SegmentedStyle::compact_text(68.0, theme_focused),
            t,
        );

        let mut palette_row = div()
            .id("theme-palette-selector")
            .track_focus(&self.general_focus.theme_palette)
            .w_full()
            .p(px(2.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(if palette_focused {
                t.focus_border
            } else {
                rgba(0x00000000)
            })
            .when(palette_focused, move |d| d.shadow(t.focus_halo_shadow()))
            .flex()
            .items_center()
            .gap_2();

        for (idx, palette) in ThemePalette::ALL.into_iter().enumerate() {
            let is_active = settings.palette == palette;
            let swatch = Theme::swatch(palette, t.is_light);
            palette_row = palette_row.child(
                div()
                    .id(("palette-card", idx))
                    .flex_1()
                    .min_w_0()
                    .px_2p5()
                    .py_2()
                    .rounded(px(10.0))
                    .bg(if is_active {
                        t.row_selected
                    } else {
                        t.surface_sunken
                    })
                    .border_1()
                    .border_color(if is_active {
                        t.accent_border
                    } else {
                        t.divider
                    })
                    .when(is_active, move |d| d.shadow(vec![t.top_specular_shadow()]))
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.row_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let mut next = Self::current_settings(cx);
                        next.palette = palette;
                        this.theme = Theme::resolve(palette, next.theme, window.appearance());
                        this.status_notice = Some((
                            format!("Theme set to {} ({})", palette.label(), palette.kanji()),
                            true,
                        ));
                        this.persist_and_propagate(next, cx);
                    }))
                    .child(
                        div()
                            .w(px(22.0))
                            .h(px(22.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(swatch.surface_preview)
                            .border_1()
                            .border_color(t.border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().size(px(10.0)).rounded_full().bg(swatch.accent)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if is_active {
                                                t.text
                                            } else {
                                                t.text_muted
                                            })
                                            .truncate()
                                            .child(palette.label()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(if is_active {
                                                t.accent
                                            } else {
                                                t.text_subtle
                                            })
                                            .child(palette.kanji()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(t.text_subtle)
                                    .truncate()
                                    .child(swatch.subtitle),
                            ),
                    ),
            );
        }

        let active_preset = if is_registered {
            HOTKEY_PRESETS
                .iter()
                .position(|(spec, _)| settings.hotkey.eq_ignore_ascii_case(spec))
        } else {
            None
        };
        let preset_options: Vec<ui::SegmentOption> = HOTKEY_PRESETS
            .into_iter()
            .enumerate()
            .map(|(idx, (spec, label))| {
                ui::SegmentOption::new(
                    ("preset", idx),
                    label,
                    cx.listener(move |this, _, _, cx| {
                        this.apply_hotkey_spec(spec, cx);
                    }),
                )
            })
            .collect();
        let presets_row = ui::segmented_control(
            "hotkey-presets-pill",
            preset_options,
            active_preset,
            ui::SegmentedStyle::compact_mono(76.0, false),
            t,
        );

        let active_timeout = TIMEOUT_OPTIONS
            .iter()
            .position(|(ms, _)| *ms == settings.script_timeout_ms);
        let timeout_options: Vec<ui::SegmentOption> = TIMEOUT_OPTIONS
            .into_iter()
            .map(|(ms, label)| {
                ui::SegmentOption::new(
                    ("timeout", ms as usize),
                    label,
                    cx.listener(move |this, _, _, cx| {
                        let mut next = Self::current_settings(cx);
                        next.script_timeout_ms = ms;
                        this.status_notice = Some((format!("Script timeout set to {label}"), true));
                        this.persist_and_propagate(next, cx);
                    }),
                )
            })
            .collect();
        let timeout_row = ui::segmented_control(
            "timeout-pill",
            timeout_options,
            active_timeout,
            ui::SegmentedStyle::compact_mono(46.0, timeout_focused),
            t,
        );

        let hotkey_status_text = if self.recording_hotkey {
            "Listening — press ⌘ / ⌥ / ⌃ + key (Esc to cancel)".to_string()
        } else if let Some(err) = hotkey_error {
            err
        } else if is_registered {
            format!("Active · {}", settings.hotkey)
        } else {
            "Not registered — click Record or pick a preset".to_string()
        };

        let hotkey_dot_color = if self.recording_hotkey {
            t.text
        } else if is_registered {
            t.ready
        } else {
            t.pending
        };

        let record_btn = {
            let mut btn = div()
                .id("record-hotkey-btn")
                .track_focus(&self.general_focus.record_hotkey)
                .flex_shrink_0()
                .h(px(32.0))
                .px_2p5()
                .rounded(px(8.0))
                .border_1()
                .border_color(if self.recording_hotkey || record_focused {
                    t.focus_border
                } else {
                    t.chip_border
                })
                .bg(if self.recording_hotkey {
                    t.surface_elevated
                } else {
                    t.surface_sunken
                })
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .hover(move |s| s.bg(t.surface_elevated))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.recording_hotkey = !this.recording_hotkey;
                    this.status_notice = None;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }));

            if self.recording_hotkey || record_focused {
                btn = btn.shadow(t.focus_halo_shadow());
            }

            if self.recording_hotkey {
                btn.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text)
                        .child("Press shortcut…"),
                )
            } else {
                btn.child(ui::kbd(hotkey_display, t)).child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_muted)
                        .child("Record"),
                )
            }
        };

        let body = div()
            .id("general-tab")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_6()
            .py_5()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(680.0))
                    .flex()
                    .flex_col()
                    .gap_5()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(ui::section_eyebrow("Shortcut", t))
                            .child(
                                div()
                                    .p_4()
                                    .rounded(px(16.0))
                                    .bg(t.surface_card)
                                    .border_1()
                                    .border_color(t.divider)
                                    .shadow(vec![t.top_specular_shadow()])
                                    .flex()
                                    .flex_col()
                                    .gap_3p5()
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text)
                                                            .child("Toggle Launcher"),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .min_w_0()
                                                            .child(
                                                                div()
                                                                    .size(px(6.0))
                                                                    .flex_shrink_0()
                                                                    .rounded_full()
                                                                    .bg(hotkey_dot_color),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(t.text_muted)
                                                                    .truncate()
                                                                    .min_w_0()
                                                                    .child(hotkey_status_text),
                                                            ),
                                                    ),
                                            )
                                            .child(record_btn),
                                    )
                                    .child(
                                        div()
                                            .pt_3()
                                            .border_t_1()
                                            .border_color(t.divider)
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.text_subtle)
                                                    .child("Quick presets"),
                                            )
                                            .child(presets_row),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(ui::section_eyebrow("Appearance & Behavior", t))
                            .child(
                                div()
                                    .px_4()
                                    .py_1()
                                    .rounded(px(16.0))
                                    .bg(t.surface_card)
                                    .border_1()
                                    .border_color(t.divider)
                                    .shadow(vec![t.top_specular_shadow()])
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .py_3()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_0p5()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text)
                                                            .child("Theme"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(t.text_subtle)
                                                            .child("Match macOS or choose Light / Dark"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("theme-mode-selector")
                                                    .track_focus(&self.general_focus.theme_mode)
                                                    .flex_shrink_0()
                                                    .child(theme_control),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .pb_3()
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.text_subtle)
                                                    .child("Color palette (Nippon Colors)"),
                                            )
                                            .child(palette_row),
                                    )
                                    .child(div().h(px(1.0)).w_full().bg(t.divider))
                                    .child(
                                        div()
                                            .py_3()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_0p5()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text)
                                                            .child("Hide when unfocused"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(t.text_subtle)
                                                            .child("Tuck away when switching apps"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("toggle-hide-blur")
                                                    .track_focus(&self.general_focus.hide_on_blur)
                                                    .flex_shrink_0()
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        let mut next = Self::current_settings(cx);
                                                        next.hide_on_blur = !next.hide_on_blur;
                                                        this.persist_and_propagate(next, cx);
                                                    }))
                                                    .child(ui::toggle_switch(
                                                        "toggle-hide-blur-spring",
                                                        hide_on_blur,
                                                        hide_focused,
                                                        t,
                                                    )),
                                            ),
                                    )
                                    .child(div().h(px(1.0)).w_full().bg(t.divider))
                                    .child(
                                        div()
                                            .py_3()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_0p5()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text)
                                                            .child("Visible Results"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(t.text_subtle)
                                                            .child("Rows shown before scrolling (3–12)"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("max-results-stepper")
                                                    .track_focus(&self.general_focus.max_results)
                                                    .flex_shrink_0()
                                                    .h(px(28.0))
                                                    .rounded(px(8.0))
                                                    .bg(t.surface_sunken)
                                                    .border_1()
                                                    .border_color(if results_focused {
                                                        t.focus_border
                                                    } else {
                                                        t.chip_border
                                                    })
                                                    .when(results_focused, move |d| {
                                                        d.shadow(t.focus_halo_shadow())
                                                    })
                                                    .overflow_hidden()
                                                    .flex()
                                                    .items_center()
                                                    .child(
                                                        div()
                                                            .id("results-dec")
                                                            .w(px(28.0))
                                                            .h_full()
                                                            .rounded_l(px(7.0))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .text_xs()
                                                            .text_color(t.text_muted)
                                                            .cursor_pointer()
                                                            .hover(move |s| {
                                                                s.bg(t.row_selected)
                                                                    .text_color(t.text)
                                                            })
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    let mut next =
                                                                        Self::current_settings(cx);
                                                                    next.max_visible_results = next
                                                                        .max_visible_results()
                                                                        .saturating_sub(1)
                                                                        .max(3);
                                                                    this.persist_and_propagate(
                                                                        next, cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(icons::render_vector(
                                                                VectorIcon::Minus,
                                                                12.0,
                                                                t.text_muted,
                                                            )),
                                                    )
                                                    .child(div().w(px(1.0)).h_full().bg(t.divider))
                                                    .child(
                                                        div()
                                                            .w(px(34.0))
                                                            .text_center()
                                                            .font_family(ui::MONO_FONT)
                                                            .text_size(px(11.5))
                                                            .line_height(px(14.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text)
                                                            .child(max_results.to_string()),
                                                    )
                                                    .child(div().w(px(1.0)).h_full().bg(t.divider))
                                                    .child(
                                                        div()
                                                            .id("results-inc")
                                                            .w(px(28.0))
                                                            .h_full()
                                                            .rounded_r(px(7.0))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .text_xs()
                                                            .text_color(t.text_muted)
                                                            .cursor_pointer()
                                                            .hover(move |s| {
                                                                s.bg(t.row_selected)
                                                                    .text_color(t.text)
                                                            })
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    let mut next =
                                                                        Self::current_settings(cx);
                                                                    next.max_visible_results =
                                                                        (next.max_visible_results()
                                                                            + 1)
                                                                            .min(12);
                                                                    this.persist_and_propagate(
                                                                        next, cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(icons::render_vector(
                                                                VectorIcon::Plus,
                                                                12.0,
                                                                t.text_muted,
                                                            )),
                                                    ),
                                            ),
                                    )
                                    .child(div().h(px(1.0)).w_full().bg(t.divider))
                                    .child(
                                        div()
                                            .py_3()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_0p5()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text)
                                                            .child("Script Timeout"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(t.text_subtle)
                                                            .child("Stop slow script plugins automatically"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("timeout-selector")
                                                    .track_focus(&self.general_focus.script_timeout)
                                                    .flex_shrink_0()
                                                    .child(timeout_row),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(ui::section_eyebrow("Storage", t))
                            .child(
                                div()
                                    .px_4()
                                    .py_3()
                                    .rounded(px(16.0))
                                    .bg(t.surface_card)
                                    .border_1()
                                    .border_color(t.divider)
                                    .shadow(vec![t.top_specular_shadow()])
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_muted)
                                                    .child("Config Folder"),
                                            )
                                            .child(
                                                div()
                                                    .font_family(ui::MONO_FONT)
                                                    .text_size(px(11.5))
                                                    .text_color(t.text_subtle)
                                                    .truncate()
                                                    .child(config_dir.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .id("copy-config-path")
                                                    .track_focus(&self.general_focus.copy_path)
                                                    .px_2p5()
                                                    .py_1p5()
                                                    .rounded(px(7.0))
                                                    .bg(t.chip_bg)
                                                    .border_1()
                                                    .border_color(if copy_focused {
                                                        t.focus_border
                                                    } else {
                                                        t.chip_border
                                                    })
                                                    .when(copy_focused, move |d| {
                                                        d.shadow(t.focus_halo_shadow())
                                                    })
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_muted)
                                                    .cursor_pointer()
                                                    .hover(move |s| {
                                                        s.bg(t.row_selected).text_color(t.text)
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            cx.write_to_clipboard(
                                                                gpui::ClipboardItem::new_string(
                                                                    config_dir.clone(),
                                                                ),
                                                            );
                                                            this.status_notice = Some((
                                                                "Copied storage path to clipboard"
                                                                    .into(),
                                                                true,
                                                            ));
                                                            cx.notify();
                                                        },
                                                    ))
                                                    .child("Copy Path"),
                                            )
                                            .child(
                                                div()
                                                    .id("open-config-folder")
                                                    .track_focus(&self.general_focus.open_folder)
                                                    .px_2p5()
                                                    .py_1p5()
                                                    .rounded(px(7.0))
                                                    .bg(t.chip_bg)
                                                    .border_1()
                                                    .border_color(if open_folder_focused {
                                                        t.focus_border
                                                    } else {
                                                        t.chip_border
                                                    })
                                                    .when(open_folder_focused, move |d| {
                                                        d.shadow(t.focus_halo_shadow())
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_muted)
                                                    .cursor_pointer()
                                                    .hover(move |s| {
                                                        s.bg(t.row_selected).text_color(t.text)
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            let _ = std::fs::create_dir_all(
                                                                &config_dir_for_open,
                                                            );
                                                            if let Err(err) =
                                                                shortcut_core::execute_os_effect(
                                                                    &HostSideEffect::OpenPath(
                                                                        config_dir_for_open.clone(),
                                                                    ),
                                                                )
                                                            {
                                                                this.status_notice =
                                                                    Some((err, false));
                                                                cx.notify();
                                                            }
                                                        },
                                                    ))
                                                    .child("Open in Finder")
                                                    .child(icons::render_vector(
                                                        VectorIcon::ArrowUpRight,
                                                        11.0,
                                                        t.text_subtle,
                                                    )),
                                            ),
                                    ),
                            ),
                    )
                    .child(self.render_updates_card(update_state, update_focused, cx))
                    .child(
                        div()
                            .pt_2()
                            .pb_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_2p5()
                            .child(ui::kiana_avatar(30.0, t))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_muted)
                                    .child(format!("Shortcut  ·  v{CURRENT_VERSION}")),
                            ),
                    ),
            );

        let footer = div()
            .h(px(PANE_FOOTER_HEIGHT))
            .flex_shrink_0()
            .px_5()
            .bg(t.chrome)
            .border_t_1()
            .border_color(t.divider)
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(ui::kbd_hint("Tab", "Navigate", t))
                    .child(ui::kbd_hint("Space", "Toggle", t))
                    .child(ui::kbd_hint("←→", "Adjust", t)),
            )
            .child(ui::kbd_hint("⌘2", "Plugins", t));

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(body)
            .child(footer)
            .into_any_element()
    }

    fn render_updates_card(
        &self,
        update_state: UpdateState,
        update_focused: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;

        let (dot_color, status_text, status_color) = match &update_state {
            UpdateState::Idle => (
                t.text_subtle,
                "Check GitHub Releases for new versions".to_string(),
                t.text_subtle,
            ),
            UpdateState::Checking => (
                t.pending,
                "Checking GitHub Releases…".to_string(),
                t.text_muted,
            ),
            UpdateState::UpToDate => (
                t.ready,
                "You’re running the latest version".to_string(),
                t.text_muted,
            ),
            UpdateState::Available(rel) => (
                t.accent,
                format!("Version {} is ready to install", rel.version),
                t.text,
            ),
            UpdateState::Installing { stage, .. } => (t.pending, stage.clone(), t.text_muted),
            UpdateState::Error(err) => (t.destructive, err.clone(), t.destructive),
        };

        let controls: AnyElement = match update_state {
            UpdateState::Available(rel) => {
                let notes_url = rel.html_url.clone();
                let install_label = format!("Update to v{}", rel.version);
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("update-release-notes")
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(7.0))
                            .bg(t.chip_bg)
                            .border_1()
                            .border_color(t.chip_border)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.row_selected).text_color(t.text))
                            .on_click(move |_, _, _| {
                                let _ = shortcut_core::execute_os_effect(
                                    &HostSideEffect::OpenUrl(notes_url.clone()),
                                );
                            })
                            .child("Notes"),
                    )
                    .child(
                        div()
                            .id("update-action-btn")
                            .track_focus(&self.general_focus.check_updates)
                            .px_3()
                            .py_1p5()
                            .rounded(px(7.0))
                            .bg(t.cta_bg)
                            .border_1()
                            .border_color(if update_focused {
                                t.focus_border
                            } else {
                                t.cta_border
                            })
                            .when(update_focused, move |d| d.shadow(t.focus_halo_shadow()))
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.cta_text)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.cta_hover))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                start_update_install(rel.clone(), cx);
                            }))
                            .child(install_label),
                    )
                    .into_any_element()
            }
            UpdateState::Checking => div()
                .id("update-action-btn")
                .track_focus(&self.general_focus.check_updates)
                .flex_shrink_0()
                .px_2p5()
                .py_1p5()
                .rounded(px(7.0))
                .bg(t.surface_sunken)
                .border_1()
                .border_color(if update_focused {
                    t.focus_border
                } else {
                    t.divider
                })
                .when(update_focused, move |d| d.shadow(t.focus_halo_shadow()))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_subtle)
                .child("Checking…")
                .into_any_element(),
            UpdateState::Installing { .. } => div()
                .id("update-action-btn")
                .track_focus(&self.general_focus.check_updates)
                .flex_shrink_0()
                .px_2p5()
                .py_1p5()
                .rounded(px(7.0))
                .bg(t.surface_sunken)
                .border_1()
                .border_color(if update_focused {
                    t.focus_border
                } else {
                    t.divider
                })
                .when(update_focused, move |d| d.shadow(t.focus_halo_shadow()))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_subtle)
                .child("Updating…")
                .into_any_element(),
            UpdateState::Idle | UpdateState::UpToDate | UpdateState::Error(_) => div()
                .id("update-action-btn")
                .track_focus(&self.general_focus.check_updates)
                .flex_shrink_0()
                .px_2p5()
                .py_1p5()
                .rounded(px(7.0))
                .bg(t.chip_bg)
                .border_1()
                .border_color(if update_focused {
                    t.focus_border
                } else {
                    t.chip_border
                })
                .when(update_focused, move |d| d.shadow(t.focus_halo_shadow()))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_muted)
                .cursor_pointer()
                .hover(move |s| s.bg(t.row_selected).text_color(t.text))
                .on_click(cx.listener(|_, _, _, cx| {
                    start_update_check(false, cx);
                }))
                .child("Check for Updates")
                .into_any_element(),
        };

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(ui::section_eyebrow("Updates", t))
            .child(
                div()
                    .px_4()
                    .py_3()
                    .rounded(px(16.0))
                    .bg(t.surface_card)
                    .border_1()
                    .border_color(t.divider)
                    .shadow(vec![t.top_specular_shadow()])
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text)
                                    .child(format!("Shortcut v{CURRENT_VERSION}")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .size(px(6.0))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(dot_color),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(status_color)
                                            .min_w_0()
                                            .child(status_text),
                                    ),
                            ),
                    )
                    .child(controls),
            )
    }

    fn render_plugins_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;

        let selected_sidebar_idx = self
            .selected_plugin_id
            .as_deref()
            .and_then(|id| self.plugins.iter().position(|p| p.id == id));

        let mut rows = div().relative().flex().flex_col().gap(px(4.0));

        if let Some(active_idx) = selected_sidebar_idx {
            rows = rows.child(ui::animated_selection_highlight(
                "plugins-sidebar-highlight",
                active_idx,
                34.0,
                4.0,
                10.0,
                t,
            ));
        }

        for (idx, plugin) in self.plugins.iter().enumerate() {
            let is_selected = self.selected_plugin_id.as_deref() == Some(plugin.id.as_str());
            let plugin_id = plugin.id.clone();
            let dot_color = if plugin.enabled { t.ready } else { t.text_subtle };

            rows = rows.child(
                div()
                    .id(("plugin-nav", idx))
                    .h(px(34.0))
                    .px_3()
                    .rounded(px(10.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .when(!is_selected, move |d| d.hover(move |s| s.bg(t.row_hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.selected_plugin_id = Some(plugin_id.clone());
                        this.collection_editor = None;
                        this.status_notice = None;
                        this.sync_scalar_inputs(window, cx);
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(5.5))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(dot_color),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if is_selected { t.text } else { t.text_muted })
                                    .truncate()
                                    .child(plugin.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .font_family(ui::MONO_FONT)
                            .text_size(px(10.5))
                            .text_color(if is_selected {
                                t.text_muted
                            } else {
                                t.text_subtle
                            })
                            .flex_shrink_0()
                            .child(plugin.commands.len().to_string()),
                    ),
            );
        }

        let sidebar_items = div()
            .id("plugins-sidebar-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2p5()
            .py_3()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .px_2()
                    .pb_1p5()
                    .child(ui::section_eyebrow("Installed", t)),
            )
            .child(rows);

        let sidebar = div()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(t.chrome)
            .border_r_1()
            .border_color(t.divider)
            .flex()
            .flex_col()
            .child(sidebar_items)
            .child(
                div()
                    .h(px(PANE_FOOTER_HEIGHT))
                    .flex_shrink_0()
                    .px_2p5()
                    .border_t_1()
                    .border_color(t.divider)
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id("reload-all-plugins")
                            .w_full()
                            .h(px(30.0))
                            .px_2p5()
                            .rounded(px(7.0))
                            .bg(t.chip_bg)
                            .border_1()
                            .border_color(t.chip_border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.row_selected).text_color(t.text))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reload_all_plugins(window, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(icons::render_vector(
                                        VectorIcon::Reload,
                                        12.5,
                                        t.text_muted,
                                    ))
                                    .child("Reload All"),
                            )
                            .child(ui::kbd("⌘R", t)),
                    ),
            );

        let detail_pane = self.render_selected_plugin_pane(window, cx);

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .child(sidebar)
            .child(detail_pane)
            .into_any_element()
    }

    fn render_selected_plugin_pane(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some(plugin) = self.selected_plugin().cloned() else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(t.text_subtle)
                .child("Select a plugin")
                .into_any_element();
        };

        // Dedicated minimalist Editor sub-view when adding/editing a collection item.
        if let Some(editor) = self
            .collection_editor
            .as_ref()
            .filter(|e| e.plugin_id == plugin.id)
        {
            return self.render_collection_editor_pane(&plugin, editor, window, cx);
        }

        let plugin_id_toggle = plugin.id.clone();
        let is_enabled = plugin.enabled;

        // Sticky plugin header (never scrolls away)
        let sticky_header = div()
            .w_full()
            .flex_shrink_0()
            .px_5()
            .py_3p5()
            .border_b_1()
            .border_color(t.divider)
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text)
                                    .child(plugin.name.clone()),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(5.0))
                                    .bg(t.chip_bg)
                                    .border_1()
                                    .border_color(t.divider)
                                    .font_family(ui::MONO_FONT)
                                    .text_size(px(10.5))
                                    .text_color(t.text_subtle)
                                    .child(format!("v{}", plugin.version)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.text_muted)
                            .truncate()
                            .child(plugin.description.clone()),
                    ),
            )
            .child(
                div()
                    .id("toggle-plugin-enabled")
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut next = Self::current_settings(cx);
                        next.set_plugin_enabled(&plugin_id_toggle, !is_enabled);
                        this.status_notice = Some((
                            format!(
                                "{} {}",
                                if is_enabled { "Disabled" } else { "Enabled" },
                                plugin_id_toggle
                            ),
                            true,
                        ));
                        this.persist_and_propagate(next, cx);
                    }))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_enabled { t.text_muted } else { t.text_subtle })
                            .child(if is_enabled { "Enabled" } else { "Disabled" }),
                    )
                    .child(ui::toggle_switch(
                        gpui::SharedString::from(format!("plugin-enabled-spring:{}", plugin.id)),
                        is_enabled,
                        false,
                        t,
                    )),
            );

        // Clean flat-section scrollable body (zero double-nested boxes)
        let mut body = div()
            .id("plugin-detail-pane")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_5()
            .flex()
            .flex_col()
            .gap_5();

        if let Some(schema) = &plugin.settings_schema {
            if !schema.fields.is_empty() {
                body = body.child(self.render_scalar_fields(&plugin.id, &schema.fields, window, cx));
            }
            if let Some(collection) = &schema.collection {
                body = body.child(self.render_collection_list(&plugin.id, collection, cx));
            }
        }

        if !plugin.commands.is_empty() {
            body = body.child(self.render_commands_section(&plugin.commands));
        }

        // Aligned bottom hint bar matching the sidebar footer height (48px)
        let has_collection = plugin
            .settings_schema
            .as_ref()
            .and_then(|s| s.collection.as_ref())
            .is_some();

        let mut hints = div()
            .flex()
            .items_center()
            .gap_4()
            .child(ui::kbd_hint("↑↓", "Switch plugin", t));
        if has_collection {
            hints = hints.child(ui::kbd_hint("⌘N", "New item", t));
        }
        hints = hints.child(ui::kbd_hint("⌘R", "Reload", t));

        let sticky_footer = div()
            .h(px(PANE_FOOTER_HEIGHT))
            .flex_shrink_0()
            .px_5()
            .bg(t.chrome)
            .border_t_1()
            .border_color(t.divider)
            .flex()
            .items_center()
            .justify_between()
            .child(hints)
            .child(ui::kbd_hint("⌘1", "General", t));

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(sticky_header)
            .child(body)
            .child(sticky_footer)
            .into_any_element()
    }

    fn render_collection_editor_pane(
        &self,
        plugin: &PluginDetail,
        editor: &CollectionEditorState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let focused_idx = editor.focus_ring.focused_index(window);
        let title = match &editor.editing_id {
            Some(id) => format!("Edit {} `{id}`", editor.item_label),
            None => format!("New {}", editor.item_label),
        };

        // Sticky top breadcrumb bar aligned with the browsing header
        let header = div()
            .w_full()
            .flex_shrink_0()
            .px_5()
            .py_3p5()
            .border_b_1()
            .border_color(t.divider)
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(
                        div()
                            .id("editor-back-btn")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(t.chip_bg)
                            .border_1()
                            .border_color(t.divider)
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.row_selected).text_color(t.text))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_collection_editor(window, cx);
                            }))
                            .child(icons::render_vector(
                                VectorIcon::ArrowLeft,
                                12.0,
                                t.text_muted,
                            ))
                            .child(plugin.name.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child(title),
                    ),
            )
            .when(editor.fields.iter().any(|f| f.required), |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(t.text_subtle)
                        .child("* Required"),
                )
            });

        // Clean, spacious, border-free scrollable form body with visible focus rings
        let mut form_body = div()
            .id("collection-editor-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_5()
            .py_4()
            .flex()
            .flex_col()
            .gap_3p5();

        let has_multiline = editor.fields.iter().any(|f| f.multiline);

        for (idx, (spec, input)) in editor.fields.iter().zip(editor.inputs.iter()).enumerate() {
            let is_focused = focused_idx == Some(idx);
            let label = if spec.required {
                format!("{} *", spec.label)
            } else {
                spec.label.clone()
            };

            let field_box: AnyElement = if spec.multiline {
                div()
                    .w_full()
                    .h(px(148.0))
                    .px_3()
                    .py_2p5()
                    .rounded(px(10.0))
                    .overflow_hidden()
                    .bg(t.surface_sunken)
                    .border_1()
                    .border_color(if is_focused {
                        t.focus_border
                    } else {
                        t.chip_border
                    })
                    .when(is_focused, move |d| d.shadow(t.focus_halo_shadow()))
                    .flex()
                    .child(
                        text_area(("collection-field", idx))
                            .state(input.downgrade())
                            .placeholder(spec.placeholder.clone())
                            .placeholder_color(t.text_subtle)
                            .caret_color(t.caret)
                            .caret_blink_interval_500ms()
                            .w_full()
                            .h_full()
                            .text_sm()
                            .line_height(px(20.0))
                            .text_color(t.text),
                    )
                    .into_any_element()
            } else {
                div()
                    .w_full()
                    .h(px(36.0))
                    .px_3()
                    .rounded(px(10.0))
                    .overflow_hidden()
                    .bg(t.surface_sunken)
                    .border_1()
                    .border_color(if is_focused {
                        t.focus_border
                    } else {
                        t.chip_border
                    })
                    .when(is_focused, move |d| d.shadow(t.focus_halo_shadow()))
                    .flex()
                    .items_center()
                    .child(
                        text_input(("collection-field", idx))
                            .state(input.downgrade())
                            .placeholder(spec.placeholder.clone())
                            .placeholder_color(t.text_subtle)
                            .caret_color(t.caret)
                            .caret_blink_interval_500ms()
                            .w_full()
                            .min_h_auto()
                            .max_h_auto()
                            .whitespace_nowrap()
                            .text_sm()
                            .line_height(px(20.0))
                            .text_color(t.text),
                    )
                    .into_any_element()
            };

            form_body = form_body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_focused { t.text } else { t.text_muted })
                            .child(label),
                    )
                    .child(field_box),
            );
        }

        // Sticky bottom action bar aligned pixel-for-pixel with the sidebar footer (48px)
        let save_key_hint = if has_multiline { "⌘Enter" } else { "Enter" };
        let footer = div()
            .h(px(PANE_FOOTER_HEIGHT))
            .flex_shrink_0()
            .px_5()
            .bg(t.chrome)
            .border_t_1()
            .border_color(t.divider)
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(ui::kbd_hint("Tab", "Next", t))
                    .child(ui::kbd_hint(save_key_hint, "Save", t))
                    .child(ui::kbd_hint("Esc", "Cancel", t)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("collection-cancel-btn")
                            .h(px(30.0))
                            .px_3p5()
                            .rounded_full()
                            .bg(t.chip_bg)
                            .border_1()
                            .border_color(t.chip_border)
                            .flex()
                            .items_center()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.row_selected).text_color(t.text))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_collection_editor(window, cx);
                            }))
                            .child("Cancel"),
                    )
                    .child(
                        div()
                            .id("collection-save-btn")
                            .h(px(30.0))
                            .px_4()
                            .rounded_full()
                            .bg(t.cta_bg)
                            .border_1()
                            .border_color(t.cta_border)
                            .shadow(vec![t.top_specular_shadow()])
                            .flex()
                            .items_center()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.cta_text)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.cta_hover))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_collection_editor(window, cx);
                            }))
                            .child("Save"),
                    ),
            );

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(ui::with_popover_entrance(
                form_body,
                gpui::SharedString::from(format!("collection-editor-enter:{}", plugin.id)),
            ))
            .child(footer)
            .into_any_element()
    }

    fn render_scalar_fields(
        &self,
        plugin_id: &str,
        fields: &[shortcut_sdk::SettingField],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let mut card = div()
            .rounded(px(12.0))
            .bg(t.surface_card)
            .border_1()
            .border_color(t.divider)
            .shadow(vec![t.top_specular_shadow()])
            .px_4()
            .py_1()
            .flex()
            .flex_col();

        for (idx, field) in fields.iter().enumerate() {
            let pid = plugin_id.to_string();
            let key = field.key.clone();
            let control: AnyElement = match &field.kind {
                SettingFieldKind::Toggle => {
                    let is_on = field.value == "true";
                    let spring_key =
                        gpui::SharedString::from(format!("scalar-toggle-spring:{plugin_id}:{key}"));
                    div()
                        .id(("scalar-toggle", idx))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let next = if is_on { "false" } else { "true" };
                            this.save_scalar_setting(&pid, &key, next, window, cx);
                        }))
                        .child(ui::toggle_switch(spring_key, is_on, false, t))
                        .into_any_element()
                }
                SettingFieldKind::Select { options } => {
                    let active_opt = options.iter().position(|opt| opt == &field.value);
                    let max_chars = options.iter().map(|o| o.chars().count()).max().unwrap_or(4);
                    let seg_w = ((max_chars as f32) * 7.5 + 18.0).clamp(44.0, 96.0);
                    let seg_options: Vec<ui::SegmentOption> = options
                        .iter()
                        .enumerate()
                        .map(|(opt_idx, opt)| {
                            let opt_val = opt.clone();
                            let pid_c = pid.clone();
                            let key_c = key.clone();
                            ui::SegmentOption::new(
                                ("scalar-opt", idx * 100 + opt_idx),
                                opt.clone(),
                                cx.listener(move |this, _, window, cx| {
                                    this.save_scalar_setting(&pid_c, &key_c, &opt_val, window, cx);
                                }),
                            )
                        })
                        .collect();
                    let pill_key =
                        gpui::SharedString::from(format!("scalar-select-pill:{plugin_id}:{key}"));
                    ui::segmented_control(
                        pill_key,
                        seg_options,
                        active_opt,
                        ui::SegmentedStyle::compact_text(seg_w, false),
                        t,
                    )
                }
                SettingFieldKind::Text { placeholder } => {
                    let ph = placeholder.clone().unwrap_or_default();
                    if let Some(input_entity) = self.scalar_inputs.get(&field.key).cloned() {
                        let is_focused = input_entity.read(cx).focus_handle(cx).is_focused(window);
                        let input_for_save = input_entity.clone();
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .w(px(184.0))
                                    .h(px(30.0))
                                    .px_2p5()
                                    .rounded(px(7.0))
                                    .overflow_hidden()
                                    .bg(t.surface_sunken)
                                    .border_1()
                                    .border_color(if is_focused {
                                        t.focus_border
                                    } else {
                                        t.chip_border
                                    })
                                    .when(is_focused, move |d| d.shadow(t.focus_halo_shadow()))
                                    .flex()
                                    .items_center()
                                    .child(
                                        text_input(("scalar-text", idx))
                                            .state(input_entity.downgrade())
                                            .placeholder(ph)
                                            .placeholder_color(t.text_subtle)
                                            .caret_color(t.caret)
                                            .caret_blink_interval_500ms()
                                            .w_full()
                                            .min_h_auto()
                                            .max_h_auto()
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .text_color(t.text),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("scalar-save", idx))
                                    .h(px(30.0))
                                    .px_2p5()
                                    .rounded(px(7.0))
                                    .bg(t.cta_bg)
                                    .border_1()
                                    .border_color(t.cta_border)
                                    .shadow(vec![t.top_specular_shadow()])
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.cta_text)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(t.cta_hover))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let val = input_for_save.read(cx).as_str().to_string();
                                        this.save_scalar_setting(&pid, &key, &val, window, cx);
                                    }))
                                    .child("Save"),
                            )
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    }
                }
            };

            card = card.child(
                div()
                    .py_3()
                    .when(idx > 0, move |d| d.border_t_1().border_color(t.divider))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text)
                                    .child(field.label.clone()),
                            )
                            .when_some(field.description.clone(), |d, desc| {
                                d.child(div().text_xs().text_color(t.text_subtle).child(desc))
                            }),
                    )
                    .child(control),
            );
        }

        card.into_any_element()
    }

    fn render_collection_list(
        &self,
        plugin_id: &str,
        collection: &shortcut_sdk::CollectionSchema,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let pid_add = plugin_id.to_string();
        let label_add = collection.item_label.clone();
        let fields_add = collection.fields.clone();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ui::section_eyebrow(collection.title.clone(), t))
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(5.0))
                            .bg(t.chip_bg)
                            .font_family(ui::MONO_FONT)
                            .text_size(px(10.5))
                            .text_color(t.text_subtle)
                            .child(format!("{}", collection.items.len())),
                    ),
            )
            .child(
                div()
                    .id("collection-add-btn")
                    .h(px(28.0))
                    .px_3p5()
                    .rounded_full()
                    .bg(t.cta_bg)
                    .border_1()
                    .border_color(t.cta_border)
                    .shadow(vec![t.top_specular_shadow()])
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.cta_text)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.cta_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_collection_editor(
                            pid_add.clone(),
                            label_add.clone(),
                            fields_add.clone(),
                            None,
                            window,
                            cx,
                        );
                    }))
                    .child(format!("+ Add {}", collection.item_label)),
            );

        let badge_field = collection.fields.iter().find(|f| f.is_badge);
        let title_field = collection.fields.iter().find(|f| f.is_title);
        let subtitle_field = collection.fields.iter().find(|f| f.is_subtitle);

        let badge_key = badge_field.map(|f| f.key.as_str());
        let title_key = title_field.map(|f| f.key.as_str());
        let subtitle_key = subtitle_field.map(|f| f.key.as_str());

        let col1_label = badge_field
            .map(|f| short_column_header(&f.label))
            .unwrap_or_else(|| "Key".to_string());
        let col2_label = title_field
            .map(|f| short_column_header(&f.label))
            .unwrap_or_else(|| "Name".to_string());
        let col3_label = subtitle_field
            .map(|f| short_column_header(&f.label))
            .unwrap_or_else(|| "Details".to_string());

        let list_card: AnyElement = if collection.items.is_empty() {
            div()
                .p_4()
                .rounded_xl()
                .bg(t.surface_card)
                .border_1()
                .border_color(t.divider)
                .text_xs()
                .text_color(t.text_subtle)
                .child(format!(
                    "No {}s yet. Click \"+ Add {}\" or press ⌘N.",
                    collection.item_label.to_lowercase(),
                    collection.item_label
                ))
                .into_any_element()
        } else {
            let table_header = div()
                .h(px(32.0))
                .px_3p5()
                .rounded_t(px(15.0))
                .bg(t.table_header)
                .border_b_1()
                .border_color(t.divider)
                .flex()
                .items_center()
                .gap_3()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_subtle)
                .child(
                    div()
                        .w(px(TABLE_KEY_COL_WIDTH))
                        .flex_shrink_0()
                        .child(col1_label),
                )
                .child(
                    div()
                        .w(px(TABLE_NAME_COL_WIDTH))
                        .flex_shrink_0()
                        .child(col2_label),
                )
                .child(div().flex_1().min_w_0().child(col3_label))
                .child(
                    div()
                        .w(px(TABLE_ACTIONS_COL_WIDTH))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .child("Actions"),
                );

            let mut table = div()
                .rounded(px(16.0))
                .bg(t.surface_card)
                .border_1()
                .border_color(t.divider)
                .shadow(vec![t.top_specular_shadow()])
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(table_header);

            let item_count = collection.items.len();
            for (idx, item) in collection.items.iter().enumerate() {
                let is_last = idx + 1 == item_count;
                let badge = badge_key
                    .and_then(|k| item.values.get(k))
                    .cloned()
                    .unwrap_or_else(|| item.id.clone());
                let title = title_key
                    .and_then(|k| item.values.get(k))
                    .filter(|v| !v.trim().is_empty())
                    .cloned()
                    .unwrap_or_else(|| item.id.clone());
                let subtitle = subtitle_key
                    .and_then(|k| item.values.get(k))
                    .filter(|v| !v.trim().is_empty())
                    .cloned()
                    .or_else(|| {
                        item.values
                            .get("url_with_placeholders")
                            .filter(|v| !v.trim().is_empty())
                            .cloned()
                    })
                    .map(|raw| {
                        raw.lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ↵ ")
                    })
                    .unwrap_or_else(|| "—".to_string());

                let pid_edit = plugin_id.to_string();
                let label_edit = collection.item_label.clone();
                let fields_edit = collection.fields.clone();
                let item_edit = item.clone();

                let pid_del = plugin_id.to_string();
                let item_del_id = item.id.clone();

                table = table.child(
                    div()
                        .id(("collection-row", idx))
                        .h(px(40.0))
                        .px_3p5()
                        .when(is_last, |d| d.rounded_b(px(15.0)))
                        .when(idx > 0, move |d| d.border_t_1().border_color(t.divider))
                        .when(idx % 2 == 1, move |d| d.bg(t.row_stripe))
                        .flex()
                        .items_center()
                        .gap_3()
                        .hover(move |s| s.bg(t.row_hover))
                        .child(
                            div()
                                .w(px(TABLE_KEY_COL_WIDTH))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .child(ui::leader_badge(badge, false, t)),
                        )
                        .child(
                            div()
                                .w(px(TABLE_NAME_COL_WIDTH))
                                .flex_shrink_0()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text)
                                .truncate()
                                .child(title),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(t.text_subtle)
                                .truncate()
                                .child(subtitle),
                        )
                        .child(
                            div()
                                .w(px(TABLE_ACTIONS_COL_WIDTH))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap_1()
                                .child(
                                    div()
                                        .id(("collection-edit", idx))
                                        .px_2()
                                        .py_1()
                                        .rounded_md()
                                        .text_xs()
                                        .text_color(t.text_muted)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(t.row_selected).text_color(t.text))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.start_collection_editor(
                                                pid_edit.clone(),
                                                label_edit.clone(),
                                                fields_edit.clone(),
                                                Some(&item_edit),
                                                window,
                                                cx,
                                            );
                                        }))
                                        .child("Edit"),
                                )
                                .child(
                                    div()
                                        .id(("collection-delete", idx))
                                        .px_2()
                                        .py_1()
                                        .rounded_md()
                                        .text_xs()
                                        .text_color(t.text_subtle)
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(t.destructive_hover).text_color(t.destructive)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.delete_collection_item(
                                                &pid_del,
                                                &item_del_id,
                                                cx,
                                            );
                                        }))
                                        .child("Delete"),
                                ),
                        ),
                );
            }

            table.into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(header)
            .child(list_card)
            .into_any_element()
    }

    fn render_commands_section(&self, commands: &[shortcut_sdk::CommandSpec]) -> AnyElement {
        let t = self.theme;
        let table_header = div()
            .h(px(32.0))
            .px_3p5()
            .rounded_t(px(15.0))
            .bg(t.table_header)
            .border_b_1()
            .border_color(t.divider)
            .flex()
            .items_center()
            .gap_3()
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.text_subtle)
            .child(
                div()
                    .w(px(TABLE_KEY_COL_WIDTH))
                    .flex_shrink_0()
                    .child("Key"),
            )
            .child(
                div()
                    .w(px(TABLE_CMD_COL_WIDTH))
                    .flex_shrink_0()
                    .child("Command"),
            )
            .child(div().flex_1().min_w_0().child("Details"));

        let mut table = div()
            .rounded(px(16.0))
            .bg(t.surface_card)
            .border_1()
            .border_color(t.divider)
            .shadow(vec![t.top_specular_shadow()])
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(table_header);

        let cmd_count = commands.len();
        for (idx, cmd) in commands.iter().enumerate() {
            let is_last = idx + 1 == cmd_count;
            let key_cell: AnyElement = match &cmd.leader {
                Some(leader) => ui::leader_badge(leader.clone(), false, t),
                None => div()
                    .font_family(ui::MONO_FONT)
                    .text_size(px(11.0))
                    .text_color(t.text_subtle)
                    .child("—")
                    .into_any_element(),
            };

            let detail = cmd
                .subtitle
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("—")
                .to_string();

            table = table.child(
                div()
                    .id(("command-row", idx))
                    .h(px(36.0))
                    .px_3p5()
                    .when(is_last, |d| d.rounded_b(px(15.0)))
                    .when(idx > 0, move |d| d.border_t_1().border_color(t.divider))
                    .when(idx % 2 == 1, move |d| d.bg(t.row_stripe))
                    .flex()
                    .items_center()
                    .gap_3()
                    .hover(move |s| s.bg(t.row_hover))
                    .child(
                        div()
                            .w(px(TABLE_KEY_COL_WIDTH))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .child(key_cell),
                    )
                    .child(
                        div()
                            .w(px(TABLE_CMD_COL_WIDTH))
                            .flex_shrink_0()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text)
                            .truncate()
                            .child(cmd.title.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(t.text_subtle)
                            .truncate()
                            .child(detail),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ui::section_eyebrow("Commands", t))
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(5.0))
                            .bg(t.chip_bg)
                            .font_family(ui::MONO_FONT)
                            .text_size(px(10.5))
                            .text_color(t.text_subtle)
                            .child(format!("{}", commands.len())),
                    ),
            )
            .child(table)
            .into_any_element()
    }
}

/// Converts verbose form labels like `"Leader Key"`, `"Base URL"`, or `"Template (...)"`
/// into crisp table column headers.
fn short_column_header(label: &str) -> String {
    let trimmed = label.split('(').next().unwrap_or(label).trim();
    if trimmed.eq_ignore_ascii_case("leader key") {
        return "Key".to_string();
    }
    if trimmed.eq_ignore_ascii_case("base url") {
        return "URL".to_string();
    }
    trimmed.to_string()
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = Self::current_settings(cx);
        self.theme = Theme::resolve(s.palette, s.theme, window.appearance());
        let t = self.theme;
        let body = match self.tab {
            SettingsTab::General => self.render_general_tab(window, cx),
            SettingsTab::Plugins => self.render_plugins_tab(window, cx),
        };

        let mut root = div()
            .id("settings-root")
            .key_context(FOCUS_RING_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.canvas)
            .text_color(t.text)
            // Generic focus-ring Tab / Shift+Tab traversal across any active form or panel
            .capture_action(cx.listener(|this, _: &Tab, window, cx| {
                if !this.recording_hotkey && this.cycle_focus(true, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &FocusNext, window, cx| {
                if !this.recording_hotkey && this.cycle_focus(true, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &FocusPrev, window, cx| {
                if !this.recording_hotkey && this.cycle_focus(false, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                if this.recording_hotkey {
                    return;
                }
                if this.collection_editor.is_some() {
                    if !this.focused_editor_field_is_multiline(window) {
                        this.submit_collection_editor(window, cx);
                        cx.stop_propagation();
                    }
                } else if this.submit_focused_scalar_input(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if !this.recording_hotkey && this.collection_editor.is_some() {
                    this.close_collection_editor(window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(Self::on_key_down))
            .child(self.render_header(cx))
            .child(body);

        if let Some((notice, ok)) = &self.status_notice {
            let color = if *ok { t.ready } else { t.pending };
            root = root.child(
                div()
                    .h(px(32.0))
                    .flex_shrink_0()
                    .w_full()
                    .px_5()
                    .border_t_1()
                    .border_color(t.divider)
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .child(
                        div()
                            .size(px(6.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(color),
                    )
                    .child(
                        div()
                            .text_color(t.text_muted)
                            .truncate()
                            .min_w_0()
                            .child(notice.clone()),
                    ),
            );
        }

        root
    }
}
