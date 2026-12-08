//! Links that carry something private: a login or access token, a one-time
//! or authorization code, a key, a signed-URL signature, a meeting passcode,
//! or a magic sign-in, password-reset, verification or invite path. Anyone
//! who sees such a link on a stream could use it.
//!
//! [`private_link_confidence`] judges one URL. veil-sense uses it on the
//! browser's address bar (covering the address bar only, never the page) and
//! the `private_link` detector on links in any text.
//!
//! Pure logic. URLs are private: nothing here keeps, logs or prints them.

/// Query or fragment keys whose value is a secret on its own, with the
/// shortest value that counts.
const SECRET_KEYS: &[(&str, usize)] = &[
    ("access_token", 8),
    ("accesstoken", 8),
    ("id_token", 8),
    ("refresh_token", 8),
    ("auth_token", 8),
    ("authtoken", 8),
    ("session_token", 8),
    ("sessiontoken", 8),
    ("token", 8),
    ("reset_token", 8),
    ("resettoken", 8),
    ("reset_password_token", 8),
    ("password_reset_token", 8),
    ("magic_token", 8),
    ("magictoken", 8),
    ("login_token", 8),
    ("logintoken", 8),
    ("signin_token", 8),
    ("otp", 4),
    ("otp_token", 8),
    ("one_time_token", 8),
    ("onetimetoken", 8),
    ("verification_token", 8),
    ("verify_token", 8),
    ("confirmation_token", 8),
    ("confirm_token", 8),
    ("activation_token", 8),
    ("activation_key", 8),
    ("activationkey", 8),
    ("invite_token", 8),
    ("invitation_token", 8),
    ("share_token", 8),
    ("sharetoken", 8),
    ("api_key", 12),
    ("apikey", 12),
    ("api-key", 12),
    ("client_secret", 8),
    ("secret", 8),
    ("password", 4),
    ("passwd", 4),
    ("pwd", 4),
    ("pass", 6),
    ("passcode", 4),
    ("pin", 4),
    ("sig", 16),
    ("signature", 16),
    ("x-amz-signature", 16),
    ("x-amz-security-token", 16),
    ("x-amz-credential", 16),
    ("x-goog-signature", 16),
    ("x-goog-credential", 16),
    ("sessionid", 16),
    ("session_id", 16),
    ("sid", 16),
    ("jsessionid", 16),
    ("phpsessid", 16),
    ("auth", 12),
    ("authkey", 12),
    ("auth_key", 12),
    ("oobcode", 12),
    ("rlkey", 8),
    ("resourcekey", 8),
];

/// Path segments of sign-in, reset, verification and invite links. A
/// token-like segment within two segments after one makes the link private.
const MAGIC_SEGMENTS: &[&str] = &[
    "reset-password",
    "reset_password",
    "resetpassword",
    "password-reset",
    "password_reset",
    "passwordreset",
    "forgot-password",
    "forgot_password",
    "reset",
    "magic-link",
    "magic_link",
    "magiclink",
    "magic",
    "verify-email",
    "verify_email",
    "verifyemail",
    "email-verification",
    "verify",
    "verification",
    "confirm-email",
    "confirm_email",
    "confirm",
    "confirmation",
    "activate",
    "activation",
    "invite",
    "invites",
    "invitation",
    "accept-invite",
    "login",
    "signin",
    "sign-in",
    "email-login",
    "login-link",
    "loginlink",
    "auth",
    "sso",
    "token",
    "tokens",
    "otp",
    "one-time",
    "onetime",
    "unlock",
];

/// Path fragments of OAuth and sign-in callbacks, where `code=` is an
/// authorization code.
const CALLBACK_HINTS: &[&str] = &[
    "callback",
    "oauth",
    "auth",
    "redirect",
    "signin",
    "sign-in",
    "login",
    "sso",
    "authorize",
    "consent",
    "cb",
];

/// How sure we are that this URL carries something private (0.0..=1.0), or
/// `None` when it looks like an ordinary link.
pub fn private_link_confidence(url: &str) -> Option<f32> {
    let parts = Parts::parse(url)?;
    let mut best: Option<f32> = None;
    let mut keep = |c: f32| best = Some(best.map_or(c, |b: f32| b.max(c)));

    if parts.userinfo_has_password {
        keep(0.9);
    }
    let callback = {
        let p = parts.path.to_ascii_lowercase();
        CALLBACK_HINTS.iter().any(|h| p.contains(h))
    };
    let params: Vec<(String, &str)> = parts
        .query
        .iter()
        .chain(parts.fragment_params.iter())
        .flat_map(|q| q.split(['&', ';']))
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            Some((k.trim().to_ascii_lowercase().replace("%5f", "_"), v.trim()))
        })
        .collect();
    let has_state = params.iter().any(|(k, _)| k == "state");
    for (key, value) in &params {
        let key = key.trim_end_matches("[]");
        if value.is_empty() || is_placeholder(value) {
            continue;
        }
        if looks_like_jwt(value) {
            keep(0.92);
            continue;
        }
        if let Some((_, min)) = SECRET_KEYS.iter().find(|(k, _)| *k == key) {
            if value.len() >= *min {
                keep(if random_looking(value) { 0.9 } else { 0.72 });
            }
            continue;
        }
        match key {
            "code" | "auth_code" | "authorization_code" => {
                if (callback || has_state) && value.len() >= 6 {
                    keep(0.88);
                } else if value.len() >= 24 && random_looking(value) {
                    keep(0.7);
                }
            }
            "key" | "k" | "hash" | "h" if value.len() >= 16 && random_looking(value) => {
                keep(0.8);
            }
            "ticket"
                if value.starts_with("ST-") || (value.len() >= 20 && random_looking(value)) =>
            {
                keep(0.85);
            }
            _ => {}
        }
    }

    let segments: Vec<&str> = parts
        .path
        .split('/')
        .chain(parts.fragment_route.iter().flat_map(|r| r.split('/')))
        .filter(|s| !s.is_empty())
        .collect();
    for (i, seg) in segments.iter().enumerate() {
        let lower = seg.to_ascii_lowercase();
        if !MAGIC_SEGMENTS.contains(&lower.as_str()) {
            continue;
        }
        if segments
            .iter()
            .skip(i + 1)
            .take(2)
            .any(|s| token_segment(s))
        {
            keep(0.85);
        }
    }
    best
}

/// A URL split into the parts the rules look at. Borrowed from the input.
struct Parts<'a> {
    userinfo_has_password: bool,
    path: &'a str,
    query: Option<&'a str>,
    /// `#a=b&c=d` (implicit OAuth) or the query of a `#/route?x=y`.
    fragment_params: Option<&'a str>,
    /// `#/reset/<token>`, `#!/route`.
    fragment_route: Option<&'a str>,
}

impl<'a> Parts<'a> {
    fn parse(url: &'a str) -> Option<Self> {
        let url = url.trim();
        if url.is_empty() || url.len() > 8192 {
            return None;
        }
        let rest = match url.find("://") {
            Some(i)
                if url[..i]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) =>
            {
                &url[i + 3..]
            }
            _ => url,
        };
        let (before_frag, fragment) = match rest.split_once('#') {
            Some((a, b)) => (a, Some(b)),
            None => (rest, None),
        };
        let (before_query, query) = match before_frag.split_once('?') {
            Some((a, b)) => (a, Some(b)),
            None => (before_frag, None),
        };
        let (authority, path) = match before_query.find('/') {
            Some(i) => (&before_query[..i], &before_query[i..]),
            None => (before_query, ""),
        };
        let userinfo_has_password = authority
            .rsplit_once('@')
            .is_some_and(|(info, _)| info.split_once(':').is_some_and(|(_, p)| !p.is_empty()));
        let (fragment_params, fragment_route) = match fragment {
            None => (None, None),
            Some(f) => {
                let f = f.strip_prefix('!').unwrap_or(f);
                if f.starts_with('/') {
                    match f.split_once('?') {
                        Some((route, q)) => (Some(q), Some(route)),
                        None => (None, Some(f)),
                    }
                } else if f.contains('=') {
                    (Some(f), None)
                } else {
                    (None, None)
                }
            }
        };
        Some(Self {
            userinfo_has_password,
            path,
            query,
            fragment_params,
            fragment_route,
        })
    }
}

/// Placeholders in docs and templates: `{token}`, `<token>`, `YOUR_TOKEN`,
/// `xxxx`, `${TOKEN}`, `:token`, `...`.
fn is_placeholder(v: &str) -> bool {
    let lower = v.to_ascii_lowercase();
    v.starts_with(['{', '<', '$', ':', '['])
        || v.contains("%7b")
        || v.contains("%7B")
        || v.contains("%3c")
        || v.contains("%3C")
        || lower.starts_with("your")
        || lower.contains("xxxx")
        || lower.contains("...")
        || lower == "null"
        || lower == "undefined"
        || lower == "true"
        || lower == "false"
}

/// Mixed letters and digits, or both cases, with several distinct
/// characters: what generated tokens look like (not "en", "summer",
/// "1234567890").
fn random_looking(v: &str) -> bool {
    let bytes = v.as_bytes();
    let letters = bytes.iter().filter(|b| b.is_ascii_alphabetic()).count();
    let digits = bytes.iter().filter(|b| b.is_ascii_digit()).count();
    let upper = bytes.iter().filter(|b| b.is_ascii_uppercase()).count();
    let lower = bytes.iter().filter(|b| b.is_ascii_lowercase()).count();
    let mut distinct = bytes.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    distinct.len() >= 6 && ((letters > 0 && digits > 0) || (upper > 0 && lower > 0))
}

/// One path segment that looks like a generated token: 16+ URL-safe
/// characters that look random, or 32+ hex or base64url characters.
fn token_segment(s: &str) -> bool {
    let ok = |b: &u8| b.is_ascii_alphanumeric() || b"-_.~=%".contains(b);
    if s.len() < 16 || !s.as_bytes().iter().all(ok) {
        return false;
    }
    // Words joined by dashes ("how-to-reset-your-password") aren't tokens.
    let dashes = s.bytes().filter(|b| *b == b'-').count();
    if dashes >= 2 && s.split('-').all(|w| w.len() <= 12 && !w.is_empty()) {
        let has_digit_word = s.split('-').any(|w| w.bytes().any(|b| b.is_ascii_digit()));
        if !has_digit_word {
            return false;
        }
    }
    random_looking(s) || (s.len() >= 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `eyJ...` three-part JWT.
fn looks_like_jwt(v: &str) -> bool {
    let mut parts = v.split('.');
    let (Some(a), Some(b), Some(c)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    a.starts_with("eyJ") && a.len() >= 10 && b.len() >= 10 && !c.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn private(u: &str) -> bool {
        private_link_confidence(u).is_some_and(|c| c >= 0.6)
    }

    #[test]
    fn tokens_codes_and_keys() {
        for u in [
            "http://localhost:8888/tree?token=3f9a1c0b7d2e4a6f8b1c3d5e7f9a0b2c4d6e8f1a3b5c7d9e",
            "https://app.example.com/auth/callback?code=4/0AbCdEfGh123&state=xyz",
            "https://example.com/oauth2/redirect?code=FAKE0123abcd",
            "https://example.com/#access_token=FAKEtoken0123456789abcdef&token_type=bearer",
            "https://example.com/login?magic_token=FakeMagic1234abcd",
            "https://zoom.us/j/1234567890?pwd=FakePass0123abcdXYZ",
            "https://bucket.s3.amazonaws.com/f.pdf?X-Amz-Signature=0123456789abcdef0123456789abcdef",
            "https://acct.blob.core.windows.net/c/f?sv=2020-08-04&sig=FAKEsig0123456789abcd%3D",
            "https://example.com/verify?token=FAKE-0000-1111-2222",
            "https://example.firebaseapp.com/__/auth/action?mode=resetPassword&oobCode=FakeCode0123456789",
            "https://user:hunter2@example.com/",
            "https://example.com/api?auth=eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJmYWtlIn0.c2lnbmF0dXJl",
            "https://maps.example.com/js?key=FAKEkey0123456789abcdef",
            "https://login.example.edu/cas/login?ticket=ST-12345-FakeTicket",
        ] {
            assert!(private(u), "{u}");
        }
    }

    #[test]
    fn magic_and_reset_paths() {
        for u in [
            "https://example.com/reset-password/FAKEa1b2c3d4e5f6g7h8i9",
            "https://example.com/users/password/reset/Fk3jD9sLq2Wm8Xn4Rt",
            "https://app.example.com/magic-link/9c1d8e2f7a3b4c5d6e7f8a9b0c1d2e3f",
            "https://example.com/verify-email/0123456789abcdef0123456789abcdef",
            "https://example.com/invite/AbCdEf0123456789",
            "https://example.com/#/reset/FAKEa1b2c3d4e5f6g7h8i9",
            "https://example.com/auth/login/FAKEa1b2c3d4e5f6g7h8i9",
        ] {
            assert!(private(u), "{u}");
        }
    }

    #[test]
    fn ordinary_links() {
        for u in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=30s",
            "https://www.google.com/search?q=how+to+reset+password",
            "https://example.com/?code=en",
            "https://shop.example.com/cart?code=SUMMER20",
            "https://example.com/blog/how-to-reset-your-password-safely",
            "https://example.com/reset-password",
            "https://example.com/login",
            "https://docs.google.com/document/d/1AbCdEfGhIjKlMnOpQrStUvWxYz0123456789abcd/edit",
            "https://github.com/settings/tokens",
            "https://example.com/docs?token={token}",
            "https://example.com/docs?api_key=YOUR_API_KEY",
            "https://example.com/?token=xxxxxxxxxxxx",
            "https://example.com/page#section-2",
            "https://example.com/?key=value",
            "https://example.com/?sid=1",
            "",
        ] {
            assert!(!private(u), "{u}");
        }
    }

    #[test]
    fn confidence_reflects_how_random_the_value_looks() {
        let weak = private_link_confidence("https://example.com/?token=abcdefgh").unwrap();
        let strong =
            private_link_confidence("https://example.com/?token=Ab3dEf7hIj9kLm1n").unwrap();
        assert!(weak < strong);
        assert!(weak >= 0.6);
    }
}
