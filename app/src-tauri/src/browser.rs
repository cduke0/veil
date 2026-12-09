//! The Browsers page: the Chromium browsers on this PC and Veil's extension
//! in each, the extension's native host (Setup registers it; Repair registers
//! it again), the folder holding the built extension for "Load unpacked", and
//! Veil's store listings once it has them.

use std::path::{Path, PathBuf};

use serde::Serialize;
use veil_inject::browser::{
    self, BROWSERS, Bases, EXTENSION_DIR, ExtensionState, Found, HOST_EXE, STORE_IDS,
};
use veil_inject::install::Target;
use veil_inject::registry::Registry;

use crate::error::CallError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserIntegration {
    /// This copy of Veil has the browser host and the extension.
    pub available: bool,
    /// Chrome, Edge, Brave and Chromium can start the host.
    pub registered: bool,
    /// The Chromium browsers used on this PC, with Veil's extension in each.
    pub browsers: Vec<BrowserStatus>,
    /// The built extension's folder, for "Load unpacked".
    pub folder: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserStatus {
    pub id: &'static str,
    /// The engine's name for it: connected while health has `browser.<kind>`.
    pub kind: &'static str,
    pub name: &'static str,
    pub extension: ExtensionState,
    /// For the address bar: browsers don't open it for other programs.
    pub extensions_page: &'static str,
    /// Veil's page in this browser's store, once it's listed there.
    pub store_url: Option<String>,
}

impl From<&Found> for BrowserStatus {
    fn from(f: &Found) -> Self {
        let b = &f.browser;
        Self {
            id: b.id,
            kind: b.kind,
            name: b.name,
            extension: f.extension,
            extensions_page: b.extensions_page,
            store_url: b.store.and_then(|s| s.listing_url(&STORE_IDS)),
        }
    }
}

struct Files {
    host: PathBuf,
    extension: PathBuf,
}

/// Next to the engine `install.json` names. A dev install (engine in
/// `target\<profile>`) uses the checkout's `browser\dist`.
fn files() -> Option<Files> {
    let manifest = crate::engine_path::read_install_manifest()?;
    let dir = manifest.engine_path.parent()?.to_path_buf();
    files_in(&dir, manifest.dev)
}

fn files_in(engine_dir: &Path, dev: bool) -> Option<Files> {
    let host = engine_dir.join(HOST_EXE);
    let mut extension = engine_dir.join(EXTENSION_DIR);
    if dev
        && !extension.join("manifest.json").is_file()
        && let Some(root) = engine_dir.parent().and_then(Path::parent)
    {
        extension = root.join("browser").join("dist");
    }
    (host.is_file() && extension.join("manifest.json").is_file())
        .then_some(Files { host, extension })
}

#[cfg(windows)]
fn registry() -> Box<dyn Registry> {
    Box::new(veil_inject::registry::WinRegistry::current_user())
}
#[cfg(not(windows))]
fn registry() -> Box<dyn Registry> {
    Box::new(veil_inject::registry::MemoryRegistry::default())
}

fn missing() -> CallError {
    CallError::new(
        "not_found",
        "Veil's browser extension wasn't found. Reinstall Veil to fix this.",
    )
}

pub fn status() -> BrowserIntegration {
    let files = files();
    // Read only: a sandboxed dev run sees the real browsers but changes nothing.
    let found = browser::find_browsers(&Bases::system(), &STORE_IDS.all());
    BrowserIntegration {
        available: files.is_some(),
        registered: browser::host_registered(&Target::system(), registry().as_ref()),
        browsers: found.iter().map(BrowserStatus::from).collect(),
        folder: files.map(|f| f.extension.to_string_lossy().into_owned()),
    }
}

/// Point every Chromium browser at Veil's host again.
pub fn connect() -> Result<BrowserIntegration, CallError> {
    // The keys are the real HKCU ones; a VEIL_HOME dev run leaves them alone.
    if crate::integrations::sandboxed() {
        return Err(CallError::new(
            "sandboxed",
            "This is a sandboxed dev run (VEIL_HOME is set), so Veil won't change your real browsers.",
        ));
    }
    let files = files().ok_or_else(missing)?;
    browser::register_host(&Target::system(), registry().as_ref(), &files.host).map_err(|e| {
        tracing::warn!(error = %e, "browser host registration failed");
        CallError::new(
            "failed",
            "Veil couldn't set up the browser connection. Try again, or reinstall Veil.",
        )
    })?;
    tracing::info!("browser host registered");
    Ok(status())
}

/// The built extension's folder, for "Load unpacked".
pub fn extension_dir() -> Result<PathBuf, CallError> {
    files().map(|f| f.extension).ok_or_else(missing)
}

/// Veil's store page for the browser `id`, and the program to open it in.
pub fn store_page(id: &str) -> Result<(String, Option<&'static str>), CallError> {
    let b = BROWSERS
        .iter()
        .find(|b| b.id == id)
        .ok_or_else(|| CallError::bad_request("Unknown browser."))?;
    let url = b
        .store
        .and_then(|s| s.listing_url(&STORE_IDS))
        .ok_or_else(|| {
            CallError::new(
                "not_found",
                format!(
                    "Veil isn't in {}'s store yet. Add it from its folder instead.",
                    b.name
                ),
            )
        })?;
    Ok((url, b.exe))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_files_next_to_the_engine_or_in_a_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let engine_dir = tmp.path().join("target").join("debug");
        std::fs::create_dir_all(&engine_dir).unwrap();
        assert!(files_in(&engine_dir, true).is_none());

        std::fs::write(engine_dir.join(HOST_EXE), b"host").unwrap();
        let dist = tmp.path().join("browser").join("dist");
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::write(dist.join("manifest.json"), b"{}").unwrap();
        // Only a dev install looks in the checkout.
        assert!(files_in(&engine_dir, false).is_none());
        let f = files_in(&engine_dir, true).unwrap();
        assert_eq!(f.extension, dist);

        // An installed copy: next to the engine.
        let ext = engine_dir.join(EXTENSION_DIR);
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("manifest.json"), b"{}").unwrap();
        assert_eq!(files_in(&engine_dir, false).unwrap().extension, ext);
        assert_eq!(files_in(&engine_dir, true).unwrap().extension, ext);
    }

    #[test]
    fn status_shape() {
        let found = Found {
            browser: BROWSERS[0],
            extension: ExtensionState::Off,
        };
        let v = serde_json::to_value(BrowserIntegration {
            available: true,
            registered: false,
            browsers: vec![BrowserStatus::from(&found)],
            folder: Some(r"C:\Veil\browser".into()),
        })
        .unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "available": true,
                "registered": false,
                "browsers": [{
                    "id": "chrome",
                    "kind": "chrome",
                    "name": "Chrome",
                    "extension": "off",
                    "extensionsPage": "chrome://extensions",
                    "storeUrl": null,
                }],
                "folder": r"C:\Veil\browser",
            })
        );
    }

    #[test]
    fn store_pages_wait_for_a_listing() {
        assert_eq!(store_page("chrome").unwrap_err().code, "not_found");
        assert_eq!(store_page("opera").unwrap_err().code, "not_found");
        assert_eq!(store_page("netscape").unwrap_err().code, "bad_request");
    }
}
