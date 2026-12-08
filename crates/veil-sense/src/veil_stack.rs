//! Which windows the highlight overlay has to know about to keep its boxes
//! off Veil's own windows.
//!
//! Veil's windows (the app, the viewer preview, heads-up notes) are excluded
//! from capture, so viewers never see them and nothing on them is hidden.
//! Highlights drawn over them only get in the user's way. Where a Veil window
//! is what the user sees, it sits above whatever the highlight marks, so the
//! overlay leaves those pixels alone. To know where a Veil window is what the
//! user sees it needs the Veil windows and the ordinary windows above them
//! that hide parts of them, in z-order. That stack is usually two or three
//! windows; this module picks it out of the full on-screen list.

use veil_core::scene::ScreenLayer;

/// The Veil windows in `on_screen` (topmost first, every visible opaque
/// top-level window) and the other windows above them that overlap at least
/// one of them. Empty when no Veil window is on screen.
pub fn veil_stack(on_screen: &[ScreenLayer]) -> Vec<ScreenLayer> {
    let Some(last) = on_screen.iter().rposition(|l| l.veil) else {
        return Vec::new();
    };
    let stack = &on_screen[..=last];
    stack
        .iter()
        .enumerate()
        .filter(|(i, l)| {
            l.veil
                || stack[i + 1..]
                    .iter()
                    .any(|below| below.veil && below.rect.intersects(&l.rect))
        })
        .map(|(_, l)| *l)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_core::Rect;

    fn layer(id: u64, rect: Rect, veil: bool) -> ScreenLayer {
        ScreenLayer { id, rect, veil }
    }

    #[test]
    fn nothing_without_a_veil_window() {
        let list = [
            layer(1, Rect::new(0, 0, 500, 500), false),
            layer(2, Rect::new(100, 100, 500, 500), false),
        ];
        assert!(veil_stack(&list).is_empty());
        assert!(veil_stack(&[]).is_empty());
    }

    #[test]
    fn keeps_veil_windows_and_what_covers_them_in_order() {
        let app = layer(10, Rect::new(200, 200, 800, 600), true);
        let preview = layer(11, Rect::new(1400, 800, 400, 240), true);
        // Above the app and overlapping it: hides part of it.
        let browser = layer(1, Rect::new(0, 0, 400, 400), false);
        // Above the app but elsewhere: irrelevant.
        let far = layer(2, Rect::new(1200, 0, 200, 100), false);
        // Below every Veil window: it can't hide them.
        let below = layer(3, Rect::new(0, 0, 1920, 1080), false);
        let list = [preview, browser, far, app, below];
        assert_eq!(veil_stack(&list), vec![preview, browser, app]);
    }

    #[test]
    fn a_window_between_two_veil_windows_only_counts_for_the_lower_one() {
        let top = layer(10, Rect::new(0, 0, 300, 300), true);
        let middle = layer(1, Rect::new(250, 250, 300, 300), false);
        let bottom = layer(11, Rect::new(500, 500, 300, 300), true);
        // `middle` overlaps both, and is above `bottom`: kept.
        assert_eq!(
            veil_stack(&[top, middle, bottom]),
            vec![top, middle, bottom]
        );
        // Overlapping only the Veil window above it: it hides nothing of it.
        let middle = layer(1, Rect::new(100, 100, 50, 50), false);
        assert_eq!(veil_stack(&[top, middle, bottom]), vec![top, bottom]);
    }
}
