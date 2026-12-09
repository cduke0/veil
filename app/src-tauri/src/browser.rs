//! The Integrations page's Browsers card: the Veil extension's native host
//! (Setup registers it; Connect registers it again) and the folder holding
//! the built extension, for the browser's "Load unpacked".

use std::path::{Path, PathBuf};

use serde::Serialize;
use veil_inject::browser::{self, EXTENSION_DIR, HOST_EXE};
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
    BrowserIntegration {
        available: files().is_some(),
        registered: browser::host_registered(&Target::system(), registry().as_ref()),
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
        let v = serde_json::to_value(BrowserIntegration {
            available: true,
            registered: false,
        })
        .unwrap();
        assert_eq!(
            v,
            serde_json::json!({ "available": true, "registered": false })
        );
    }
}
