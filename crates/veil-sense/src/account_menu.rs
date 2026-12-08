//! Browser profile menus: the popups that show who is signed in (Chrome's
//! profile menu, Edge's profile flyout, Firefox's account panel), covered as
//! `browser_account`.
//!
//! They're told apart by what UI Automation says about their structure, not
//! by any text: Chromium names each views element after its class
//! (`ProfileMenuViewBase`, `EdgeProfileFlyoutView`), and Firefox exposes DOM
//! ids as AutomationId. Pure logic; `win/uia.rs` walks the popups.

/// Chromium views classes of profile menus. Checked live with throwaway
/// profiles: Chrome (`ProfileMenuViewBase`, a few levels under the bubble)
/// and Edge (`EdgeProfileFlyoutView`, `EdgeProfileCardView`).
const MENU_CLASSES: &[&str] = &[
    "ProfileMenuViewBase",
    "ProfileMenuView",
    "IncognitoMenuView",
    "ProfilePickerView",
    "EdgeProfileFlyoutView",
    "EdgeProfileCardView",
    "EdgeProfileMenuView",
];

/// Firefox: the accounts panel (whole popup) and the account row at the top
/// of the main menu (that row only). Not verified live (a fresh Firefox
/// profile opens a first-run dialog that hides the browser from UIA).
const GECKO_PANEL_IDS: &[&str] = &["PanelUI-fxa", "fxa-menu"];
const GECKO_ROW_ID_PREFIXES: &[&str] = &["appMenu-fxa"];

/// What one element says about the popup it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountMarker {
    /// The popup is a profile menu: cover all of it.
    WholePopup,
    /// This element shows the account: cover the element.
    Element,
}

/// Does this element (class name, AutomationId) mark a profile menu?
pub fn account_marker(class: &str, automation_id: &str) -> Option<AccountMarker> {
    if MENU_CLASSES.contains(&class) || GECKO_PANEL_IDS.contains(&automation_id) {
        return Some(AccountMarker::WholePopup);
    }
    if GECKO_ROW_ID_PREFIXES
        .iter()
        .any(|p| automation_id.starts_with(p))
    {
        return Some(AccountMarker::Element);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers() {
        assert_eq!(
            account_marker("ProfileMenuViewBase", ""),
            Some(AccountMarker::WholePopup)
        );
        assert_eq!(
            account_marker("EdgeProfileFlyoutView", ""),
            Some(AccountMarker::WholePopup)
        );
        assert_eq!(
            account_marker("", "PanelUI-fxa"),
            Some(AccountMarker::WholePopup)
        );
        assert_eq!(
            account_marker("toolbarbutton", "appMenu-fxa-label2"),
            Some(AccountMarker::Element)
        );
        for (class, id) in [
            ("BubbleFrameView", ""),
            ("MenuItemView", ""),
            ("EdgeProfileFlyoutButton", ""),
            ("", "appMenu-new-tab-button2"),
            ("RootView", ""),
        ] {
            assert_eq!(account_marker(class, id), None, "{class} {id}");
        }
    }
}
