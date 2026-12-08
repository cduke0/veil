//! Game detection and paced areas, with synthetic windows only.

use super::*;
use crate::config::Config;

const SCOPE: Rect = Rect::new(0, 0, 1920, 1080);

fn app(exe: &str, class: &str) -> AppIdentity {
    AppIdentity {
        exe: exe.into(),
        title: String::new(),
        class: class.into(),
    }
}

fn win(id: WindowId, exe: &str, rect: Rect, z: u32) -> WindowInfo {
    WindowInfo {
        id,
        pid: id as u32,
        rect,
        z,
        app: app(exe, ""),
        kind: WindowKind::Normal,
        url: None,
        foreground: false,
        verified: true,
        first_seen_ms: 0,
        private_browsing: Default::default(),
    }
}

const NONE: GameSignals = GameSignals {
    windows_game_list: false,
    in_game_library: false,
    d3d_full_screen: false,
    covers_monitor: false,
};

fn full_screen() -> GameSignals {
    GameSignals {
        covers_monitor: true,
        ..NONE
    }
}

#[test]
fn games_need_positive_evidence() {
    let normal = WindowKind::Normal;
    // Known exes, Unreal shipping builds, FiveM and engine classes.
    assert!(is_game(&app("cs2.exe", "SDL_app"), normal, &NONE));
    assert!(is_game(
        &app(r"C:\Games\VALORANT-Win64-Shipping.exe", ""),
        normal,
        &NONE
    ));
    assert!(is_game(
        &app("fivem_b3095_gtaprocess.exe", "grcWindow"),
        normal,
        &NONE
    ));
    assert!(is_game(
        &app("anything.exe", "UnityWndClass"),
        normal,
        &NONE
    ));
    assert!(is_game(&app("thing.exe", "UnrealWindow"), normal, &NONE));
    // Windows' own game list.
    let listed = GameSignals {
        windows_game_list: true,
        ..NONE
    };
    assert!(is_game(&app("indie.exe", "Window"), normal, &listed));
    // An unknown app is not a game, however it is shown.
    assert!(!is_game(&app("tool.exe", "Window"), normal, &NONE));
    assert!(!is_game(&app("tool.exe", "Window"), normal, &full_screen()));
}

#[test]
fn weak_signs_count_only_with_a_full_screen_window() {
    let normal = WindowKind::Normal;
    let library = GameSignals {
        in_game_library: true,
        ..NONE
    };
    // A tool shipped through Steam (an editor, a wallpaper app) in a window.
    assert!(!is_game(&app("tool.exe", "Window"), normal, &library));
    assert!(is_game(
        &app("tool.exe", "Window"),
        normal,
        &GameSignals {
            covers_monitor: true,
            ..library
        }
    ));
    // SDL and GLFW windows are games only when they fill the monitor.
    assert!(!is_game(&app("javaw.exe", "GLFW30"), normal, &NONE));
    assert!(is_game(&app("javaw.exe", "GLFW30"), normal, &full_screen()));
    // Exclusive full-screen Direct3D: a game when the window fills its
    // monitor (the shell's state alone could belong to another window).
    let d3d = GameSignals {
        d3d_full_screen: true,
        ..NONE
    };
    assert!(!is_game(&app("x.exe", "W"), normal, &d3d));
    assert!(is_game(
        &app("x.exe", "W"),
        normal,
        &GameSignals {
            covers_monitor: true,
            ..d3d
        }
    ));
}

#[test]
fn launchers_browsers_and_text_apps_are_never_games() {
    let everything = GameSignals {
        windows_game_list: true,
        in_game_library: true,
        d3d_full_screen: true,
        covers_monitor: true,
    };
    let normal = WindowKind::Normal;
    for exe in [
        "steam.exe",
        "steamwebhelper.exe",
        "EpicGamesLauncher.exe",
        "RiotClientUx.exe",
        "LeagueClientUx.exe",
        "Battle.net.exe",
        "EADesktop.exe",
        "upc.exe",
        "obs64.exe",
        // Apps Veil knows as something else.
        "chrome.exe",
        "msedge.exe",
        "discord.exe",
        "code.exe",
        "windowsterminal.exe",
        "bitwarden.exe",
        "veil.exe",
    ] {
        assert!(
            !is_game(&app(exe, "UnityWndClass"), normal, &everything),
            "{exe}"
        );
    }
    // Only ordinary windows: a game's popups and toasts are not the game.
    for kind in [
        WindowKind::Popup,
        WindowKind::Toast,
        WindowKind::AutofillPopup,
        WindowKind::VeilOwn,
    ] {
        assert!(!is_game(&app("cs2.exe", "SDL_app"), kind, &everything));
    }
    assert!(!is_game(&app("", "UnityWndClass"), normal, &everything));
}

#[test]
fn game_libraries_are_matched_by_folder() {
    assert!(in_game_library(
        r"D:\SteamLibrary\steamapps\common\Some Game\game.exe"
    ));
    assert!(in_game_library(r"C:\Program Files\Epic Games\X\x.exe"));
    assert!(in_game_library("C:/XboxGames/Thing/Content/thing.exe"));
    assert!(in_game_library(r"C:\Riot Games\VALORANT\live\VALORANT.exe"));
    assert!(!in_game_library(r"C:\Program Files\Steam\steam.exe"));
    assert!(!in_game_library(r"C:\Tools\steamapps-backup.exe"));
    assert!(!in_game_library(""));
}

fn config(mode: bool, skip: bool) -> Config {
    let mut c = Config::default();
    c.game.mode = mode;
    c.game.skip_moving_pictures = skip;
    c
}

fn areas(cfg: &Config, windows: &[WindowInfo], game: Option<WindowId>) -> Vec<PacedArea> {
    paced_areas(&PaceInput {
        config: cfg,
        scope: SCOPE,
        shared_window: None,
        windows,
        game,
    })
}

fn total(areas: &[PacedArea], pace: Pace) -> i64 {
    areas
        .iter()
        .filter(|a| a.pace == pace)
        .map(|a| a.rect.area())
        .sum()
}

#[test]
fn game_mode_slows_the_game_picture_minus_everything_above_it() {
    let game = win(1, "cs2.exe", SCOPE, 2);
    let chat = win(2, "chat.exe", Rect::new(1500, 100, 300, 400), 1);
    let toast = WindowInfo {
        kind: WindowKind::Toast,
        ..win(3, "notifier.exe", Rect::new(1600, 900, 300, 120), 0)
    };
    let windows = vec![game.clone(), chat.clone(), toast.clone()];
    let a = areas(&config(true, false), &windows, Some(1));
    let every = Pace::Every(GAME_CHECK_MS);
    assert!(a.iter().all(|a| a.pace == every));
    assert_eq!(
        total(&a, every),
        SCOPE.area() - chat.rect.area() - toast.rect.area()
    );
    for area in &a {
        assert!(!area.rect.intersects(&chat.rect), "nothing over the game");
        assert!(!area.rect.intersects(&toast.rect));
    }
    // No game in front: nothing changes.
    assert!(areas(&config(true, false), &windows, None).is_empty());
    // Game mode off and no skip: nothing either.
    assert!(areas(&config(false, false), &windows, Some(1)).is_empty());
}

#[test]
fn game_mode_never_reads_less_than_the_user_asked() {
    let windows = vec![win(1, "cs2.exe", SCOPE, 0)];
    let mut cfg = config(true, false);
    // "Always": every change is read, game or not.
    cfg.performance.motion_check_ms = 0;
    assert!(areas(&cfg, &windows, Some(1)).is_empty());
    // Already slower than game mode's pace.
    cfg.performance.motion_check_ms = GAME_CHECK_MS;
    assert!(areas(&cfg, &windows, Some(1)).is_empty());
    cfg.performance.motion_check_ms = 250;
    assert_eq!(
        areas(&cfg, &windows, Some(1))[0].pace,
        Pace::Every(GAME_CHECK_MS)
    );
}

#[test]
fn skip_leaves_the_game_and_video_windows_but_not_text_apps() {
    let windows = vec![
        win(1, "cs2.exe", Rect::new(0, 0, 960, 1080), 3),
        win(2, "chrome.exe", Rect::new(960, 0, 960, 540), 2),
        win(3, "windowsterminal.exe", Rect::new(960, 540, 960, 540), 1),
        WindowInfo {
            kind: WindowKind::Popup,
            ..win(4, "chrome.exe", Rect::new(1000, 100, 200, 100), 0)
        },
    ];
    let a = areas(&config(true, true), &windows, Some(1));
    assert_eq!(total(&a, Pace::AtRest), 960 * 1080);
    // The browser minus its own popup, which is never a video.
    assert_eq!(total(&a, Pace::VideoAtRest), 960 * 540 - 200 * 100);
    assert!(
        a.iter()
            .all(|x| !x.rect.intersects(&windows[2].rect) && !x.rect.intersects(&windows[3].rect))
    );
    // Skip works without game mode too: the game is a moving picture like
    // any video then, and gets the same proof.
    let a = areas(&config(false, true), &windows, Some(1));
    assert_eq!(total(&a, Pace::AtRest), 960 * 1080);
    // No game: the game's window is just another window that may play video.
    let a = areas(&config(true, true), &windows, None);
    assert_eq!(total(&a, Pace::AtRest), 0);
    assert_eq!(
        total(&a, Pace::VideoAtRest),
        960 * 1080 + 960 * 540 - 200 * 100
    );
}

#[test]
fn paranoid_never_paces_anything() {
    let windows = vec![win(1, "cs2.exe", SCOPE, 0)];
    let mut cfg = config(true, true);
    cfg.strictness = Strictness::Paranoid;
    assert!(areas(&cfg, &windows, Some(1)).is_empty());
    cfg.strictness = Strictness::Relaxed;
    assert!(!areas(&cfg, &windows, Some(1)).is_empty());
}

#[test]
fn window_shares_only_pace_the_shared_window() {
    let windows = vec![
        win(1, "cs2.exe", Rect::new(0, 0, 800, 600), 1),
        win(2, "chrome.exe", Rect::new(900, 0, 800, 600), 0),
    ];
    let cfg = config(true, true);
    let shared = |id| {
        paced_areas(&PaceInput {
            config: &cfg,
            scope: windows[id as usize - 1].rect,
            shared_window: Some(id),
            windows: &windows,
            game: Some(1),
        })
    };
    let a = shared(1);
    assert_eq!(a.len(), 1);
    assert_eq!(
        a[0],
        PacedArea {
            rect: windows[0].rect,
            pace: Pace::AtRest
        }
    );
    let b = shared(2);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].pace, Pace::VideoAtRest);
}

#[test]
fn highlights_pause_for_a_focused_game_by_default() {
    let mut cfg = Config::default();
    assert!(!cfg.game.mode, "game mode itself is the user's choice");
    assert!(hide_highlights_for_game(&cfg, Some(1)));
    assert!(!hide_highlights_for_game(&cfg, None));
    cfg.game.hide_highlights = false;
    assert!(!hide_highlights_for_game(&cfg, Some(1)));
    // Nothing is read less by default.
    let windows = vec![win(1, "cs2.exe", SCOPE, 0)];
    assert!(areas(&Config::default(), &windows, Some(1)).is_empty());
}

#[test]
fn too_many_pieces_means_no_area() {
    let game = win(1, "cs2.exe", SCOPE, 1000);
    let mut windows = vec![game];
    // A checkerboard of small windows over the game.
    let mut z = 0;
    for row in 0..12 {
        for col in 0..12 {
            windows.push(win(
                100 + z as u64,
                "chat.exe",
                Rect::new(col * 160 + 40, row * 90 + 20, 20, 20),
                z,
            ));
            z += 1;
        }
    }
    let a = areas(&config(true, false), &windows, Some(1));
    assert!(a.is_empty(), "when in doubt, read as usual");
}
