//! File Explorer: folder paths and recent files (`file_paths`).
//!
//! An Explorer window (`CabinetWClass`) draws its tabs, address bar and
//! search box above the active tab's content, which is a child window of its
//! own (`ShellTabWindowClass`; one per tab, only the active one visible).
//! Everything from the window's top edge down to that child is covered: the
//! folder path, the tab names and the "Search <folder>" box all show folder
//! names, and with them often the user's name. Home and Gallery are drawn by
//! a XAML island child (`FileExplorer_FolderViewIsland`) inside the content;
//! on Home that is Quick access, Favorites and Recent, so the island is
//! covered too. Windows 10 has no island: Quick access is told by its title
//! and its content is covered.
//!
//! Only Win32 child windows and their rects are used (no UI Automation, so
//! it also works with UIA off and never waits on Explorer). Pure logic here;
//! the tracker gathers the rects. Titles are compared, never kept or logged.

use veil_core::Rect;

/// Window classes of Explorer's frame and the children used here.
pub const EXPLORER_CLASS: &str = "CabinetWClass";
pub const CONTENT_CLASS: &str = "ShellTabWindowClass";
pub const ISLAND_CLASS: &str = "FileExplorer_FolderViewIsland";

/// What the tracker found inside one Explorer window (desktop physical
/// pixels).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExplorerParts {
    /// The active tab's content (the biggest visible `ShellTabWindowClass`).
    pub content: Option<Rect>,
    /// A visible XAML island in the content (Home, Gallery).
    pub island: Option<Rect>,
}

/// Window titles of Quick access / Home where Windows 10 shows it (no
/// island). Compared lowercase.
const QUICK_ACCESS_TITLES: &[&str] = &[
    "quick access",
    "home",
    "schnellzugriff",
    "start",
    "accès rapide",
    "accueil",
    "acceso rápido",
    "inicio",
    "accesso rapido",
    "acesso rápido",
    "início",
    "snelle toegang",
    "szybki dostęp",
    "быстрый доступ",
    "главная",
];

/// The rects to cover in an Explorer window.
///
/// - the band from the window's top to the content's top (tabs, address
///   bar, search box, command bar);
/// - a Home or Gallery island, or (Windows 10) the content of Quick access;
/// - fail closed: no visible content child (a window still being built, a
///   layout Veil doesn't know) covers the whole window.
pub fn explorer_covers(window: Rect, title: &str, parts: &ExplorerParts) -> Vec<Rect> {
    if window.is_empty() {
        return Vec::new();
    }
    let content = parts
        .content
        .map(|c| c.intersect(&window))
        .filter(|c| !c.is_empty() && c.y > window.y);
    let Some(content) = content else {
        return vec![window];
    };
    let mut out = vec![Rect::from_ltrb(
        window.x,
        window.y,
        window.right(),
        content.y,
    )];
    let island = parts
        .island
        .map(|i| i.intersect(&window))
        .filter(|i| !i.is_empty());
    if let Some(island) = island {
        out.push(island);
    } else if is_quick_access_title(title) {
        out.push(content);
    }
    out
}

fn is_quick_access_title(title: &str) -> bool {
    let t = title.trim().to_lowercase();
    QUICK_ACCESS_TITLES.contains(&t.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: Rect = Rect::new(100, 50, 1146, 659);

    fn parts(content: Option<Rect>, island: Option<Rect>) -> ExplorerParts {
        ExplorerParts { content, island }
    }

    #[test]
    fn covers_the_band_above_the_content() {
        // Windows 11 layout measured on a scratch folder: content starts
        // 136 px below the window's top.
        let content = Rect::new(108, 186, 1130, 515);
        let covers = explorer_covers(WIN, "Scratch Folder", &parts(Some(content), None));
        assert_eq!(covers, vec![Rect::new(100, 50, 1146, 136)]);
    }

    #[test]
    fn covers_home_and_gallery_islands() {
        let content = Rect::new(108, 186, 1130, 515);
        let island = Rect::new(268, 186, 970, 491);
        let covers = explorer_covers(WIN, "Home", &parts(Some(content), Some(island)));
        assert_eq!(covers, vec![Rect::new(100, 50, 1146, 136), island]);
    }

    #[test]
    fn covers_windows_10_quick_access_by_title() {
        let content = Rect::new(108, 160, 1130, 540);
        for title in ["Quick access", "Schnellzugriff", "Accès rapide"] {
            let covers = explorer_covers(WIN, title, &parts(Some(content), None));
            assert_eq!(covers.len(), 2, "{title}");
            assert_eq!(covers[1], content);
        }
        let covers = explorer_covers(WIN, "Documents", &parts(Some(content), None));
        assert_eq!(covers.len(), 1);
    }

    #[test]
    fn fails_closed_without_a_content_child() {
        assert_eq!(explorer_covers(WIN, "x", &parts(None, None)), vec![WIN]);
        // A content child at the very top (unknown layout) proves nothing.
        let at_top = Rect::new(100, 50, 1146, 659);
        assert_eq!(
            explorer_covers(WIN, "x", &parts(Some(at_top), None)),
            vec![WIN]
        );
        // Off the window entirely.
        let away = Rect::new(3000, 3000, 10, 10);
        assert_eq!(
            explorer_covers(WIN, "x", &parts(Some(away), None)),
            vec![WIN]
        );
        assert!(explorer_covers(Rect::default(), "x", &parts(None, None)).is_empty());
    }
}
