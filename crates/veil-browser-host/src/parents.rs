//! Which browser process started us. Chrome starts native hosts from its
//! browser process, on Windows through `cmd.exe`, so we walk up the parent
//! chain to the first known Chromium browser.

use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    /// Executable file name, e.g. `chrome.exe`.
    pub exe: String,
}

pub const BROWSER_EXES: [&str; 6] = [
    "chrome.exe",
    "msedge.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
    "chromium.exe",
];

/// Parent pids are only hints (a pid can be reused after its process exits),
/// so the walk is bounded and stops at a loop.
const MAX_HOPS: usize = 32;

/// The first ancestor of `me` that is a known browser; failing that the
/// nearest ancestor that isn't `cmd.exe`.
pub fn browser_ancestor(table: &[Process], me: u32) -> Option<u32> {
    let find = |pid: u32| table.iter().find(|p| p.pid == pid);
    let mut seen = HashSet::from([me]);
    let mut fallback = None;
    let mut pid = find(me)?.parent;
    for _ in 0..MAX_HOPS {
        if pid == 0 || !seen.insert(pid) {
            break;
        }
        let Some(p) = find(pid) else { break };
        if is_browser(&p.exe) {
            return Some(p.pid);
        }
        if fallback.is_none() && !p.exe.eq_ignore_ascii_case("cmd.exe") {
            fallback = Some(p.pid);
        }
        pid = p.parent;
    }
    fallback
}

fn is_browser(exe: &str) -> bool {
    BROWSER_EXES.iter().any(|b| exe.eq_ignore_ascii_case(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, parent: u32, exe: &str) -> Process {
        Process {
            pid,
            parent,
            exe: exe.into(),
        }
    }

    #[test]
    fn finds_the_browser_through_cmd() {
        let table = [
            p(4, 0, "System"),
            p(100, 4, "explorer.exe"),
            p(200, 100, "chrome.exe"),
            p(300, 200, "cmd.exe"),
            p(400, 300, "veil-browser-host.exe"),
        ];
        assert_eq!(browser_ancestor(&table, 400), Some(200));
    }

    #[test]
    fn matches_every_known_browser_in_any_case() {
        for exe in [
            "MSEDGE.EXE",
            "Brave.exe",
            "opera.exe",
            "vivaldi.exe",
            "chromium.exe",
        ] {
            let table = [p(10, 0, exe), p(20, 10, "host.exe")];
            assert_eq!(browser_ancestor(&table, 20), Some(10), "{exe}");
        }
    }

    #[test]
    fn falls_back_to_the_nearest_ancestor_that_is_not_cmd() {
        let table = [
            p(100, 0, "explorer.exe"),
            p(200, 100, "arc.exe"),
            p(300, 200, "cmd.exe"),
            p(400, 300, "host.exe"),
        ];
        assert_eq!(browser_ancestor(&table, 400), Some(200));
    }

    #[test]
    fn gives_up_on_loops_missing_parents_and_strangers() {
        // A pid reused into a loop.
        let table = [p(1, 2, "cmd.exe"), p(2, 1, "cmd.exe"), p(3, 1, "host.exe")];
        assert_eq!(browser_ancestor(&table, 3), None);
        // The parent already exited.
        assert_eq!(browser_ancestor(&[p(3, 99, "host.exe")], 3), None);
        // We aren't in the table at all.
        assert_eq!(browser_ancestor(&[p(1, 0, "chrome.exe")], 3), None);
    }
}
