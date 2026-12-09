//! Synthetic Discord installs for tests (this crate's, the CLI's and setup's).
//! Everything is written under a caller-chosen base folder that stands in for
//! `%LOCALAPPDATA%`; nothing here ever touches a real install.

use std::fs;
use std::path::{Path, PathBuf};

use crate::DiscordChannel;
use crate::asar;
use crate::discover::{channel_exe, channel_folder};

pub const VANILLA_INDEX: &str = "module.exports = require('./core.asar');\r\n";

pub struct DiscordFixture {
    base: PathBuf,
    #[cfg(test)]
    _tmp: Option<tempfile::TempDir>,
}

fn w(path: &Path, data: impl AsRef<[u8]>) {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).expect("fixture dir");
    }
    fs::write(path, data).expect("fixture write");
}

fn js_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "\\\\")
}

impl DiscordFixture {
    /// A fixture rooted at `base` (stands in for `%LOCALAPPDATA%`).
    pub fn at(base: impl Into<PathBuf>) -> Self {
        let base = base.into();
        fs::create_dir_all(&base).expect("fixture base");
        Self {
            base,
            #[cfg(test)]
            _tmp: None,
        }
    }

    #[cfg(test)]
    pub fn temp() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let base = tmp.path().join("Local");
        fs::create_dir_all(&base).expect("fixture base");
        Self {
            base,
            _tmp: Some(tmp),
        }
    }

    pub fn base(&self) -> &Path {
        &self.base
    }

    /// A fake `%APPDATA%` next to the base, where mods keep their files.
    pub fn roaming(&self) -> PathBuf {
        self.base.parent().unwrap_or(&self.base).join("Roaming")
    }

    pub fn root(&self, channel: DiscordChannel) -> PathBuf {
        self.base
            .join(channel_folder(channel).unwrap_or("DiscordUnknown"))
    }

    /// A complete, vanilla install of `version`. Returns the `app-<version>` folder.
    pub fn install(&self, channel: DiscordChannel, version: &str) -> PathBuf {
        let root = self.root(channel);
        w(&root.join("Update.exe"), b"stub");
        let app = root.join(format!("app-{version}"));
        w(
            &app.join(channel_exe(channel).unwrap_or("Discord.exe")),
            b"stub",
        );
        let channel_name = serde_json::to_value(channel)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        w(
            &app.join("resources").join("build_info.json"),
            format!(r#"{{"releaseChannel":"{channel_name}","version":"{version}"}}"#),
        );
        w(
            &app.join("resources").join("app.asar"),
            asar::build(&[
                (
                    "package.json",
                    br#"{"name":"discord","main":"app_bootstrap/index.js"}"#,
                ),
                ("app_bootstrap/index.js", b"// discord bootstrap"),
                ("common/paths.js", b"// paths"),
            ]),
        );
        self.add_core_module(&app, 1);
        app
    }

    /// Swaps in the newer `app.asar` layout (seen on Stable 1.0.9271): the
    /// bootstrapper bundled into one `bundle.js`, no `app_bootstrap\` folder.
    pub fn bundled_bootstrap(&self, app_dir: &Path) {
        w(
            &app_dir.join("resources").join("app.asar"),
            asar::build(&[
                (
                    "package.json",
                    br#"{"name":"discord","description":"Discord Client for Desktop - Bootstrapper","main":"bundle.js","private":true}"#,
                ),
                ("bundle.js", b"// discord bootstrap, bundled"),
                ("splashScreenPreload.js", b"// splash preload"),
                ("splash/index.html", b"<!doctype html>"),
                ("data/README", b"data"),
            ]),
        );
    }

    /// Adds `modules\discord_desktop_core-<n>` with a vanilla index.js.
    pub fn add_core_module(&self, app_dir: &Path, n: u32) -> PathBuf {
        let dir = app_dir
            .join("modules")
            .join(format!("discord_desktop_core-{n}"))
            .join("discord_desktop_core");
        w(&dir.join("core.asar"), b"stub");
        w(
            &dir.join("package.json"),
            br#"{"name":"discord_desktop_core","main":"index.js"}"#,
        );
        let index = dir.join("index.js");
        w(&index, VANILLA_INDEX);
        index
    }

    /// The newest core index.js of an app folder.
    pub fn core_index(&self, app_dir: &Path) -> PathBuf {
        crate::discover::core_index(app_dir).expect("fixture has a core module")
    }

    fn asar_shim(&self, app_dir: &Path, target: &Path, original_name: &str) {
        let res = app_dir.join("resources");
        let original = res.join(original_name);
        if !original.exists() {
            fs::rename(res.join("app.asar"), &original).expect("move original asar");
        }
        let index = format!("require(\"{}\")", js_path(target));
        w(
            &res.join("app.asar"),
            asar::build(&[
                ("index.js", index.as_bytes()),
                (
                    "package.json",
                    b"{\n\t\"name\": \"discord\",\n\t\"main\": \"index.js\"\n}",
                ),
            ]),
        );
    }

    /// The Vencord installer's layout: `_app.asar` + a two-file shim `app.asar`.
    pub fn vencord(&self, app_dir: &Path) {
        let patcher = self
            .roaming()
            .join("Vencord")
            .join("dist")
            .join("patcher.js");
        self.asar_shim(app_dir, &patcher, "_app.asar");
    }

    pub fn equicord(&self, app_dir: &Path) {
        let patcher = self
            .roaming()
            .join("Equicord")
            .join("dist")
            .join("desktop")
            .join("patcher.js");
        self.asar_shim(app_dir, &patcher, "_app.asar");
    }

    /// An asar shim pointing at something nobody recognises.
    pub fn unknown_shim(&self, app_dir: &Path, target: &Path) {
        self.asar_shim(app_dir, target, "_app.asar");
    }

    /// Replugged's layout: `app.orig.asar` + an `app.asar` *folder*.
    pub fn replugged(&self, app_dir: &Path) {
        let res = app_dir.join("resources");
        fs::rename(res.join("app.asar"), res.join("app.orig.asar")).expect("move asar");
        let entry = self.roaming().join("replugged").join("replugged.asar");
        w(
            &res.join("app.asar").join("index.js"),
            format!(
                "require(\"{}\")",
                entry.to_string_lossy().replace('\\', "/")
            ),
        );
        w(
            &res.join("app.asar").join("package.json"),
            br#"{"main":"index.js","name":"discord"}"#,
        );
    }

    /// BetterDiscord's installer rewrites the whole desktop_core index.js.
    pub fn betterdiscord(&self, app_dir: &Path) {
        let asar = self
            .roaming()
            .join("BetterDiscord")
            .join("data")
            .join("betterdiscord.asar");
        w(
            &self.core_index(app_dir),
            format!(
                "require(\"{}\");\nmodule.exports = require(\"./core.asar\");",
                js_path(&asar)
            ),
        );
    }

    /// Adds a foreign require line above the vanilla export.
    pub fn unknown_core_line(&self, app_dir: &Path, target: &str) {
        let index = self.core_index(app_dir);
        let old = fs::read_to_string(&index).expect("read index");
        w(&index, format!("require(\"{target}\");\r\n{old}"));
    }
}

/// A Veil mod bundle (`main.js`, `preload.js`, `renderer.js`, `renderer.css`)
/// in `dir`. Returns the path of `main.js`.
pub fn mod_bundle(dir: &Path) -> PathBuf {
    for f in ["main.js", "preload.js", "renderer.js", "renderer.css"] {
        w(&dir.join(f), format!("// veil {f} (fixture)"));
    }
    dir.join("main.js")
}

/// A full Veil payload folder (what packaging stages and setup extracts).
pub fn veil_bundle(dir: &Path, with_app: bool) -> PathBuf {
    w(&dir.join("veil-engine.exe"), b"engine stub");
    w(&dir.join("veil-cli.exe"), b"cli stub");
    if with_app {
        w(&dir.join("Veil.exe"), b"app stub");
        w(&dir.join("veil-browser-host.exe"), b"browser host stub");
        for f in ["manifest.json", "background.js", "content.js"] {
            w(&dir.join("browser").join(f), b"{}");
        }
    }
    mod_bundle(&dir.join("mod"));
    dir.to_path_buf()
}
