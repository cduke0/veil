//! Settings files: the config saved to a file the user picks, and read back
//! (`config.export`, `config.importPreview`, `config.import`).
//!
//! ```json
//! {"format": "veil-settings", "formatVersion": 1, "engineVersion": "0.1.0", "config": {...}}
//! ```
//!
//! Never in a file: the PIN or its hash (lock.json), the pause picture
//! (pause-image.png), and what only makes sense on this PC (`onboarded`,
//! `stream.pauseImage`, the config schema `version`). Importing never
//! changes those either.
//!
//! Files from older and newer Veils load: a setting the file doesn't have
//! keeps its current value; one this Veil doesn't know, or can't read, is
//! skipped and named in the preview (a list keeps the entries it can read).
//! `categories` is taken whole, as the file has it (a category it doesn't
//! list goes back to its default). A bare config.json loads too, as format
//! version 0. Everything imported goes through `Config::sanitize`, like
//! every save. Nothing from a file is ever logged or put in an error.

use serde_json::{Map, Value, json};
use veil_core::Config;
use veil_protocol::{ImportChange, ImportPreview, SETTINGS_FILE_MAX_BYTES};

use crate::engine::ENGINE_VERSION;

/// The `format` marker.
pub const FORMAT: &str = "veil-settings";
/// The newest file format this engine writes and reads. Bump it when the
/// meaning of a field changes; new fields need no bump (older Veils skip
/// them).
pub const FORMAT_VERSION: u32 = 1;

/// Config fields that stay as they are on this PC.
const LOCAL_ONLY: &[&str] = &["version", "onboarded"];
/// Section fields that stay as they are on this PC.
const LOCAL_ONLY_FIELDS: &[(&str, &str)] = &[("stream", "pauseImage")];
/// Maps taken whole from the file instead of merged.
const WHOLE_MAPS: &[&str] = &["categories"];
/// Skipped setting names listed in a preview, at most.
const MAX_SKIPPED: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ImportError {
    #[error("That file is too large to be Veil settings (384 KB at most).")]
    TooLarge,
    #[error("That file isn't a Veil settings file.")]
    NotSettings,
}

/// A file read and merged into the current settings, sanitized.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    pub config: Config,
    pub format_version: u32,
    /// Made by a newer Veil.
    pub newer: bool,
    /// Settings that couldn't be used, by name.
    pub skipped: Vec<String>,
}

/// The settings as a file's text (pretty JSON).
pub fn export(config: &Config) -> Result<String, serde_json::Error> {
    let mut value = serde_json::to_value(config)?;
    if let Value::Object(map) = &mut value {
        for key in LOCAL_ONLY {
            map.remove(*key);
        }
        for (section, field) in LOCAL_ONLY_FIELDS {
            if let Some(Value::Object(s)) = map.get_mut(*section) {
                s.remove(*field);
            }
        }
    }
    let doc = json!({
        "format": FORMAT,
        "formatVersion": FORMAT_VERSION,
        "engineVersion": ENGINE_VERSION,
        "config": value,
    });
    let mut text = serde_json::to_string_pretty(&doc)?;
    text.push('\n');
    Ok(text)
}

/// Does `config` with `key` set to `value` still read as a `Config`?
fn fits(config: &Map<String, Value>, key: &str, value: Value) -> bool {
    let mut trial = config.clone();
    trial.insert(key.to_string(), value);
    serde_json::from_value::<Config>(Value::Object(trial)).is_ok()
}

/// Note a skipped setting. Names come from the file: only plain ones are
/// repeated back.
fn skip(skipped: &mut Vec<String>, name: &str) {
    let plain = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.');
    let name = if plain { name } else { "(unnamed)" };
    if skipped.len() < MAX_SKIPPED && !skipped.iter().any(|s| s == name) {
        skipped.push(name.to_string());
    }
}

/// Read a settings file and merge it into `current`.
pub fn import(text: &str, current: &Config) -> Result<Imported, ImportError> {
    if text.len() > SETTINGS_FILE_MAX_BYTES {
        return Err(ImportError::TooLarge);
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Ok(Value::Object(mut root)) = serde_json::from_str::<Value>(text) else {
        return Err(ImportError::NotSettings);
    };
    let Ok(Value::Object(base)) = serde_json::to_value(current) else {
        return Err(ImportError::NotSettings);
    };
    let (format_version, file) = if root.contains_key("format") {
        if root.get("format").and_then(Value::as_str) != Some(FORMAT) {
            return Err(ImportError::NotSettings);
        }
        let version = root
            .get("formatVersion")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v >= 1)
            .ok_or(ImportError::NotSettings)?;
        let Some(Value::Object(config)) = root.remove("config") else {
            return Err(ImportError::NotSettings);
        };
        (version, config)
    } else {
        // A bare config.json: it has to look like one.
        if !root
            .keys()
            .any(|k| base.contains_key(k) && !LOCAL_ONLY.contains(&k.as_str()))
        {
            return Err(ImportError::NotSettings);
        }
        (0, root)
    };

    let mut out = base;
    let mut skipped = Vec::new();
    for (key, value) in file {
        if LOCAL_ONLY.contains(&key.as_str()) {
            continue;
        }
        let Some(cur) = out.get(&key).cloned() else {
            skip(&mut skipped, &key);
            continue;
        };
        let merged = match (cur, value) {
            (Value::Object(cur), Value::Object(new)) => {
                let whole = WHOLE_MAPS.contains(&key.as_str());
                let mut section = if whole { Map::new() } else { cur };
                for (field, v) in new {
                    let name = format!("{key}.{field}");
                    if LOCAL_ONLY_FIELDS.contains(&(key.as_str(), field.as_str())) {
                        continue;
                    }
                    if !whole && !section.contains_key(&field) {
                        skip(&mut skipped, &name);
                        continue;
                    }
                    let mut trial = section.clone();
                    trial.insert(field.clone(), v.clone());
                    if fits(&out, &key, Value::Object(trial)) {
                        section.insert(field, v);
                    } else {
                        skip(&mut skipped, &name);
                    }
                }
                Value::Object(section)
            }
            (Value::Array(_), Value::Array(items)) => {
                if fits(&out, &key, Value::Array(items.clone())) {
                    Value::Array(items)
                } else {
                    // Keep the entries this Veil can read.
                    skip(&mut skipped, &key);
                    Value::Array(
                        items
                            .into_iter()
                            .filter(|item| fits(&out, &key, Value::Array(vec![item.clone()])))
                            .collect(),
                    )
                }
            }
            (_, value) => {
                if !fits(&out, &key, value.clone()) {
                    skip(&mut skipped, &key);
                    continue;
                }
                value
            }
        };
        out.insert(key, merged);
    }
    let mut config: Config =
        serde_json::from_value(Value::Object(out)).map_err(|_| ImportError::NotSettings)?;
    config.version = current.version;
    config.onboarded = current.onboarded;
    config.stream.pause_image = current.stream.pause_image;
    config.sanitize();
    Ok(Imported {
        config,
        format_version,
        newer: format_version > FORMAT_VERSION,
        skipped,
    })
}

fn count(v: &Value) -> Option<u32> {
    v.as_array()
        .map(|a| u32::try_from(a.len()).unwrap_or(u32::MAX))
}

fn change(key: String, before: &Value, after: &Value) -> ImportChange {
    ImportChange {
        key,
        before: count(before),
        after: count(after),
    }
}

/// What importing would change, by setting name (never values).
pub fn preview(current: &Config, imported: &Imported) -> ImportPreview {
    let mut changes = Vec::new();
    if let (Ok(Value::Object(before)), Ok(Value::Object(after))) = (
        serde_json::to_value(current),
        serde_json::to_value(&imported.config),
    ) {
        for (key, b) in &before {
            if LOCAL_ONLY.contains(&key.as_str()) {
                continue;
            }
            let a = after.get(key).unwrap_or(&Value::Null);
            if a == b {
                continue;
            }
            match (b, a) {
                (Value::Object(bs), Value::Object(as_)) if !WHOLE_MAPS.contains(&key.as_str()) => {
                    for (field, bv) in bs {
                        if LOCAL_ONLY_FIELDS.contains(&(key.as_str(), field.as_str())) {
                            continue;
                        }
                        let av = as_.get(field).unwrap_or(&Value::Null);
                        if av != bv {
                            changes.push(change(format!("{key}.{field}"), bv, av));
                        }
                    }
                }
                _ => changes.push(change(key.clone(), b, a)),
            }
        }
    }
    ImportPreview {
        format_version: imported.format_version,
        newer: imported.newer,
        changes,
        skipped: imported.skipped.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_core::Category;
    use veil_core::config::{AppAction, AppRule, HideStyle, Strictness};

    fn sample() -> Config {
        let mut c = Config {
            strictness: Strictness::Paranoid,
            personal_words: vec!["Example Town".into(), "Sample School".into()],
            blocked_sites: vec!["bank.example".into()],
            app_rules: vec![AppRule {
                exe: "vault.exe".into(),
                action: AppAction::AlwaysHide,
            }],
            onboarded: true,
            ..Config::default()
        };
        c.categories.insert(Category::Email, false);
        c.style.kind = HideStyle::Solid;
        c.stream.pause_image = true;
        c.sanitize();
        c
    }

    #[test]
    fn export_round_trips_without_local_only_settings() {
        let config = sample();
        let text = export(&config).unwrap();
        let doc: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(doc["format"], FORMAT);
        assert_eq!(doc["formatVersion"], FORMAT_VERSION);
        assert!(doc["config"].get("onboarded").is_none());
        assert!(doc["config"].get("version").is_none());
        assert!(doc["config"]["stream"].get("pauseImage").is_none());
        let mut keys: Vec<&String> = doc.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["config", "engineVersion", "format", "formatVersion"]);

        let fresh = Config::default();
        let got = import(&text, &fresh).unwrap();
        assert_eq!(got.format_version, 1);
        assert!(!got.newer && got.skipped.is_empty());
        // Everything came across but what belongs to this PC.
        let mut want = config.clone();
        want.onboarded = false;
        want.stream.pause_image = false;
        assert_eq!(got.config, want);
        // Importing its own export changes nothing.
        let same = import(&text, &config).unwrap();
        assert_eq!(same.config, config);
        assert!(preview(&config, &same).changes.is_empty());
    }

    #[test]
    fn preview_names_changes_and_counts_lists_never_values() {
        let current = Config::default();
        let got = import(&export(&sample()).unwrap(), &current).unwrap();
        let p = preview(&current, &got);
        let keys: Vec<&str> = p.changes.iter().map(|c| c.key.as_str()).collect();
        assert!(keys.contains(&"strictness"));
        assert!(keys.contains(&"categories"));
        assert!(keys.contains(&"style.kind"));
        assert!(
            !keys
                .iter()
                .any(|k| k.contains("pauseImage") || *k == "onboarded")
        );
        let words = p.changes.iter().find(|c| c.key == "personalWords").unwrap();
        assert_eq!((words.before, words.after), (Some(0), Some(2)));
        let json = serde_json::to_string(&p).unwrap();
        assert!(!json.contains("Example Town") && !json.contains("bank.example"));
    }

    #[test]
    fn older_files_keep_what_they_lack_and_newer_ones_skip_what_they_add() {
        let mut current = Config {
            hide_private_windows: true,
            ..Config::default()
        };
        current.style.blur_strength = 5;
        // An older file: no hidePrivateWindows, a style without blurStrength.
        let older = r#"{"format":"veil-settings","formatVersion":1,"config":{"strictness":"relaxed","style":{"kind":"pixelate"}}}"#;
        let got = import(older, &current).unwrap();
        assert_eq!(got.config.strictness, Strictness::Relaxed);
        assert_eq!(got.config.style.kind, HideStyle::Pixelate);
        assert_eq!(got.config.style.blur_strength, 5, "kept");
        assert!(got.config.hide_private_windows, "kept");

        // A newer file: a new format version, a new setting, a new section
        // field, a new category, a new app action and a value this Veil
        // can't read.
        let newer = r#"{
            "format": "veil-settings", "formatVersion": 7, "engineVersion": "9.0.0",
            "config": {
                "strictness": "extreme",
                "holograms": true,
                "style": {"kind": "solid", "shimmer": 3},
                "categories": {"email": false, "future_thing": false},
                "appRules": [
                    {"exe": "vault.exe", "action": "always_hide"},
                    {"exe": "other.exe", "action": "teleport"}
                ],
                "personalWords": ["Sample"]
            }
        }"#;
        let got = import(newer, &current).unwrap();
        assert!(got.newer);
        assert_eq!(got.format_version, 7);
        assert_eq!(
            got.config.strictness, current.strictness,
            "unreadable: kept"
        );
        assert_eq!(got.config.style.kind, HideStyle::Solid);
        assert_eq!(got.config.categories.get(&Category::Email), Some(&false));
        assert_eq!(got.config.categories.len(), 1);
        assert_eq!(got.config.app_rules.len(), 1, "the entry it can read");
        assert_eq!(got.config.personal_words, vec!["Sample".to_string()]);
        for name in [
            "strictness",
            "holograms",
            "style.shimmer",
            "categories.future_thing",
            "appRules",
        ] {
            assert!(
                got.skipped.iter().any(|s| s == name),
                "{name} in {:?}",
                got.skipped
            );
        }
    }

    #[test]
    fn a_bare_config_json_loads_as_version_zero() {
        let text = serde_json::to_string(&sample()).unwrap();
        let got = import(&text, &Config::default()).unwrap();
        assert_eq!(got.format_version, 0);
        assert_eq!(got.config.strictness, Strictness::Paranoid);
        assert!(!got.config.onboarded, "local-only even in a bare config");
    }

    #[test]
    fn imports_are_sanitized_like_every_save() {
        let text = r#"{"format":"veil-settings","formatVersion":1,"config":{
            "blockedSites":["https://www.Bank.Example/login","bank.example"],
            "personalWords":["  Spaced  ",""],
            "stream":{"holdbackMs":99999,"pauseImage":true}
        }}"#;
        let got = import(text, &Config::default()).unwrap();
        assert_eq!(got.config.blocked_sites, vec!["bank.example".to_string()]);
        assert_eq!(got.config.personal_words, vec!["Spaced".to_string()]);
        assert_eq!(got.config.stream.holdback_ms, 1000);
        assert!(!got.config.stream.pause_image, "never taken from a file");
    }

    #[test]
    fn what_isnt_a_settings_file_is_refused_without_echoing_it() {
        let current = Config::default();
        for bad in [
            "",
            "not json at all",
            "[1,2,3]",
            "\"a string\"",
            r#"{"hello":"world"}"#,
            r#"{"format":"something-else","formatVersion":1,"config":{}}"#,
            r#"{"format":"veil-settings","config":{}}"#,
            r#"{"format":"veil-settings","formatVersion":0,"config":{}}"#,
            r#"{"format":"veil-settings","formatVersion":1,"config":[]}"#,
            r#"{"onboarded":true}"#,
        ] {
            let e = import(bad, &current).unwrap_err();
            assert_eq!(e, ImportError::NotSettings, "{bad}");
        }
        let huge = format!(
            r#"{{"format":"veil-settings","formatVersion":1,"config":{{"personalWords":["{}"]}}}}"#,
            "x".repeat(SETTINGS_FILE_MAX_BYTES)
        );
        assert_eq!(import(&huge, &current), Err(ImportError::TooLarge));
        let future = r#"{"format":"veil-settings","formatVersion":1,"config":{"futureSetting":1}}"#;
        let got = import(future, &current).unwrap();
        assert_eq!(got.skipped, vec!["futureSetting".to_string()]);
        let odd = r#"{"format":"veil-settings","formatVersion":1,"config":{"has space":1}}"#;
        assert_eq!(
            import(odd, &current).unwrap().skipped,
            vec!["(unnamed)".to_string()]
        );
    }
}
