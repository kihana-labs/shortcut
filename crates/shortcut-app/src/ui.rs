//! Reusable, cozy consumer UI primitives & spring-animated widgets shared across
//! the Launcher, HUD, and Settings.

use std::sync::{Arc, OnceLock};

use gpui::{
    AnimationExt, AnyElement, ClickEvent, Div, ElementId, FontWeight, Image, ImageFormat,
    ObjectFit, SharedString, SpringAnimation, Stateful, Window, div, img, prelude::*, px, rgba,
};

use crate::icons;
use crate::motion::{
    self, SPRING_SEGMENT, SPRING_SELECTION, SPRING_TOGGLE, lerp_rgba, thumb_stretch,
};
use crate::theme::Theme;

/// Used for leader keys, paths, and literal values. Not SF Mono: macOS ships its italic face
/// without an italic flag, so the text system may pick either one on a given launch.
pub const MONO_FONT: &str = "Menlo";

/// The Kihana mark in its small-size stroke weight; `currentColor` stands in for the ink.
const KIHANA_LOGO_SVG: &str = include_str!("../../../assets/kihana-logo.svg");

fn kihana_logo_image(is_light: bool) -> Arc<Image> {
    static LIGHT: OnceLock<Arc<Image>> = OnceLock::new();
    static DARK: OnceLock<Arc<Image>> = OnceLock::new();
    let (cache, ink) = if is_light {
        (&LIGHT, "#30302C")
    } else {
        (&DARK, "#F2F1EC")
    };
    cache
        .get_or_init(|| {
            let svg = KIHANA_LOGO_SVG.replace("currentColor", ink);
            Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
        })
        .clone()
}

/// Kihana logo in the brand's ink on light surfaces and paper on dark ones.
///
/// Drawn at the SVG's own 26px size, where its fine lines land on whole pixels.
pub fn kihana_logo(t: Theme) -> AnyElement {
    img(kihana_logo_image(t.is_light))
        .size(px(26.0))
        .flex_shrink_0()
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

/// Leading glyph for launcher rows and the Settings sidebar.
///
/// Sits directly on the surface in a fixed slot so titles align; selection tints it with the
/// accent, which is the only colored signal in a row.
pub fn row_icon(token: &str, selected: bool, t: Theme) -> AnyElement {
    let icon_color = if selected { t.accent } else { t.text_muted };
    div()
        .size(px(20.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(icons::render_icon(token, 16.0, icon_color))
        .into_any_element()
}

/// Maps spelled-out key names, including those supplied by plugins, onto quieter keycap labels.
///
/// San Francisco draws `⏎` but has no `↵` or `⇥`, which would fall back to a mismatched font.
fn key_glyph(label: SharedString) -> SharedString {
    match label.as_ref() {
        "Enter" | "Return" => "⏎".into(),
        "⌘Enter" => "⌘⏎".into(),
        "Tab" => "tab".into(),
        "Esc" => "esc".into(),
        "Space" => "space".into(),
        _ => label,
    }
}

/// Small borderless keycap (e.g. `⏎`, `tab`, `⌘K`) set in the system font so modifier glyphs
/// render at their native weight.
pub fn kbd(label: impl Into<SharedString>, t: Theme) -> AnyElement {
    div()
        .h(px(20.0))
        .min_w(px(20.0))
        .px(px(5.0))
        .rounded(px(5.0))
        .bg(t.chip_bg)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.0))
        .line_height(px(14.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.text_muted)
        .whitespace_nowrap()
        .child(key_glyph(label.into()))
        .into_any_element()
}

/// Quiet label followed by its keycap, as used in footers (e.g. `Run [⏎]`).
pub fn kbd_hint(
    key: impl Into<SharedString>,
    label: impl Into<SharedString>,
    t: Theme,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(
            div()
                .text_size(px(11.5))
                .text_color(t.text_subtle)
                .whitespace_nowrap()
                .child(label.into()),
        )
        .child(kbd(key, t))
        .into_any_element()
}

/// Monospace leader-key chip rendered in launcher rows and Settings tables.
pub fn leader_badge(label: impl Into<SharedString>, emphasized: bool, t: Theme) -> AnyElement {
    div()
        .max_w_full()
        .h(px(22.0))
        .min_w(px(22.0))
        .px(px(7.0))
        .rounded(px(6.0))
        .bg(t.chip_bg)
        .flex()
        .items_center()
        .justify_center()
        .font_family(MONO_FONT)
        .text_size(px(11.5))
        .line_height(px(14.0))
        .text_color(if emphasized { t.text } else { t.text_muted })
        .truncate()
        .child(label.into())
        .into_any_element()
}

/// Small status dot used beside live hints and notices.
pub fn status_dot(color: gpui::Rgba) -> AnyElement {
    div()
        .size(px(6.0))
        .flex_shrink_0()
        .rounded_full()
        .bg(color)
        .into_any_element()
}

/// Sentence-case heading above a Settings group.
pub fn section_heading(label: impl Into<SharedString>, t: Theme) -> AnyElement {
    div()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.text_subtle)
        .child(label.into())
        .into_any_element()
}

/// Grouped Settings surface. Rows inside separate themselves with [`Theme::divider`] hairlines.
pub fn card(t: Theme) -> Div {
    div()
        .rounded(px(12.0))
        .bg(t.surface_card)
        .border_1()
        .border_color(t.divider)
        .flex()
        .flex_col()
}

/// One Settings row: a title with a supporting line on the left, its control on the right.
pub fn setting_row(
    title: impl Into<SharedString>,
    detail: impl IntoElement,
    control: impl IntoElement,
    t: Theme,
) -> Div {
    div()
        .px_4()
        .py_3()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_size(px(13.0))
                        .line_height(px(18.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text)
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(px(16.0))
                        .text_color(t.text_subtle)
                        .child(detail),
                ),
        )
        .child(div().flex_shrink_0().child(control))
}

/// Visual weight of a [`button`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonStyle {
    /// Accent-filled; at most one per pane.
    Primary,
    /// Neutral fill for everyday actions.
    Secondary,
    /// No fill until hovered.
    Ghost,
}

/// Shared Settings button. Callers attach `track_focus`, `on_click`, and any icon children.
pub fn button(
    id: impl Into<ElementId>,
    style: ButtonStyle,
    focused: bool,
    t: Theme,
) -> Stateful<Div> {
    let clear = rgba(0x00000000);
    let (bg, hover_bg, ink, hover_ink) = match style {
        ButtonStyle::Primary => (t.cta_bg, t.cta_hover, rgba(0xffffffff), rgba(0xffffffff)),
        ButtonStyle::Ghost if !focused => (clear, t.row_hover, t.text_muted, t.text),
        ButtonStyle::Secondary | ButtonStyle::Ghost => (
            t.control_fill(focused),
            t.row_selected,
            t.text_muted,
            t.text,
        ),
    };
    div()
        .id(id)
        .h(px(28.0))
        .px_3()
        .flex_shrink_0()
        .rounded(px(7.0))
        .bg(bg)
        .border_1()
        .border_color(if focused { t.focus_border } else { clear })
        .when(focused, move |d| d.shadow(t.focus_halo_shadow()))
        .flex()
        .items_center()
        .justify_center()
        .gap_1p5()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).text_color(hover_ink))
}

/// Recessed container for a text input, with the shared keyboard focus treatment.
pub fn text_well(focused: bool, t: Theme) -> Div {
    div()
        .rounded(px(8.0))
        .overflow_hidden()
        .bg(t.control_fill(focused))
        .border_1()
        .border_color(if focused { t.focus_border } else { t.divider })
        .when(focused, move |d| d.shadow(t.focus_halo_shadow()))
        .flex()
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
        .w(px(36.0))
        .h(px(22.0))
        .rounded_full()
        .when(focused, move |d| d.shadow(t.focus_halo_shadow()))
        .with_spring(
            id,
            SpringAnimation::new(SPRING_TOGGLE).to(target),
            move |track, progress| {
                // The 18px thumb rests 2px from either end and stretches slightly mid-flight.
                let thumb_w = 18.0 + thumb_stretch(progress, 3.0);
                let center_x = 11.0 + progress * 14.0;
                let thumb_left = (center_x - thumb_w * 0.5).clamp(1.5, 36.0 - 1.5 - thumb_w);

                track.bg(lerp_rgba(t.track_off, t.accent, progress)).child(
                    div()
                        .absolute()
                        .top(px(2.0))
                        .left(px(thumb_left))
                        .w(px(thumb_w))
                        .h(px(18.0))
                        .rounded_full()
                        .bg(rgba(0xffffffff))
                        .shadow(t.pill_shadows()),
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
    pub focused: bool,
}

impl SegmentedStyle {
    pub const fn tabs() -> Self {
        Self {
            segment_width: 84.0,
            height: 30.0,
            focused: false,
        }
    }

    pub const fn compact(segment_width: f32, focused: bool) -> Self {
        Self {
            segment_width,
            height: 28.0,
            focused,
        }
    }
}

/// Reusable spring-gliding segmented button group with an elevated sliding indicator pill.
pub fn segmented_control(
    indicator_id: impl Into<ElementId>,
    options: Vec<SegmentOption>,
    active_index: Option<usize>,
    style: SegmentedStyle,
    t: Theme,
) -> AnyElement {
    const PAD: f32 = 2.0;
    let seg_w = style.segment_width;
    let track_h = style.height;
    let pill_h = track_h - 2.0 - PAD * 2.0;

    let mut track = div()
        .relative()
        .h(px(track_h))
        .p(px(PAD))
        .rounded(px(8.0))
        .bg(t.control_fill(style.focused))
        .border_1()
        .border_color(if style.focused {
            t.focus_border
        } else {
            rgba(0x00000000)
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
            .rounded(px(6.0))
            .bg(if t.is_light {
                t.surface_elevated
            } else {
                t.track_off
            })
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
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .font_weight(FontWeight::MEDIUM)
            .text_xs()
            .line_height(px(14.0))
            .text_color(if is_active { t.text } else { t.text_muted })
            .cursor_pointer()
            .when(!is_active, move |d| d.hover(move |s| s.text_color(t.text)))
            .on_click(move |event, window, cx| on_click(event, window, cx))
            .child(opt.label);
        track = track.child(btn);
    }

    track.into_any_element()
}

/// Reusable spring-gliding selection capsule rendered behind list & sidebar rows.
///
/// A single neutral wash glides behind items as selection moves; it carries no outline or tint
/// so the row's own content stays the focus.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names_become_glyphs_and_other_labels_pass_through() {
        assert_eq!(key_glyph("Enter".into()).as_ref(), "⏎");
        assert_eq!(key_glyph("⌘Enter".into()).as_ref(), "⌘⏎");
        assert_eq!(key_glyph("Tab".into()).as_ref(), "tab");
        assert_eq!(key_glyph("⌘K".into()).as_ref(), "⌘K");
    }
}
