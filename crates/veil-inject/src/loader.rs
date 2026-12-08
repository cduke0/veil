//! Veil's loader line inside `discord_desktop_core/index.js`: building it,
//! finding it, adding it and removing it. Pure text logic, no I/O.
//!
//! Every edit preserves the rest of the file byte for byte: other mods' lines,
//! the line endings, a UTF-8 BOM, and UTF-16 files (decoded, edited, encoded
//! back with the same byte order). The line Veil writes is pure ASCII (the
//! path is escaped with `\uXXXX` for anything outside printable ASCII), so it
//! is valid in any encoding Node can read.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::LOADER_MARKER;

/// The full loader line for `mod_main_js`, without a line ending.
pub fn loader_line(mod_main_js: &Path) -> String {
    format!(
        "try {{ require({}); }} catch (e) {{ console.error(\"[veil] loader failed\", e); }} {LOADER_MARKER}",
        js_string_literal(&path_units(mod_main_js))
    )
}

/// UTF-16 code units of a path. On Windows this keeps unpaired surrogates,
/// which JS strings can represent too.
pub fn path_units(p: &Path) -> Vec<u16> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        p.as_os_str().encode_wide().collect()
    }
    #[cfg(not(windows))]
    {
        p.to_string_lossy().encode_utf16().collect()
    }
}

fn units_to_path(units: &[u16]) -> PathBuf {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        PathBuf::from(OsString::from_wide(units))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(OsString::from(String::from_utf16_lossy(units)))
    }
}

/// A double-quoted, pure-ASCII JS string literal for these UTF-16 units.
pub fn js_string_literal(units: &[u16]) -> String {
    let mut out = String::with_capacity(units.len() + 2);
    out.push('"');
    for &u in units {
        match u {
            0x5C => out.push_str("\\\\"),
            0x22 => out.push_str("\\\""),
            0x0A => out.push_str("\\n"),
            0x0D => out.push_str("\\r"),
            0x09 => out.push_str("\\t"),
            0x20..=0x7E => out.push(u as u8 as char),
            _ => out.push_str(&format!("\\u{u:04x}")),
        }
    }
    out.push('"');
    out
}

/// Parses a JS string literal (`"..."`, `'...'` or a template literal without
/// substitutions) at the start of `s`. Returns the UTF-16 units and the number
/// of bytes consumed.
pub fn parse_js_string(s: &str) -> Option<(Vec<u16>, usize)> {
    let mut chars = s.char_indices();
    let (_, quote) = chars.next()?;
    if !matches!(quote, '"' | '\'' | '`') {
        return None;
    }
    let mut out: Vec<u16> = Vec::new();
    let bytes = s.as_bytes();
    let mut i = quote.len_utf8();
    while i < s.len() {
        let c = s[i..].chars().next()?;
        if c == quote {
            return Some((out, i + 1));
        }
        if quote == '`' && c == '$' && bytes.get(i + 1) == Some(&b'{') {
            return None; // template substitution: not a plain path
        }
        if c == '\\' {
            let esc = s[i + 1..].chars().next()?;
            i += 1 + esc.len_utf8();
            match esc {
                'n' => out.push(0x0A),
                'r' => out.push(0x0D),
                't' => out.push(0x09),
                'b' => out.push(0x08),
                'f' => out.push(0x0C),
                'v' => out.push(0x0B),
                '0' => out.push(0),
                '\r' | '\n' | '\u{2028}' | '\u{2029}' => {} // line continuation
                'x' => {
                    let hex = s.get(i..i + 2)?;
                    out.push(u16::from_str_radix(hex, 16).ok()?);
                    i += 2;
                }
                'u' => {
                    if bytes.get(i) == Some(&b'{') {
                        let end = s[i..].find('}')? + i;
                        let cp = u32::from_str_radix(&s[i + 1..end], 16).ok()?;
                        let ch = char::from_u32(cp)?;
                        let mut buf = [0u16; 2];
                        out.extend_from_slice(ch.encode_utf16(&mut buf));
                        i = end + 1;
                    } else {
                        let hex = s.get(i..i + 4)?;
                        out.push(u16::from_str_radix(hex, 16).ok()?);
                        i += 4;
                    }
                }
                other => {
                    let mut buf = [0u16; 2];
                    out.extend_from_slice(other.encode_utf16(&mut buf));
                }
            }
            continue;
        }
        if quote != '`' && (c == '\n' || c == '\r') {
            return None; // unterminated
        }
        let mut buf = [0u16; 2];
        out.extend_from_slice(c.encode_utf16(&mut buf));
        i += c.len_utf8();
    }
    None
}

/// The string arguments of every `require("...")` call in `js`, in order.
/// Calls with a non-literal argument are skipped.
pub fn require_targets(js: &str) -> Vec<String> {
    require_targets_units(js)
        .into_iter()
        .map(|u| String::from_utf16_lossy(&u))
        .collect()
}

fn require_targets_units(js: &str) -> Vec<Vec<u16>> {
    let mut out = Vec::new();
    let mut rest = js;
    while let Some(pos) = rest.find("require") {
        let before = &rest[..pos];
        let after = &rest[pos + "require".len()..];
        rest = after;
        // Skip identifiers that merely end in "require" (e.g. `myrequire`).
        if before
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$')
        {
            continue;
        }
        let trimmed = after.trim_start();
        let Some(args) = trimmed.strip_prefix('(') else {
            continue;
        };
        let args = args.trim_start();
        if let Some((units, _)) = parse_js_string(args) {
            out.push(units);
        }
    }
    out
}

/// How a file's text is stored on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEncoding {
    /// UTF-8, ASCII or an ANSI code page: edited as bytes.
    Bytes,
    /// UTF-8 with a byte order mark.
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

#[derive(Debug, thiserror::Error)]
pub enum TextError {
    #[error("index.js is UTF-16 but not valid UTF-16")]
    BadUtf16,
}

struct Decoded {
    encoding: TextEncoding,
    /// The text as bytes (UTF-16 is converted to UTF-8), without any BOM.
    body: Vec<u8>,
}

fn decode(raw: &[u8]) -> Result<Decoded, TextError> {
    if let Some(rest) = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Ok(Decoded {
            encoding: TextEncoding::Utf8Bom,
            body: rest.to_vec(),
        });
    }
    let utf16 = |rest: &[u8], le: bool| -> Result<Vec<u8>, TextError> {
        let (pairs, odd) = rest.as_chunks::<2>();
        if !odd.is_empty() {
            return Err(TextError::BadUtf16);
        }
        let units: Vec<u16> = pairs
            .iter()
            .map(|&c| {
                if le {
                    u16::from_le_bytes(c)
                } else {
                    u16::from_be_bytes(c)
                }
            })
            .collect();
        String::from_utf16(&units)
            .map(String::into_bytes)
            .map_err(|_| TextError::BadUtf16)
    };
    if let Some(rest) = raw.strip_prefix(&[0xFF, 0xFE]) {
        return Ok(Decoded {
            encoding: TextEncoding::Utf16Le,
            body: utf16(rest, true)?,
        });
    }
    if let Some(rest) = raw.strip_prefix(&[0xFE, 0xFF]) {
        return Ok(Decoded {
            encoding: TextEncoding::Utf16Be,
            body: utf16(rest, false)?,
        });
    }
    Ok(Decoded {
        encoding: TextEncoding::Bytes,
        body: raw.to_vec(),
    })
}

fn encode(encoding: TextEncoding, body: &[u8]) -> Vec<u8> {
    match encoding {
        TextEncoding::Bytes => body.to_vec(),
        TextEncoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], body].concat(),
        TextEncoding::Utf16Le | TextEncoding::Utf16Be => {
            // The body came from a valid UTF-16 decode plus ASCII edits, so it is UTF-8.
            let text = String::from_utf8_lossy(body);
            let le = encoding == TextEncoding::Utf16Le;
            let mut out = if le {
                vec![0xFF, 0xFE]
            } else {
                vec![0xFE, 0xFF]
            };
            for u in text.encode_utf16() {
                out.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
            }
            out
        }
    }
}

/// One line: its content and its terminator (`\r\n`, `\n` or nothing).
struct Line<'a> {
    text: &'a [u8],
    eol: &'a [u8],
}

fn split_lines(body: &[u8]) -> Vec<Line<'_>> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (i, &b) in body.iter().enumerate() {
        if b == b'\n' {
            let end = if i > start && body[i - 1] == b'\r' {
                i - 1
            } else {
                i
            };
            lines.push(Line {
                text: &body[start..end],
                eol: &body[end..=i],
            });
            start = i + 1;
        }
    }
    if start < body.len() {
        lines.push(Line {
            text: &body[start..],
            eol: &[],
        });
    }
    lines
}

/// The line ending to use for a new line: whatever the file already uses,
/// CRLF (Discord's own convention on Windows) when it has none.
fn preferred_eol(body: &[u8]) -> &'static [u8] {
    match body.iter().position(|&b| b == b'\n') {
        Some(i) if i > 0 && body[i - 1] == b'\r' => b"\r\n",
        Some(_) => b"\n",
        None => b"\r\n",
    }
}

fn trim_ascii(s: &[u8]) -> &[u8] {
    let start = s
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(s.len());
    let end = s
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(start, |i| i + 1);
    &s[start..end]
}

/// Is this line (without its terminator) Veil's loader line?
pub fn is_veil_line(text: &[u8]) -> bool {
    let t = trim_ascii(text);
    t.ends_with(LOADER_MARKER.as_bytes()) && t.starts_with(b"try")
}

/// Every line of the file that is not Veil's, as text (for other-mod
/// detection). Lossy for non-UTF-8 bytes.
pub fn foreign_lines(raw: &[u8]) -> Vec<String> {
    let Ok(d) = decode(raw) else {
        return Vec::new();
    };
    split_lines(&d.body)
        .into_iter()
        .filter(|l| !is_veil_line(l.text))
        .map(|l| String::from_utf8_lossy(l.text).into_owned())
        .collect()
}

/// The `require` target of Veil's loader line, if the file has one.
pub fn find_loader(raw: &[u8]) -> Option<PathBuf> {
    let d = decode(raw).ok()?;
    let line = split_lines(&d.body)
        .into_iter()
        .find(|l| is_veil_line(l.text))?;
    let text = String::from_utf8_lossy(line.text);
    let units = require_targets_units(&text).into_iter().next()?;
    Some(units_to_path(&units))
}

/// Does the file contain Veil's loader line?
pub fn has_loader(raw: &[u8]) -> bool {
    decode(raw).is_ok_and(|d| split_lines(&d.body).iter().any(|l| is_veil_line(l.text)))
}

/// Adds Veil's line (or rewrites an existing one in place) so the file has
/// exactly one, equal to `line`. Returns `None` when nothing needs to change.
pub fn apply_inject(raw: &[u8], line: &str) -> Result<Option<Vec<u8>>, TextError> {
    let d = decode(raw)?;
    let lines = split_lines(&d.body);
    let mut out: Vec<u8> = Vec::with_capacity(d.body.len() + line.len() + 2);
    let mut placed = false;
    for l in &lines {
        if is_veil_line(l.text) {
            if !placed {
                out.extend_from_slice(line.as_bytes());
                out.extend_from_slice(l.eol);
                placed = true;
            }
            // Later duplicates are dropped.
        } else {
            out.extend_from_slice(l.text);
            out.extend_from_slice(l.eol);
        }
    }
    if !placed {
        let mut fresh = Vec::with_capacity(out.len() + line.len() + 2);
        fresh.extend_from_slice(line.as_bytes());
        fresh.extend_from_slice(preferred_eol(&d.body));
        fresh.extend_from_slice(&out);
        out = fresh;
    }
    if out == d.body {
        return Ok(None);
    }
    Ok(Some(encode(d.encoding, &out)))
}

/// Removes every Veil line (with its terminator). Returns `None` when the file
/// has none.
pub fn apply_uninject(raw: &[u8]) -> Result<Option<Vec<u8>>, TextError> {
    let d = decode(raw)?;
    let lines = split_lines(&d.body);
    if !lines.iter().any(|l| is_veil_line(l.text)) {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(d.body.len());
    for l in lines.iter().filter(|l| !is_veil_line(l.text)) {
        out.extend_from_slice(l.text);
        out.extend_from_slice(l.eol);
    }
    Ok(Some(encode(d.encoding, &out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VANILLA_CRLF: &[u8] = b"module.exports = require('./core.asar');\r\n";

    fn main_js() -> PathBuf {
        PathBuf::from(r"C:\Users\Test User\AppData\Local\Veil\app\mod\main.js")
    }

    #[test]
    fn line_shape_matches_contract() {
        assert_eq!(
            loader_line(&main_js()),
            r#"try { require("C:\\Users\\Test User\\AppData\\Local\\Veil\\app\\mod\\main.js"); } catch (e) { console.error("[veil] loader failed", e); } // veil-loader"#
        );
    }

    #[test]
    fn escapes_quotes_and_non_ascii() {
        let units: Vec<u16> = "C:\\Jos\u{e9}\\\"q\"\\\u{1F600}".encode_utf16().collect();
        let lit = js_string_literal(&units);
        assert!(lit.is_ascii());
        assert_eq!(lit, r#""C:\\Jos\u00e9\\\"q\"\\\ud83d\ude00""#);
        let (back, used) = parse_js_string(&lit).unwrap();
        assert_eq!(back, units);
        assert_eq!(used, lit.len());
    }

    #[test]
    fn parses_other_quote_styles() {
        let (u, _) = parse_js_string(r"'a\'b\x41\u{1F600}'").unwrap();
        assert_eq!(String::from_utf16(&u).unwrap(), "a'bA\u{1F600}");
        let (u, _) = parse_js_string("`C:/x/y.js`").unwrap();
        assert_eq!(String::from_utf16(&u).unwrap(), "C:/x/y.js");
        assert!(parse_js_string("`${x}`").is_none());
        assert!(parse_js_string("\"open").is_none());
        assert!(parse_js_string("abc").is_none());
    }

    #[test]
    fn require_targets_finds_literals_only() {
        let js = r#"require("a"); const x = myrequire("b"); require( './c' ); require(dyn); require `d`"#;
        assert_eq!(require_targets(js), vec!["a", "./c"]);
    }

    #[test]
    fn inject_prepends_with_file_line_ending() {
        let out = apply_inject(VANILLA_CRLF, "try { x } // veil-loader")
            .unwrap()
            .unwrap();
        assert_eq!(
            out,
            b"try { x } // veil-loader\r\nmodule.exports = require('./core.asar');\r\n"
        );
        let lf = b"require(\"bd\");\nmodule.exports = require(\"./core.asar\");";
        let out = apply_inject(lf, "try { x } // veil-loader")
            .unwrap()
            .unwrap();
        assert_eq!(
            out,
            b"try { x } // veil-loader\nrequire(\"bd\");\nmodule.exports = require(\"./core.asar\");"
        );
    }

    #[test]
    fn inject_without_newline_uses_crlf_and_uninject_restores_exactly() {
        let raw = b"module.exports = require('./core.asar');";
        let injected = apply_inject(raw, "try { x } // veil-loader")
            .unwrap()
            .unwrap();
        assert_eq!(
            injected,
            b"try { x } // veil-loader\r\nmodule.exports = require('./core.asar');"
        );
        assert_eq!(apply_uninject(&injected).unwrap().unwrap(), raw);
    }

    #[test]
    fn inject_is_idempotent_and_updates_in_place() {
        let once = apply_inject(VANILLA_CRLF, "try { a } // veil-loader")
            .unwrap()
            .unwrap();
        assert!(
            apply_inject(&once, "try { a } // veil-loader")
                .unwrap()
                .is_none()
        );
        // BD put its line above ours; the update keeps our position.
        let mixed = b"require(\"bd\");\r\ntry { old } // veil-loader\r\nmodule.exports = require('./core.asar');\r\n";
        let updated = apply_inject(mixed, "try { new } // veil-loader")
            .unwrap()
            .unwrap();
        assert_eq!(
            updated,
            b"require(\"bd\");\r\ntry { new } // veil-loader\r\nmodule.exports = require('./core.asar');\r\n"
        );
    }

    #[test]
    fn duplicate_veil_lines_collapse_to_one() {
        let dup = b"try { a } // veil-loader\ntry { b } // veil-loader\nrest\n";
        let out = apply_inject(dup, "try { c } // veil-loader")
            .unwrap()
            .unwrap();
        assert_eq!(out, b"try { c } // veil-loader\nrest\n");
    }

    #[test]
    fn uninject_leaves_everything_else() {
        let f = b"require(\"C:\\\\bd\\\\betterdiscord.asar\");\r\ntry { a } // veil-loader\r\nmodule.exports = require('./core.asar');\r\n";
        let out = apply_uninject(f).unwrap().unwrap();
        assert_eq!(
            out,
            b"require(\"C:\\\\bd\\\\betterdiscord.asar\");\r\nmodule.exports = require('./core.asar');\r\n"
        );
        assert!(apply_uninject(&out).unwrap().is_none());
    }

    #[test]
    fn bom_and_utf16_are_preserved() {
        let bom = [&[0xEF, 0xBB, 0xBF][..], VANILLA_CRLF].concat();
        let out = apply_inject(&bom, "try { a } // veil-loader")
            .unwrap()
            .unwrap();
        assert!(out.starts_with(&[0xEF, 0xBB, 0xBF, b't']));
        assert_eq!(apply_uninject(&out).unwrap().unwrap(), bom);

        let text = "module.exports = require('./core.asar'); // caf\u{e9}\r\n";
        let mut le = vec![0xFF, 0xFE];
        for u in text.encode_utf16() {
            le.extend_from_slice(&u.to_le_bytes());
        }
        let out = apply_inject(&le, &loader_line(&main_js()))
            .unwrap()
            .unwrap();
        assert_eq!(&out[..2], &[0xFF, 0xFE]);
        assert_eq!(find_loader(&out), Some(main_js()));
        assert_eq!(apply_uninject(&out).unwrap().unwrap(), le);

        let mut be = vec![0xFE, 0xFF];
        for u in text.encode_utf16() {
            be.extend_from_slice(&u.to_be_bytes());
        }
        let out = apply_inject(&be, "try { a } // veil-loader")
            .unwrap()
            .unwrap();
        assert_eq!(&out[..2], &[0xFE, 0xFF]);
        assert_eq!(apply_uninject(&out).unwrap().unwrap(), be);
    }

    #[test]
    fn non_utf8_bytes_survive() {
        // Latin-1 "é" in a comment: not valid UTF-8, must round-trip untouched.
        let raw = b"// caf\xE9\nmodule.exports = require('./core.asar');\n";
        let out = apply_inject(raw, "try { a } // veil-loader")
            .unwrap()
            .unwrap();
        assert_eq!(apply_uninject(&out).unwrap().unwrap(), raw);
    }

    #[test]
    fn find_loader_round_trips_path() {
        let p = PathBuf::from("C:\\Users\\J\u{f6}rg\\Veil\\mod\\main.js");
        let f = apply_inject(VANILLA_CRLF, &loader_line(&p))
            .unwrap()
            .unwrap();
        assert!(has_loader(&f));
        assert_eq!(find_loader(&f), Some(p));
        assert_eq!(find_loader(VANILLA_CRLF), None);
        assert_eq!(
            foreign_lines(&f),
            vec!["module.exports = require('./core.asar');"]
        );
    }

    #[test]
    fn veil_line_detection_is_strict() {
        assert!(is_veil_line(
            b"  try { require(\"x\"); } catch (e) {} // veil-loader  "
        ));
        assert!(!is_veil_line(b"require(\"x\"); // veil-loader"));
        assert!(!is_veil_line(b"try { require(\"x\"); } catch (e) {}"));
    }
}
