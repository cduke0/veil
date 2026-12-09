//! The browser extension (docs/browser-extension.md): the native messaging
//! host's manifest Chromium browsers read to start `veil-browser-host.exe`,
//! the per-user registry keys that point each browser at it (only Veil's own
//! extension ids may connect), the browsers on this PC and whether Veil's
//! extension is in each, and asking them to add it from their store.

use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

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
        allowed_origins: STORE_IDS
            .all()
            .iter()
            .map(|id| format!("chrome-extension://{id}/"))
            .collect(),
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

// ---------------------------------------------------------------------------
// Store listings

/// A store browsers add extensions from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Store {
    ChromeWebStore,
    EdgeAddOns,
}

/// Veil's id in each store, once it's listed there: each store gives the
/// extension its own. Until then the extension is added with "Load unpacked"
/// (docs/browser-extension.md, Store listings).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StoreIds {
    pub chrome_web_store: Option<&'static str>,
    pub edge_add_ons: Option<&'static str>,
}

pub const STORE_IDS: StoreIds = StoreIds {
    chrome_web_store: None,
    edge_add_ons: None,
};

impl StoreIds {
    pub fn get(&self, store: Store) -> Option<&'static str> {
        match store {
            Store::ChromeWebStore => self.chrome_web_store,
            Store::EdgeAddOns => self.edge_add_ons,
        }
    }

    /// Listed in any store yet.
    pub fn any(&self) -> bool {
        self.chrome_web_store.is_some() || self.edge_add_ons.is_some()
    }

    /// Every id Veil's extension can have: the unpacked one, then the stores'.
    pub fn all(&self) -> Vec<&'static str> {
        let mut ids = vec![EXTENSION_ID];
        for id in [self.chrome_web_store, self.edge_add_ons]
            .into_iter()
            .flatten()
        {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids
    }
}

impl Store {
    /// Veil's page in the store, with its "Add" button.
    pub fn listing_url(self, ids: &StoreIds) -> Option<String> {
        let id = ids.get(self)?;
        Some(match self {
            Store::ChromeWebStore => format!("https://chromewebstore.google.com/detail/{id}"),
            Store::EdgeAddOns => format!("https://microsoftedge.microsoft.com/addons/detail/{id}"),
        })
    }

    /// Where a browser asked to add a listed extension fetches it.
    fn update_url(self) -> &'static str {
        match self {
            Store::ChromeWebStore => "https://clients2.google.com/service/update2/crx",
            Store::EdgeAddOns => "https://edge.microsoft.com/extensionwebstorebase/v1/crx",
        }
    }
}

// ---------------------------------------------------------------------------
// The browsers on this PC

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Base {
    /// `%LOCALAPPDATA%`
    Local,
    /// `%APPDATA%`
    Roaming,
}

/// `%LOCALAPPDATA%` and `%APPDATA%`, where browsers keep their profiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bases {
    pub local: PathBuf,
    pub roaming: PathBuf,
}

impl Bases {
    /// The current user's.
    pub fn system() -> Self {
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from).unwrap_or_default();
        Self {
            local: var("LOCALAPPDATA"),
            roaming: var("APPDATA"),
        }
    }

    /// The ones an install target lives in (all in its folder for a sandbox).
    pub fn of(target: &Target) -> Self {
        Self {
            local: target.discord_base.clone(),
            roaming: target
                .roaming_dir
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
        }
    }

    fn data_dir(&self, b: &Browser) -> Option<PathBuf> {
        let base = match b.base {
            Base::Local => &self.local,
            Base::Roaming => &self.roaming,
        };
        (!base.as_os_str().is_empty()).then(|| base.join(b.data))
    }
}

/// A Chromium browser Veil's extension runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Browser {
    /// The app's id for it.
    pub id: &'static str,
    /// The engine's: while connected, its health check is `browser.<kind>`.
    pub kind: &'static str,
    pub name: &'static str,
    base: Base,
    /// Its profiles' folder, under `base`.
    data: &'static str,
    /// Its extensions page, for the address bar: browsers don't open their
    /// own pages for other programs.
    pub extensions_page: &'static str,
    /// The store it adds extensions from.
    pub store: Option<Store>,
    /// What Windows' App Paths knows it by, to open its store page in it.
    pub exe: Option<&'static str>,
    /// Under `HKCU`: where other programs ask it to add a store extension.
    external: Option<&'static str>,
}

/// Every browser Veil looks for. Opera and Vivaldi read Chrome's native
/// messaging keys; Opera GX is Opera to the engine.
pub const BROWSERS: [Browser; 7] = [
    Browser {
        id: "chrome",
        kind: "chrome",
        name: "Chrome",
        base: Base::Local,
        data: r"Google\Chrome\User Data",
        extensions_page: "chrome://extensions",
        store: Some(Store::ChromeWebStore),
        exe: Some("chrome.exe"),
        external: Some(r"Software\Google\Chrome\Extensions"),
    },
    Browser {
        id: "edge",
        kind: "edge",
        name: "Edge",
        base: Base::Local,
        data: r"Microsoft\Edge\User Data",
        extensions_page: "edge://extensions",
        store: Some(Store::EdgeAddOns),
        exe: Some("msedge.exe"),
        external: Some(r"Software\Microsoft\Edge\Extensions"),
    },
    Browser {
        id: "brave",
        kind: "brave",
        name: "Brave",
        base: Base::Local,
        data: r"BraveSoftware\Brave-Browser\User Data",
        extensions_page: "brave://extensions",
        store: Some(Store::ChromeWebStore),
        exe: Some("brave.exe"),
        external: Some(r"Software\BraveSoftware\Brave-Browser\Extensions"),
    },
    Browser {
        id: "opera",
        kind: "opera",
        name: "Opera",
        base: Base::Roaming,
        data: r"Opera Software\Opera Stable",
        extensions_page: "opera://extensions",
        store: None,
        exe: None,
        external: None,
    },
    Browser {
        id: "opera_gx",
        kind: "opera",
        name: "Opera GX",
        base: Base::Roaming,
        data: r"Opera Software\Opera GX Stable",
        extensions_page: "opera://extensions",
        store: None,
        exe: None,
        external: None,
    },
    Browser {
        id: "vivaldi",
        kind: "vivaldi",
        name: "Vivaldi",
        base: Base::Local,
        data: r"Vivaldi\User Data",
        extensions_page: "vivaldi://extensions",
        store: Some(Store::ChromeWebStore),
        exe: Some("vivaldi.exe"),
        external: None,
    },
    Browser {
        id: "chromium",
        kind: "chromium",
        name: "Chromium",
        base: Base::Local,
        data: r"Chromium\User Data",
        extensions_page: "chrome://extensions",
        store: None,
        exe: None,
        external: None,
    },
];

/// Veil's extension in a browser. Ordered: the best profile wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionState {
    /// In no profile.
    Missing,
    /// Added, but turned off.
    Off,
    /// Added and on.
    On,
}

/// A browser used on this PC (it has a profiles folder).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub browser: Browser,
    pub extension: ExtensionState,
}

/// The browsers used on this PC and Veil's extension in each. Reads only the
/// profiles' preference files, and from them only the entries for `ids`.
pub fn find_browsers(bases: &Bases, ids: &[&str]) -> Vec<Found> {
    BROWSERS
        .iter()
        .filter_map(|b| {
            let dir = bases.data_dir(b)?;
            dir.is_dir().then(|| Found {
                browser: *b,
                extension: extension_state(&dir, ids),
            })
        })
        .collect()
}

/// Where a browser keeps what extensions each profile has.
const PREFS: [&str; 2] = ["Secure Preferences", "Preferences"];
const MAX_PREFS: u64 = 32 * 1024 * 1024;
const MAX_PROFILES: usize = 64;

/// Veil's extension across a browser's profiles: on in any of them wins.
pub fn extension_state(data_dir: &Path, ids: &[&str]) -> ExtensionState {
    profiles(data_dir)
        .iter()
        .map(|p| profile_state(p, ids))
        .max()
        .unwrap_or(ExtensionState::Missing)
}

/// `Default` and `Profile N`; Opera keeps its profile in the folder itself.
fn profiles(data_dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![data_dir.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(data_dir) {
        out.extend(
            entries
                .flatten()
                .filter(|e| {
                    let name = e.file_name();
                    let name = name.to_string_lossy();
                    (name == "Default" || name.starts_with("Profile "))
                        && e.file_type().is_ok_and(|t| t.is_dir())
                })
                .map(|e| e.path())
                .take(MAX_PROFILES),
        );
    }
    out
}

fn profile_state(profile: &Path, ids: &[&str]) -> ExtensionState {
    let mut best = ExtensionState::Missing;
    for name in PREFS {
        let Ok(raw) = fsx::read_limited(&profile.join(name), MAX_PREFS) else {
            continue;
        };
        // Most files don't mention Veil at all: no need to parse those.
        if !ids.iter().any(|id| contains(&raw, id.as_bytes())) {
            continue;
        }
        let Ok(prefs) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        let settings = &prefs["extensions"]["settings"];
        for id in ids {
            best = best.max(entry_state(&settings[*id]));
        }
    }
    best
}

/// One `extensions.settings.<id>` entry. An added extension says where it's
/// from; one that's turned off says why.
fn entry_state(entry: &Value) -> ExtensionState {
    if entry.get("path").is_none() && entry.get("location").is_none() {
        return ExtensionState::Missing;
    }
    let disabled = match entry.get("disable_reasons") {
        Some(Value::Number(n)) => n.as_u64() != Some(0),
        Some(Value::Array(a)) => !a.is_empty(),
        _ => false,
    };
    match entry.get("state").and_then(Value::as_u64) {
        Some(0) => ExtensionState::Off,
        None | Some(1) if disabled => ExtensionState::Off,
        None | Some(1) => ExtensionState::On,
        // Older browsers' "removed by the user" marker.
        Some(_) => ExtensionState::Missing,
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// Ask each browser in `found` that adds from a store Veil is listed in, and
/// doesn't have Veil yet, to add it: the browser asks its user (at once if
/// it's running, else when it next starts). Returns the browsers asked.
pub fn offer_extension(
    registry: &dyn Registry,
    found: &[Found],
    ids: &StoreIds,
) -> Vec<&'static str> {
    let mut asked = Vec::new();
    for f in found {
        if f.extension != ExtensionState::Missing {
            continue;
        }
        let (Some(store), Some(key)) = (f.browser.store, f.browser.external) else {
            continue;
        };
        let Some(id) = ids.get(store) else {
            continue;
        };
        let key = format!(r"{key}\{id}");
        if registry
            .set_string(&key, "update_url", store.update_url())
            .is_ok()
        {
            asked.push(f.browser.name);
        }
    }
    asked
}

/// Take those requests back (uninstall): a browser removes an extension it
/// was asked to add once the request is gone.
pub fn withdraw_offer(registry: &dyn Registry, ids: &StoreIds) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut done: Vec<String> = Vec::new();
    for b in &BROWSERS {
        let (Some(store), Some(key)) = (b.store, b.external) else {
            continue;
        };
        let Some(id) = ids.get(store) else {
            continue;
        };
        let key = format!(r"{key}\{id}");
        if done.contains(&key) {
            continue;
        }
        if let Err(e) = registry.delete_key(&key) {
            warnings.push(format!(
                "Couldn't remove Veil's {} extension request: {e}",
                b.name
            ));
        }
        done.push(key);
    }
    warnings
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

    const STORE: &str = "storeidstoreidstoreidstoreidstor";

    fn prefs(dir: &Path, file: &str, settings: serde_json::Value) {
        std::fs::create_dir_all(dir).unwrap();
        let v = serde_json::json!({ "extensions": { "settings": settings }, "other": "x" });
        std::fs::write(dir.join(file), serde_json::to_vec(&v).unwrap()).unwrap();
    }

    fn unpacked(state: Option<u64>, reasons: serde_json::Value) -> serde_json::Value {
        let mut e = serde_json::json!({ "path": r"C:\Veil\app\browser", "location": 4 });
        if let Some(s) = state {
            e["state"] = s.into();
        }
        if !reasons.is_null() {
            e["disable_reasons"] = reasons;
        }
        e
    }

    #[test]
    fn reads_the_extension_from_each_profile() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let ids = [EXTENSION_ID];
        assert_eq!(extension_state(data, &ids), ExtensionState::Missing);

        // Another extension only.
        prefs(
            &data.join("Default"),
            "Secure Preferences",
            serde_json::json!({ "abc": unpacked(Some(1), serde_json::Value::Null) }),
        );
        assert_eq!(extension_state(data, &ids), ExtensionState::Missing);

        // Turned off in one profile (newer browsers list reasons, older ones a state).
        prefs(
            &data.join("Profile 2"),
            "Secure Preferences",
            serde_json::json!({ EXTENSION_ID: unpacked(None, serde_json::json!([1])) }),
        );
        assert_eq!(extension_state(data, &ids), ExtensionState::Off);
        for e in [
            unpacked(Some(0), serde_json::Value::Null),
            unpacked(None, serde_json::json!(1)),
        ] {
            prefs(
                &data.join("Profile 2"),
                "Secure Preferences",
                serde_json::json!({ EXTENSION_ID: e }),
            );
            assert_eq!(extension_state(data, &ids), ExtensionState::Off);
        }

        // On in another: on wins. `Preferences` counts too.
        prefs(
            &data.join("Profile 7"),
            "Preferences",
            serde_json::json!({ EXTENSION_ID: unpacked(None, serde_json::json!([])) }),
        );
        assert_eq!(extension_state(data, &ids), ExtensionState::On);
    }

    #[test]
    fn entries_that_are_not_an_added_extension_dont_count() {
        let ids = [EXTENSION_ID];
        for (settings, raw) in [
            // Only a leftover setting, no path or location.
            (
                serde_json::json!({ EXTENSION_ID: { "ack_external": true } }),
                None,
            ),
            // The old "removed by the user" state.
            (
                serde_json::json!({ EXTENSION_ID: unpacked(Some(2), serde_json::Value::Null) }),
                None,
            ),
            // Not JSON (mentions the id, so it's parsed).
            (
                serde_json::Value::Null,
                Some(format!("{{\"{EXTENSION_ID}\": ")),
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let profile = dir.path().join("Default");
            match raw {
                Some(raw) => {
                    std::fs::create_dir_all(&profile).unwrap();
                    std::fs::write(profile.join("Secure Preferences"), raw).unwrap();
                }
                None => prefs(&profile, "Secure Preferences", settings),
            }
            assert_eq!(extension_state(dir.path(), &ids), ExtensionState::Missing);
        }
        // Folders that aren't profiles are left alone.
        let dir = tempfile::tempdir().unwrap();
        prefs(
            &dir.path().join("System Profile"),
            "Preferences",
            serde_json::json!({ EXTENSION_ID: unpacked(Some(1), serde_json::Value::Null) }),
        );
        assert_eq!(extension_state(dir.path(), &ids), ExtensionState::Missing);
    }

    #[test]
    fn finds_the_browsers_used_here() {
        let dir = tempfile::tempdir().unwrap();
        let target = Target::sandbox(dir.path());
        let bases = Bases::of(&target);
        assert!(find_browsers(&bases, &[EXTENSION_ID]).is_empty());

        // Chrome with Veil added; Opera GX keeps its profile in its own folder.
        prefs(
            &bases.local.join(r"Google\Chrome\User Data\Default"),
            "Secure Preferences",
            serde_json::json!({ EXTENSION_ID: unpacked(Some(1), serde_json::Value::Null) }),
        );
        std::fs::create_dir_all(bases.roaming.join(r"Opera Software\Opera GX Stable")).unwrap();
        let found = find_browsers(&bases, &[EXTENSION_ID]);
        let names: Vec<_> = found
            .iter()
            .map(|f| (f.browser.name, f.extension))
            .collect();
        assert_eq!(
            names,
            [
                ("Chrome", ExtensionState::On),
                ("Opera GX", ExtensionState::Missing)
            ]
        );
        assert_eq!(found[1].browser.kind, "opera");

        // A store id counts as Veil too.
        prefs(
            &bases.roaming.join(r"Opera Software\Opera GX Stable"),
            "Preferences",
            serde_json::json!({ STORE: unpacked(None, serde_json::Value::Null) }),
        );
        let found = find_browsers(&bases, &[EXTENSION_ID, STORE]);
        assert_eq!(found[1].extension, ExtensionState::On);

        // No %APPDATA%: nothing is looked for under the working folder.
        let none = Bases {
            local: PathBuf::new(),
            roaming: PathBuf::new(),
        };
        assert!(find_browsers(&none, &[EXTENSION_ID]).is_empty());
    }

    #[test]
    fn store_ids_and_listings() {
        assert_eq!(STORE_IDS.all(), [EXTENSION_ID]);
        assert!(!STORE_IDS.any());
        assert_eq!(Store::ChromeWebStore.listing_url(&STORE_IDS), None);

        let ids = StoreIds {
            chrome_web_store: Some(STORE),
            edge_add_ons: Some(STORE),
        };
        assert!(ids.any());
        assert_eq!(ids.all(), [EXTENSION_ID, STORE]);
        assert_eq!(
            Store::ChromeWebStore.listing_url(&ids).unwrap(),
            format!("https://chromewebstore.google.com/detail/{STORE}")
        );
        assert_eq!(
            Store::EdgeAddOns.listing_url(&ids).unwrap(),
            format!("https://microsoftedge.microsoft.com/addons/detail/{STORE}")
        );
    }

    #[test]
    fn asks_browsers_without_veil_to_add_it_from_their_store() {
        let reg = MemoryRegistry::default();
        let found = |name: &str, extension| Found {
            browser: *BROWSERS.iter().find(|b| b.name == name).unwrap(),
            extension,
        };
        let here = [
            found("Chrome", ExtensionState::Missing),
            found("Edge", ExtensionState::Missing),
            found("Brave", ExtensionState::On),
            found("Opera", ExtensionState::Missing),
        ];
        // Not listed anywhere yet: nothing to ask.
        assert!(offer_extension(&reg, &here, &STORE_IDS).is_empty());
        assert!(reg.key_names().is_empty());

        let ids = StoreIds {
            chrome_web_store: Some(STORE),
            edge_add_ons: None,
        };
        // Brave has Veil, Edge's store doesn't list it, Opera has no store.
        assert_eq!(offer_extension(&reg, &here, &ids), ["Chrome"]);
        let key = format!(r"Software\Google\Chrome\Extensions\{STORE}");
        assert_eq!(
            reg.get_string(&key, "update_url").as_deref(),
            Some("https://clients2.google.com/service/update2/crx")
        );
        assert_eq!(reg.key_names().len(), 1);

        assert!(withdraw_offer(&reg, &ids).is_empty());
        assert!(!reg.key_exists(&key));
    }
}
