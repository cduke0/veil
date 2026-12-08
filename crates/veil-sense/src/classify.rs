//! Window classification from plain attributes (class, exe, styles, geometry).
//!
//! Pure logic: the window tracker gathers the attributes with Win32 calls and
//! hands them here, so every rule is unit-tested with synthetic windows.
//!
//! Kinds:
//! - **Toast**: Windows notification popups (the shell's own, on Windows 10
//!   and 11, plus the Notification Center / Action Center panels) and
//!   third-party toast-like popups (small, topmost, non-activating, parked in
//!   a work-area corner).
//! - **AutofillPopup**: browser autofill / saved-credential dropdowns:
//!   a browser popup window anchored to the focused text field of the same
//!   process.
//! - **Popup**: menus, tooltips, dropdowns and other owned caption-less popups.
//! - **Normal**: everything else.

use veil_core::Rect;
use veil_core::scene::WindowKind;

// Win32 style bits (kept here so this module stays platform independent).
pub const WS_POPUP: u32 = 0x8000_0000;
pub const WS_CHILD: u32 = 0x4000_0000;
pub const WS_CAPTION: u32 = 0x00C0_0000;
pub const WS_EX_TOPMOST: u32 = 0x0000_0008;
pub const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
pub const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
pub const WS_EX_APPWINDOW: u32 = 0x0004_0000;
pub const WS_EX_LAYERED: u32 = 0x0008_0000;
pub const WS_EX_LAYOUTRTL: u32 = 0x0040_0000;
pub const WS_EX_NOACTIVATE: u32 = 0x0800_0000;

/// Confidence for a toast recognised from the shell's notification host.
pub const TOAST_SHELL_CONFIDENCE: f32 = 0.95;
/// Confidence for the shell host recognised by geometry only.
pub const TOAST_SHELL_GEOMETRY_CONFIDENCE: f32 = 0.85;
/// Confidence for a third-party toast-like popup.
pub const TOAST_HEURISTIC_CONFIDENCE: f32 = 0.7;
/// Confidence for an autofill dropdown anchored to the focused field.
pub const AUTOFILL_CONFIDENCE: f32 = 0.9;

/// Everything the classifier needs to know about one top-level window.
/// `title` is only compared against known shell titles; it is never logged.
#[derive(Clone, Copy)]
pub struct WindowAttrs<'a> {
    pub pid: u32,
    pub class: &'a str,
    /// Lowercase executable file name.
    pub exe: &'a str,
    pub title: &'a str,
    pub style: u32,
    pub ex_style: u32,
    /// Has an owner window (GW_OWNER).
    pub owned: bool,
    /// Visible bounds, desktop physical pixels.
    pub rect: Rect,
    /// Work area of the monitor the window is on.
    pub work_area: Rect,
    /// Monitor DPI / 96.
    pub dpi_scale: f32,
    pub foreground: bool,
}

/// The text field that has keyboard focus (from UI Automation).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusedField {
    pub pid: u32,
    pub rect: Rect,
    /// The browser's own address bar (its dropdown is history, not autofill).
    pub is_address_bar: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Classification {
    pub kind: WindowKind,
    /// How sure we are about Toast / AutofillPopup kinds (1.0 otherwise).
    pub confidence: f32,
}

impl Classification {
    fn new(kind: WindowKind, confidence: f32) -> Self {
        Self { kind, confidence }
    }
}

/// Shell processes that host Windows notification toasts and the
/// notification panels (Windows 10: ShellExperienceHost; Windows 11 24H2+
/// moved some flyouts to ShellHost).
const SHELL_HOSTS: &[&str] = &["shellexperiencehost.exe", "shellhost.exe"];

/// The window class the shell uses for toasts and notification panels.
const CORE_WINDOW: &str = "Windows.UI.Core.CoreWindow";

/// Localized titles of the shell's toast window ("New notification").
/// Only an extra hint: geometry decides when the title is unknown.
const TOAST_TITLES: &[&str] = &[
    "new notification",
    "neue benachrichtigung",
    "nouvelle notification",
    "nueva notificación",
    "nuova notifica",
    "nova notificação",
    "nieuwe melding",
    "ny avisering",
    "ny meddelelse",
    "nytt varsel",
    "uusi ilmoitus",
    "nowe powiadomienie",
    "nové oznámení",
    "új értesítés",
    "yeni bildirim",
    "новое уведомление",
    "нове сповіщення",
    "νέα ειδοποίηση",
    "新しい通知",
    "新通知",
    "새 알림",
];

/// Classes that are never toasts or autofill, whatever their geometry.
const SYSTEM_CLASSES: &[&str] = &[
    "#32768", // menu
    "#32770", // dialog
    "tooltips_class32",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "Progman",
    "WorkerW",
    "SysShadow",
    "IME",
    "MSCTFIME UI",
    "ForegroundStaging",
    "MultitaskingViewFrame",
    "TaskListThumbnailWnd",
    "Windows.UI.Input.InputSite.WindowClass",
];

/// Processes whose small topmost popups are shell chrome, not notifications.
const NOT_TOAST_EXES: &[&str] = &[
    "explorer.exe",
    "textinputhost.exe",
    "searchhost.exe",
    "searchapp.exe",
    "startmenuexperiencehost.exe",
    "lockapp.exe",
    "dwm.exe",
];

/// Popup window classes browsers use for autofill / credential dropdowns
/// (Chromium views widgets, Firefox XUL panels, the Win32 auto-suggest list).
const BROWSER_POPUP_CLASSES: &[&str] = &[
    "Chrome_WidgetWin_1",
    "Chrome_WidgetWin_2",
    "MozillaDropShadowWindowClass",
    "MozillaWindowClass",
    "Auto-Suggest Dropdown",
];

/// Menu-like system popup classes.
const POPUP_CLASSES: &[&str] = &[
    "#32768",
    "tooltips_class32",
    "SysShadow",
    "Xaml_WindowedPopupClass",
    "DropDown",
    "ComboLBox",
];

pub fn classify_window(a: &WindowAttrs<'_>, focus: Option<&FocusedField>) -> Classification {
    if let Some(conf) = shell_toast_confidence(a) {
        return Classification::new(WindowKind::Toast, conf);
    }
    if is_autofill_popup(a, focus) {
        return Classification::new(WindowKind::AutofillPopup, AUTOFILL_CONFIDENCE);
    }
    if looks_like_third_party_toast(a) {
        return Classification::new(WindowKind::Toast, TOAST_HEURISTIC_CONFIDENCE);
    }
    if is_generic_popup(a) {
        return Classification::new(WindowKind::Popup, 1.0);
    }
    Classification::new(WindowKind::Normal, 1.0)
}

/// The shell's own toast and notification panels.
fn shell_toast_confidence(a: &WindowAttrs<'_>) -> Option<f32> {
    if a.class != CORE_WINDOW {
        return None;
    }
    let title = a.title.trim().to_lowercase();
    let title_known = TOAST_TITLES.iter().any(|t| *t == title);
    if title_known {
        // Any process can host a CoreWindow; a known toast title is enough.
        return Some(TOAST_SHELL_CONFIDENCE);
    }
    if !SHELL_HOSTS.contains(&a.exe) {
        return None;
    }
    // Unknown (localized) title: toasts and the notification panels hug the
    // tray side of the work area. Toasts sit on its bottom edge; Action
    // Center / Notification Center run most of its height.
    let tol_x = px(24.0, a.dpi_scale);
    let tol_y = px(48.0, a.dpi_scale);
    let rtl = a.ex_style & WS_EX_LAYOUTRTL != 0;
    let anchored_side = if rtl {
        (a.rect.x - a.work_area.x).abs() <= tol_x
    } else {
        (a.work_area.right() - a.rect.right()).abs() <= tol_x
    };
    if !anchored_side {
        return None;
    }
    let on_bottom = (a.work_area.bottom() - a.rect.bottom()).abs() <= tol_y;
    let tall = a.rect.h as f32 >= a.work_area.h as f32 * 0.6;
    let narrow = (a.rect.w as f32) <= a.work_area.w as f32 * 0.5;
    if narrow && (on_bottom || tall) {
        Some(TOAST_SHELL_GEOMETRY_CONFIDENCE)
    } else {
        None
    }
}

/// A browser popup anchored directly above or below the focused text field
/// of the same process.
fn is_autofill_popup(a: &WindowAttrs<'_>, focus: Option<&FocusedField>) -> bool {
    let Some(f) = focus else {
        return false;
    };
    if f.is_address_bar || f.pid != a.pid || f.rect.is_empty() {
        return false;
    }
    if !BROWSER_POPUP_CLASSES.contains(&a.class) {
        return false;
    }
    if a.style & WS_CAPTION == WS_CAPTION || a.style & WS_POPUP == 0 {
        return false;
    }
    // Tooltip-sized windows are not dropdowns.
    if (a.rect.h as f32) < 24.0 * a.dpi_scale || (a.rect.w as f32) < 60.0 * a.dpi_scale {
        return false;
    }
    is_anchored_to(&a.rect, &f.rect, a.dpi_scale)
}

/// Is `popup` attached to the top or bottom edge of `field` and horizontally
/// aligned with it?
pub fn is_anchored_to(popup: &Rect, field: &Rect, dpi_scale: f32) -> bool {
    let near = px(28.0, dpi_scale);
    let slack = px(6.0, dpi_scale);
    let below = popup.y >= field.bottom() - slack && popup.y <= field.bottom() + near;
    let above = popup.bottom() <= field.y + slack && popup.bottom() >= field.y - near;
    if !(below || above) {
        return false;
    }
    let overlap = (popup.right().min(field.right()) - popup.x.max(field.x)).max(0);
    let min_w = popup.w.min(field.w).max(1);
    let left_aligned = (popup.x - field.x).abs() <= px(48.0, dpi_scale);
    overlap as f32 >= min_w as f32 * 0.3 || left_aligned
}

/// Third-party notification popups: small, topmost, non-activating or tool
/// windows without a caption, parked in a corner of the work area.
fn looks_like_third_party_toast(a: &WindowAttrs<'_>) -> bool {
    if SYSTEM_CLASSES.contains(&a.class) || NOT_TOAST_EXES.contains(&a.exe) {
        return false;
    }
    if a.foreground || a.ex_style & WS_EX_TOPMOST == 0 {
        return false;
    }
    if a.ex_style & (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) == 0 {
        return false;
    }
    if a.style & WS_CAPTION == WS_CAPTION || a.ex_style & WS_EX_APPWINDOW != 0 {
        return false;
    }
    let s = a.dpi_scale.max(0.5);
    let (w, h) = (a.rect.w as f32 / s, a.rect.h as f32 / s);
    if !(180.0..=720.0).contains(&w) || !(40.0..=520.0).contains(&h) {
        return false;
    }
    let near = px(140.0, s);
    let wa = &a.work_area;
    let near_left = (a.rect.x - wa.x).abs() <= near;
    let near_right = (wa.right() - a.rect.right()).abs() <= near;
    let near_top = (a.rect.y - wa.y).abs() <= near;
    let near_bottom = (wa.bottom() - a.rect.bottom()).abs() <= near;
    (near_left || near_right) && (near_top || near_bottom)
}

/// Menus, tooltips and owned caption-less popups.
fn is_generic_popup(a: &WindowAttrs<'_>) -> bool {
    if POPUP_CLASSES.contains(&a.class) {
        return true;
    }
    // Taskbars, desktop, task view: shell surfaces, not popups.
    if SYSTEM_CLASSES.contains(&a.class) {
        return false;
    }
    let captionless = a.style & WS_CAPTION != WS_CAPTION;
    if a.owned && a.style & WS_POPUP != 0 && captionless {
        return true;
    }
    if a.ex_style & WS_EX_TOOLWINDOW != 0 && captionless && a.ex_style & WS_EX_APPWINDOW == 0 {
        // Small tool windows (floating palettes, hover cards) only; a
        // full-screen tool window is an app surface.
        let small = a.rect.area() * 4 <= a.work_area.area();
        return small;
    }
    false
}

/// Layered state of a `WS_EX_LAYERED` window, for [`is_see_through`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layered {
    /// `SetLayeredWindowAttributes` with constant alpha / colour key.
    Attributes { alpha: Option<u8>, color_key: bool },
    /// `UpdateLayeredWindow` (per-pixel alpha): attributes are unavailable.
    PerPixel,
}

/// Windows that don't hide what's under them in a capture: click-through
/// overlays, mostly transparent layered windows, big colour-keyed or
/// per-pixel-alpha overlays. They must never count as occluders (the policy
/// drops candidates under higher windows), so the tracker leaves them out of
/// the window list.
///
/// A big per-pixel-alpha window that looks like an app (taskbar button, not
/// topmost / tool / non-activating) still counts as opaque: transparent WPF
/// and Electron app windows use the same mechanism, and per-app rules must
/// still apply to them.
pub fn is_see_through(ex_style: u32, layered: Layered, rect: &Rect, monitor: &Rect) -> bool {
    if ex_style & WS_EX_LAYERED == 0 {
        return false;
    }
    if ex_style & WS_EX_TRANSPARENT != 0 {
        return true;
    }
    let large = rect.intersect(monitor).area() * 2 >= monitor.area().max(1);
    match layered {
        Layered::Attributes { alpha, color_key } => {
            alpha.is_some_and(|a| a < 200) || (color_key && large)
        }
        Layered::PerPixel => {
            let overlay_like = ex_style & (WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)
                != 0
                && ex_style & WS_EX_APPWINDOW == 0;
            large && overlay_like
        }
    }
}

fn px(logical: f32, scale: f32) -> i32 {
    (logical * scale.max(0.5)).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect::new(0, 0, 1920, 1032);

    fn attrs<'a>(class: &'a str, exe: &'a str, rect: Rect) -> WindowAttrs<'a> {
        WindowAttrs {
            pid: 42,
            class,
            exe,
            title: "",
            style: WS_POPUP,
            ex_style: 0,
            owned: false,
            rect,
            work_area: WORK,
            dpi_scale: 1.0,
            foreground: false,
        }
    }

    #[test]
    fn shell_toast_by_title() {
        let mut a = attrs(
            CORE_WINDOW,
            "shellexperiencehost.exe",
            Rect::new(500, 500, 300, 100),
        );
        a.title = "New notification";
        let c = classify_window(&a, None);
        assert_eq!(c.kind, WindowKind::Toast);
        assert_eq!(c.confidence, TOAST_SHELL_CONFIDENCE);
    }

    #[test]
    fn shell_toast_by_geometry_with_unknown_title() {
        // Windows 11 toast: bottom-right, above the taskbar.
        let mut a = attrs(
            CORE_WINDOW,
            "shellexperiencehost.exe",
            Rect::new(1920 - 380, 1032 - 160, 364, 150),
        );
        a.title = "Nuevo aviso de prueba";
        assert_eq!(classify_window(&a, None).kind, WindowKind::Toast);
    }

    #[test]
    fn notification_center_panel_is_toast() {
        let a = attrs(
            CORE_WINDOW,
            "shellexperiencehost.exe",
            Rect::new(1920 - 400, 12, 390, 1010),
        );
        assert_eq!(classify_window(&a, None).kind, WindowKind::Toast);
    }

    #[test]
    fn shell_flyout_in_the_middle_is_not_toast() {
        let a = attrs(
            CORE_WINDOW,
            "shellexperiencehost.exe",
            Rect::new(700, 300, 500, 400),
        );
        assert_ne!(classify_window(&a, None).kind, WindowKind::Toast);
    }

    #[test]
    fn rtl_toast_on_left_edge() {
        let mut a = attrs(
            CORE_WINDOW,
            "shellexperiencehost.exe",
            Rect::new(4, 1032 - 140, 364, 130),
        );
        a.ex_style = WS_EX_LAYOUTRTL;
        assert_eq!(classify_window(&a, None).kind, WindowKind::Toast);
        a.ex_style = 0;
        assert_ne!(classify_window(&a, None).kind, WindowKind::Toast);
    }

    #[test]
    fn third_party_toast_heuristic() {
        let mut a = attrs(
            "Qt5QWindowToolSaveBits",
            "telegram.exe",
            Rect::new(1920 - 360, 1032 - 110, 340, 100),
        );
        a.ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let c = classify_window(&a, None);
        assert_eq!(c.kind, WindowKind::Toast);
        assert_eq!(c.confidence, TOAST_HEURISTIC_CONFIDENCE);

        // Not topmost: just a popup.
        a.ex_style = WS_EX_TOOLWINDOW;
        assert_ne!(classify_window(&a, None).kind, WindowKind::Toast);

        // Same shape from explorer (taskbar thumbnails): not a toast.
        let mut e = a;
        e.exe = "explorer.exe";
        e.ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        assert_ne!(classify_window(&e, None).kind, WindowKind::Toast);
    }

    #[test]
    fn third_party_toast_needs_corner_and_size() {
        let mut a = attrs("SomePopup", "app.exe", Rect::new(800, 400, 340, 100));
        a.ex_style = WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        assert_ne!(classify_window(&a, None).kind, WindowKind::Toast);
        a.rect = Rect::new(1920 - 1500, 1032 - 900, 1500, 900);
        assert_ne!(classify_window(&a, None).kind, WindowKind::Toast);
    }

    #[test]
    fn hidpi_scales_thresholds() {
        let mut a = attrs(
            "SomePopup",
            "app.exe",
            Rect::new(3840 - 720, 2088 - 220, 700, 200),
        );
        a.work_area = Rect::new(0, 0, 3840, 2088);
        a.dpi_scale = 2.0;
        a.ex_style = WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        assert_eq!(classify_window(&a, None).kind, WindowKind::Toast);
    }

    fn field() -> FocusedField {
        FocusedField {
            pid: 42,
            rect: Rect::new(400, 300, 320, 36),
            is_address_bar: false,
        }
    }

    #[test]
    fn chromium_autofill_below_field() {
        let mut a = attrs(
            "Chrome_WidgetWin_1",
            "chrome.exe",
            Rect::new(400, 338, 320, 140),
        );
        a.owned = true;
        a.ex_style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let f = field();
        let c = classify_window(&a, Some(&f));
        assert_eq!(c.kind, WindowKind::AutofillPopup);
        // Without focus information it's only a popup.
        assert_eq!(classify_window(&a, None).kind, WindowKind::Popup);
    }

    #[test]
    fn firefox_autofill_above_field() {
        let mut a = attrs(
            "MozillaDropShadowWindowClass",
            "firefox.exe",
            Rect::new(390, 180, 340, 118),
        );
        a.owned = true;
        let f = field();
        assert_eq!(
            classify_window(&a, Some(&f)).kind,
            WindowKind::AutofillPopup
        );
    }

    #[test]
    fn autofill_requires_same_process_and_not_address_bar() {
        let mut a = attrs(
            "Chrome_WidgetWin_1",
            "chrome.exe",
            Rect::new(400, 338, 320, 140),
        );
        a.owned = true;
        let mut f = field();
        f.pid = 7;
        assert_ne!(
            classify_window(&a, Some(&f)).kind,
            WindowKind::AutofillPopup
        );
        let mut f = field();
        f.is_address_bar = true;
        assert_ne!(
            classify_window(&a, Some(&f)).kind,
            WindowKind::AutofillPopup
        );
    }

    #[test]
    fn autofill_requires_anchor() {
        let mut a = attrs(
            "Chrome_WidgetWin_1",
            "chrome.exe",
            Rect::new(1200, 700, 320, 140),
        );
        a.owned = true;
        assert_ne!(
            classify_window(&a, Some(&field())).kind,
            WindowKind::AutofillPopup
        );
        // Tooltip-sized window under the field isn't a dropdown either.
        a.rect = Rect::new(400, 338, 120, 18);
        assert_ne!(
            classify_window(&a, Some(&field())).kind,
            WindowKind::AutofillPopup
        );
    }

    #[test]
    fn menus_tooltips_and_owned_popups() {
        let menu = attrs("#32768", "notepad.exe", Rect::new(10, 10, 200, 300));
        assert_eq!(classify_window(&menu, None).kind, WindowKind::Popup);
        let tip = attrs(
            "tooltips_class32",
            "explorer.exe",
            Rect::new(10, 10, 100, 20),
        );
        assert_eq!(classify_window(&tip, None).kind, WindowKind::Popup);
        let mut owned = attrs("SomeDropdown", "app.exe", Rect::new(10, 10, 200, 300));
        owned.owned = true;
        assert_eq!(classify_window(&owned, None).kind, WindowKind::Popup);
        // An owned dialog with a caption is a normal window.
        owned.style = WS_POPUP | WS_CAPTION;
        assert_eq!(classify_window(&owned, None).kind, WindowKind::Normal);
    }

    #[test]
    fn taskbar_is_not_a_popup() {
        let mut a = attrs(
            "Shell_TrayWnd",
            "explorer.exe",
            Rect::new(0, 1032, 1920, 48),
        );
        a.ex_style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        assert_eq!(classify_window(&a, None).kind, WindowKind::Normal);
    }

    #[test]
    fn borderless_app_window_is_normal() {
        // Discord / Steam style: unowned WS_POPUP main window.
        let a = attrs(
            "Chrome_WidgetWin_1",
            "discord.exe",
            Rect::new(0, 0, 1600, 900),
        );
        assert_eq!(classify_window(&a, None).kind, WindowKind::Normal);
    }

    #[test]
    fn see_through_overlays() {
        let mon = Rect::new(0, 0, 1920, 1080);
        let full = Rect::new(0, 0, 1920, 1080);
        assert!(is_see_through(
            WS_EX_LAYERED | WS_EX_TRANSPARENT,
            Layered::PerPixel,
            &full,
            &mon
        ));
        assert!(is_see_through(
            WS_EX_LAYERED,
            Layered::Attributes {
                alpha: Some(80),
                color_key: false
            },
            &full,
            &mon
        ));
        assert!(!is_see_through(
            WS_EX_LAYERED,
            Layered::Attributes {
                alpha: Some(255),
                color_key: false
            },
            &full,
            &mon
        ));
        // Big topmost per-pixel overlay: see-through.
        assert!(is_see_through(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            Layered::PerPixel,
            &full,
            &mon
        ));
        // Big per-pixel app window (transparent WPF app): opaque.
        assert!(!is_see_through(
            WS_EX_LAYERED,
            Layered::PerPixel,
            &full,
            &mon
        ));
        assert!(!is_see_through(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_APPWINDOW,
            Layered::PerPixel,
            &full,
            &mon
        ));
        // Small per-pixel window (rounded popup with shadow) still occludes.
        let small = Rect::new(100, 100, 300, 200);
        assert!(!is_see_through(
            WS_EX_LAYERED | WS_EX_TOPMOST,
            Layered::PerPixel,
            &small,
            &mon
        ));
        // Colour key: only big keyed windows count as overlays.
        let keyed = Layered::Attributes {
            alpha: None,
            color_key: true,
        };
        assert!(is_see_through(WS_EX_LAYERED, keyed, &full, &mon));
        assert!(!is_see_through(WS_EX_LAYERED, keyed, &small, &mon));
        // Not layered: never see-through.
        assert!(!is_see_through(
            WS_EX_TRANSPARENT,
            Layered::PerPixel,
            &full,
            &mon
        ));
    }
}
