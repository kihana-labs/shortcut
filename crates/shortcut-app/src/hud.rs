use std::time::Duration;

use gpui::{
    App, Bounds, Context, FontWeight, Render, Window, WindowBounds, WindowKind, WindowOptions, div,
    prelude::*, px, size,
};

use crate::icons::{self, VectorIcon};
use crate::settings_view::AppController;
use crate::theme::Theme;

/// The pill hugs its message and truncates beyond this width.
const HUD_PILL_MAX_WIDTH: f32 = 380.0;
const HUD_PILL_HEIGHT: f32 = 38.0;
/// Transparent margin around the pill that leaves room for its soft shadow.
const HUD_SHADOW_PAD: f32 = 28.0;
const HUD_CANVAS_WIDTH: f32 = HUD_PILL_MAX_WIDTH + HUD_SHADOW_PAD * 2.0;
const HUD_CANVAS_HEIGHT: f32 = HUD_PILL_HEIGHT + HUD_SHADOW_PAD * 2.0;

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
        let (icon, icon_color) = if self.is_error {
            (VectorIcon::Alert, t.destructive)
        } else {
            (VectorIcon::Check, t.accent)
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .max_w(px(HUD_PILL_MAX_WIDTH))
                    .h(px(HUD_PILL_HEIGHT))
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3p5()
                    .pr_4()
                    .rounded_full()
                    .bg(t.surface_elevated)
                    .border_1()
                    .border_color(t.border)
                    .shadow(t.hud_shadows())
                    .child(icons::render_vector(icon, 14.0, icon_color))
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(13.0))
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

/// Displays a floating HUD pill with either a success check or an error glyph.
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
