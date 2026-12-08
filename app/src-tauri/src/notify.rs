//! The practice-mode test notification: a real Windows notification with fake
//! text. A notification drawn inside a web page is just page content, so the
//! practice sheet can't show the real thing; this one goes through the shell
//! like any app's, which is what Veil hides.
//!
//! Unpackaged apps need their AppUserModelID registered under
//! `HKCU\Software\Classes\AppUserModelId` before Windows shows their
//! notifications. Uninstall removes that key (veil-inject).

use veil_inject::registry::{NOTIFY_AUMID, NOTIFY_KEY, Registry, WinRegistry};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::{DateTime, IReference, PropertyValue};
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows_core::{HSTRING, Interface};

/// Fake content only. The attribution line says where it came from.
const TOAST_XML: &str = r#"<toast duration="short">
  <visual>
    <binding template="ToastGeneric">
      <text>Mum · new message</text>
      <text>Don't forget dinner at 6, love you!</text>
      <text placement="attribution">Veil practice notification</text>
    </binding>
  </visual>
  <audio silent="true"/>
</toast>"#;

/// Drop the notification from the notification centre after this long.
const KEEP_SECS: u64 = 60;

/// Register Veil's notification identity (idempotent).
fn register() -> Result<(), String> {
    let reg = WinRegistry::current_user();
    reg.set_string(NOTIFY_KEY, "DisplayName", "Veil")
        .map_err(|e| format!("registry: {e}"))?;
    if let Some(icon) = icon_path() {
        let _ = reg.set_string(NOTIFY_KEY, "IconUri", &icon);
    }
    Ok(())
}

/// `veil.ico`/`icon.png` next to Veil.exe, if one is there.
fn icon_path() -> Option<String> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    ["icon.png", "veil.png"]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

/// Show the test notification. Errors are plain English for the UI.
pub fn send_test() -> Result<(), String> {
    // SAFETY: initializing the Windows Runtime on this worker thread; an
    // already-initialized thread just returns an error code we ignore.
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    register()?;
    let show = || -> windows_core::Result<()> {
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from(TOAST_XML))?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        let at = std::time::SystemTime::now() + std::time::Duration::from_secs(KEEP_SECS);
        let at = DateTime::try_from(at).unwrap_or_else(|_| DateTime::now());
        let expires = PropertyValue::CreateDateTime(at)?;
        toast.SetExpirationTime(&expires.cast::<IReference<DateTime>>()?)?;
        toast.SetTag(&HSTRING::from("practice"))?;
        toast.SetGroup(&HSTRING::from("veil"))?;
        let notifier =
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(NOTIFY_AUMID))?;
        notifier.Show(&toast)
    };
    show().map_err(|e| {
        tracing::warn!(code = e.code().0, "test notification failed");
        "Windows didn't show the test notification.".to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_xml_parses_and_is_fake() {
        let xml = XmlDocument::new().unwrap();
        xml.LoadXml(&HSTRING::from(TOAST_XML)).unwrap();
        assert!(TOAST_XML.contains("practice"));
    }
}
