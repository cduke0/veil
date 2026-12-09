//! The browser extension's native messaging host (docs/browser-extension.md):
//! the manifest Chromium browsers read to start `veil-browser-host.exe`, and
//! the per-user registry keys that point each browser at it. Only Veil's own
//! extension id may connect.

use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::fsx;
use crate::install::Target;
use crate::registry::Registry;

/// The native messaging host's name (`chrome.runtime.connectNative`).
pub const HOST_NAME: &str = "com.veil.bridge";
/// Veil's extension id (from the `key` in `browser/manifest.json`).
pub const EXTENSION_ID: &str = "jgfbonmlcggkojkjolonafjchgmbhpae";
pub const HOST_EXE: &str = "veil-browser-host.exe";
/// The built extension in the install folder, for "Load unpacked".
pub const EXTENSION_DIR: &str = "browser";

/// Where each Chromium browser looks for native messaging hosts, under
/// `HKCU`. Opera and Vivaldi read Chrome's.
pub const BROWSER_KEYS: [(&str, &str); 4] = [
    (
        "Chrome",
        r"Software\Google\Chrome\NativeMessagingHosts\com.veil.bridge",
    ),
    (
        "Edge",
        r"Software\Microsoft\Edge\NativeMessagingHosts\com.veil.bridge",
    ),
    (
        "Brave",
        r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.veil.bridge",
    ),
    (
        "Chromium",
        r"Software\Chromium\NativeMessagingHosts\com.veil.bridge",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct HostManifest {
    name: &'static str,
    description: &'static str,
    path: PathBuf,
    #[serde(rename = "type")]
    kind: &'static str,
    allowed_origins: Vec<String>,
}

/// `%LOCALAPPDATA%\Veil\browser\com.veil.bridge.json`.
pub fn host_manifest_path(target: &Target) -> PathBuf {
    target
        .local_dir
        .join("browser")
        .join(format!("{HOST_NAME}.json"))
}

/// Write the host manifest for `host_exe` and point every browser at it.
pub fn register_host(target: &Target, registry: &dyn Registry, host_exe: &Path) -> io::Result<()> {
    let manifest = HostManifest {
        name: HOST_NAME,
        description: "Veil: lets the Veil extension reach the Veil engine on this PC",
        path: host_exe.to_path_buf(),
        kind: "stdio",
        allowed_origins: vec![format!("chrome-extension://{EXTENSION_ID}/")],
    };
    let path = host_manifest_path(target);
    fsx::write_json_atomic(&path, &manifest).map_err(io::Error::other)?;
    let value = path.to_string_lossy();
    for (_, key) in BROWSER_KEYS {
        registry.set_string(key, "", &value)?;
    }
    Ok(())
}

/// Remove the keys and the manifest; what couldn't be removed, as warnings.
pub fn unregister_host(target: &Target, registry: &dyn Registry) -> Vec<String> {
    let mut warnings = Vec::new();
    for (browser, key) in BROWSER_KEYS {
        if let Err(e) = registry.delete_key(key) {
            warnings.push(format!("Couldn't remove Veil's {browser} connection: {e}"));
        }
    }
    let path = host_manifest_path(target);
    if let Err(e) = fsx::remove_file_if_exists(&path) {
        warnings.push(format!("Couldn't remove {}: {e}", path.display()));
    }
    warnings
}

/// Every browser points at the manifest, and it names an existing host.
pub fn host_registered(target: &Target, registry: &dyn Registry) -> bool {
    let path = host_manifest_path(target);
    let expected = path.to_string_lossy();
    let keys_ok = BROWSER_KEYS
        .iter()
        .all(|(_, key)| registry.get_string(key, "").as_deref() == Some(&*expected));
    keys_ok
        && fsx::read_limited(&path, 64 * 1024)
            .ok()
            .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
            .and_then(|v| v["path"].as_str().map(PathBuf::from))
            .is_some_and(|exe| exe.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::MemoryRegistry;

    #[test]
    fn registers_for_every_browser_and_only_veils_extension() {
        let dir = tempfile::tempdir().unwrap();
        let target = Target::sandbox(dir.path());
        let reg = MemoryRegistry::default();
        let exe = target.app_dir().join(HOST_EXE);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"host").unwrap();
        assert!(!host_registered(&target, &reg));

        register_host(&target, &reg, &exe).unwrap();
        assert!(host_registered(&target, &reg));
        let path = host_manifest_path(&target);
        for (_, key) in BROWSER_KEYS {
            assert_eq!(
                reg.get_string(key, "").as_deref(),
                Some(&*path.to_string_lossy())
            );
        }
        let m: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(m["name"], HOST_NAME);
        assert_eq!(m["type"], "stdio");
        assert_eq!(m["path"], exe.to_string_lossy().as_ref());
        assert_eq!(
            m["allowed_origins"],
            serde_json::json!(["chrome-extension://jgfbonmlcggkojkjolonafjchgmbhpae/"])
        );

        // The host gone: not registered any more (the app offers a repair).
        std::fs::remove_file(&exe).unwrap();
        assert!(!host_registered(&target, &reg));

        assert!(unregister_host(&target, &reg).is_empty());
        for (_, key) in BROWSER_KEYS {
            assert!(!reg.key_exists(key));
        }
        assert!(!path.exists());
    }
}
