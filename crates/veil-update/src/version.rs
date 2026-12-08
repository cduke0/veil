//! Which versions count as an update.

use std::cmp::Ordering;

use semver::Version;

const MAX_LEN: usize = 64;

/// A release version: SemVer (`0.2.0`, `0.3.0-beta.1`), no `v`, no build
/// metadata, at most 64 characters.
pub fn parse_version(s: &str) -> Option<Version> {
    if s.is_empty() || s.len() > MAX_LEN {
        return None;
    }
    let v = Version::parse(s).ok()?;
    v.build.is_empty().then_some(v)
}

/// Is `candidate` an update for `current`? Strictly newer by SemVer
/// precedence, so never the same version or a downgrade. A prerelease is
/// never offered to a stable install (GitHub's "latest" release is never a
/// prerelease anyway); a prerelease install moves on to newer prereleases and
/// to the release itself.
pub fn is_newer(candidate: &Version, current: &Version) -> bool {
    if !candidate.pre.is_empty() && current.pre.is_empty() {
        return false;
    }
    candidate.cmp_precedence(current) == Ordering::Greater
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        parse_version(s).unwrap_or_else(|| panic!("{s} should parse"))
    }

    #[test]
    fn parses_release_versions_only() {
        for ok in ["0.1.0", "1.20.3", "0.3.0-beta.1", "2.0.0-rc.10"] {
            assert!(parse_version(ok).is_some(), "{ok}");
        }
        for bad in [
            "",
            "v0.2.0",
            "0.2",
            "0.2.0 ",
            " 0.2.0",
            "01.2.0",
            "0.2.0+build.5",
            "0.2.0\n",
            "latest",
            &"9".repeat(65),
        ] {
            assert!(parse_version(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn only_strictly_newer_versions_update() {
        let cur = v("0.2.0");
        assert!(is_newer(&v("0.2.1"), &cur));
        assert!(is_newer(&v("0.3.0"), &cur));
        assert!(is_newer(&v("1.0.0"), &cur));
        assert!(!is_newer(&v("0.2.0"), &cur), "same version");
        assert!(!is_newer(&v("0.1.9"), &cur), "downgrade");
        assert!(!is_newer(&v("0.0.1"), &cur), "downgrade");
        // Numeric, not string, comparison.
        assert!(is_newer(&v("0.10.0"), &v("0.9.0")));
    }

    #[test]
    fn prereleases() {
        // Never offered to a stable install, even when higher.
        assert!(!is_newer(&v("0.3.0-beta.1"), &v("0.2.0")));
        // A prerelease install moves on.
        assert!(is_newer(&v("0.3.0-beta.2"), &v("0.3.0-beta.1")));
        assert!(is_newer(&v("0.3.0"), &v("0.3.0-beta.1")));
        assert!(is_newer(&v("0.3.1"), &v("0.3.0-beta.1")));
        assert!(!is_newer(&v("0.3.0-beta.1"), &v("0.3.0-beta.1")));
        assert!(!is_newer(&v("0.3.0-alpha.9"), &v("0.3.0-beta.1")));
        assert!(!is_newer(&v("0.2.9"), &v("0.3.0-beta.1")));
    }
}
