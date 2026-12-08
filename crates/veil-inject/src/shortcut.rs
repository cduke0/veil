//! Start menu shortcuts (`.lnk`) through the shell's IShellLink.

use std::io;
use std::path::{Path, PathBuf};

pub struct Shortcut<'a> {
    pub target: &'a Path,
    pub args: &'a str,
    pub description: &'a str,
    pub working_dir: Option<&'a Path>,
    pub icon: Option<&'a Path>,
}

/// The current user's Start menu `Programs` folder.
pub fn start_menu_programs() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        win::known_programs_folder()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Creates (or replaces) a shortcut at `lnk`.
pub fn create(lnk: &Path, s: &Shortcut<'_>) -> io::Result<()> {
    #[cfg(windows)]
    {
        win::create(lnk, s)
    }
    #[cfg(not(windows))]
    {
        let _ = (lnk, s);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "shortcuts need Windows",
        ))
    }
}

#[cfg(windows)]
mod win {
    use super::*;

    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize, IPersistFile,
    };
    use windows::Win32::UI::Shell::{
        FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
    };
    use windows_core::{HSTRING, Interface};

    fn to_io(e: windows_core::Error) -> io::Error {
        io::Error::other(format!("shell error 0x{:08x}", e.code().0))
    }

    /// Balances CoInitializeEx when (and only when) it succeeded.
    struct Com(bool);
    impl Com {
        fn init() -> Self {
            // SAFETY: plain COM initialisation for this thread.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self(hr.is_ok())
        }
    }
    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: matches the successful CoInitializeEx above.
                unsafe { CoUninitialize() };
            }
        }
    }

    pub fn known_programs_folder() -> Option<PathBuf> {
        // SAFETY: the returned buffer is freed with CoTaskMemFree.
        unsafe {
            let p = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
            s.map(PathBuf::from)
        }
    }

    pub fn create(lnk: &Path, s: &Shortcut<'_>) -> io::Result<()> {
        if let Some(dir) = lnk.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let _com = Com::init();
        // SAFETY: standard IShellLink usage on an initialised COM thread.
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(to_io)?;
            link.SetPath(&HSTRING::from(s.target)).map_err(to_io)?;
            link.SetArguments(&HSTRING::from(s.args)).map_err(to_io)?;
            link.SetDescription(&HSTRING::from(s.description))
                .map_err(to_io)?;
            if let Some(dir) = s.working_dir.or_else(|| s.target.parent()) {
                link.SetWorkingDirectory(&HSTRING::from(dir))
                    .map_err(to_io)?;
            }
            link.SetIconLocation(&HSTRING::from(s.icon.unwrap_or(s.target)), 0)
                .map_err(to_io)?;
            let file: IPersistFile = link.cast().map_err(to_io)?;
            file.Save(&HSTRING::from(lnk), true).map_err(to_io)?;
        }
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn creates_a_shortcut_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("Veil.exe");
        std::fs::write(&target, b"stub").unwrap();
        let lnk = dir.path().join("Start").join("Veil.lnk");
        create(
            &lnk,
            &Shortcut {
                target: &target,
                args: "",
                description: "Veil",
                working_dir: None,
                icon: None,
            },
        )
        .unwrap();
        let bytes = std::fs::read(&lnk).unwrap();
        // Shell link header: size 0x4C and the ShellLink CLSID.
        assert_eq!(&bytes[..4], &[0x4C, 0, 0, 0]);
    }

    #[test]
    fn programs_folder_is_known() {
        assert!(start_menu_programs().is_some());
    }
}
