//! The few per-user registry entries Veil writes (launch at login and the
//! Apps & features entry), behind a trait so tests never touch the real
//! registry. Keys are paths relative to the root (`HKCU` for real installs).

use std::collections::BTreeMap;
use std::io;
use std::sync::Mutex;

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const STARTUP_APPROVED_RUN_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Veil";
/// The value name under `Run` for the engine's background mode.
pub const RUN_VALUE: &str = "VeilEngine";
/// The value name under `Run` the Veil app writes for its own launch at login
/// (`Veil.exe --tray`). Uninstall removes it too.
pub const APP_RUN_VALUE: &str = "Veil";
/// The app's notification identity (AppUserModelID; same as the Tauri
/// identifier). Unpackaged apps need it registered here before Windows shows
/// their notifications. Veil only sends one: the practice-mode test
/// notification. Uninstall removes the key.
pub const NOTIFY_AUMID: &str = "app.veil.desktop";
pub const NOTIFY_KEY: &str = r"Software\Classes\AppUserModelId\app.veil.desktop";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegValue {
    String(String),
    Dword(u32),
}

pub trait Registry: Send + Sync {
    fn set(&self, key: &str, name: &str, value: RegValue) -> io::Result<()>;
    fn get(&self, key: &str, name: &str) -> Option<RegValue>;
    /// Deletes a value; a missing value or key is fine.
    fn delete_value(&self, key: &str, name: &str) -> io::Result<()>;
    /// Deletes a key and everything under it; a missing key is fine.
    fn delete_key(&self, key: &str) -> io::Result<()>;
    fn key_exists(&self, key: &str) -> bool;

    fn set_string(&self, key: &str, name: &str, value: &str) -> io::Result<()> {
        self.set(key, name, RegValue::String(value.to_string()))
    }
    fn set_dword(&self, key: &str, name: &str, value: u32) -> io::Result<()> {
        self.set(key, name, RegValue::Dword(value))
    }
    fn get_string(&self, key: &str, name: &str) -> Option<String> {
        match self.get(key, name)? {
            RegValue::String(s) => Some(s),
            RegValue::Dword(_) => None,
        }
    }
    fn get_dword(&self, key: &str, name: &str) -> Option<u32> {
        match self.get(key, name)? {
            RegValue::Dword(d) => Some(d),
            RegValue::String(_) => None,
        }
    }
}

/// An in-memory registry, for tests and dry runs. Case-insensitive like the real one.
#[derive(Debug, Default)]
pub struct MemoryRegistry {
    keys: Mutex<BTreeMap<String, BTreeMap<String, RegValue>>>,
}

impl MemoryRegistry {
    fn keys(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, BTreeMap<String, RegValue>>> {
        self.keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Every key currently present (lowercase), for assertions.
    pub fn key_names(&self) -> Vec<String> {
        self.keys().keys().cloned().collect()
    }
}

fn norm_key(k: &str) -> String {
    k.trim_matches('\\').to_lowercase()
}

impl Registry for MemoryRegistry {
    fn set(&self, key: &str, name: &str, value: RegValue) -> io::Result<()> {
        self.keys()
            .entry(norm_key(key))
            .or_default()
            .insert(name.to_lowercase(), value);
        Ok(())
    }
    fn get(&self, key: &str, name: &str) -> Option<RegValue> {
        self.keys()
            .get(&norm_key(key))?
            .get(&name.to_lowercase())
            .cloned()
    }
    fn delete_value(&self, key: &str, name: &str) -> io::Result<()> {
        if let Some(k) = self.keys().get_mut(&norm_key(key)) {
            k.remove(&name.to_lowercase());
        }
        Ok(())
    }
    fn delete_key(&self, key: &str) -> io::Result<()> {
        let k = norm_key(key);
        let prefix = format!("{k}\\");
        self.keys()
            .retain(|name, _| name != &k && !name.starts_with(&prefix));
        Ok(())
    }
    fn key_exists(&self, key: &str) -> bool {
        let k = norm_key(key);
        let prefix = format!("{k}\\");
        self.keys()
            .keys()
            .any(|name| name == &k || name.starts_with(&prefix))
    }
}

#[cfg(windows)]
pub use win::WinRegistry;

#[cfg(windows)]
mod win {
    use super::*;
    use std::path::Path;

    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, WIN32_ERROR};
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_ALL_ACCESS, KEY_READ, REG_DWORD, REG_OPTION_NON_VOLATILE,
        REG_SZ, REG_VALUE_TYPE, RRF_NOEXPAND, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ,
        RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegGetValueW,
        RegLoadAppKeyW, RegOpenKeyExW, RegSetValueExW,
    };
    use windows_core::{HSTRING, PCWSTR};

    /// The real registry: `HKCU`, or a private application hive file
    /// (`RegLoadAppKey`) that is invisible to the rest of the system. Tests
    /// and sandboxed runs use the hive.
    #[derive(Debug)]
    pub struct WinRegistry {
        root: isize,
        owned: bool,
    }

    // SAFETY: registry handles may be used from any thread.
    unsafe impl Send for WinRegistry {}
    // SAFETY: the registry API is thread-safe for a shared key handle.
    unsafe impl Sync for WinRegistry {}

    fn check(e: WIN32_ERROR) -> io::Result<()> {
        if e.0 == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(e.0 as i32))
        }
    }

    fn missing(e: WIN32_ERROR) -> bool {
        e == ERROR_FILE_NOT_FOUND || e == ERROR_PATH_NOT_FOUND
    }

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: we own this key handle.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    impl WinRegistry {
        /// `HKEY_CURRENT_USER`.
        pub fn current_user() -> Self {
            Self {
                root: HKEY_CURRENT_USER.0 as isize,
                owned: false,
            }
        }

        /// A private hive stored in `file` (created if missing). Nothing written
        /// through it reaches the user's real registry.
        pub fn app_hive(file: &Path) -> io::Result<Self> {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let mut key = HKEY::default();
            // SAFETY: valid path string and out-pointer.
            let e = unsafe {
                RegLoadAppKeyW(&HSTRING::from(file), &mut key, KEY_ALL_ACCESS.0, 0, None)
            };
            check(e)?;
            Ok(Self {
                root: key.0 as isize,
                owned: true,
            })
        }

        fn root(&self) -> HKEY {
            HKEY(self.root as *mut core::ffi::c_void)
        }

        fn create(&self, key: &str) -> io::Result<Key> {
            let mut out = HKEY::default();
            // SAFETY: valid root, key string and out-pointer.
            let e = unsafe {
                RegCreateKeyExW(
                    self.root(),
                    &HSTRING::from(key),
                    None,
                    PCWSTR::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_ALL_ACCESS,
                    None,
                    &mut out,
                    None,
                )
            };
            check(e)?;
            Ok(Key(out))
        }

        fn open(
            &self,
            key: &str,
            access: windows::Win32::System::Registry::REG_SAM_FLAGS,
        ) -> Option<Key> {
            let mut out = HKEY::default();
            // SAFETY: valid root, key string and out-pointer.
            let e =
                unsafe { RegOpenKeyExW(self.root(), &HSTRING::from(key), None, access, &mut out) };
            (e.0 == 0).then_some(Key(out))
        }
    }

    impl Drop for WinRegistry {
        fn drop(&mut self) {
            if self.owned {
                // SAFETY: we own the hive root handle; closing it unloads the hive.
                unsafe {
                    let _ = RegCloseKey(self.root());
                }
            }
        }
    }

    impl Registry for WinRegistry {
        fn set(&self, key: &str, name: &str, value: RegValue) -> io::Result<()> {
            let k = self.create(key)?;
            let (ty, data): (REG_VALUE_TYPE, Vec<u8>) = match value {
                RegValue::String(s) => (
                    REG_SZ,
                    s.encode_utf16()
                        .chain(std::iter::once(0))
                        .flat_map(u16::to_le_bytes)
                        .collect(),
                ),
                RegValue::Dword(d) => (REG_DWORD, d.to_le_bytes().to_vec()),
            };
            // SAFETY: valid key handle and data slice.
            check(unsafe { RegSetValueExW(k.0, &HSTRING::from(name), None, ty, Some(&data)) })
        }

        fn get(&self, key: &str, name: &str) -> Option<RegValue> {
            let k = self.open(key, KEY_READ)?;
            let name = HSTRING::from(name);
            let mut ty = REG_VALUE_TYPE::default();
            let mut size = 0u32;
            // SAFETY: size query with null buffer.
            let e = unsafe {
                RegGetValueW(
                    k.0,
                    PCWSTR::null(),
                    &name,
                    RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_RT_REG_DWORD | RRF_NOEXPAND,
                    Some(&mut ty),
                    None,
                    Some(&mut size),
                )
            };
            if e.0 != 0 {
                return None;
            }
            let mut buf = vec![0u8; size as usize + 2];
            let mut size = buf.len() as u32;
            // SAFETY: buffer is `size` bytes long.
            let e = unsafe {
                RegGetValueW(
                    k.0,
                    PCWSTR::null(),
                    &name,
                    RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_RT_REG_DWORD | RRF_NOEXPAND,
                    Some(&mut ty),
                    Some(buf.as_mut_ptr().cast()),
                    Some(&mut size),
                )
            };
            if e.0 != 0 {
                return None;
            }
            buf.truncate(size as usize);
            if ty == REG_DWORD {
                let b: [u8; 4] = buf.get(..4)?.try_into().ok()?;
                return Some(RegValue::Dword(u32::from_le_bytes(b)));
            }
            let units: Vec<u16> = buf
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_le_bytes(c))
                .take_while(|&u| u != 0)
                .collect();
            Some(RegValue::String(String::from_utf16_lossy(&units)))
        }

        fn delete_value(&self, key: &str, name: &str) -> io::Result<()> {
            let Some(k) = self.open(key, KEY_ALL_ACCESS) else {
                return Ok(());
            };
            // SAFETY: valid key handle and name.
            let e = unsafe { RegDeleteValueW(k.0, &HSTRING::from(name)) };
            if missing(e) { Ok(()) } else { check(e) }
        }

        fn delete_key(&self, key: &str) -> io::Result<()> {
            // SAFETY: valid root and key string.
            let e = unsafe { RegDeleteTreeW(self.root(), &HSTRING::from(key)) };
            if missing(e) {
                return Ok(());
            }
            check(e)?;
            // RegDeleteTreeW leaves the (now empty) key itself when given a subkey
            // path on some versions; delete it explicitly.
            let e = unsafe {
                windows::Win32::System::Registry::RegDeleteKeyW(self.root(), &HSTRING::from(key))
            };
            if missing(e) { Ok(()) } else { check(e) }
        }

        fn key_exists(&self, key: &str) -> bool {
            self.open(key, KEY_READ).is_some()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exercise(r: &dyn Registry) {
        let k = r"Software\VeilTest\Uninstall\Veil";
        assert!(!r.key_exists(k));
        r.set_string(k, "DisplayName", "Veil").unwrap();
        r.set_dword(k, "NoModify", 1).unwrap();
        assert!(r.key_exists(k));
        assert!(r.key_exists(r"Software\VeilTest"));
        assert_eq!(r.get_string(k, "displayname").as_deref(), Some("Veil"));
        assert_eq!(r.get_dword(k, "NoModify"), Some(1));
        assert_eq!(r.get_string(k, "NoModify"), None);
        assert_eq!(r.get(k, "Missing"), None);
        r.set_string(k, "DisplayName", "Veil \u{e9}").unwrap();
        assert_eq!(
            r.get_string(k, "DisplayName").as_deref(),
            Some("Veil \u{e9}")
        );
        r.delete_value(k, "NoModify").unwrap();
        r.delete_value(k, "NoModify").unwrap();
        r.delete_value(r"Software\Nope", "x").unwrap();
        assert_eq!(r.get_dword(k, "NoModify"), None);
        r.delete_key(r"Software\VeilTest\Uninstall").unwrap();
        assert!(!r.key_exists(k));
        r.delete_key(r"Software\VeilTest\Uninstall").unwrap();
    }

    #[test]
    fn memory_registry() {
        exercise(&MemoryRegistry::default());
    }

    /// The real Win32 code path, against a private hive file in a temp folder.
    #[cfg(windows)]
    #[test]
    fn win_registry_in_private_hive() {
        let dir = tempfile::tempdir().unwrap();
        let hive = dir.path().join("test.hive");
        {
            let r = WinRegistry::app_hive(&hive).unwrap();
            exercise(&r);
            r.set_string(RUN_KEY, RUN_VALUE, "x").unwrap();
        }
        // Persisted in the file and readable again.
        let r = WinRegistry::app_hive(&hive).unwrap();
        assert_eq!(r.get_string(RUN_KEY, RUN_VALUE).as_deref(), Some("x"));
    }
}
