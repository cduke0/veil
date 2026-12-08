//! Mapping Discord/Electron source ids to capture targets.

use veil_core::Rect;

use crate::CaptureError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureTarget {
    /// A whole monitor, identified by its desktop rect (stable across
    /// enumeration order changes).
    Monitor { rect: Rect },
    /// A single window (HWND).
    Window { hwnd: u64 },
}

/// A parsed Electron/Chromium desktop-capturer id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceId {
    /// "screen:<n>:<k>".
    Screen(u64),
    /// "window:<hwnd>:<k>".
    Window(u64),
    /// "screen-handle:<hmonitor>": Discord's Entire Screen tab (2026) names a
    /// monitor by its HMONITOR value.
    MonitorHandle(u64),
}

/// One monitor as Windows enumerates it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorDesc {
    /// Desktop physical pixels.
    pub rect: Rect,
    /// HMONITOR value.
    pub handle: u64,
    pub primary: bool,
}

/// Parse "screen:<n>:<k>" / "window:<hwnd>:<k>" (the trailing part is
/// optional) and "screen-handle:<hmonitor>".
pub fn parse_source_id(source_id: &str) -> Option<SourceId> {
    let mut parts = source_id.trim().split(':');
    let kind = parts.next()?;
    let n = parts.next()?.trim().parse::<u64>().ok()?;
    if let Some(rest) = parts.next()
        && rest.trim().parse::<i64>().is_err()
    {
        return None;
    }
    if parts.next().is_some() {
        return None;
    }
    match kind {
        "screen" => Some(SourceId::Screen(n)),
        "window" if n != 0 => Some(SourceId::Window(n)),
        "screen-handle" if n != 0 => Some(SourceId::MonitorHandle(n)),
        _ => None,
    }
}

/// Which monitor "screen:<n>" means without display bounds.
///
/// Heuristic: `n` is the monitor's index in EnumDisplayMonitors order. Chromium
/// builds that enumerate screens through Windows.Graphics.Capture use the
/// HMONITOR value as the id instead; those values are never small, so an `n`
/// that is not a valid index but equals a monitor handle selects that monitor.
pub fn screen_monitor(n: u64, monitors: &[MonitorDesc]) -> Option<MonitorDesc> {
    if let Ok(i) = usize::try_from(n)
        && i < monitors.len()
    {
        return Some(monitors[i]);
    }
    monitors.iter().copied().find(|m| m.handle == n)
}

/// The monitor a desktop rect refers to: an exact match first, otherwise the
/// one it overlaps most. `None` if it is on no monitor.
pub fn best_monitor_for_rect(rect: &Rect, monitors: &[MonitorDesc]) -> Option<MonitorDesc> {
    if let Some(m) = monitors.iter().find(|m| m.rect == *rect) {
        return Some(*m);
    }
    monitors
        .iter()
        .map(|m| (m.rect.intersect(rect).area(), m))
        .filter(|(a, _)| *a > 0)
        .max_by_key(|(a, _)| *a)
        .map(|(_, m)| *m)
}

/// Resolve "screen:<n>:0" / "window:<hwnd>:0".
///
/// For screens, `display_bounds` (physical pixels, from the mod via
/// Electron's `screen` API) wins; otherwise `<n>` is treated as the monitor's
/// index in EnumDisplayMonitors order (see [`screen_monitor`] for the HMONITOR
/// fallback). Window ids are not checked here; `Pipeline::start_capture`
/// reports a window that no longer exists.
pub fn resolve_source_id(
    source_id: &str,
    display_bounds: Option<Rect>,
) -> Result<CaptureTarget, CaptureError> {
    match parse_source_id(source_id) {
        Some(SourceId::Window(hwnd)) => Ok(CaptureTarget::Window { hwnd }),
        Some(SourceId::Screen(n)) => {
            if let Some(rect) = display_bounds.filter(|r| !r.is_empty()) {
                return Ok(CaptureTarget::Monitor { rect });
            }
            screen_monitor(n, &monitors())
                .map(|m| CaptureTarget::Monitor { rect: m.rect })
                .ok_or_else(|| CaptureError::SourceNotFound(source_id.into()))
        }
        Some(SourceId::MonitorHandle(h)) => monitors()
            .into_iter()
            .find(|m| m.handle == h)
            .map(|m| CaptureTarget::Monitor { rect: m.rect })
            .ok_or_else(|| CaptureError::SourceNotFound(source_id.into())),
        None => Err(CaptureError::SourceNotFound(source_id.into())),
    }
}

/// Monitors in EnumDisplayMonitors order (empty off Windows).
pub fn monitors() -> Vec<MonitorDesc> {
    #[cfg(windows)]
    {
        crate::win::monitors::enumerate()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mons() -> Vec<MonitorDesc> {
        vec![
            MonitorDesc {
                rect: Rect::new(0, 0, 2560, 1440),
                handle: 65537,
                primary: true,
            },
            MonitorDesc {
                rect: Rect::new(-1920, 200, 1920, 1080),
                handle: 65539,
                primary: false,
            },
        ]
    }

    #[test]
    fn parses_ids() {
        assert_eq!(parse_source_id("screen:1:0"), Some(SourceId::Screen(1)));
        assert_eq!(parse_source_id("screen:0"), Some(SourceId::Screen(0)));
        assert_eq!(
            parse_source_id("window:132456:0"),
            Some(SourceId::Window(132456))
        );
        assert_eq!(parse_source_id("window:0:0"), None);
        // Discord 2026: application picker and Entire Screen tab.
        assert_eq!(
            parse_source_id("window:198540"),
            Some(SourceId::Window(198540))
        );
        assert_eq!(
            parse_source_id("screen-handle:65673"),
            Some(SourceId::MonitorHandle(65673))
        );
        assert_eq!(parse_source_id("screen-handle:0"), None);
        assert_eq!(parse_source_id("prepicked:screen"), None);
        assert_eq!(parse_source_id("window:abc:0"), None);
        assert_eq!(parse_source_id("tab:1:0"), None);
        assert_eq!(parse_source_id("screen:1:0:9"), None);
        assert_eq!(parse_source_id(""), None);
    }

    #[test]
    fn screen_index_then_handle() {
        let m = mons();
        assert_eq!(screen_monitor(0, &m).unwrap().rect, m[0].rect);
        assert_eq!(screen_monitor(1, &m).unwrap().rect, m[1].rect);
        assert_eq!(screen_monitor(65539, &m).unwrap().rect, m[1].rect);
        assert!(screen_monitor(2, &m).is_none());
    }

    #[test]
    fn monitor_for_rect_prefers_exact_then_overlap() {
        let m = mons();
        assert_eq!(best_monitor_for_rect(&m[1].rect, &m).unwrap().handle, 65539);
        // Slightly off (scaling rounding): biggest overlap wins.
        let r = Rect::new(-1900, 210, 1920, 1080);
        assert_eq!(best_monitor_for_rect(&r, &m).unwrap().handle, 65539);
        assert!(best_monitor_for_rect(&Rect::new(9000, 9000, 10, 10), &m).is_none());
    }

    #[test]
    fn display_bounds_win_and_windows_pass_through() {
        let b = Rect::new(100, 0, 1280, 720);
        assert_eq!(
            resolve_source_id("screen:5:0", Some(b)).unwrap(),
            CaptureTarget::Monitor { rect: b }
        );
        assert_eq!(
            resolve_source_id("window:42:0", None).unwrap(),
            CaptureTarget::Window { hwnd: 42 }
        );
        assert!(resolve_source_id("bogus", None).is_err());
        assert!(resolve_source_id("screen:999:0", None).is_err());
    }
}
