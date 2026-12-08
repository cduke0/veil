#![cfg(windows)]
//! Runs the real `veil-cli.exe` end to end in a sandbox folder: synthetic
//! Discord installs, a private registry hive, no process control.

use std::path::Path;
use std::process::Command;

use serde_json::Value;
use veil_inject::DiscordChannel;
use veil_inject::fixture::{DiscordFixture, VANILLA_INDEX, veil_bundle};

fn run(sandbox: &Path, args: &[&str]) -> (bool, Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_veil-cli"))
        .arg("--sandbox")
        .arg(sandbox)
        .arg("--json")
        .args(args)
        .output()
        .expect("run veil-cli");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let v: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: bad json ({e}):\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out.status.success(), v)
}

#[test]
fn install_status_doctor_repair_uninstall() {
    let tmp = tempfile::tempdir().unwrap();
    let sb = tmp.path();
    let fx = DiscordFixture::at(sb.join("Local"));
    let stable = fx.install(DiscordChannel::Stable, "1.0.9271");
    fx.vencord(&stable);
    fx.betterdiscord(&stable);
    let stable_bd = std::fs::read_to_string(fx.core_index(&stable)).unwrap();
    let canary = fx.install(DiscordChannel::Canary, "1.0.883");
    // A leftover PTB root: only Update.exe.
    std::fs::create_dir_all(fx.root(DiscordChannel::Ptb)).unwrap();
    std::fs::write(fx.root(DiscordChannel::Ptb).join("Update.exe"), b"stub").unwrap();
    let payload = veil_bundle(&sb.join("payload"), true);

    // Not installed yet: doctor warns but doesn't fail; repair refuses.
    let (ok, v) = run(sb, &["doctor"]);
    assert!(ok, "{v}");
    let (ok, v) = run(sb, &["repair"]);
    assert!(!ok);
    assert_eq!(v["ok"], false);

    // Install.
    let (ok, v) = run(sb, &["install", "--source", payload.to_str().unwrap()]);
    assert!(ok, "{v}");
    let discord = v["report"]["discord"].as_array().unwrap();
    assert_eq!(discord.len(), 2, "{v}");
    assert!(discord.iter().all(|d| d["action"]["kind"] == "injected"));
    let app_dir = sb.join("Local").join("Veil").join("app");
    assert!(app_dir.join("veil-cli.exe").is_file());
    assert!(app_dir.join("Veil.exe").is_file());
    assert!(sb.join("StartMenu").join("Veil.lnk").is_file());

    // Status.
    let (ok, v) = run(sb, &["status"]);
    assert!(ok);
    let ds = v["discord"].as_array().unwrap();
    assert_eq!(ds.len(), 2);
    for d in ds {
        assert_eq!(d["injected"], true);
        assert_eq!(d["loaderValid"], true);
        assert_eq!(d["enabled"], true);
    }
    assert_eq!(
        ds[0]["otherMods"],
        serde_json::json!(["vencord", "better_discord"])
    );
    assert_eq!(v["engine"]["running"], false);
    assert!(
        v["backgroundRepair"]
            .as_str()
            .unwrap()
            .ends_with("--background")
    );

    // Doctor: healthy (the engine not running is only info).
    let (ok, v) = run(sb, &["doctor"]);
    assert!(ok, "{v}");
    let engine = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "engine")
        .unwrap();
    assert_eq!(engine["level"], "info");
    assert_eq!(engine["message"], "engine not running");

    // Discord Canary updates: the new version lacks Veil's line.
    let canary_new = fx.install(DiscordChannel::Canary, "1.0.884");
    let (ok, v) = run(sb, &["doctor"]);
    assert!(!ok, "doctor fails while the line is missing: {v}");
    let (ok, v) = run(sb, &["repair"]);
    assert!(ok, "{v}");
    let outcomes = v["outcomes"].as_array().unwrap();
    let canary_out = outcomes.iter().find(|o| o["channel"] == "canary").unwrap();
    assert_eq!(canary_out["action"], "repaired");
    assert_eq!(canary_out["version"], "1.0.884");
    let (ok, _) = run(sb, &["doctor"]);
    assert!(ok);

    // Uninstall: Discord back to how it was, other mods intact, registry clean.
    let (ok, v) = run(sb, &["uninstall"]);
    assert!(ok, "{v}");
    assert_eq!(
        std::fs::read_to_string(fx.core_index(&stable)).unwrap(),
        stable_bd
    );
    for app in [&canary, &canary_new] {
        assert_eq!(
            std::fs::read_to_string(fx.core_index(app)).unwrap(),
            VANILLA_INDEX
        );
    }
    assert!(!sb.join("Local").join("Veil").exists());
    assert!(!sb.join("StartMenu").join("Veil.lnk").exists());
    let reg = veil_inject::registry::WinRegistry::app_hive(&sb.join("registry.hive")).unwrap();
    use veil_inject::registry::Registry as _;
    assert!(
        reg.get_string(veil_inject::registry::RUN_KEY, "VeilEngine")
            .is_none()
    );
    assert!(!reg.key_exists(veil_inject::registry::UNINSTALL_KEY));
}

#[test]
fn bad_source_is_a_clear_json_error() {
    let tmp = tempfile::tempdir().unwrap();
    let (ok, v) = run(
        tmp.path(),
        &["install", "--source", tmp.path().to_str().unwrap()],
    );
    assert!(!ok);
    assert_eq!(v["ok"], false);
    assert!(
        v["error"].as_str().unwrap().contains("not a Veil bundle"),
        "{v}"
    );
}

#[test]
fn dev_inject_and_undo() {
    let tmp = tempfile::tempdir().unwrap();
    let sb = tmp.path();
    let fx = DiscordFixture::at(sb.join("Local"));
    let app = fx.install(DiscordChannel::Stable, "1.0.1");
    let repo = sb.join("repo");
    std::fs::create_dir_all(repo.join("mod")).unwrap();
    std::fs::write(repo.join("Cargo.toml"), "[workspace]").unwrap();
    std::fs::write(repo.join("mod").join("package.json"), "{}").unwrap();

    // Mod not built: clear error.
    let (ok, v) = run(sb, &["dev-inject", "--repo", repo.to_str().unwrap()]);
    assert!(!ok);
    assert!(v["error"].as_str().unwrap().contains("pnpm"), "{v}");

    veil_inject::fixture::mod_bundle(&repo.join("mod").join("dist"));
    let (ok, v) = run(sb, &["dev-inject", "--repo", repo.to_str().unwrap()]);
    assert!(ok, "{v}");
    assert_eq!(v["report"]["manifest"]["dev"], true);
    let index = std::fs::read_to_string(fx.core_index(&app)).unwrap();
    assert!(index.contains("repo\\\\mod\\\\dist\\\\main.js"), "{index}");

    let (ok, _) = run(sb, &["uninstall", "--keep-files"]);
    assert!(ok);
    assert_eq!(
        std::fs::read_to_string(fx.core_index(&app)).unwrap(),
        VANILLA_INDEX
    );
}
