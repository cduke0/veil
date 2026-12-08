//! Where to find `veil-engine.exe` when it isn't running.
//!
//! Order: the installed engine from `%LOCALAPPDATA%\Veil\install.json`, then
//! `veil-engine.exe` next to `Veil.exe`, then (debug builds only) a workspace
//! `target\{debug,release}` folder above the app or the source checkout.

use std::path::{Path, PathBuf};

#[cfg(windows)]
pub const ENGINE_EXE: &str = "veil-engine.exe";
#[cfg(not(windows))]
pub const ENGINE_EXE: &str = "veil-engine";

/// Inputs for [`resolve_engine_path`].
#[derive(Debug, Default)]
pub struct EngineSearch<'a> {
    /// `enginePath` from install.json, if the manifest exists.
    pub manifest_engine: Option<&'a Path>,
    /// Folder containing the running `Veil.exe`.
    pub exe_dir: Option<&'a Path>,
    /// Folders whose ancestors may hold a cargo `target` dir (debug builds only).
    pub dev_roots: Vec<&'a Path>,
    /// Prefer `target\release` over `target\debug` when both exist.
    pub prefer_release: bool,
}

pub fn resolve_engine_path(
    search: &EngineSearch<'_>,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(p) = search.manifest_engine
        && exists(p)
    {
        return Some(p.to_path_buf());
    }
    if let Some(dir) = search.exe_dir {
        let p = dir.join(ENGINE_EXE);
        if exists(&p) {
            return Some(p);
        }
    }
    let profiles: [&str; 2] = if search.prefer_release {
        ["release", "debug"]
    } else {
        ["debug", "release"]
    };
    for root in &search.dev_roots {
        for dir in root.ancestors() {
            for profile in profiles {
                let p = dir.join("target").join(profile).join(ENGINE_EXE);
                if exists(&p) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// Resolve with the real environment.
pub fn find_engine() -> Option<PathBuf> {
    let manifest = read_install_manifest();
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(Path::parent);
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let mut dev_roots = Vec::new();
    if cfg!(debug_assertions) {
        if let Some(d) = exe_dir {
            dev_roots.push(d);
        }
        dev_roots.push(workspace.as_path());
    }
    let search = EngineSearch {
        manifest_engine: manifest.as_ref().map(|m| m.engine_path.as_path()),
        exe_dir,
        dev_roots,
        prefer_release: !cfg!(debug_assertions),
    };
    resolve_engine_path(&search, Path::is_file)
}

/// `%LOCALAPPDATA%\Veil\install.json`, if present and valid.
pub fn read_install_manifest() -> Option<veil_protocol::paths::InstallManifest> {
    let text = std::fs::read_to_string(crate::paths::AppPaths::from_env().install_manifest).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn exists_in(set: &[PathBuf]) -> impl Fn(&Path) -> bool + '_ {
        let set: HashSet<&Path> = set.iter().map(PathBuf::as_path).collect();
        move |p: &Path| set.contains(p)
    }

    #[test]
    fn manifest_wins() {
        let manifest = PathBuf::from("/install/veil-engine.exe");
        let sibling = PathBuf::from("/app").join(ENGINE_EXE);
        let files = vec![manifest.clone(), sibling];
        let s = EngineSearch {
            manifest_engine: Some(&manifest),
            exe_dir: Some(Path::new("/app")),
            ..Default::default()
        };
        assert_eq!(resolve_engine_path(&s, exists_in(&files)), Some(manifest));
    }

    #[test]
    fn missing_manifest_target_falls_back_to_sibling() {
        let manifest = PathBuf::from("/gone/veil-engine.exe");
        let sibling = PathBuf::from("/app").join(ENGINE_EXE);
        let files = vec![sibling.clone()];
        let s = EngineSearch {
            manifest_engine: Some(&manifest),
            exe_dir: Some(Path::new("/app")),
            ..Default::default()
        };
        assert_eq!(resolve_engine_path(&s, exists_in(&files)), Some(sibling));
    }

    #[test]
    fn dev_search_walks_up_to_target() {
        let root = PathBuf::from("/repo");
        let debug = root.join("target").join("debug").join(ENGINE_EXE);
        let release = root.join("target").join("release").join(ENGINE_EXE);
        let files = vec![debug.clone(), release.clone()];
        let start = root.join("app").join("src-tauri");
        let mut s = EngineSearch {
            dev_roots: vec![&start],
            ..Default::default()
        };
        assert_eq!(resolve_engine_path(&s, exists_in(&files)), Some(debug));
        s.prefer_release = true;
        assert_eq!(resolve_engine_path(&s, exists_in(&files)), Some(release));
    }

    #[test]
    fn nothing_found() {
        let s = EngineSearch {
            exe_dir: Some(Path::new("/app")),
            dev_roots: vec![Path::new("/repo/app")],
            ..Default::default()
        };
        assert_eq!(resolve_engine_path(&s, |_| false), None);
    }

    #[test]
    fn no_dev_roots_means_no_walk() {
        let debug = PathBuf::from("/repo/target/debug").join(ENGINE_EXE);
        let files = vec![debug];
        let s = EngineSearch {
            exe_dir: Some(Path::new("/repo/app")),
            ..Default::default()
        };
        assert_eq!(resolve_engine_path(&s, exists_in(&files)), None);
    }
}
