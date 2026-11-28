use std::time::Duration;

use gpui::{
    App, Bounds, Context, FontWeight, Render, Window, WindowBounds, WindowKind, WindowOptions, div,
    prelude::*, px, size,
};

use crate::settings_view::AppController;
use crate::theme::Theme;

const HUD_WIDTH: f32 = 296.0;
const HUD_HEIGHT: f32 = 42.0;

struct HudPillView {
    message: String,
}

impl Render for HudPillView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (palette, mode) = cx
            .try_global::<AppController>()
            .map(|app| (app.settings.palette, app.settings.theme))
            .unwrap_or_default();
        let t = Theme::resolve(palette, mode, window.appearance());
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .gap_2p5()
            .px_4()
            .rounded_full()
            .bg(t.surface_elevated)
            .border_1()
            .border_color(t.border)
            .shadow(t.pill_shadows())
            .child(
                div()
                    .size(px(6.5))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(t.ready),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text)
                    .truncate()
                    .child(self.message.clone()),
            )
    }
}

/// Displays a transient, non-focusing minimalist floating HUD pill at the lower center
/// of the active screen (Raycast-style) and automatically closes it after 1.5s.
pub fn show_floating_hud(message: String, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(HUD_WIDTH), px(HUD_HEIGHT)), cx);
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
        crate::platform::configure_hud_window(window, HUD_WIDTH as f64, HUD_HEIGHT as f64, cx);
        cx.new(|_| HudPillView { message })
    }) else {
        return;
    };

    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(1500))
            .await;
        let _ = cx.update_window(hud_window.into(), |_, window, _| {
            window.remove_window();
        });
    })
    .detach();
}
