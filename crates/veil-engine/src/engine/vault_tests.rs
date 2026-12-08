//! The secrets vault through the engine's API: the vault calls, who may make
//! them, the matcher reaching sensing and the paste guard, and a vault that
//! can't be opened. Real DPAPI (Windows) in a temp folder; made-up values.

use serde_json::Value;
use veil_core::Category;
use veil_protocol::{Call, ClientKind, Empty, ErrorCode, PasteCheck, VaultAdd, VaultRemove};
use zeroize::Zeroizing;

use super::RunMode;
use crate::testutil::{Harness, TOKEN, hello};

const VALUE: &str = "fake-vault-Tr0ub4dor&3x";

fn add(label: &str, value: &str) -> Call {
    Call::VaultAdd(VaultAdd {
        label: label.into(),
        value: Zeroizing::new(value.into()),
    })
}

fn list(h: &Harness) -> Value {
    h.call(Call::VaultList(Empty {})).expect("vault.list")
}

fn paste(h: &Harness, text: &str) -> Value {
    h.call(Call::PasteCheck(PasteCheck { text: text.into() }))
        .expect("paste.check")["categories"]
        .clone()
}

/// What the fake sensing was last told to look for.
fn sense_vault_len(h: &Harness) -> Option<usize> {
    let sense = h.factory.sense.lock();
    let state = sense.as_ref()?.state.lock();
    state.vault.clone()?.map(|m| m.len())
}

fn vault_check(h: &Harness) -> Option<Value> {
    let report = h.call(Call::HealthCheck(Empty {})).unwrap();
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "vault")
        .cloned()
}

#[cfg(windows)]
#[test]
fn add_list_remove_clear_and_the_matcher_follows() {
    let h = Harness::new();
    let empty = list(&h);
    assert_eq!(empty["status"], "ready");
    assert_eq!(empty["entries"], serde_json::json!([]));
    assert_eq!(empty["maxEntries"], 64);
    assert_eq!(sense_vault_len(&h), None, "sensing got no matcher yet");
    assert_eq!(
        paste(&h, &format!("see {VALUE} here")),
        serde_json::json!([])
    );

    let info = h.call(add("Fake bank login", VALUE)).unwrap();
    assert_eq!(info["label"], "Fake bank login");
    assert_eq!(info["length"], "medium");
    assert_eq!(info["matching"], "full");
    assert!(info["addedMs"].as_u64().unwrap() > 1_600_000_000_000);
    assert!(!info.to_string().contains("Tr0ub4dor"));
    assert_eq!(sense_vault_len(&h), Some(1));
    // The paste guard knows it now.
    assert_eq!(
        paste(&h, &format!("see {VALUE} here")),
        serde_json::json!(["vault_secret"])
    );
    // A file exists, locked.
    let file = std::fs::read(h.dir.path().join("vault.dat")).unwrap();
    assert!(!file.windows(9).any(|w| w == b"Tr0ub4dor"));

    let second = h.call(add("", "fake42")).unwrap();
    assert_eq!(second["matching"], "whole_word");
    let listing = list(&h);
    assert_eq!(listing["entries"].as_array().unwrap().len(), 2);
    assert!(!listing.to_string().contains("Tr0ub4dor"));
    assert!(!listing.to_string().contains("fake42"));

    // Problems come back as plain errors that never echo the value.
    let dup = h.call(add("again", VALUE)).unwrap_err();
    assert_eq!(dup.code, ErrorCode::BadRequest);
    assert!(!dup.message.contains("Tr0ub4dor"));
    assert_eq!(
        h.call(add("", "abc")).unwrap_err().code,
        ErrorCode::BadRequest
    );
    assert_eq!(
        h.call(Call::VaultRemove(VaultRemove {
            id: "ffffffffffffffff".into()
        }))
        .unwrap_err()
        .code,
        ErrorCode::BadRequest
    );

    h.call(Call::VaultRemove(VaultRemove {
        id: info["id"].as_str().unwrap().into(),
    }))
    .unwrap();
    assert_eq!(sense_vault_len(&h), Some(1));
    // Still password-shaped, but no longer a vault value.
    assert_eq!(paste(&h, VALUE), serde_json::json!(["password"]));

    h.call(Call::VaultClear(Empty {})).unwrap();
    assert_eq!(list(&h)["entries"], serde_json::json!([]));
    assert!(!h.dir.path().join("vault.dat").exists());
    // Sensing was told there's nothing to look for.
    let told = h
        .factory
        .sense
        .lock()
        .as_ref()
        .and_then(|s| s.state.lock().vault.clone());
    assert!(matches!(told, Some(None)));
}

#[cfg(windows)]
#[test]
fn a_saved_vault_is_loaded_and_handed_to_new_sensing() {
    let saved = {
        let h = Harness::new();
        h.call(add("Fake key", VALUE)).unwrap();
        std::fs::read(h.dir.path().join("vault.dat")).unwrap()
    };
    let h = Harness::build(RunMode::Normal, |d| {
        std::fs::write(d.join("vault.dat"), &saved).unwrap();
    });
    let listing = list(&h);
    assert_eq!(listing["status"], "ready");
    assert_eq!(listing["entries"][0]["label"], "Fake key");
    assert_eq!(sense_vault_len(&h), Some(1));
    assert_eq!(
        paste(&h, VALUE),
        serde_json::json!(["password", "vault_secret"])
    );
}

#[test]
fn only_the_app_manages_the_vault() {
    let h = Harness::new();
    for kind in [ClientKind::DiscordMod, ClientKind::Cli, ClientKind::Setup] {
        let mut ctx = h.engine.connect(Some(4321));
        h.engine
            .authenticate(&mut ctx, &hello(kind, TOKEN))
            .unwrap();
        for call in [
            add("x", VALUE),
            Call::VaultList(Empty {}),
            Call::VaultRemove(VaultRemove::default()),
            Call::VaultClear(Empty {}),
        ] {
            let e = h.call_as(&ctx, call).unwrap_err();
            assert_eq!(e.code, ErrorCode::Unsupported, "{kind:?}");
        }
        // Hotkeys and other internal callers have no kind at all.
        let anon = super::ClientCtx {
            conn: 0,
            pid: None,
            kind: None,
        };
        assert!(h.call_as(&anon, Call::VaultList(Empty {})).is_err());
    }
    let mut app = h.engine.connect(Some(1));
    h.engine
        .authenticate(&mut app, &hello(ClientKind::App, TOKEN))
        .unwrap();
    assert!(h.call_as(&app, Call::VaultList(Empty {})).is_ok());
}

#[test]
fn a_vault_that_cant_be_opened_leaves_the_engine_running() {
    for (bytes, status) in [
        (b"not a vault file".to_vec(), "damaged"),
        (
            [&b"VEILVLT1"[..], b"\x01\x02\x03 garbage blob"].concat(),
            "locked",
        ),
    ] {
        let h = Harness::build(RunMode::Normal, |d| {
            std::fs::write(d.join("vault.dat"), &bytes).unwrap();
        });
        let listing = list(&h);
        assert_eq!(listing["status"], status);
        assert_eq!(listing["entries"], serde_json::json!([]));
        // Everything else works.
        assert_eq!(h.call(Call::StatusGet(Empty {})).unwrap()["state"], "idle");
        assert_eq!(sense_vault_len(&h), None);
        // Health says so (not critical: protection still runs).
        let check = vault_check(&h).expect("a vault check");
        assert_eq!(check["ok"], false);
        assert_eq!(check["critical"], false);
        // Nothing is written over the file until the user clears it.
        assert_eq!(
            h.call(add("", VALUE)).unwrap_err().code,
            ErrorCode::NotReady
        );
        assert_eq!(
            std::fs::read(h.dir.path().join("vault.dat")).unwrap(),
            bytes
        );
        h.call(Call::VaultClear(Empty {})).unwrap();
        assert_eq!(list(&h)["status"], "ready");
        assert!(vault_check(&h).is_none());
        assert!(!h.dir.path().join("vault.dat").exists());
    }
}

#[test]
fn a_vault_value_is_never_revealed() {
    use crate::scene::{RevealPick, Scene};
    use veil_core::Rect;
    use veil_core::scene::{CandidateSource, Region};
    let mut scene = Scene::new();
    let region = Region {
        rect: Rect::new(10, 10, 100, 20),
        category: Category::VaultSecret,
        source: CandidateSource::Ocr,
        window: None,
    };
    assert_eq!(
        scene.reveal_at(&[region], 20, 15, 1),
        RevealPick::NotAllowed(Category::VaultSecret)
    );
}
