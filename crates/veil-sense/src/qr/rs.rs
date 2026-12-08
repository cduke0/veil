//! Reed-Solomon error correction over GF(256), as QR codes use it
//! (polynomial 0x11D, generator roots alpha^0 .. alpha^(n-1)).
//!
//! Each block of a QR code is corrected on its own, so a block that can't be
//! corrected doesn't take the rest of the code with it (see `decode.rs`).

/// exp[i] = alpha^i (doubled so products need no modulo), log[alpha^i] = i.
struct Gf {
    exp: [u8; 512],
    log: [u8; 256],
}

const fn build() -> Gf {
    let mut exp = [0u8; 512];
    let mut log = [0u8; 256];
    let mut x: u16 = 1;
    let mut i = 0;
    while i < 255 {
        exp[i] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if x & 0x100 != 0 {
            x ^= 0x11D;
        }
        i += 1;
    }
    while i < 512 {
        exp[i] = exp[i - 255];
        i += 1;
    }
    Gf { exp, log }
}

static GF: Gf = build();

#[inline]
fn mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        0
    } else {
        GF.exp[GF.log[a as usize] as usize + GF.log[b as usize] as usize]
    }
}

/// `a / b`; `b` must not be 0.
#[inline]
fn div(a: u8, b: u8) -> u8 {
    if a == 0 {
        0
    } else {
        GF.exp[GF.log[a as usize] as usize + 255 - GF.log[b as usize] as usize]
    }
}

/// alpha^i.
#[inline]
fn alpha(i: usize) -> u8 {
    GF.exp[i % 255]
}

/// Evaluate a polynomial stored lowest power first at `x`.
fn eval_low_first(p: &[u8], x: u8) -> u8 {
    p.iter().rev().fold(0, |acc, &c| mul(acc, x) ^ c)
}

/// Correct `block` (data codewords followed by `ecc` error correction
/// codewords, highest power first, as they sit in the symbol) in place.
/// Returns false when the errors are more than the block can correct; the
/// block is then left as it was read.
pub(crate) fn correct(block: &mut [u8], ecc: usize) -> bool {
    let n = block.len();
    if ecc == 0 || ecc >= n || n > 255 {
        return false;
    }
    // Syndromes: the received polynomial at the generator's roots.
    let syndromes: Vec<u8> = (0..ecc)
        .map(|j| {
            let x = alpha(j);
            block.iter().fold(0, |acc, &c| mul(acc, x) ^ c)
        })
        .collect();
    if syndromes.iter().all(|&s| s == 0) {
        return true;
    }

    // Berlekamp-Massey: the error locator, lowest power first.
    let mut lambda = vec![0u8; ecc + 1];
    lambda[0] = 1;
    let mut prev = lambda.clone();
    let mut len = 0usize;
    let mut shift = 1usize;
    let mut last = 1u8;
    for k in 0..ecc {
        let mut d = syndromes[k];
        for i in 1..=len {
            d ^= mul(lambda[i], syndromes[k - i]);
        }
        if d == 0 {
            shift += 1;
            continue;
        }
        let coef = div(d, last);
        let before = lambda.clone();
        for i in 0..=ecc {
            if i + shift <= ecc {
                lambda[i + shift] ^= mul(coef, prev[i]);
            }
        }
        if 2 * len <= k {
            len = k + 1 - len;
            prev = before;
            last = d;
            shift = 1;
        } else {
            shift += 1;
        }
    }
    if len == 0 || 2 * len > ecc {
        return false;
    }
    lambda.truncate(len + 1);

    // Chien search: error at index i (power n-1-i) when lambda has a root at
    // alpha^-(n-1-i).
    let mut positions = Vec::with_capacity(len);
    for i in 0..n {
        let power = n - 1 - i;
        let x_inv = alpha(255 - power % 255);
        if eval_low_first(&lambda, x_inv) == 0 {
            positions.push(i);
        }
    }
    if positions.len() != len {
        return false;
    }

    // Forney: omega = S(x) * lambda(x) mod x^ecc.
    let mut omega = vec![0u8; ecc];
    for (i, &s) in syndromes.iter().enumerate() {
        for (j, &l) in lambda.iter().enumerate() {
            if i + j < ecc {
                omega[i + j] ^= mul(s, l);
            }
        }
    }
    // Formal derivative: only odd powers survive in characteristic 2.
    let derivative: Vec<u8> = (1..lambda.len())
        .map(|i| if i % 2 == 1 { lambda[i] } else { 0 })
        .collect();
    let mut fixed = block.to_vec();
    for &i in &positions {
        let power = n - 1 - i;
        let x = alpha(power);
        let x_inv = alpha(255 - power % 255);
        let denom = eval_low_first(&derivative, x_inv);
        if denom == 0 {
            return false;
        }
        // First consecutive root is alpha^0, so the magnitude carries X.
        let magnitude = mul(x, div(eval_low_first(&omega, x_inv), denom));
        fixed[i] ^= magnitude;
    }
    // Only accept a correction that leaves a valid codeword.
    let clean = (0..ecc).all(|j| {
        let x = alpha(j);
        fixed.iter().fold(0, |acc, &c| mul(acc, x) ^ c) == 0
    });
    if clean {
        block.copy_from_slice(&fixed);
    }
    clean
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Error correction codewords for `data` (what an encoder appends).
    pub(crate) fn encode(data: &[u8], ecc: usize) -> Vec<u8> {
        // Generator: product of (x - alpha^i), highest power first.
        let mut generator = vec![1u8];
        for i in 0..ecc {
            let mut next = vec![0u8; generator.len() + 1];
            for (j, &g) in generator.iter().enumerate() {
                next[j] ^= g;
                next[j + 1] ^= mul(g, alpha(i));
            }
            generator = next;
        }
        let mut rem = vec![0u8; ecc];
        for &d in data {
            let factor = d ^ rem[0];
            rem.remove(0);
            rem.push(0);
            for j in 0..ecc {
                rem[j] ^= mul(generator[j + 1], factor);
            }
        }
        rem
    }

    fn sample(len: usize, seed: u32) -> Vec<u8> {
        let mut s = seed;
        (0..len)
            .map(|_| {
                s = s.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (s >> 16) as u8
            })
            .collect()
    }

    #[test]
    fn field_basics() {
        for a in 1..=255u8 {
            assert_eq!(div(mul(a, 7), 7), a);
            assert_eq!(mul(a, div(1, a)), 1);
        }
        assert_eq!(alpha(0), 1);
        assert_eq!(alpha(8), 0x1D);
    }

    #[test]
    fn corrects_up_to_half_the_ecc_and_no_more() {
        for (k, ecc) in [(19, 7), (16, 10), (13, 13), (9, 17), (15, 30), (122, 30)] {
            for seed in 0..20u32 {
                let data = sample(k, seed);
                let mut block = data.clone();
                block.extend(encode(&data, ecc));
                let clean = block.clone();
                assert!(correct(&mut block.clone(), ecc));

                // t errors at spread positions are corrected.
                let t = ecc / 2;
                let mut damaged = clean.clone();
                for e in 0..t {
                    let at = (e * 7 + seed as usize) % damaged.len();
                    damaged[at] ^= (e as u8).wrapping_mul(37) | 1;
                }
                assert!(correct(&mut damaged, ecc), "k={k} ecc={ecc} seed={seed}");
                assert_eq!(damaged, clean);

                // Far too many errors: refused, block untouched.
                let mut wrecked = clean.clone();
                for (i, b) in wrecked.iter_mut().enumerate().take(ecc + 4) {
                    *b ^= (i as u8) | 0x81;
                }
                let before = wrecked.clone();
                if !correct(&mut wrecked, ecc) {
                    assert_eq!(wrecked, before);
                }
            }
        }
    }

    #[test]
    fn rejects_nonsense_parameters() {
        let mut b = vec![1, 2, 3];
        assert!(!correct(&mut b, 0));
        assert!(!correct(&mut b, 3));
        let mut long = vec![0u8; 300];
        assert!(!correct(&mut long, 10));
    }
}
