//! Crisp, mathematically centered GPU vector icons rendered directly via GPUI `canvas` + `PathBuilder`.
//!
//! Eliminates macOS Apple Color Emoji fallback (e.g. `⚙`) and inconsistent Unicode font baseline
//! drift so every icon tile, command chip, stepper button, and toolbar glyph sits dead-center
//! at any DPI.

use std::f32::consts::TAU;

use gpui::{AnyElement, Bounds, PathBuilder, Pixels, Rgba, canvas, div, point, prelude::*, px};

/// Built-in minimalist monochrome vector icons supported by the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorIcon {
    Gear,
    ArrowUpRight,
    Reload,
    Command,
    Hash,
    Bars,
    Clock,
    ChevronRight,
    ArrowLeft,
    Minus,
    Plus,
    Snippet,
    Coffee,
    Clipboard,
    Camera,
    Video,
    Window,
    Display,
    Check,
    Alert,
}

impl VectorIcon {
    /// Maps a plugin icon token or Unicode symbol onto a crisp vector icon when recognized.
    pub fn from_token(token: &str) -> Option<Self> {
        let cleaned = token.trim().trim_end_matches('\u{fe0f}').trim_end_matches('\u{fe0e}');
        match cleaned {
            "⚙" | "settings" | "gear" => Some(Self::Gear),
            "↗" | "link" | "external" => Some(Self::ArrowUpRight),
            "↻" | "reload" | "refresh" => Some(Self::Reload),
            "⌘" | "command" | "list" => Some(Self::Command),
            "#" | "hash" | "uuid" => Some(Self::Hash),
            "≡" | "bars" | "encode" | "code" => Some(Self::Bars),
            "◷" | "clock" | "time" => Some(Self::Clock),
            "›" | "chevron-right" => Some(Self::ChevronRight),
            "←" | "arrow-left" | "back" => Some(Self::ArrowLeft),
            "−" | "-" | "minus" => Some(Self::Minus),
            "+" | "plus" => Some(Self::Plus),
            "¶" | "snippet" | "text" | "doc" => Some(Self::Snippet),
            "☕" | "coffee" | "caffeinate" | "awake" => Some(Self::Coffee),
            "📋" | "clipboard" | "paste" | "cb" => Some(Self::Clipboard),
            "📷" | "camera" | "screenshot" | "capture" => Some(Self::Camera),
            "🎬" | "video" | "record" | "rec" | "movie" => Some(Self::Video),
            "🪟" | "window" | "layout" | "tile" => Some(Self::Window),
            "🖥" | "display" | "monitor" | "screen" => Some(Self::Display),
            _ => None,
        }
    }
}

/// Renders either a crisp pixel-centered GPU vector icon (for recognized symbols/tokens)
/// or an optically centered monochrome text fallback (for arbitrary third-party plugin tokens).
pub fn render_icon(token: &str, size_px: f32, color: Rgba) -> AnyElement {
    if let Some(kind) = VectorIcon::from_token(token) {
        return render_vector(kind, size_px, color);
    }

    let cleaned = token
        .trim()
        .replace('\u{fe0f}', "");
    let display = if cleaned.is_empty() {
        "·".to_string()
    } else {
        cleaned
    };

    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size_px * 0.82))
        .line_height(px(size_px))
        .text_color(color)
        .child(display)
        .into_any_element()
}

/// Renders a known [`VectorIcon`] dead-center inside a `size_px × size_px` square canvas.
pub fn render_vector(kind: VectorIcon, size_px: f32, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let stroke_w = (size_px * 0.085).clamp(1.2, 1.6);
            let mut pb = PathBuilder::stroke(px(stroke_w));
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let s = w.min(h) / 16.0;
            let ox = f32::from(bounds.origin.x) + (w - s * 16.0) * 0.5;
            let oy = f32::from(bounds.origin.y) + (h - s * 16.0) * 0.5;

            let pt = |x: f32, y: f32| point(px(ox + x * s), px(oy + y * s));

            match kind {
                VectorIcon::Gear => {
                    // Inner axle ring + outer gear ring + 8 symmetrical radial teeth centered at (8, 8)
                    add_circle(&mut pb, &pt, 8.0, 8.0, 2.25, 24);
                    add_circle(&mut pb, &pt, 8.0, 8.0, 4.75, 28);
                    for i in 0..8 {
                        let angle = (i as f32) * TAU / 8.0;
                        let (sin, cos) = angle.sin_cos();
                        pb.move_to(pt(8.0 + cos * 4.8, 8.0 + sin * 4.8));
                        pb.line_to(pt(8.0 + cos * 6.55, 8.0 + sin * 6.55));
                    }
                }
                VectorIcon::ArrowUpRight => {
                    pb.move_to(pt(4.25, 11.75));
                    pb.line_to(pt(11.75, 4.25));
                    pb.move_to(pt(5.75, 4.25));
                    pb.line_to(pt(11.75, 4.25));
                    pb.line_to(pt(11.75, 10.25));
                }
                VectorIcon::Reload => {
                    // Clean 285-degree clockwise arc + top-right arrowhead centered at (8, 8)
                    add_arc(&mut pb, &pt, (8.0, 8.0), 4.8, (-0.75, 4.15), 26);
                    let tip_angle: f32 = -0.75;
                    let tx = 8.0 + tip_angle.cos() * 4.8;
                    let ty = 8.0 + tip_angle.sin() * 4.8;
                    pb.move_to(pt(tx - 2.6, ty + 0.1));
                    pb.line_to(pt(tx + 0.2, ty + 0.1));
                    pb.line_to(pt(tx + 0.2, ty - 2.7));
                }
                VectorIcon::Command => {
                    // Balanced minimalist ⌘ command cloverleaf centered at (8, 8)
                    pb.move_to(pt(5.6, 5.6));
                    pb.line_to(pt(10.4, 5.6));
                    pb.line_to(pt(10.4, 10.4));
                    pb.line_to(pt(5.6, 10.4));
                    pb.close();

                    // Four symmetrical corner loops
                    for (cx, cy) in [(4.2, 4.2), (11.8, 4.2), (11.8, 11.8), (4.2, 11.8)] {
                        add_circle(&mut pb, &pt, cx, cy, 1.4, 16);
                    }
                }
                VectorIcon::Hash => {
                    pb.move_to(pt(6.2, 3.0));
                    pb.line_to(pt(4.8, 13.0));
                    pb.move_to(pt(11.2, 3.0));
                    pb.line_to(pt(9.8, 13.0));
                    pb.move_to(pt(3.0, 6.0));
                    pb.line_to(pt(13.0, 6.0));
                    pb.move_to(pt(2.6, 10.0));
                    pb.line_to(pt(12.6, 10.0));
                }
                VectorIcon::Bars => {
                    pb.move_to(pt(3.0, 4.5));
                    pb.line_to(pt(13.0, 4.5));
                    pb.move_to(pt(3.0, 8.0));
                    pb.line_to(pt(13.0, 8.0));
                    pb.move_to(pt(3.0, 11.5));
                    pb.line_to(pt(10.2, 11.5));
                }
                VectorIcon::Clock => {
                    add_circle(&mut pb, &pt, 8.0, 8.0, 5.5, 28);
                    pb.move_to(pt(8.0, 4.7));
                    pb.line_to(pt(8.0, 8.0));
                    pb.line_to(pt(10.6, 9.4));
                }
                VectorIcon::ChevronRight => {
                    pb.move_to(pt(6.0, 3.5));
                    pb.line_to(pt(10.5, 8.0));
                    pb.line_to(pt(6.0, 12.5));
                }
                VectorIcon::ArrowLeft => {
                    pb.move_to(pt(12.5, 8.0));
                    pb.line_to(pt(3.5, 8.0));
                    pb.move_to(pt(7.2, 4.3));
                    pb.line_to(pt(3.5, 8.0));
                    pb.line_to(pt(7.2, 11.7));
                }
                VectorIcon::Minus => {
                    pb.move_to(pt(3.5, 8.0));
                    pb.line_to(pt(12.5, 8.0));
                }
                VectorIcon::Plus => {
                    pb.move_to(pt(3.5, 8.0));
                    pb.line_to(pt(12.5, 8.0));
                    pb.move_to(pt(8.0, 3.5));
                    pb.line_to(pt(8.0, 12.5));
                }
                VectorIcon::Snippet => {
                    // Minimalist document page with 3 crisp text lines centered at (8, 8)
                    pb.move_to(pt(4.0, 2.5));
                    pb.line_to(pt(9.8, 2.5));
                    pb.line_to(pt(12.5, 5.2));
                    pb.line_to(pt(12.5, 13.5));
                    pb.line_to(pt(4.0, 13.5));
                    pb.close();
                    pb.move_to(pt(6.0, 7.2));
                    pb.line_to(pt(10.5, 7.2));
                    pb.move_to(pt(6.0, 9.6));
                    pb.line_to(pt(10.5, 9.6));
                    pb.move_to(pt(6.0, 11.7));
                    pb.line_to(pt(8.8, 11.7));
                }
                VectorIcon::Coffee => {
                    // Minimalist coffee mug + handle + two gentle steam strokes centered at (8, 8)
                    // Steam wisps
                    pb.move_to(pt(5.6, 2.7));
                    pb.line_to(pt(5.6, 4.4));
                    pb.move_to(pt(8.6, 2.3));
                    pb.line_to(pt(8.6, 4.4));
                    // Cup body (slightly tapered base)
                    pb.move_to(pt(3.0, 6.2));
                    pb.line_to(pt(11.2, 6.2));
                    pb.line_to(pt(10.6, 11.8));
                    pb.line_to(pt(9.6, 12.8));
                    pb.line_to(pt(4.6, 12.8));
                    pb.line_to(pt(3.6, 11.8));
                    pb.close();
                    // Right handle
                    pb.move_to(pt(11.1, 7.3));
                    pb.line_to(pt(12.7, 7.3));
                    pb.line_to(pt(13.3, 8.1));
                    pb.line_to(pt(13.3, 9.6));
                    pb.line_to(pt(12.6, 10.4));
                    pb.line_to(pt(10.8, 10.4));
                }
                VectorIcon::Clipboard => {
                    // Minimalist clipboard with top clip and 2 crisp lines centered at (8, 8)
                    // Top clip
                    pb.move_to(pt(6.0, 2.3));
                    pb.line_to(pt(10.0, 2.3));
                    pb.line_to(pt(10.0, 4.3));
                    pb.line_to(pt(6.0, 4.3));
                    pb.close();
                    // Board frame
                    pb.move_to(pt(5.8, 3.4));
                    pb.line_to(pt(3.8, 3.4));
                    pb.line_to(pt(3.8, 13.7));
                    pb.line_to(pt(12.2, 13.7));
                    pb.line_to(pt(12.2, 3.4));
                    pb.line_to(pt(10.2, 3.4));
                    // Content lines
                    pb.move_to(pt(5.8, 7.8));
                    pb.line_to(pt(10.2, 7.8));
                    pb.move_to(pt(5.8, 10.6));
                    pb.line_to(pt(9.0, 10.6));
                }
                VectorIcon::Camera => {
                    // Minimalist camera body with top prism bump & circular lens centered at (8, 8.6)
                    pb.move_to(pt(2.4, 5.2));
                    pb.line_to(pt(5.2, 5.2));
                    pb.line_to(pt(6.2, 3.4));
                    pb.line_to(pt(9.8, 3.4));
                    pb.line_to(pt(10.8, 5.2));
                    pb.line_to(pt(13.6, 5.2));
                    pb.line_to(pt(13.6, 12.6));
                    pb.line_to(pt(2.4, 12.6));
                    pb.close();
                    add_circle(&mut pb, &pt, 8.0, 8.8, 2.35, 24);
                }
                VectorIcon::Video => {
                    // Minimalist camcorder body + right lens cone centered at (8, 8)
                    pb.move_to(pt(2.4, 4.6));
                    pb.line_to(pt(10.0, 4.6));
                    pb.line_to(pt(10.0, 11.4));
                    pb.line_to(pt(2.4, 11.4));
                    pb.close();
                    pb.move_to(pt(10.0, 7.0));
                    pb.line_to(pt(13.6, 5.0));
                    pb.line_to(pt(13.6, 11.0));
                    pb.line_to(pt(10.0, 9.0));
                }
                VectorIcon::Window => {
                    // Minimalist tiled window frame with top bar and center split at (8, 8)
                    pb.move_to(pt(2.6, 3.2));
                    pb.line_to(pt(13.4, 3.2));
                    pb.line_to(pt(13.4, 12.8));
                    pb.line_to(pt(2.6, 12.8));
                    pb.close();
                    pb.move_to(pt(2.6, 6.0));
                    pb.line_to(pt(13.4, 6.0));
                    pb.move_to(pt(8.0, 6.0));
                    pb.line_to(pt(8.0, 12.8));
                }
                VectorIcon::Display => {
                    // Minimalist display monitor frame + stand centered at (8, 8)
                    pb.move_to(pt(2.5, 3.2));
                    pb.line_to(pt(13.5, 3.2));
                    pb.line_to(pt(13.5, 10.6));
                    pb.line_to(pt(2.5, 10.6));
                    pb.close();
                    pb.move_to(pt(8.0, 10.6));
                    pb.line_to(pt(8.0, 13.0));
                    pb.move_to(pt(5.5, 13.0));
                    pb.line_to(pt(10.5, 13.0));
                }
                VectorIcon::Check => {
                    pb.move_to(pt(3.4, 8.4));
                    pb.line_to(pt(6.6, 11.6));
                    pb.line_to(pt(12.6, 4.8));
                }
                VectorIcon::Alert => {
                    add_circle(&mut pb, &pt, 8.0, 8.0, 6.0, 28);
                    pb.move_to(pt(8.0, 4.9));
                    pb.line_to(pt(8.0, 8.7));
                    pb.move_to(pt(8.0, 10.7));
                    pb.line_to(pt(8.0, 11.2));
                }
            }

            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
    .into_any_element()
}

fn add_circle(
    pb: &mut PathBuilder,
    pt: &impl Fn(f32, f32) -> gpui::Point<Pixels>,
    cx: f32,
    cy: f32,
    r: f32,
    steps: usize,
) {
    for i in 0..=steps {
        let angle = (i as f32) * TAU / (steps as f32);
        let p = pt(cx + angle.cos() * r, cy + angle.sin() * r);
        if i == 0 {
            pb.move_to(p);
        } else {
            pb.line_to(p);
        }
    }
    pb.close();
}

fn add_arc(
    pb: &mut PathBuilder,
    pt: &impl Fn(f32, f32) -> gpui::Point<Pixels>,
    (cx, cy): (f32, f32),
    r: f32,
    (start_rad, end_rad): (f32, f32),
    steps: usize,
) {
    for i in 0..=steps {
        let t = (i as f32) / (steps as f32);
        let angle = start_rad + (end_rad - start_rad) * t;
        let p = pt(cx + angle.cos() * r, cy + angle.sin() * r);
        if i == 0 {
            pb.move_to(p);
        } else {
            pb.line_to(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_plugin_icon_tokens_and_strips_emoji_variation_selectors() {
        assert_eq!(VectorIcon::from_token("⚙"), Some(VectorIcon::Gear));
        assert_eq!(VectorIcon::from_token("⚙️"), Some(VectorIcon::Gear));
        assert_eq!(VectorIcon::from_token("↗"), Some(VectorIcon::ArrowUpRight));
        assert_eq!(VectorIcon::from_token("↻"), Some(VectorIcon::Reload));
        assert_eq!(VectorIcon::from_token("⌘"), Some(VectorIcon::Command));
        assert_eq!(VectorIcon::from_token("#"), Some(VectorIcon::Hash));
        assert_eq!(VectorIcon::from_token("≡"), Some(VectorIcon::Bars));
        assert_eq!(VectorIcon::from_token("◷"), Some(VectorIcon::Clock));
        assert_eq!(VectorIcon::from_token("☕"), Some(VectorIcon::Coffee));
        assert_eq!(VectorIcon::from_token("☕️"), Some(VectorIcon::Coffee));
        assert_eq!(VectorIcon::from_token("coffee"), Some(VectorIcon::Coffee));
        assert_eq!(VectorIcon::from_token("clipboard"), Some(VectorIcon::Clipboard));
        assert_eq!(VectorIcon::from_token("📋"), Some(VectorIcon::Clipboard));
        assert_eq!(VectorIcon::from_token("camera"), Some(VectorIcon::Camera));
        assert_eq!(VectorIcon::from_token("video"), Some(VectorIcon::Video));
        assert_eq!(VectorIcon::from_token("window"), Some(VectorIcon::Window));
        assert_eq!(VectorIcon::from_token("display"), Some(VectorIcon::Display));
        assert_eq!(VectorIcon::from_token("★"), None);
    }
}
