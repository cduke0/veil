//! Built-in knowledge about apps and sites: password managers, authenticators,
//! browsers, terminals, editors, Discord, Veil itself, banking and payment
//! sites, browser password pages and credential-file window titles.
//!
//! Classification uses the executable name first (most reliable), then the
//! window class, then the title. Every input here (titles, URLs) can itself be
//! private: these functions only return a class, never log or keep the input.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::scene::AppIdentity;

mod checkout;
mod everyday;

pub use checkout::is_checkout_url;
pub use everyday::{browser_title_class, game_login_title};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppClass {
    PasswordManager,
    /// Authenticator apps and 2FA prompts (Authy, WinAuth, Steam Guard dialog...).
    Authenticator,
    Browser,
    Terminal,
    CodeEditor,
    Discord,
    /// One of Veil's own processes.
    Veil,
    Other,
    // Everyday apps (see `everyday.rs`).
    /// Chat apps other than Discord: WhatsApp, Messenger, Telegram, Signal...
    Chat,
    /// Email apps: Outlook (classic and new), Windows Mail, Thunderbird...
    Email,
    /// Phone Link and other phone-mirroring apps.
    PhoneMirror,
    /// Game launchers and stores (Steam, Epic, Riot Client, Battle.net, EA
    /// app, Ubisoft Connect...). Only their sign-in windows are hidden whole.
    GameLauncher,
}

const EXES: &[(&str, AppClass)] = &[
    // Password managers
    ("bitwarden.exe", AppClass::PasswordManager),
    ("1password.exe", AppClass::PasswordManager),
    ("1password7.exe", AppClass::PasswordManager),
    ("agilebits.onepassword.exe", AppClass::PasswordManager),
    ("keepass.exe", AppClass::PasswordManager),
    ("keepassxc.exe", AppClass::PasswordManager),
    ("keeweb.exe", AppClass::PasswordManager),
    ("lastpass.exe", AppClass::PasswordManager),
    ("dashlane.exe", AppClass::PasswordManager),
    ("nordpass.exe", AppClass::PasswordManager),
    ("proton pass.exe", AppClass::PasswordManager),
    ("protonpass.exe", AppClass::PasswordManager),
    ("enpass.exe", AppClass::PasswordManager),
    ("keeper password manager.exe", AppClass::PasswordManager),
    ("keeperpasswordmanager.exe", AppClass::PasswordManager),
    ("keeper.exe", AppClass::PasswordManager),
    ("roboform.exe", AppClass::PasswordManager),
    ("robotaskbaricon.exe", AppClass::PasswordManager),
    ("pwsafe.exe", AppClass::PasswordManager),
    ("buttercup.exe", AppClass::PasswordManager),
    ("authpass.exe", AppClass::PasswordManager),
    ("padloc.exe", AppClass::PasswordManager),
    ("psono.exe", AppClass::PasswordManager),
    ("stpass.exe", AppClass::PasswordManager),
    ("icloudpasswords.exe", AppClass::PasswordManager),
    ("icloud passwords.exe", AppClass::PasswordManager),
    // Authenticators
    ("authy desktop.exe", AppClass::Authenticator),
    ("authy.exe", AppClass::Authenticator),
    ("winauth.exe", AppClass::Authenticator),
    ("2fas.exe", AppClass::Authenticator),
    ("2fas pass.exe", AppClass::Authenticator),
    ("ente auth.exe", AppClass::Authenticator),
    ("enteauth.exe", AppClass::Authenticator),
    ("yubico authenticator.exe", AppClass::Authenticator),
    ("yubioath-desktop.exe", AppClass::Authenticator),
    ("authenticator.exe", AppClass::Authenticator),
    ("otpclient.exe", AppClass::Authenticator),
    // Browsers
    ("chrome.exe", AppClass::Browser),
    ("msedge.exe", AppClass::Browser),
    ("firefox.exe", AppClass::Browser),
    ("brave.exe", AppClass::Browser),
    ("opera.exe", AppClass::Browser),
    ("opera_gx.exe", AppClass::Browser),
    ("vivaldi.exe", AppClass::Browser),
    ("arc.exe", AppClass::Browser),
    ("zen.exe", AppClass::Browser),
    ("librewolf.exe", AppClass::Browser),
    ("waterfox.exe", AppClass::Browser),
    ("chromium.exe", AppClass::Browser),
    ("browser.exe", AppClass::Browser), // Yandex Browser
    ("yandex.exe", AppClass::Browser),
    ("floorp.exe", AppClass::Browser),
    ("thorium.exe", AppClass::Browser),
    ("iexplore.exe", AppClass::Browser),
    ("palemoon.exe", AppClass::Browser),
    ("seamonkey.exe", AppClass::Browser),
    ("duckduckgo.exe", AppClass::Browser),
    ("sidekick.exe", AppClass::Browser),
    ("maxthon.exe", AppClass::Browser),
    ("comet.exe", AppClass::Browser),
    ("mullvadbrowser.exe", AppClass::Browser),
    ("iron.exe", AppClass::Browser),
    ("slimjet.exe", AppClass::Browser),
    ("whale.exe", AppClass::Browser),
    ("qqbrowser.exe", AppClass::Browser),
    ("360chrome.exe", AppClass::Browser),
    ("ucbrowser.exe", AppClass::Browser),
    // Terminals and SSH clients
    ("windowsterminal.exe", AppClass::Terminal),
    ("wt.exe", AppClass::Terminal),
    ("openconsole.exe", AppClass::Terminal),
    ("conhost.exe", AppClass::Terminal),
    ("powershell.exe", AppClass::Terminal),
    ("powershell_ise.exe", AppClass::Terminal),
    ("pwsh.exe", AppClass::Terminal),
    ("cmd.exe", AppClass::Terminal),
    ("wezterm-gui.exe", AppClass::Terminal),
    ("wezterm.exe", AppClass::Terminal),
    ("alacritty.exe", AppClass::Terminal),
    ("mintty.exe", AppClass::Terminal),
    ("git-bash.exe", AppClass::Terminal),
    ("bash.exe", AppClass::Terminal),
    ("wsl.exe", AppClass::Terminal),
    ("ubuntu.exe", AppClass::Terminal),
    ("hyper.exe", AppClass::Terminal),
    ("tabby.exe", AppClass::Terminal),
    ("warp.exe", AppClass::Terminal),
    ("ghostty.exe", AppClass::Terminal),
    ("rio.exe", AppClass::Terminal),
    ("wave.exe", AppClass::Terminal),
    ("contour.exe", AppClass::Terminal),
    ("extraterm.exe", AppClass::Terminal),
    ("fluentterminal.app.exe", AppClass::Terminal),
    ("putty.exe", AppClass::Terminal),
    ("kitty.exe", AppClass::Terminal),
    ("kitty_portable.exe", AppClass::Terminal),
    ("mobaxterm.exe", AppClass::Terminal),
    ("conemu.exe", AppClass::Terminal),
    ("conemu64.exe", AppClass::Terminal),
    ("cmder.exe", AppClass::Terminal),
    ("termius.exe", AppClass::Terminal),
    ("securecrt.exe", AppClass::Terminal),
    ("xshell.exe", AppClass::Terminal),
    ("mremoteng.exe", AppClass::Terminal),
    // Code editors
    ("code.exe", AppClass::CodeEditor),
    ("code - insiders.exe", AppClass::CodeEditor),
    ("code-insiders.exe", AppClass::CodeEditor),
    ("codium.exe", AppClass::CodeEditor),
    ("vscodium.exe", AppClass::CodeEditor),
    ("cursor.exe", AppClass::CodeEditor),
    ("windsurf.exe", AppClass::CodeEditor),
    ("antigravity.exe", AppClass::CodeEditor),
    ("positron.exe", AppClass::CodeEditor),
    ("trae.exe", AppClass::CodeEditor),
    ("kiro.exe", AppClass::CodeEditor),
    ("zed.exe", AppClass::CodeEditor),
    ("sublime_text.exe", AppClass::CodeEditor),
    ("subl.exe", AppClass::CodeEditor),
    ("notepad++.exe", AppClass::CodeEditor),
    ("notepad.exe", AppClass::CodeEditor),
    ("notepad2.exe", AppClass::CodeEditor),
    ("notepad3.exe", AppClass::CodeEditor),
    ("devenv.exe", AppClass::CodeEditor),
    ("gvim.exe", AppClass::CodeEditor),
    ("vim.exe", AppClass::CodeEditor),
    ("nvim.exe", AppClass::CodeEditor),
    ("nvim-qt.exe", AppClass::CodeEditor),
    ("neovide.exe", AppClass::CodeEditor),
    ("goneovim.exe", AppClass::CodeEditor),
    ("fvim.exe", AppClass::CodeEditor),
    ("emacs.exe", AppClass::CodeEditor),
    ("runemacs.exe", AppClass::CodeEditor),
    ("atom.exe", AppClass::CodeEditor),
    ("pulsar.exe", AppClass::CodeEditor),
    ("brackets.exe", AppClass::CodeEditor),
    ("kate.exe", AppClass::CodeEditor),
    ("geany.exe", AppClass::CodeEditor),
    ("emeditor.exe", AppClass::CodeEditor),
    ("uedit64.exe", AppClass::CodeEditor),
    ("uedit32.exe", AppClass::CodeEditor),
    ("textpad.exe", AppClass::CodeEditor),
    ("editplus.exe", AppClass::CodeEditor),
    ("pspad.exe", AppClass::CodeEditor),
    ("lapce.exe", AppClass::CodeEditor),
    ("lite-xl.exe", AppClass::CodeEditor),
    ("fleet.exe", AppClass::CodeEditor),
    ("eclipse.exe", AppClass::CodeEditor),
    ("netbeans.exe", AppClass::CodeEditor),
    ("netbeans64.exe", AppClass::CodeEditor),
    ("qtcreator.exe", AppClass::CodeEditor),
    ("rstudio.exe", AppClass::CodeEditor),
    ("spyder.exe", AppClass::CodeEditor),
    ("thonny.exe", AppClass::CodeEditor),
    ("texstudio.exe", AppClass::CodeEditor),
    // Discord, all channels, plus common third-party clients
    ("discord.exe", AppClass::Discord),
    ("discordptb.exe", AppClass::Discord),
    ("discordcanary.exe", AppClass::Discord),
    ("discorddevelopment.exe", AppClass::Discord),
    ("vesktop.exe", AppClass::Discord),
    ("equibop.exe", AppClass::Discord),
    ("legcord.exe", AppClass::Discord),
    ("armcord.exe", AppClass::Discord),
    ("webcord.exe", AppClass::Discord),
    ("dorion.exe", AppClass::Discord),
    ("goofcord.exe", AppClass::Discord),
    // Veil itself
    ("veil.exe", AppClass::Veil),
    ("veil-engine.exe", AppClass::Veil),
    ("veil-app.exe", AppClass::Veil),
    ("veil-cli.exe", AppClass::Veil),
    ("veilsetup.exe", AppClass::Veil),
    ("veil-setup.exe", AppClass::Veil),
];

/// JetBrains IDE launchers: `idea64.exe`, `pycharm.exe`, `rustrover64.exe`...
const JETBRAINS: &[&str] = &[
    "idea",
    "pycharm",
    "webstorm",
    "phpstorm",
    "rider",
    "clion",
    "goland",
    "rubymine",
    "datagrip",
    "dataspell",
    "rustrover",
    "aqua",
    "writerside",
    "appcode",
    "studio", // Android Studio (studio64.exe)
    "jetbrains_client",
    "gateway",
];

const CLASSES: &[(&str, AppClass)] = &[
    ("consolewindowclass", AppClass::Terminal),
    ("cascadia_hosting_window_class", AppClass::Terminal),
    ("pseudoconsolewindow", AppClass::Terminal),
    ("putty", AppClass::Terminal),
    ("mintty", AppClass::Terminal),
    ("virtualconsoleclass", AppClass::Terminal),
    ("org.wezfurlong.wezterm", AppClass::Terminal),
    ("notepad", AppClass::CodeEditor),
    ("notepad++", AppClass::CodeEditor),
    ("px_window_class", AppClass::CodeEditor),
    ("vim", AppClass::CodeEditor),
    ("mozillawindowclass", AppClass::Browser),
    ("ieframe", AppClass::Browser),
];

/// Title suffixes that identify an app when its exe is unknown (portable or
/// renamed builds). Compared lowercase.
const TITLE_SUFFIXES: &[(&str, AppClass)] = &[
    (" - visual studio code", AppClass::CodeEditor),
    (" - visual studio code - insiders", AppClass::CodeEditor),
    (" - vscodium", AppClass::CodeEditor),
    (" - cursor", AppClass::CodeEditor),
    (" - windsurf", AppClass::CodeEditor),
    (" - sublime text", AppClass::CodeEditor),
    (" - notepad++", AppClass::CodeEditor),
    (" - notepad", AppClass::CodeEditor),
    (" - vim", AppClass::CodeEditor),
    (" - gvim", AppClass::CodeEditor),
    (" - nvim", AppClass::CodeEditor),
    (" - keepass", AppClass::PasswordManager),
    (" - keepassxc", AppClass::PasswordManager),
    (" - google chrome", AppClass::Browser),
    (" - microsoft edge", AppClass::Browser),
    (" - mozilla firefox", AppClass::Browser),
    (" - brave", AppClass::Browser),
];

/// Whole lowercase titles (or prefixes) for unknown exes.
const TITLE_PREFIXES: &[(&str, AppClass)] = &[
    ("bitwarden", AppClass::PasswordManager),
    ("1password", AppClass::PasswordManager),
    ("keepassxc", AppClass::PasswordManager),
    ("lastpass", AppClass::PasswordManager),
    ("dashlane", AppClass::PasswordManager),
    ("nordpass", AppClass::PasswordManager),
    ("proton pass", AppClass::PasswordManager),
    ("enpass", AppClass::PasswordManager),
    ("roboform", AppClass::PasswordManager),
    ("authy", AppClass::Authenticator),
    ("winauth", AppClass::Authenticator),
    ("steam guard", AppClass::Authenticator),
    ("administrator: windows powershell", AppClass::Terminal),
    ("administrator: command prompt", AppClass::Terminal),
    ("administrator: powershell", AppClass::Terminal),
    ("windows powershell", AppClass::Terminal),
    ("command prompt", AppClass::Terminal),
    ("mingw64:", AppClass::Terminal),
    ("mingw32:", AppClass::Terminal),
    ("veil — protected stream", AppClass::Veil),
    ("veil - protected stream", AppClass::Veil),
];

fn exe_table() -> &'static HashMap<&'static str, AppClass> {
    static TABLE: OnceLock<HashMap<&'static str, AppClass>> = OnceLock::new();
    TABLE.get_or_init(|| EXES.iter().chain(everyday::EXES).copied().collect())
}

/// Lowercase file name of an executable, without any directory.
fn exe_basename(exe: &str) -> String {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
    name.trim().to_ascii_lowercase()
}

/// Classify a window's app from its exe, class and title.
pub fn classify_app(app: &AppIdentity) -> AppClass {
    let exe = exe_basename(&app.exe);
    let title = app.title.trim().to_lowercase();

    if !exe.is_empty()
        && let Some(class) = classify_exe(&exe, &title)
    {
        return class;
    }
    // Unknown (portable, renamed) exe: fall back to the window class, then title.
    let class_name = app.class.trim().to_ascii_lowercase();
    if let Some((_, class)) = CLASSES.iter().find(|(c, _)| *c == class_name) {
        return *class;
    }
    classify_title(&title).unwrap_or(AppClass::Other)
}

/// Is this executable (any path or case) one of Veil's own programs?
pub fn is_veil_exe(exe: &str) -> bool {
    let exe = exe_basename(exe);
    !exe.is_empty() && exe_table().get(exe.as_str()) == Some(&AppClass::Veil)
}

fn classify_exe(exe: &str, title: &str) -> Option<AppClass> {
    // Steam Guard prompts and authenticator approvals mirrored by Phone Link
    // live inside general-purpose apps: decide by title.
    match exe {
        "steam.exe" | "steamwebhelper.exe" if title.contains("steam guard") => {
            return Some(AppClass::Authenticator);
        }
        "phoneexperiencehost.exe" | "yourphone.exe" | "crossdeviceresume.exe"
            if title.contains("authenticator") =>
        {
            return Some(AppClass::Authenticator);
        }
        _ => {}
    }
    if let Some(class) = exe_table().get(exe) {
        return Some(*class);
    }
    let stem = exe.strip_suffix(".exe").unwrap_or(exe);
    let stem = stem.strip_suffix("64").unwrap_or(stem);
    if JETBRAINS.contains(&stem) {
        return Some(AppClass::CodeEditor);
    }
    None
}

fn classify_title(title: &str) -> Option<AppClass> {
    if title.is_empty() {
        return None;
    }
    // Longest suffix first so "... - Visual Studio Code - Insiders" wins.
    let mut best: Option<(usize, AppClass)> = None;
    for (suffix, class) in TITLE_SUFFIXES {
        if title.ends_with(suffix) && best.is_none_or(|(len, _)| suffix.len() > len) {
            best = Some((suffix.len(), *class));
        }
    }
    if let Some((_, class)) = best {
        return Some(class);
    }
    TITLE_PREFIXES
        .iter()
        .find(|(prefix, _)| title.starts_with(prefix))
        .map(|(_, class)| *class)
}

/// Apps that draw full-screen, mostly transparent, click-through overlays.
/// Their windows must never count as covering what's beneath them.
const OVERLAY_EXES: &[&str] = &[
    "nvidia overlay.exe",
    "nvidia share.exe",
    "gamebar.exe",
    "gamebarftserver.exe",
    "overwolf.exe",
    "rtss.exe",
    "medal.exe",
    "obs-browser-page.exe",
    "powertoys.fancyzoneseditor.exe",
    "powertoys.fancyzones.exe",
    "powertoys.screenruler.exe",
    "powertoys.mousejumpui.exe",
    "screenclippinghost.exe",
];

const OVERLAY_CLASSES: &[&str] = &["cef-osc-widget"];

/// Does this window belong to a transparent overlay (game overlays, FPS
/// counters, snipping UI)? The policy ignores such windows for occlusion so a
/// see-through overlay can never "hide" content from Veil's rules.
pub fn is_overlay_app(app: &AppIdentity) -> bool {
    let exe = exe_basename(&app.exe);
    let class = app.class.trim().to_ascii_lowercase();
    OVERLAY_EXES.contains(&exe.as_str()) || OVERLAY_CLASSES.contains(&class.as_str())
}

/// Credential-ish file names, matched exactly (lowercase basename).
const CREDENTIAL_NAMES: &[&str] = &[
    ".env",
    ".envrc",
    "credentials",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    "id_ecdsa_sk",
    "id_ed25519_sk",
    ".npmrc",
    ".yarnrc",
    ".yarnrc.yml",
    ".pypirc",
    ".netrc",
    "_netrc",
    ".pgpass",
    ".git-credentials",
    ".dockercfg",
    ".htpasswd",
    ".vault-token",
    ".s3cfg",
    ".boto",
    "rclone.conf",
    "wallet.dat",
    "kubeconfig",
    "master.key",
    "shadow",
    "terraform.tfvars",
    "terraform.tfstate",
    "terraform.tfstate.backup",
    "authorized_keys",
];

/// Credential-ish file extensions (lowercase, with the dot).
const CREDENTIAL_EXTS: &[&str] = &[
    ".pem",
    ".key",
    ".p12",
    ".pfx",
    ".jks",
    ".keystore",
    ".ppk",
    ".kdbx",
    ".kdb",
    ".psafe3",
    ".1pux",
    ".opvault",
    ".tfvars",
    ".tfstate",
    ".ovpn",
    ".asc",
    ".gpg-key",
];

/// Extensions of config-like files where "secret"/"credential" in the name
/// means the file holds them. Source code (`password_reset.ts`) doesn't count.
const CONFIG_EXTS: &[&str] = &[
    "",
    ".json",
    ".yaml",
    ".yml",
    ".toml",
    ".ini",
    ".cfg",
    ".conf",
    ".config",
    ".env",
    ".txt",
    ".xml",
    ".properties",
    ".csv",
    ".plist",
    ".dat",
];

/// Example and template variants that are meant to be shared.
const SAFE_SUFFIXES: &[&str] = &[
    ".example",
    ".sample",
    ".template",
    ".tmpl",
    ".dist",
    ".defaults",
    ".pub",
    "-example",
    "_example",
];

/// Does this editor/terminal window title show a credential file
/// (.env, credentials.json, id_rsa, .npmrc, secrets.yaml...)?
pub fn title_shows_credential_file(title: &str) -> bool {
    let lower = title.to_lowercase();
    lower
        .split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '[' | ']'
                        | '('
                        | ')'
                        | '"'
                        | '\''
                        | '`'
                        | '|'
                        | '<'
                        | '>'
                        | ','
                        | '●'
                        | '•'
                        | '*'
                        | '—'
                        | '–'
                )
        })
        .any(token_is_credential_file)
}

fn token_is_credential_file(token: &str) -> bool {
    let token = token.trim_matches(|c: char| matches!(c, ':' | ';' | '-' | '~' | '!' | '?'));
    if token.is_empty() {
        return false;
    }
    // Path-based names first (".aws/credentials", ".docker/config.json").
    let normalized = token.replace('\\', "/");
    if normalized.contains(".docker/config.json")
        || normalized.contains(".kube/config")
        || normalized.contains(".aws/credentials")
        || normalized.contains(".ssh/id_")
    {
        return !SAFE_SUFFIXES.iter().any(|s| normalized.ends_with(s));
    }
    let base = normalized.rsplit('/').next().unwrap_or(&normalized);
    if base.is_empty() || SAFE_SUFFIXES.iter().any(|s| base.ends_with(s)) {
        return false;
    }
    if CREDENTIAL_NAMES.contains(&base) {
        return true;
    }
    // .env.local, .env.production, prod.env, app.env
    if base.starts_with(".env.") || (base.ends_with(".env") && base.len() > 4) {
        return true;
    }
    if CREDENTIAL_EXTS
        .iter()
        .any(|ext| base.ends_with(ext) && base.len() > ext.len())
    {
        return true;
    }
    if base.starts_with("client_secret") && base.ends_with(".json") {
        return true;
    }
    let (stem, ext) = match base.rfind('.') {
        Some(0) | None => (base, ""),
        Some(i) => (&base[..i], &base[i..]),
    };
    let sensitive_stem = [
        "secret",
        "credential",
        "password",
        "passwd",
        "service-account",
    ]
    .iter()
    .any(|w| stem.contains(w))
        || stem.starts_with("serviceaccount")
        || stem == "token"
        || stem == "auth";
    sensitive_stem && CONFIG_EXTS.contains(&ext)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SiteClass {
    /// Banking and payment sites: hidden as a whole page.
    Banking,
    /// Browser password pages (chrome://password-manager, about:logins...) and
    /// web password managers (vault.bitwarden.com...).
    PasswordPage,
    Other,
    // Everyday sites (see `everyday.rs`).
    /// Chat on the web: WhatsApp Web, Messenger, Instagram DMs, Telegram Web...
    Chat,
    /// Webmail: Gmail, Outlook on the web, Yahoo Mail, Proton Mail...
    Email,
    /// Game launcher and store sign-in and account pages.
    GameAccount,
    /// Account choosers and account pages that show who is signed in, and
    /// browser profile and sync pages.
    BrowserAccount,
}

/// A site rule: a domain (subdomains match) and, optionally, path fragments
/// that must appear in the URL path. An empty path list means the whole site.
struct SiteRule {
    domain: &'static str,
    class: SiteClass,
    paths: &'static [&'static str],
}

const fn bank(domain: &'static str) -> SiteRule {
    SiteRule {
        domain,
        class: SiteClass::Banking,
        paths: &[],
    }
}

const fn bank_paths(domain: &'static str, paths: &'static [&'static str]) -> SiteRule {
    SiteRule {
        domain,
        class: SiteClass::Banking,
        paths,
    }
}

const fn vault(domain: &'static str) -> SiteRule {
    SiteRule {
        domain,
        class: SiteClass::PasswordPage,
        paths: &[],
    }
}

const fn vault_paths(domain: &'static str, paths: &'static [&'static str]) -> SiteRule {
    SiteRule {
        domain,
        class: SiteClass::PasswordPage,
        paths,
    }
}

const SITES: &[SiteRule] = &[
    // Web password managers
    vault("vault.bitwarden.com"),
    vault("vault.bitwarden.eu"),
    vault("my.1password.com"),
    vault("my.1password.eu"),
    vault("my.1password.ca"),
    vault("passwords.google.com"),
    vault("passwords.google"),
    vault("app.dashlane.com"),
    vault("app.nordpass.com"),
    vault("pass.proton.me"),
    vault("online.roboform.com"),
    vault("vault.zoho.com"),
    vault("vault.zoho.eu"),
    vault_paths("lastpass.com", &["/vault", "/acctsiframe"]),
    vault_paths("keepersecurity.com", &["/vault"]),
    vault_paths("keepersecurity.eu", &["/vault"]),
    vault_paths("account.live.com", &["/password"]),
    // Australia
    bank("commbank.com.au"),
    bank("westpac.com.au"),
    bank("anz.com.au"),
    bank("anz.com"),
    bank("nab.com.au"),
    bank("stgeorge.com.au"),
    bank("banksa.com.au"),
    bank("bankofmelbourne.com.au"),
    bank("bankwest.com.au"),
    bank("ing.com.au"),
    bank("macquarie.com.au"),
    bank("suncorp.com.au"),
    bank("suncorpbank.com.au"),
    bank("bendigobank.com.au"),
    bank("boq.com.au"),
    bank("ubank.com.au"),
    bank("up.com.au"),
    bank("amp.com.au"),
    bank("hsbc.com.au"),
    bank("citibank.com.au"),
    bank("mebank.com.au"),
    bank("beyondbank.com.au"),
    bank("heritage.com.au"),
    bank("hpb.com.au"),
    bank("newcastlepermanent.com.au"),
    bank("greater.com.au"),
    bank("peopleschoice.com.au"),
    bank("tmbank.com.au"),
    bank("bankaust.com.au"),
    bank("mystate.com.au"),
    bank("auswidebank.com.au"),
    bank("judo.bank"),
    bank("afterpay.com"),
    bank("zip.co"),
    bank("coinspot.com.au"),
    bank("swyftx.com"),
    bank("coinjar.com"),
    bank("btcmarkets.net"),
    bank("independentreserve.com"),
    // United States
    bank("chase.com"),
    bank("bankofamerica.com"),
    bank("wellsfargo.com"),
    bank("citi.com"),
    bank("citibank.com"),
    bank("capitalone.com"),
    bank("usbank.com"),
    bank("pnc.com"),
    bank("tdbank.com"),
    bank("truist.com"),
    bank("schwab.com"),
    bank("fidelity.com"),
    bank("vanguard.com"),
    bank("ally.com"),
    bank("discover.com"),
    bank("americanexpress.com"),
    bank("sofi.com"),
    bank("chime.com"),
    bank("navyfederal.org"),
    bank("usaa.com"),
    bank("regions.com"),
    bank("citizensbank.com"),
    bank("53.com"),
    bank("keybank.com"),
    bank("huntington.com"),
    bank("mtb.com"),
    bank("santanderbank.com"),
    bank("synchrony.com"),
    bank("mysynchrony.com"),
    bank("marcus.com"),
    bank("morganstanley.com"),
    bank("etrade.com"),
    bank("robinhood.com"),
    bank("venmo.com"),
    bank("cash.app"),
    bank("zellepay.com"),
    bank("wealthfront.com"),
    bank("betterment.com"),
    bank("merrilledge.com"),
    bank("becu.org"),
    bank("penfed.org"),
    bank("varomoney.com"),
    bank("affirm.com"),
    bank("mercury.com"),
    bank("brex.com"),
    bank("gemini.com"),
    // United Kingdom
    bank("barclays.co.uk"),
    bank("hsbc.co.uk"),
    bank("lloydsbank.com"),
    bank("lloydsbank.co.uk"),
    bank("natwest.com"),
    bank("rbs.co.uk"),
    bank("santander.co.uk"),
    bank("halifax.co.uk"),
    bank("halifax-online.co.uk"),
    bank("nationwide.co.uk"),
    bank("tsb.co.uk"),
    bank("monzo.com"),
    bank("starlingbank.com"),
    bank("metrobankonline.co.uk"),
    bank("firstdirect.com"),
    bank("bankofscotland.co.uk"),
    bank("co-operativebank.co.uk"),
    bank("virginmoney.com"),
    bank("tescobank.com"),
    bank("chase.co.uk"),
    bank("kroo.com"),
    bank("ulsterbank.co.uk"),
    bank("mbna.co.uk"),
    bank("coventrybuildingsociety.co.uk"),
    bank("skipton.co.uk"),
    bank("americanexpress.co.uk"),
    // Canada
    bank("rbcroyalbank.com"),
    bank("rbc.com"),
    bank("td.com"),
    bank("scotiabank.com"),
    bank("bmo.com"),
    bank("cibc.com"),
    bank("nbc.ca"),
    bank("desjardins.com"),
    bank("tangerine.ca"),
    bank("simplii.com"),
    bank("eqbank.ca"),
    bank("atb.com"),
    bank("wealthsimple.com"),
    bank("koho.ca"),
    bank("pcfinancial.ca"),
    bank("hsbc.ca"),
    bank("laurentianbank.ca"),
    bank("vancity.com"),
    bank("coastcapitalsavings.com"),
    bank("meridiancu.ca"),
    bank("questrade.com"),
    // Europe
    bank("ing.de"),
    bank("ing.nl"),
    bank("ing.be"),
    bank("ing.es"),
    bank("ing.it"),
    bank("ing.pl"),
    bank("deutsche-bank.de"),
    bank("commerzbank.de"),
    bank("sparkasse.de"),
    bank("dkb.de"),
    bank("comdirect.de"),
    bank("postbank.de"),
    bank("consorsbank.de"),
    bank("n26.com"),
    bank("bunq.com"),
    bank("abnamro.nl"),
    bank("rabobank.nl"),
    bank("asnbank.nl"),
    bank("snsbank.nl"),
    bank("triodos.nl"),
    bank("bnpparibas.fr"),
    bank("mabanque.bnpparibas"),
    bank("societegenerale.fr"),
    bank("credit-agricole.fr"),
    bank("labanquepostale.fr"),
    bank("boursobank.com"),
    bank("boursorama.com"),
    bank("lcl.fr"),
    bank("caisse-epargne.fr"),
    bank("creditmutuel.fr"),
    bank("santander.es"),
    bank("bbva.es"),
    bank("bbva.com"),
    bank("caixabank.es"),
    bank("bancsabadell.com"),
    bank("bankinter.com"),
    bank("intesasanpaolo.com"),
    bank("unicredit.it"),
    bank("fineco.it"),
    bank("nordea.com"),
    bank("nordea.fi"),
    bank("nordea.se"),
    bank("nordea.dk"),
    bank("nordea.no"),
    bank("danskebank.dk"),
    bank("danskebank.com"),
    bank("swedbank.se"),
    bank("seb.se"),
    bank("handelsbanken.se"),
    bank("dnb.no"),
    bank("op.fi"),
    bank("kbc.be"),
    bank("belfius.be"),
    bank("bnpparibasfortis.be"),
    bank("ubs.com"),
    bank("credit-suisse.com"),
    bank("postfinance.ch"),
    bank("raiffeisen.ch"),
    bank("raiffeisen.at"),
    bank("bawag.at"),
    bank("george.sparkasse.at"),
    bank("aib.ie"),
    bank("bankofireland.com"),
    bank("ptsb.ie"),
    bank("millenniumbcp.pt"),
    bank("cgd.pt"),
    bank("mbank.pl"),
    bank("pkobp.pl"),
    bank("ipko.pl"),
    bank("pekao.com.pl"),
    bank("vivid.money"),
    bank("traderepublic.com"),
    bank("scalable.capital"),
    bank("klarna.com"),
    bank("paysera.com"),
    bank("bitpanda.com"),
    bank("bitstamp.net"),
    bank("bitvavo.com"),
    // New Zealand
    bank("anz.co.nz"),
    bank("asb.co.nz"),
    bank("bnz.co.nz"),
    bank("westpac.co.nz"),
    bank("kiwibank.co.nz"),
    bank("tsb.co.nz"),
    bank("co-operativebank.co.nz"),
    bank("heartland.co.nz"),
    bank("rabobank.co.nz"),
    bank("sbs.net.nz"),
    // Payments and money apps
    bank("paypal.com"),
    bank("wise.com"),
    bank("transferwise.com"),
    bank("revolut.com"),
    bank("dashboard.stripe.com"),
    bank("connect.stripe.com"),
    bank("pay.google.com"),
    bank("payoneer.com"),
    bank("skrill.com"),
    bank("neteller.com"),
    bank("remitly.com"),
    bank("westernunion.com"),
    bank("worldremit.com"),
    bank("airwallex.com"),
    bank("manage.gocardless.com"),
    bank("go.xero.com"),
    bank("qbo.intuit.com"),
    bank_paths("squareup.com", &["/dashboard"]),
    bank("app.squareup.com"),
    bank("app.ramp.com"),
    bank("vendors.paddle.com"),
    // Crypto exchanges: account, wallet and balance pages
    bank("accounts.binance.com"),
    bank_paths("binance.com", &["/my/", "/wallet", "/assets"]),
    bank("accounts.coinbase.com"),
    bank_paths(
        "coinbase.com",
        &[
            "/home",
            "/accounts",
            "/portfolio",
            "/assets",
            "/transactions",
            "/settings",
            "/advanced-trade",
        ],
    ),
    bank("pro.kraken.com"),
    bank_paths("kraken.com", &["/u/"]),
    bank_paths("crypto.com", &["/exchange", "/app"]),
    bank_paths("okx.com", &["/balance", "/account", "/assets"]),
    bank_paths("bybit.com", &["/user/", "/assets"]),
    bank_paths("kucoin.com", &["/assets", "/account"]),
    bank("exchange.gemini.com"),
    bank("uphold.com"),
    bank_paths("bitfinex.com", &["/wallet", "/account"]),
];

/// Browser extension pages of password managers and crypto wallets
/// (Chromium store ids; Firefox ids are random per install).
const EXTENSION_IDS: &[(&str, SiteClass)] = &[
    ("nngceckbapebfimnlniiiahkandclblb", SiteClass::PasswordPage), // Bitwarden
    ("jbkfoedolllekgbhcbcoahefnbanhhlh", SiteClass::PasswordPage), // Bitwarden (Edge)
    ("aeblfdkhhhdcdjpifhhbdiojplfjncoa", SiteClass::PasswordPage), // 1Password
    ("hdokiejnpimakedhajhdlcegeplioahd", SiteClass::PasswordPage), // LastPass
    ("fdjamakpfbbddfjaooikfcpapjohcfmg", SiteClass::PasswordPage), // Dashlane
    ("fooolghllnmhmmndgjiamiiodkpenpbb", SiteClass::PasswordPage), // NordPass
    ("ghmbeldphafepmbegfdlkpapadhbakde", SiteClass::PasswordPage), // Proton Pass
    ("bfogiafebfohielmmehodmfbbebbbpei", SiteClass::PasswordPage), // Keeper
    ("pnlccmojcmeohlpggmfnbbiapkmbliob", SiteClass::PasswordPage), // RoboForm
    ("oboonakemofpalcgghocfoadofidjkkk", SiteClass::PasswordPage), // KeePassXC-Browser
    ("nkbihfbeogaeaoehlefnkodbefgpgknn", SiteClass::Banking),      // MetaMask
    ("bfnaelmomeimhlpmgjnjophhpkkoljpa", SiteClass::Banking),      // Phantom
    ("hnfanknocfeofbddgcijnmhnfnkdnaad", SiteClass::Banking),      // Coinbase Wallet
    ("acmacodkjbdgmoleebolmdjonilkdbch", SiteClass::Banking),      // Rabby
];

/// Internal browser pages (any chromium-style scheme: chrome://, edge://,
/// brave://, opera://, vivaldi://...): path prefixes after the scheme.
const INTERNAL_PASSWORD_PAGES: &[&str] = &[
    "password-manager",
    "passwords",
    "settings/passwords",
    "settings/autofill",
    "settings/payments",
    "settings/addresses",
    "settings/personalinfo",
    "settings/profiles/personalinfo",
    "wallet",
];

fn site_table() -> &'static HashMap<&'static str, Vec<&'static SiteRule>> {
    static TABLE: OnceLock<HashMap<&'static str, Vec<&'static SiteRule>>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut map: HashMap<&'static str, Vec<&'static SiteRule>> = HashMap::new();
        for rule in SITES.iter().chain(everyday::SITES) {
            map.entry(rule.domain).or_default().push(rule);
        }
        map
    })
}

/// Split a URL into (scheme, host, path), all lowercase. Host has no
/// userinfo, port or leading "www.". Works for scheme-less URLs as UI
/// Automation often reports them ("netbank.example.com/login").
fn split_url(url: &str) -> (Option<String>, String, String) {
    let lower = url.trim().to_lowercase();
    let (scheme, rest) = match lower.find("://") {
        Some(i) => (Some(lower[..i].to_string()), &lower[i + 3..]),
        None => match lower.strip_prefix("about:") {
            Some(rest) => (Some("about".to_string()), rest),
            None => (None, lower.as_str()),
        },
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let after = &rest[end..];
    let path_end = after.find(['?', '#']).unwrap_or(after.len());
    let path = after[..path_end].to_string();
    let host = authority.rsplit('@').next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("");
    let host = host
        .trim_start_matches("www.")
        .trim_end_matches('.')
        .to_string();
    (scheme, host, path)
}

/// Classify a page URL.
pub fn classify_url(url: &str) -> SiteClass {
    let (scheme, host, path) = split_url(url);
    match scheme.as_deref() {
        Some("about") => {
            let page = url.trim().to_lowercase();
            if page.starts_with("about:logins") {
                return SiteClass::PasswordPage;
            }
            if page.starts_with("about:preferences#sync") || page.starts_with("about:profiles") {
                return SiteClass::BrowserAccount;
            }
            return SiteClass::Other;
        }
        Some("chrome-extension") | Some("extension") | Some("moz-extension") => {
            return EXTENSION_IDS
                .iter()
                .find(|(id, _)| *id == host)
                .map(|(_, class)| *class)
                .unwrap_or(SiteClass::Other);
        }
        Some(s) if !matches!(s, "http" | "https" | "ftp" | "file" | "view-source") => {
            // chrome://, edge://, brave://, opera://, vivaldi://...
            let page = format!("{host}{path}");
            if s == "brave" && page.starts_with("wallet") {
                // Brave's built-in crypto wallet: balances and recovery phrase.
                return SiteClass::Banking;
            }
            if INTERNAL_PASSWORD_PAGES.iter().any(|p| page.starts_with(p)) {
                return SiteClass::PasswordPage;
            }
            if everyday::INTERNAL_ACCOUNT_PAGES
                .iter()
                .any(|p| page.starts_with(p))
            {
                return SiteClass::BrowserAccount;
            }
            return SiteClass::Other;
        }
        _ => {}
    }
    if host.is_empty() {
        return SiteClass::Other;
    }
    let table = site_table();
    let mut candidate: &str = &host;
    loop {
        if let Some(rules) = table.get(candidate) {
            for rule in rules {
                if rule.paths.is_empty() || rule.paths.iter().any(|p| path.contains(p)) {
                    return rule.class;
                }
            }
        }
        match candidate.find('.') {
            Some(i) => candidate = &candidate[i + 1..],
            None => break,
        }
    }
    SiteClass::Other
}

/// Does `url`'s host equal or sit under one of `domains` (already normalized)?
pub fn url_matches_domains(url: &str, domains: &[String]) -> bool {
    let host = crate::config::normalize_domain(url);
    domains
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(exe: &str, class: &str, title: &str) -> AppIdentity {
        AppIdentity {
            exe: exe.into(),
            title: title.into(),
            class: class.into(),
        }
    }

    #[test]
    fn exe_tables_have_no_duplicates() {
        let mut seen = std::collections::HashSet::new();
        for (exe, _) in EXES.iter().chain(everyday::EXES) {
            assert!(seen.insert(*exe), "duplicate exe {exe}");
            assert_eq!(*exe, exe.to_ascii_lowercase());
            assert!(exe.ends_with(".exe"));
        }
    }

    #[test]
    fn classifies_by_exe() {
        let cases = [
            ("1Password.exe", AppClass::PasswordManager),
            ("1password.exe", AppClass::PasswordManager),
            (
                "C:\\Program Files\\Bitwarden\\Bitwarden.exe",
                AppClass::PasswordManager,
            ),
            ("KeePassXC.exe", AppClass::PasswordManager),
            ("Authy Desktop.exe", AppClass::Authenticator),
            ("WinAuth.exe", AppClass::Authenticator),
            ("chrome.exe", AppClass::Browser),
            ("msedge.exe", AppClass::Browser),
            ("firefox.exe", AppClass::Browser),
            ("zen.exe", AppClass::Browser),
            ("WindowsTerminal.exe", AppClass::Terminal),
            ("pwsh.exe", AppClass::Terminal),
            ("mintty.exe", AppClass::Terminal),
            ("Code.exe", AppClass::CodeEditor),
            ("Code - Insiders.exe", AppClass::CodeEditor),
            ("Cursor.exe", AppClass::CodeEditor),
            ("idea64.exe", AppClass::CodeEditor),
            ("pycharm64.exe", AppClass::CodeEditor),
            ("rustrover64.exe", AppClass::CodeEditor),
            ("webstorm.exe", AppClass::CodeEditor),
            ("studio64.exe", AppClass::CodeEditor),
            ("notepad++.exe", AppClass::CodeEditor),
            ("Discord.exe", AppClass::Discord),
            ("DiscordPTB.exe", AppClass::Discord),
            ("DiscordCanary.exe", AppClass::Discord),
            ("DiscordDevelopment.exe", AppClass::Discord),
            ("veil-engine.exe", AppClass::Veil),
            ("Veil.exe", AppClass::Veil),
            ("spotify.exe", AppClass::Other),
        ];
        for (exe, want) in cases {
            assert_eq!(classify_app(&app(exe, "", "")), want, "{exe}");
        }
    }

    #[test]
    fn classifies_by_title_inside_general_apps() {
        assert_eq!(
            classify_app(&app(
                "steam.exe",
                "",
                "Steam Guard - Computer Authorization"
            )),
            AppClass::Authenticator
        );
        assert_eq!(
            classify_app(&app("steam.exe", "", "Steam")),
            AppClass::GameLauncher
        );
        assert_eq!(
            classify_app(&app(
                "PhoneExperienceHost.exe",
                "",
                "Microsoft Authenticator"
            )),
            AppClass::Authenticator
        );
    }

    #[test]
    fn falls_back_to_class_then_title() {
        assert_eq!(
            classify_app(&app("", "ConsoleWindowClass", "")),
            AppClass::Terminal
        );
        assert_eq!(
            classify_app(&app("unknown.exe", "CASCADIA_HOSTING_WINDOW_CLASS", "")),
            AppClass::Terminal
        );
        assert_eq!(
            classify_app(&app(
                "portable.exe",
                "Chrome_WidgetWin_1",
                "main.rs - veil - Visual Studio Code - Insiders"
            )),
            AppClass::CodeEditor
        );
        assert_eq!(
            classify_app(&app("kp.exe", "", "Passwords.kdbx - KeePass")),
            AppClass::PasswordManager
        );
        // A known exe is never reclassified by its title.
        assert_eq!(
            classify_app(&app(
                "chrome.exe",
                "",
                "Bitwarden Web Vault - Google Chrome"
            )),
            AppClass::Browser
        );
        assert_eq!(
            classify_app(&app("x.exe", "", "Veil — Protected Stream")),
            AppClass::Veil
        );
    }

    #[test]
    fn veil_programs_by_exe() {
        for exe in [
            "Veil.exe",
            r"C:\Users\x\AppData\Local\Veil\app\veil-engine.exe",
            "veil-app.exe",
            "VeilSetup.exe",
        ] {
            assert!(is_veil_exe(exe), "{exe}");
        }
        for exe in ["", "veiled.exe", "chrome.exe", "discord.exe"] {
            assert!(!is_veil_exe(exe), "{exe}");
        }
    }

    #[test]
    fn overlay_apps() {
        assert!(is_overlay_app(&app("NVIDIA Overlay.exe", "", "")));
        assert!(is_overlay_app(&app("x.exe", "CEF-OSC-WIDGET", "")));
        assert!(!is_overlay_app(&app("chrome.exe", "", "")));
    }

    #[test]
    fn credential_titles() {
        let yes = [
            "● .env - myproject - Visual Studio Code",
            ".env.local - app - Cursor",
            "prod.env - Notepad",
            "*credentials.json - Notepad",
            "C:\\Users\\me\\.ssh\\id_rsa - Notepad++",
            "id_ed25519 (~/.ssh) - VIM",
            "secrets.yaml — Zed",
            "[.npmrc] - Sublime Text",
            "nano ~/.aws/credentials",
            "vim .pypirc",
            "server.pem - Visual Studio Code",
            "Passwords.kdbx - KeePass",
            "client_secret_1234.apps.googleusercontent.com.json - Notepad",
            "service-account.json - project - Visual Studio Code",
            "terraform.tfvars - infra - Visual Studio Code",
            "wallet.dat - Notepad++",
            ".git-credentials - Notepad",
        ];
        for t in yes {
            assert!(title_shows_credential_file(t), "{t}");
        }
        let no = [
            "main.rs - veil - Visual Studio Code",
            "Environment variables",
            ".env.example - myproject - Visual Studio Code",
            "id_rsa.pub - Notepad",
            "password_reset.ts - web - Visual Studio Code",
            "secret_santa.py - Visual Studio Code",
            "README.md - Notepad++",
            "Windows PowerShell",
            "keyboard.json - Notepad",
            "",
        ];
        for t in no {
            assert!(!title_shows_credential_file(t), "{t}");
        }
    }

    #[test]
    fn classifies_urls() {
        let password = [
            "chrome://password-manager/passwords",
            "chrome://settings/passwords",
            "edge://wallet/passwords",
            "edge://settings/passwords",
            "brave://password-manager",
            "opera://settings/passwords",
            "about:logins",
            "https://vault.bitwarden.com/#/vault",
            "https://my.1password.com/vaults",
            "passwords.google.com",
            "https://lastpass.com/vault/",
            "chrome-extension://nngceckbapebfimnlniiiahkandclblb/popup/index.html",
        ];
        for u in password {
            assert_eq!(classify_url(u), SiteClass::PasswordPage, "{u}");
        }
        let banking = [
            "https://www.netbank.commbank.com.au/netbank/bankmain",
            "https://banking.westpac.com.au/wbc/banking/handler",
            "https://secure.chase.com/web/auth/dashboard",
            "https://www.paypal.com/myaccount/summary",
            "https://wise.com/home",
            "https://app.monzo.com/",
            "https://dashboard.stripe.com/payments",
            "https://www.coinbase.com/home",
            "https://www.binance.com/en/my/wallet/account/main",
            "https://secure.anz.co.nz/IBCS/service/home",
            "https://online.td.com/waw/ezw/webbanking",
            "https://www.barclays.co.uk/",
            "https://banking.ing.de/app/",
            "user:pw@revolut.com:443/app",
        ];
        for u in banking {
            assert_eq!(classify_url(u), SiteClass::Banking, "{u}");
        }
        let other = [
            "https://stripe.com/docs/api",
            "https://www.coinbase.com/price/bitcoin",
            "https://www.binance.com/en/markets",
            "https://github.com/",
            "https://notchase.com/",
            "chrome://settings/appearance",
            "about:preferences",
            "https://lastpass.com/pricing",
            "",
        ];
        for u in other {
            assert_eq!(classify_url(u), SiteClass::Other, "{u}");
        }
    }

    #[test]
    fn classifies_everyday_apps() {
        let cases = [
            ("WhatsApp.exe", AppClass::Chat),
            ("WhatsApp.Root.exe", AppClass::Chat),
            ("Telegram.exe", AppClass::Chat),
            ("Signal.exe", AppClass::Chat),
            ("Messenger.exe", AppClass::Chat),
            ("OUTLOOK.EXE", AppClass::Email),
            ("olk.exe", AppClass::Email),
            ("HxOutlook.exe", AppClass::Email),
            ("thunderbird.exe", AppClass::Email),
            ("PhoneExperienceHost.exe", AppClass::PhoneMirror),
            ("scrcpy.exe", AppClass::PhoneMirror),
            ("steam.exe", AppClass::GameLauncher),
            ("EpicGamesLauncher.exe", AppClass::GameLauncher),
            ("RiotClientUxRender.exe", AppClass::GameLauncher),
            ("Battle.net.exe", AppClass::GameLauncher),
            ("EADesktop.exe", AppClass::GameLauncher),
            ("upc.exe", AppClass::GameLauncher),
        ];
        for (exe, want) in cases {
            assert_eq!(classify_app(&app(exe, "", "")), want, "{exe}");
        }
        // The authenticator mirrored by Phone Link is still an authenticator.
        assert_eq!(
            classify_app(&app(
                "PhoneExperienceHost.exe",
                "",
                "Microsoft Authenticator"
            )),
            AppClass::Authenticator
        );
    }

    #[test]
    fn classifies_everyday_sites() {
        let cases = [
            ("https://web.whatsapp.com/", SiteClass::Chat),
            ("https://www.messenger.com/t/123", SiteClass::Chat),
            ("https://www.facebook.com/messages/t/123", SiteClass::Chat),
            ("https://www.instagram.com/direct/t/123/", SiteClass::Chat),
            ("https://web.telegram.org/a/#12345", SiteClass::Chat),
            ("https://mail.google.com/mail/u/0/#inbox", SiteClass::Email),
            ("https://outlook.live.com/mail/0/", SiteClass::Email),
            ("https://outlook.office.com/mail/inbox", SiteClass::Email),
            ("https://mail.proton.me/u/0/inbox", SiteClass::Email),
            (
                "https://store.steampowered.com/account/",
                SiteClass::GameAccount,
            ),
            (
                "https://www.epicgames.com/account/personal",
                SiteClass::GameAccount,
            ),
            ("https://account.riotgames.com/", SiteClass::GameAccount),
            ("https://account.battle.net/details", SiteClass::GameAccount),
            (
                "https://myaccount.ea.com/cp-ui/aboutme/index",
                SiteClass::GameAccount,
            ),
            (
                "https://account.ubisoft.com/en-GB/account-information",
                SiteClass::GameAccount,
            ),
            (
                "https://accounts.google.com/AccountChooser",
                SiteClass::BrowserAccount,
            ),
            (
                "https://myaccount.google.com/personal-info",
                SiteClass::BrowserAccount,
            ),
            ("chrome://settings/people", SiteClass::BrowserAccount),
            ("edge://settings/profiles", SiteClass::BrowserAccount),
            ("chrome://profile-picker", SiteClass::BrowserAccount),
            ("about:preferences#sync", SiteClass::BrowserAccount),
            ("https://www.instagram.com/", SiteClass::Other),
            ("https://outlook.live.com/calendar/0/", SiteClass::Other),
            ("https://store.steampowered.com/app/570/", SiteClass::Other),
            ("https://www.whatsapp.com/download", SiteClass::Other),
            ("https://discord.com/channels/1234/5678", SiteClass::Other),
            (
                "edge://settings/profiles/personalinfo",
                SiteClass::PasswordPage,
            ),
        ];
        for (url, want) in cases {
            assert_eq!(classify_url(url), want, "{url}");
        }
    }

    #[test]
    fn domain_list_matches() {
        let domains = vec!["mybank.com".to_string()];
        assert!(url_matches_domains("https://login.mybank.com/x", &domains));
        assert!(url_matches_domains("mybank.com", &domains));
        assert!(!url_matches_domains("https://notmybank.com", &domains));
    }
}
