//! Is the focused window a game? What Windows already knows, gathered for
//! `veil_core::games::is_game` (the rules themselves are pure and live
//! there):
//!
//! - Windows' own game list: the games the Xbox app and Game Bar matched to
//!   an installed exe, and anything the user marked "Remember this is a
//!   game" in Game Bar (`HKCU\System\GameConfigStore\Children`, entries of
//!   type 1 with a `MatchedExeFullPath`);
//! - whether the exe lies in a game library folder;
//! - whether the shell reports an exclusive full-screen Direct3D app
//!   (`SHQueryUserNotificationState`);
//! - whether the window covers its whole monitor.
//!
//! Exe paths are the user's own and may be private: they are compared here
//! and never logged or sent anywhere. Only "game or not" leaves this module.

use std::collections::{HashMap, HashSet};

use veil_core::Rect;
use veil_core::games::{self, GameSignals};
use veil_core::scene::{AppIdentity, WindowKind};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
    RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::core::{PCWSTR, PWSTR, w};

use super::util::process_path;

/// Windows' game list is read again after this long.
const LIST_REFRESH_MS: u64 = 60_000;
/// Most entries read from it (it holds about a hundred on a gaming PC).
const LIST_MAX: u32 = 4_096;

/// What is known per process: (in a game library, in Windows' game list).
#[derive(Default)]
pub struct GameFacts {
    by_pid: HashMap<u32, (bool, bool)>,
    list: HashSet<String>,
    list_ms: Option<u64>,
}

impl GameFacts {
    /// Forget processes that left the window list (a reused pid is looked
    /// up again).
    pub fn retain_pids(&mut self, live: &HashSet<u32>) {
        self.by_pid.retain(|pid, _| live.contains(pid));
    }

    fn facts(&mut self, pid: u32, now: u64) -> (bool, bool) {
        if let Some(f) = self.by_pid.get(&pid) {
            return *f;
        }
        if self
            .list_ms
            .is_none_or(|t| now.saturating_sub(t) >= LIST_REFRESH_MS)
        {
            self.list = windows_game_list();
            self.list_ms = Some(now);
        }
        let f = match process_path(pid) {
            Some(path) => {
                let path = path.to_lowercase();
                (games::in_game_library(&path), self.list.contains(&path))
            }
            None => (false, false),
        };
        self.by_pid.insert(pid, f);
        f
    }

    /// Is this (foreground) window a game?
    pub fn is_game(
        &mut self,
        pid: u32,
        app: &AppIdentity,
        kind: WindowKind,
        rect: &Rect,
        monitor: &Rect,
        now: u64,
    ) -> bool {
        // Cheap rules first: most foreground windows are no game, and
        // known ones need no lookups.
        let none = GameSignals::default();
        if games::is_game(app, kind, &none) {
            return true;
        }
        if kind != WindowKind::Normal
            || veil_core::apps::classify_app(app) != veil_core::apps::AppClass::Other
        {
            return false;
        }
        let (in_game_library, windows_game_list) = self.facts(pid, now);
        let covers_monitor = !monitor.is_empty() && rect.contains(monitor);
        let signals = GameSignals {
            windows_game_list,
            in_game_library,
            d3d_full_screen: covers_monitor && d3d_full_screen(),
            covers_monitor,
        };
        games::is_game(app, kind, &signals)
    }
}

/// The shell says an exclusive full-screen Direct3D app is running.
fn d3d_full_screen() -> bool {
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
}

/// Lowercase full exe paths in Windows' game list. Empty when it can't be
/// read (no Xbox app or Game Bar data): then only the other signs count.
fn windows_game_list() -> HashSet<String> {
    let mut out = HashSet::new();
    let mut key = HKEY::default();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"System\GameConfigStore\Children"),
            None,
            KEY_READ,
            &mut key,
        )
    };
    if opened != ERROR_SUCCESS {
        return out;
    }
    let mut name = [0u16; 256];
    for index in 0..LIST_MAX {
        let mut len = name.len() as u32;
        let r = unsafe {
            RegEnumKeyExW(
                key,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if r != ERROR_SUCCESS {
            break;
        }
        let mut sub = name[..len as usize].to_vec();
        sub.push(0);
        let sub = PCWSTR(sub.as_ptr());
        // Type 1 is a game; other types are entries Windows keeps for
        // other reasons.
        let mut kind = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let r = unsafe {
            RegGetValueW(
                key,
                sub,
                w!("Type"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut kind as *mut u32 as *mut _),
                Some(&mut size),
            )
        };
        if r != ERROR_SUCCESS || kind != 1 {
            continue;
        }
        let mut path = [0u16; 1024];
        let mut size = std::mem::size_of_val(&path) as u32;
        let r = unsafe {
            RegGetValueW(
                key,
                sub,
                w!("MatchedExeFullPath"),
                RRF_RT_REG_SZ,
                None,
                Some(path.as_mut_ptr() as *mut _),
                Some(&mut size),
            )
        };
        if r != ERROR_SUCCESS {
            continue;
        }
        let chars = (size as usize / 2).min(path.len());
        let text = String::from_utf16_lossy(&path[..chars]);
        let text = text.trim_end_matches('\0').trim();
        if !text.is_empty() {
            out.insert(text.to_lowercase());
        }
    }
    unsafe {
        let _ = RegCloseKey(key);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the real list once: it must not fail or hang, whatever is
    /// installed. Prints only a count.
    #[test]
    fn windows_game_list_reads_without_failing() {
        let list = windows_game_list();
        println!("games Windows knows: {}", list.len());
        assert!(list.iter().all(|p| p == &p.to_lowercase()));
    }

    #[test]
    fn this_test_process_is_no_game() {
        let mut facts = GameFacts::default();
        let pid = std::process::id();
        let app = AppIdentity {
            exe: "veil_sense-test.exe".into(),
            title: String::new(),
            class: "TestWindow".into(),
        };
        let monitor = Rect::new(0, 0, 1920, 1080);
        assert!(!facts.is_game(
            pid,
            &app,
            WindowKind::Normal,
            &Rect::new(0, 0, 800, 600),
            &monitor,
            0
        ));
        // Even full screen: no other sign says it's a game (unless the
        // shell reports exclusive Direct3D right now, which a test run
        // never does).
        let full = facts.is_game(pid, &app, WindowKind::Normal, &monitor, &monitor, 0);
        assert_eq!(full, d3d_full_screen());
        // A known game exe needs no lookups.
        let game = AppIdentity {
            exe: "cs2.exe".into(),
            ..app
        };
        assert!(facts.is_game(0, &game, WindowKind::Normal, &Rect::default(), &monitor, 0));
    }
}
