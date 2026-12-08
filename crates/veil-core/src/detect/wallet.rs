//! Crypto wallets: addresses and balances.
//!
//! Addresses are validated by their own checksum wherever the format has one
//! (base58check, bech32/bech32m, CashAddr, Monero's Keccak checksum, EIP-55
//! mixed case), which makes a random token passing for one vanishingly rare.
//! Solana addresses have no checksum, so they need a wallet label or a Solana
//! mention to reach the default threshold. Balances are only hidden next to a
//! wallet label ("Balance", "Portfolio"...) so price tickers stay visible.

use std::ops::Range;
use std::sync::OnceLock;

use regex::Regex;

use crate::category::Category;

use super::TextOrigin;
use super::checksum::entropy;
use super::context::Scan;
use super::wallet_check::{
    BITCOIN_ALPHABET, RIPPLE_ALPHABET, base58_decode, base58check, bech32_decode, cashaddr,
    eip55_valid, monero_address, segwit_address,
};

struct Patterns {
    eth: Regex,
    base58: Regex,
    bech32: Regex,
    cashaddr: Regex,
    amount: Regex,
}

fn re(pattern: &str) -> Regex {
    // Built-in constant patterns; covered by `all_patterns_compile`.
    Regex::new(pattern).expect("built-in detector pattern")
}

/// Crypto tickers a balance is written in.
const TICKERS: &str = concat!(
    "BTC|ETH|SOL|XMR|LTC|DOGE|USDT|USDC|BNB|XRP|ADA|TRX|BCH|DAI|MATIC|POL|AVAX|DOT|LINK|SHIB|",
    "PEPE|TON|ARB|OP|ATOM|WETH|WBTC|BUSD|XLM|ETC|NEAR|APT|SUI|sats|SATS|sat|gwei|GWEI"
);

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        eth: re(r"0[xX][0-9a-fA-F]{40}"),
        base58: re(r"[1-9A-HJ-NP-Za-km-z]{25,106}"),
        bech32: re(r"(?i:bc1|ltc1|addr1)[02-9ac-hj-np-zAC-HJ-NP-Z]{6,110}"),
        cashaddr: re(r"(?i:bitcoincash:)?[qpQP][02-9ac-hj-np-zAC-HJ-NP-Z]{41}"),
        // "$12,345.67", "0.4213 ETH", "€ 1 234,50", "₿0.05".
        amount: re(&format!(
            concat!(
                r"(?:[$€£¥₿Ξ][ ]?)?(?:[0-9]{{1,3}}(?:[, ][0-9]{{3}})+|[0-9]+)(?:[.,][0-9]{{1,18}})?",
                r"(?:[ ]?(?:{}))?(?-u:\b)"
            ),
            TICKERS
        )),
    })
}

/// Labels that say an address or amount is someone's wallet.
const WALLET_LABELS: &[&str] = &[
    "wallet",
    "address",
    "receive",
    "receiving",
    "deposit",
    "send to",
    "recipient",
    "withdraw",
    "payout",
    "bitcoin",
    "btc",
    "ethereum",
    "eth",
    "solana",
    "sol",
    "monero",
    "xmr",
    "litecoin",
    "dogecoin",
    "tron",
    "usdt",
    "public key",
    "pubkey",
    "account",
];

/// Words that make a Solana-shaped string likely to be one.
const SOLANA_WORDS: &[&str] = &["solana", "phantom", "solflare", "backpack", "solscan"];

/// Labels right before an amount that make it a wallet balance.
const BALANCE_LABELS: &[&str] = &[
    "balance",
    "wallet",
    "portfolio",
    "holdings",
    "available",
    "total value",
    "net worth",
    "your assets",
    "estimated value",
    "spendable",
];

/// Words that say the page is about crypto (for fiat balances).
const CRYPTO_WORDS: &[&str] = &[
    "wallet", "crypto", "bitcoin", "ethereum", "solana", "metamask", "phantom", "exodus", "ledger",
    "trezor", "coinbase", "binance", "kraken", "btc", "eth", "usdt", "usdc",
];

pub(crate) fn scan(s: &mut Scan<'_>) {
    let p = patterns();
    let mut found: Vec<(Range<usize>, f32, &'static str)> = Vec::new();
    if s.has_digit {
        eth(s, &p.eth, &mut found);
        base58(s, &p.base58, &mut found);
        bech32(s, &p.bech32, &mut found);
        bitcoin_cash(s, &p.cashaddr, &mut found);
    }
    let addresses = !found.is_empty();
    if s.has_digit {
        balances(s, &p.amount, addresses, &mut found);
    }
    for (r, conf, id) in found {
        s.push(r, Category::CryptoWallet, conf, id);
    }
}

/// Is `r` a whole token? Addresses sit in URLs ("/address/<addr>") and after
/// "bitcoin:" URIs, so '/', ':' and '.' may touch them; letters, digits and
/// base64 symbols may not.
fn whole(s: &Scan<'_>, r: &Range<usize>) -> bool {
    let free = |b: Option<u8>| {
        b.is_none_or(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'+' | b'=' | b'_' | b'-')))
    };
    free(s.before(r.start)) && free(s.at(r.end))
}

fn labeled(s: &Scan<'_>, start: usize) -> bool {
    s.label_before(start, 60, WALLET_LABELS)
}

fn eth(s: &Scan<'_>, re: &Regex, found: &mut Vec<(Range<usize>, f32, &'static str)>) {
    if !s.lower.windows(2).any(|w| w == b"0x") {
        return;
    }
    for m in re.find_iter(s.text) {
        let r = m.range();
        if !whole(s, &r) {
            continue;
        }
        let hex = &m.as_str()[2..];
        let b = hex.as_bytes();
        let upper = b.iter().any(u8::is_ascii_uppercase);
        let lower = b.iter().any(u8::is_ascii_lowercase);
        let mut conf: f32 = if entropy(b) < 2.5 {
            // The zero address, 0xffff..., placeholders.
            0.3
        } else if upper && lower {
            if eip55_valid(hex) {
                0.92
            } else if s.origin == TextOrigin::Ocr {
                // OCR swaps case on look-alike letters (c/C, f/F...).
                0.7
            } else {
                0.5
            }
        } else {
            0.75
        };
        if labeled(s, r.start) {
            conf += 0.1;
        }
        found.push((r, conf.min(0.97), "eth_address"));
    }
}

fn base58(s: &Scan<'_>, re: &Regex, found: &mut Vec<(Range<usize>, f32, &'static str)>) {
    let mut solana_page: Option<bool> = None;
    for m in re.find_iter(s.text) {
        let r = m.range();
        if !whole(s, &r) {
            continue;
        }
        let t = m.as_str().as_bytes();
        let label = labeled(s, r.start);
        let bonus = if label { 0.03 } else { 0.0 };
        if matches!(t.len(), 95 | 106) && matches!(t[0], b'4' | b'8') {
            if monero_address(t) {
                found.push((r, 0.95 + bonus, "xmr_address"));
            }
            continue;
        }
        if t.len() <= 35 {
            if t[0] == b'r'
                && let Some(p) = base58check(t, RIPPLE_ALPHABET)
                && p.len() == 21
                && p[0] == 0
            {
                found.push((r, 0.92 + bonus, "xrp_address"));
                continue;
            }
            if let Some(p) = base58check(t, BITCOIN_ALPHABET)
                && p.len() == 21
            {
                let id = match p[0] {
                    0x00 | 0x05 => Some("btc_address"),
                    0x30 | 0x32 => Some("ltc_address"),
                    0x1e | 0x16 => Some("doge_address"),
                    0x41 => Some("trx_address"),
                    _ => None,
                };
                if let Some(id) = id {
                    found.push((r, 0.92 + bonus, id));
                    continue;
                }
            }
        }
        // Solana: a 32-byte public key, no checksum. Random base58 of this
        // length nearly always mixes cases and digits; identifiers don't.
        if (32..=44).contains(&t.len())
            && t.iter().any(u8::is_ascii_digit)
            && t.iter().any(u8::is_ascii_uppercase)
            && t.iter().any(u8::is_ascii_lowercase)
            && entropy(t) >= 3.5
            && base58_decode(t, BITCOIN_ALPHABET).is_some_and(|d| d.len() == 32)
        {
            let page = *solana_page.get_or_insert_with(|| s.mentions(SOLANA_WORDS));
            let conf = if label {
                0.8
            } else if page {
                0.65
            } else {
                0.45
            };
            found.push((r, conf, "sol_address"));
        }
    }
}

fn bech32(s: &Scan<'_>, re: &Regex, found: &mut Vec<(Range<usize>, f32, &'static str)>) {
    for m in re.find_iter(s.text) {
        let r = m.range();
        if !whole(s, &r) {
            continue;
        }
        let t = m.as_str();
        let bonus = if labeled(s, r.start) { 0.03 } else { 0.0 };
        let low = t.to_ascii_lowercase();
        if low.starts_with("bc1") && segwit_address(t, "bc") {
            found.push((r, 0.93 + bonus, "btc_address"));
        } else if low.starts_with("ltc1") && segwit_address(t, "ltc") {
            found.push((r, 0.93 + bonus, "ltc_address"));
        } else if low.starts_with("addr1")
            && bech32_decode(t, 130).is_some_and(|(hrp, data, _)| hrp == "addr" && data.len() >= 40)
        {
            found.push((r, 0.9 + bonus, "ada_address"));
        }
    }
}

fn bitcoin_cash(s: &Scan<'_>, re: &Regex, found: &mut Vec<(Range<usize>, f32, &'static str)>) {
    for m in re.find_iter(s.text) {
        let r = m.range();
        if !whole(s, &r) {
            continue;
        }
        let t = m.as_str();
        let payload = t.rsplit(':').next().unwrap_or(t);
        if cashaddr(payload) {
            let bonus = if labeled(s, r.start) { 0.03 } else { 0.0 };
            found.push((r, 0.92 + bonus, "bch_address"));
        }
    }
}

fn balances(
    s: &Scan<'_>,
    re: &Regex,
    addresses: bool,
    found: &mut Vec<(Range<usize>, f32, &'static str)>,
) {
    let mut crypto_page: Option<bool> = None;
    for m in re.find_iter(s.text) {
        let r = m.range();
        let t = m.as_str();
        // Trim a separator the pattern may have taken at the end.
        let t_trim = t.trim_end_matches([' ', ',', '.']);
        let r = r.start..r.start + t_trim.len();
        if s.before(r.start).is_some_and(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b',' | b'/' | b'-' | b':' | b'#')
        }) || s
            .at(r.end)
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'%')
        {
            continue;
        }
        let first = t_trim.as_bytes()[0];
        let fiat = !first.is_ascii_digit();
        let ticker = t_trim
            .bytes()
            .last()
            .is_some_and(|b| b.is_ascii_alphabetic());
        if !fiat && !ticker {
            continue;
        }
        if !s.label_before(r.start, 48, BALANCE_LABELS) {
            continue;
        }
        let conf = if ticker {
            0.85
        } else if addresses || *crypto_page.get_or_insert_with(|| s.mentions(CRYPTO_WORDS)) {
            0.75
        } else {
            continue;
        };
        found.push((r, conf, "wallet_balance"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_patterns_compile() {
        let _ = patterns();
    }
}
