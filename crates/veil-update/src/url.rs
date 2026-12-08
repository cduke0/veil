//! Which addresses the updater may fetch. Deliberately narrow: HTTPS on port
//! 443, no user info, printable ASCII only, and only GitHub's hosts.

use crate::{ASSET_HOSTS, DOWNLOAD_PREFIX};

const MAX_URL_LEN: usize = 4096;
const MAX_SEGMENT_LEN: usize = 128;

/// An `https://` URL split into its lowercased host and the path (with any
/// query), which starts with `/`. `None` for anything else.
fn parse_https(url: &str) -> Option<(String, &str)> {
    if url.is_empty() || url.len() > MAX_URL_LEN {
        return None;
    }
    // Printable ASCII only: no spaces, controls, backslashes or fragments.
    if !url
        .bytes()
        .all(|b| b.is_ascii_graphic() && b != b'\\' && b != b'#')
    {
        return None;
    }
    let rest = url.strip_prefix("https://")?;
    let split = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(split);
    if !path.starts_with('/') {
        return None;
    }
    if authority.contains('@') {
        return None;
    }
    let host = match authority.split_once(':') {
        Some((host, "443")) => host,
        Some(_) => return None,
        None => authority,
    };
    let host = host.to_ascii_lowercase();
    let host_ok = !host.is_empty()
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && !host.contains("..")
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-');
    host_ok.then_some((host, path))
}

/// The host and the path-and-query to ask it for, if `url` is one the
/// updater may fetch at all (HTTPS, one of GitHub's hosts).
pub fn request_parts(url: &str) -> Option<(String, String)> {
    let (host, path) = parse_https(url)?;
    ASSET_HOSTS
        .contains(&host.as_str())
        .then(|| (host, path.to_string()))
}

/// May a request be redirected to `url`? HTTPS to one of GitHub's hosts.
pub fn allowed_redirect(url: &str) -> bool {
    request_parts(url).is_some()
}

/// Where a redirect's `Location` leads from `current`: an absolute HTTPS URL,
/// or a path on the same host. `None` when it leads anywhere not allowed.
pub fn redirect_target(current: &str, location: &str) -> Option<String> {
    let location = location.trim();
    let target = if location.starts_with("https://") {
        location.to_string()
    } else if location.starts_with('/') && !location.starts_with("//") {
        let (host, _) = parse_https(current)?;
        format!("https://{host}{location}")
    } else {
        return None;
    };
    allowed_redirect(&target).then_some(target)
}

fn segment_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_SEGMENT_LEN
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
}

/// May a manifest name `url` as its installer? Exactly
/// `https://github.com/cduke0/veil/releases/download/<tag>/<file>.exe`.
pub fn allowed_download_url(url: &str) -> bool {
    if parse_https(url).is_none_or(|(host, _)| host != "github.com") {
        return false;
    }
    let Some(tail) = url.strip_prefix(DOWNLOAD_PREFIX) else {
        return false;
    };
    let mut parts = tail.split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(tag), Some(file), None) => {
            segment_ok(tag) && segment_ok(file) && file.len() > 4 && file.ends_with(".exe")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str =
        "https://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe";

    #[test]
    fn download_urls_must_be_veils_own_releases() {
        assert!(allowed_download_url(GOOD));
        assert!(allowed_download_url(
            "https://github.com/cduke0/veil/releases/download/v0.3.0-beta.1/VeilSetup-0.3.0-beta.1.exe"
        ));
        for bad in [
            // Wrong scheme, host, port or user info.
            "http://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe",
            "HTTPS://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe",
            "https://github.com.evil.example/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe",
            "https://evil.example/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe",
            "https://github.com:8443/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe",
            "https://user@github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe",
            "https://evil.example\\@github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe",
            // Another repository, or another part of this one.
            "https://github.com/someone/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe",
            "https://github.com/cduke0/veil-fork/releases/download/v0.2.0/VeilSetup-0.2.0.exe",
            "https://github.com/cduke0/veil/raw/main/VeilSetup.exe",
            "https://github.com/cduke0/veil/releases/latest/download/VeilSetup.exe",
            // Path tricks and odd shapes.
            "https://github.com/cduke0/veil/releases/download/v0.2.0/../../../evil/x.exe",
            "https://github.com/cduke0/veil/releases/download/../v0.2.0/VeilSetup.exe",
            "https://github.com/cduke0/veil/releases/download/v0.2.0/sub/VeilSetup.exe",
            "https://github.com/cduke0/veil/releases/download/v0.2.0/",
            "https://github.com/cduke0/veil/releases/download//VeilSetup.exe",
            "https://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup.exe?x=1",
            "https://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup.exe#x",
            "https://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup%2e.exe",
            "https://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup 0.2.0.exe",
            "https://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup.zip",
            "https://github.com/cduke0/veil/releases/download/v0.2.0/.exe",
            "",
        ] {
            assert!(!allowed_download_url(bad), "{bad}");
        }
    }

    #[test]
    fn redirects_stay_on_githubs_hosts() {
        assert!(allowed_redirect(GOOD));
        assert!(allowed_redirect(
            "https://objects.githubusercontent.com/github-production-release-asset/1?X-Amz-Signature=abc&response-content-disposition=attachment"
        ));
        assert!(allowed_redirect(
            "https://release-assets.githubusercontent.com/x/y?sp=r&sig=z"
        ));
        assert!(allowed_redirect("https://GitHub.com/cduke0/veil"));
        assert!(allowed_redirect("https://github.com:443/cduke0/veil"));
        for bad in [
            "http://objects.githubusercontent.com/x",
            "https://objects.githubusercontent.com.evil.example/x",
            "https://evil.example/x",
            "https://raw.githubusercontent.com/cduke0/veil/main/x",
            "https://github.com:80/x",
            "https://a@github.com/x",
            "https://github.com",
            "https://github.com?x",
            "https://github.com/x y",
            "ftp://github.com/x",
            "file:///C:/x",
            "//github.com/x",
        ] {
            assert!(!allowed_redirect(bad), "{bad}");
        }
    }

    #[test]
    fn follows_relative_and_absolute_redirects_only_to_allowed_hosts() {
        let from = "https://github.com/cduke0/veil/releases/latest/download/latest.json";
        assert_eq!(
            redirect_target(from, "/cduke0/veil/releases/download/v0.2.0/latest.json").as_deref(),
            Some("https://github.com/cduke0/veil/releases/download/v0.2.0/latest.json")
        );
        assert_eq!(
            redirect_target(from, " https://objects.githubusercontent.com/a?b=c ").as_deref(),
            Some("https://objects.githubusercontent.com/a?b=c")
        );
        assert_eq!(
            redirect_target(from, "https://evil.example/latest.json"),
            None
        );
        assert_eq!(redirect_target(from, "//evil.example/latest.json"), None);
        assert_eq!(redirect_target(from, "http://github.com/x"), None);
        assert_eq!(redirect_target(from, "latest.json"), None);
        assert_eq!(redirect_target(from, ""), None);
    }

    #[test]
    fn request_parts_split_host_and_path() {
        assert_eq!(
            request_parts("https://GitHub.com:443/a/b?c=d"),
            Some(("github.com".to_string(), "/a/b?c=d".to_string()))
        );
        assert_eq!(request_parts("https://evil.example/a"), None);
    }
}
