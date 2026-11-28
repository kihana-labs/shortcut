mod focus_ring;
mod hotkey;
mod hud;
mod icons;
mod launcher_view;
mod motion;
mod platform;
mod plugins;
mod settings_view;
mod theme;
mod tray;
mod ui;
mod updater;

use std::sync::atomic::Ordering;

use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use gpui::{
    ActivationPolicy, App, Bounds, QuitMode, WindowBounds, WindowKind, WindowOptions, prelude::*,
    px, size,
};
use gpui_ce_elements::editable_text::actions::{DEFAULT_INPUT_CONTEXT, default_bindings};
use shortcut_core::{CoreConfig, LauncherSession};

use crate::hotkey::{HotkeyController, NO_HOTKEY_ID};
use crate::launcher_view::{CANVAS_HEIGHT, CANVAS_WIDTH, LauncherView};
use crate::settings_view::{
    AppController, open_or_focus_settings, open_settings_for_updates, start_update_check,
};
use crate::tray::TrayCommand;

fn main() {
    let debug = std::env::var_os("SHORTCUT_DEBUG").is_some();
    let config = CoreConfig::default_location();
    let _ = config.ensure_exists();
    let settings = config.load_settings();

    if debug {
        eprintln!("[shortcut] launching GPUI application...");
    }

    gpui_platform::application()
        .with_activation_policy(ActivationPolicy::Accessory)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            // Note: gpui_ce_macos 0.3.0 holds `MacPlatformState`'s mutex across the synchronous
            // `did_finish_launching` callback. Yielding once onto the foreground executor lets
            // `did_finish_launching` return and release that mutex before opening windows.
            cx.spawn(async move |async_cx| {
                async_cx
                    .background_executor()
                    .timer(std::time::Duration::from_millis(1))
                    .await;
                async_cx.update(move |cx: &mut App| {
                    if debug {
                        eprintln!("[shortcut] startup task running on main thread");
                    }
                    cx.bind_keys(default_bindings().as_keybindings(Some(DEFAULT_INPUT_CONTEXT)));
                    focus_ring::bind_keys(cx);

                    let (hotkey_controller, active_hotkey_id) =
                        HotkeyController::new(&settings.hotkey);
                    if let Some(err) = hotkey_controller.last_error() {
                        eprintln!("warning: {err}");
                    }
                    let hotkey_display = hotkey_controller.display();
                    cx.set_global(hotkey_controller);

                    let tray_rx = if let Some((handle, rx)) = tray::install(&hotkey_display) {
                        cx.set_global(handle);
                        Some(rx)
                    } else {
                        None
                    };

                    let registry = plugins::build_registry(&config, &settings);
                    let session = LauncherSession::new(registry);

                    let bounds =
                        Bounds::centered(None, size(px(CANVAS_WIDTH), px(CANVAS_HEIGHT)), cx);
                    let mut options = WindowOptions::default()
                        .window_bounds(WindowBounds::Windowed(bounds))
                        .titlebar(None)
                        .kind(WindowKind::PopUp)
                        .is_resizable(false)
                        .is_minimizable(false)
                        .is_movable(false);

                    #[cfg(target_os = "macos")]
                    {
                        options = options
                            .macos_window_background(gpui::MacosWindowBackground::Transparent);
                    }

                    let view_settings = settings.clone();
                    let view_hotkey_display = hotkey_display.clone();
                    let window_handle = cx
                        .open_window(options, move |window, cx| {
                            platform::show_launcher_panel(
                                window,
                                CANVAS_WIDTH as f64,
                                CANVAS_HEIGHT as f64,
                                cx,
                            );
                            cx.new(|cx| {
                                LauncherView::new(
                                    session,
                                    view_settings,
                                    view_hotkey_display,
                                    window,
                                    cx,
                                )
                            })
                        })
                        .expect("failed to open shortcut launcher window");

                    cx.set_global(AppController {
                        config: config.clone(),
                        settings: settings.clone(),
                        launcher_window: window_handle,
                        settings_window: None,
                        update_state: updater::UpdateState::Idle,
                    });

                    if debug {
                        eprintln!("[shortcut] launcher window opened cleanly");
                    }

                    #[cfg(not(target_os = "macos"))]
                    cx.activate(true);

                    // Listen for global hotkey presses dynamically using the live atomic hotkey ID,
                    // so rebinding in Settings takes effect immediately with zero restart.
                    cx.spawn(async move |cx| {
                        loop {
                            let active_id = active_hotkey_id.clone();
                            let triggered = cx
                                .background_executor()
                                .spawn(async move {
                                    let receiver = GlobalHotKeyEvent::receiver();
                                    while let Ok(event) = receiver.recv() {
                                        let target = active_id.load(Ordering::Relaxed);
                                        if target != NO_HOTKEY_ID
                                            && u64::from(event.id) == target
                                            && event.state == HotKeyState::Pressed
                                        {
                                            return true;
                                        }
                                    }
                                    false
                                })
                                .await;

                            if !triggered {
                                break;
                            }

                            let _ = cx.update_window(window_handle.into(), |view, window, cx| {
                                if let Ok(launcher) = view.downcast::<LauncherView>() {
                                    launcher.update(cx, |launcher, cx| {
                                        launcher.toggle(window, cx);
                                    });
                                }
                            });
                        }
                    })
                    .detach();

                    // Listen for native menu bar tray commands with 0% idle CPU.
                    if let Some(rx) = tray_rx {
                        cx.spawn(async move |cx| {
                            let (async_tx, mut async_rx) = futures_channel_bridge(rx);

                            while let Some(cmd) = async_rx.next().await {
                                match cmd {
                                    TrayCommand::RunActivityAction => {
                                        let _ = cx.update_window(
                                            window_handle.into(),
                                            |view, window, cx| {
                                                if let Ok(launcher) =
                                                    view.downcast::<LauncherView>()
                                                {
                                                    launcher.update(cx, |launcher, cx| {
                                                        launcher.trigger_tray_activity_action(
                                                            window, cx,
                                                        );
                                                    });
                                                }
                                            },
                                        );
                                    }
                                    TrayCommand::ToggleLauncher => {
                                        let _ = cx.update_window(
                                            window_handle.into(),
                                            |view, window, cx| {
                                                if let Ok(launcher) =
                                                    view.downcast::<LauncherView>()
                                                {
                                                    launcher.update(cx, |launcher, cx| {
                                                        launcher.toggle(window, cx);
                                                    });
                                                }
                                            },
                                        );
                                    }
                                    TrayCommand::ReloadPlugins => {
                                        let _ = cx.update_window(
                                            window_handle.into(),
                                            |view, window, cx| {
                                                if let Ok(launcher) =
                                                    view.downcast::<LauncherView>()
                                                {
                                                    launcher.update(cx, |launcher, cx| {
                                                        launcher.reload_plugins(window, cx);
                                                    });
                                                }
                                            },
                                        );
                                    }
                                    TrayCommand::OpenSettings => {
                                        cx.update(|cx| open_or_focus_settings(None, cx));
                                    }
                                    TrayCommand::CheckForUpdates => {
                                        cx.update(open_settings_for_updates);
                                    }
                                    TrayCommand::Quit => {
                                        cx.update(|cx| cx.quit());
                                        break;
                                    }
                                }
                            }
                            drop(async_tx);
                        })
                        .detach();
                    }

                    // Quiet one-shot startup check for newer GitHub Releases (offline-safe).
                    cx.spawn(async move |cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(8))
                            .await;
                        cx.update(|cx| start_update_check(true, cx));
                    })
                    .detach();

                    // Lightweight background poll for plugin live status badges (e.g. active
                    // recording timer in menu bar) and async completion/error HUD notices.
                    cx.spawn(async move |cx| {
                        loop {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(500))
                                .await;
                            let updated = cx.update_window(window_handle.into(), |view, _, cx| {
                                if let Ok(launcher) = view.downcast::<LauncherView>() {
                                    launcher.update(cx, |launcher, cx| {
                                        launcher.poll_plugin_background(cx);
                                    });
                                }
                            });
                            if updated.is_err() {
                                break;
                            }
                        }
                    })
                    .detach();
                });
            })
            .detach();
        });
}

/// Bridges a blocking `std::sync::mpsc::Receiver<TrayCommand>` into a zero-dependency
/// async stream polled inside GPUI's foreground executor.
fn futures_channel_bridge(
    rx: std::sync::mpsc::Receiver<TrayCommand>,
) -> (std::thread::JoinHandle<()>, TrayAsyncReceiver) {
    let (tx, receiver) = async_queue();
    let handle = std::thread::spawn(move || {
        while let Ok(cmd) = rx.recv() {
            tx.push(cmd);
        }
        tx.close();
    });
    (handle, receiver)
}

struct QueueState {
    items: std::collections::VecDeque<TrayCommand>,
    closed: bool,
    waker: Option<std::task::Waker>,
}

#[derive(Clone)]
struct TrayAsyncSender(std::sync::Arc<std::sync::Mutex<QueueState>>);

struct TrayAsyncReceiver(std::sync::Arc<std::sync::Mutex<QueueState>>);

fn async_queue() -> (TrayAsyncSender, TrayAsyncReceiver) {
    let state = std::sync::Arc::new(std::sync::Mutex::new(QueueState {
        items: std::collections::VecDeque::new(),
        closed: false,
        waker: None,
    }));
    (TrayAsyncSender(state.clone()), TrayAsyncReceiver(state))
}

impl TrayAsyncSender {
    fn push(&self, cmd: TrayCommand) {
        if let Ok(mut guard) = self.0.lock() {
            guard.items.push_back(cmd);
            if let Some(waker) = guard.waker.take() {
                waker.wake();
            }
        }
    }

    fn close(&self) {
        if let Ok(mut guard) = self.0.lock() {
            guard.closed = true;
            if let Some(waker) = guard.waker.take() {
                waker.wake();
            }
        }
    }
}

impl TrayAsyncReceiver {
    fn next(&mut self) -> impl std::future::Future<Output = Option<TrayCommand>> + '_ {
        std::future::poll_fn(|cx| {
            let mut guard = self.0.lock().unwrap();
            if let Some(item) = guard.items.pop_front() {
                return std::task::Poll::Ready(Some(item));
            }
            if guard.closed {
                return std::task::Poll::Ready(None);
            }
            guard.waker = Some(cx.waker().clone());
            std::task::Poll::Pending
        })
    }
}
