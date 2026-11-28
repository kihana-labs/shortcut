use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, FontWeight, Image, ImageFormat,
    KeyDownEvent, MouseButton, ObjectFit, Pixels, Render, ScrollHandle, Subscription, Window, div,
    img, prelude::*, px,
};
use gpui_ce_elements::editable_text::{
    EditableTextState, StringStorage, TextChanged,
    actions::{DeleteLeft, DeleteToLineStart, DeleteWordLeft, Enter, Escape, NavDown, NavUp, Tab},
    text_input,
};
use shortcut_core::{HostSideEffect, LauncherSession, Settings, execute_os_effect};
use shortcut_sdk::{
    Accessory, ActionStyle, CommandSpec, Effect, PluginSettingsSchema, StatusActivity, View,
};

use crate::icons::{self, VectorIcon};
use crate::theme::Theme;
use crate::tray::TrayHandle;
use crate::ui;

pub const LAUNCHER_WIDTH: f32 = 680.0;
pub const COMPACT_HEIGHT: f32 = 60.0;
const SHADOW_PAD_X: f32 = 36.0;
const SHADOW_PAD_TOP: f32 = 18.0;
const SHADOW_PAD_BOTTOM: f32 = 52.0;
const MAX_CARD_HEIGHT: f32 = 528.0;
/// Fixed transparent OS window canvas dimensions so the native `NSWindow` / Metal swapchain
/// never reallocates when the floating card smoothly expands or collapses.
pub const CANVAS_WIDTH: f32 = LAUNCHER_WIDTH + SHADOW_PAD_X * 2.0;
pub const CANVAS_HEIGHT: f32 = MAX_CARD_HEIGHT + SHADOW_PAD_TOP + SHADOW_PAD_BOTTOM;

const PREVIEW_BAR_HEIGHT: f32 = 46.0;
const NOTICE_BANNER_HEIGHT: f32 = 36.0;
const ROW_HEIGHT: f32 = 46.0;
const LIST_PAD_Y: f32 = 8.0;
const FOOTER_HEIGHT: f32 = 38.0;
const DETAIL_HEIGHT: f32 = 348.0;
const HEIGHT_ANIM_DURATION: Duration = Duration::from_millis(165);
const ENTRANCE_ANIM_DURATION: Duration = Duration::from_millis(120);

/// Full metadata, commands, and declarative settings schema for a plugin displayed in Settings.
#[derive(Debug, Clone)]
pub struct PluginDetail {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub enabled: bool,
    pub commands: Vec<CommandSpec>,
    pub settings_schema: Option<PluginSettingsSchema>,
}

struct InlineNotice {
    message: String,
    is_warning: bool,
}

/// Minimalist adaptive GPUI-CE view backed by `shortcut_core::LauncherSession`.
pub struct LauncherView {
    session: LauncherSession,
    settings: Settings,
    hotkey_display: String,
    shell_focus: FocusHandle,
    input: Entity<EditableTextState>,
    input_sub: Subscription,
    root_scroll: ScrollHandle,
    list_scroll: ScrollHandle,
    theme: Theme,
    synced_input_version: Option<u16>,
    // Interruptible 120fps card height animation (no OS window resize -> zero flicker)
    height_from: f32,
    height_target: f32,
    height_current: f32,
    height_anim_start: Option<Instant>,
    // Snappy entrance animation when toggled open
    entrance_start: Option<Instant>,
    hud_notice: Option<InlineNotice>,
    hud_generation: u64,
    last_activity: Option<StatusActivity>,
    _subscriptions: Vec<Subscription>,
}

impl LauncherView {
    pub fn new(
        session: LauncherSession,
        settings: Settings,
        hotkey_display: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shell_focus = cx.focus_handle();
        let input = cx.new(|cx| EditableTextState::new(StringStorage::default(), cx));
        let input_sub = Self::subscribe_input(&input, window, cx);

        let activation_sub = cx.observe_window_activation(window, |this, window, cx| {
            if this.settings.hide_on_blur && !window.is_window_active() {
                this.hide(window, cx);
            }
        });

        let appearance_sub = cx.observe_window_appearance(window, |this, window, cx| {
            this.theme =
                Theme::resolve(this.settings.palette, this.settings.theme, window.appearance());
            cx.notify();
        });

        let initial_theme =
            Theme::resolve(settings.palette, settings.theme, window.appearance());

        let mut view = Self {
            session,
            settings,
            hotkey_display,
            shell_focus,
            input,
            input_sub,
            root_scroll: ScrollHandle::new(),
            list_scroll: ScrollHandle::new(),
            theme: initial_theme,
            synced_input_version: None,
            height_from: COMPACT_HEIGHT,
            height_target: COMPACT_HEIGHT,
            height_current: COMPACT_HEIGHT,
            height_anim_start: None,
            entrance_start: Some(Instant::now()),
            hud_notice: None,
            hud_generation: 0,
            last_activity: None,
            _subscriptions: vec![activation_sub, appearance_sub],
        };

        view.sync_focus(window, cx);
        view
    }

    fn subscribe_input(
        input: &Entity<EditableTextState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(input, window, |this, input, _: &TextChanged, window, cx| {
            let state = input.read(cx);
            if this.synced_input_version == Some(state.version()) {
                this.synced_input_version = None;
                return;
            }
            let text = state.as_str().to_string();
            this.hud_notice = None;
            this.session.set_input(text);
            this.sync_scroll();
            this.sync_window_height(window, cx);
            cx.notify();
        })
    }

    /// Replaces the text input with a fresh empty state (clears text, IME marked range, and undo history).
    fn reset_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fresh = cx.new(|cx| EditableTextState::new(StringStorage::default(), cx));
        self.input_sub = Self::subscribe_input(&fresh, window, cx);
        self.input = fresh;
        self.synced_input_version = None;
    }

    pub fn poll_plugin_background(&mut self, cx: &mut Context<Self>) {
        let notices = self.session.registry().drain_notices();
        if !notices.is_empty() {
            let needs_reload = notices.iter().any(|n| n.reload_commands);
            if needs_reload {
                self.session.reload_plugins();
                crate::settings_view::notify_settings_plugins_changed(self.plugin_details(), cx);
                cx.notify();
            }
            for notice in notices {
                crate::hud::show_floating_hud_styled(notice.message, notice.is_error, cx);
            }
        }
        self.sync_status_activity(cx);
    }

    pub fn trigger_tray_activity_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let effects = self.session.trigger_active_status_action();
        self.run_host_effects(effects, window, cx);
    }

    fn sync_status_activity(&mut self, cx: &mut Context<Self>) {
        let current = self
            .session
            .registry()
            .active_status_activity()
            .map(|(_, activity)| activity);
        if current != self.last_activity {
            if let Some(tray) = cx.try_global::<TrayHandle>() {
                tray.set_activity(current.as_ref());
            }
            self.last_activity = current;
        }
    }

    pub fn sync_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_detail = matches!(
            self.session.current_view().map(|f| &f.view),
            Some(View::Detail(_))
        );
        if is_detail {
            window.focus(&self.shell_focus, cx);
        } else {
            let handle = self.input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
    }

    /// Updates live launcher settings, theme, disabled plugins, and hotkey badge without restarting.
    pub fn apply_settings(
        &mut self,
        settings: Settings,
        hotkey_display: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.session
            .registry_mut()
            .set_disabled_plugins(settings.disabled_plugins.iter().cloned());
        self.session.reload_plugins();
        self.theme = Theme::resolve(settings.palette, settings.theme, window.appearance());
        self.settings = settings;
        self.hotkey_display = hotkey_display;
        cx.notify();
    }

    /// Returns a snapshot of all curated plugins, their commands, and their settings schemas.
    pub fn plugin_details(&self) -> Vec<PluginDetail> {
        let registry = self.session.registry();
        registry
            .plugins()
            .into_iter()
            .map(|meta| PluginDetail {
                id: meta.id.clone(),
                name: meta.name.clone(),
                description: meta.description.clone(),
                version: meta.version.clone(),
                enabled: registry.is_plugin_enabled(&meta.id),
                commands: registry.plugin_commands(&meta.id),
                settings_schema: registry.settings_schema(&meta.id),
            })
            .collect()
    }

    pub fn save_plugin_setting(
        &mut self,
        plugin_id: &str,
        key: &str,
        value: &str,
        cx: &mut Context<Self>,
    ) -> Result<Option<String>, String> {
        let effects = self
            .session
            .registry_mut()
            .save_setting(plugin_id, key, value)
            .map_err(|e| e.to_string())?;
        self.session.reload_plugins();
        cx.notify();
        Ok(extract_hud(&effects))
    }

    pub fn upsert_plugin_collection_item(
        &mut self,
        plugin_id: &str,
        item_id: Option<&str>,
        values: &BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) -> Result<Option<String>, String> {
        let effects = self
            .session
            .registry_mut()
            .upsert_collection_item(plugin_id, item_id, values)
            .map_err(|e| e.to_string())?;
        self.session.reload_plugins();
        cx.notify();
        Ok(extract_hud(&effects))
    }

    pub fn delete_plugin_collection_item(
        &mut self,
        plugin_id: &str,
        item_id: &str,
        cx: &mut Context<Self>,
    ) -> Result<Option<String>, String> {
        let effects = self
            .session
            .registry_mut()
            .delete_collection_item(plugin_id, item_id)
            .map_err(|e| e.to_string())?;
        self.session.reload_plugins();
        cx.notify();
        Ok(extract_hud(&effects))
    }

    /// Re-indexes all plugins (invoked from the menu bar tray or commands).
    pub fn reload_plugins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session.reload_plugins();
        crate::settings_view::notify_settings_plugins_changed(self.plugin_details(), cx);
        let message = "Plugins reloaded".to_string();
        if crate::platform::is_launcher_visible(window) {
            self.show_inline_notice(message, false, cx);
            self.sync_window_height(window, cx);
        } else {
            crate::hud::show_floating_hud(message, cx);
        }
        cx.notify();
    }

    /// Shows and resets the floating launcher panel, centering on the active display.
    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session.reset();
        self.reset_input(window, cx);
        self.snap_height(COMPACT_HEIGHT);
        self.entrance_start = Some(Instant::now());
        window.set_visible(true);
        crate::platform::show_launcher_panel(
            window,
            CANVAS_WIDTH as f64,
            CANVAS_HEIGHT as f64,
            cx,
        );
        #[cfg(not(target_os = "macos"))]
        cx.activate(true);
        self.sync_focus(window, cx);
        cx.notify();
    }

    /// Hides the floating launcher panel cleanly and returns focus to the previous app.
    pub fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session.reset();
        self.hud_notice = None;
        self.reset_input(window, cx);
        self.snap_height(COMPACT_HEIGHT);
        self.entrance_start = None;
        crate::platform::dismiss_launcher_panel(window, cx);
        window.set_visible(false);
        cx.notify();
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        let visible = crate::platform::is_launcher_visible(window);
        #[cfg(not(target_os = "macos"))]
        let visible = window.is_window_active();

        if visible {
            self.hide(window, cx);
        } else {
            self.show(window, cx);
        }
    }

    fn max_rows(&self) -> usize {
        self.settings.max_visible_results()
    }

    fn sync_input_from_session(&mut self, cx: &mut Context<Self>) {
        let target = self.session.input_text().to_string();
        let version = self.input.update(cx, |state, cx| {
            state.emplace(&target, cx);
            state.version()
        });
        self.synced_input_version = Some(version);
    }

    fn sync_scroll(&self) {
        // Child 0 of both lists is the absolute-positioned gliding selection highlight pill,
        // so row `idx` lives at child index `idx + 1`.
        if let Some(frame) = self.session.current_view() {
            self.list_scroll.scroll_to_item(frame.selected_index + 1);
        } else if !self.session.visible_root_matches().is_empty() {
            self.root_scroll
                .scroll_to_item(self.session.root_selected() + 1);
        }
    }

    fn desired_height(&self) -> f32 {
        let max_rows = self.max_rows();
        let notice_h = if self.hud_notice.is_some() {
            NOTICE_BANNER_HEIGHT
        } else {
            0.0
        };

        if !self.session.should_expand() {
            return COMPACT_HEIGHT + notice_h;
        }

        if let Some(frame) = self.session.current_view() {
            return match &frame.view {
                View::Detail(_) => DETAIL_HEIGHT + notice_h,
                View::List(_) => {
                    let count = frame.filtered_items().len().clamp(1, max_rows);
                    let list_h = 1.0 + LIST_PAD_Y * 2.0 + (count as f32) * ROW_HEIGHT;
                    let base = COMPACT_HEIGHT + notice_h + list_h + FOOTER_HEIGHT + 2.0;
                    if self.session.action_panel().is_some() {
                        base.max(260.0)
                    } else {
                        base
                    }
                }
            };
        }

        if self.session.active_command().is_some() {
            return COMPACT_HEIGHT + notice_h + PREVIEW_BAR_HEIGHT + 2.0;
        }

        let matches = self.session.visible_root_matches();
        if matches.is_empty() {
            return COMPACT_HEIGHT + notice_h + 58.0;
        }

        let rows = matches.len().min(max_rows);
        // Exact vertical budget: input (60) + optional notice (36) + list divider (1)
        // + list padding (16) + rows (N * 46) + footer (38) + outer border (2).
        COMPACT_HEIGHT
            + notice_h
            + 1.0
            + LIST_PAD_Y * 2.0
            + (rows as f32) * ROW_HEIGHT
            + FOOTER_HEIGHT
            + 2.0
    }

    fn snap_height(&mut self, height: f32) {
        let clamped = height.clamp(COMPACT_HEIGHT, MAX_CARD_HEIGHT);
        self.height_from = clamped;
        self.height_target = clamped;
        self.height_current = clamped;
        self.height_anim_start = None;
    }

    fn sync_window_height(&mut self, _window: &mut Window, _cx: &gpui::App) {
        let target = self.desired_height().clamp(COMPACT_HEIGHT, MAX_CARD_HEIGHT);
        if (target - self.height_target).abs() > 0.5 {
            self.height_from = self.height_current;
            self.height_target = target;
            self.height_anim_start = Some(Instant::now());
        }
    }

    /// Advances active GPU height & entrance animations, returning `(card_height, entrance_opacity, entrance_offset_y)`.
    fn step_animations(&mut self, window: &mut Window) -> (f32, f32, f32) {
        let now = Instant::now();
        let mut needs_frame = false;

        if let Some(start) = self.height_anim_start {
            let elapsed = now.saturating_duration_since(start).as_secs_f32();
            let raw_t = (elapsed / HEIGHT_ANIM_DURATION.as_secs_f32()).clamp(0.0, 1.0);
            let eased = ease_out_cubic(raw_t);
            self.height_current =
                self.height_from + (self.height_target - self.height_from) * eased;
            if raw_t >= 1.0 {
                self.height_current = self.height_target;
                self.height_anim_start = None;
            } else {
                needs_frame = true;
            }
        }

        let (entrance_opacity, entrance_offset_y) = if let Some(start) = self.entrance_start {
            let elapsed = now.saturating_duration_since(start).as_secs_f32();
            let raw_t = (elapsed / ENTRANCE_ANIM_DURATION.as_secs_f32()).clamp(0.0, 1.0);
            let eased = ease_out_cubic(raw_t);
            if raw_t >= 1.0 {
                self.entrance_start = None;
                (1.0, 0.0)
            } else {
                needs_frame = true;
                (eased, (1.0 - eased) * 6.0)
            }
        } else {
            (1.0, 0.0)
        };

        if needs_frame {
            window.request_animation_frame();
        }

        (self.height_current, entrance_opacity, entrance_offset_y)
    }

    fn run_host_effects(
        &mut self,
        effects: Vec<HostSideEffect>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let will_hide = effects
            .iter()
            .any(|e| matches!(e, HostSideEffect::HideWindow));
        let mut floating_hud: Option<(String, bool)> = None;
        let mut open_settings_target: Option<Option<String>> = None;

        for effect in effects {
            match effect {
                HostSideEffect::OpenUrl(_) | HostSideEffect::OpenPath(_) => {
                    if let Err(err) = execute_os_effect(&effect) {
                        if will_hide {
                            floating_hud = Some((err, true));
                        } else {
                            self.show_inline_notice(err, true, cx);
                        }
                    }
                }
                HostSideEffect::CopyToClipboard(text) => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
                HostSideEffect::CopyImageToClipboard(path) => match std::fs::read(&path) {
                    Ok(bytes) => {
                        let format = image_format_from_path(&path);
                        cx.write_to_clipboard(gpui::ClipboardItem::from(Image::from_bytes(
                            format, bytes,
                        )));
                    }
                    Err(err) => {
                        let msg = format!("Failed to read image: {err}");
                        if will_hide {
                            floating_hud = Some((msg, true));
                        } else {
                            self.show_inline_notice(msg, true, cx);
                        }
                    }
                },
                HostSideEffect::ShowHud(message) => {
                    if will_hide {
                        floating_hud = Some((message, false));
                    } else {
                        self.show_inline_notice(message, false, cx);
                    }
                }
                HostSideEffect::ShowWarning(message) => {
                    if will_hide {
                        floating_hud = Some((message, true));
                    } else {
                        self.show_inline_notice(message, true, cx);
                    }
                }
                HostSideEffect::OpenSettings(plugin_id) => {
                    open_settings_target = Some(plugin_id);
                }
                HostSideEffect::HideWindow => {
                    self.hide(window, cx);
                }
            }
        }

        if let Some((message, is_error)) = floating_hud {
            crate::hud::show_floating_hud_styled(message, is_error, cx);
        }

        self.sync_status_activity(cx);

        if let Some(target_plugin) = open_settings_target {
            crate::settings_view::open_or_focus_settings(target_plugin, cx);
        } else {
            // Keep any open Settings window synced with live plugin state (e.g. `caf`, `cb`, `ss`).
            crate::settings_view::notify_settings_plugins_changed(self.plugin_details(), cx);
        }

        if !will_hide {
            self.sync_input_from_session(cx);
            self.sync_scroll();
            self.sync_window_height(window, cx);
            self.sync_focus(window, cx);
            cx.notify();
        }
    }

    fn show_inline_notice(&mut self, message: String, is_warning: bool, cx: &mut Context<Self>) {
        self.hud_generation = self.hud_generation.wrapping_add(1);
        let generation = self.hud_generation;
        self.hud_notice = Some(InlineNotice {
            message,
            is_warning,
        });
        cx.notify();

        let timeout = if is_warning {
            Duration::from_millis(4500)
        } else {
            Duration::from_millis(2200)
        };

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(timeout).await;
            let _ = this.update(cx, |view, cx| {
                if view.hud_generation == generation {
                    view.hud_notice = None;
                    let target = view.desired_height().clamp(COMPACT_HEIGHT, MAX_CARD_HEIGHT);
                    if (target - view.height_target).abs() >= 0.5 {
                        view.height_from = view.height_current;
                        view.height_target = target;
                        view.height_anim_start = Some(Instant::now());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn handle_empty_backspace(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let current_empty = self.input.read(cx).as_str().is_empty();
        if current_empty && self.session.step_back_on_empty_backspace() {
            self.sync_input_from_session(cx);
            self.sync_scroll();
            self.sync_window_height(window, cx);
            self.sync_focus(window, cx);
            cx.notify();
            return true;
        }
        false
    }

    fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;

        // Cmd+, opens the native Settings window (standard macOS shortcut).
        if mods.platform && key == "," {
            self.hide(window, cx);
            crate::settings_view::open_or_focus_settings(None, cx);
            window.prevent_default();
            cx.stop_propagation();
            return;
        }

        // Cmd+K toggles the minimalist Action Panel on any view with actions.
        if mods.platform && key.eq_ignore_ascii_case("k") {
            if self.session.toggle_action_panel() {
                self.sync_window_height(window, cx);
                cx.notify();
                window.prevent_default();
                cx.stop_propagation();
            }
            return;
        }

        // Direct view action shortcuts (e.g. Cmd+I, Cmd+E, Cmd+C when input is empty or on Detail).
        if mods.platform
            && !mods.control
            && !mods.alt
            && key.len() == 1
            && self.session.current_view().is_some()
        {
            let is_detail = matches!(
                self.session.current_view().map(|f| &f.view),
                Some(View::Detail(_))
            );
            let input_empty = self.input.read(cx).as_str().is_empty();
            let allow_shortcut =
                is_detail || input_empty || !matches!(key.to_ascii_lowercase().as_str(), "c" | "x" | "v" | "a" | "z");

            if allow_shortcut {
                let badge = format!("⌘{}", key.to_ascii_uppercase());
                if let Some(effects) = self.session.trigger_view_shortcut(&badge) {
                    self.run_host_effects(effects, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
            }
        }

        match key {
            "escape" => {
                let effects = self.session.handle_escape();
                self.run_host_effects(effects, window, cx);
                window.prevent_default();
                cx.stop_propagation();
            }
            "enter" => {
                let effects = self.session.submit();
                self.run_host_effects(effects, window, cx);
                window.prevent_default();
                cx.stop_propagation();
            }
            "tab" => {
                let handled = if mods.shift {
                    self.session.step_back_argument()
                } else {
                    self.session.handle_tab()
                };
                if handled {
                    self.sync_input_from_session(cx);
                    self.sync_window_height(window, cx);
                    cx.notify();
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }
            "space" if !mods.platform && !mods.control && !mods.alt => {
                if self.session.try_enter_args_with_space() {
                    self.sync_input_from_session(cx);
                    self.sync_window_height(window, cx);
                    cx.notify();
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }
            "backspace" => {
                let is_detail = matches!(
                    self.session.current_view().map(|f| &f.view),
                    Some(View::Detail(_))
                );
                let current_empty = is_detail || self.input.read(cx).as_str().is_empty();
                if current_empty && self.session.step_back_on_empty_backspace() {
                    self.sync_input_from_session(cx);
                    self.sync_scroll();
                    self.sync_window_height(window, cx);
                    self.sync_focus(window, cx);
                    cx.notify();
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }
            "down" => {
                self.session.move_selection(1);
                self.sync_scroll();
                self.sync_window_height(window, cx);
                cx.notify();
                window.prevent_default();
                cx.stop_propagation();
            }
            "up" => {
                self.session.move_selection(-1);
                self.sync_scroll();
                self.sync_window_height(window, cx);
                cx.notify();
                window.prevent_default();
                cx.stop_propagation();
            }
            "n" if mods.control => {
                self.session.move_selection(1);
                self.sync_scroll();
                self.sync_window_height(window, cx);
                cx.notify();
                window.prevent_default();
                cx.stop_propagation();
            }
            "p" if mods.control => {
                self.session.move_selection(-1);
                self.sync_scroll();
                self.sync_window_height(window, cx);
                cx.notify();
                window.prevent_default();
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn render_input_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let placeholder = self.session.input_placeholder();

        let mut bar = div()
            .h(px(COMPACT_HEIGHT))
            .min_h(px(COMPACT_HEIGHT))
            .flex_shrink_0()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_4();

        if let Some(frame) = self.session.current_view() {
            let title = frame.view.title().to_string();
            bar = bar.child(
                div()
                    .id("back-chip")
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h(px(26.0))
                    .px_2p5()
                    .rounded(px(7.0))
                    .bg(t.chip_bg)
                    .border_1()
                    .border_color(t.chip_border)
                    .shadow(vec![t.top_specular_shadow()])
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.row_selected).text_color(t.text))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let effects = this.session.handle_escape();
                        this.run_host_effects(effects, window, cx);
                    }))
                    .child(icons::render_vector(VectorIcon::ArrowLeft, 12.0, t.text_muted))
                    .child(title),
            );
        } else if let Some(active) = self.session.active_command() {
            let icon = active
                .command
                .spec
                .icon
                .clone()
                .unwrap_or_else(|| "›".to_string());
            bar = bar.child(
                div()
                    .id("active-command-chip")
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h(px(28.0))
                    .px_2p5()
                    .rounded_full()
                    .bg(t.accent_soft)
                    .border_1()
                    .border_color(t.accent_border)
                    .shadow(vec![t.top_specular_shadow()])
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.row_selected))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.session.exit_argument_mode() {
                            this.sync_input_from_session(cx);
                            this.sync_scroll();
                            this.sync_window_height(window, cx);
                            this.sync_focus(window, cx);
                            cx.notify();
                        }
                    }))
                    .child(icons::render_icon(&icon, 13.0, t.accent))
                    .child(active.command.spec.title.clone()),
            );

            for (idx, spec) in active.command.spec.arguments.iter().enumerate() {
                if idx < active.active_index {
                    let val = active
                        .values
                        .get(idx)
                        .filter(|v| !v.is_empty())
                        .cloned()
                        .unwrap_or_else(|| "∅".to_string());
                    bar = bar.child(
                        div()
                            .id(("arg-chip", idx))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(6.0))
                            .bg(t.chip_bg)
                            .border_1()
                            .border_color(t.chip_border)
                            .text_xs()
                            .text_color(t.text_subtle)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.row_selected).text_color(t.text))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.session.focus_argument(idx) {
                                    this.sync_input_from_session(cx);
                                    this.sync_window_height(window, cx);
                                    this.sync_focus(window, cx);
                                    cx.notify();
                                }
                            }))
                            .child(format!("{}:", spec.name))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text)
                                    .child(val),
                            ),
                    );
                }
            }
        } else {
            bar = bar.child(ui::kiana_mark(22.0, t));
        }

        let is_detail = matches!(
            self.session.current_view().map(|f| &f.view),
            Some(View::Detail(_))
        );

        if is_detail {
            let subtitle = self
                .session
                .current_view()
                .and_then(|f| match &f.view {
                    View::Detail(d) => d.subtitle.clone(),
                    _ => None,
                })
                .unwrap_or_default();
            bar = bar.child(
                div()
                    .flex_1()
                    .text_sm()
                    .text_color(t.text_muted)
                    .child(subtitle),
            );
        } else {
            bar = bar.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .child(
                        text_input("launcher-input")
                            .state(self.input.downgrade())
                            .placeholder(placeholder)
                            .placeholder_color(t.text_subtle)
                            .caret_color(t.caret)
                            .caret_blink_interval_500ms()
                            .w_full()
                            .min_h_auto()
                            .max_h_auto()
                            .whitespace_nowrap()
                            .text_base()
                            .line_height(px(24.0))
                            .text_color(t.text),
                    ),
            );
        }

        if let Some(active) = self.session.active_command() {
            for (idx, spec) in active.command.spec.arguments.iter().enumerate() {
                if idx > active.active_index {
                    bar = bar.child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .border_1()
                            .border_color(t.divider)
                            .text_xs()
                            .text_color(t.text_subtle)
                            .child(spec.name.clone()),
                    );
                }
            }
        }

        if !self.session.should_expand() {
            bar = bar.child(ui::kbd(self.hotkey_display.clone(), t));
        }

        bar
    }

    fn render_notice_banner(&self, is_bottom: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notice = self.hud_notice.as_ref()?;
        let t = self.theme;
        let dot_color = if notice.is_warning {
            t.pending
        } else {
            t.ready
        };
        let bg_color = if notice.is_warning {
            t.destructive_hover
        } else {
            t.table_header
        };
        let text_color = if notice.is_warning {
            t.text
        } else {
            t.text_muted
        };

        Some(
            div()
                .id("inline-notice-banner")
                .h(px(NOTICE_BANNER_HEIGHT))
                .min_h(px(NOTICE_BANNER_HEIGHT))
                .flex_shrink_0()
                .w_full()
                .px_4()
                .when(is_bottom, |d| d.rounded_b(px(19.0)))
                .bg(bg_color)
                .border_t_1()
                .border_color(t.divider)
                .flex()
                .items_center()
                .justify_between()
                .gap_2p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .flex_1()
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
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(text_color)
                                .truncate()
                                .min_w_0()
                                .child(notice.message.clone()),
                        ),
                )
                .child(
                    div()
                        .id("dismiss-inline-notice")
                        .flex_shrink_0()
                        .px_1p5()
                        .py_0p5()
                        .rounded(px(5.0))
                        .text_size(px(11.0))
                        .text_color(t.text_subtle)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.row_hover).text_color(t.text))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.hud_notice = None;
                            this.sync_window_height(window, cx);
                            cx.notify();
                        }))
                        .child("✕"),
                )
                .into_any_element(),
        )
    }

    fn render_preview_strip(&self) -> Option<AnyElement> {
        let preview = self.session.live_preview()?;
        let t = self.theme;
        let dot_color = if preview.ready { t.ready } else { t.pending };

        let mut row = div()
            .h(px(PREVIEW_BAR_HEIGHT))
            .min_h(px(PREVIEW_BAR_HEIGHT))
            .flex_shrink_0()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_4()
            .rounded_b(px(19.0))
            .bg(t.table_header)
            .border_t_1()
            .border_color(t.divider)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .min_w_0()
                    .flex_1()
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
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text)
                            .whitespace_nowrap()
                            .child(preview.title.clone()),
                    )
                    .child(
                        div()
                            .font_family(ui::MONO_FONT)
                            .text_size(px(11.5))
                            .text_color(t.text_muted)
                            .truncate()
                            .min_w_0()
                            .child(preview.detail.clone()),
                    ),
            );

        if let Some(hint) = &preview.hint {
            row = row.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.5))
                    .text_color(t.text_subtle)
                    .whitespace_nowrap()
                    .child(hint.clone()),
            );
        }

        Some(row.into_any_element())
    }

    fn render_root_results(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let matches = self.session.visible_root_matches();
        let selected = self.session.root_selected();
        let max_rows = self.max_rows();

        if matches.is_empty() {
            return div()
                .w_full()
                .py_4()
                .px_4()
                .border_t_1()
                .border_color(t.divider)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .text_color(t.text_subtle)
                        .child("No matching commands"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text_subtle)
                        .child("Esc to clear"),
                )
                .into_any_element();
        }

        let mut list = div()
            .id("root-results")
            .track_scroll(&self.root_scroll)
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .max_h(px((max_rows as f32) * ROW_HEIGHT))
            .overflow_y_scroll();

        if !matches.is_empty() {
            list = list.child(ui::animated_selection_highlight(
                "root-selection-highlight",
                selected,
                ROW_HEIGHT,
                0.0,
                11.0,
                t,
            ));
        }

        for (idx, matched) in matches.iter().enumerate() {
            let is_selected = idx == selected;
            let spec = &matched.command.spec;
            let icon = spec.icon.clone().unwrap_or_else(|| "·".to_string());

            let mut right = div().flex_shrink_0().flex().items_center().gap_2();
            if let Some(leader) = &spec.leader {
                right = right.child(ui::leader_badge(
                    leader.clone(),
                    matched.exact_leader || is_selected,
                    t,
                ));
            }
            if !spec.arguments.is_empty() {
                right = right.child(ui::kbd("Tab", t));
            }
            right = right.child(
                div()
                    .text_size(px(11.5))
                    .text_color(if is_selected {
                        t.text_muted
                    } else {
                        t.text_subtle
                    })
                    .child(matched.command.plugin_name.clone()),
            );

            let row = div()
                .id(("root-row", idx))
                .h(px(ROW_HEIGHT))
                .flex_shrink_0()
                .w_full()
                .px_3()
                .rounded(px(11.0))
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .cursor_pointer()
                .when(!is_selected, move |d| d.hover(move |s| s.bg(t.row_hover)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.session.select_index(idx);
                    let effects = this.session.submit();
                    this.run_host_effects(effects, window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2p5()
                        .min_w_0()
                        .flex_1()
                        .child(ui::icon_tile(&icon, is_selected, t))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text)
                                .whitespace_nowrap()
                                .child(spec.title.clone()),
                        )
                        .when_some(spec.subtitle.clone(), |d, sub| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(if is_selected {
                                        t.text_muted
                                    } else {
                                        t.text_subtle
                                    })
                                    .truncate()
                                    .min_w_0()
                                    .child(sub),
                            )
                        }),
                )
                .child(right);

            list = list.child(row);
        }

        let has_args = matches
            .get(selected)
            .is_some_and(|m| !m.command.spec.arguments.is_empty());

        let footer_hints: Vec<(&'static str, &'static str)> = if has_args {
            vec![("Enter", "Run"), ("Tab", "Args"), ("Esc", "Close")]
        } else {
            vec![("Enter", "Run"), ("↑↓", "Navigate"), ("Esc", "Close")]
        };

        let (footer_left, is_preview) = if let Some(preview) = self.session.live_preview() {
            (preview.detail.clone(), true)
        } else {
            (
                format!(
                    "{} command{}",
                    matches.len(),
                    if matches.len() == 1 { "" } else { "s" }
                ),
                false,
            )
        };

        // Keep vertical/horizontal padding on an outer non-scrolling frame so `scroll_to_item(0)`
        // never scrolls past the top inset and presses the first row against the divider above.
        let list_frame = div()
            .w_full()
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(t.divider)
            .py(px(LIST_PAD_Y))
            .px_2()
            .flex()
            .flex_col()
            .child(list);

        div()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(list_frame)
            .child(self.render_footer(footer_left, is_preview, &footer_hints, false, cx))
            .into_any_element()
    }

    fn render_plugin_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let frame = self.session.current_view()?;
        let t = self.theme;
        let max_rows = self.max_rows();

        match &frame.view {
            View::List(list_view) => {
                let items = frame.filtered_items();
                let selected = frame.selected_index;
                let has_actions = !frame.selected_actions().is_empty();

                let body: AnyElement = if items.is_empty() {
                    let title = list_view
                        .empty_title
                        .clone()
                        .unwrap_or_else(|| "Nothing here".to_string());
                    let subtitle = list_view.empty_subtitle.clone().unwrap_or_default();
                    div()
                        .w_full()
                        .py_6()
                        .px_4()
                        .border_t_1()
                        .border_color(t.divider)
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1()
                        .child(div().text_sm().text_color(t.text_muted).child(title))
                        .child(div().text_xs().text_color(t.text_subtle).child(subtitle))
                        .into_any_element()
                } else {
                    let mut list = div()
                        .id("plugin-list")
                        .track_scroll(&self.list_scroll)
                        .relative()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .max_h(px((max_rows as f32) * ROW_HEIGHT))
                        .overflow_y_scroll();

                    if !items.is_empty() {
                        list = list.child(ui::animated_selection_highlight(
                            "plugin-selection-highlight",
                            selected,
                            ROW_HEIGHT,
                            0.0,
                            11.0,
                            t,
                        ));
                    }

                    for (idx, item) in items.iter().enumerate() {
                        let is_selected = idx == selected;
                        let icon = item.icon.clone().unwrap_or_else(|| "·".to_string());

                        let mut accessories = div().flex().items_center().gap_1p5();
                        for acc in &item.accessories {
                            match acc {
                                Accessory::Tag(tag) => {
                                    accessories = accessories.child(
                                        div()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(t.chip_bg)
                                            .text_xs()
                                            .text_color(t.text_muted)
                                            .child(tag.clone()),
                                    );
                                }
                                Accessory::Text(text) => {
                                    accessories = accessories.child(
                                        div()
                                            .text_xs()
                                            .text_color(t.text_subtle)
                                            .child(text.clone()),
                                    );
                                }
                            }
                        }

                        let leading: AnyElement = if let Some(thumb) = &item.thumbnail {
                            div()
                                .w(px(30.0))
                                .h(px(30.0))
                                .flex_shrink_0()
                                .rounded(px(8.0))
                                .overflow_hidden()
                                .bg(t.surface_sunken)
                                .border_1()
                                .border_color(if is_selected {
                                    t.accent_border
                                } else {
                                    t.divider
                                })
                                .child(
                                    img(PathBuf::from(thumb))
                                        .w_full()
                                        .h_full()
                                        .rounded(px(7.0))
                                        .object_fit(ObjectFit::Cover),
                                )
                                .into_any_element()
                        } else {
                            ui::icon_tile(&icon, is_selected, t)
                        };

                        let row = div()
                            .id(("item-row", idx))
                            .h(px(ROW_HEIGHT))
                            .flex_shrink_0()
                            .w_full()
                            .px_3()
                            .rounded(px(11.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .cursor_pointer()
                            .when(!is_selected, move |d| d.hover(move |s| s.bg(t.row_hover)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.session.select_index(idx);
                                let effects = this.session.submit();
                                this.run_host_effects(effects, window, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2p5()
                                    .min_w_0()
                                    .flex_1()
                                    .child(leading)
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text)
                                            .when(item.subtitle.is_none(), |d| {
                                                d.truncate().min_w_0()
                                            })
                                            .when(item.subtitle.is_some(), |d| {
                                                d.whitespace_nowrap()
                                            })
                                            .child(item.title.clone()),
                                    )
                                    .when_some(item.subtitle.clone(), |d, sub| {
                                        d.child(
                                            div()
                                                .text_xs()
                                                .text_color(if is_selected {
                                                    t.text_muted
                                                } else {
                                                    t.text_subtle
                                                })
                                                .truncate()
                                                .min_w_0()
                                                .child(sub),
                                        )
                                    }),
                            )
                            .child(accessories);

                        list = list.child(row);
                    }

                    div()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .border_t_1()
                        .border_color(t.divider)
                        .py(px(LIST_PAD_Y))
                        .px_2()
                        .flex()
                        .flex_col()
                        .child(list)
                        .into_any_element()
                };

                let primary_action = frame.selected_actions().first().map(|a| a.title.clone());
                let hints: Vec<(&str, &str)> = match primary_action.as_deref() {
                    Some(label) => vec![("Enter", label)],
                    None => vec![("Esc", "Back")],
                };

                Some(
                    div()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(body)
                        .child(self.render_footer(
                            list_view.title.clone(),
                            false,
                            &hints,
                            has_actions,
                            cx,
                        ))
                        .into_any_element(),
                )
            }
            View::Detail(detail) => {
                let mut content = div()
                    .id("detail-body")
                    .w_full()
                    .flex_1()
                    .border_t_1()
                    .border_color(t.divider)
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .overflow_y_scroll();

                if let Some(image_path) = &detail.image {
                    content = content.child(
                        div()
                            .w_full()
                            .max_h(px(206.0))
                            .p_2()
                            .rounded(px(12.0))
                            .overflow_hidden()
                            .bg(t.surface_sunken)
                            .border_1()
                            .border_color(t.divider)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                img(PathBuf::from(image_path))
                                    .max_w_full()
                                    .max_h(px(190.0))
                                    .rounded(px(8.0))
                                    .object_fit(ObjectFit::Contain),
                            ),
                    );
                }

                if !detail.body.is_empty() {
                    content = content
                        .child(div().text_sm().text_color(t.text).child(detail.body.clone()));
                }

                if !detail.metadata.is_empty() {
                    let mut meta = div()
                        .pt_3()
                        .border_t_1()
                        .border_color(t.divider)
                        .flex()
                        .flex_col()
                        .gap_1p5();
                    for item in &detail.metadata {
                        meta = meta.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_4()
                                .text_xs()
                                .child(div().text_color(t.text_subtle).child(item.label.clone()))
                                .child(
                                    div()
                                        .font_family(ui::MONO_FONT)
                                        .text_size(px(11.5))
                                        .text_color(t.text_muted)
                                        .truncate()
                                        .child(item.value.clone()),
                                ),
                        );
                    }
                    content = content.child(meta);
                }

                let primary_action = detail.actions.first().map(|a| a.title.clone());
                let hints: Vec<(&str, &str)> = match primary_action.as_deref() {
                    Some(label) => vec![("Enter", label)],
                    None => vec![("Esc", "Back")],
                };
                let has_actions = !detail.actions.is_empty();

                Some(
                    div()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(content)
                        .child(self.render_footer(
                            detail.title.clone(),
                            false,
                            &hints,
                            has_actions,
                            cx,
                        ))
                        .into_any_element(),
                )
            }
        }
    }

    fn render_action_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.session.action_panel()?;
        let t = self.theme;

        let mut list = div()
            .absolute()
            .right(px(12.0))
            .bottom(px(FOOTER_HEIGHT + 10.0))
            .w(px(248.0))
            .rounded(px(14.0))
            .bg(t.surface_elevated)
            .border_1()
            .border_color(t.border)
            .shadow(t.floating_shell_shadows())
            .p_1p5()
            .flex()
            .flex_col()
            .gap_0p5();

        for (idx, action) in panel.actions.iter().enumerate() {
            let is_selected = idx == panel.selected_index;
            let text_color = match action.style {
                ActionStyle::Default => t.text,
                ActionStyle::Destructive => t.destructive,
            };

            let row = div()
                .id(("action-row", idx))
                .px_2p5()
                .py_1p5()
                .rounded(px(7.0))
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .when(is_selected, move |d| {
                    d.bg(t.row_selected).shadow(vec![t.top_specular_shadow()])
                })
                .hover(move |s| s.bg(t.row_hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.session.select_index(idx);
                    let effects = this.session.submit();
                    this.run_host_effects(effects, window, cx);
                }))
                .child(div().text_color(text_color).child(action.title.clone()))
                .when_some(action.shortcut.clone(), |d, shortcut| {
                    d.child(ui::kbd(shortcut, t))
                });

            list = list.child(row);
        }

        Some(ui::with_popover_entrance(list, "action-panel-enter"))
    }

    fn render_footer(
        &self,
        left: String,
        is_preview: bool,
        hints: &[(&str, &str)],
        show_actions_button: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let mut right_box = div().flex_shrink_0().flex().items_center().gap_3();

        for (key, label) in hints {
            right_box = right_box.child(ui::kbd_hint(key.to_string(), label.to_string(), t));
        }

        if show_actions_button {
            right_box = right_box.child(
                div()
                    .id("actions-trigger")
                    .px_2()
                    .py_0p5()
                    .rounded(px(6.0))
                    .bg(t.chip_bg)
                    .border_1()
                    .border_color(t.chip_border)
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(px(11.5))
                    .text_color(t.text_muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.row_selected).text_color(t.text))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.session.toggle_action_panel() {
                            this.sync_window_height(window, cx);
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .font_family(ui::MONO_FONT)
                            .text_size(px(10.5))
                            .child("⌘K"),
                    )
                    .child("Actions"),
            );
        }

        let left_box = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .when(is_preview, move |d| {
                d.child(
                    div()
                        .size(px(5.5))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(t.ready),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(is_preview, |d| d.font_family(ui::MONO_FONT).text_size(px(11.0)))
                    .when(!is_preview, |d| d.text_size(px(11.5)))
                    .text_color(if is_preview {
                        t.text_muted
                    } else {
                        t.text_subtle
                    })
                    .child(left),
            );

        div()
            .h(px(FOOTER_HEIGHT))
            .min_h(px(FOOTER_HEIGHT))
            .flex_shrink_0()
            .w_full()
            .px_4()
            .rounded_b(px(19.0))
            .bg(t.table_header)
            .border_t_1()
            .border_color(t.divider)
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(left_box)
            .child(right_box)
    }
}

impl Focusable for LauncherView {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Render for LauncherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let radius: Pixels = px(20.0);
        let (card_height, entrance_opacity, entrance_offset_y) = self.step_animations(window);
        let reveal_opacity = ((card_height - COMPACT_HEIGHT) / 36.0).clamp(0.0, 1.0);

        let mut card = div()
            .id("shortcut-shell")
            .track_focus(&self.shell_focus)
            .relative()
            .w(px(LAUNCHER_WIDTH))
            .h(px(card_height))
            .mt(px(SHADOW_PAD_TOP + entrance_offset_y))
            .flex()
            .flex_col()
            .rounded(radius)
            .bg(t.surface)
            .border_1()
            .border_color(t.border)
            .shadow(t.floating_shell_shadows())
            .opacity(entrance_opacity)
            .text_color(t.text)
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            // Capture editable_text keybinding actions before the focused text_input swallows them.
            .capture_action(cx.listener(|this, _: &NavDown, window, cx| {
                this.session.move_selection(1);
                this.sync_scroll();
                this.sync_window_height(window, cx);
                cx.notify();
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &NavUp, window, cx| {
                this.session.move_selection(-1);
                this.sync_scroll();
                this.sync_window_height(window, cx);
                cx.notify();
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                let effects = this.session.submit();
                this.run_host_effects(effects, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                let effects = this.session.handle_escape();
                this.run_host_effects(effects, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Tab, window, cx| {
                if this.session.handle_tab() {
                    this.sync_input_from_session(cx);
                    this.sync_window_height(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &DeleteLeft, window, cx| {
                if this.handle_empty_backspace(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &DeleteWordLeft, window, cx| {
                if this.handle_empty_backspace(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &DeleteToLineStart, window, cx| {
                if this.handle_empty_backspace(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(Self::on_key_down))
            .child(self.render_input_bar(cx));

        let has_expanded_body =
            self.session.current_view().is_some() || self.session.should_expand();
        if let Some(banner) = self.render_notice_banner(!has_expanded_body, cx) {
            card = card.child(banner);
        }

        if let Some(plugin_body) = self.render_plugin_view(cx) {
            card = card.child(
                div()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .opacity(reveal_opacity)
                    .child(plugin_body),
            );
        } else if self.session.should_expand() {
            let mut expanded = div()
                .w_full()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .opacity(reveal_opacity);
            if self.session.active_command().is_some() {
                if let Some(preview) = self.render_preview_strip() {
                    expanded = expanded.child(preview);
                }
            } else {
                expanded = expanded.child(self.render_root_results(cx));
            }
            card = card.child(expanded);
        }

        if let Some(panel) = self.render_action_panel(cx) {
            card = card.child(panel);
        }

        // Fixed transparent full-canvas backdrop: clicking outside the floating card dismisses cleanly.
        div()
            .id("shortcut-backdrop")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.hide(window, cx);
                }),
            )
            .child(card)
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn extract_hud(effects: &[Effect]) -> Option<String> {
    effects.iter().find_map(|e| match e {
        Effect::ShowHud { message } => Some(message.clone()),
        _ => None,
    })
}

fn image_format_from_path(path: &str) -> ImageFormat {
    match std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => ImageFormat::Jpeg,
        Some("gif") => ImageFormat::Gif,
        Some("webp") => ImageFormat::Webp,
        Some("bmp") => ImageFormat::Bmp,
        Some("tif" | "tiff") => ImageFormat::Tiff,
        _ => ImageFormat::Png,
    }
}
