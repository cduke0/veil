use std::time::Duration;

use super::*;

#[test]
fn finds_repo_from_explicit_path_and_builds_dev_sources() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("checkout");
    std::fs::create_dir_all(repo.join("mod")).unwrap();
    std::fs::write(repo.join("Cargo.toml"), "[workspace]").unwrap();
    std::fs::write(repo.join("mod").join("package.json"), "{}").unwrap();
    let dev = dev_sources(Some(repo.clone()), true).unwrap();
    assert_eq!(dev.mod_dir, repo.join("mod").join("dist"));
    assert_eq!(
        dev.engine,
        repo.join("target").join("release").join("veil-engine.exe")
    );
    assert!(dev.cli.ends_with("veil-cli.exe"));
    assert!(dev.app.is_none());
}

#[test]
fn cli_parses_every_command() {
    for args in [
        vec!["veil-cli", "status", "--json"],
        vec!["veil-cli", "doctor"],
        vec![
            "veil-cli",
            "install",
            "--source",
            "x",
            "--no-discord",
            "--channel",
            "ptb",
            "--channel",
            "canary",
        ],
        vec!["veil-cli", "uninstall", "--keep-files", "--purge-settings"],
        vec!["veil-cli", "repair", "--restart-discord"],
        vec!["veil-cli", "dev-inject", "--release"],
        vec!["veil-cli", "--sandbox", "C:\\sb", "status"],
        vec![
            "veil-cli",
            "status",
            "--registry-hive",
            "h.hive",
            "--no-processes",
        ],
        vec!["veil-cli", "update-keygen", "--out", "k.txt"],
        vec![
            "veil-cli",
            "update-sign",
            "--key-file",
            "k.txt",
            "--version",
            "0.2.0",
            "--file",
            "VeilSetup-0.2.0.exe",
            "--url",
            SIGN_URL,
        ],
        vec![
            "veil-cli",
            "--json",
            "update-sign",
            "--key-env",
            "VEIL_UPDATE_SIGNING_KEY",
            "--version",
            "0.2.0",
            "--file",
            "x.exe",
            "--url",
            "u",
            "--out",
            "release/latest.json",
            "--notes",
            "n",
            "--allow-other-key",
        ],
    ] {
        Cli::try_parse_from(&args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
    }
    assert!(Cli::try_parse_from(["veil-cli", "install", "--channel", "nightly"]).is_err());
    // update-sign needs exactly one key source; update-keygen needs --out.
    let base = [
        "veil-cli",
        "update-sign",
        "--version",
        "0.2.0",
        "--file",
        "x.exe",
        "--url",
        "u",
    ];
    assert!(Cli::try_parse_from(base).is_err());
    let mut both = base.to_vec();
    both.extend(["--key-file", "k", "--key-env", "K"]);
    assert!(Cli::try_parse_from(both).is_err());
    assert!(Cli::try_parse_from(["veil-cli", "update-keygen"]).is_err());
}

const SIGN_URL: &str =
    "https://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe";

fn sign_args(dir: &Path, key: release::KeySource, allow_other_key: bool) -> release::SignArgs {
    release::SignArgs {
        key,
        version: "0.2.0".into(),
        file: dir.join("VeilSetup-0.2.0.exe"),
        url: SIGN_URL.into(),
        out: dir.join("latest.json"),
        notes: None,
        allow_other_key,
    }
}

/// keygen, then sign with that throwaway key: the manifest is what the app's
/// check accepts with that key, and the real release key refuses it.
#[test]
fn keygen_and_sign_round_trip_with_a_throwaway_key() {
    let dir = tempfile::tempdir().unwrap();
    let key_file = dir.path().join("keys").join("throwaway.txt");
    let made = release::keygen(&key_file).unwrap();
    assert_ne!(made.public_key, veil_update::RELEASE_PUBLIC_KEY);
    let text = std::fs::read_to_string(&key_file).unwrap();
    assert!(text.starts_with(veil_update::SECRET_KEY_PREFIX));
    // Never over an existing key.
    assert!(release::keygen(&key_file).is_err());
    assert_eq!(std::fs::read_to_string(&key_file).unwrap(), text);

    let installer = b"MZ synthetic installer bytes";
    std::fs::write(dir.path().join("VeilSetup-0.2.0.exe"), installer).unwrap();

    // Not the key this build trusts: refused without --allow-other-key, and
    // nothing is written.
    let err = release::sign(&sign_args(
        dir.path(),
        release::KeySource::File(key_file.clone()),
        false,
    ))
    .unwrap_err()
    .to_string();
    assert!(err.contains("--allow-other-key"), "{err}");
    assert!(!dir.path().join("latest.json").exists());

    let signed = release::sign(&sign_args(
        dir.path(),
        release::KeySource::File(key_file.clone()),
        true,
    ))
    .unwrap();
    assert_eq!(signed.public_key, made.public_key);
    assert_eq!(signed.size, installer.len() as u64);
    assert_eq!(
        signed.sha256,
        veil_update::to_hex(&veil_update::sha256(installer))
    );

    let bytes = std::fs::read(dir.path().join("latest.json")).unwrap();
    let public = veil_update::PublicKey::from_hex(&made.public_key).unwrap();
    let current = veil_update::parse_version("0.1.0").unwrap();
    match veil_update::check_manifest(&bytes, &current, &public).unwrap() {
        veil_update::Check::Available(u) => {
            assert_eq!(u.version.to_string(), "0.2.0");
            assert_eq!(u.url, SIGN_URL);
            assert_eq!(u.sha256, veil_update::sha256(installer));
        }
        veil_update::Check::UpToDate => panic!("0.2.0 is newer"),
    }
    let release_key = veil_update::release_key().unwrap();
    assert_eq!(
        veil_update::check_manifest(&bytes, &current, &release_key),
        Err(veil_update::ManifestError::BadSignature)
    );
}

#[test]
fn sign_refuses_bad_input_without_echoing_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let key_file = dir.path().join("k.txt");
    release::keygen(&key_file).unwrap();
    let secret = std::fs::read_to_string(&key_file).unwrap();
    let secret_hex = secret
        .trim()
        .strip_prefix(veil_update::SECRET_KEY_PREFIX)
        .unwrap()
        .to_string();
    std::fs::write(dir.path().join("VeilSetup-0.2.0.exe"), b"MZ").unwrap();
    let key = || release::KeySource::File(key_file.clone());

    let mut args = sign_args(dir.path(), key(), true);
    args.version = "v0.2.0".into();
    assert!(release::sign(&args).is_err());
    let mut args = sign_args(dir.path(), key(), true);
    args.url = "https://example.com/VeilSetup-0.2.0.exe".into();
    assert!(release::sign(&args).is_err());
    let mut args = sign_args(dir.path(), key(), true);
    args.file = dir.path().join("missing.exe");
    assert!(release::sign(&args).is_err());
    std::fs::write(dir.path().join("empty.exe"), b"").unwrap();
    let mut args = sign_args(dir.path(), key(), true);
    args.file = dir.path().join("empty.exe");
    assert!(release::sign(&args).is_err());

    // A broken key file: the error names the file, not its contents.
    let broken = dir.path().join("broken.txt");
    let tampered = format!("{}{}", veil_update::SECRET_KEY_PREFIX, &secret_hex[2..]);
    std::fs::write(&broken, &tampered).unwrap();
    let err = release::sign(&sign_args(
        dir.path(),
        release::KeySource::File(broken),
        true,
    ))
    .unwrap_err()
    .to_string();
    assert!(!err.contains(&secret_hex[2..]), "the error shows the key");
    // An unset variable.
    let err = release::sign(&sign_args(
        dir.path(),
        release::KeySource::Env("VEIL_TEST_UNSET_SIGNING_KEY_VAR".into()),
        true,
    ))
    .unwrap_err()
    .to_string();
    assert!(err.contains("VEIL_TEST_UNSET_SIGNING_KEY_VAR"), "{err}");
    assert!(!dir.path().join("latest.json").exists());
}

/// A fake engine on a real named pipe: doctor's engine check speaks the
/// protocol (hello with the token, then health.check).
#[cfg(windows)]
#[test]
fn engine_probe_talks_to_a_pipe_server() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::windows::io::FromRawHandle;

    use veil_protocol::{
        Call, Check, EngineInfo, HealthReport, HelloResult, PROTOCOL_VERSION, Request, Response,
    };
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows_core::HSTRING;

    let pipe = format!(r"\\.\pipe\veil-cli-test-{}", std::process::id());
    let token = "fake-token-for-tests";
    // SAFETY: creating a pipe with a valid name; the handle is owned by the File below.
    let handle = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(pipe.as_str()),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            1,
            4096,
            4096,
            0,
            None,
        )
    };
    assert!(!handle.is_invalid());
    let raw = handle.0 as isize;
    let server = std::thread::spawn(move || {
        let handle = windows::Win32::Foundation::HANDLE(raw as *mut core::ffi::c_void);
        // SAFETY: valid pipe handle; blocks until the client connects.
        let _ = unsafe { ConnectNamedPipe(handle, None) };
        // SAFETY: we own the handle from here on.
        let file = unsafe { std::fs::File::from_raw_handle(handle.0) };
        let mut w = file.try_clone().unwrap();
        let mut r = BufReader::new(file);
        let mut line = String::new();
        let mut handled = 0;
        while handled < 2 && r.read_line(&mut line).unwrap() > 0 {
            let req: Request = serde_json::from_str(&line).unwrap();
            line.clear();
            let id = req.id.unwrap();
            // An unsolicited event first, which the client must skip.
            writeln!(
                w,
                r#"{{"event":"notice","data":{{"level":"info","code":"x","message":"m"}}}}"#
            )
            .unwrap();
            let resp = match req.call {
                Call::Hello(h) => {
                    assert_eq!(h.token, token);
                    Response::ok(
                        id,
                        HelloResult {
                            engine_version: "9.9.9".into(),
                            protocol_version: PROTOCOL_VERSION,
                            capabilities: vec![],
                        },
                    )
                }
                Call::HealthCheck(_) => Response::ok(
                    id,
                    HealthReport {
                        ok: false,
                        checks: vec![Check {
                            id: "capture".into(),
                            ok: false,
                            critical: true,
                            message: String::new(),
                        }],
                    },
                ),
                _ => panic!("unexpected call"),
            };
            writeln!(w, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
            handled += 1;
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let engine_json = dir.path().join("engine.json");
    let info = EngineInfo {
        pipe,
        token: token.into(),
        pid: std::process::id(),
        engine_version: "9.9.9".into(),
        protocol_version: PROTOCOL_VERSION,
    };
    std::fs::write(&engine_json, serde_json::to_vec(&info).unwrap()).unwrap();
    let probe = engine::probe(&engine_json, Duration::from_secs(5));
    server.join().unwrap();
    assert!(probe.running, "{probe:?}");
    assert_eq!(probe.version.as_deref(), Some("9.9.9"));
    let health = probe.health.unwrap();
    assert!(!health.ok);
    assert_eq!(health.checks[0].id, "capture");
}
