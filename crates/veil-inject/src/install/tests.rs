//! Install / uninstall against a sandbox folder, an in-memory (or private
//! hive) registry and a fake process table.

use std::fs;

use super::*;
use crate::fixture::{DiscordFixture, VANILLA_INDEX, veil_bundle};
use crate::process::{FakeProcesses, ProcessInfo};
use crate::registry::MemoryRegistry;

struct Sandbox {
    _tmp: tempfile::TempDir,
    target: Target,
    fx: DiscordFixture,
    bundle: Bundle,
}

impl Sandbox {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let target = Target::sandbox(tmp.path());
        let fx = DiscordFixture::at(&target.discord_base);
        let bundle = Bundle::open(&veil_bundle(&tmp.path().join("payload"), true)).unwrap();
        Self {
            _tmp: tmp,
            target,
            fx,
            bundle,
        }
    }
}

fn opts() -> InstallOptions {
    InstallOptions {
        start_engine: false,
        ..Default::default()
    }
}

fn no_progress() -> impl FnMut(Progress) {
    |_| {}
}

#[test]
fn bundle_validation() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(Bundle::open(tmp.path()).is_err());
    let dir = veil_bundle(&tmp.path().join("b"), false);
    let b = Bundle::open(&dir).unwrap();
    assert!(b.app.is_none() && b.setup.is_none());
    fs::remove_file(dir.join("mod").join("preload.js")).unwrap();
    let err = Bundle::open(&dir).unwrap_err().to_string();
    assert!(err.contains("preload.js"), "{err}");
}

#[test]
fn full_install_then_uninstall() {
    let sb = Sandbox::new();
    let stable_app = sb.fx.install(DiscordChannel::Stable, "1.0.9271");
    sb.fx.vencord(&stable_app);
    let canary_app = sb.fx.install(DiscordChannel::Canary, "1.0.883");
    sb.fx.betterdiscord(&canary_app);
    let canary_bd = fs::read_to_string(sb.fx.core_index(&canary_app)).unwrap();
    let vencord_shim = fs::read(stable_app.join("resources").join("app.asar")).unwrap();

    // Stable is running; Canary isn't.
    let procs = FakeProcesses::with(vec![ProcessInfo {
        pid: 77,
        exe: stable_app.join("Discord.exe"),
    }]);
    let reg = MemoryRegistry::default();
    let host = Host {
        registry: &reg,
        processes: &procs,
    };
    let mut steps = Vec::new();
    let report = install(
        &sb.target,
        host,
        &sb.bundle,
        &InstallOptions {
            setup_exe: Some(sb.bundle.cli.clone()),
            ..InstallOptions::default()
        },
        &mut |p| steps.push(p.percent),
    )
    .unwrap();
    assert_eq!(steps.last(), Some(&100));
    assert!(steps.windows(2).all(|w| w[0] <= w[1]));

    // Files.
    let app_dir = sb.target.app_dir();
    for f in [
        "Veil.exe",
        "veil-engine.exe",
        "veil-cli.exe",
        "VeilSetup.exe",
    ] {
        assert!(app_dir.join(f).is_file(), "{f}");
    }
    for f in ["main.js", "preload.js", "renderer.js", "renderer.css"] {
        assert!(app_dir.join("mod").join(f).is_file(), "{f}");
    }
    assert!(app_dir.join(crate::browser::HOST_EXE).is_file());
    for f in ["manifest.json", "background.js", "content.js"] {
        assert!(app_dir.join("browser").join(f).is_file(), "{f}");
    }
    assert!(!sb.target.local_dir.join("app.new").exists());

    // install.json.
    let m = read_manifest(&sb.target.manifest_path()).unwrap();
    assert_eq!(m, report.manifest);
    assert!(!m.dev);
    assert_eq!(
        m.app_path.as_deref(),
        Some(app_dir.join("Veil.exe").as_path())
    );
    assert_eq!(m.mod_dir, app_dir.join("mod"));

    // Discord.
    assert_eq!(report.discord.len(), 2);
    for d in &report.discord {
        assert_eq!(d.action, DiscordAction::Injected);
        let target = crate::loader_target(&d.install).unwrap();
        assert!(fsx::same_path(
            &target,
            &app_dir.join("mod").join("main.js")
        ));
    }
    let restart = report.needs_restart();
    assert_eq!(restart.len(), 1);
    assert_eq!(restart[0].channel, DiscordChannel::Stable);
    let state = IntegrationState::load_from(&sb.target.integrations_path());
    assert!(state.discord_enabled(DiscordChannel::Stable));
    assert!(state.discord_enabled(DiscordChannel::Canary));
    assert_eq!(report.discord[0].other_mods, vec![OtherMod::Vencord]);

    // Registry.
    let run = reg.get_string(RUN_KEY, RUN_VALUE).unwrap();
    assert_eq!(
        run,
        format!(
            "\"{}\" --background",
            app_dir.join("veil-engine.exe").display()
        )
    );
    let u = |n: &str| reg.get_string(UNINSTALL_KEY, n).unwrap();
    assert_eq!(u("DisplayName"), "Veil");
    assert_eq!(u("DisplayVersion"), VERSION);
    assert_eq!(u("Publisher"), PUBLISHER);
    assert!(u("DisplayIcon").contains("Veil.exe"));
    assert_eq!(
        u("UninstallString"),
        format!("\"{}\" /uninstall", app_dir.join("VeilSetup.exe").display())
    );
    assert_eq!(
        u("QuietUninstallString"),
        format!(
            "\"{}\" /S /uninstall",
            app_dir.join("VeilSetup.exe").display()
        )
    );
    assert!(reg.get_dword(UNINSTALL_KEY, "EstimatedSize").unwrap() >= 1);
    assert_eq!(reg.get_dword(UNINSTALL_KEY, "NoModify"), Some(1));
    assert_eq!(reg.get_dword(UNINSTALL_KEY, "NoRepair"), Some(1));
    assert!(crate::browser::host_registered(&sb.target, &reg));

    // Shortcut and engine start.
    #[cfg(windows)]
    assert!(
        sb.target.shortcut_path().unwrap().is_file(),
        "{:?}",
        report.warnings
    );
    let spawned = procs.spawned();
    assert_eq!(spawned.len(), 1);
    assert!(spawned[0].0.ends_with("veil-engine.exe"));
    assert_eq!(spawned[0].1, vec!["--background"]);

    // Settings the user made in the meantime.
    fs::create_dir_all(&sb.target.roaming_dir).unwrap();
    fs::write(sb.target.config_path(), b"{}").unwrap();

    // Uninstall.
    let un = uninstall(
        &sb.target,
        host,
        UninstallOptions::default(),
        &mut no_progress(),
    )
    .unwrap();
    assert!(un.warnings.is_empty(), "{:?}", un.warnings);
    assert!(
        un.discord
            .iter()
            .all(|d| d.action == DiscordAction::Removed)
    );
    assert_eq!(un.needs_restart().len(), 1);
    assert!(!sb.target.local_dir.exists());
    assert!(sb.target.config_path().is_file(), "settings are kept");
    assert!(reg.get_string(RUN_KEY, RUN_VALUE).is_none());
    assert!(!reg.key_exists(UNINSTALL_KEY));
    for (_, key) in crate::browser::BROWSER_KEYS {
        assert!(!reg.key_exists(key), "{key}");
    }
    assert!(!sb.target.shortcut_path().unwrap().exists());
    // Other mods untouched; Discord files exactly as before Veil.
    assert_eq!(
        fs::read_to_string(sb.fx.core_index(&stable_app)).unwrap(),
        VANILLA_INDEX
    );
    assert_eq!(
        fs::read_to_string(sb.fx.core_index(&canary_app)).unwrap(),
        canary_bd
    );
    assert_eq!(
        fs::read(stable_app.join("resources").join("app.asar")).unwrap(),
        vencord_shim
    );

    // Purge removes settings; running uninstall twice is fine.
    let un = uninstall(
        &sb.target,
        host,
        UninstallOptions {
            keep_files: false,
            purge_settings: true,
        },
        &mut no_progress(),
    )
    .unwrap();
    assert!(
        un.discord
            .iter()
            .all(|d| d.action == DiscordAction::NotInjected)
    );
    assert!(!sb.target.roaming_dir.exists());
}

#[test]
fn reinstall_updates_in_place_and_closes_running_veil() {
    let sb = Sandbox::new();
    sb.fx.install(DiscordChannel::Stable, "1.0.1");
    let reg = MemoryRegistry::default();
    let procs = FakeProcesses::default();
    let host = Host {
        registry: &reg,
        processes: &procs,
    };
    install(&sb.target, host, &sb.bundle, &opts(), &mut no_progress()).unwrap();

    // The engine and app are running from the install folder.
    let app_dir = sb.target.app_dir();
    procs.table.lock().unwrap().extend([
        ProcessInfo {
            pid: 5,
            exe: app_dir.join("veil-engine.exe"),
        },
        ProcessInfo {
            pid: 6,
            exe: app_dir.join("Veil.exe"),
        },
    ]);
    // A stale file from an older version.
    fs::write(app_dir.join("mod").join("old-chunk.js"), b"old").unwrap();
    fs::write(sb.bundle.engine.as_path(), b"engine v2").unwrap();

    let report = install(&sb.target, host, &sb.bundle, &opts(), &mut no_progress()).unwrap();
    assert_eq!(report.discord[0].action, DiscordAction::AlreadyInjected);
    assert!(report.needs_restart().is_empty());
    let mut killed = procs.terminated();
    killed.sort();
    assert_eq!(killed, vec![5, 6]);
    assert_eq!(
        fs::read(app_dir.join("veil-engine.exe")).unwrap(),
        b"engine v2"
    );
    assert!(!app_dir.join("mod").join("old-chunk.js").exists());
    assert!(
        fs::read_dir(&sb.target.local_dir)
            .unwrap()
            .flatten()
            .all(|e| !e.file_name().to_string_lossy().starts_with("app."))
    );
}

#[test]
fn install_without_discord_or_for_some_channels() {
    let sb = Sandbox::new();
    let stable = sb.fx.install(DiscordChannel::Stable, "1.0.1");
    let ptb = sb.fx.install(DiscordChannel::Ptb, "1.0.1");
    let reg = MemoryRegistry::default();
    let procs = FakeProcesses::default();
    let host = Host {
        registry: &reg,
        processes: &procs,
    };
    let r = install(
        &sb.target,
        host,
        &sb.bundle,
        &InstallOptions {
            discord: false,
            ..opts()
        },
        &mut no_progress(),
    )
    .unwrap();
    assert!(r.discord.is_empty());
    assert_eq!(
        fs::read_to_string(sb.fx.core_index(&stable)).unwrap(),
        VANILLA_INDEX
    );
    assert!(!sb.target.integrations_path().exists());

    let r = install(
        &sb.target,
        host,
        &sb.bundle,
        &InstallOptions {
            channels: vec![DiscordChannel::Ptb],
            ..opts()
        },
        &mut no_progress(),
    )
    .unwrap();
    assert_eq!(r.discord.len(), 1);
    assert_eq!(r.discord[0].install.channel, DiscordChannel::Ptb);
    assert_eq!(
        fs::read_to_string(sb.fx.core_index(&stable)).unwrap(),
        VANILLA_INDEX
    );
    assert!(
        fs::read_to_string(sb.fx.core_index(&ptb))
            .unwrap()
            .contains(crate::LOADER_MARKER)
    );
}

#[test]
fn uninstall_entry_falls_back_to_cli() {
    let sb = Sandbox::new();
    let reg = MemoryRegistry::default();
    let procs = FakeProcesses::default();
    let host = Host {
        registry: &reg,
        processes: &procs,
    };
    let bundle = Bundle::open(&veil_bundle(
        &sb.target.local_dir.join("..").join("nb"),
        false,
    ))
    .unwrap();
    let r = install(&sb.target, host, &bundle, &opts(), &mut no_progress()).unwrap();
    assert!(r.manifest.app_path.is_none());
    let cli = sb.target.app_dir().join("veil-cli.exe");
    let expected = format!("\"{}\" uninstall", cli.display());
    assert_eq!(
        reg.get_string(UNINSTALL_KEY, "UninstallString"),
        Some(expected.clone())
    );
    assert_eq!(
        reg.get_string(UNINSTALL_KEY, "QuietUninstallString"),
        Some(expected)
    );
    // No app: no shortcut.
    assert!(!sb.target.shortcut_path().unwrap().exists());
}

#[test]
fn dev_install_and_keep_files_uninstall() {
    let sb = Sandbox::new();
    let app = sb.fx.install(DiscordChannel::Stable, "1.0.1");
    let dev_mod = sb.fx.base().join("repo").join("mod").join("dist");
    crate::fixture::mod_bundle(&dev_mod);
    let dev = DevSources {
        engine: sb
            .fx
            .base()
            .join("repo")
            .join("target")
            .join("debug")
            .join("veil-engine.exe"),
        cli: sb
            .fx
            .base()
            .join("repo")
            .join("target")
            .join("debug")
            .join("veil-cli.exe"),
        app: None,
        mod_dir: dev_mod.clone(),
    };
    let reg = MemoryRegistry::default();
    let procs = FakeProcesses::default();
    let host = Host {
        registry: &reg,
        processes: &procs,
    };
    let r = dev_install(&sb.target, host, &dev, &[], &mut no_progress()).unwrap();
    assert!(r.manifest.dev);
    assert_eq!(r.discord[0].action, DiscordAction::Injected);
    assert_eq!(r.warnings.len(), 1, "engine not built yet");
    assert!(reg.key_names().is_empty(), "dev installs register nothing");
    let target = crate::loader_target(&r.discord[0].install).unwrap();
    assert!(fsx::same_path(&target, &dev_mod.join("main.js")));

    // Pretend a real install's files exist too.
    fs::create_dir_all(sb.target.app_dir()).unwrap();
    fs::write(sb.target.app_dir().join("veil-cli.exe"), b"x").unwrap();
    uninstall(
        &sb.target,
        host,
        UninstallOptions {
            keep_files: true,
            purge_settings: false,
        },
        &mut no_progress(),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(sb.fx.core_index(&app)).unwrap(),
        VANILLA_INDEX
    );
    assert!(!sb.target.manifest_path().exists());
    assert!(!sb.target.integrations_path().exists());
    assert!(
        sb.target.app_dir().join("veil-cli.exe").exists(),
        "files kept"
    );

    // A missing mod build is a clear error.
    fs::remove_file(dev_mod.join("main.js")).unwrap();
    let err = dev_install(&sb.target, host, &dev, &[], &mut no_progress()).unwrap_err();
    assert!(err.to_string().contains("pnpm"));
}

#[test]
fn uninstall_cleans_old_versions_and_leftover_roots() {
    let sb = Sandbox::new();
    let old = sb.fx.install(DiscordChannel::Stable, "1.0.1");
    let reg = MemoryRegistry::default();
    let procs = FakeProcesses::default();
    let host = Host {
        registry: &reg,
        processes: &procs,
    };
    install(&sb.target, host, &sb.bundle, &opts(), &mut no_progress()).unwrap();
    let new = sb.fx.install(DiscordChannel::Stable, "1.0.2");
    crate::inject_file(
        &sb.fx.core_index(&new),
        &sb.target.app_dir().join("mod").join("main.js"),
    )
    .unwrap();
    // A PTB root whose exe is gone (half-uninstalled) but still has Veil's line.
    let ptb = sb.fx.install(DiscordChannel::Ptb, "1.0.9");
    crate::inject_file(
        &sb.fx.core_index(&ptb),
        &sb.target.app_dir().join("mod").join("main.js"),
    )
    .unwrap();
    fs::remove_file(ptb.join("DiscordPTB.exe")).unwrap();

    uninstall(
        &sb.target,
        host,
        UninstallOptions::default(),
        &mut no_progress(),
    )
    .unwrap();
    for app in [&old, &new, &ptb] {
        assert_eq!(
            fs::read_to_string(sb.fx.core_index(app)).unwrap(),
            VANILLA_INDEX
        );
        let bak = format!(
            "{}{}",
            sb.fx.core_index(app).display(),
            crate::BACKUP_SUFFIX
        );
        assert!(!std::path::Path::new(&bak).exists());
    }
}

/// The same flow through the real Win32 registry code, in a private hive file.
#[cfg(windows)]
#[test]
fn install_with_real_registry_api_in_private_hive() {
    let sb = Sandbox::new();
    sb.fx.install(DiscordChannel::Stable, "1.0.1");
    let hive = sb.target.local_dir.parent().unwrap().join("test.hive");
    let reg = crate::registry::WinRegistry::app_hive(&hive).unwrap();
    let procs = FakeProcesses::default();
    let host = Host {
        registry: &reg,
        processes: &procs,
    };
    install(&sb.target, host, &sb.bundle, &opts(), &mut no_progress()).unwrap();
    assert!(
        reg.get_string(RUN_KEY, RUN_VALUE)
            .unwrap()
            .ends_with("--background")
    );
    assert_eq!(reg.get_dword(UNINSTALL_KEY, "NoRepair"), Some(1));
    // The app's own launch-at-login value goes too.
    reg.set_string(
        RUN_KEY,
        crate::registry::APP_RUN_VALUE,
        "\"Veil.exe\" --tray",
    )
    .unwrap();
    // So does the notification identity the app registers for practice mode.
    reg.set_string(crate::registry::NOTIFY_KEY, "DisplayName", "Veil")
        .unwrap();
    uninstall(
        &sb.target,
        host,
        UninstallOptions::default(),
        &mut no_progress(),
    )
    .unwrap();
    assert!(reg.get_string(RUN_KEY, RUN_VALUE).is_none());
    assert!(
        reg.get_string(RUN_KEY, crate::registry::APP_RUN_VALUE)
            .is_none()
    );
    assert!(!reg.key_exists(UNINSTALL_KEY));
    assert!(!reg.key_exists(crate::registry::NOTIFY_KEY));
}

// ---------------------------------------------------------------------------
// Updates (`VeilSetup.exe /update`)

fn update_opts() -> UpdateOptions {
    UpdateOptions {
        start_engine: true,
        setup_exe: None,
    }
}

/// An installed copy with its engine (pid 5) and app (pid 6) running, and a
/// newer engine in the bundle.
fn installed_and_running(sb: &Sandbox, host: Host<'_>, procs: &FakeProcesses) {
    install(&sb.target, host, &sb.bundle, &opts(), &mut no_progress()).unwrap();
    let app_dir = sb.target.app_dir();
    procs.table.lock().unwrap().extend([
        ProcessInfo {
            pid: 5,
            exe: app_dir.join("veil-engine.exe"),
        },
        ProcessInfo {
            pid: 6,
            exe: app_dir.join("Veil.exe"),
        },
    ]);
    fs::write(sb.bundle.engine.as_path(), b"engine v2").unwrap();
}

#[test]
fn update_never_closes_veil_during_a_session() {
    for activity in [EngineActivity::Busy, EngineActivity::Unknown] {
        let sb = Sandbox::new();
        sb.fx.install(DiscordChannel::Stable, "1.0.1");
        let reg = MemoryRegistry::default();
        let procs = FakeProcesses::default();
        let host = Host {
            registry: &reg,
            processes: &procs,
        };
        installed_and_running(&sb, host, &procs);
        let engine_before = fs::read(sb.target.app_dir().join("veil-engine.exe")).unwrap();
        let manifest_before = fs::read(sb.target.manifest_path()).unwrap();

        let asked = std::cell::Cell::new(0);
        let err = update(
            &sb.target,
            host,
            &sb.bundle,
            &update_opts(),
            &|| {
                asked.set(asked.get() + 1);
                activity
            },
            &mut no_progress(),
        )
        .unwrap_err();
        assert!(
            matches!(err, InjectError::EngineBusy),
            "{activity:?}: {err}"
        );
        assert_eq!(asked.get(), 1);
        // Nothing closed, copied, started or written.
        assert!(procs.terminated().is_empty(), "{activity:?}");
        assert!(procs.spawned().is_empty());
        assert_eq!(
            fs::read(sb.target.app_dir().join("veil-engine.exe")).unwrap(),
            engine_before
        );
        assert_eq!(
            fs::read(sb.target.manifest_path()).unwrap(),
            manifest_before
        );
    }
}

#[test]
fn update_replaces_files_and_keeps_the_users_discord_choices() {
    let sb = Sandbox::new();
    sb.fx.install(DiscordChannel::Stable, "1.0.1");
    let ptb = sb.fx.install(DiscordChannel::Ptb, "1.0.1");
    let reg = MemoryRegistry::default();
    let procs = FakeProcesses::default();
    let host = Host {
        registry: &reg,
        processes: &procs,
    };
    installed_and_running(&sb, host, &procs);
    // The user turned the integration off for PTB.
    let mut state = IntegrationState::load_from(&sb.target.integrations_path());
    state.set_discord_enabled(DiscordChannel::Ptb, false);
    state.save_to(&sb.target.integrations_path()).unwrap();
    fs::write(sb.fx.core_index(&ptb), VANILLA_INDEX).unwrap();
    // Discord Stable updated meanwhile, without Veil's line.
    let stable_new = sb.fx.install(DiscordChannel::Stable, "1.0.2");
    reg.set_string(UNINSTALL_KEY, "DisplayVersion", "0.0.1")
        .unwrap();

    let mut steps = Vec::new();
    let report = update(
        &sb.target,
        host,
        &sb.bundle,
        &update_opts(),
        &|| EngineActivity::Idle,
        &mut |p| steps.push(p.percent),
    )
    .unwrap();
    assert_eq!(steps.last(), Some(&100));
    assert!(steps.windows(2).all(|w| w[0] <= w[1]));

    let app_dir = sb.target.app_dir();
    assert_eq!(
        fs::read(app_dir.join("veil-engine.exe")).unwrap(),
        b"engine v2"
    );
    let mut killed = procs.terminated();
    killed.sort();
    assert_eq!(killed, vec![5, 6]);
    // The engine starts again (reopening the app is the installer's job).
    let spawned = procs.spawned();
    assert_eq!(spawned.len(), 1);
    assert!(fsx::same_path(
        &spawned[0].0,
        &app_dir.join("veil-engine.exe")
    ));
    assert_eq!(spawned[0].1, vec![OsString::from("--background")]);

    // Only Stable, which is on, is checked; PTB stays off and untouched.
    assert_eq!(report.discord.len(), 1);
    assert_eq!(report.discord[0].install.channel, DiscordChannel::Stable);
    assert_eq!(report.discord[0].action, DiscordAction::Injected);
    assert!(
        fs::read_to_string(sb.fx.core_index(&stable_new))
            .unwrap()
            .contains(crate::LOADER_MARKER)
    );
    assert_eq!(
        fs::read_to_string(sb.fx.core_index(&ptb)).unwrap(),
        VANILLA_INDEX
    );
    let state = IntegrationState::load_from(&sb.target.integrations_path());
    assert!(state.discord_enabled(DiscordChannel::Stable));
    assert!(!state.discord_enabled(DiscordChannel::Ptb));

    // Apps & features shows the new version.
    assert_eq!(
        reg.get_string(UNINSTALL_KEY, "DisplayVersion").as_deref(),
        Some(VERSION)
    );
    assert_eq!(report.manifest.version, VERSION);
}

#[test]
fn update_leaves_an_engine_that_started_a_session_during_the_copy() {
    let sb = Sandbox::new();
    sb.fx.install(DiscordChannel::Stable, "1.0.1");
    let reg = MemoryRegistry::default();
    let procs = FakeProcesses::default();
    let host = Host {
        registry: &reg,
        processes: &procs,
    };
    installed_and_running(&sb, host, &procs);
    let app_dir = sb.target.app_dir();
    let asked = std::cell::Cell::new(0);
    let report = update(
        &sb.target,
        host,
        &sb.bundle,
        &update_opts(),
        &|| {
            asked.set(asked.get() + 1);
            if asked.get() == 1 {
                return EngineActivity::Idle;
            }
            // Discord's mod started the engine again, and a stream began.
            procs.table.lock().unwrap().push(ProcessInfo {
                pid: 9,
                exe: app_dir.join("veil-engine.exe"),
            });
            EngineActivity::Busy
        },
        &mut no_progress(),
    )
    .unwrap();
    assert_eq!(asked.get(), 2);
    assert!(
        !procs.terminated().contains(&9),
        "the streaming engine was closed"
    );
    assert!(procs.spawned().is_empty(), "a second engine was started");
    assert!(
        report.warnings.iter().any(|w| w.contains("stream")),
        "{:?}",
        report.warnings
    );
    assert_eq!(
        fs::read(app_dir.join("veil-engine.exe")).unwrap(),
        b"engine v2"
    );
}

#[test]
fn installing_turns_veil_on_and_an_update_leaves_it_off() {
    let sb = Sandbox::new();
    sb.fx.install(DiscordChannel::Stable, "1.0.1");
    let reg = MemoryRegistry::default();
    let procs = FakeProcesses::default();
    let host = Host {
        registry: &reg,
        processes: &procs,
    };
    install(&sb.target, host, &sb.bundle, &opts(), &mut no_progress()).unwrap();
    let off = sb.target.off_marker_path();
    assert_eq!(off, sb.target.local_dir.join("off.json"));

    // Turned off: an update keeps it that way (its engine start exits at once).
    fs::write(&off, br#"{"since":1765000000000}"#).unwrap();
    update(
        &sb.target,
        host,
        &sb.bundle,
        &update_opts(),
        &|| EngineActivity::Idle,
        &mut no_progress(),
    )
    .unwrap();
    assert!(off.exists());

    // Installing again is asking for Veil: it's on.
    install(&sb.target, host, &sb.bundle, &opts(), &mut no_progress()).unwrap();
    assert!(!off.exists());

    // Uninstalling, even keeping the files, leaves no marker behind.
    fs::write(&off, b"{}").unwrap();
    let report = uninstall(
        &sb.target,
        host,
        UninstallOptions {
            keep_files: true,
            purge_settings: false,
        },
        &mut no_progress(),
    )
    .unwrap();
    assert!(!off.exists());
    assert!(report.removed.contains(&off));
}

#[test]
fn update_needs_an_installed_copy_that_isnt_a_dev_install() {
    let sb = Sandbox::new();
    let reg = MemoryRegistry::default();
    let procs = FakeProcesses::default();
    let host = Host {
        registry: &reg,
        processes: &procs,
    };
    let idle = || EngineActivity::Idle;
    let err = update(
        &sb.target,
        host,
        &sb.bundle,
        &update_opts(),
        &idle,
        &mut no_progress(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("isn't installed"), "{err}");
    assert!(!sb.target.app_dir().exists());

    install(&sb.target, host, &sb.bundle, &opts(), &mut no_progress()).unwrap();
    let mut m = read_manifest(&sb.target.manifest_path()).unwrap();
    m.dev = true;
    fsx::write_json_atomic(&sb.target.manifest_path(), &m).unwrap();
    let err = update(
        &sb.target,
        host,
        &sb.bundle,
        &update_opts(),
        &idle,
        &mut no_progress(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("development"), "{err}");
}
