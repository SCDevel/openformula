//! Keep the window at 8:5. GPUI has no aspect lock, so every resize is snapped back here.

/// Smallest window: 1100 wide, and 1100 × 5/8 = 687.5 rounds to 688.
pub const MIN_WIDTH: f32 = 1100.;

/// Round half up to a whole pixel.
fn round_px(v: f32) -> f32 {
    (v + 0.5).floor()
}

fn from_width(w: f32) -> (f32, f32) {
    let w = round_px(w.max(MIN_WIDTH));
    (w, round_px(w * 5. / 8.))
}

fn from_height(h: f32) -> (f32, f32) {
    let w = round_px(h * 8. / 5.);
    if w < MIN_WIDTH {
        return from_width(MIN_WIDTH);
    }
    (w, round_px(h))
}

/// The 8:5 size to write after the window went from `prev` to `now` (width, height in logical
/// pixels), or `None` when `now` already is that size. A width-only change drives the height, a
/// height-only change drives the width; when both changed the larger area wins (a tie goes to
/// the width).
pub fn snap(prev: (f32, f32), now: (f32, f32)) -> Option<(f32, f32)> {
    let width_changed = now.0 != prev.0;
    let height_changed = now.1 != prev.1;
    let by_width = from_width(now.0);
    let target = if height_changed && !width_changed {
        from_height(now.1)
    } else if height_changed && width_changed {
        let by_height = from_height(now.1);
        if by_height.0 * by_height.1 > by_width.0 * by_width.1 {
            by_height
        } else {
            by_width
        }
    } else {
        by_width
    };
    let same = (target.0 - now.0).abs() < 0.5 && (target.1 - now.1).abs() < 0.5;
    (!same).then_some(target)
}

/// Snap state for one window: the last size seen and a size we asked for whose echo is ignored.
#[derive(Default)]
pub struct AspectLock {
    last: Option<(f32, f32)>,
    requested: Option<(f32, f32)>,
}

impl AspectLock {
    /// Called on every bounds change; returns the size to resize to, if any.
    pub fn on_resize(&mut self, now: (f32, f32)) -> Option<(f32, f32)> {
        let prev = self.last.replace(now).unwrap_or(now);
        if self.requested.take().is_some() {
            // The resize our own snap caused (or the OS's answer to it): never snap that again.
            return None;
        }
        let target = snap(prev, now)?;
        self.requested = Some(target);
        Some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_drag_sets_height() {
        assert_eq!(snap((1440., 900.), (1600., 900.)), Some((1600., 1000.)));
    }

    #[test]
    fn height_drag_sets_width() {
        assert_eq!(snap((1440., 900.), (1440., 1000.)), Some((1600., 1000.)));
    }

    #[test]
    fn corner_drag_keeps_larger_area() {
        // By width: 1500×938; by height: 1680×1050 (larger).
        assert_eq!(snap((1440., 900.), (1500., 1050.)), Some((1680., 1050.)));
        // By width: 1700×1063 (larger); by height: 1520×950.
        assert_eq!(snap((1440., 900.), (1700., 950.)), Some((1700., 1063.)));
    }

    #[test]
    fn corner_tie_uses_width() {
        // Both results are 1100×688 after the floor: the width-driven one is used.
        assert_eq!(snap((1440., 900.), (900., 500.)), Some((1100., 688.)));
        // Already 8:5: nothing to do.
        assert_eq!(snap((1440., 900.), (1600., 1000.)), None);
    }

    #[test]
    fn floors() {
        assert_eq!(snap((1440., 900.), (1000., 900.)), Some((1100., 688.)));
        assert_eq!(snap((1440., 900.), (1440., 600.)), Some((1100., 688.)));
        assert_eq!(snap((1440., 900.), (1100., 640.)), Some((1100., 688.)));
    }

    #[test]
    fn rounds_half_up() {
        // 1101 × 5/8 = 688.125 → 688; 1105 × 5/8 = 690.625 → 691; 1100 × 5/8 = 687.5 → 688.
        assert_eq!(snap((1440., 900.), (1101., 900.)), Some((1101., 688.)));
        assert_eq!(snap((1440., 900.), (1105., 900.)), Some((1105., 691.)));
        assert_eq!(snap((1440., 900.), (1100., 900.)), Some((1100., 688.)));
    }

    #[test]
    fn echo_is_ignored() {
        let mut lock = AspectLock::default();
        assert_eq!(lock.on_resize((1440., 900.)), None);
        assert_eq!(lock.on_resize((1600., 900.)), Some((1600., 1000.)));
        // The OS reports the size we wrote, or something else: no second snap from it.
        assert_eq!(lock.on_resize((1598., 999.)), None);
        assert_eq!(lock.on_resize((1700., 999.)), Some((1700., 1063.)));
    }
}
