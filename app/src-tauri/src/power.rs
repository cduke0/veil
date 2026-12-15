//! Turning Veil off and on (docs/app.md#turning-veil-off).
//!
//! Off is `off.json` next to engine.json. While it's there the engine won't
//! start, and neither the app nor the Discord mod starts it, so nothing of
//! Veil runs. The engine writes it as it turns off (`engine.shutdown`); the
//! app writes it itself only when there's no engine to ask. Opening Veil
//! removes it. A launch at login (`--tray`) leaves Veil off.

use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

use veil_protocol::paths::OffMarker;

use crate::paths::AppPaths;

pub fn is_off(paths: &AppPaths) -> bool {
    paths.off_marker.exists()
}

/// Turn Veil back on. Returns whether it was off.
pub fn turn_on(paths: &AppPaths) -> io::Result<bool> {
    match std::fs::remove_file(&paths.off_marker) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Mark Veil off, when no engine is running to do it.
pub fn mark_off(paths: &AppPaths) -> io::Result<()> {
    if is_off(paths) {
        return Ok(());
    }
    if let Some(dir) = paths.off_marker.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    let text = serde_json::to_string(&OffMarker { since })?;
    std::fs::write(&paths.off_marker, text)
}

/// Should this launch go on? A start at login while Veil is off doesn't;
/// any other launch is the user opening Veil, which turns it back on.
pub fn on_launch(paths: &AppPaths, wants_window: bool) -> bool {
    if !wants_window {
        return !is_off(paths);
    }
    match turn_on(paths) {
        Ok(true) => tracing::info!("Veil was off; opening it turns it back on"),
        Ok(false) => {}
        Err(e) => tracing::warn!(kind = ?e.kind(), "couldn't turn Veil back on"),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox() -> (tempfile::TempDir, AppPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::resolve(Some(dir.path().to_path_buf()));
        (dir, paths)
    }

    #[test]
    fn off_until_turned_on() {
        let (_dir, paths) = sandbox();
        assert!(!is_off(&paths));
        mark_off(&paths).unwrap();
        assert!(is_off(&paths));
        let marker: OffMarker =
            serde_json::from_str(&std::fs::read_to_string(&paths.off_marker).unwrap()).unwrap();
        assert!(marker.since > 0);
        // Marking it again keeps the first time.
        mark_off(&paths).unwrap();
        assert_eq!(
            serde_json::from_str::<OffMarker>(&std::fs::read_to_string(&paths.off_marker).unwrap())
                .unwrap(),
            marker
        );
        assert!(turn_on(&paths).unwrap());
        assert!(!is_off(&paths));
        assert!(!turn_on(&paths).unwrap());
    }

    #[test]
    fn a_start_at_login_stays_off_and_opening_veil_turns_it_on() {
        let (_dir, paths) = sandbox();
        assert!(on_launch(&paths, false));
        mark_off(&paths).unwrap();
        assert!(!on_launch(&paths, false));
        assert!(is_off(&paths));
        assert!(on_launch(&paths, true));
        assert!(!is_off(&paths));
        assert!(on_launch(&paths, false));
    }

    #[test]
    fn marking_off_makes_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::resolve(Some(dir.path().join("not-yet")));
        mark_off(&paths).unwrap();
        assert!(is_off(&paths));
    }
}
