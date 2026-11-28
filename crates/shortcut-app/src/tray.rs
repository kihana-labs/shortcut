//! Native macOS menu bar status item (`NSStatusBar` + `NSMenu`).

use std::sync::mpsc::Receiver;

/// Commands emitted from the native menu bar tray menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    RunActivityAction,
    ToggleLauncher,
    ReloadPlugins,
    OpenSettings,
    CheckForUpdates,
    Quit,
}

#[cfg(target_os = "macos")]
mod macos {
    use std::sync::{OnceLock, mpsc};

    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_app_kit::{
        NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
    };
    use objc2_foundation::{NSData, NSObject, NSSize, NSString};

    use super::TrayCommand;

    const TRAY_ICON_PNG: &[u8] = include_bytes!("../../../assets/tray-icon.png");

    static TRAY_SENDER: OnceLock<mpsc::Sender<TrayCommand>> = OnceLock::new();

    fn send(cmd: TrayCommand) {
        if let Some(tx) = TRAY_SENDER.get() {
            let _ = tx.send(cmd);
        }
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "ShortcutTrayMenuTarget"]
        #[ivars = ()]
        struct TrayMenuTarget;

        impl TrayMenuTarget {
            #[unsafe(method(onActivityAction:))]
            fn on_activity_action(&self, _sender: Option<&AnyObject>) {
                send(TrayCommand::RunActivityAction);
            }

            #[unsafe(method(onToggle:))]
            fn on_toggle(&self, _sender: Option<&AnyObject>) {
                send(TrayCommand::ToggleLauncher);
            }

            #[unsafe(method(onReload:))]
            fn on_reload(&self, _sender: Option<&AnyObject>) {
                send(TrayCommand::ReloadPlugins);
            }

            #[unsafe(method(onOpenSettings:))]
            fn on_open_settings(&self, _sender: Option<&AnyObject>) {
                send(TrayCommand::OpenSettings);
            }

            #[unsafe(method(onCheckForUpdates:))]
            fn on_check_for_updates(&self, _sender: Option<&AnyObject>) {
                send(TrayCommand::CheckForUpdates);
            }

            #[unsafe(method(onQuit:))]
            fn on_quit(&self, _sender: Option<&AnyObject>) {
                send(TrayCommand::Quit);
            }
        }
    );

    impl TrayMenuTarget {
        fn new() -> Retained<Self> {
            let this = Self::alloc().set_ivars(());
            unsafe { msg_send![super(this), init] }
        }
    }

    /// Retains the native `NSStatusItem` and Objective-C menu target for the app lifetime.
    pub struct TrayHandle {
        status_item: Retained<NSStatusItem>,
        activity_item: Retained<NSMenuItem>,
        activity_sep: Retained<NSMenuItem>,
        toggle_item: Retained<NSMenuItem>,
        update_item: Retained<NSMenuItem>,
        _target: Retained<TrayMenuTarget>,
        _menu: Retained<NSMenu>,
    }

    impl gpui::Global for TrayHandle {}

    impl TrayHandle {
        /// Updates the menu bar tooltip and "Toggle Shortcut" menu label when the hotkey changes.
        pub fn update_hotkey_display(&self, hotkey_display: &str) {
            let toggle_title = NSString::from_str(&format!("Toggle Shortcut  ({hotkey_display})"));
            self.toggle_item.setTitle(&toggle_title);

            if let Some(mtm) = MainThreadMarker::new()
                && let Some(button) = self.status_item.button(mtm)
            {
                let tooltip = NSString::from_str(&format!("Shortcut ({hotkey_display})"));
                button.setToolTip(Some(&tooltip));
            }
        }

        /// Updates the "Check for Updates..." tray menu item when a newer release is discovered.
        pub fn set_update_available(&self, version: Option<&str>) {
            let title = match version {
                Some(ver) => format!("Update Available (v{ver})..."),
                None => "Check for Updates...".to_string(),
            };
            self.update_item.setTitle(&NSString::from_str(&title));
        }

        /// Updates the live menu bar status badge and quick-action menu item reported by an active
        /// background plugin (e.g., an active screen recording timer + one-click stop action).
        pub fn set_activity(&self, activity: Option<&shortcut_sdk::StatusActivity>) {
            if let Some(mtm) = MainThreadMarker::new()
                && let Some(button) = self.status_item.button(mtm)
            {
                let title = match activity {
                    Some(act) if !act.badge.is_empty() => format!(" {}", act.badge),
                    _ => String::new(),
                };
                button.setTitle(&NSString::from_str(&title));
            }

            match activity {
                Some(act) => {
                    self.activity_item
                        .setTitle(&NSString::from_str(&act.action_label));
                    self.activity_item.setHidden(false);
                    self.activity_sep.setHidden(false);
                }
                None => {
                    self.activity_item.setHidden(true);
                    self.activity_sep.setHidden(true);
                }
            }
        }
    }

    pub fn install(hotkey_display: &str) -> Option<(TrayHandle, mpsc::Receiver<TrayCommand>)> {
        let debug = std::env::var_os("SHORTCUT_DEBUG").is_some();
        let Some(mtm) = MainThreadMarker::new() else {
            eprintln!("warning: tray::install called off main thread");
            return None;
        };
        let (tx, rx) = mpsc::channel();
        let _ = TRAY_SENDER.set(tx);

        let status_bar = NSStatusBar::systemStatusBar();
        let status_item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
        status_item.setVisible(true);
        let target = TrayMenuTarget::new();

        if let Some(button) = status_item.button(mtm) {
            let kiana_data = NSData::with_bytes(TRAY_ICON_PNG);
            let kiana_image = NSImage::initWithData(NSImage::alloc(), &kiana_data);

            let image_ok = if let Some(image) = kiana_image.or_else(|| {
                let symbol_name = NSString::from_str("command");
                let accessibility = NSString::from_str("Shortcut");
                NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    &symbol_name,
                    Some(&accessibility),
                )
            }) {
                image.setTemplate(true);
                image.setSize(NSSize::new(18.0, 18.0));
                button.setImage(Some(&image));
                true
            } else {
                let fallback = NSString::from_str("⌘");
                button.setTitle(&fallback);
                false
            };
            let tooltip = NSString::from_str(&format!("Shortcut ({hotkey_display})"));
            button.setToolTip(Some(&tooltip));

            if debug {
                let win_info = button.window().map(|w| (w.frame(), w.isVisible()));
                eprintln!(
                    "[shortcut] tray installed: visible={}, image_ok={}, button_frame={:?}, window={:?}",
                    status_item.isVisible(),
                    image_ok,
                    button.frame(),
                    win_info
                );
            }
        } else {
            eprintln!("warning: NSStatusItem::button returned None");
        }

        let menu = NSMenu::new(mtm);

        let activity_item = add_item(
            &menu,
            mtm,
            &target,
            "Stop Active Task",
            sel!(onActivityAction:),
            "",
        );
        activity_item.setHidden(true);
        let activity_sep = NSMenuItem::separatorItem(mtm);
        activity_sep.setHidden(true);
        menu.addItem(&activity_sep);

        let toggle_title = format!("Toggle Shortcut  ({hotkey_display})");
        let toggle_item = add_item(&menu, mtm, &target, &toggle_title, sel!(onToggle:), "");
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add_item(&menu, mtm, &target, "Settings...", sel!(onOpenSettings:), ",");
        let update_item = add_item(
            &menu,
            mtm,
            &target,
            "Check for Updates...",
            sel!(onCheckForUpdates:),
            "",
        );
        add_item(&menu, mtm, &target, "Reload Plugins", sel!(onReload:), "");
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add_item(&menu, mtm, &target, "Quit Shortcut", sel!(onQuit:), "q");

        status_item.setMenu(Some(&menu));

        Some((
            TrayHandle {
                status_item,
                activity_item,
                activity_sep,
                toggle_item,
                update_item,
                _target: target,
                _menu: menu,
            },
            rx,
        ))
    }

    fn add_item(
        menu: &NSMenu,
        mtm: MainThreadMarker,
        target: &TrayMenuTarget,
        title: &str,
        action: objc2::runtime::Sel,
        key_equiv: &str,
    ) -> Retained<NSMenuItem> {
        let title_ns = NSString::from_str(title);
        let key_ns = NSString::from_str(key_equiv);
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &title_ns,
                Some(action),
                &key_ns,
            )
        };
        unsafe {
            item.setTarget(Some(target));
        }
        menu.addItem(&item);
        item
    }
}

#[cfg(target_os = "macos")]
pub use macos::{TrayHandle, install};

#[cfg(not(target_os = "macos"))]
pub struct TrayHandle;

#[cfg(not(target_os = "macos"))]
impl gpui::Global for TrayHandle {}

#[cfg(not(target_os = "macos"))]
impl TrayHandle {
    pub fn update_hotkey_display(&self, _hotkey_display: &str) {}
    pub fn set_update_available(&self, _version: Option<&str>) {}
    pub fn set_activity(&self, _activity: Option<&shortcut_sdk::StatusActivity>) {}
}

#[cfg(not(target_os = "macos"))]
pub fn install(_hotkey_display: &str) -> Option<(TrayHandle, Receiver<TrayCommand>)> {
    None
}

#[allow(dead_code)]
fn _assert_receiver(_rx: &Receiver<TrayCommand>) {}
