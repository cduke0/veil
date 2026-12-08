//! Detecting other client mods in a Discord install. Detection never changes
//! anything; Veil works alongside whatever it finds.
//!
//! Where mods hook in:
//! - `resources\app` folder: Electron loads it before `app.asar` (old Vencord,
//!   Kernel and similar loaders).
//! - `resources\app.asar` replaced by a small shim whose `index.js` requires
//!   the mod (Vencord, Equicord: original kept as `_app.asar`; Replugged makes
//!   `app.asar` a folder and keeps `app.orig.asar`).
//! - extra `require` lines in `discord_desktop_core\index.js` (BetterDiscord).

use std::fs;
use std::path::Path;

use crate::asar::{Asar, MAX_READ};
use crate::fsx::read_limited;
use crate::loader::{foreign_lines, require_targets};
use crate::{DiscordInstall, OtherMod};

/// Longest hint kept for an unknown loader.
const MAX_HINT: usize = 160;

/// Names a mod from the path or module it loads.
pub fn classify_target(target: &str) -> OtherMod {
    let t = target.to_ascii_lowercase();
    if t.contains("equicord") || t.contains("equibop") {
        OtherMod::Equicord
    } else if t.contains("vencord") {
        OtherMod::Vencord
    } else if t.contains("replugged") {
        OtherMod::Replugged
    } else if t.contains("betterdiscord") {
        OtherMod::BetterDiscord
    } else {
        OtherMod::Unknown(hint(target))
    }
}

fn hint(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= MAX_HINT {
        s.to_string()
    } else {
        let tail: String = s
            .chars()
            .rev()
            .take(MAX_HINT - 1)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("…{tail}")
    }
}

fn push(out: &mut Vec<OtherMod>, m: OtherMod) {
    if !out.contains(&m) {
        out.push(m);
    }
}

/// Is this require target Discord's own core module?
fn is_core_require(t: &str) -> bool {
    let t = t.trim().replace('\\', "/");
    matches!(
        t.as_str(),
        "./core.asar" | "./core" | "./core.asar/index.js"
    )
}

/// Mods loaded from `discord_desktop_core\index.js` (every line but Veil's).
pub fn from_core_index(raw: &[u8]) -> Vec<OtherMod> {
    let mut out = Vec::new();
    let mut saw_core = false;
    for line in foreign_lines(raw) {
        for t in require_targets(&line) {
            if is_core_require(&t) {
                saw_core = true;
            } else {
                push(&mut out, classify_target(&t));
            }
        }
    }
    if !saw_core {
        push(
            &mut out,
            OtherMod::Unknown("desktop_core index.js no longer loads core.asar".into()),
        );
    }
    out
}

/// Mods hooked in through a shim's index.js text.
fn from_shim_js(js: &str, where_: &str) -> Vec<OtherMod> {
    let targets = require_targets(js);
    if targets.is_empty() {
        let lower = js.to_ascii_lowercase();
        if lower.contains("openasar") {
            return vec![OtherMod::Unknown("OpenAsar".into())];
        }
        return vec![OtherMod::Unknown(format!("{where_} (custom loader)"))];
    }
    targets.iter().map(|t| classify_target(t)).collect()
}

/// Is this Discord's own `app.asar`, its bootstrapper? Older builds pack it as an
/// `app_bootstrap\` folder; newer ones as one bundled file (`bundle.js`) that
/// `package.json`'s `main` names. A mod's shim is just `index.js` and `package.json`.
fn is_discord_archive(a: &Asar) -> bool {
    if a.contains("app_bootstrap") {
        return true;
    }
    let Ok(raw) = a.read("package.json") else {
        return false;
    };
    let Ok(pkg) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        return false;
    };
    let Some(main) = pkg.get("main").and_then(|m| m.as_str()) else {
        return false;
    };
    let main = main.trim_start_matches("./");
    main != "index.js" && a.contains(main)
}

/// Mods loaded through `resources\` (an `app` folder or a replaced `app.asar`).
pub fn from_resources(resources: &Path) -> Vec<OtherMod> {
    let mut out = Vec::new();

    // Electron prefers resources\app over app.asar.
    let app_folder = resources.join("app");
    if app_folder.is_dir() {
        let js = read_limited(&app_folder.join("index.js"), MAX_READ)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        for m in from_shim_js(&js, "resources\\app") {
            push(&mut out, m);
        }
    }

    let asar_path = resources.join("app.asar");
    if asar_path.is_dir() {
        // Replugged-style: app.asar is a plain folder.
        let js = read_limited(&asar_path.join("index.js"), MAX_READ)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        for m in from_shim_js(&js, "app.asar folder") {
            push(&mut out, m);
        }
    } else if asar_path.is_file() {
        match Asar::open(&asar_path) {
            Ok(a) if is_discord_archive(&a) => {
                // Discord's own archive (possibly OpenAsar, which keeps the name).
                if a.read("index.js")
                    .map(|b| String::from_utf8_lossy(&b).to_ascii_lowercase())
                    .is_ok_and(|s| s.contains("openasar"))
                {
                    push(&mut out, OtherMod::Unknown("OpenAsar".into()));
                }
            }
            Ok(a) => {
                let js = a
                    .read("index.js")
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_default();
                if js.to_ascii_lowercase().contains("openasar") {
                    push(&mut out, OtherMod::Unknown("OpenAsar".into()));
                } else {
                    for m in from_shim_js(&js, "app.asar") {
                        push(&mut out, m);
                    }
                }
            }
            Err(_) => push(&mut out, OtherMod::Unknown("app.asar (unreadable)".into())),
        }
    } else if !app_folder.is_dir() {
        push(&mut out, OtherMod::Unknown("app.asar is missing".into()));
    }

    // Replugged's backup name tells us who it is when the shim itself didn't.
    if resources.join("app.orig.asar").exists()
        && out.iter().all(|m| matches!(m, OtherMod::Unknown(_)))
    {
        out.clear();
        out.push(OtherMod::Replugged);
    }
    out
}

/// Every other mod in this install (empty for a vanilla Discord).
pub fn detect_other_mods(install: &DiscordInstall) -> Vec<OtherMod> {
    let mut out = from_resources(&install.app_dir.join("resources"));
    if let Some(index) = &install.core_index
        && let Ok(raw) = read_limited(index, crate::MAX_INDEX_JS)
    {
        for m in from_core_index(&raw) {
            push(&mut out, m);
        }
    }
    out
}

/// Short display name, e.g. "Vencord" or "unknown loader (…)".
pub fn display_name(m: &OtherMod) -> String {
    match m {
        OtherMod::Vencord => "Vencord".into(),
        OtherMod::Equicord => "Equicord".into(),
        OtherMod::BetterDiscord => "BetterDiscord".into(),
        OtherMod::Replugged => "Replugged".into(),
        OtherMod::Unknown(h) => format!("unknown loader ({h})"),
    }
}

/// Is there an `app.asar` that's been swapped out (any asar-shim mod)?
pub fn has_asar_shim(resources: &Path) -> bool {
    resources.join("_app.asar").exists()
        || resources.join("app.orig.asar").exists()
        || fs::metadata(resources.join("app.asar")).is_ok_and(|m| m.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DiscordChannel;
    use crate::discover::find_install_at;
    use crate::fixture::DiscordFixture;

    fn detect(fx: &DiscordFixture) -> Vec<OtherMod> {
        let i = find_install_at(&fx.root(DiscordChannel::Stable), DiscordChannel::Stable).unwrap();
        detect_other_mods(&i)
    }

    #[test]
    fn vanilla_has_no_mods() {
        let fx = DiscordFixture::temp();
        fx.install(DiscordChannel::Stable, "1.0.1");
        assert_eq!(detect(&fx), vec![]);
    }

    #[test]
    fn vanilla_with_a_bundled_bootstrapper_has_no_mods() {
        // Newer Discord builds ship bundle.js instead of an app_bootstrap folder.
        let fx = DiscordFixture::temp();
        let app = fx.install(DiscordChannel::Stable, "1.0.9271");
        fx.bundled_bootstrap(&app);
        assert_eq!(detect(&fx), vec![]);
        assert!(!has_asar_shim(&app.join("resources")));
    }

    #[test]
    fn vencord_over_a_bundled_bootstrapper() {
        let fx = DiscordFixture::temp();
        let app = fx.install(DiscordChannel::Stable, "1.0.9271");
        fx.bundled_bootstrap(&app);
        fx.vencord(&app);
        assert_eq!(detect(&fx), vec![OtherMod::Vencord]);
    }

    #[test]
    fn a_shim_is_never_taken_for_discords_own_archive() {
        // Two files, main = index.js: a shim, even if it names itself "discord".
        let shim = crate::asar::build(&[
            ("index.js", b"require(\"C:/x/loader.js\")"),
            ("package.json", br#"{"name":"discord","main":"index.js"}"#),
        ]);
        // main names a file the archive doesn't have.
        let missing = crate::asar::build(&[
            ("index.js", b"require(\"C:/x/loader.js\")"),
            ("package.json", br#"{"name":"discord","main":"bundle.js"}"#),
        ]);
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in [("shim.asar", shim), ("missing.asar", missing)] {
            let p = dir.path().join(name);
            fs::write(&p, bytes).unwrap();
            assert!(!is_discord_archive(&Asar::open(&p).unwrap()), "{name}");
        }
    }

    #[test]
    fn vencord_shim() {
        let fx = DiscordFixture::temp();
        let app = fx.install(DiscordChannel::Stable, "1.0.1");
        fx.vencord(&app);
        assert_eq!(detect(&fx), vec![OtherMod::Vencord]);
        assert!(has_asar_shim(&app.join("resources")));
    }

    #[test]
    fn equicord_shim() {
        let fx = DiscordFixture::temp();
        let app = fx.install(DiscordChannel::Stable, "1.0.1");
        fx.equicord(&app);
        assert_eq!(detect(&fx), vec![OtherMod::Equicord]);
    }

    #[test]
    fn replugged_folder_shim() {
        let fx = DiscordFixture::temp();
        let app = fx.install(DiscordChannel::Stable, "1.0.1");
        fx.replugged(&app);
        assert_eq!(detect(&fx), vec![OtherMod::Replugged]);
    }

    #[test]
    fn betterdiscord_line() {
        let fx = DiscordFixture::temp();
        let app = fx.install(DiscordChannel::Stable, "1.0.1");
        fx.betterdiscord(&app);
        assert_eq!(detect(&fx), vec![OtherMod::BetterDiscord]);
    }

    #[test]
    fn vencord_plus_betterdiscord() {
        let fx = DiscordFixture::temp();
        let app = fx.install(DiscordChannel::Stable, "1.0.1");
        fx.vencord(&app);
        fx.betterdiscord(&app);
        assert_eq!(
            detect(&fx),
            vec![OtherMod::Vencord, OtherMod::BetterDiscord]
        );
    }

    #[test]
    fn unknown_loaders_are_reported() {
        let fx = DiscordFixture::temp();
        let app = fx.install(DiscordChannel::Stable, "1.0.1");
        fx.unknown_shim(&app, Path::new(r"C:\Tools\shelter\injector.js"));
        fx.unknown_core_line(&app, "C:\\\\Tools\\\\other\\\\load.js");
        let mods = detect(&fx);
        assert_eq!(mods.len(), 2);
        assert!(
            matches!(&mods[0], OtherMod::Unknown(h) if h.contains("shelter")),
            "{mods:?}"
        );
        assert!(matches!(&mods[1], OtherMod::Unknown(h) if h.contains("other")));
    }

    #[test]
    fn veil_line_is_not_another_mod() {
        let raw = b"try { require(\"C:\\\\Veil\\\\mod\\\\main.js\"); } catch (e) { console.error(\"[veil] loader failed\", e); } // veil-loader\r\nmodule.exports = require('./core.asar');\r\n";
        assert_eq!(from_core_index(raw), vec![]);
    }

    #[test]
    fn replaced_core_index_is_flagged() {
        let mods = from_core_index(b"module.exports = {};");
        assert!(matches!(&mods[..], [OtherMod::Unknown(h)] if h.contains("core.asar")));
    }

    #[test]
    fn resources_app_folder_wins() {
        let fx = DiscordFixture::temp();
        let app = fx.install(DiscordChannel::Stable, "1.0.1");
        let folder = app.join("resources").join("app");
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("index.js"),
            "require(\"C:/old/Vencord/patcher.js\");",
        )
        .unwrap();
        assert_eq!(detect(&fx), vec![OtherMod::Vencord]);
    }

    #[test]
    fn openasar_is_named() {
        let fx = DiscordFixture::temp();
        let app = fx.install(DiscordChannel::Stable, "1.0.1");
        fs::write(
            app.join("resources").join("app.asar"),
            crate::asar::build(&[
                ("index.js", b"log('OpenAsar', 'starting')"),
                ("package.json", b"{}"),
            ]),
        )
        .unwrap();
        assert_eq!(detect(&fx), vec![OtherMod::Unknown("OpenAsar".into())]);
    }

    #[test]
    fn classify_and_hint() {
        assert_eq!(classify_target("x/Equicord/patcher.js"), OtherMod::Equicord);
        assert_eq!(
            classify_target("C:\\BetterDiscord\\data\\betterdiscord.asar"),
            OtherMod::BetterDiscord
        );
        let long = "x".repeat(400);
        let OtherMod::Unknown(h) = classify_target(&long) else {
            panic!()
        };
        assert_eq!(h.chars().count(), MAX_HINT);
    }
}
