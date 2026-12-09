//! Games and moving pictures: telling a game from other apps, and the parts
//! of the shared area whose moving pictures may be read less often (game
//! mode) or not at all while they keep moving (skip videos and gameplay).
//!
//! Pure logic. veil-sense gathers the evidence on Windows (see
//! [`GameSignals`]); the engine turns the window list and the focused game
//! into [`PacedArea`]s for the capture pipeline ([`paced_areas`]). An area
//! never decides on its own that something is left unread: capture applies
//! it only to tiles whose pixels prove a moving picture (they change frame
//! after frame with no scroll behind them, and nearly every pixel of the
//! tile changes, so nothing still sits in it: no text, popup or overlay) and
//! that lie outside every area covered until checked. See
//! docs/capture.md ("Games and videos").
//!
//! When in doubt it is not a game and not a video: every rule here can only
//! say "yes" on positive evidence, and anything unknown keeps the normal
//! reading.

use crate::apps::{self, AppClass};
use crate::config::{Config, Strictness};
use crate::geometry::Rect;
use crate::scene::{AppIdentity, WindowId, WindowInfo, WindowKind};

/// How often game mode reads the moving game picture (unless the user reads
/// moving pictures even less often, or on every change).
pub const GAME_CHECK_MS: u32 = 2_000;

/// What Windows tells veil-sense about a window, besides its identity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GameSignals {
    /// Windows' own game list (the Xbox app and Game Bar, including games
    /// the user marked with "Remember this is a game") knows this exe.
    pub windows_game_list: bool,
    /// The exe lives in a game library folder ([`in_game_library`]).
    pub in_game_library: bool,
    /// The shell reports an exclusive full-screen Direct3D app
    /// (`SHQueryUserNotificationState` = `QUNS_RUNNING_D3D_FULL_SCREEN`).
    pub d3d_full_screen: bool,
    /// The window covers its whole monitor (borderless or exclusive full
    /// screen), not just the work area.
    pub covers_monitor: bool,
}

/// Game executables Windows may not know (lowercase file names).
const GAME_EXES: &[&str] = &[
    "cs2.exe",
    "csgo.exe",
    "dota2.exe",
    "gta5.exe",
    "gta5_enhanced.exe",
    "gtav.exe",
    "robloxplayerbeta.exe",
    "league of legends.exe",
    "r5apex.exe",
    "r5apex_dx12.exe",
    "overwatch.exe",
    "rocketleague.exe",
    "eldenring.exe",
    "minecraft.windows.exe",
    "cod.exe",
    "destiny2.exe",
    "rainbowsix.exe",
    "rainbowsix_vulkan.exe",
    "tslgame.exe",
    "genshinimpact.exe",
    "starrail.exe",
    "zenlesszonezero.exe",
    "wow.exe",
    "wowclassic.exe",
    "hearthstone.exe",
    "diablo iv.exe",
    "lostark.exe",
    "warframe.x64.exe",
    "pathofexile_x64.exe",
    "pathofexile_x64steam.exe",
    "pathofexile2.exe",
    "rustclient.exe",
    "terraria.exe",
    "factorio.exe",
    "helldivers2.exe",
    "cyberpunk2077.exe",
    "witcher3.exe",
    "bg3.exe",
    "bg3_dx11.exe",
    "eurotrucks2.exe",
    "amtrucks.exe",
    "rdr2.exe",
    "fc26.exe",
    "nba2k26.exe",
    "deadlock.exe",
    "marvel-win64-shipping.exe",
];

/// Window classes that only game engines create.
const ENGINE_CLASSES: &[&str] = &[
    "unitywndclass",
    "unrealwindow",
    "valve001",
    "grcwindow",
    "cryengine",
    "riotwindowclass",
    "osuwindowclass",
];

/// Window classes of toolkits that games use but other programs do too:
/// they count only with a second sign (full screen, a game library).
const TOOLKIT_CLASSES: &[&str] = &["sdl_app", "glfw30", "lwjgl"];

/// Launchers, stores and game tools: they show account details, chats,
/// codes and payment pages, so they are never games, wherever they live.
const NEVER_GAMES: &[&str] = &[
    "steam.exe",
    "steamwebhelper.exe",
    "epicgameslauncher.exe",
    "epicwebhelper.exe",
    "riotclientservices.exe",
    "riotclientux.exe",
    "riotclientuxrender.exe",
    "leagueclient.exe",
    "leagueclientux.exe",
    "leagueclientuxrender.exe",
    "battle.net.exe",
    "agent.exe",
    "eadesktop.exe",
    "eabackgroundservice.exe",
    "origin.exe",
    "upc.exe",
    "ubisoftconnect.exe",
    "uplay.exe",
    "galaxyclient.exe",
    "xboxpcapp.exe",
    "xboxapp.exe",
    "gamingservices.exe",
    "gamebar.exe",
    "launcher.exe",
    "rockstarlauncher.exe",
    "socialclubhelper.exe",
    "playnite.desktopapp.exe",
    "playnite.fullscreenapp.exe",
    "heroic.exe",
    "itch.exe",
    "amazon games ui.exe",
    "minecraftlauncher.exe",
    "minecraft launcher.exe",
    "obs64.exe",
    "obs32.exe",
    "streamlabs obs.exe",
    "explorer.exe",
    "applicationframehost.exe",
];

/// Game library folders (lowercase, backslashes, surrounded by separators).
const GAME_LIBRARIES: &[&str] = &[
    r"\steamapps\common\",
    r"\epic games\",
    r"\riot games\",
    r"\xboxgames\",
    r"\gog games\",
    r"\gog galaxy\games\",
    r"\ubisoft game launcher\games\",
    r"\ea games\",
    r"\origin games\",
    r"\amazon games\library\",
    r"\rockstar games\",
    r"\itch\apps\",
];

/// Does this exe path lie in a game library folder (Steam, Epic, Riot,
/// Xbox, GOG, Ubisoft, EA, Amazon, Rockstar, itch)? The path is the user's
/// own and may be private: never log it.
pub fn in_game_library(path: &str) -> bool {
    let p = path.trim().to_ascii_lowercase().replace('/', "\\");
    GAME_LIBRARIES.iter().any(|lib| p.contains(lib))
}

fn exe_basename(exe: &str) -> String {
    exe.rsplit(['\\', '/'])
        .next()
        .unwrap_or(exe)
        .trim()
        .to_ascii_lowercase()
}

/// Unreal Engine shipping builds: `<Project>-Win64-Shipping.exe`.
fn unreal_shipping(exe: &str) -> bool {
    let stem = exe.strip_suffix(".exe").unwrap_or(exe);
    ["-win64-shipping", "-wingdk-shipping", "-win32-shipping"]
        .iter()
        .any(|s| stem.ends_with(s))
}

/// FiveM's game process: `FiveM_b3095_GTAProcess.exe` and the like.
fn fivem_game(exe: &str) -> bool {
    exe.starts_with("fivem_") && exe.ends_with("gtaprocess.exe")
}

/// Is this window a game? Only positive evidence says yes:
///
/// - never for anything that isn't an ordinary window, for apps Veil knows
///   as something else (browsers, terminals, editors, Discord, password
///   managers, authenticators, Veil) or for launchers and stores;
/// - yes for a known game exe, an Unreal shipping build, a game engine's
///   window class, or an exe in Windows' own game list;
/// - yes for a toolkit window class (SDL, GLFW) or an exe in a game library
///   folder only when the window also fills its monitor;
/// - yes for an exclusive full-screen Direct3D app filling its monitor.
pub fn is_game(app: &AppIdentity, kind: WindowKind, signals: &GameSignals) -> bool {
    if kind != WindowKind::Normal || apps::classify_app(app) != AppClass::Other {
        return false;
    }
    let exe = exe_basename(&app.exe);
    if exe.is_empty() || NEVER_GAMES.contains(&exe.as_str()) {
        return false;
    }
    let class = app.class.trim().to_ascii_lowercase();
    if GAME_EXES.contains(&exe.as_str())
        || unreal_shipping(&exe)
        || fivem_game(&exe)
        || ENGINE_CLASSES.contains(&class.as_str())
        || signals.windows_game_list
    {
        return true;
    }
    signals.covers_monitor
        && (signals.in_game_library
            || signals.d3d_full_screen
            || TOOLKIT_CLASSES.contains(&class.as_str()))
}

/// How a [`PacedArea`]'s moving pictures are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pace {
    /// Read every this many ms while they keep moving (game mode).
    Every(u32),
    /// Not read while they keep moving; read the moment they hold still
    /// (skip gameplay).
    AtRest,
    /// The same, only where the pixels also prove a video: a solid block of
    /// moving-picture tiles (skip videos).
    VideoAtRest,
    /// A browser page the extension reports whole (outside its pictures):
    /// any change waits up to this many ms for the extension to vouch for
    /// it, then OCR reads it anyway (the safety net).
    Extension(u32),
}

/// How long a change in a page the browser extension reports waits for the
/// extension before OCR reads it anyway.
pub const BROWSER_CHECK_MS: u32 = 2_000;

/// An area of the desktop (physical pixels) whose moving pictures are read
/// at a [`Pace`] of their own. Only rects and a pace: nothing about what is
/// shown there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PacedArea {
    pub rect: Rect,
    pub pace: Pace,
}

pub struct PaceInput<'a> {
    pub config: &'a Config,
    /// The shared area.
    pub scope: Rect,
    /// When sharing one window, its id.
    pub shared_window: Option<WindowId>,
    /// Top-level windows (any order; `z` decides).
    pub windows: &'a [WindowInfo],
    /// The focused window, when sensing says it is a game.
    pub game: Option<WindowId>,
}

/// Apps whose windows are never treated as video players: text is their
/// whole point, and a moving picture there is more likely text in motion.
fn never_video(class: AppClass) -> bool {
    matches!(
        class,
        AppClass::Terminal
            | AppClass::CodeEditor
            | AppClass::PasswordManager
            | AppClass::Authenticator
            | AppClass::Veil
    )
}

/// Should the private highlights be suspended? While a game is focused and
/// `game.hideHighlights` is on (with or without game mode). Only the user's
/// own overlay; the stream never changes because of this.
pub fn hide_highlights_for_game(config: &Config, game: Option<WindowId>) -> bool {
    game.is_some() && config.game.hide_highlights
}

/// The read rate game mode gives the moving game picture, or `None` when it
/// wouldn't read less often than `performance.motionCheckMs` (or the user
/// reads moving pictures on every change).
fn game_pace(config: &Config) -> Option<Pace> {
    let normal = config.performance.motion_check_ms;
    (normal != 0 && normal < GAME_CHECK_MS).then_some(Pace::Every(GAME_CHECK_MS))
}

/// The areas whose moving pictures are read at a pace of their own:
///
/// - none under Paranoid (everything stays covered until it is checked);
/// - the focused game (game mode on): its visible part, read every
///   [`GAME_CHECK_MS`], or not while it moves with skip on;
/// - with skip on, the visible part of every other ordinary window that can
///   show video (not terminals, editors, password managers, authenticators,
///   popups or notifications): capture leaves a block of moving picture
///   there alone while it moves.
///
/// A window's visible part is its rect inside the shared area minus every
/// window above it, whatever kind: nothing drawn over a game or a video is
/// ever part of an area.
pub fn paced_areas(input: &PaceInput<'_>) -> Vec<PacedArea> {
    let cfg = input.config;
    if cfg.strictness == Strictness::Paranoid || input.scope.is_empty() {
        return Vec::new();
    }
    let skip = cfg.game.skip_moving_pictures;
    if !cfg.game.mode && !skip {
        return Vec::new();
    }
    let mut wins: Vec<&WindowInfo> = input.windows.iter().collect();
    wins.sort_by_key(|w| w.z);
    let mut out = Vec::new();
    for (i, w) in wins.iter().enumerate() {
        if let Some(shared) = input.shared_window
            && w.id != shared
        {
            continue;
        }
        let pace = if input.game == Some(w.id) {
            if skip {
                Some(Pace::AtRest)
            } else if cfg.game.mode {
                game_pace(cfg)
            } else {
                None
            }
        } else if skip && w.kind == WindowKind::Normal && !never_video(apps::classify_app(&w.app)) {
            Some(Pace::VideoAtRest)
        } else {
            None
        };
        let Some(pace) = pace else { continue };
        let above = wins[..i].iter().map(|o| o.rect);
        for rect in subtract(w.rect.intersect(&input.scope), above) {
            out.push(PacedArea { rect, pace });
        }
    }
    out
}

/// Rect subtraction gives up past this many pieces and keeps none of them:
/// an area is a permission to read less, so when in doubt there is none.
const MAX_PIECES: usize = 64;

/// `base` minus every rect in `holes`, as disjoint rects.
fn subtract(base: Rect, holes: impl Iterator<Item = Rect>) -> Vec<Rect> {
    let mut pieces = if base.is_empty() {
        Vec::new()
    } else {
        vec![base]
    };
    for h in holes {
        if pieces.is_empty() {
            break;
        }
        if pieces.len() > MAX_PIECES {
            return Vec::new();
        }
        let mut next = Vec::with_capacity(pieces.len() + 4);
        for p in pieces {
            let i = p.intersect(&h);
            if i.is_empty() {
                next.push(p);
                continue;
            }
            if i.y > p.y {
                next.push(Rect::from_ltrb(p.x, p.y, p.right(), i.y));
            }
            if i.bottom() < p.bottom() {
                next.push(Rect::from_ltrb(p.x, i.bottom(), p.right(), p.bottom()));
            }
            if i.x > p.x {
                next.push(Rect::from_ltrb(p.x, i.y, i.x, i.bottom()));
            }
            if i.right() < p.right() {
                next.push(Rect::from_ltrb(i.right(), i.y, p.right(), i.bottom()));
            }
        }
        pieces = next;
    }
    pieces
}

#[cfg(test)]
mod tests;
