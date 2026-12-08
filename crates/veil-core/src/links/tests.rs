//! Link matching: what counts as the same page, and attempts to dodge a rule.
//! Every URL here is synthetic.

use super::*;

fn matches(rule: &str, url: &str) -> bool {
    let rule = LinkRule::parse(rule).expect("rule parses");
    rule.matches(&PageUrl::parse(url))
}

#[test]
fn stored_form() {
    let cases = [
        (
            "HTTPS://www.GitHub.example:443/Org/Repo/?tab=x#top",
            "github.example/Org/Repo?tab=x#top",
        ),
        ("mail.example.com/mail/u/1", "mail.example.com/mail/u/1"),
        ("mail.example.com/mail/u/1/", "mail.example.com/mail/u/1"),
        (
            "  https://user:pw@docs.example.com/d/AbC123/edit  ",
            "docs.example.com/d/AbC123/edit",
        ),
        ("view-source:https://example.com/x", "example.com/x"),
        ("//example.com/x", "example.com/x"),
        ("example.com", "example.com"),
        ("https://www.example.com/", "example.com"),
        ("example.com/?", "example.com"),
        ("example.com/#", "example.com"),
        ("example.com\\a\\b", "example.com/a/b"),
        ("exam\tple.com/a\nb", "example.com/ab"),
        ("[::1]:8080/admin", "[::1]/admin"),
        (
            "C:\\Users\\Someone\\Taxes.pdf",
            "C:/Users/Someone/Taxes.pdf",
        ),
        (
            "file:///C:/Users/Someone/Taxes.pdf",
            "C:/Users/Someone/Taxes.pdf",
        ),
        ("", ""),
        ("   ", ""),
        ("https://", ""),
        ("/", ""),
    ];
    for (input, want) in cases {
        assert_eq!(normalize_link(input), want, "{input:?}");
    }
}

#[test]
fn stored_form_never_narrows_when_too_long() {
    let long_id = "a".repeat(MAX_LINK_LEN);
    let rule = format!("example.com/team/docs/{long_id}?v=1#frag");
    let stored = normalize_link(&rule);
    assert!(stored.chars().count() <= MAX_LINK_LEN);
    assert_eq!(stored, "example.com/team/docs");
    // Still matches the page it came from.
    assert!(matches(
        &stored,
        &format!("https://example.com/team/docs/{long_id}?v=1")
    ));
    // A long query is dropped before any path.
    let rule = format!("example.com/watch?v={long_id}");
    assert_eq!(normalize_link(&rule), "example.com/watch");
    // A fragment goes first.
    let rule = format!("example.com/app?id=7#{long_id}");
    assert_eq!(normalize_link(&rule), "example.com/app?id=7");
}

#[test]
fn path_prefix_at_segment_boundaries() {
    let rule = "github.example/org/private-repo";
    let yes = [
        "https://github.example/org/private-repo",
        "https://github.example/org/private-repo/",
        "https://github.example/org/private-repo/issues/12",
        "github.example/org/private-repo/blob/main/README.md",
        "http://github.example/org/private-repo?tab=readme-ov-file",
        "https://github.example/org/private-repo#readme",
    ];
    for url in yes {
        assert!(matches(rule, url), "{url}");
    }
    let no = [
        "https://github.example/org/private-repo-2",
        "https://github.example/org/private-repository",
        "https://github.example/org/private",
        "https://github.example/org",
        "https://github.example/other/private-repo",
        "https://github.example/",
        "https://gist.github.example/org/private-repo",
        "https://github.example.evil.test/org/private-repo",
        "https://evil.test/github.example/org/private-repo",
        "https://evil.test/?u=https://github.example/org/private-repo",
    ];
    for url in no {
        assert!(!matches(rule, url), "{url}");
    }
}

#[test]
fn spelling_tricks_still_match() {
    let rule = "github.example/org/private-repo";
    let dodges = [
        // Case.
        "HTTPS://GITHUB.EXAMPLE/ORG/PRIVATE-REPO",
        "https://GitHub.Example/Org/Private-Repo",
        // www, trailing dot, port, user info.
        "https://www.github.example/org/private-repo",
        "https://www.www.github.example/org/private-repo",
        "https://github.example./org/private-repo",
        "https://github.example:443/org/private-repo",
        "https://someone:pw@github.example/org/private-repo",
        // Slashes.
        "https://github.example//org//private-repo",
        "https://github.example/org/private-repo//",
        "https://github.example\\org\\private-repo",
        // Dot segments.
        "https://github.example/org/./private-repo",
        "https://github.example/x/../org/private-repo",
        "https://github.example/org/%2E/private-repo",
        "https://github.example/x/%2e%2e/org/private-repo",
        // Percent-encoding, including an encoded slash.
        "https://github.example/org/private%2Drepo",
        "https://github.example/%6Frg/private-repo",
        "https://github.example/org%2Fprivate-repo",
        "https://github%2Eexample/org/private-repo",
        // Path parameters.
        "https://github.example/org/private-repo;jsessionid=abc",
        "https://github.example/org;x=1/private-repo/pulls",
        // Tabs and newlines browsers strip.
        "https://github.example/org/pri\tvate-repo",
        "https://github.example/org/private-\nrepo",
        // Other schemes and none at all.
        "http://github.example/org/private-repo",
        "view-source:https://github.example/org/private-repo",
        "github.example/org/private-repo",
        "  github.example/org/private-repo  ",
    ];
    for url in dodges {
        assert!(matches(rule, url), "{url}");
    }
}

#[test]
fn rule_spelling_does_not_matter_either() {
    let url = "https://mail.example.com/mail/u/1/#inbox";
    for rule in [
        "mail.example.com/mail/u/1",
        "https://mail.example.com/mail/u/1/",
        "MAIL.EXAMPLE.COM/MAIL/U/1",
        "www.mail.example.com/mail/u/1",
        "mail.example.com//mail/u/1",
        "mail.example.com/mail/u/%31",
        "mail.example.com:443/mail/u/1",
    ] {
        assert!(matches(rule, url), "{rule}");
    }
    assert!(!matches(
        "mail.example.com/mail/u/1",
        "https://mail.example.com/mail/u/0/#inbox"
    ));
    assert!(!matches(
        "mail.example.com/mail/u/1",
        "https://mail.example.com/mail/u/10/"
    ));
}

#[test]
fn query_rules() {
    let rule = "video.example/watch?v=AbC123";
    let yes = [
        "https://video.example/watch?v=AbC123",
        "https://video.example/watch?v=abc123",
        "https://www.video.example/watch?t=42&v=AbC123",
        "https://video.example/watch?v=AbC123&list=x&index=2",
        "https://video.example/watch?%76=AbC123",
        "https://video.example/watch?v=%41bC123",
        "https://video.example/watch/?v=AbC123#comments",
    ];
    for url in yes {
        assert!(matches(rule, url), "{url}");
    }
    let no = [
        "https://video.example/watch?v=Other",
        "https://video.example/watch?v=AbC1234",
        "https://video.example/watch",
        "https://video.example/watch?vv=AbC123",
        "https://video.example/watch#v=AbC123",
        "https://video.example/embed?v=AbC123",
    ];
    for url in no {
        assert!(!matches(rule, url), "{url}");
    }
    // Several pairs: all needed.
    let rule = "app.example/view?team=7&doc=42";
    assert!(matches(rule, "https://app.example/view?doc=42&x=1&team=7"));
    assert!(!matches(rule, "https://app.example/view?doc=42"));
    // A bare key only needs the key.
    assert!(matches(
        "app.example/view?private",
        "https://app.example/view?a=1&private=yes"
    ));
    assert!(!matches(
        "app.example/view?private",
        "https://app.example/view?a=1"
    ));
    // `+` and %20 are both spaces.
    assert!(matches(
        "app.example/search?q=my+name",
        "https://app.example/search?q=my%20name"
    ));
    // No query in the rule: any query matches.
    assert!(matches(
        "app.example/view",
        "https://app.example/view?doc=1"
    ));
}

#[test]
fn fragment_rules() {
    let rule = "mail.example.com/mail/u/1/#inbox/FMfcgzQx";
    let yes = [
        "https://mail.example.com/mail/u/1/#inbox/FMfcgzQx",
        "https://mail.example.com/mail/u/1/#inbox/fmfcgzqx",
        "https://mail.example.com/mail/u/1#inbox/FMfcgzQx/",
        "https://mail.example.com/mail/u/1/#inbox/FMfcgzQx?compose=new",
        "https://mail.example.com/mail/u/1/#inbox/FMfcgzQx/p2",
        "https://mail.example.com/mail/u/1/?ui=2#inbox/FMfcgzQx",
        "https://mail.example.com/mail/u/1/#inbox%2FFMfcgzQx",
    ];
    for url in yes {
        assert!(matches(rule, url), "{url}");
    }
    let no = [
        "https://mail.example.com/mail/u/1/#inbox",
        "https://mail.example.com/mail/u/1/#inbox/FMfcgzQxZ",
        "https://mail.example.com/mail/u/1/",
        "https://mail.example.com/mail/u/1/#sent/FMfcgzQx",
    ];
    for url in no {
        assert!(!matches(rule, url), "{url}");
    }
    // Hash routing and hashbangs.
    assert!(matches(
        "app.example/#/settings/billing",
        "https://app.example/#!/settings/billing/cards"
    ));
    assert!(matches(
        "app.example/#/settings",
        "https://app.example/index.html#/settings"
    ));
    // Chrome's scroll-to-text directive is not a fragment.
    assert!(matches(
        "app.example/doc",
        "https://app.example/doc#:~:text=secret"
    ));
    assert!(!matches(
        "app.example/doc#intro",
        "https://app.example/doc#:~:text=intro"
    ));
}

#[test]
fn host_only_rules_cover_the_whole_host_but_not_subdomains() {
    assert!(matches(
        "example.com",
        "https://example.com/anything?at=all#x"
    ));
    assert!(matches("example.com", "https://www.example.com/"));
    assert!(!matches("example.com", "https://sub.example.com/"));
    assert!(!matches("sub.example.com/x", "https://example.com/x"));
}

#[test]
fn files_and_odd_hosts() {
    let rule = "C:\\Users\\Someone\\Taxes 2026.pdf";
    assert!(matches(rule, "file:///C:/Users/Someone/Taxes%202026.pdf"));
    assert!(matches(rule, "file:///c:/users/someone/taxes 2026.pdf"));
    assert!(!matches(rule, "file:///C:/Users/Someone/Other.pdf"));
    assert!(matches(
        "file:///D:/Private",
        "file:///D:/Private/notes.txt"
    ));
    assert!(matches("[::1]:8080/admin", "http://[::1]:3000/admin/users"));
    assert!(matches(
        "localhost:3000/admin",
        "http://localhost:8080/admin"
    ));
    assert!(!matches("localhost/admin", "http://localhost/"));
}

#[test]
fn junk_never_matches_and_never_panics() {
    assert!(LinkRule::parse("").is_none());
    assert!(LinkRule::parse("https://").is_none());
    assert!(LinkRule::parse("///").is_none());
    let rules = LinkRules::new(&["example.com/x".to_string()]);
    for url in [
        "",
        " ",
        "%",
        "%%",
        "%zz",
        "%e2%82",
        "https://",
        "://",
        "#",
        "?",
        "a:b@c:d",
        "[",
        "[::1",
        "\u{0}",
        "é/ü",
        "example.com/x%",
    ] {
        let _ = rules.matches_url(url);
        let _ = normalize_link(url);
        let _ = rule_for_page(url);
    }
    assert!(rules.matches_url("example.com/x/%"));
    assert!(!rules.matches_url("example.com/x%"));
    assert!(!rules.matches_url(""));
    assert!(LinkRules::new::<String>(&[]).is_empty());
}

#[test]
fn rule_list_matching() {
    let rules = LinkRules::new(&[
        "mail.example.com/mail/u/1".to_string(),
        "docs.example.com/spreadsheets/d/1AbCdEfG".to_string(),
        "".to_string(),
    ]);
    assert_eq!(rules.len(), 2);
    assert!(rules.matches_url("https://docs.example.com/spreadsheets/d/1AbCdEfG/edit#gid=0"));
    assert!(rules.matches_url("https://mail.example.com/mail/u/1/#inbox"));
    assert!(!rules.matches_url("https://docs.example.com/spreadsheets/d/1Other/edit"));
    assert!(!rules.matches_url("https://mail.example.com/mail/u/0/#inbox"));
}

#[test]
fn cleaning_a_list() {
    let mut list = vec![
        " https://www.Example.com/A/ ".to_string(),
        "example.com/a".to_string(),
        "".to_string(),
        "https://".to_string(),
        "example.com/b".to_string(),
        "example.com/c".to_string(),
    ];
    clean_links(&mut list, 2);
    assert_eq!(list, vec!["example.com/A", "example.com/b"]);
}

#[test]
fn hide_this_page_rule() {
    let cases = [
        (
            "https://www.video.example/watch?v=AbC123&t=42s&utm_source=x&si=zz",
            "video.example/watch?v=AbC123",
        ),
        (
            "https://mail.example.com/mail/u/1/#inbox/FMfcgzQx",
            "mail.example.com/mail/u/1#inbox/FMfcgzQx",
        ),
        ("https://app.example/doc#:~:text=secret", "app.example/doc"),
        (
            "https://app.example/doc#intro:~:text=x",
            "app.example/doc#intro",
        ),
        ("https://example.com/", "example.com"),
        ("https://example.com/?fbclid=abc", "example.com"),
    ];
    for (page, want) in cases {
        let rule = rule_for_page(page);
        assert_eq!(rule, want, "{page}");
        // The rule always matches the page it came from.
        assert!(matches(&rule, page), "{page}");
    }
}
