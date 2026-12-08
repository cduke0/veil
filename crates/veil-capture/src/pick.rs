//! Pick-mode gesture classification (pure).

use veil_core::Rect;

use crate::{PickKind, PickOutcome};

/// Movement (px, either axis) below which a press-release counts as a click.
pub const DRAG_THRESHOLD_PX: i32 = 6;

/// Has the pointer moved far enough from `down` to count as a drag?
pub fn is_drag(down: (i32, i32), at: (i32, i32)) -> bool {
    (at.0 - down.0).abs() >= DRAG_THRESHOLD_PX || (at.1 - down.1).abs() >= DRAG_THRESHOLD_PX
}

/// Normalized rect between two desktop points (inclusive of both corners).
pub fn drag_rect(a: (i32, i32), b: (i32, i32)) -> Rect {
    Rect::from_ltrb(
        a.0.min(b.0),
        a.1.min(b.1),
        a.0.max(b.0) + 1,
        a.1.max(b.1) + 1,
    )
}

/// Outcome of a press at `down` released at `up` (desktop pixels). A click
/// gives `Point`, a drag gives `Rect`, whichever mode was requested; the mode
/// only changes the on-screen hints.
pub fn classify(_kind: PickKind, down: (i32, i32), up: (i32, i32)) -> PickOutcome {
    if is_drag(down, up) {
        PickOutcome::Rect(drag_rect(down, up))
    } else {
        PickOutcome::Point {
            x: down.0,
            y: down.1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_vs_drag() {
        assert_eq!(
            classify(PickKind::Click, (10, 10), (12, 13)),
            PickOutcome::Point { x: 10, y: 10 }
        );
        assert_eq!(
            classify(PickKind::Box, (100, 50), (40, 80)),
            PickOutcome::Rect(Rect::new(40, 50, 61, 31))
        );
        assert_eq!(
            classify(PickKind::Click, (-200, 5), (-100, 5)),
            PickOutcome::Rect(Rect::new(-200, 5, 101, 1))
        );
    }
}
