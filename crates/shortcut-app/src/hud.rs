use std::time::Duration;

use gpui::{
    App, Bounds, Context, FontWeight, Render, Window, WindowBounds, WindowKind, WindowOptions, div,
    prelude::*, px, size,
};

use crate::settings_view::AppController;
use crate::theme::Theme;

const HUD_PILL_WIDTH: f32 = 340.0;
const HUD_PILL_HEIGHT: f32 = 42.0;
const HUD_CANVAS_WIDTH: f32 = HUD_PILL_WIDTH + 28.0;
const HUD_CANVAS_HEIGHT: f32 = HUD_PILL_HEIGHT + 28.0;

struct HudPillView {
    message: String,
    is_error: bool,
}

impl Render for HudPillView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (palette, mode) = cx
            .try_global::<AppController>()
            .map(|app| (app.settings.palette, app.settings.theme))
            .unwrap_or_default();
        let t = Theme::resolve(palette, mode, window.appearance());
        let dot_color = if self.is_error { t.destructive } else { t.ready };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(HUD_PILL_WIDTH))
                    .h(px(HUD_PILL_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_2p5()
                    .px_4()
                    .rounded_full()
                    .bg(t.surface_elevated)
                    .border_1()
                    .border_color(if self.is_error {
                        t.destructive
                    } else {
                        t.border
                    })
                    .shadow(t.pill_shadows())
                    .child(
                        div()
                            .size(px(6.5))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(dot_color),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text)
                            .truncate()
                            .child(self.message.clone()),
                    ),
            )
    }
}

/// Displays a transient, non-focusing minimalist floating HUD pill at the lower center
/// of the active screen (Raycast-style) and automatically closes it.
pub fn show_floating_hud(message: String, cx: &mut App) {
    show_floating_hud_styled(message, false, cx);
}

/// Displays a floating HUD pill with either a ready or warning/error indicator dot.
pub fn show_floating_hud_styled(message: String, is_error: bool, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(HUD_CANVAS_WIDTH), px(HUD_CANVAS_HEIGHT)), cx);
    let mut options = WindowOptions::default()
        .window_bounds(WindowBounds::Windowed(bounds))
        .titlebar(None)
        .kind(WindowKind::PopUp)
        .focus(false)
        .is_resizable(false)
        .is_minimizable(false)
        .is_movable(false);

    #[cfg(target_os = "macos")]
    {
        options = options.macos_window_background(gpui::MacosWindowBackground::Transparent);
    }

    let Ok(hud_window) = cx.open_window(options, |window, cx| {
        crate::platform::configure_hud_window(
            window,
            HUD_CANVAS_WIDTH as f64,
            HUD_CANVAS_HEIGHT as f64,
            cx,
        );
        cx.new(|_| HudPillView { message, is_error })
    }) else {
        return;
    };

    let duration = if is_error {
        Duration::from_millis(3200)
    } else {
        Duration::from_millis(2200)
    };

    cx.spawn(async move |cx| {
        cx.background_executor().timer(duration).await;
        let _ = cx.update_window(hud_window.into(), |_, window, _| {
            window.remove_window();
        });
    })
    .detach();
}
