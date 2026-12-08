//! What kind of thing a hidden region is. Every category maps to exactly one
//! on/off toggle in settings (except `Manual` and `Unverified`, which are
//! always on), and to the "Hidden by Veil · <type>" label.
//!
//! The wire names (snake_case) are part of the IPC contract: the Discord mod
//! mirrors them in `mod/src/shared/config.ts`. Add new variants at the end of a
//! group and update the mirror in the same change.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    // Logins and secrets
    /// Password fields (including revealed ones) and `password=...` values.
    Password,
    /// Password manager windows/popups and browser password pages.
    PasswordManager,
    /// API keys and tokens (Discord, GitHub, OpenAI, Stripe, AWS, ...).
    ApiKey,
    /// PEM/OpenSSH private keys.
    PrivateKey,
    /// BIP39 seed / recovery phrases.
    SeedPhrase,
    /// 2FA codes: authenticator apps, code popups, Steam Guard.
    TwoFactorCode,

    // Personal details
    Email,
    Phone,
    StreetAddress,
    /// Matches from the user's personal word list.
    PersonalWord,
    IpAddress,

    // Money
    /// Card number, expiry and CVV.
    PaymentCard,
    /// Bank account numbers, BSBs, IBANs, routing numbers.
    BankAccount,
    /// Banking and payment sites, hidden as a whole page.
    BankingSite,

    // Messages and notifications
    /// Windows notification popups from any app.
    SystemNotification,
    /// Discord's own in-app message popups and ping toasts.
    DiscordToast,

    // Discord itself (reported by the Discord mod)
    DiscordDms,
    DiscordInvite,
    /// Account email, phone and connections in Discord settings.
    DiscordAccount,
    /// Server channels the user picked as private: hidden whole while live.
    DiscordPrivateChannel,
    /// Incoming and outgoing friend requests on Discord's Friends page.
    DiscordFriendRequest,
    /// Notes the user wrote on people (profile popouts and panels).
    DiscordNote,

    // Browser
    AutofillPopup,

    // Coding
    /// .env and credential files open in an editor.
    CredentialFile,

    // Whole apps and sites
    BlockedApp,
    /// Blocked sites and blocked links.
    BlockedSite,
    /// Private browser windows (Incognito, InPrivate...), when the user
    /// turned `hidePrivateWindows` on.
    PrivateWindow,

    // Always on
    /// Click-to-hide / drag-a-box hides for the current stream.
    Manual,
    /// "When in doubt, hide": content Veil has not checked yet.
    Unverified,

    // Second detector pass. Each one belongs to the group `group` names; they
    // sit together at the end so branches adding categories merge cleanly.
    /// Backup and recovery code sheets (GitHub, Discord, Google...),
    /// BitLocker recovery keys, 1Password Secret Keys.
    RecoveryCode,
    /// Dates next to a "date of birth" / "DOB" / "born" label.
    DateOfBirth,
    /// The user name in `C:\Users\<name>`, `/Users/<name>` and `/home/<name>` paths.
    WindowsUsername,
    /// Crypto wallet addresses (checksummed where the format has one) and
    /// balances next to a wallet label.
    CryptoWallet,
    /// Database connection strings (URLs, JDBC, `Server=...;Password=...`).
    ConnectionString,
    /// `ssh-ed25519 AAAA...` public keys. Off by default.
    SshPublicKey,
    /// Game server connect info: FiveM `connect`, cfx.re/join links, Steam
    /// connect strings, Minecraft server addresses, server passwords.
    GameServer,
    /// Lobby, party and private match codes next to their label.
    LobbyCode,
    // Apps and sites (one block at the end: other branches add categories
    // too). Each sits in an existing group, see `group`.
    /// Other chat apps and their web versions (WhatsApp, Messenger,
    /// Telegram, Signal, Instagram DMs): chat lists and conversations.
    ChatMessages,
    /// Email inboxes (Gmail, Outlook, Windows Mail, Thunderbird...): subject
    /// lines, previews and open messages.
    EmailInbox,
    /// Phone Link and other phone-mirroring apps: mirrored notifications,
    /// messages and screens.
    PhoneMirror,
    /// Game launcher sign-in windows and account pages (Steam, Epic, Riot,
    /// Battle.net, EA app, Ubisoft Connect...), not the whole launcher.
    GameAccount,
    /// Checkout and saved-payment pages (Stripe Checkout, PayPal, Shopify
    /// checkouts, Amazon's payment pages, any site's `/checkout`).
    CheckoutPage,
    /// Browser profile menus and account pages that show who is signed in.
    BrowserAccount,
    /// Address-bar links that carry a login token, one-time code, key or
    /// reset link: the address bar text only, not the page.
    PrivateLink,
    /// File Explorer's address bar, tabs and search box (folder paths), and
    /// its recent files on Home / Quick access.
    FilePaths,
    // QR codes (found from pixels, see docs/sensing.md#qr-codes). Kept in
    // one block at the end of every category list.
    /// QR codes that sign someone in or link a device (Discord's QR login,
    /// WhatsApp, Telegram, Steam...), even when only partly read.
    LoginQr,
    /// Any other QR code, including ones that couldn't be read. Off by
    /// default, on under Paranoid (see [`Category::on_by_default`]).
    QrCode,
    /// The curtain over everything outside the spotlit window or area
    /// (Spotlight, a live control). Not a "thing" hidden: never counted.
    Spotlight,
    // Secrets vault (one block at the end of every category list).
    /// Values the user saved in the secrets vault (their real passwords,
    /// keys and tokens), found wherever they appear. Always on while the
    /// vault holds values.
    VaultSecret,
}

impl Category {
    pub const ALL: &'static [Category] = &[
        Category::Password,
        Category::PasswordManager,
        Category::ApiKey,
        Category::PrivateKey,
        Category::SeedPhrase,
        Category::TwoFactorCode,
        Category::Email,
        Category::Phone,
        Category::StreetAddress,
        Category::PersonalWord,
        Category::IpAddress,
        Category::PaymentCard,
        Category::BankAccount,
        Category::BankingSite,
        Category::SystemNotification,
        Category::DiscordToast,
        Category::DiscordDms,
        Category::DiscordInvite,
        Category::DiscordAccount,
        Category::DiscordPrivateChannel,
        Category::DiscordFriendRequest,
        Category::DiscordNote,
        Category::AutofillPopup,
        Category::CredentialFile,
        Category::BlockedApp,
        Category::BlockedSite,
        Category::PrivateWindow,
        Category::Manual,
        Category::Unverified,
        Category::RecoveryCode,
        Category::DateOfBirth,
        Category::WindowsUsername,
        Category::CryptoWallet,
        Category::ConnectionString,
        Category::SshPublicKey,
        Category::GameServer,
        Category::LobbyCode,
        Category::ChatMessages,
        Category::EmailInbox,
        Category::PhoneMirror,
        Category::GameAccount,
        Category::CheckoutPage,
        Category::BrowserAccount,
        Category::PrivateLink,
        Category::FilePaths,
        Category::LoginQr,
        Category::QrCode,
        Category::Spotlight,
        Category::VaultSecret,
    ];

    /// Categories the user can't switch off. `VaultSecret` only ever finds
    /// what the user saved in the vault, so it is on whenever there is any.
    pub fn always_on(self) -> bool {
        matches!(
            self,
            Category::Manual
                | Category::Unverified
                | Category::BlockedApp
                | Category::BlockedSite
                | Category::PrivateWindow
                | Category::Spotlight
                | Category::VaultSecret
        )
    }

    /// Whether a category the user never switched is on. Every category is,
    /// except the few that would hide too much for most people: SSH public
    /// keys (meant to be shared) start off, and "any QR code" is on only
    /// under Paranoid.
    pub fn on_by_default(self, strictness: crate::config::Strictness) -> bool {
        match self {
            Category::SshPublicKey => false,
            Category::QrCode => strictness == crate::config::Strictness::Paranoid,
            _ => true,
        }
    }

    /// Where a find of this category goes when its own category is off but
    /// this one is on: a login QR code is still a QR code.
    pub fn fallback(self) -> Option<Category> {
        match self {
            Category::LoginQr => Some(Category::QrCode),
            _ => None,
        }
    }

    /// Is a region of this category one hidden *thing* (for counts, the
    /// shield badge, heads-up notes)? "Checking" covers and the Spotlight
    /// curtain aren't.
    pub fn counts_as_hidden(self) -> bool {
        !matches!(self, Category::Unverified | Category::Spotlight)
    }

    /// Short label shown on the "Hidden by Veil" tag when `labelShowsType` is on.
    pub fn label(self) -> &'static str {
        match self {
            Category::Password => "Password",
            Category::PasswordManager => "Password manager",
            Category::ApiKey => "Key / token",
            Category::PrivateKey => "Private key",
            Category::SeedPhrase => "Seed phrase",
            Category::TwoFactorCode => "2FA code",
            Category::Email => "Email",
            Category::Phone => "Phone",
            Category::StreetAddress => "Address",
            Category::PersonalWord => "Personal",
            Category::IpAddress => "IP address",
            Category::PaymentCard => "Card",
            Category::BankAccount => "Bank account",
            Category::BankingSite => "Banking",
            Category::SystemNotification => "Notification",
            Category::DiscordToast => "Notification",
            Category::DiscordDms => "Messages",
            Category::DiscordInvite => "Invite",
            Category::DiscordAccount => "Account",
            Category::DiscordPrivateChannel => "Private channel",
            Category::DiscordFriendRequest => "Friend request",
            Category::DiscordNote => "Note",
            Category::AutofillPopup => "Autofill",
            Category::CredentialFile => "Credentials",
            Category::BlockedApp => "Hidden app",
            Category::BlockedSite => "Hidden site",
            Category::PrivateWindow => "Private window",
            Category::Manual => "Hidden",
            Category::Unverified => "Checking",
            Category::RecoveryCode => "Backup codes",
            Category::DateOfBirth => "Date of birth",
            Category::WindowsUsername => "Username",
            Category::CryptoWallet => "Wallet",
            Category::ConnectionString => "Connection string",
            Category::SshPublicKey => "Public key",
            Category::GameServer => "Server info",
            Category::LobbyCode => "Lobby code",
            Category::ChatMessages => "Messages",
            Category::EmailInbox => "Inbox",
            Category::PhoneMirror => "Phone app",
            Category::GameAccount => "Account",
            Category::CheckoutPage => "Checkout",
            Category::BrowserAccount => "Account",
            Category::PrivateLink => "Private link",
            Category::FilePaths => "Files",
            Category::LoginQr => "Login QR",
            Category::QrCode => "QR code",
            Category::Spotlight => "Spotlight",
            Category::VaultSecret => "Secret",
        }
    }

    pub fn group(self) -> CategoryGroup {
        use Category::*;
        match self {
            Password | PasswordManager | ApiKey | PrivateKey | SeedPhrase | TwoFactorCode => {
                CategoryGroup::LoginsAndSecrets
            }
            Email | Phone | StreetAddress | PersonalWord | IpAddress => {
                CategoryGroup::PersonalDetails
            }
            PaymentCard | BankAccount | BankingSite => CategoryGroup::Money,
            SystemNotification | DiscordToast => CategoryGroup::Notifications,
            DiscordDms
            | DiscordInvite
            | DiscordAccount
            | DiscordPrivateChannel
            | DiscordFriendRequest
            | DiscordNote => CategoryGroup::Discord,
            AutofillPopup => CategoryGroup::Browser,
            CredentialFile => CategoryGroup::Coding,
            BlockedApp | BlockedSite | PrivateWindow | Manual | Unverified | Spotlight => {
                CategoryGroup::WholeAppsAndSites
            }
            RecoveryCode => CategoryGroup::LoginsAndSecrets,
            DateOfBirth | WindowsUsername => CategoryGroup::PersonalDetails,
            CryptoWallet => CategoryGroup::Money,
            ConnectionString | SshPublicKey => CategoryGroup::Coding,
            GameServer | LobbyCode => CategoryGroup::Gaming,
            ChatMessages | EmailInbox | PhoneMirror => CategoryGroup::Notifications,
            GameAccount => CategoryGroup::LoginsAndSecrets,
            CheckoutPage => CategoryGroup::Money,
            BrowserAccount | PrivateLink => CategoryGroup::Browser,
            FilePaths => CategoryGroup::PersonalDetails,
            LoginQr | QrCode => CategoryGroup::LoginsAndSecrets,
            VaultSecret => CategoryGroup::LoginsAndSecrets,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CategoryGroup {
    LoginsAndSecrets,
    PersonalDetails,
    Money,
    Notifications,
    Discord,
    Browser,
    Coding,
    WholeAppsAndSites,
    /// Game servers and lobby codes.
    Gaming,
}
