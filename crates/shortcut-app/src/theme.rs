use gpui::{BoxShadow, Hsla, Rgba, WindowAppearance, hsla, point, px, rgba};
use shortcut_core::{ThemeMode, ThemePalette};

/// Complete visual design token set resolved from a curated Nippon Colors [`ThemePalette`]
/// and [`ThemeMode`] (`System` | `Light` | `Dark`).
#[derive(Clone, Copy)]
pub struct Theme {
    pub is_light: bool,
    /// Primary Settings window canvas.
    pub canvas: Rgba,
    /// Recessed chrome for headers, sidebar rails, and footers.
    pub chrome: Rgba,
    /// Subtle tinted strip for table headers and launcher footer wells.
    pub table_header: Rgba,
    /// Sunken track / recessed text-input well.
    pub surface_sunken: Rgba,
    /// Primary floating launcher shell surface.
    pub surface: Rgba,
    /// Card and table surface inside Settings.
    pub surface_card: Rgba,
    /// Elevated popover, action panel, HUD, and active segmented pill surface.
    pub surface_elevated: Rgba,
    /// Active / selected row highlight wash.
    pub row_selected: Rgba,
    /// Delicate border around selected rows.
    pub selected_border: Rgba,
    /// Soft pointer hover highlight wash.
    pub row_hover: Rgba,
    /// Barely-there zebra stripe tint on alternating table rows.
    pub row_stripe: Rgba,
    /// Crisp outer frame hairline border.
    pub border: Rgba,
    /// Subtle interior separator hairline.
    pub divider: Rgba,
    /// Directional top-edge specular sheen.
    pub specular: Rgba,
    /// Primary high-contrast ink.
    pub text: Rgba,
    /// Secondary balanced ink (subtitles, descriptions, labels).
    pub text_muted: Rgba,
    /// Quietest ink (placeholders, table headers, hint copy).
    pub text_subtle: Rgba,
    /// Subtle chip / keycap background.
    pub chip_bg: Rgba,
    /// Elevated chip / keycap border.
    pub chip_border: Rgba,
    /// Primary Nippon accent ink (selection rail, active icons, emphasized leader keycaps).
    pub accent: Rgba,
    /// Soft tinted wash for selected icons and active inline command chips.
    pub accent_soft: Rgba,
    /// Delicate hairline border for accented chips & tiles.
    pub accent_border: Rgba,
    /// Keyboard focus ring border.
    pub focus_border: Rgba,
    /// Soft outer focus halo color.
    pub focus_halo: Rgba,
    /// Primary CTA button fill.
    pub cta_bg: Rgba,
    /// Primary CTA hover fill.
    pub cta_hover: Rgba,
    /// Delicate luminous hairline border around primary CTA pills.
    pub cta_border: Rgba,
    /// Primary CTA ink.
    pub cta_text: Rgba,
    /// Active / ready status indicator harmonized with the chosen Nippon theme.
    pub ready: Rgba,
    /// Enabled toggle switch track fill (harmonized with the chosen theme).
    pub ready_track: Rgba,
    /// Enabled toggle switch track border.
    pub ready_border: Rgba,
    /// Toggle thumb color when Off.
    pub thumb_off: Rgba,
    /// Toggle thumb color when On.
    pub thumb_on: Rgba,
    /// Pending status indicator (Kuchinashi honey gold).
    pub pending: Rgba,
    /// Destructive action ink (Karakurenai / Sango soft coral).
    pub destructive: Rgba,
    /// Subtle destructive hover wash.
    pub destructive_hover: Rgba,
    /// Caret color.
    pub caret: Hsla,
}

/// Preview swatch colors for the Settings Theme Palette selector cards.
#[derive(Clone, Copy)]
pub struct PaletteSwatch {
    pub accent: Rgba,
    pub surface_preview: Rgba,
    pub subtitle: &'static str,
}

impl Theme {
    /// Resolves the concrete Light or Dark theme for a given palette, mode, and OS appearance.
    pub fn resolve(palette: ThemePalette, mode: ThemeMode, appearance: WindowAppearance) -> Self {
        let is_light = match mode {
            ThemeMode::Light => true,
            ThemeMode::Dark => false,
            ThemeMode::System => matches!(
                appearance,
                WindowAppearance::Light | WindowAppearance::VibrantLight
            ),
        };
        if is_light {
            Self::light_for(palette)
        } else {
            Self::dark_for(palette)
        }
    }

    /// Returns the visual swatch metadata shown inside Settings → General → Palette cards.
    pub fn swatch(palette: ThemePalette, is_light: bool) -> PaletteSwatch {
        match (palette, is_light) {
            (ThemePalette::Sora, false) => PaletteSwatch {
                accent: rgba(0x58b2dcff),
                surface_preview: rgba(0x161b20ff),
                subtitle: "Sky Blue",
            },
            (ThemePalette::Sora, true) => PaletteSwatch {
                accent: rgba(0x2b8cb8ff),
                surface_preview: rgba(0xeaf2f7ff),
                subtitle: "Sky Blue",
            },
            (ThemePalette::Wakatake, false) => PaletteSwatch {
                accent: rgba(0x5dac81ff),
                surface_preview: rgba(0x151c18ff),
                subtitle: "Young Bamboo",
            },
            (ThemePalette::Wakatake, true) => PaletteSwatch {
                accent: rgba(0x3a8860ff),
                surface_preview: rgba(0xeaf3edff),
                subtitle: "Young Bamboo",
            },
            (ThemePalette::Fuji, false) => PaletteSwatch {
                accent: rgba(0x9b91d4ff),
                surface_preview: rgba(0x181722ff),
                subtitle: "Wisteria",
            },
            (ThemePalette::Fuji, true) => PaletteSwatch {
                accent: rgba(0x6d61abff),
                surface_preview: rgba(0xf0eef8ff),
                subtitle: "Wisteria",
            },
            (ThemePalette::Kohaku, false) => PaletteSwatch {
                accent: rgba(0xe0a458ff),
                surface_preview: rgba(0x1c1915ff),
                subtitle: "Golden Amber",
            },
            (ThemePalette::Kohaku, true) => PaletteSwatch {
                accent: rgba(0xb87a2eff),
                surface_preview: rgba(0xf6efe4ff),
                subtitle: "Golden Amber",
            },
        }
    }

    fn dark_for(palette: ThemePalette) -> Self {
        match palette {
            // 空 (Sora) — Crisp Japanese Sky (#58B2DC / 縹 Hanada) on serene Sumi slate
            ThemePalette::Sora => Self {
                is_light: false,
                canvas: rgba(0x12161bff),
                chrome: rgba(0x0e1116ff),
                table_header: rgba(0x161b21ff),
                surface_sunken: rgba(0x0c0f13ff),
                surface: rgba(0x171c22f7),
                surface_card: rgba(0x1b2128ff),
                surface_elevated: rgba(0x232b34fa),
                row_selected: rgba(0x58b2dc1a),
                selected_border: rgba(0x58b2dc3d),
                row_hover: rgba(0xe6f4fb0c),
                row_stripe: rgba(0xe6f4fb05),
                border: rgba(0xe4f1fa20),
                divider: rgba(0xe4f1fa12),
                specular: rgba(0xe8f5ff1a),
                text: rgba(0xf2f6faff),
                text_muted: rgba(0x9cafbeff),
                text_subtle: rgba(0x667887ff),
                chip_bg: rgba(0xe4f1fa0e),
                chip_border: rgba(0xe4f1fa1c),
                accent: rgba(0x64b9e0ff),
                accent_soft: rgba(0x58b2dc22),
                accent_border: rgba(0x58b2dc52),
                focus_border: rgba(0x64b9e09e),
                focus_halo: rgba(0x58b2dc24),
                cta_bg: rgba(0x27698bff),
                cta_hover: rgba(0x317a9fff),
                cta_border: rgba(0x7ac8ec4d),
                cta_text: rgba(0xf3f9fdff),
                ready: rgba(0x64b9e0ff),
                ready_track: rgba(0x58b2dc4d),
                ready_border: rgba(0x64b9e08c),
                thumb_off: rgba(0x9cafbeff),
                thumb_on: rgba(0xf2f6faff),
                pending: rgba(0xdcb064e0),
                destructive: rgba(0xdc767cff),
                destructive_hover: rgba(0xdc767c1e),
                caret: hsla(199.0 / 360.0, 0.66, 0.64, 1.0),
            },
            // 若竹 (Wakatake) — Serene Young Bamboo (#5DAC81 / 常磐 Tokiwa) on ink-moss Sumi
            ThemePalette::Wakatake => Self {
                is_light: false,
                canvas: rgba(0x121614ff),
                chrome: rgba(0x0e1210ff),
                table_header: rgba(0x161b18ff),
                surface_sunken: rgba(0x0c100eff),
                surface: rgba(0x171c19f7),
                surface_card: rgba(0x1c221fff),
                surface_elevated: rgba(0x232c27fa),
                row_selected: rgba(0x5dac811c),
                selected_border: rgba(0x5dac813d),
                row_hover: rgba(0xe8f7ee0c),
                row_stripe: rgba(0xe8f7ee05),
                border: rgba(0xe6f4ec20),
                divider: rgba(0xe6f4ec12),
                specular: rgba(0xeefcf418),
                text: rgba(0xf2f7f4ff),
                text_muted: rgba(0x9cb0a4ff),
                text_subtle: rgba(0x65786dff),
                chip_bg: rgba(0xe6f4ec0e),
                chip_border: rgba(0xe6f4ec1c),
                accent: rgba(0x68b98eff),
                accent_soft: rgba(0x5dac8124),
                accent_border: rgba(0x5dac8154),
                focus_border: rgba(0x68b98e9e),
                focus_halo: rgba(0x5dac8124),
                cta_bg: rgba(0x2a694bff),
                cta_hover: rgba(0x347c59ff),
                cta_border: rgba(0x7ccca04d),
                cta_text: rgba(0xf2faf5ff),
                ready: rgba(0x68b98eff),
                ready_track: rgba(0x5dac814d),
                ready_border: rgba(0x68b98e8c),
                thumb_off: rgba(0x9cb0a4ff),
                thumb_on: rgba(0xf2f7f4ff),
                pending: rgba(0xdcb064e0),
                destructive: rgba(0xdc7874ff),
                destructive_hover: rgba(0xdc78741e),
                caret: hsla(148.0 / 360.0, 0.38, 0.58, 1.0),
            },
            // 藤 (Fuji) — Refined Twilight Wisteria (#9B91D4 / 桔梗 Kikyo) on midnight Sumi
            ThemePalette::Fuji => Self {
                is_light: false,
                canvas: rgba(0x14141bff),
                chrome: rgba(0x101016ff),
                table_header: rgba(0x181721ff),
                surface_sunken: rgba(0x0e0e14ff),
                surface: rgba(0x191822f7),
                surface_card: rgba(0x1f1e2aff),
                surface_elevated: rgba(0x282636fa),
                row_selected: rgba(0x9b91d41c),
                selected_border: rgba(0x9b91d43e),
                row_hover: rgba(0xeeecfa0c),
                row_stripe: rgba(0xeeecfa05),
                border: rgba(0xeeecfa20),
                divider: rgba(0xeeecfa12),
                specular: rgba(0xf2f0ff1a),
                text: rgba(0xf4f3faff),
                text_muted: rgba(0xa5a2baff),
                text_subtle: rgba(0x6e6b84ff),
                chip_bg: rgba(0xeeecfa0e),
                chip_border: rgba(0xeeecfa1c),
                accent: rgba(0xa399dcff),
                accent_soft: rgba(0x9b91d424),
                accent_border: rgba(0x9b91d456),
                focus_border: rgba(0xa399dc9e),
                focus_halo: rgba(0x9b91d426),
                cta_bg: rgba(0x554b8cff),
                cta_hover: rgba(0x655aa3ff),
                cta_border: rgba(0xb7aff04d),
                cta_text: rgba(0xf6f5fdff),
                ready: rgba(0xa399dcff),
                ready_track: rgba(0x9b91d44d),
                ready_border: rgba(0xa399dc8c),
                thumb_off: rgba(0xa5a2baff),
                thumb_on: rgba(0xf4f3faff),
                pending: rgba(0xdcb064e0),
                destructive: rgba(0xdc7684ff),
                destructive_hover: rgba(0xdc76841e),
                caret: hsla(249.0 / 360.0, 0.48, 0.73, 1.0),
            },
            // 琥珀 (Kohaku) — Golden Amber (#E0A458 / 朽葉 Kuchiba) on warm neutral Sumi ink
            ThemePalette::Kohaku => Self {
                is_light: false,
                canvas: rgba(0x161513ff),
                chrome: rgba(0x12110fff),
                table_header: rgba(0x1b1916ff),
                surface_sunken: rgba(0x0f0e0cff),
                surface: rgba(0x1c1a17f7),
                surface_card: rgba(0x22201cff),
                surface_elevated: rgba(0x2c2923fa),
                row_selected: rgba(0xe0a4581a),
                selected_border: rgba(0xe0a4583c),
                row_hover: rgba(0xfaf5eb0c),
                row_stripe: rgba(0xfaf5eb05),
                border: rgba(0xfaf5eb20),
                divider: rgba(0xfaf5eb12),
                specular: rgba(0xfff9ee18),
                text: rgba(0xfaf7f0ff),
                text_muted: rgba(0xb3aa9cff),
                text_subtle: rgba(0x7a7266ff),
                chip_bg: rgba(0xfaf5eb0e),
                chip_border: rgba(0xfaf5eb1c),
                accent: rgba(0xe2a85eff),
                accent_soft: rgba(0xe0a45822),
                accent_border: rgba(0xe0a45852),
                focus_border: rgba(0xe2a85e9e),
                focus_halo: rgba(0xe0a45824),
                cta_bg: rgba(0x8f5f25ff),
                cta_hover: rgba(0xa46e2dff),
                cta_border: rgba(0xebb9764d),
                cta_text: rgba(0xfcf8f0ff),
                ready: rgba(0xe2a85eff),
                ready_track: rgba(0xe0a4584d),
                ready_border: rgba(0xe2a85e8c),
                thumb_off: rgba(0xb3aa9cff),
                thumb_on: rgba(0xfaf7f0ff),
                pending: rgba(0xdcb064e0),
                destructive: rgba(0xdc766eff),
                destructive_hover: rgba(0xdc766e1e),
                caret: hsla(34.0 / 360.0, 0.68, 0.63, 1.0),
            },
        }
    }

    fn light_for(palette: ThemePalette) -> Self {
        match palette {
            // 空 (Sora Light) — Crisp Sky Blue on airy Shironeri silk
            ThemePalette::Sora => Self {
                is_light: true,
                canvas: rgba(0xf3f6f9ff),
                chrome: rgba(0xeaeff4ff),
                table_header: rgba(0xf0f4f8ff),
                surface_sunken: rgba(0xe1e8efff),
                surface: rgba(0xfcfdfef8),
                surface_card: rgba(0xffffffff),
                surface_elevated: rgba(0xfffffffa),
                row_selected: rgba(0x2b82ad16),
                selected_border: rgba(0x2b82ad38),
                row_hover: rgba(0x1a28360a),
                row_stripe: rgba(0x1a283605),
                border: rgba(0x1a283620),
                divider: rgba(0x1a283614),
                specular: rgba(0xffffffcc),
                text: rgba(0x18222bff),
                text_muted: rgba(0x566775ff),
                text_subtle: rgba(0x8393a1ff),
                chip_bg: rgba(0x1a28360a),
                chip_border: rgba(0x1a28361a),
                accent: rgba(0x2b82adff),
                accent_soft: rgba(0x2b82ad18),
                accent_border: rgba(0x2b82ad48),
                focus_border: rgba(0x2b82adb3),
                focus_halo: rgba(0x2b82ad22),
                cta_bg: rgba(0x2b82adff),
                cta_hover: rgba(0x237198ff),
                cta_border: rgba(0x1c5c7d44),
                cta_text: rgba(0xffffffff),
                ready: rgba(0x2b82adff),
                ready_track: rgba(0x3a91bcff),
                ready_border: rgba(0x23719866),
                thumb_off: rgba(0xffffffff),
                thumb_on: rgba(0xffffffff),
                pending: rgba(0xb57c24ff),
                destructive: rgba(0xbe4a50ff),
                destructive_hover: rgba(0xbe4a5016),
                caret: hsla(200.0 / 360.0, 0.60, 0.42, 1.0),
            },
            // 若竹 (Wakatake Light) — Kyoto Bamboo on crisp Shironeri
            ThemePalette::Wakatake => Self {
                is_light: true,
                canvas: rgba(0xf3f7f4ff),
                chrome: rgba(0xe9f0ebff),
                table_header: rgba(0xedf4efff),
                surface_sunken: rgba(0xdfe9e2ff),
                surface: rgba(0xfcfefdf8),
                surface_card: rgba(0xffffffff),
                surface_elevated: rgba(0xfffffffa),
                row_selected: rgba(0x367e5916),
                selected_border: rgba(0x367e5938),
                row_hover: rgba(0x182b200a),
                row_stripe: rgba(0x182b2005),
                border: rgba(0x182b2020),
                divider: rgba(0x182b2014),
                specular: rgba(0xffffffcc),
                text: rgba(0x18241dff),
                text_muted: rgba(0x556b5eff),
                text_subtle: rgba(0x82968aff),
                chip_bg: rgba(0x182b200a),
                chip_border: rgba(0x182b201a),
                accent: rgba(0x367e59ff),
                accent_soft: rgba(0x367e5918),
                accent_border: rgba(0x367e5948),
                focus_border: rgba(0x367e59b3),
                focus_halo: rgba(0x367e5922),
                cta_bg: rgba(0x367e59ff),
                cta_hover: rgba(0x2d6c4cff),
                cta_border: rgba(0x21543a44),
                cta_text: rgba(0xffffffff),
                ready: rgba(0x367e59ff),
                ready_track: rgba(0x46966dff),
                ready_border: rgba(0x2d6c4c66),
                thumb_off: rgba(0xffffffff),
                thumb_on: rgba(0xffffffff),
                pending: rgba(0xb57c24ff),
                destructive: rgba(0xbe4c4aff),
                destructive_hover: rgba(0xbe4c4a16),
                caret: hsla(149.0 / 360.0, 0.40, 0.35, 1.0),
            },
            // 藤 (Fuji Light) — Soft Wisteria on silk white
            ThemePalette::Fuji => Self {
                is_light: true,
                canvas: rgba(0xf5f4faff),
                chrome: rgba(0xedeaf5ff),
                table_header: rgba(0xf1eff8ff),
                surface_sunken: rgba(0xe4e0f0ff),
                surface: rgba(0xfdfcfef8),
                surface_card: rgba(0xffffffff),
                surface_elevated: rgba(0xfffffffa),
                row_selected: rgba(0x6559a316),
                selected_border: rgba(0x6559a338),
                row_hover: rgba(0x221d380a),
                row_stripe: rgba(0x221d3805),
                border: rgba(0x221d3820),
                divider: rgba(0x221d3814),
                specular: rgba(0xffffffcc),
                text: rgba(0x1f1c2bff),
                text_muted: rgba(0x605b78ff),
                text_subtle: rgba(0x8d88a3ff),
                chip_bg: rgba(0x221d380a),
                chip_border: rgba(0x221d381a),
                accent: rgba(0x6559a3ff),
                accent_soft: rgba(0x6559a318),
                accent_border: rgba(0x6559a348),
                focus_border: rgba(0x6559a3b3),
                focus_halo: rgba(0x6559a322),
                cta_bg: rgba(0x6559a3ff),
                cta_hover: rgba(0x564b8eff),
                cta_border: rgba(0x443a7544),
                cta_text: rgba(0xffffffff),
                ready: rgba(0x6559a3ff),
                ready_track: rgba(0x776bb8ff),
                ready_border: rgba(0x564b8e66),
                thumb_off: rgba(0xffffffff),
                thumb_on: rgba(0xffffffff),
                pending: rgba(0xb57c24ff),
                destructive: rgba(0xbe4a58ff),
                destructive_hover: rgba(0xbe4a5816),
                caret: hsla(250.0 / 360.0, 0.30, 0.49, 1.0),
            },
            // 琥珀 (Kohaku Light) — Golden Amber on warm Shironeri (#FCFAF2)
            ThemePalette::Kohaku => Self {
                is_light: true,
                canvas: rgba(0xf8f5eeff),
                chrome: rgba(0xf0ebe1ff),
                table_header: rgba(0xf4f0e7ff),
                surface_sunken: rgba(0xe8e1d5ff),
                surface: rgba(0xfefdfaf8),
                surface_card: rgba(0xffffffff),
                surface_elevated: rgba(0xfffffffa),
                row_selected: rgba(0xad702616),
                selected_border: rgba(0xad702638),
                row_hover: rgba(0x2b22160a),
                row_stripe: rgba(0x2b221605),
                border: rgba(0x2b221620),
                divider: rgba(0x2b221614),
                specular: rgba(0xffffffcc),
                text: rgba(0x241e16ff),
                text_muted: rgba(0x695f50ff),
                text_subtle: rgba(0x968c7cff),
                chip_bg: rgba(0x2b22160a),
                chip_border: rgba(0x2b22161a),
                accent: rgba(0xad7026ff),
                accent_soft: rgba(0xad702618),
                accent_border: rgba(0xad702648),
                focus_border: rgba(0xad7026b3),
                focus_halo: rgba(0xad702622),
                cta_bg: rgba(0xad7026ff),
                cta_hover: rgba(0x96601fff),
                cta_border: rgba(0x784b1544),
                cta_text: rgba(0xffffffff),
                ready: rgba(0xad7026ff),
                ready_track: rgba(0xc48436ff),
                ready_border: rgba(0x96601f66),
                thumb_off: rgba(0xffffffff),
                thumb_on: rgba(0xffffffff),
                pending: rgba(0xb57c24ff),
                destructive: rgba(0xbe4a44ff),
                destructive_hover: rgba(0xbe4a4416),
                caret: hsla(33.0 / 360.0, 0.64, 0.42, 1.0),
            },
        }
    }

    /// Crisp 1px inner top specular highlight for floating shells, cards, and active pills.
    pub fn top_specular_shadow(&self) -> BoxShadow {
        BoxShadow {
            color: self.specular.into(),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(0.0),
            spread_radius: px(0.0),
            inset: true,
        }
    }

    /// Soft tinted focus ring halo around active form fields and controls.
    pub fn focus_halo_shadow(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: self.focus_halo.into(),
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(0.0),
            spread_radius: px(3.0),
            inset: false,
        }]
    }

    /// Plush macOS floating panel shadow calibrated separately for light & dark surfaces.
    pub fn floating_shell_shadows(&self) -> Vec<BoxShadow> {
        if self.is_light {
            vec![
                BoxShadow {
                    color: rgba(0x161c2426).into(),
                    offset: point(px(0.0), px(18.0)),
                    blur_radius: px(44.0),
                    spread_radius: px(-8.0),
                    inset: false,
                },
                BoxShadow {
                    color: rgba(0x161c2414).into(),
                    offset: point(px(0.0), px(3.0)),
                    blur_radius: px(10.0),
                    spread_radius: px(0.0),
                    inset: false,
                },
                self.top_specular_shadow(),
            ]
        } else {
            vec![
                BoxShadow {
                    color: rgba(0x05070a99).into(),
                    offset: point(px(0.0), px(22.0)),
                    blur_radius: px(50.0),
                    spread_radius: px(-8.0),
                    inset: false,
                },
                BoxShadow {
                    color: rgba(0x05070a55).into(),
                    offset: point(px(0.0), px(4.0)),
                    blur_radius: px(14.0),
                    spread_radius: px(0.0),
                    inset: false,
                },
                self.top_specular_shadow(),
            ]
        }
    }

    /// Subtle elevation shadow for active pills & cards.
    pub fn pill_shadows(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow {
                color: if self.is_light {
                    rgba(0x161c241a)
                } else {
                    rgba(0x00000044)
                }
                .into(),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(3.0),
                spread_radius: px(0.0),
                inset: false,
            },
            self.top_specular_shadow(),
        ]
    }

    /// Subtle tactile keycap bevel shadow.
    pub fn keycap_shadows(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow {
                color: if self.is_light {
                    rgba(0x161c2414)
                } else {
                    rgba(0x05070a50)
                }
                .into(),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: if self.is_light {
                    rgba(0xffffffaa)
                } else {
                    rgba(0xf4f8ff14)
                }
                .into(),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: true,
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_all_palettes_in_system_light_and_dark_modes() {
        for palette in ThemePalette::ALL {
            assert!(Theme::resolve(palette, ThemeMode::Light, WindowAppearance::Dark).is_light);
            assert!(!Theme::resolve(palette, ThemeMode::Dark, WindowAppearance::Light).is_light);
            assert!(Theme::resolve(palette, ThemeMode::System, WindowAppearance::Light).is_light);
            assert!(
                Theme::resolve(palette, ThemeMode::System, WindowAppearance::VibrantLight).is_light
            );
            assert!(!Theme::resolve(palette, ThemeMode::System, WindowAppearance::Dark).is_light);
            assert!(
                !Theme::resolve(palette, ThemeMode::System, WindowAppearance::VibrantDark).is_light
            );
        }
    }
}
