use gpui::{BoxShadow, Hsla, Rgba, WindowAppearance, point, px, rgb_to_hsla, rgba};
use shortcut_core::{ThemeMode, ThemePalette};

use crate::motion::lerp_rgba;

/// Complete visual design token set resolved from a curated Nippon Colors [`ThemePalette`]
/// and [`ThemeMode`] (`System` | `Light` | `Dark`).
///
/// The language is ink on paper: neutral surfaces, separation by space instead of outlines, and
/// a single accent reserved for the caret, the selected icon, and primary controls.
#[derive(Clone, Copy)]
pub struct Theme {
    pub is_light: bool,
    /// Primary Settings window canvas.
    pub canvas: Rgba,
    /// Recessed chrome for the Settings title bar and sidebar.
    pub chrome: Rgba,
    /// Primary floating launcher shell surface.
    pub surface: Rgba,
    /// Card and table surface inside Settings.
    pub surface_card: Rgba,
    /// Elevated popover, action panel, HUD, and active segmented pill surface.
    pub surface_elevated: Rgba,
    /// Neutral wash behind the selected row and pressed controls.
    pub row_selected: Rgba,
    /// Softer neutral wash behind hovered rows.
    pub row_hover: Rgba,
    /// Outer hairline around floating shells and text fields.
    pub border: Rgba,
    /// Quieter hairline between sections and rows.
    pub divider: Rgba,
    /// Directional top-edge sheen on floating shells.
    pub specular: Rgba,
    /// Primary high-contrast ink.
    pub text: Rgba,
    /// Secondary ink (labels, descriptions of selected rows, keycaps).
    pub text_muted: Rgba,
    /// Quietest ink that is still comfortably readable (subtitles, placeholders, hints).
    pub text_subtle: Rgba,
    /// Borderless fill for keycaps, leader keys, secondary buttons, tracks, and input wells.
    pub chip_bg: Rgba,
    /// Primary Nippon accent ink.
    pub accent: Rgba,
    /// Soft accent wash behind the active inline command chip.
    pub accent_soft: Rgba,
    /// Keyboard focus ring border.
    pub focus_border: Rgba,
    /// Soft outer focus halo color.
    pub focus_halo: Rgba,
    /// Primary button fill.
    pub cta_bg: Rgba,
    /// Primary button hover fill.
    pub cta_hover: Rgba,
    /// Toggle switch track fill when Off.
    pub track_off: Rgba,
    /// Pending status indicator (Kuchinashi honey gold).
    pub pending: Rgba,
    /// Destructive action ink (Karakurenai / Sango soft coral).
    pub destructive: Rgba,
    /// Subtle destructive hover wash.
    pub destructive_hover: Rgba,
    /// Caret color.
    pub caret: Hsla,
}

/// The hand-picked colors that define one palette in one mode. Every wash, hairline, and focus
/// color is derived from these by [`Theme::from_seed`], so all palettes stay consistent.
struct Seed {
    canvas: u32,
    chrome: u32,
    surface: u32,
    card: u32,
    elevated: u32,
    /// Tint that translucent neutral washes and hairlines are mixed from.
    ink: u32,
    text: u32,
    muted: u32,
    subtle: u32,
    accent: u32,
    cta: u32,
    cta_hover: u32,
    destructive: u32,
}

/// Builds a color from `0xRRGGBB` and an opacity in `0.0..=1.0`.
fn tint(rgb: u32, opacity: f32) -> Rgba {
    rgba((rgb << 8) | (opacity * 255.0).round() as u32)
}

/// Preview colors for the Settings palette selector.
#[derive(Clone, Copy)]
pub struct PaletteSwatch {
    pub accent: Rgba,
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
        Self::from_seed(Self::seed_for(palette, is_light), is_light)
    }

    /// Returns the swatch shown for a palette inside Settings → General.
    pub fn swatch(palette: ThemePalette, is_light: bool) -> PaletteSwatch {
        PaletteSwatch {
            accent: tint(Self::seed_for(palette, is_light).accent, 1.0),
            subtitle: match palette {
                ThemePalette::Sora => "Sky Blue",
                ThemePalette::Wakatake => "Young Bamboo",
                ThemePalette::Fuji => "Wisteria",
                ThemePalette::Kohaku => "Golden Amber",
            },
        }
    }

    fn seed_for(palette: ThemePalette, is_light: bool) -> Seed {
        if is_light {
            Self::light_seed(palette)
        } else {
            Self::dark_seed(palette)
        }
    }

    fn from_seed(seed: Seed, is_light: bool) -> Self {
        // Dark surfaces need slightly stronger washes than paper-white ones to read the same.
        let wash = |light: f32, dark: f32| tint(seed.ink, if is_light { light } else { dark });
        Self {
            is_light,
            canvas: tint(seed.canvas, 1.0),
            chrome: tint(seed.chrome, 1.0),
            surface: tint(seed.surface, 0.98),
            surface_card: tint(seed.card, 1.0),
            surface_elevated: tint(seed.elevated, 1.0),
            row_selected: wash(0.065, 0.085),
            row_hover: wash(0.035, 0.04),
            border: wash(0.12, 0.13),
            divider: wash(0.07, 0.065),
            specular: if is_light {
                rgba(0xffffffcc)
            } else {
                tint(seed.ink, 0.07)
            },
            text: tint(seed.text, 1.0),
            text_muted: tint(seed.muted, 1.0),
            text_subtle: tint(seed.subtle, 1.0),
            chip_bg: wash(0.055, 0.07),
            accent: tint(seed.accent, 1.0),
            accent_soft: tint(seed.accent, if is_light { 0.11 } else { 0.16 }),
            focus_border: tint(seed.accent, 0.7),
            focus_halo: tint(seed.accent, 0.16),
            cta_bg: tint(seed.cta, 1.0),
            cta_hover: tint(seed.cta_hover, 1.0),
            track_off: wash(0.16, 0.16),
            pending: if is_light {
                rgba(0xb57c24ff)
            } else {
                rgba(0xdcb064ff)
            },
            destructive: tint(seed.destructive, 1.0),
            destructive_hover: tint(seed.destructive, 0.1),
            caret: rgb_to_hsla(tint(seed.accent, 1.0)),
        }
    }

    fn dark_seed(palette: ThemePalette) -> Seed {
        match palette {
            // 空 (Sora) — Japanese sky (#58B2DC / 縹 Hanada) on serene Sumi slate
            ThemePalette::Sora => Seed {
                canvas: 0x121519,
                chrome: 0x0f1215,
                surface: 0x16191e,
                card: 0x191d22,
                elevated: 0x23282e,
                ink: 0xe4f1fa,
                text: 0xeff4f8,
                muted: 0xa5b2bd,
                subtle: 0x7d8a96,
                accent: 0x64b9e0,
                cta: 0x2b7196,
                cta_hover: 0x347fa7,
                destructive: 0xe0797f,
            },
            // 若竹 (Wakatake) — Young bamboo (#5DAC81 / 常磐 Tokiwa) on ink-moss Sumi
            ThemePalette::Wakatake => Seed {
                canvas: 0x121513,
                chrome: 0x0f1210,
                surface: 0x161a18,
                card: 0x191e1b,
                elevated: 0x232a26,
                ink: 0xe6f4ec,
                text: 0xeff5f1,
                muted: 0xa5b4ab,
                subtle: 0x7c8c83,
                accent: 0x68b98e,
                cta: 0x2d7050,
                cta_hover: 0x37805d,
                destructive: 0xe07b77,
            },
            // 藤 (Fuji) — Twilight wisteria (#9B91D4 / 桔梗 Kikyo) on midnight Sumi
            ThemePalette::Fuji => Seed {
                canvas: 0x14141a,
                chrome: 0x101015,
                surface: 0x18181f,
                card: 0x1c1c24,
                elevated: 0x282732,
                ink: 0xeeecfa,
                text: 0xf2f1f8,
                muted: 0xadaabe,
                subtle: 0x858299,
                accent: 0xa89ee0,
                cta: 0x5b5195,
                cta_hover: 0x695ea8,
                destructive: 0xe07988,
            },
            // 琥珀 (Kohaku) — Golden amber (#E0A458 / 朽葉 Kuchiba) on warm Sumi ink
            ThemePalette::Kohaku => Seed {
                canvas: 0x161513,
                chrome: 0x12110f,
                surface: 0x1a1916,
                card: 0x1f1d1a,
                elevated: 0x2b2823,
                ink: 0xfaf5eb,
                text: 0xf7f3eb,
                muted: 0xb6ada0,
                subtle: 0x8c8478,
                accent: 0xe2a85e,
                cta: 0x8f5f25,
                cta_hover: 0xa06b2b,
                destructive: 0xe07972,
            },
        }
    }

    fn light_seed(palette: ThemePalette) -> Seed {
        match palette {
            // 空 (Sora Light) — Sky blue on airy Shironeri silk
            ThemePalette::Sora => Seed {
                canvas: 0xf5f7f9,
                chrome: 0xeef2f5,
                surface: 0xfdfefe,
                card: 0xffffff,
                elevated: 0xffffff,
                ink: 0x1a2836,
                text: 0x17202a,
                muted: 0x4d5d6b,
                subtle: 0x6c7b88,
                accent: 0x2b82ad,
                cta: 0x2b82ad,
                cta_hover: 0x237198,
                destructive: 0xbe4a50,
            },
            // 若竹 (Wakatake Light) — Kyoto bamboo on crisp Shironeri
            ThemePalette::Wakatake => Seed {
                canvas: 0xf5f8f6,
                chrome: 0xedf2ef,
                surface: 0xfdfefd,
                card: 0xffffff,
                elevated: 0xffffff,
                ink: 0x182b20,
                text: 0x17231c,
                muted: 0x4c6155,
                subtle: 0x6b7e73,
                accent: 0x367e59,
                cta: 0x367e59,
                cta_hover: 0x2d6c4c,
                destructive: 0xbe4c4a,
            },
            // 藤 (Fuji Light) — Soft wisteria on silk white
            ThemePalette::Fuji => Seed {
                canvas: 0xf7f6fa,
                chrome: 0xf0eef5,
                surface: 0xfefdff,
                card: 0xffffff,
                elevated: 0xffffff,
                ink: 0x221d38,
                text: 0x1f1c2b,
                muted: 0x585370,
                subtle: 0x7a7591,
                accent: 0x6559a3,
                cta: 0x6559a3,
                cta_hover: 0x564b8e,
                destructive: 0xbe4a58,
            },
            // 琥珀 (Kohaku Light) — Golden amber on warm Shironeri (#FCFAF2)
            ThemePalette::Kohaku => Seed {
                canvas: 0xf9f7f2,
                chrome: 0xf3efe7,
                surface: 0xfffefb,
                card: 0xffffff,
                elevated: 0xffffff,
                ink: 0x2b2216,
                text: 0x241e16,
                muted: 0x61574a,
                subtle: 0x7f7566,
                accent: 0xad7026,
                cta: 0xa56a23,
                cta_hover: 0x905b1b,
                destructive: 0xbe4a44,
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

    /// Fill for wells, tracks, and secondary buttons. The focus halo paints underneath its
    /// element, so a focused control gets the same tone made opaque to keep the accent out.
    pub fn control_fill(&self, focused: bool) -> Rgba {
        if !focused {
            return self.chip_bg;
        }
        let ink = Rgba::new(self.chip_bg.red, self.chip_bg.green, self.chip_bg.blue, 1.0);
        lerp_rgba(self.surface_card, ink, self.chip_bg.alpha)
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

    /// Compact elevation for the transient HUD pill, sized to fit its small canvas.
    pub fn hud_shadows(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow {
                color: rgba(if self.is_light {
                    0x161c2426
                } else {
                    0x05070a80
                })
                .into(),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(18.0),
                spread_radius: px(-2.0),
                inset: false,
            },
            self.top_specular_shadow(),
        ]
    }

    /// Subtle elevation for the active segmented pill, toggle thumb, and swatches.
    pub fn pill_shadows(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: rgba(if self.is_light {
                0x161c2424
            } else {
                0x00000040
            })
            .into(),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(3.0),
            spread_radius: px(0.0),
            inset: false,
        }]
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

    /// WCAG relative-luminance contrast ratio between two opaque colors.
    fn contrast(a: Rgba, b: Rgba) -> f32 {
        let luminance = |c: Rgba| {
            let linear = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.red) + 0.7152 * linear(c.green) + 0.0722 * linear(c.blue)
        };
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn text_stays_readable_on_every_surface_in_every_palette() {
        for palette in ThemePalette::ALL {
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                let t = Theme::resolve(palette, mode, WindowAppearance::Dark);
                let label = format!("{} {}", palette.label(), mode.label());
                for surface in [t.surface, t.surface_card, t.canvas, t.chrome] {
                    assert!(contrast(t.text, surface) >= 12.0, "{label}: text");
                    assert!(contrast(t.text_muted, surface) >= 5.5, "{label}: muted");
                    assert!(contrast(t.text_subtle, surface) >= 3.8, "{label}: subtle");
                }
                assert!(
                    contrast(rgba(0xffffffff), t.cta_bg) >= 4.0,
                    "{label}: button"
                );
            }
        }
    }
}
