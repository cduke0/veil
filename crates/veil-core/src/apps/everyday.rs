//! Everyday apps and sites that show private things whole: other chat apps,
//! email inboxes, phone mirroring, game launcher sign-ins and account pages,
//! and pages that show who is signed in. Checkout pages are in
//! [`super::checkout`].
//!
//! Kept apart from the main tables in `apps.rs` so they read as one block;
//! `apps.rs` chains these tables into its own lookups.

use super::{AppClass, SiteClass, SiteRule};

/// Executables, lowercase file names. Merged into `apps::EXES` (no name may
/// appear in both; a test checks).
pub(super) const EXES: &[(&str, AppClass)] = &[
    // Chat apps
    ("whatsapp.exe", AppClass::Chat),
    ("whatsapp.root.exe", AppClass::Chat),
    ("whatsappdesktop.exe", AppClass::Chat),
    ("messenger.exe", AppClass::Chat),
    ("telegram.exe", AppClass::Chat),
    ("ayugram.exe", AppClass::Chat),
    ("kotatogram.exe", AppClass::Chat),
    ("64gram.exe", AppClass::Chat),
    ("materialgram.exe", AppClass::Chat),
    ("forkgram.exe", AppClass::Chat),
    ("unigram.exe", AppClass::Chat),
    ("telegram.unigram.exe", AppClass::Chat),
    ("signal.exe", AppClass::Chat),
    ("signal beta.exe", AppClass::Chat),
    ("instagram.exe", AppClass::Chat),
    ("beeper.exe", AppClass::Chat),
    ("element.exe", AppClass::Chat),
    ("session.exe", AppClass::Chat),
    ("threema.exe", AppClass::Chat),
    ("viber.exe", AppClass::Chat),
    ("line.exe", AppClass::Chat),
    ("wechat.exe", AppClass::Chat),
    ("weixin.exe", AppClass::Chat),
    ("kakaotalk.exe", AppClass::Chat),
    // Email
    ("outlook.exe", AppClass::Email),
    ("olk.exe", AppClass::Email),
    ("hxoutlook.exe", AppClass::Email),
    ("hxmail.exe", AppClass::Email),
    ("thunderbird.exe", AppClass::Email),
    ("betterbird.exe", AppClass::Email),
    ("mailbird.exe", AppClass::Email),
    ("mailclient.exe", AppClass::Email), // eM Client
    ("postbox.exe", AppClass::Email),
    ("mailspring.exe", AppClass::Email),
    ("spark desktop.exe", AppClass::Email),
    ("proton mail.exe", AppClass::Email),
    ("protonmail.exe", AppClass::Email),
    ("tutanota desktop.exe", AppClass::Email),
    ("tuta mail.exe", AppClass::Email),
    ("wlmail.exe", AppClass::Email),
    ("foxmail.exe", AppClass::Email),
    ("thebat.exe", AppClass::Email),
    ("thebat64.exe", AppClass::Email),
    ("claws-mail.exe", AppClass::Email),
    ("superhuman.exe", AppClass::Email),
    // Phone Link and other phone mirroring
    ("phoneexperiencehost.exe", AppClass::PhoneMirror),
    ("yourphone.exe", AppClass::PhoneMirror),
    ("crossdeviceresume.exe", AppClass::PhoneMirror),
    ("scrcpy.exe", AppClass::PhoneMirror),
    ("qtscrcpy.exe", AppClass::PhoneMirror),
    ("guiscrcpy.exe", AppClass::PhoneMirror),
    ("escrcpy.exe", AppClass::PhoneMirror),
    ("intelunison.exe", AppClass::PhoneMirror),
    ("samsungflow.exe", AppClass::PhoneMirror),
    ("samsungflowdesktop.exe", AppClass::PhoneMirror),
    ("dellmobileconnect.exe", AppClass::PhoneMirror),
    ("airdroid.exe", AppClass::PhoneMirror),
    ("vysor.exe", AppClass::PhoneMirror),
    ("kdeconnect-app.exe", AppClass::PhoneMirror),
    ("kdeconnect-sms.exe", AppClass::PhoneMirror),
    ("apowermirror.exe", AppClass::PhoneMirror),
    ("letsview.exe", AppClass::PhoneMirror),
    ("mirroid.exe", AppClass::PhoneMirror),
    // Game launchers and stores: only their sign-in windows are covered
    // whole (see `game_login_title`); account pages by URL.
    ("steam.exe", AppClass::GameLauncher),
    ("steamwebhelper.exe", AppClass::GameLauncher),
    ("epicgameslauncher.exe", AppClass::GameLauncher),
    ("epicwebhelper.exe", AppClass::GameLauncher),
    ("riotclientservices.exe", AppClass::GameLauncher),
    ("riotclientux.exe", AppClass::GameLauncher),
    ("riotclientuxrender.exe", AppClass::GameLauncher),
    ("riot client.exe", AppClass::GameLauncher),
    ("leagueclient.exe", AppClass::GameLauncher),
    ("leagueclientux.exe", AppClass::GameLauncher),
    ("leagueclientuxrender.exe", AppClass::GameLauncher),
    ("battle.net.exe", AppClass::GameLauncher),
    ("eadesktop.exe", AppClass::GameLauncher),
    ("ea desktop.exe", AppClass::GameLauncher),
    ("origin.exe", AppClass::GameLauncher),
    ("upc.exe", AppClass::GameLauncher),
    ("ubisoftconnect.exe", AppClass::GameLauncher),
    ("uplaywebcore.exe", AppClass::GameLauncher),
    ("uplay.exe", AppClass::GameLauncher),
    ("galaxyclient.exe", AppClass::GameLauncher),
    ("galaxyclient helper.exe", AppClass::GameLauncher),
    ("xboxpcapp.exe", AppClass::GameLauncher),
    ("rockstarlauncher.exe", AppClass::GameLauncher),
    ("socialclubhelper.exe", AppClass::GameLauncher),
    ("amazon games ui.exe", AppClass::GameLauncher),
];

/// Lowercase words in a launcher window's title that mark a sign-in or
/// account window. Matched as whole words or phrases.
const LOGIN_TITLE_WORDS: &[&str] = &[
    "sign in",
    "sign-in",
    "signin",
    "log in",
    "log-in",
    "login",
    "logon",
    "account",
    "two-factor",
    "steam guard",
    // German, French, Spanish, Portuguese, Italian, Dutch, Polish, Russian
    "anmelden",
    "anmeldung",
    "konto",
    "connexion",
    "se connecter",
    "compte",
    "iniciar sesión",
    "iniciar sessão",
    "cuenta",
    "conta",
    "accedi",
    "accesso",
    "inloggen",
    "zaloguj",
    "logowanie",
    "вход",
    "войти",
    "учетная запись",
    "аккаунт",
];

/// Is this game launcher window a sign-in or account window, by its title?
/// "Battle.net Login", "Sign in to Steam", "Steam Guard"... The main
/// launcher window ("Steam", "Epic Games Launcher", "Riot Client") is not.
/// veil-sense also covers a launcher window whole once it shows a password
/// field.
pub fn game_login_title(title: &str) -> bool {
    let t = title.trim().to_lowercase();
    if t.is_empty() {
        return false;
    }
    LOGIN_TITLE_WORDS.iter().any(|w| contains_phrase(&t, w))
}

/// `needle` in `hay` with no letter or digit right before or after it.
fn contains_phrase(hay: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(i) = hay[from..].find(needle) {
        let start = from + i;
        let end = start + needle.len();
        let before = hay[..start].chars().next_back();
        let after = hay[end..].chars().next();
        if !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric) {
            return true;
        }
        from = start + needle.chars().next().map_or(1, char::len_utf8);
    }
    false
}

const fn site(domain: &'static str, class: SiteClass) -> SiteRule {
    SiteRule {
        domain,
        class,
        paths: &[],
    }
}

const fn site_paths(
    domain: &'static str,
    class: SiteClass,
    paths: &'static [&'static str],
) -> SiteRule {
    SiteRule {
        domain,
        class,
        paths,
    }
}

use SiteClass::{BrowserAccount as Account, Chat, Email, GameAccount as Game};

/// Site rules, merged into `apps::SITES`. Paths are fragments of the
/// lowercase URL path, as in the main table.
pub(super) const SITES: &[SiteRule] = &[
    // Chat on the web
    site("web.whatsapp.com", Chat),
    site("messenger.com", Chat),
    site_paths("facebook.com", Chat, &["/messages"]),
    site_paths("instagram.com", Chat, &["/direct"]),
    site("web.telegram.org", Chat),
    site("web.snapchat.com", Chat),
    site_paths("x.com", Chat, &["/messages", "/i/chat"]),
    site_paths("twitter.com", Chat, &["/messages"]),
    site("chat.reddit.com", Chat),
    site_paths("reddit.com", Chat, &["/chat"]),
    site_paths("linkedin.com", Chat, &["/messaging"]),
    site("chat.google.com", Chat),
    site_paths("discord.com", Chat, &["/channels/@me"]),
    site("app.element.io", Chat),
    site("web.viber.com", Chat),
    // Email on the web
    site("mail.google.com", Email),
    site_paths("outlook.live.com", Email, &["/mail", "/owa"]),
    site_paths("outlook.office.com", Email, &["/mail", "/owa"]),
    site_paths("outlook.office365.com", Email, &["/mail", "/owa"]),
    site_paths("outlook.cloud.microsoft", Email, &["/mail"]),
    site("mail.yahoo.com", Email),
    site("mail.aol.com", Email),
    site("mail.proton.me", Email),
    site("mail.protonmail.com", Email),
    site("app.fastmail.com", Email),
    site("mail.zoho.com", Email),
    site("mail.zoho.eu", Email),
    site("mail.yandex.com", Email),
    site("mail.yandex.ru", Email),
    site_paths("icloud.com", Email, &["/mail"]),
    site("app.tuta.com", Email),
    site("mail.tutanota.com", Email),
    site("app.hey.com", Email),
    site("mail.gmx.com", Email),
    site("mail.gmx.net", Email),
    site("mail.mail.com", Email),
    site("mail.superhuman.com", Email),
    site("mail.qq.com", Email),
    site("mail.163.com", Email),
    // Game accounts: sign-in and account pages, not the stores
    site("login.steampowered.com", Game),
    site_paths(
        "store.steampowered.com",
        Game,
        &["/account", "/login", "/join", "/twofactor"],
    ),
    site_paths("help.steampowered.com", Game, &["/wizard/help", "/account"]),
    site_paths("steamcommunity.com", Game, &["/login", "/openid"]),
    site_paths(
        "epicgames.com",
        Game,
        &["/account", "/id/login", "/id/register", "/id/activate"],
    ),
    site("account.riotgames.com", Game),
    site("auth.riotgames.com", Game),
    site("authenticate.riotgames.com", Game),
    site("account.battle.net", Game),
    site("account.blizzard.com", Game),
    site_paths("battle.net", Game, &["/login", "/account"]),
    site("myaccount.ea.com", Game),
    site("signin.ea.com", Game),
    site("accounts.ea.com", Game),
    site_paths("ea.com", Game, &["/login"]),
    site("account.ubisoft.com", Game),
    site("connect.ubisoft.com", Game),
    site_paths("ubisoft.com", Game, &["/login"]),
    site("login.gog.com", Game),
    site_paths("gog.com", Game, &["/account/settings"]),
    site("account.xbox.com", Game),
    site("my.account.sony.com", Game),
    site("id.sonyentertainmentnetwork.com", Game),
    site("accounts.nintendo.com", Game),
    site("signin.rockstargames.com", Game),
    site_paths("socialclub.rockstargames.com", Game, &["/settings"]),
    // Who you're signed in as: account choosers and account pages
    site("accounts.google.com", Account),
    site("myaccount.google.com", Account),
    site("account.microsoft.com", Account),
    site("login.live.com", Account),
    site("login.microsoftonline.com", Account),
    site("account.apple.com", Account),
    site("appleid.apple.com", Account),
    site("account.proton.me", Account),
    site("accounts.firefox.com", Account),
];

/// Internal browser pages (after `chrome://`, `edge://`, `brave://`...)
/// that show the signed-in account or every profile.
pub(super) const INTERNAL_ACCOUNT_PAGES: &[&str] = &[
    "settings/people",
    "settings/syncsetup",
    "settings/manageprofile",
    "settings/profiles",
    "settings/accounts",
    "profile-picker",
    "signin-dice-web-intercept",
    "sync-confirmation",
];

/// The class of a browser window from its title alone, for windows whose
/// address bar can't be read (installed web apps have none; any window in
/// its first moment, or with UI Automation off). Only exact page titles of
/// the web apps themselves count, so an article or video *about* WhatsApp
/// doesn't match: "WhatsApp", "(3) WhatsApp", "Inbox (12) - me@x.com -
/// Gmail", "Mail - Name - Outlook", "Telegram Web", "Messenger".
pub fn browser_title_class(title: &str) -> Option<SiteClass> {
    let lower = title.trim().to_lowercase();
    let (page, had_browser) = strip_browser_suffix(&lower);
    let mut pages = vec![page.clone()];
    // Edge puts the profile between the page and its own name ("Page -
    // Personal - Microsoft Edge", "Page - [InPrivate] - Microsoft Edge").
    if had_browser && let Some(i) = page.rfind(" - ") {
        pages.push(page[..i].to_string());
    }
    pages
        .iter()
        .find_map(|p| page_title_class(strip_unread_count(p.trim()).trim()))
}

fn page_title_class(t: &str) -> Option<SiteClass> {
    if t.is_empty() {
        return None;
    }
    const CHAT: &[&str] = &[
        "whatsapp",
        "whatsapp web",
        "messenger",
        "messenger | facebook",
        "telegram",
        "telegram web",
        "telegram web a",
        "telegram web k",
        "signal",
    ];
    if CHAT.contains(&t) {
        return Some(SiteClass::Chat);
    }
    if t.ends_with(" - gmail")
        || t == "gmail"
        || (t.starts_with("mail - ") && t.ends_with(" - outlook"))
        || t == "outlook"
        || t.ends_with(" - outlook web app")
        || t.ends_with(" - proton mail")
        || t.ends_with(" | proton mail")
        || t.ends_with(" - yahoo mail")
    {
        return Some(SiteClass::Email);
    }
    None
}

/// "page - google chrome", "page and 3 more pages - personal - microsoft
/// edge", "page — mozilla firefox" -> ("page...", true). Input is lowercase.
fn strip_browser_suffix(t: &str) -> (String, bool) {
    const BROWSERS: &[&str] = &[
        " - google chrome",
        " - microsoft\u{200b} edge",
        " - microsoft edge",
        " — mozilla firefox",
        " - mozilla firefox",
        " - brave",
        " - opera",
        " - vivaldi",
        " - chromium",
        " — zen browser",
        " - zen browser",
        " — librewolf",
        " - arc",
    ];
    let Some(cut) = BROWSERS.iter().filter_map(|b| t.find(b)).min() else {
        return (t.to_string(), false);
    };
    (drop_more_pages(&t[..cut]), true)
}

/// Tab groups: "page and 3 more pages - personal" -> "page - personal".
fn drop_more_pages(t: &str) -> String {
    let mut from = 0;
    while let Some(i) = t[from..].find(" and ") {
        let start = from + i;
        let rest = &t[start + 5..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        let tail = &rest[digits..];
        let word = [" more pages", " more page"]
            .into_iter()
            .find(|w| tail.starts_with(*w));
        if digits > 0
            && let Some(word) = word
        {
            let end = start + 5 + digits + word.len();
            return format!("{}{}", &t[..start], &t[end..]);
        }
        from = start + 5;
    }
    t.to_string()
}

/// "(3) WhatsApp" -> "WhatsApp".
fn strip_unread_count(t: &str) -> &str {
    if let Some(rest) = t.strip_prefix('(')
        && let Some(close) = rest.find(')')
        && close > 0
        && rest[..close]
            .chars()
            .all(|c| c.is_ascii_digit() || c == '+')
    {
        return rest[close + 1..].trim_start();
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_titles() {
        for t in [
            "Battle.net Login",
            "Sign in to Steam",
            "Steam Sign In",
            "Steam Guard - Computer Authorization Required",
            "Ubisoft Connect - Log in",
            "EA - Sign In",
            "Account Details",
            "Battle.net-Anmeldung",
            "Riot Client — Connexion",
        ] {
            assert!(game_login_title(t), "{t}");
        }
        for t in [
            "Steam",
            "Epic Games Launcher",
            "Riot Client",
            "Battle.net",
            "EA",
            "Ubisoft Connect",
            "Friends List",
            "Loginsky's Adventure",
            "",
        ] {
            assert!(!game_login_title(t), "{t}");
        }
    }

    #[test]
    fn web_app_titles() {
        let chat = [
            "WhatsApp",
            "(3) WhatsApp",
            "WhatsApp - Google Chrome",
            "(12) WhatsApp - Personal - Microsoft\u{200b} Edge",
            "Messenger",
            "Telegram Web",
            "WhatsApp and 2 more pages - Personal - Microsoft Edge",
            "WhatsApp - [InPrivate] - Microsoft\u{200b} Edge",
        ];
        for t in chat {
            assert_eq!(browser_title_class(t), Some(SiteClass::Chat), "{t}");
        }
        let email = [
            "Inbox (12) - someone@example.com - Gmail",
            "Inbox - someone@example.com - Gmail - Google Chrome",
            "Mail - Sam Example - Outlook",
            "Mail - Sam Example - Outlook - Microsoft Edge",
            "Outlook",
            "Inbox | someone@example.com | Proton Mail - Proton Mail",
        ];
        for t in email {
            assert_eq!(browser_title_class(t), Some(SiteClass::Email), "{t}");
        }
        for t in [
            "How to use WhatsApp - YouTube - Google Chrome",
            "WhatsApp review — Mozilla Firefox",
            "gmail api docs - Google Search",
            "Messenger RNA - Wikipedia",
            "Outlook 2026 forecast",
            "",
        ] {
            assert_eq!(browser_title_class(t), None, "{t}");
        }
    }
}
