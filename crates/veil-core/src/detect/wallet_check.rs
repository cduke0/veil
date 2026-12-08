//! Address formats and checksums for crypto wallets: base58 and base58check
//! (Bitcoin, Litecoin, Dogecoin, Tron, XRP), Monero's block base58, bech32 and
//! bech32m (segwit, Cardano), CashAddr (Bitcoin Cash) and Keccak-256 (EIP-55
//! mixed-case Ethereum addresses, Monero checksums).
//!
//! Small and dependency-free on purpose: veil-core also builds for wasm32.

use super::checksum::sha256;

pub(crate) const BITCOIN_ALPHABET: &[u8; 58] =
    b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
pub(crate) const RIPPLE_ALPHABET: &[u8; 58] =
    b"rpshnaf39wBUDNEGHJKLM4PQRST7VWXYZ2bcdeCg65jkm8oFqi1tuvAxyz";

fn digit(alphabet: &[u8; 58], c: u8) -> Option<u32> {
    alphabet.iter().position(|&a| a == c).map(|p| p as u32)
}

/// Decode base58 (`alphabet[0]` is the zero digit). `None` on a byte outside
/// the alphabet.
pub(crate) fn base58_decode(s: &[u8], alphabet: &[u8; 58]) -> Option<Vec<u8>> {
    // Little-endian big number, multiplied by 58 per digit.
    let mut num: Vec<u8> = Vec::with_capacity(s.len());
    for &c in s {
        let mut carry = digit(alphabet, c)?;
        for b in num.iter_mut() {
            carry += u32::from(*b) * 58;
            *b = (carry & 0xff) as u8;
            carry >>= 8;
        }
        while carry > 0 {
            num.push((carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    let zeros = s.iter().take_while(|&&c| c == alphabet[0]).count();
    num.extend(std::iter::repeat_n(0, zeros));
    num.reverse();
    Some(num)
}

/// Decode base58check: the payload (version byte first) when the last four
/// bytes are the double SHA-256 checksum of the rest.
pub(crate) fn base58check(s: &[u8], alphabet: &[u8; 58]) -> Option<Vec<u8>> {
    let mut data = base58_decode(s, alphabet)?;
    if data.len() < 5 {
        return None;
    }
    let split = data.len() - 4;
    let check = sha256(&sha256(&data[..split]));
    if check[..4] != data[split..] {
        return None;
    }
    data.truncate(split);
    Some(data)
}

/// Monero's base58: 8-byte blocks, each written as 11 digits (a shorter last
/// block uses fewer).
pub(crate) fn monero_base58_decode(s: &[u8]) -> Option<Vec<u8>> {
    const DIGITS_FOR_BYTES: [usize; 9] = [0, 2, 3, 5, 6, 7, 9, 10, 11];
    let mut out = Vec::with_capacity(s.len() * 8 / 11 + 8);
    for chunk in s.chunks(11) {
        let bytes = DIGITS_FOR_BYTES.iter().position(|&n| n == chunk.len())?;
        let mut num: u128 = 0;
        for &c in chunk {
            num = num * 58 + u128::from(digit(BITCOIN_ALPHABET, c)?);
        }
        if num >> (8 * bytes) != 0 {
            return None;
        }
        out.extend_from_slice(&num.to_be_bytes()[16 - bytes..]);
    }
    Some(out)
}

/// A valid Monero mainnet address: standard, subaddress or integrated.
pub(crate) fn monero_address(s: &[u8]) -> bool {
    let Some(data) = monero_base58_decode(s) else {
        return false;
    };
    if !matches!(data.len(), 69 | 77) || !matches!(data[0], 18 | 19 | 42) {
        return false;
    }
    let split = data.len() - 4;
    keccak256(&data[..split])[..4] == data[split..]
}

const BECH32_CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bech32Variant {
    Bech32,
    Bech32m,
}

fn bech32_polymod(values: impl Iterator<Item = u8>) -> u32 {
    const GEN: [u32; 5] = [
        0x3b6a_57b2,
        0x2650_8e6d,
        0x1ea1_19fa,
        0x3d42_33dd,
        0x2a14_62b3,
    ];
    let mut chk: u32 = 1;
    for v in values {
        let top = chk >> 25;
        chk = ((chk & 0x01ff_ffff) << 5) ^ u32::from(v);
        for (i, g) in GEN.iter().enumerate() {
            if (top >> i) & 1 == 1 {
                chk ^= g;
            }
        }
    }
    chk
}

fn hrp_expand(hrp: &[u8]) -> impl Iterator<Item = u8> + '_ {
    hrp.iter()
        .map(|c| c >> 5)
        .chain(std::iter::once(0))
        .chain(hrp.iter().map(|c| c & 31))
}

/// Decode a bech32/bech32m string: (lowercase hrp, 5-bit data without the
/// checksum, variant). Mixed case is invalid; `max_len` caps the length
/// (90 for segwit, more for Cardano).
pub(crate) fn bech32_decode(s: &str, max_len: usize) -> Option<(String, Vec<u8>, Bech32Variant)> {
    let b = s.as_bytes();
    if b.len() < 8 || b.len() > max_len {
        return None;
    }
    let upper = b.iter().any(u8::is_ascii_uppercase);
    let lower = b.iter().any(u8::is_ascii_lowercase);
    if upper && lower {
        return None;
    }
    let low = s.to_ascii_lowercase();
    let pos = low.rfind('1')?;
    let (hrp, rest) = (&low.as_bytes()[..pos], &low.as_bytes()[pos + 1..]);
    if hrp.is_empty() || rest.len() < 6 || !hrp.iter().all(|c| (33..=126).contains(c)) {
        return None;
    }
    let data: Vec<u8> = rest
        .iter()
        .map(|&c| BECH32_CHARSET.iter().position(|&x| x == c).map(|p| p as u8))
        .collect::<Option<_>>()?;
    let variant = match bech32_polymod(hrp_expand(hrp).chain(data.iter().copied())) {
        1 => Bech32Variant::Bech32,
        0x2bc8_30a3 => Bech32Variant::Bech32m,
        _ => return None,
    };
    let payload = data[..data.len() - 6].to_vec();
    Some((String::from_utf8_lossy(hrp).into_owned(), payload, variant))
}

/// Regroup bits (5 -> 8 without padding, as segwit programs are stored).
pub(crate) fn convert_bits(data: &[u8], from: u32, to: u32, pad: bool) -> Option<Vec<u8>> {
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let max = (1u32 << to) - 1;
    let mut out = Vec::with_capacity(data.len() * from as usize / to as usize + 1);
    for &v in data {
        if u32::from(v) >> from != 0 {
            return None;
        }
        acc = (acc << from) | u32::from(v);
        bits += from;
        while bits >= to {
            bits -= to;
            out.push(((acc >> bits) & max) as u8);
        }
    }
    if pad {
        if bits > 0 {
            out.push(((acc << (to - bits)) & max) as u8);
        }
    } else if bits >= from || ((acc << (to - bits)) & max) != 0 {
        return None;
    }
    Some(out)
}

/// A valid segwit address for `hrp` ("bc", "ltc"): witness version 0 with a
/// 20 or 32-byte program in bech32, or version 1-16 in bech32m.
pub(crate) fn segwit_address(s: &str, hrp: &str) -> bool {
    let Some((h, data, variant)) = bech32_decode(s, 90) else {
        return false;
    };
    let Some((&version, program)) = data.split_first() else {
        return false;
    };
    if h != hrp || version > 16 {
        return false;
    }
    let Some(program) = convert_bits(program, 5, 8, false) else {
        return false;
    };
    if !(2..=40).contains(&program.len()) {
        return false;
    }
    match version {
        0 => variant == Bech32Variant::Bech32 && matches!(program.len(), 20 | 32),
        _ => variant == Bech32Variant::Bech32m,
    }
}

fn cashaddr_polymod(values: impl Iterator<Item = u8>) -> u64 {
    const GEN: [u64; 5] = [
        0x98_f2bc_8e61,
        0x79_b76d_99e2,
        0xf3_3e5f_b3c4,
        0xae_2eab_e2a8,
        0x1e_4f43_e470,
    ];
    let mut c: u64 = 1;
    for d in values {
        let top = c >> 35;
        c = ((c & 0x07_ffff_ffff) << 5) ^ u64::from(d);
        for (i, g) in GEN.iter().enumerate() {
            if (top >> i) & 1 == 1 {
                c ^= g;
            }
        }
    }
    c ^ 1
}

/// A valid Bitcoin Cash CashAddr payload (the part after "bitcoincash:").
pub(crate) fn cashaddr(payload: &str) -> bool {
    let b = payload.as_bytes();
    if b.iter().any(u8::is_ascii_uppercase) && b.iter().any(u8::is_ascii_lowercase) {
        return false;
    }
    let low = payload.to_ascii_lowercase();
    let Some(data) = low
        .bytes()
        .map(|c| BECH32_CHARSET.iter().position(|&x| x == c).map(|p| p as u8))
        .collect::<Option<Vec<u8>>>()
    else {
        return false;
    };
    let prefix = b"bitcoincash".iter().map(|c| c & 0x1f);
    cashaddr_polymod(prefix.chain(std::iter::once(0)).chain(data)) == 0
}

const KECCAK_RC: [u64; 24] = [
    0x0000_0000_0000_0001,
    0x0000_0000_0000_8082,
    0x8000_0000_0000_808a,
    0x8000_0000_8000_8000,
    0x0000_0000_0000_808b,
    0x0000_0000_8000_0001,
    0x8000_0000_8000_8081,
    0x8000_0000_0000_8009,
    0x0000_0000_0000_008a,
    0x0000_0000_0000_0088,
    0x0000_0000_8000_8009,
    0x0000_0000_8000_000a,
    0x0000_0000_8000_808b,
    0x8000_0000_0000_008b,
    0x8000_0000_0000_8089,
    0x8000_0000_0000_8003,
    0x8000_0000_0000_8002,
    0x8000_0000_0000_0080,
    0x0000_0000_0000_800a,
    0x8000_0000_8000_000a,
    0x8000_0000_8000_8081,
    0x8000_0000_0000_8080,
    0x0000_0000_8000_0001,
    0x8000_0000_8000_8008,
];
const KECCAK_ROT: [u32; 24] = [
    1, 3, 6, 10, 15, 21, 28, 36, 45, 55, 2, 14, 27, 41, 56, 8, 25, 43, 62, 18, 39, 61, 20, 44,
];
const KECCAK_PI: [usize; 24] = [
    10, 7, 11, 17, 18, 3, 5, 16, 8, 21, 24, 4, 15, 23, 19, 13, 12, 2, 20, 14, 22, 9, 6, 1,
];

fn keccak_f(st: &mut [u64; 25]) {
    for rc in KECCAK_RC {
        let mut c = [0u64; 5];
        for (x, cx) in c.iter_mut().enumerate() {
            *cx = st[x] ^ st[x + 5] ^ st[x + 10] ^ st[x + 15] ^ st[x + 20];
        }
        for x in 0..5 {
            let d = c[(x + 4) % 5] ^ c[(x + 1) % 5].rotate_left(1);
            for y in 0..5 {
                st[5 * y + x] ^= d;
            }
        }
        let mut carry = st[1];
        for (&j, &r) in KECCAK_PI.iter().zip(KECCAK_ROT.iter()) {
            let next = st[j];
            st[j] = carry.rotate_left(r);
            carry = next;
        }
        for y in 0..5 {
            let row = [
                st[5 * y],
                st[5 * y + 1],
                st[5 * y + 2],
                st[5 * y + 3],
                st[5 * y + 4],
            ];
            for x in 0..5 {
                st[5 * y + x] = row[x] ^ (!row[(x + 1) % 5] & row[(x + 2) % 5]);
            }
        }
        st[0] ^= rc;
    }
}

/// Keccak-256 as Ethereum and Monero use it (original padding, not SHA-3's).
pub(crate) fn keccak256(data: &[u8]) -> [u8; 32] {
    const RATE: usize = 136;
    let mut st = [0u64; 25];
    let absorb = |st: &mut [u64; 25], block: &[u8]| {
        for (lane, bytes) in st.iter_mut().zip(block.as_chunks::<8>().0) {
            *lane ^= u64::from_le_bytes(*bytes);
        }
        keccak_f(st);
    };
    let (blocks, rest) = data.as_chunks::<RATE>();
    for block in blocks {
        absorb(&mut st, block);
    }
    let mut last = [0u8; RATE];
    last[..rest.len()].copy_from_slice(rest);
    last[rest.len()] ^= 0x01;
    last[RATE - 1] ^= 0x80;
    absorb(&mut st, &last);
    let mut out = [0u8; 32];
    for (chunk, lane) in out.as_chunks_mut::<8>().0.iter_mut().zip(st.iter()) {
        *chunk = lane.to_le_bytes();
    }
    out
}

/// EIP-55: does the mixed-case hex (40 characters, no "0x") carry a valid
/// checksum?
pub(crate) fn eip55_valid(hex: &str) -> bool {
    let lower = hex.to_ascii_lowercase();
    let hash = keccak256(lower.as_bytes());
    hex.bytes().enumerate().all(|(i, c)| {
        let nibble = (hash[i / 2] >> (if i % 2 == 0 { 4 } else { 0 })) & 0x0f;
        match c {
            b'a'..=b'f' => nibble < 8,
            b'A'..=b'F' => nibble >= 8,
            _ => true,
        }
    })
}

/// Encoders for synthetic test addresses (nothing in Veil writes addresses).
#[cfg(test)]
pub(crate) mod encode {
    use super::*;

    pub(crate) fn base58(data: &[u8], alphabet: &[u8; 58]) -> String {
        let mut digits: Vec<u8> = Vec::new();
        for &byte in data {
            let mut carry = u32::from(byte);
            for d in digits.iter_mut() {
                carry += u32::from(*d) << 8;
                *d = (carry % 58) as u8;
                carry /= 58;
            }
            while carry > 0 {
                digits.push((carry % 58) as u8);
                carry /= 58;
            }
        }
        let zeros = data.iter().take_while(|&&b| b == 0).count();
        let mut out: Vec<u8> = std::iter::repeat_n(alphabet[0], zeros).collect();
        out.extend(digits.iter().rev().map(|&d| alphabet[usize::from(d)]));
        String::from_utf8(out).unwrap()
    }

    pub(crate) fn base58check(payload: &[u8], alphabet: &[u8; 58]) -> String {
        let check = sha256(&sha256(payload));
        let mut data = payload.to_vec();
        data.extend_from_slice(&check[..4]);
        base58(&data, alphabet)
    }

    pub(crate) fn monero(data_without_checksum: &[u8]) -> String {
        const DIGITS_FOR_BYTES: [usize; 9] = [0, 2, 3, 5, 6, 7, 9, 10, 11];
        let mut data = data_without_checksum.to_vec();
        data.extend_from_slice(&keccak256(data_without_checksum)[..4]);
        let mut out = String::new();
        for chunk in data.chunks(8) {
            let mut num: u128 = 0;
            for &b in chunk {
                num = (num << 8) | u128::from(b);
            }
            let width = DIGITS_FOR_BYTES[chunk.len()];
            let mut block = vec![BITCOIN_ALPHABET[0]; width];
            for slot in block.iter_mut().rev() {
                *slot = BITCOIN_ALPHABET[(num % 58) as usize];
                num /= 58;
            }
            out.push_str(std::str::from_utf8(&block).unwrap());
        }
        out
    }

    pub(crate) fn bech32(hrp: &str, data: &[u8], variant: Bech32Variant) -> String {
        let constant = match variant {
            Bech32Variant::Bech32 => 1,
            Bech32Variant::Bech32m => 0x2bc8_30a3,
        };
        let values = hrp_expand(hrp.as_bytes())
            .chain(data.iter().copied())
            .chain([0u8; 6]);
        let pm = bech32_polymod(values) ^ constant;
        let mut out = format!("{hrp}1");
        for &d in data {
            out.push(char::from(BECH32_CHARSET[usize::from(d)]));
        }
        for i in 0..6 {
            out.push(char::from(
                BECH32_CHARSET[((pm >> (5 * (5 - i))) & 31) as usize],
            ));
        }
        out
    }

    pub(crate) fn segwit(hrp: &str, version: u8, program: &[u8]) -> String {
        let variant = if version == 0 {
            Bech32Variant::Bech32
        } else {
            Bech32Variant::Bech32m
        };
        let mut data = vec![version];
        data.extend(convert_bits(program, 8, 5, true).unwrap());
        bech32(hrp, &data, variant)
    }

    pub(crate) fn cashaddr(version_byte: u8, hash: &[u8]) -> String {
        let mut payload = vec![version_byte];
        payload.extend_from_slice(hash);
        let data = convert_bits(&payload, 8, 5, true).unwrap();
        let prefix = b"bitcoincash".iter().map(|c| c & 0x1f);
        let pm = cashaddr_polymod(
            prefix
                .chain(std::iter::once(0))
                .chain(data.iter().copied())
                .chain([0u8; 8]),
        );
        let mut out = String::new();
        for &d in &data {
            out.push(char::from(BECH32_CHARSET[usize::from(d)]));
        }
        for i in 0..8 {
            out.push(char::from(
                BECH32_CHARSET[((pm >> (5 * (7 - i))) & 31) as usize],
            ));
        }
        out
    }

    pub(crate) fn eip55(hex: &str) -> String {
        let lower = hex.to_ascii_lowercase();
        let hash = keccak256(lower.as_bytes());
        lower
            .bytes()
            .enumerate()
            .map(|(i, c)| {
                let nibble = (hash[i / 2] >> (if i % 2 == 0 { 4 } else { 0 })) & 0x0f;
                if c.is_ascii_alphabetic() && nibble >= 8 {
                    char::from(c.to_ascii_uppercase())
                } else {
                    char::from(c)
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn keccak_known_answers() {
        assert_eq!(
            hex(&keccak256(b"")),
            "c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470"
        );
        assert_eq!(
            hex(&keccak256(b"abc")),
            "4e03657aea45a94fc7d47ba826c8d667c0d1e6e33a64a036ec44f58fa12d6c45"
        );
        // Longer than one 136-byte block.
        let long = vec![b'a'; 300];
        assert_eq!(keccak256(&long), keccak256(&long));
        assert_ne!(keccak256(&long[..136]), keccak256(&long[..137]));
    }

    #[test]
    fn eip55_spec_vectors() {
        for a in [
            "5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed",
            "fB6916095ca1df60bB79Ce92cE3Ea74c37c5d359",
        ] {
            assert!(eip55_valid(a), "{a}");
            assert_eq!(encode::eip55(a), a);
        }
        assert!(!eip55_valid("5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAeD"));
    }

    #[test]
    fn base58_known_answer_and_round_trip() {
        assert_eq!(
            base58_decode(b"2NEpo7TZRRrLZSi2U", BITCOIN_ALPHABET).unwrap(),
            b"Hello World!"
        );
        let payload = [&[0u8][..], &[0x11; 20]].concat();
        let s = encode::base58check(&payload, BITCOIN_ALPHABET);
        assert!(s.starts_with('1'));
        assert_eq!(
            base58check(s.as_bytes(), BITCOIN_ALPHABET).unwrap(),
            payload
        );
        let mut broken = s.into_bytes();
        let last = broken.len() - 1;
        broken[last] = if broken[last] == b'2' { b'3' } else { b'2' };
        assert!(base58check(&broken, BITCOIN_ALPHABET).is_none());
        assert!(base58_decode(b"0OIl", BITCOIN_ALPHABET).is_none());
    }

    #[test]
    fn bech32_spec_vectors() {
        assert_eq!(
            bech32_decode("A12UEL5L", 90).unwrap().2,
            Bech32Variant::Bech32
        );
        assert_eq!(
            bech32_decode("a1lqfn3a", 90).unwrap().2,
            Bech32Variant::Bech32m
        );
        assert!(bech32_decode("A12uEL5L", 90).is_none());
        let v0 = encode::segwit("bc", 0, &[0x22; 20]);
        let v1 = encode::segwit("bc", 1, &[0x33; 32]);
        assert!(v0.starts_with("bc1q") && v1.starts_with("bc1p"));
        assert!(segwit_address(&v0, "bc"));
        assert!(segwit_address(&v0.to_ascii_uppercase(), "bc"));
        assert!(segwit_address(&v1, "bc"));
        assert!(!segwit_address(&v1, "ltc"));
        // Version 1 written with the old bech32 checksum is invalid.
        let mut data = vec![1u8];
        data.extend(convert_bits(&[0x33; 32], 8, 5, true).unwrap());
        assert!(!segwit_address(
            &encode::bech32("bc", &data, Bech32Variant::Bech32),
            "bc"
        ));
    }

    #[test]
    fn cashaddr_and_monero_round_trip() {
        let c = encode::cashaddr(0, &[0x44; 20]);
        assert_eq!(c.len(), 42);
        assert!(c.starts_with('q'));
        assert!(cashaddr(&c));
        assert!(!cashaddr(&c.replacen('q', "p", 1)));

        let mut data = vec![18u8];
        data.extend_from_slice(&[0x55; 64]);
        let m = encode::monero(&data);
        assert_eq!(m.len(), 95);
        assert!(m.starts_with('4'));
        assert!(monero_address(m.as_bytes()));
        let mut bad = m.into_bytes();
        bad[50] = if bad[50] == b'a' { b'b' } else { b'a' };
        assert!(!monero_address(&bad));
    }
}
