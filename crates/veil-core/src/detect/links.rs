//! `private_link`: links in any text that carry a login or access token, a
//! one-time or authorization code, a key, a signature, a meeting passcode or
//! a magic sign-in, reset or invite path (rules in `crate::private_link`).
//! The whole link is covered: an address bar read by OCR, a link pasted in
//! a chat, a Jupyter URL printed in a terminal.

use std::sync::OnceLock;

use regex::Regex;

use super::context::Scan;
use crate::category::Category;
use crate::private_link::private_link_confidence;

fn link_pattern() -> &'static Regex {
    static P: OnceLock<Regex> = OnceLock::new();
    P.get_or_init(|| {
        // A built-in constant pattern; the tests compile it.
        Regex::new(r#"(?i)(?:https?://|www\.|localhost:[0-9]{2,5}/)[^\s<>"'`]+"#)
            .expect("built-in link pattern")
    })
}

pub(crate) fn scan(s: &mut Scan<'_>) {
    let lower = &s.lower;
    let has_link = lower.windows(3).any(|w| w == b"://")
        || lower.windows(4).any(|w| w == b"www.")
        || lower.windows(10).any(|w| w == b"localhost:");
    if !has_link {
        return;
    }
    let found: Vec<(std::ops::Range<usize>, f32)> = link_pattern()
        .find_iter(s.text)
        .filter_map(|m| {
            // Sentence punctuation after a link isn't part of it.
            let link = m
                .as_str()
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"']);
            let range = m.start()..m.start() + link.len();
            private_link_confidence(link).map(|c| (range, c))
        })
        .collect();
    for (range, confidence) in found {
        s.push(range, Category::PrivateLink, confidence, "private_link");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::AppClass;
    use crate::detect::TextOrigin;

    fn run(text: &str) -> Vec<(String, f32)> {
        let mut s = Scan::new(text, TextOrigin::Uia, AppClass::Other, false, false);
        scan(&mut s);
        s.out
            .iter()
            .map(|d| (text[d.range.clone()].to_string(), d.confidence))
            .collect()
    }

    #[test]
    fn covers_the_whole_link_without_trailing_punctuation() {
        let text =
            "Open http://localhost:8888/lab?token=0f1e2d3c4b5a69788796a5b4c3d2e1f0. Then go.";
        let found = run(text);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].0,
            "http://localhost:8888/lab?token=0f1e2d3c4b5a69788796a5b4c3d2e1f0"
        );
        let reset = run("(https://example.com/reset-password/FAKEa1b2c3d4e5f6g7h8i9)");
        assert_eq!(reset.len(), 1);
        assert!(reset[0].0.ends_with("i9"));
    }

    #[test]
    fn leaves_ordinary_links_alone() {
        assert!(
            run("see https://www.youtube.com/watch?v=dQw4w9WgXcQ and www.example.com").is_empty()
        );
        assert!(run("no links here, just a token=abc").is_empty());
    }
}
