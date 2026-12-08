//! The windows a safe-start check offered to minimize ("Hide it").
//!
//! Each check gets a random id, and each window it offers a random opaque
//! id: nothing about the window (no handle, title or exe) crosses the
//! pipe. `safeStart.hide` only acts on ids of the latest check, each once,
//! for a few minutes, and only on a window still owned by the process that
//! owned it at check time (a closed window's handle can be reused).

use std::collections::BTreeMap;

use veil_core::safe_start::Findings;
use veil_core::scene::WindowId;
use veil_protocol::{SafeStartReport, SafeStartText, SafeStartWindows};

/// How long the ids of a check stay good.
pub const CHECK_TTL_MS: u64 = 10 * 60_000;

/// Why `safeStart.hide` refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Not the latest check, or it's too old.
    UnknownCheck,
    /// An id this check never offered.
    UnknownWindow,
}

/// One check: its id and the windows it offered.
pub struct SafeStartRun {
    check_id: String,
    made_ms: u64,
    /// Opaque id → (window, owning process); `None` once minimized.
    windows: BTreeMap<String, Option<(WindowId, u32)>>,
}

impl std::fmt::Debug for SafeStartRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SafeStartRun")
            .field("windows", &self.windows.len())
            .finish_non_exhaustive()
    }
}

impl SafeStartRun {
    pub fn new(now_ms: u64) -> Self {
        Self {
            check_id: crate::random_hex(8),
            made_ms: now_ms,
            windows: BTreeMap::new(),
        }
    }

    pub fn check_id(&self) -> &str {
        &self.check_id
    }

    /// Offer a window: its new opaque id.
    pub fn offer(&mut self, window: WindowId, pid: u32) -> String {
        loop {
            let id = crate::random_hex(8);
            if !self.windows.contains_key(&id) {
                self.windows.insert(id.clone(), Some((window, pid)));
                return id;
            }
        }
    }

    /// The windows to minimize for `ids` (all offered ones when `None`),
    /// each only once. Nothing is taken when any id is unknown.
    pub fn take(
        &mut self,
        check_id: &str,
        ids: Option<&[String]>,
        now_ms: u64,
    ) -> Result<Vec<(WindowId, u32)>, Refused> {
        if check_id != self.check_id || now_ms.saturating_sub(self.made_ms) > CHECK_TTL_MS {
            return Err(Refused::UnknownCheck);
        }
        let wanted: Vec<String> = match ids {
            Some(ids) => {
                if ids.iter().any(|id| !self.windows.contains_key(id)) {
                    return Err(Refused::UnknownWindow);
                }
                ids.to_vec()
            }
            None => self.windows.keys().cloned().collect(),
        };
        Ok(wanted
            .iter()
            .filter_map(|id| self.windows.get_mut(id).and_then(Option::take))
            .collect())
    }
}

/// The report for the pipe: kinds and counts, and an opaque id for each
/// window `offer` accepts (it returns `None` for one that can't be offered).
pub fn report(
    check_id: &str,
    findings: &Findings,
    complete: bool,
    mut offer: impl FnMut(WindowId) -> Option<String>,
) -> SafeStartReport {
    SafeStartReport {
        check_id: check_id.to_string(),
        clean: findings.is_clean(),
        complete,
        windows: findings
            .windows
            .iter()
            .map(|w| SafeStartWindows {
                category: w.category,
                count: u32::try_from(w.windows.len()).unwrap_or(u32::MAX),
                ids: w.hideable.iter().filter_map(|id| offer(*id)).collect(),
            })
            .collect(),
        text: findings
            .text
            .iter()
            .map(|t| SafeStartText {
                category: t.category,
                count: t.count,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_core::Category;
    use veil_core::safe_start::{TextFind, WindowFind};

    #[test]
    fn every_check_and_window_gets_a_new_opaque_id() {
        let mut a = SafeStartRun::new(0);
        let mut b = SafeStartRun::new(0);
        assert_ne!(a.check_id(), b.check_id());
        let x = a.offer(1234, 7);
        let y = b.offer(1234, 7);
        assert_ne!(x, y, "ids are per check");
        assert!(!x.contains("1234"), "the window handle never shows");
        assert_eq!(x.len(), 16);
        assert!(!format!("{a:?}").contains("1234"));
    }

    #[test]
    fn hide_takes_only_ids_this_check_offered_once() {
        let mut run = SafeStartRun::new(1_000);
        let check = run.check_id().to_string();
        let one = run.offer(11, 100);
        let two = run.offer(22, 200);
        // Another check's id, or an id never offered: nothing at all.
        assert_eq!(
            run.take("not-this-check", None, 1_000),
            Err(Refused::UnknownCheck)
        );
        assert_eq!(
            run.take(&check, Some(&[one.clone(), "made-up".into()]), 1_000),
            Err(Refused::UnknownWindow)
        );
        assert_eq!(
            run.take(&check, Some(std::slice::from_ref(&one)), 1_000),
            Ok(vec![(11, 100)])
        );
        // Each window once.
        assert_eq!(
            run.take(&check, Some(std::slice::from_ref(&one)), 1_000),
            Ok(vec![])
        );
        assert_eq!(run.take(&check, None, 1_000), Ok(vec![(22, 200)]));
        assert_eq!(run.take(&check, None, 1_000), Ok(vec![]));
        let _ = two;
    }

    #[test]
    fn old_checks_expire() {
        let mut run = SafeStartRun::new(1_000);
        let check = run.check_id().to_string();
        run.offer(11, 100);
        assert_eq!(
            run.take(&check, None, 1_000 + CHECK_TTL_MS + 1),
            Err(Refused::UnknownCheck)
        );
    }

    #[test]
    fn the_report_has_kinds_counts_and_opaque_ids_only() {
        let mut run = SafeStartRun::new(0);
        let findings = Findings {
            windows: vec![WindowFind {
                category: Category::PasswordManager,
                windows: vec![5, 6],
                hideable: vec![6],
            }],
            text: vec![TextFind {
                category: Category::ApiKey,
                count: 2,
            }],
        };
        let r = report("c1", &findings, true, |w| Some(run.offer(w, 1)));
        assert!(!r.clean);
        assert!(r.complete);
        assert_eq!(r.windows[0].category, Category::PasswordManager);
        assert_eq!(r.windows[0].count, 2);
        assert_eq!(r.windows[0].ids.len(), 1);
        assert_eq!(r.text[0].count, 2);
        let wire = serde_json::to_string(&r).unwrap();
        assert!(!wire.contains("\"5\"") && !wire.contains(":6"));
        // A window that can't be offered keeps its count, without an id.
        let r = report(run.check_id(), &findings, false, |_| None);
        assert_eq!(r.windows[0].count, 2);
        assert!(r.windows[0].ids.is_empty());
        assert_eq!(r.check_id, run.check_id());
    }
}
