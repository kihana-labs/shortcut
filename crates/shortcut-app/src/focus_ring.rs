use gpui::{App, Context, FocusHandle, KeyBinding, Subscription, Window, actions};

/// Key context opted into by any view or panel that supports `Tab` / `Shift+Tab` focus traversal.
///
/// Scoping focus traversal to an explicit context ensures views with specialized `Tab` semantics
/// (such as inline argument completion in the launcher bar) remain unaffected.
pub const FOCUS_RING_CONTEXT: &str = "FocusRing";

actions!(shortcut_focus, [FocusNext, FocusPrev]);

/// Registers context-scoped `Tab` / `Shift+Tab` focus traversal keybindings.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", FocusNext, Some(FOCUS_RING_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrev, Some(FOCUS_RING_CONTEXT)),
    ]);
}

/// Generic, reusable ordered focus ring for keyboard-navigable forms, dialogs, and panels.
///
/// Any view (Settings forms, plugin collection editors, General controls, or future Launcher forms)
/// can wrap its focusable elements' `FocusHandle`s in a `FocusRing` to get:
/// - deterministic `Tab` / `Shift+Tab` cycling with wrapping,
/// - native GPUI `.tab_stop(true)` + `.tab_index(...)` registration,
/// - active-index introspection for focus-ring styling, and
/// - automatic view redraw subscriptions when focus moves via keyboard or mouse click.
#[derive(Debug, Clone, Default)]
pub struct FocusRing {
    handles: Vec<FocusHandle>,
}

impl FocusRing {
    pub fn new(handles: Vec<FocusHandle>) -> Self {
        let handles = handles
            .into_iter()
            .enumerate()
            .map(|(idx, handle)| handle.tab_stop(true).tab_index(idx as isize))
            .collect();
        Self { handles }
    }

    pub fn is_empty(&self) -> bool {
        self.handles.is_empty()
    }

    /// Returns the index of whichever handle in the ring currently holds keyboard focus.
    pub fn focused_index(&self, window: &Window) -> Option<usize> {
        self.handles
            .iter()
            .position(|handle| handle.is_focused(window))
    }

    pub fn focus_first(&self, window: &mut Window, cx: &mut App) -> bool {
        self.focus_at(0, window, cx)
    }

    pub fn focus_at(&self, index: usize, window: &mut Window, cx: &mut App) -> bool {
        if let Some(handle) = self.handles.get(index) {
            window.focus(handle, cx);
            true
        } else {
            false
        }
    }

    /// Advances focus to the next handle in the ring (wrapping around).
    pub fn focus_next(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(next) = step_index(self.focused_index(window), 1, self.handles.len()) else {
            return false;
        };
        self.focus_at(next, window, cx)
    }

    /// Moves focus to the previous handle in the ring (wrapping around).
    pub fn focus_prev(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(prev) = step_index(self.focused_index(window), -1, self.handles.len()) else {
            return false;
        };
        self.focus_at(prev, window, cx)
    }

    /// Subscribes `cx.notify()` to focus & blur events on every handle in this ring so both
    /// keyboard traversal and mouse clicks immediately repaint focus-ring borders.
    pub fn observe_focus<V: 'static>(
        &self,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Vec<Subscription> {
        let mut subs = Vec::with_capacity(self.handles.len() * 2);
        for handle in &self.handles {
            subs.push(cx.on_focus(handle, window, |_, _, cx| cx.notify()));
            subs.push(cx.on_blur(handle, window, |_, _, cx| cx.notify()));
        }
        subs
    }
}

/// Cycles focus within an explicit scoped `FocusRing` when present, or falls back to GPUI's
/// native window tab-stop order (`Window::focus_next` / `Window::focus_prev`).
pub fn cycle_focus_or_window(
    ring: Option<&FocusRing>,
    forward: bool,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if let Some(ring) = ring.filter(|r| !r.is_empty()) {
        return if forward {
            ring.focus_next(window, cx)
        } else {
            ring.focus_prev(window, cx)
        };
    }

    if forward {
        window.focus_next(cx);
    } else {
        window.focus_prev(cx);
    }
    true
}

fn step_index(current: Option<usize>, delta: isize, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match current {
        Some(idx) => Some((idx as isize + delta).rem_euclid(len as isize) as usize),
        None => Some(if delta >= 0 { 0 } else { len - 1 }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_forward_and_backward_with_wrapping() {
        assert_eq!(step_index(None, 1, 5), Some(0));
        assert_eq!(step_index(None, -1, 5), Some(4));
        assert_eq!(step_index(Some(0), 1, 5), Some(1));
        assert_eq!(step_index(Some(4), 1, 5), Some(0));
        assert_eq!(step_index(Some(0), -1, 5), Some(4));
        assert_eq!(step_index(Some(2), -1, 5), Some(1));
        assert_eq!(step_index(None, 1, 0), None);
    }
}
