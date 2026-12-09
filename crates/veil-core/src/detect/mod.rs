//! Text detectors: find private things in text and say where they are.
//!
//! Two entry points:
//! - [`DetectorSet::scan`] for a plain string (clipboard, DOM text, UIA values).
//! - [`DetectorSet::scan_layout`] for OCR output: words with screen rects.
//!   Multi-line things (PEM keys, seed phrases, street addresses) are found by
//!   scanning the joined lines and mapped back to one rect per line touched.
//!
//! Every detector has a stable id (see [`DETECTORS`]), a category and a
//! confidence model: checksums and nearby labels raise confidence, ambiguity
//! (dates vs phones, versions vs IPs, order numbers vs cards) lowers it. The
//! full list and the rules are in docs/detection.md.
//!
//! Cost: one ASCII-lowercased copy of the text, one Aho-Corasick pass for
//! literal triggers (token prefixes, labels), and only the regexes whose
//! triggers or byte classes (digits, '@', ':') are present.

mod checksum;
mod context;
mod fold;
pub mod layout;
mod links;
mod money;
pub mod paste;
mod personal;
mod secrets;
mod seed;
mod twofa;
pub mod vault;
mod words;
// Second detector pass (recovery codes, birth dates, usernames in paths,
// wallets, more cloud keys, connection strings, SSH public keys, games).
mod cloud;
mod coding;
mod gaming;
mod identity;
mod recovery;
mod wallet;
mod wallet_check;

pub use layout::{LayoutDetection, OcrLine, OcrWord, TextLayout};
pub use paste::{MAX_PASTE_BYTES, PASTE_CATEGORIES, PasteGuard};
pub use vault::VaultMatcher;

use std::sync::Arc;

use crate::apps::{self, AppClass};
use crate::category::Category;
use crate::config::Config;
use crate::scene::AppIdentity;

use context::Scan;

/// Confidence kept by a match that only appears once OCR look-alike letters
/// are read as digits.
const OCR_DIGIT_FOLD_FACTOR: f32 = 0.9;

/// One match inside a string. `range` is a byte range into the scanned text.
/// Detections never leave veil-core with their text: callers only keep the
/// range (to map to rects) and the category.
#[derive(Debug, Clone, PartialEq)]
pub struct Detection {
    pub range: std::ops::Range<usize>,
    pub category: Category,
    pub confidence: f32,
    /// Stable id of the detector that fired, e.g. "email", "github_token".
    pub detector: &'static str,
}

/// Where the text came from: affects which detectors run and how strict they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextOrigin {
    #[default]
    Ocr,
    Uia,
    DiscordDom,
    Clipboard,
}

/// Coarse class of the app showing the text (see `crate::apps`).
#[derive(Clone, Default)]
pub struct TextContext<'a> {
    pub origin: TextOrigin,
    pub app: Option<&'a AppIdentity>,
    /// Terminal or code editor: run secret detectors in "printed secrets" mode
    /// (KEY=value lines, high-entropy tokens).
    pub code_like: bool,
}

impl std::fmt::Debug for TextContext<'_> {
    // The app's window title can be private: never print it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextContext")
            .field("origin", &self.origin)
            .field("app", &self.app.map(|_| "<app>"))
            .field("code_like", &self.code_like)
            .finish()
    }
}

/// A detector's stable id and the category it reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectorInfo {
    pub id: &'static str,
    pub category: Category,
}

const fn info(id: &'static str, category: Category) -> DetectorInfo {
    DetectorInfo { id, category }
}

/// Every detector. Ids are stable: settings, stats and tests refer to them.
pub const DETECTORS: &[DetectorInfo] = &[
    info("discord_token", Category::ApiKey),
    info("discord_webhook", Category::ApiKey),
    info("github_token", Category::ApiKey),
    info("openai_key", Category::ApiKey),
    info("anthropic_key", Category::ApiKey),
    info("stripe_key", Category::ApiKey),
    info("aws_access_key", Category::ApiKey),
    info("aws_secret", Category::ApiKey),
    info("google_api_key", Category::ApiKey),
    info("slack_token", Category::ApiKey),
    info("slack_webhook", Category::ApiKey),
    info("twilio", Category::ApiKey),
    info("sendgrid", Category::ApiKey),
    info("npm_token", Category::ApiKey),
    info("jwt", Category::ApiKey),
    info("auth_header", Category::ApiKey),
    info("generic_secret_assignment", Category::ApiKey),
    info("pem_private_key", Category::PrivateKey),
    info("openssh_private_key", Category::PrivateKey),
    info("putty_key", Category::PrivateKey),
    info("age_secret_key", Category::PrivateKey),
    info("bip39_phrase", Category::SeedPhrase),
    info("otp_code", Category::TwoFactorCode),
    info("steam_guard", Category::TwoFactorCode),
    info("password_assignment", Category::Password),
    info("url_credentials", Category::Password),
    info("email", Category::Email),
    info("phone", Category::Phone),
    info("street_address", Category::StreetAddress),
    info("ipv4", Category::IpAddress),
    info("ipv6", Category::IpAddress),
    info("card_number", Category::PaymentCard),
    info("card_expiry", Category::PaymentCard),
    info("card_cvv", Category::PaymentCard),
    info("iban", Category::BankAccount),
    info("au_bsb_account", Category::BankAccount),
    info("us_routing", Category::BankAccount),
    info("uk_sort_code", Category::BankAccount),
    info("nz_bank_account", Category::BankAccount),
    info("account_number", Category::BankAccount),
    info("personal_word", Category::PersonalWord),
    // Second detector pass.
    info("recovery_codes", Category::RecoveryCode),
    info("bitlocker_key", Category::RecoveryCode),
    info("onepassword_secret_key", Category::RecoveryCode),
    info("date_of_birth", Category::DateOfBirth),
    info("user_path", Category::WindowsUsername),
    info("btc_address", Category::CryptoWallet),
    info("eth_address", Category::CryptoWallet),
    info("sol_address", Category::CryptoWallet),
    info("xmr_address", Category::CryptoWallet),
    info("ltc_address", Category::CryptoWallet),
    info("doge_address", Category::CryptoWallet),
    info("trx_address", Category::CryptoWallet),
    info("xrp_address", Category::CryptoWallet),
    info("bch_address", Category::CryptoWallet),
    info("ada_address", Category::CryptoWallet),
    info("wallet_balance", Category::CryptoWallet),
    info("database_url", Category::ConnectionString),
    info("jdbc_url", Category::ConnectionString),
    info("kv_connection_string", Category::ConnectionString),
    info("azure_client_secret", Category::ApiKey),
    info("azure_sas_token", Category::ApiKey),
    info("azure_storage_key", Category::ApiKey),
    info("gcp_service_account", Category::ApiKey),
    info("google_oauth", Category::ApiKey),
    info("firebase_fcm_key", Category::ApiKey),
    info("supabase_key", Category::ApiKey),
    info("mailgun_key", Category::ApiKey),
    info("digitalocean_token", Category::ApiKey),
    info("cloudflare_token", Category::ApiKey),
    info("heroku_key", Category::ApiKey),
    info("gitlab_token", Category::ApiKey),
    info("huggingface_token", Category::ApiKey),
    info("shopify_token", Category::ApiKey),
    info("pypi_token", Category::ApiKey),
    info("docker_token", Category::ApiKey),
    info("telegram_bot_token", Category::ApiKey),
    info("databricks_token", Category::ApiKey),
    info("square_token", Category::ApiKey),
    info("fivem_license_key", Category::ApiKey),
    info("vendor_token", Category::ApiKey),
    info("ssh_public_key", Category::SshPublicKey),
    info("cfx_join", Category::GameServer),
    info("connect_command", Category::GameServer),
    info("steam_connect", Category::GameServer),
    info("minecraft_server", Category::GameServer),
    info("server_password", Category::GameServer),
    info("lobby_code", Category::LobbyCode),
    info("roblox_private_server", Category::LobbyCode),
    info("steam_lobby", Category::LobbyCode),
    info("private_link", Category::PrivateLink),
    info("vault_secret", Category::VaultSecret),
];

/// All detectors, built once from the config (rebuild when config changes).
///
/// Holds the user's personal words and never-hide list (and, with
/// [`with_vault`](Self::with_vault), the secrets vault), so it deliberately
/// has no `Debug` impl.
pub struct DetectorSet {
    min_confidence: f32,
    disabled: Vec<Category>,
    personal: Option<words::PersonalWords>,
    never_hide: Option<words::NeverHide>,
    vault: Option<Arc<VaultMatcher>>,
}

impl DetectorSet {
    pub fn new(config: &Config) -> Self {
        let disabled = Category::ALL
            .iter()
            .copied()
            .filter(|&c| !config.category_enabled(c))
            .collect();
        Self {
            min_confidence: config.strictness.min_confidence(),
            disabled,
            personal: words::PersonalWords::new(&config.personal_words),
            never_hide: words::NeverHide::new(&config.never_hide),
            vault: None,
        }
    }

    /// Like [`new`](Self::new), but also reports finds in the "not sure"
    /// band just below the strictness threshold (`Config::cover_floor`),
    /// for the screen: the policy covers them as not sure and the engine
    /// may ask about them. Their confidence says which they are
    /// (`Config::is_not_sure`). The paste guard and everything else that
    /// wants sure finds only uses [`new`](Self::new).
    pub fn with_not_sure(config: &Config) -> Self {
        Self {
            min_confidence: config.cover_floor(),
            ..Self::new(config)
        }
    }

    /// Also look for the values in the secrets vault (`vault_secret`). An
    /// empty vault is the same as none.
    pub fn with_vault(mut self, vault: Option<Arc<VaultMatcher>>) -> Self {
        self.vault = vault.filter(|v| !v.is_empty());
        self
    }

    /// The confidence a detection needs to be reported.
    pub fn min_confidence(&self) -> f32 {
        self.min_confidence
    }

    /// The never-hide list covers this text (equal to an entry or containing one).
    pub(crate) fn never_hides(&self, text: &str) -> bool {
        self.never_hide.as_ref().is_some_and(|n| n.suppresses(text))
    }

    /// Scan a string. Results are sorted by `range.start`, overlapping matches
    /// merged (highest confidence wins), never-hide entries removed, disabled
    /// categories and below-threshold confidences dropped.
    pub fn scan(&self, text: &str, ctx: &TextContext<'_>) -> Vec<Detection> {
        self.scan_with_context(text, ctx, &[])
    }

    /// [`scan`](Self::scan) of `text` with the text around it as context
    /// only: `before` and `after` (labels such as "Password" in the cell to
    /// the left of a value) help detectors decide but are never reported.
    /// Ranges are byte ranges into `text`; a find reaching into the context
    /// is cut to `text`.
    pub fn scan_between(
        &self,
        before: &str,
        text: &str,
        after: &str,
        ctx: &TextContext<'_>,
    ) -> Vec<Detection> {
        if before.is_empty() && after.is_empty() {
            return self.scan(text, ctx);
        }
        let mut joined = String::with_capacity(before.len() + text.len() + after.len() + 2);
        joined.push_str(before);
        joined.push('\n');
        let start = joined.len();
        joined.push_str(text);
        let end = joined.len();
        joined.push('\n');
        joined.push_str(after);
        let context = [0..start, end..joined.len()];
        self.scan_with_context(&joined, ctx, &context)
            .into_iter()
            .filter_map(|mut d| {
                let s = d.range.start.max(start);
                let e = d.range.end.min(end);
                (s < e).then(|| {
                    d.range = (s - start)..(e - start);
                    d
                })
            })
            .collect()
    }

    /// [`scan`](Self::scan) where `context` byte ranges of `text` are
    /// context only: labels repeated for lookups (see `layout`).
    pub(crate) fn scan_with_context(
        &self,
        text: &str,
        ctx: &TextContext<'_>,
        context: &[std::ops::Range<usize>],
    ) -> Vec<Detection> {
        if text.is_empty() {
            return Vec::new();
        }
        let app_class = ctx.app.map_or(AppClass::Other, apps::classify_app);
        let steam_app = ctx.app.is_some_and(|a| {
            let exe = a.exe.to_ascii_lowercase();
            exe.ends_with("steam.exe") || exe.ends_with("steamwebhelper.exe")
        });
        let code_like =
            ctx.code_like || matches!(app_class, AppClass::Terminal | AppClass::CodeEditor);
        let mut s = Scan::new(text, ctx.origin, app_class, steam_app, code_like);
        s.context = context;

        secrets::scan(&mut s);
        seed::scan(&mut s);
        twofa::scan(&mut s);
        personal::scan(&mut s);
        money::scan(&mut s);
        recovery::scan(&mut s);
        identity::scan(&mut s);
        wallet::scan(&mut s);
        cloud::scan(&mut s);
        coding::scan(&mut s);
        gaming::scan(&mut s);
        links::scan(&mut s);
        if let Some(p) = &self.personal {
            p.scan(&mut s);
        }
        // Tolerant of OCR noise itself: never run on the digit-folded copy.
        if let Some(v) = &self.vault {
            v.scan(&mut s);
        }
        let mut found = s.out;
        // OCR reads digits as look-alike letters ("4o12", "l881"), which breaks
        // digit patterns and checksums. Run the digit detectors again on a
        // copy with those letters turned back into digits. The copy has the
        // same byte offsets, so its ranges apply to `text` directly.
        if ctx.origin == TextOrigin::Ocr
            && let Some(folded) = fold::fold_digit_confusables(text)
        {
            let mut d = Scan::new(&folded, ctx.origin, app_class, steam_app, code_like);
            d.context = context;
            twofa::scan(&mut d);
            personal::scan(&mut d);
            money::scan(&mut d);
            identity::scan_dates(&mut d);
            found.extend(d.out.into_iter().map(|mut det| {
                det.confidence *= OCR_DIGIT_FOLD_FACTOR;
                det
            }));
        }
        self.finish(text, found)
    }

    /// Scan OCR output. See module docs.
    pub fn scan_layout(&self, layout: &TextLayout, ctx: &TextContext<'_>) -> Vec<LayoutDetection> {
        layout::scan_layout(self, layout, ctx)
    }

    fn finish(&self, text: &str, mut found: Vec<Detection>) -> Vec<Detection> {
        found.retain(|d| {
            // NaN confidences fail the comparison and are dropped too.
            d.confidence >= self.min_confidence && !self.disabled.contains(&d.category)
        });
        // The never-hide list never uncovers a value the user saved in the
        // vault: that one was asked for by name.
        if let Some(never) = &self.never_hide {
            found.retain(|d| {
                d.category == Category::VaultSecret
                    || text
                        .get(d.range.clone())
                        .is_none_or(|t| !never.suppresses(t))
            });
        }
        merge(found)
    }
}

/// Sort by start and merge overlapping detections into one spanning both; the
/// most confident one names the category and detector.
fn merge(mut found: Vec<Detection>) -> Vec<Detection> {
    found.sort_by(|a, b| {
        a.range
            .start
            .cmp(&b.range.start)
            .then(b.range.end.cmp(&a.range.end))
    });
    let mut out: Vec<Detection> = Vec::with_capacity(found.len());
    for d in found {
        if let Some(last) = out.last_mut()
            && d.range.start < last.range.end
        {
            last.range.end = last.range.end.max(d.range.end);
            if d.confidence > last.confidence {
                last.category = d.category;
                last.confidence = d.confidence;
                last.detector = d.detector;
            }
            continue;
        }
        out.push(d);
    }
    out
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod more_tests;
