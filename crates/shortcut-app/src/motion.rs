//! Reusable spring physics tokens and interpolation helpers for Shortcut's motion language.
//!
//! Built on GPUI-CE's analytical closed-form spring solver (`SpringConfig` / `SpringAnimation`),
//! every interactive widget shares a consistent, velocity-preserving, 120Hz-ready tactile feel
//! and automatically respects macOS Reduce Motion.

use gpui::{Rgba, SpringConfig, spring};

/// Crisp, tactile mechanical switch spring (damping ratio ~0.72, settles ~210ms).
/// Slight organic settle gives toggles an unmistakable hardware feel.
pub const SPRING_TOGGLE: SpringConfig = spring(520.0, 33.0, 1.0);

/// Smooth, authoritative glide for segmented button group indicator pills (damping ratio ~0.81).
pub const SPRING_SEGMENT: SpringConfig = spring(460.0, 35.0, 1.0);

/// Silky, near-critically-damped spring for gliding list & sidebar selection pills (damping ratio ~0.89).
pub const SPRING_SELECTION: SpringConfig = spring(480.0, 39.0, 1.0);

/// Weightless, refined entrance spring for floating action panels and editor sub-views.
pub const SPRING_POPOVER: SpringConfig = spring(440.0, 34.0, 1.0);

/// Linear scalar interpolation.
#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Smoothly interpolates between two `Rgba` colors, clamping `t` into `0.0..=1.0` so slight
/// physical spring overshoot on position never produces out-of-range color channels.
#[inline]
pub fn lerp_rgba(from: Rgba, to: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba::new(
        lerp(from.red, to.red, t),
        lerp(from.green, to.green, t),
        lerp(from.blue, to.blue, t),
        lerp(from.alpha, to.alpha, t),
    )
}

/// Computes the subtle organic horizontal stretch (in pixels) of a sliding switch thumb at
/// progress `t`, peaking smoothly at `t = 0.5` and returning to `0.0` at rest (`t = 0` or `1`).
#[inline]
pub fn thumb_stretch(t: f32, max_stretch_px: f32) -> f32 {
    let clamped = t.clamp(0.0, 1.0);
    let mid = 1.0 - (2.0 * clamped - 1.0).abs();
    // Smooth sine-like bell curve (mid^2 * (3 - 2*mid)) for silky acceleration
    let bell = mid * mid * (3.0 - 2.0 * mid);
    bell * max_stretch_px
}

#[cfg(test)]
mod tests {
    use gpui::rgba;

    use super::*;

    #[test]
    fn spring_tokens_have_healthy_damping_ratios() {
        for config in [SPRING_TOGGLE, SPRING_SEGMENT, SPRING_SELECTION, SPRING_POPOVER] {
            let (omega, zeta) = config.canonical();
            assert!(omega > 15.0, "spring should feel snappy, got omega={omega}");
            assert!(
                (0.65..=1.0).contains(&zeta),
                "spring damping ratio should stay refined without excessive bounce, got zeta={zeta}"
            );
        }
    }

    #[test]
    fn lerp_rgba_clamps_spring_overshoot() {
        let a = rgba(0x00000000);
        let b = rgba(0xffffffff);
        let mid = lerp_rgba(a, b, 0.5);
        assert!((mid.red - 0.5).abs() < 0.01);
        assert!((mid.alpha - 0.5).abs() < 0.01);

        let over = lerp_rgba(a, b, 1.15);
        assert_eq!(over, b);

        let under = lerp_rgba(a, b, -0.15);
        assert_eq!(under, a);
    }

    #[test]
    fn thumb_stretch_peaks_mid_flight_and_is_zero_at_rest() {
        assert_eq!(thumb_stretch(0.0, 3.0), 0.0);
        assert_eq!(thumb_stretch(1.0, 3.0), 0.0);
        assert!((thumb_stretch(0.5, 3.0) - 3.0).abs() < 1e-5);
        assert!(thumb_stretch(0.25, 3.0) > 0.0 && thumb_stretch(0.25, 3.0) < 3.0);
    }
}
