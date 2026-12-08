//! Fixture-based tests of the public API. Every file lives in a temp folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::fixture::{DiscordFixture, VANILLA_INDEX, mod_bundle};

const STABLE: DiscordChannel = DiscordChannel::Stable;

struct Env {
    fx: DiscordFixture,
    main_js: PathBuf,
}

impl Env {
    fn new() -> Self {
        let fx = DiscordFixture::temp();
        let main_js = mod_bundle(&fx.base().join("Veil").join("app").join("mod"));
        Self { fx, main_js }
    }
    fn stable(&self) -> DiscordInstall {
        find_install_at(&self.fx.root(STABLE), STABLE).expect("stable install")
    }
    fn index_text(&self) -> String {
        fs::read_to_string(self.stable().core_index.unwrap()).unwrap()
    }
}

fn expected_line(main_js: &Path) -> String {
    loader::loader_line(&std::path::absolute(main_js).unwrap())
}

#[test]
fn no_mod_inject_status_uninject() {
    let env = Env::new();
    env.fx.install(STABLE, "1.0.9271");
    let install = env.stable();

    let before = status_with(&install, &NoProcesses);
    assert!(!before.injected && !before.loader_valid && !before.running);
    assert!(before.other_mods.is_empty());

    inject(&install, &env.main_js).unwrap();
    let text = env.index_text();
    assert_eq!(
        text,
        format!("{}\r\n{VANILLA_INDEX}", expected_line(&env.main_js))
    );
    let after = status_with(&install, &NoProcesses);
    assert!(after.injected && after.loader_valid);
    assert!(after.other_mods.is_empty());
    assert!(fsx::same_path(
        &loader_target(&install).unwrap(),
        &env.main_js
    ));

    uninject(&install).unwrap();
    assert_eq!(env.index_text(), VANILLA_INDEX);
    let backup = backup_path(install.core_index.as_ref().unwrap());
    assert!(!backup.exists(), "uninject removes Veil's backup");
}

#[test]
fn vencord_shim_is_left_alone() {
    let env = Env::new();
    let app = env.fx.install(STABLE, "1.0.1");
    env.fx.vencord(&app);
    let shim = fs::read(app.join("resources").join("app.asar")).unwrap();
    let original = fs::read(app.join("resources").join("_app.asar")).unwrap();

    inject(&env.stable(), &env.main_js).unwrap();
    let s = status_with(&env.stable(), &NoProcesses);
    assert!(s.injected && s.loader_valid);
    assert_eq!(s.other_mods, vec![OtherMod::Vencord]);
    assert_eq!(
        fs::read(app.join("resources").join("app.asar")).unwrap(),
        shim
    );
    assert_eq!(
        fs::read(app.join("resources").join("_app.asar")).unwrap(),
        original
    );

    uninject(&env.stable()).unwrap();
    assert_eq!(
        fs::read(app.join("resources").join("app.asar")).unwrap(),
        shim
    );
    assert_eq!(env.index_text(), VANILLA_INDEX);
}

#[test]
fn equicord_detected_and_coexists() {
    let env = Env::new();
    let app = env.fx.install(STABLE, "1.0.1");
    env.fx.equicord(&app);
    inject(&env.stable(), &env.main_js).unwrap();
    let s = status_with(&env.stable(), &NoProcesses);
    assert_eq!(s.other_mods, vec![OtherMod::Equicord]);
    assert!(s.injected);
}

#[test]
fn betterdiscord_line_is_kept() {
    let env = Env::new();
    let app = env.fx.install(STABLE, "1.0.1");
    env.fx.betterdiscord(&app);
    let bd_original = env.index_text();

    inject(&env.stable(), &env.main_js).unwrap();
    let text = env.index_text();
    // BD's file uses LF and has no trailing newline: both preserved.
    assert_eq!(
        text,
        format!("{}\n{bd_original}", expected_line(&env.main_js))
    );
    let s = status_with(&env.stable(), &NoProcesses);
    assert_eq!(s.other_mods, vec![OtherMod::BetterDiscord]);

    uninject(&env.stable()).unwrap();
    assert_eq!(env.index_text(), bd_original);
}

#[test]
fn vencord_and_betterdiscord_together() {
    let env = Env::new();
    let app = env.fx.install(STABLE, "1.0.1");
    env.fx.vencord(&app);
    env.fx.betterdiscord(&app);
    let bd_original = env.index_text();

    inject(&env.stable(), &env.main_js).unwrap();
    let s = status_with(&env.stable(), &NoProcesses);
    assert!(s.injected && s.loader_valid);
    assert_eq!(
        s.other_mods,
        vec![OtherMod::Vencord, OtherMod::BetterDiscord]
    );

    // A BetterDiscord reinstall rewrites index.js and drops Veil's line...
    env.fx.betterdiscord(&app);
    assert!(!status_with(&env.stable(), &NoProcesses).injected);
    // ...and repair puts it back without touching BD's.
    let mut state = IntegrationState::default();
    state.set_discord_enabled(STABLE, true);
    let out = repair_all_with(env.fx.base(), &state, &env.main_js, &NoProcesses);
    assert_eq!(out[0].action, RepairAction::Repaired);
    assert!(env.index_text().ends_with(&bd_original));

    uninject(&env.stable()).unwrap();
    assert_eq!(env.index_text(), bd_original);
}

#[test]
fn unknown_loader_flagged_but_injected() {
    let env = Env::new();
    let app = env.fx.install(STABLE, "1.0.1");
    env.fx
        .unknown_core_line(&app, "C:\\\\Tools\\\\mystery\\\\loader.js");
    inject(&env.stable(), &env.main_js).unwrap();
    let s = status_with(&env.stable(), &NoProcesses);
    assert!(s.injected);
    assert!(matches!(&s.other_mods[..], [OtherMod::Unknown(h)] if h.contains("mystery")));
    uninject(&env.stable()).unwrap();
    assert!(
        env.index_text()
            .starts_with("require(\"C:\\\\Tools\\\\mystery")
    );
}

#[test]
fn crlf_and_lf_files_keep_their_endings() {
    let env = Env::new();
    let app = env.fx.install(STABLE, "1.0.1");
    let index = env.fx.core_index(&app);

    fs::write(
        &index,
        "// a\r\n// b\r\nmodule.exports = require('./core.asar');\r\n",
    )
    .unwrap();
    inject_file(&index, &env.main_js).unwrap();
    let t = fs::read_to_string(&index).unwrap();
    assert_eq!(t.matches("\r\n").count(), 4);
    assert_eq!(t.matches('\n').count(), 4);

    fs::write(&index, "// a\nmodule.exports = require('./core.asar');\n").unwrap();
    inject_file(&index, &env.main_js).unwrap();
    let t = fs::read_to_string(&index).unwrap();
    assert!(!t.contains('\r'));
    uninject_file(&index).unwrap();
    assert_eq!(
        fs::read_to_string(&index).unwrap(),
        "// a\nmodule.exports = require('./core.asar');\n"
    );
}

#[test]
fn stale_veil_line_is_updated_in_place() {
    let env = Env::new();
    let app = env.fx.install(STABLE, "1.0.1");
    env.fx.betterdiscord(&app);
    let index = env.fx.core_index(&app);
    // An old dev install pointed somewhere that no longer exists, below BD's line.
    let stale = env
        .fx
        .base()
        .join("old-checkout")
        .join("mod")
        .join("dist")
        .join("main.js");
    let bd = fs::read_to_string(&index).unwrap();
    let (bd_line, rest) = bd.split_once('\n').unwrap();
    fs::write(
        &index,
        format!("{bd_line}\n{}\n{rest}", loader::loader_line(&stale)),
    )
    .unwrap();

    let s = status_with(&env.stable(), &NoProcesses);
    assert!(s.injected && !s.loader_valid);

    let mut state = IntegrationState::default();
    state.set_discord_enabled(STABLE, true);
    let out = repair_all_with(env.fx.base(), &state, &env.main_js, &NoProcesses);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].action, RepairAction::Repaired);
    assert!(!out[0].needs_restart);

    let t = fs::read_to_string(&index).unwrap();
    let lines: Vec<&str> = t.split('\n').collect();
    assert_eq!(lines[0], bd_line, "BD keeps its position");
    assert_eq!(
        lines[1],
        expected_line(&env.main_js),
        "Veil's line updated in place"
    );
    assert_eq!(t.matches(LOADER_MARKER).count(), 1);
    assert!(status_with(&env.stable(), &NoProcesses).loader_valid);
}

#[test]
fn repair_moves_line_to_new_mod_path_even_if_old_exists() {
    let env = Env::new();
    env.fx.install(STABLE, "1.0.1");
    let other = mod_bundle(&env.fx.base().join("checkout").join("mod").join("dist"));
    inject(&env.stable(), &other).unwrap();
    let mut state = IntegrationState::default();
    state.set_discord_enabled(STABLE, true);
    let out = repair_all_with(env.fx.base(), &state, &env.main_js, &NoProcesses);
    assert_eq!(out[0].action, RepairAction::Repaired);
    assert!(fsx::same_path(
        &loader_target(&env.stable()).unwrap(),
        &env.main_js
    ));
}

#[test]
fn inject_is_idempotent_with_one_time_backup() {
    let env = Env::new();
    let app = env.fx.install(STABLE, "1.0.1");
    let index = env.fx.core_index(&app);
    assert!(inject_file(&index, &env.main_js).unwrap());
    let backup = backup_path(&index);
    assert_eq!(fs::read_to_string(&backup).unwrap(), VANILLA_INDEX);
    let first = fs::read(&index).unwrap();
    let mtime = fs::metadata(&index).unwrap().modified().unwrap();

    std::thread::sleep(Duration::from_millis(20));
    assert!(
        !inject_file(&index, &env.main_js).unwrap(),
        "second inject is a no-op"
    );
    assert_eq!(fs::read(&index).unwrap(), first);
    assert_eq!(fs::metadata(&index).unwrap().modified().unwrap(), mtime);

    // Re-pointing keeps the original (pre-Veil) backup.
    let other = mod_bundle(&env.fx.base().join("other"));
    assert!(inject_file(&index, &other).unwrap());
    assert_eq!(fs::read_to_string(&backup).unwrap(), VANILLA_INDEX);
    assert_eq!(
        fs::read_to_string(&index)
            .unwrap()
            .matches(LOADER_MARKER)
            .count(),
        1
    );
}

#[test]
fn uninject_leaves_other_mods_intact() {
    let env = Env::new();
    let app = env.fx.install(STABLE, "1.0.1");
    env.fx.vencord(&app);
    env.fx.betterdiscord(&app);
    let index = env.fx.core_index(&app);
    let res = app.join("resources");
    let snapshot = |p: &Path| fs::read(p).unwrap();
    let before = (
        snapshot(&index),
        snapshot(&res.join("app.asar")),
        snapshot(&res.join("_app.asar")),
    );
    inject(&env.stable(), &env.main_js).unwrap();
    uninject(&env.stable()).unwrap();
    let after = (
        snapshot(&index),
        snapshot(&res.join("app.asar")),
        snapshot(&res.join("_app.asar")),
    );
    assert_eq!(before, after);
    // Uninject when nothing is there is fine.
    uninject(&env.stable()).unwrap();
}

#[test]
fn version_bump_repair() {
    let env = Env::new();
    let old_app = env.fx.install(STABLE, "1.0.100");
    inject(&env.stable(), &env.main_js).unwrap();
    let mut state = IntegrationState::default();
    state.set_discord_enabled(STABLE, true);
    assert_eq!(
        repair_all_with(env.fx.base(), &state, &env.main_js, &NoProcesses)[0].action,
        RepairAction::None
    );

    // Discord updates: a new app folder without Veil's line. It's running.
    let new_app = env.fx.install(STABLE, "1.0.101");
    let procs = FakeProcesses::with(vec![ProcessInfo {
        pid: 42,
        exe: new_app.join("Discord.exe"),
    }]);
    let out = repair_all_with(env.fx.base(), &state, &env.main_js, &procs);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].version, "1.0.101");
    assert_eq!(out[0].action, RepairAction::Repaired);
    assert!(out[0].needs_restart);
    assert!(status_with(&env.stable(), &procs).injected);

    // Second pass: nothing to do.
    let again = repair_all_with(env.fx.base(), &state, &env.main_js, &procs);
    assert_eq!(again[0].action, RepairAction::None);
    assert!(!again[0].needs_restart);

    // Uninject cleans the old version too.
    uninject(&env.stable()).unwrap();
    assert_eq!(
        fs::read_to_string(env.fx.core_index(&old_app)).unwrap(),
        VANILLA_INDEX
    );
    assert_eq!(
        fs::read_to_string(env.fx.core_index(&new_app)).unwrap(),
        VANILLA_INDEX
    );
}

#[test]
fn repair_respects_state_and_reports_problems() {
    let env = Env::new();
    env.fx.install(STABLE, "1.0.1");
    env.fx.install(DiscordChannel::Canary, "1.0.2");
    let mut state = IntegrationState::default();
    // Nothing enabled: nothing touched.
    assert!(repair_all_with(env.fx.base(), &state, &env.main_js, &NoProcesses).is_empty());
    assert!(!status_with(&env.stable(), &NoProcesses).injected);

    state.set_discord_enabled(DiscordChannel::Canary, true);
    state.set_discord_enabled(STABLE, false);
    let out = repair_all_with(env.fx.base(), &state, &env.main_js, &NoProcesses);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].channel, DiscordChannel::Canary);
    assert!(!status_with(&env.stable(), &NoProcesses).injected);

    // Missing mod bundle: reported, nothing written.
    let missing = env.fx.base().join("nope").join("main.js");
    state.set_discord_enabled(STABLE, true);
    let out = repair_all_with(env.fx.base(), &state, &missing, &NoProcesses);
    assert!(
        out.iter()
            .all(|o| matches!(o.action, RepairAction::Failed(_)))
    );
    assert!(!status_with(&env.stable(), &NoProcesses).injected);
}

#[test]
fn half_installed_roots_are_never_touched() {
    let env = Env::new();
    let canary = env.fx.root(DiscordChannel::Canary);
    fs::create_dir_all(canary.join("app-1.0.715")).unwrap();
    fs::write(canary.join("Update.exe"), b"stub").unwrap();
    fs::write(canary.join("SquirrelSetup.log"), b"log").unwrap();
    let mut state = IntegrationState::default();
    state.set_discord_enabled(DiscordChannel::Canary, true);
    assert!(find_installs_in(env.fx.base()).is_empty());
    assert!(repair_all_with(env.fx.base(), &state, &env.main_js, &NoProcesses).is_empty());
    let names: Vec<_> = fs::read_dir(&canary)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(names.len(), 3);
}

#[test]
fn inject_needs_core_module() {
    let env = Env::new();
    let root = env.fx.root(DiscordChannel::Ptb);
    fs::create_dir_all(root.join("app-1.0.3")).unwrap();
    fs::write(root.join("app-1.0.3").join("DiscordPTB.exe"), b"stub").unwrap();
    let install = find_install_at(&root, DiscordChannel::Ptb).unwrap();
    assert!(matches!(
        inject(&install, &env.main_js),
        Err(InjectError::NotFound)
    ));
    let mut state = IntegrationState::default();
    state.set_discord_enabled(DiscordChannel::Ptb, true);
    let out = repair_all_with(env.fx.base(), &state, &env.main_js, &NoProcesses);
    assert!(matches!(out[0].action, RepairAction::Failed(_)));
}

#[test]
fn running_close_and_start() {
    let env = Env::new();
    let app = env.fx.install(STABLE, "1.0.1");
    let ptb_app = env.fx.install(DiscordChannel::Ptb, "1.0.1");
    let procs = FakeProcesses::with(vec![
        ProcessInfo {
            pid: 1,
            exe: app.join("Discord.exe"),
        },
        ProcessInfo {
            pid: 2,
            exe: app.join("Discord.exe"),
        },
        ProcessInfo {
            pid: 3,
            exe: env.fx.root(STABLE).join("Update.exe"),
        },
        ProcessInfo {
            pid: 4,
            exe: ptb_app.join("DiscordPTB.exe"),
        },
    ]);
    procs.obedient.lock().unwrap().push(1);
    let install = env.stable();
    assert!(status_with(&install, &procs).running);
    assert_eq!(running_processes(&install, &procs).len(), 2);

    close_discord_with(&install, &procs, Duration::from_millis(100)).unwrap();
    assert!(!status_with(&install, &procs).running);
    assert_eq!(
        procs.terminated(),
        vec![2],
        "1 closed politely, 2 was terminated"
    );
    let left: Vec<u32> = procs.list().iter().map(|p| p.pid).collect();
    assert_eq!(left, vec![3, 4], "Update.exe and PTB untouched");

    start_discord_with(&install, &procs).unwrap();
    let (exe, args) = procs.spawned().pop().unwrap();
    assert!(exe.ends_with("Update.exe"));
    assert_eq!(args, vec!["--processStart", "Discord.exe"]);

    // Without Update.exe, the app's own exe is started.
    fs::remove_file(env.fx.root(STABLE).join("Update.exe")).unwrap();
    start_discord_with(&install, &procs).unwrap();
    let (exe, args) = procs.spawned().pop().unwrap();
    assert!(exe.ends_with("Discord.exe") && args.is_empty());
}

#[test]
fn integration_state_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Veil").join("integrations.json");
    assert_eq!(
        IntegrationState::load_from(&path),
        IntegrationState::default()
    );
    let mut s = IntegrationState::default();
    s.set_discord_enabled(STABLE, true);
    s.set_discord_enabled(DiscordChannel::Development, false);
    s.save_to(&path).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"stable\": true"), "{text}");
    let back = IntegrationState::load_from(&path);
    assert_eq!(back, s);
    assert!(back.discord_enabled(STABLE));
    assert!(!back.discord_enabled(DiscordChannel::Development));
    assert!(!back.discord_enabled(DiscordChannel::Ptb));

    fs::write(&path, b"{ not json").unwrap();
    assert_eq!(
        IntegrationState::load_from(&path),
        IntegrationState::default()
    );
}

#[test]
fn relative_mod_path_is_made_absolute() {
    let env = Env::new();
    let app = env.fx.install(STABLE, "1.0.1");
    let index = env.fx.core_index(&app);
    inject_file(&index, Path::new("mod/main.js")).unwrap();
    let target = loader_target(&env.stable()).unwrap();
    assert!(target.is_absolute());
}
