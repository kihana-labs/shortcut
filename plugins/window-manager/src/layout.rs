//! Pure, deterministic window layout & multi-display geometry engine.
//!
//! All coordinates use Quartz / Accessibility top-left origin (`y` increases downward).

/// Axis-aligned rectangle in Accessibility (top-left origin) screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(self) -> f64 {
        self.y + self.height
    }

    pub fn intersection_area(self, other: Rect) -> f64 {
        let x1 = self.x.max(other.x);
        let y1 = self.y.max(other.y);
        let x2 = self.right().min(other.right());
        let y2 = self.bottom().min(other.bottom());
        (x2 - x1).max(0.0) * (y2 - y1).max(0.0)
    }

    /// Returns `true` when two rects match within a pixel tolerance (accounts for
    /// terminal character-grid snapping and subpixel rounding on Retina displays).
    pub fn approx_eq(self, other: Rect, tol: f64) -> bool {
        (self.x - other.x).abs() <= tol
            && (self.y - other.y).abs() <= tol
            && (self.width - other.width).abs() <= tol
            && (self.height - other.height).abs() <= tol
    }

    pub fn rounded(self) -> Self {
        Self {
            x: self.x.round(),
            y: self.y.round(),
            width: self.width.round().max(1.0),
            height: self.height.round().max(1.0),
        }
    }
}

/// Supported window management layouts and actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAction {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    FirstThird,
    CenterThird,
    LastThird,
    FirstTwoThirds,
    LastTwoThirds,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Maximize,
    AlmostMaximize,
    Center,
    ReasonableSize,
    MakeLarger,
    MakeSmaller,
    NextDisplay,
    PreviousDisplay,
    Restore,
}

impl WindowAction {
    pub fn id(self) -> &'static str {
        match self {
            Self::LeftHalf => "left-half",
            Self::RightHalf => "right-half",
            Self::TopHalf => "top-half",
            Self::BottomHalf => "bottom-half",
            Self::FirstThird => "first-third",
            Self::CenterThird => "center-third",
            Self::LastThird => "last-third",
            Self::FirstTwoThirds => "first-two-thirds",
            Self::LastTwoThirds => "last-two-thirds",
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomRight => "bottom-right",
            Self::Maximize => "maximize",
            Self::AlmostMaximize => "almost-maximize",
            Self::Center => "center",
            Self::ReasonableSize => "reasonable-size",
            Self::MakeLarger => "make-larger",
            Self::MakeSmaller => "make-smaller",
            Self::NextDisplay => "next-display",
            Self::PreviousDisplay => "previous-display",
            Self::Restore => "restore",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::LeftHalf => "Left Half",
            Self::RightHalf => "Right Half",
            Self::TopHalf => "Top Half",
            Self::BottomHalf => "Bottom Half",
            Self::FirstThird => "First Third",
            Self::CenterThird => "Center Third",
            Self::LastThird => "Last Third",
            Self::FirstTwoThirds => "First Two Thirds",
            Self::LastTwoThirds => "Last Two Thirds",
            Self::TopLeft => "Top Left Quarter",
            Self::TopRight => "Top Right Quarter",
            Self::BottomLeft => "Bottom Left Quarter",
            Self::BottomRight => "Bottom Right Quarter",
            Self::Maximize => "Maximize",
            Self::AlmostMaximize => "Almost Maximize",
            Self::Center => "Center",
            Self::ReasonableSize => "Reasonable Size",
            Self::MakeLarger => "Make Larger",
            Self::MakeSmaller => "Make Smaller",
            Self::NextDisplay => "Next Display",
            Self::PreviousDisplay => "Previous Display",
            Self::Restore => "Restore Window",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|a| a.id() == id)
    }

    pub const ALL: [Self; 22] = [
        Self::LeftHalf,
        Self::RightHalf,
        Self::TopHalf,
        Self::BottomHalf,
        Self::Maximize,
        Self::AlmostMaximize,
        Self::Center,
        Self::ReasonableSize,
        Self::FirstThird,
        Self::CenterThird,
        Self::LastThird,
        Self::FirstTwoThirds,
        Self::LastTwoThirds,
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
        Self::MakeLarger,
        Self::MakeSmaller,
        Self::NextDisplay,
        Self::PreviousDisplay,
        Self::Restore,
    ];
}

/// Finds the display index containing the largest overlapping area of `window`.
pub fn display_index_for_window(window: Rect, displays: &[Rect]) -> usize {
    if displays.is_empty() {
        return 0;
    }
    let mut best_idx = 0;
    let mut best_area = -1.0f64;
    for (idx, &display) in displays.iter().enumerate() {
        let area = window.intersection_area(display);
        if area > best_area {
            best_area = area;
            best_idx = idx;
        }
    }
    if best_area > 0.0 {
        return best_idx;
    }
    // Fallback: closest display center when window is completely off-screen.
    let cx = window.x + window.width * 0.5;
    let cy = window.y + window.height * 0.5;
    displays
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let da = (a.x + a.width * 0.5 - cx).hypot(a.y + a.height * 0.5 - cy);
            let db = (b.x + b.width * 0.5 - cx).hypot(b.y + b.height * 0.5 - cy);
            da.total_cmp(&db)
        })
        .map(|(i, _)| i)
        .unwrap_or(0)
}

/// Computes a fractional grid tile inside `visible` with uniform outer and inner `gap`.
///
/// `col_start..col_end` and `row_start..row_end` are fractions in `[0.0, 1.0]`.
/// Outer screen edges receive `gap`; internal split edges receive `gap * 0.5`, so two
/// adjacent snapped tiles maintain an exact `gap` between them and `gap` around the edges.
pub fn grid_tile(
    visible: Rect,
    col_start: f64,
    col_end: f64,
    row_start: f64,
    row_end: f64,
    gap: f64,
) -> Rect {
    let g = gap.max(0.0);
    let inner_x = visible.x + g;
    let inner_y = visible.y + g;
    let inner_w = (visible.width - g * 2.0).max(1.0);
    let inner_h = (visible.height - g * 2.0).max(1.0);

    let left_pad = if col_start > 0.0 { g * 0.5 } else { 0.0 };
    let right_pad = if col_end < 1.0 { g * 0.5 } else { 0.0 };
    let top_pad = if row_start > 0.0 { g * 0.5 } else { 0.0 };
    let bottom_pad = if row_end < 1.0 { g * 0.5 } else { 0.0 };

    let x = inner_x + inner_w * col_start + left_pad;
    let right = inner_x + inner_w * col_end - right_pad;
    let y = inner_y + inner_h * row_start + top_pad;
    let bottom = inner_y + inner_h * row_end - bottom_pad;

    Rect::new(x, y, (right - x).max(1.0), (bottom - y).max(1.0)).rounded()
}

/// Computes the target rectangle and concise HUD label for `action`.
///
/// Returns `None` only when `displays` is empty or `Restore` has no saved frame.
pub fn compute_target_rect(
    action: WindowAction,
    current: Rect,
    displays: &[Rect],
    gap: f64,
    cycle_halves: bool,
    restore_frame: Option<Rect>,
) -> Option<(Rect, &'static str)> {
    if displays.is_empty() {
        return None;
    }

    let screen_idx = display_index_for_window(current, displays);
    let screen = displays[screen_idx];
    let tol = 14.0;

    let result = match action {
        WindowAction::LeftHalf => {
            let half = grid_tile(screen, 0.0, 0.5, 0.0, 1.0, gap);
            let two_thirds = grid_tile(screen, 0.0, 2.0 / 3.0, 0.0, 1.0, gap);
            let one_third = grid_tile(screen, 0.0, 1.0 / 3.0, 0.0, 1.0, gap);
            if cycle_halves && current.approx_eq(half, tol) {
                (two_thirds, "Left Two Thirds")
            } else if cycle_halves && current.approx_eq(two_thirds, tol) {
                (one_third, "Left Third")
            } else {
                (half, "Left Half")
            }
        }
        WindowAction::RightHalf => {
            let half = grid_tile(screen, 0.5, 1.0, 0.0, 1.0, gap);
            let two_thirds = grid_tile(screen, 1.0 / 3.0, 1.0, 0.0, 1.0, gap);
            let one_third = grid_tile(screen, 2.0 / 3.0, 1.0, 0.0, 1.0, gap);
            if cycle_halves && current.approx_eq(half, tol) {
                (two_thirds, "Right Two Thirds")
            } else if cycle_halves && current.approx_eq(two_thirds, tol) {
                (one_third, "Right Third")
            } else {
                (half, "Right Half")
            }
        }
        WindowAction::TopHalf => {
            let half = grid_tile(screen, 0.0, 1.0, 0.0, 0.5, gap);
            let two_thirds = grid_tile(screen, 0.0, 1.0, 0.0, 2.0 / 3.0, gap);
            let one_third = grid_tile(screen, 0.0, 1.0, 0.0, 1.0 / 3.0, gap);
            if cycle_halves && current.approx_eq(half, tol) {
                (two_thirds, "Top Two Thirds")
            } else if cycle_halves && current.approx_eq(two_thirds, tol) {
                (one_third, "Top Third")
            } else {
                (half, "Top Half")
            }
        }
        WindowAction::BottomHalf => {
            let half = grid_tile(screen, 0.0, 1.0, 0.5, 1.0, gap);
            let two_thirds = grid_tile(screen, 0.0, 1.0, 1.0 / 3.0, 1.0, gap);
            let one_third = grid_tile(screen, 0.0, 1.0, 2.0 / 3.0, 1.0, gap);
            if cycle_halves && current.approx_eq(half, tol) {
                (two_thirds, "Bottom Two Thirds")
            } else if cycle_halves && current.approx_eq(two_thirds, tol) {
                (one_third, "Bottom Third")
            } else {
                (half, "Bottom Half")
            }
        }
        WindowAction::FirstThird => (
            grid_tile(screen, 0.0, 1.0 / 3.0, 0.0, 1.0, gap),
            "First Third",
        ),
        WindowAction::CenterThird => (
            grid_tile(screen, 1.0 / 3.0, 2.0 / 3.0, 0.0, 1.0, gap),
            "Center Third",
        ),
        WindowAction::LastThird => (
            grid_tile(screen, 2.0 / 3.0, 1.0, 0.0, 1.0, gap),
            "Last Third",
        ),
        WindowAction::FirstTwoThirds => (
            grid_tile(screen, 0.0, 2.0 / 3.0, 0.0, 1.0, gap),
            "First Two Thirds",
        ),
        WindowAction::LastTwoThirds => (
            grid_tile(screen, 1.0 / 3.0, 1.0, 0.0, 1.0, gap),
            "Last Two Thirds",
        ),
        WindowAction::TopLeft => (grid_tile(screen, 0.0, 0.5, 0.0, 0.5, gap), "Top Left"),
        WindowAction::TopRight => (grid_tile(screen, 0.5, 1.0, 0.0, 0.5, gap), "Top Right"),
        WindowAction::BottomLeft => (grid_tile(screen, 0.0, 0.5, 0.5, 1.0, gap), "Bottom Left"),
        WindowAction::BottomRight => (grid_tile(screen, 0.5, 1.0, 0.5, 1.0, gap), "Bottom Right"),
        WindowAction::Maximize => (grid_tile(screen, 0.0, 1.0, 0.0, 1.0, gap), "Maximized"),
        WindowAction::AlmostMaximize => {
            let max_rect = grid_tile(screen, 0.0, 1.0, 0.0, 1.0, gap);
            let w = max_rect.width * 0.90;
            let h = max_rect.height * 0.90;
            let x = max_rect.x + (max_rect.width - w) * 0.5;
            let y = max_rect.y + (max_rect.height - h) * 0.5;
            (Rect::new(x, y, w, h).rounded(), "Almost Maximized")
        }
        WindowAction::Center => {
            let max_rect = grid_tile(screen, 0.0, 1.0, 0.0, 1.0, gap);
            let w = current.width.min(max_rect.width);
            let h = current.height.min(max_rect.height);
            let x = max_rect.x + (max_rect.width - w) * 0.5;
            let y = max_rect.y + (max_rect.height - h) * 0.5;
            (Rect::new(x, y, w, h).rounded(), "Centered")
        }
        WindowAction::ReasonableSize => {
            let max_rect = grid_tile(screen, 0.0, 1.0, 0.0, 1.0, gap);
            let w = (max_rect.width * 0.72).clamp(900.0_f64.min(max_rect.width), max_rect.width);
            let h = (max_rect.height * 0.82).clamp(640.0_f64.min(max_rect.height), max_rect.height);
            let x = max_rect.x + (max_rect.width - w) * 0.5;
            let y = max_rect.y + (max_rect.height - h) * 0.5;
            (Rect::new(x, y, w, h).rounded(), "Reasonable Size")
        }
        WindowAction::MakeLarger => {
            let max_rect = grid_tile(screen, 0.0, 1.0, 0.0, 1.0, gap);
            let dw = screen.width * 0.10;
            let dh = screen.height * 0.10;
            let w = (current.width + dw).min(max_rect.width);
            let h = (current.height + dh).min(max_rect.height);
            let cx = current.x + current.width * 0.5;
            let cy = current.y + current.height * 0.5;
            let x = (cx - w * 0.5).clamp(max_rect.x, (max_rect.right() - w).max(max_rect.x));
            let y = (cy - h * 0.5).clamp(max_rect.y, (max_rect.bottom() - h).max(max_rect.y));
            (Rect::new(x, y, w, h).rounded(), "Made Larger")
        }
        WindowAction::MakeSmaller => {
            let max_rect = grid_tile(screen, 0.0, 1.0, 0.0, 1.0, gap);
            let min_w = 480.0_f64.min(max_rect.width);
            let min_h = 320.0_f64.min(max_rect.height);
            let dw = screen.width * 0.10;
            let dh = screen.height * 0.10;
            let w = (current.width - dw).max(min_w);
            let h = (current.height - dh).max(min_h);
            let cx = current.x + current.width * 0.5;
            let cy = current.y + current.height * 0.5;
            let x = (cx - w * 0.5).clamp(max_rect.x, (max_rect.right() - w).max(max_rect.x));
            let y = (cy - h * 0.5).clamp(max_rect.y, (max_rect.bottom() - h).max(max_rect.y));
            (Rect::new(x, y, w, h).rounded(), "Made Smaller")
        }
        WindowAction::NextDisplay | WindowAction::PreviousDisplay => {
            let next_idx = if displays.len() <= 1 {
                0
            } else if action == WindowAction::NextDisplay {
                (screen_idx + 1) % displays.len()
            } else {
                (screen_idx + displays.len() - 1) % displays.len()
            };
            let dest = displays[next_idx];
            let moved = translate_between_displays(current, screen, dest, gap);
            let label = if action == WindowAction::NextDisplay {
                "Moved to Next Display"
            } else {
                "Moved to Previous Display"
            };
            (moved, label)
        }
        WindowAction::Restore => {
            let prev = restore_frame?;
            (prev.rounded(), "Restored Window")
        }
    };

    Some(result)
}

/// Transfers `window` from `src` display to `dst` display while preserving its relative
/// position and proportions, clamped cleanly inside `dst`.
pub fn translate_between_displays(window: Rect, src: Rect, dst: Rect, gap: f64) -> Rect {
    let dst_bounds = grid_tile(dst, 0.0, 1.0, 0.0, 1.0, gap);
    let rx = if src.width > 1.0 {
        (window.x - src.x) / src.width
    } else {
        0.0
    };
    let ry = if src.height > 1.0 {
        (window.y - src.y) / src.height
    } else {
        0.0
    };
    let rw = if src.width > 1.0 {
        (window.width / src.width).clamp(0.1, 1.0)
    } else {
        0.7
    };
    let rh = if src.height > 1.0 {
        (window.height / src.height).clamp(0.1, 1.0)
    } else {
        0.7
    };

    let w = (dst.width * rw).min(dst_bounds.width);
    let h = (dst.height * rh).min(dst_bounds.height);
    let x = (dst.x + dst.width * rx).clamp(dst_bounds.x, (dst_bounds.right() - w).max(dst_bounds.x));
    let y = (dst.y + dst.height * ry).clamp(dst_bounds.y, (dst_bounds.bottom() - h).max(dst_bounds.y));
    Rect::new(x, y, w, h).rounded()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Rect = Rect::new(0.0, 25.0, 1440.0, 875.0);
    const EXTERNAL: Rect = Rect::new(1440.0, 0.0, 2560.0, 1415.0);

    #[test]
    fn halves_with_gap_have_uniform_outer_and_inner_spacing() {
        let left = grid_tile(MAIN, 0.0, 0.5, 0.0, 1.0, 12.0);
        let right = grid_tile(MAIN, 0.5, 1.0, 0.0, 1.0, 12.0);

        // Outer margins = 12px
        assert_eq!(left.x, 12.0);
        assert_eq!(left.y, 37.0);
        assert_eq!(MAIN.right() - right.right(), 12.0);
        // Inner gap between Left Half and Right Half = 12px
        assert_eq!(right.x - left.right(), 12.0);
        assert_eq!(left.width, right.width);
    }

    #[test]
    fn left_and_right_half_cycle_through_two_thirds_and_one_third() {
        let floating = Rect::new(200.0, 150.0, 800.0, 600.0);

        let (r1, l1) =
            compute_target_rect(WindowAction::LeftHalf, floating, &[MAIN], 0.0, true, None).unwrap();
        assert_eq!(l1, "Left Half");
        assert_eq!(r1.width, 720.0);

        let (r2, l2) =
            compute_target_rect(WindowAction::LeftHalf, r1, &[MAIN], 0.0, true, None).unwrap();
        assert_eq!(l2, "Left Two Thirds");
        assert_eq!(r2.width, 960.0);

        let (r3, l3) =
            compute_target_rect(WindowAction::LeftHalf, r2, &[MAIN], 0.0, true, None).unwrap();
        assert_eq!(l3, "Left Third");
        assert_eq!(r3.width, 480.0);

        let (r4, l4) =
            compute_target_rect(WindowAction::LeftHalf, r3, &[MAIN], 0.0, true, None).unwrap();
        assert_eq!(l4, "Left Half");
        assert_eq!(r4.width, 720.0);
    }

    #[test]
    fn moves_proportionally_across_displays_and_restores() {
        let displays = [MAIN, EXTERNAL];
        let left_main = grid_tile(MAIN, 0.0, 0.5, 0.0, 1.0, 0.0);

        let (moved, label) = compute_target_rect(
            WindowAction::NextDisplay,
            left_main,
            &displays,
            0.0,
            true,
            None,
        )
        .unwrap();
        assert_eq!(label, "Moved to Next Display");
        assert_eq!(moved.x, 1440.0);
        assert_eq!(moved.width, 1280.0);

        // Previous display returns to MAIN
        let (back, _) = compute_target_rect(
            WindowAction::PreviousDisplay,
            moved,
            &displays,
            0.0,
            true,
            None,
        )
        .unwrap();
        assert_eq!(back.x, 0.0);
        assert_eq!(back.width, 720.0);

        // Restore returns exact saved frame
        let original = Rect::new(120.0, 140.0, 760.0, 540.0);
        let (restored, rlabel) = compute_target_rect(
            WindowAction::Restore,
            left_main,
            &displays,
            0.0,
            true,
            Some(original),
        )
        .unwrap();
        assert_eq!(rlabel, "Restored Window");
        assert_eq!(restored, original);
    }

    #[test]
    fn make_larger_and_smaller_clamp_cleanly_inside_screen() {
        let small = Rect::new(400.0, 200.0, 600.0, 450.0);
        let (larger, _) =
            compute_target_rect(WindowAction::MakeLarger, small, &[MAIN], 8.0, false, None)
                .unwrap();
        assert!(larger.width > small.width);
        assert!(larger.height > small.height);

        let (smaller, _) =
            compute_target_rect(WindowAction::MakeSmaller, larger, &[MAIN], 8.0, false, None)
                .unwrap();
        assert!(smaller.width < larger.width);
        assert!(smaller.height < larger.height);
    }
}
