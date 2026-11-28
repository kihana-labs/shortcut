//! Reusable, cozy consumer UI primitives & spring-animated widgets shared across
//! the Launcher, HUD, and Settings.

use std::sync::{Arc, OnceLock};

use gpui::{
    AnimationExt, AnyElement, BoxShadow, ClickEvent, ElementId, FontWeight, Image, ImageFormat,
    ObjectFit, SharedString, SpringAnimation, Window, div, img, point, prelude::*, px, rgba,
};

use crate::icons;
use crate::motion::{
    self, SPRING_SEGMENT, SPRING_SELECTION, SPRING_TOGGLE, lerp_rgba, thumb_stretch,
};
use crate::theme::Theme;

/// Monospace font family used for leader keys, shortcut keycaps, versions, and tabular badges.
pub const MONO_FONT: &str = "Menlo";

const KIANA_AVATAR_PNG: &[u8] = include_bytes!("../../../assets/avatar.png");
const KIANA_MARK_DARK_PNG: &[u8] = include_bytes!("../../../assets/kiana-mark-dark.png");
const KIANA_MARK_LIGHT_PNG: &[u8] = include_bytes!("../../../assets/kiana-mark-light.png");

fn kiana_avatar_image() -> Arc<Image> {
    static CACHE: OnceLock<Arc<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, KIANA_AVATAR_PNG.to_vec())))
        .clone()
}

fn kiana_mark_image(is_light: bool) -> Arc<Image> {
    static DARK_CACHE: OnceLock<Arc<Image>> = OnceLock::new();
    static LIGHT_CACHE: OnceLock<Arc<Image>> = OnceLock::new();
    if is_light {
        LIGHT_CACHE
            .get_or_init(|| {
                Arc::new(Image::from_bytes(
                    ImageFormat::Png,
                    KIANA_MARK_LIGHT_PNG.to_vec(),
                ))
            })
            .clone()
    } else {
        DARK_CACHE
            .get_or_init(|| {
                Arc::new(Image::from_bytes(
                    ImageFormat::Png,
                    KIANA_MARK_DARK_PNG.to_vec(),
                ))
            })
            .clone()
    }
}

/// Minimalist monochrome Kiana silhouette matching the macOS menu bar tray icon,
/// automatically tinted for Light and Dark modes.
pub fn kiana_mark(size_px: f32, t: Theme) -> AnyElement {
    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            img(kiana_mark_image(t.is_light))
                .w_full()
                .h_full()
                .object_fit(ObjectFit::Contain),
        )
        .into_any_element()
}

/// Crisp rounded-squircle portrait of Kiana for subtle, warm brand presence in the launcher & Settings.
pub fn kiana_avatar(size_px: f32, t: Theme) -> AnyElement {
    let radius = (size_px * 0.30).clamp(5.0, 10.0);
    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .rounded(px(radius))
        .overflow_hidden()
        .border_1()
        .border_color(t.border)
        .shadow(vec![BoxShadow {
            color: rgba(0x00000044).into(),
            offset: point(px(0.0), px(1.5)),
            blur_radius: px(4.0),
            spread_radius: px(0.0),
            inset: false,
        }])
        .child(
            img(kiana_avatar_image())
                .w_full()
                .h_full()
                .rounded(px((radius - 1.0).max(0.0)))
                .object_fit(ObjectFit::Cover),
        )
        .into_any_element()
}

/// Uniform 26×26 rounded icon tile used across launcher result rows and plugin list rows.
///
/// Renders recognized icon tokens as pixel-centered GPU vector paths with a warm peach glow
/// when selected, and optically centers arbitrary fallbacks.
pub fn icon_tile(token: &str, selected: bool, t: Theme) -> AnyElement {
    let icon_color = if selected { t.accent } else { t.text_muted };
    div()
        .w(px(26.0))
        .h(px(26.0))
        .flex_shrink_0()
        .rounded(px(8.0))
        .bg(if selected { t.accent_soft } else { t.chip_bg })
        .border_1()
        .border_color(if selected {
            t.accent_border
        } else {
            t.divider
        })
        .flex()
        .items_center()
        .justify_center()
        .child(icons::render_icon(token, 13.5, icon_color))
        .into_any_element()
}

/// Tactile micro-keycap pill (e.g. `Enter`, `Tab`, `Esc`, `⌘N`) with soft warm bevel.
pub fn kbd(label: impl Into<SharedString>, t: Theme) -> AnyElement {
    div()
        .h(px(20.0))
        .min_w(px(20.0))
        .px_1p5()
        .rounded(px(6.0))
        .bg(t.chip_bg)
        .border_1()
        .border_color(t.chip_border)
        .shadow(t.keycap_shadows())
        .flex()
        .items_center()
        .justify_center()
        .font_family(MONO_FONT)
        .text_size(px(10.5))
        .line_height(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.text_muted)
        .whitespace_nowrap()
        .child(label.into())
        .into_any_element()
}

/// Keycap + quiet descriptive label pair used in footers (e.g. `[Enter] Run`).
pub fn kbd_hint(
    key: impl Into<SharedString>,
    label: impl Into<SharedString>,
    t: Theme,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(kbd(key, t))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(t.text_subtle)
                .whitespace_nowrap()
                .child(label.into()),
        )
        .into_any_element()
}

/// Monospace leader-key pill rendered in launcher rows and Settings tables.
pub fn leader_badge(label: impl Into<SharedString>, emphasized: bool, t: Theme) -> AnyElement {
    div()
        .max_w_full()
        .h(px(22.0))
        .px_2()
        .rounded(px(7.0))
        .bg(if emphasized { t.accent_soft } else { t.chip_bg })
        .border_1()
        .border_color(if emphasized {
            t.accent_border
        } else {
            t.chip_border
        })
        .shadow(t.keycap_shadows())
        .flex()
        .items_center()
        .font_family(MONO_FONT)
        .text_size(px(11.0))
        .line_height(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if emphasized { t.accent } else { t.text_muted })
        .truncate()
        .child(label.into())
        .into_any_element()
}

/// Warm, friendly sentence-case section heading for Settings groups.
pub fn section_eyebrow(label: impl Into<SharedString>, t: Theme) -> AnyElement {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text_muted)
        .child(label.into())
        .into_any_element()
}

/// Reusable spring-animated pill toggle switch with organic mid-flight stretch & smooth color morph.
pub fn toggle_switch(
    id: impl Into<ElementId>,
    checked: bool,
    focused: bool,
    t: Theme,
) -> AnyElement {
    let target = if checked { 1.0f32 } else { 0.0f32 };

    div()
        .relative()
        .w(px(40.0))
        .h(px(23.0))
        .rounded_full()
        .border_1()
        .when(focused, move |d| d.shadow(t.focus_halo_shadow()))
        .with_spring(
            id,
            SpringAnimation::new(SPRING_TOGGLE).to(target),
            move |track, progress| {
                let track_bg = lerp_rgba(t.surface_sunken, t.ready_track, progress);
                let track_border = if focused {
                    t.focus_border
                } else {
                    lerp_rgba(t.chip_border, t.ready_border, progress)
                };
                let thumb_bg = lerp_rgba(t.thumb_off, t.thumb_on, progress);

                // Inner box is 38×21 (40×23 minus 1px border on each side).
                // Thumb base size is 17×17, resting at x=2 (off) and x=19 (on).
                let stretch = thumb_stretch(progress, 3.0);
                let thumb_w = 17.0 + stretch;
                let center_x = 10.5 + progress * 17.0;
                let thumb_left = (center_x - thumb_w * 0.5).clamp(1.5, 38.0 - 1.5 - thumb_w);

                track
                    .bg(track_bg)
                    .border_color(track_border)
                    .child(
                        div()
                            .absolute()
                            .top(px(2.0))
                            .left(px(thumb_left))
                            .w(px(thumb_w))
                            .h(px(17.0))
                            .rounded_full()
                            .bg(thumb_bg)
                            .shadow(vec![
                                BoxShadow {
                                    color: rgba(0x00000044).into(),
                                    offset: point(px(0.0), px(1.0)),
                                    blur_radius: px(3.0),
                                    spread_radius: px(0.0),
                                    inset: false,
                                },
                                BoxShadow {
                                    color: rgba(0xffffff44).into(),
                                    offset: point(px(0.0), px(1.0)),
                                    blur_radius: px(0.0),
                                    spread_radius: px(0.0),
                                    inset: true,
                                },
                            ]),
                    )
            },
        )
        .into_any_element()
}

type ClickCallback = Box<dyn Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static>;

/// Configuration for a single option inside [`segmented_control`].
pub struct SegmentOption {
    pub id: ElementId,
    pub label: SharedString,
    pub on_click: ClickCallback,
}

impl SegmentOption {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            on_click: Box::new(on_click),
        }
    }
}

/// Visual layout parameters for [`segmented_control`].
#[derive(Clone, Copy)]
pub struct SegmentedStyle {
    pub segment_width: f32,
    pub height: f32,
    pub monospace: bool,
    pub pill: bool,
    pub focused: bool,
}

impl SegmentedStyle {
    pub const fn tabs() -> Self {
        Self {
            segment_width: 80.0,
            height: 32.0,
            monospace: false,
            pill: true,
            focused: false,
        }
    }

    pub const fn compact_mono(segment_width: f32, focused: bool) -> Self {
        Self {
            segment_width,
            height: 29.0,
            monospace: true,
            pill: false,
            focused,
        }
    }

    pub const fn compact_text(segment_width: f32, focused: bool) -> Self {
        Self {
            segment_width,
            height: 29.0,
            monospace: false,
            pill: false,
            focused,
        }
    }
}

/// Reusable spring-gliding segmented button group with warm elevated sliding indicator pill.
pub fn segmented_control(
    indicator_id: impl Into<ElementId>,
    options: Vec<SegmentOption>,
    active_index: Option<usize>,
    style: SegmentedStyle,
    t: Theme,
) -> AnyElement {
    const PAD: f32 = 3.0;
    let seg_w = style.segment_width;
    let track_h = style.height;
    let pill_h = track_h - 2.0 - PAD * 2.0;
    let track_radius = if style.pill { track_h * 0.5 } else { 10.0 };
    let pill_radius = if style.pill { pill_h * 0.5 } else { 7.0 };

    let mut track = div()
        .relative()
        .h(px(track_h))
        .p(px(PAD))
        .rounded(px(track_radius))
        .bg(t.surface_sunken)
        .border_1()
        .border_color(if style.focused {
            t.focus_border
        } else {
            t.divider
        })
        .when(style.focused, move |d| d.shadow(t.focus_halo_shadow()))
        .flex()
        .items_center();

    if let Some(active) = active_index {
        let pill = div()
            .absolute()
            .top(px(PAD))
            .w(px(seg_w))
            .h(px(pill_h))
            .rounded(px(pill_radius))
            .bg(t.surface_elevated)
            .border_1()
            .border_color(t.chip_border)
            .shadow(t.pill_shadows())
            .with_spring(
                indicator_id,
                SpringAnimation::new(SPRING_SEGMENT).to(active as f32),
                move |el, idx_pos| el.left(px(PAD + idx_pos * seg_w)),
            );
        track = track.child(pill);
    }

    for (idx, opt) in options.into_iter().enumerate() {
        let is_active = active_index == Some(idx);
        let on_click = opt.on_click;
        let btn = div()
            .id(opt.id)
            .w(px(seg_w))
            .h_full()
            .rounded(px(pill_radius))
            .flex()
            .items_center()
            .justify_center()
            .font_weight(FontWeight::MEDIUM)
            .when(style.monospace, |d| {
                d.font_family(MONO_FONT)
                    .text_size(px(11.0))
                    .line_height(px(13.0))
            })
            .when(!style.monospace, |d| d.text_xs().line_height(px(14.0)))
            .text_color(if is_active { t.text } else { t.text_muted })
            .cursor_pointer()
            .when(!is_active, move |d| d.hover(move |s| s.text_color(t.text)))
            .on_click(move |event, window, cx| on_click(event, window, cx))
            .child(opt.label);
        track = track.child(btn);
    }

    track.into_any_element()
}

/// Reusable spring-gliding frosted selection capsule rendered behind list & sidebar rows.
///
/// Replaces detached sidebars/rails with a single continuous, theme-tinted pill that glides
/// fluidly behind items as selection moves.
pub fn animated_selection_highlight(
    id: impl Into<ElementId>,
    active_index: usize,
    row_height: f32,
    row_gap: f32,
    corner_radius: f32,
    t: Theme,
) -> AnyElement {
    let target_y = (active_index as f32) * (row_height + row_gap);

    div()
        .absolute()
        .left_0()
        .right_0()
        .h(px(row_height))
        .rounded(px(corner_radius))
        .bg(t.row_selected)
        .border_1()
        .border_color(t.selected_border)
        .shadow(vec![t.top_specular_shadow()])
        .with_spring(
            id,
            SpringAnimation::new(SPRING_SELECTION).to(target_y),
            |el, y| el.top(px(y)),
        )
        .into_any_element()
}

/// Wraps a floating overlay (Action Panel, editor sub-view, etc.) in a gentle mount spring
/// that rises 5px and fades in cleanly using `SPRING_POPOVER`.
pub fn with_popover_entrance<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
) -> AnyElement {
    element
        .with_spring(
            id,
            SpringAnimation::new(motion::SPRING_POPOVER)
                .to(1.0f32)
                .from(0.0f32),
            |el, p| {
                let opacity = p.clamp(0.0, 1.0);
                let dy = (1.0 - p) * 5.0;
                el.opacity(opacity).mt(px(dy))
            },
        )
        .into_any_element()
}
