//! Platform-specific floating panel integration (above-fullscreen non-activating `NSPanel`,
//! top-anchored resizing, active-screen positioning, and clean focus restoration on dismiss).
//!
//! Uses `raw_window_handle::HasWindowHandle` on the exact `gpui::Window` so we NEVER inspect
//! `NSApplication.windows` or risk touching AppKit's `NSStatusBarWindow` for the menu bar tray.
//! All AppKit calls that fire synchronous `NSWindowDelegate` callbacks (`setFrame_display`,
//! `orderFrontRegardless`, `makeKeyWindow`, `orderOut`) are deferred onto GPUI's main-thread
//! `foreground_executor` so they never re-enter `AppCell` or `MacWindowState`.

#[cfg(target_os = "macos")]
mod macos {
    use gpui::{App, Window};
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{
        NSColor, NSEvent, NSScreen, NSView, NSWindow, NSWindowCollectionBehavior,
        NSWindowStyleMask,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    const LAUNCHER_WINDOW_LEVEL: isize = 25; // NSMainMenuWindowLevel (24) + 1
    const HUD_WINDOW_LEVEL: isize = 26;

    /// Strips `NSWindowStyleMask::Titled` (added by `gpui_ce_macos` even when `titlebar(None)` is
    /// requested) so macOS Sequoia/Tahoe does not paint an `NSThemeFrame` translucent rounded
    /// backing rectangle across the full transparent canvas.
    fn make_borderless_panel(ns_window: &NSWindow) {
        let target_mask = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        if ns_window.styleMask() != target_mask {
            let prev_responder = ns_window.firstResponder();
            ns_window.setStyleMask(target_mask);
            if let Some(responder) = prev_responder {
                let _ = ns_window.makeFirstResponder(Some(&responder));
            }
        }
        ns_window.setOpaque(false);
        ns_window.setBackgroundColor(Some(&NSColor::clearColor()));
        ns_window.setHasShadow(false);
        ns_window.invalidateShadow();
    }

    /// Resolves the exact native `NSWindow` backing a specific `gpui::Window`.
    fn ns_window_from_gpui(window: &Window) -> Option<Retained<NSWindow>> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return None;
        };
        let ns_view: &NSView = unsafe { &*(appkit.ns_view.as_ptr() as *const NSView) };
        ns_view.window()
    }

    fn screen_with_cursor(mtm: MainThreadMarker) -> Option<Retained<NSScreen>> {
        let mouse = NSEvent::mouseLocation();
        let screens = NSScreen::screens(mtm);
        screens
            .iter()
            .find(|screen| {
                let frame = screen.frame();
                mouse.x >= frame.origin.x
                    && mouse.x <= frame.origin.x + frame.size.width
                    && mouse.y >= frame.origin.y
                    && mouse.y <= frame.origin.y + frame.size.height
            })
            .or_else(|| NSScreen::mainScreen(mtm))
    }

    /// Configures, positions, and presents the primary floating launcher panel on the next
    /// main-thread run-loop turn (avoiding re-entrant AppKit delegate locks).
    ///
    /// Native OS window shadow is disabled because the launcher renders its own GPU drop
    /// shadow inside a fixed transparent canvas — eliminating OS window-resize flicker.
    pub fn show_launcher_panel(window: &Window, width: f64, height: f64, cx: &App) {
        let Some(ns_window) = ns_window_from_gpui(window) else {
            return;
        };
        cx.foreground_executor()
            .spawn(async move {
                ns_window.setLevel(LAUNCHER_WINDOW_LEVEL);
                ns_window.setCollectionBehavior(
                    NSWindowCollectionBehavior::Transient
                        | NSWindowCollectionBehavior::MoveToActiveSpace
                        | NSWindowCollectionBehavior::FullScreenAuxiliary,
                );
                make_borderless_panel(&ns_window);

                if let Some(mtm) = MainThreadMarker::new()
                    && let Some(screen) = screen_with_cursor(mtm)
                {
                    let visible = screen.visibleFrame();
                    let x = visible.origin.x + (visible.size.width - width) * 0.5;
                    let top_y = visible.origin.y + visible.size.height * 0.80;
                    let y = top_y - height;
                    ns_window.setFrame_display(
                        NSRect::new(NSPoint::new(x, y), NSSize::new(width, height)),
                        true,
                    );
                }

                ns_window.orderFrontRegardless();
                ns_window.makeKeyWindow();
            })
            .detach();
    }

    /// Configures and positions a transient floating HUD pill window (always on top,
    /// ignores mouse events, never steals keyboard focus).
    pub fn configure_hud_window(window: &Window, width: f64, height: f64, cx: &App) {
        let Some(hud) = ns_window_from_gpui(window) else {
            return;
        };
        cx.foreground_executor()
            .spawn(async move {
                hud.setLevel(HUD_WINDOW_LEVEL);
                hud.setCollectionBehavior(
                    NSWindowCollectionBehavior::Transient
                        | NSWindowCollectionBehavior::MoveToActiveSpace
                        | NSWindowCollectionBehavior::FullScreenAuxiliary,
                );
                make_borderless_panel(&hud);
                hud.setIgnoresMouseEvents(true);

                if let Some(mtm) = MainThreadMarker::new()
                    && let Some(screen) = screen_with_cursor(mtm)
                {
                    let visible = screen.visibleFrame();
                    let x = visible.origin.x + (visible.size.width - width) * 0.5;
                    let y = visible.origin.y + visible.size.height * 0.14;
                    hud.setFrame_display(
                        NSRect::new(NSPoint::new(x, y), NSSize::new(width, height)),
                        true,
                    );
                }
                hud.orderFrontRegardless();
            })
            .detach();
    }

    /// Hides the launcher panel and cleanly yields focus back to the previously active app.
    pub fn dismiss_launcher_panel(window: &Window, cx: &App) {
        let Some(ns_window) = ns_window_from_gpui(window) else {
            return;
        };
        cx.foreground_executor()
            .spawn(async move {
                ns_window.orderOut(None);
            })
            .detach();
    }

    /// Brings a normal app window (such as Settings) cleanly to the foreground even when
    /// running as a macOS accessory (`LSUIElement`) app.
    pub fn focus_normal_window(window: &Window, cx: &App) {
        let Some(ns_window) = ns_window_from_gpui(window) else {
            return;
        };
        cx.foreground_executor()
            .spawn(async move {
                if let Some(mtm) = MainThreadMarker::new() {
                    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
                    #[allow(deprecated)]
                    app.activateIgnoringOtherApps(true);
                }
                ns_window.makeKeyAndOrderFront(None);
            })
            .detach();
    }

    /// Returns `true` when the launcher panel is currently visible and focused.
    pub fn is_launcher_visible(window: &Window) -> bool {
        ns_window_from_gpui(window).is_some_and(|w| w.isVisible() && w.isKeyWindow())
    }
}

#[cfg(target_os = "macos")]
pub use macos::{
    configure_hud_window, dismiss_launcher_panel, focus_normal_window, is_launcher_visible,
    show_launcher_panel,
};

#[cfg(not(target_os = "macos"))]
pub fn focus_normal_window(_window: &gpui::Window, _cx: &gpui::App) {}

#[cfg(not(target_os = "macos"))]
pub fn show_launcher_panel(_window: &gpui::Window, _width: f64, _height: f64, _cx: &gpui::App) {}

#[cfg(not(target_os = "macos"))]
pub fn configure_hud_window(_window: &gpui::Window, _width: f64, _height: f64, _cx: &gpui::App) {}

#[cfg(not(target_os = "macos"))]
pub fn dismiss_launcher_panel(_window: &gpui::Window, _cx: &gpui::App) {}

#[cfg(not(target_os = "macos"))]
pub fn is_launcher_visible(_window: &gpui::Window) -> bool {
    false
}
