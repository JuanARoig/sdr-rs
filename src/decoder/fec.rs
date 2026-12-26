//! Rate 1/n, constraint length 7 and CCSDS-field radio error correction.
//! Soft samples are positive for one. Zero marks a punctured symbol.
#[inline]
fn parity_sign(poly: u8, state: usize) -> i32 {
    if (poly & state as u8).count_ones() & 1 == 1 {
        0
    } else {
        -1
    }
}

#[inline]
fn pack_decisions(dec: &[u8; 64]) -> u64 {
    const PACK: u64 = 0x0102_0408_1020_4080;
    let mut high = 0u64;
    for (i, chunk) in dec.as_chunks::<8>().0.iter().enumerate() {
        let byte = u64::from_le_bytes(*chunk).wrapping_mul(PACK) >> 56;
        high |= byte << (i * 8);
    }
    high
}

#[inline]
fn acs_step(score: &[i32; 64], next: &mut [i32; 64], m: &[i32; 32], dec: &mut [u8; 64]) {
    let mut ev = [0i32; 32];
    let mut od = [0i32; 32];
    let mut d_ev = [0u8; 32];
    let mut d_od = [0u8; 32];
    let lo = &score[..32];
    let hi = &score[32..];
    for k in 0..32 {
        let a0 = lo[k] + m[k];
        let b0 = hi[k] - m[k];
        let a1 = lo[k] - m[k];
        let b1 = hi[k] + m[k];
        ev[k] = a0.max(b0);
        od[k] = a1.max(b1);
        d_ev[k] = u8::from(b0 > a0);
        d_od[k] = u8::from(b1 > a1);
    }
    for k in 0..32 {
        next[2 * k] = ev[k];
        next[2 * k + 1] = od[k];
        dec[2 * k] = d_ev[k];
        dec[2 * k + 1] = d_od[k];
    }
}

pub(super) fn viterbi(input: &[i8], polys: &[u8], bytes: usize) -> Vec<u8> {
    let mut score = [i32::MIN / 2; 64];
    let mut next = [i32::MIN; 64];
    score[0] = 0;
    let mut trace = Vec::with_capacity(input.len() / polys.len());

    if let [p0, p1] = *polys
        && (p0 & 1) == 1
        && (p1 & 1) == 1
    {
        // All rate-1/2 K=7 codes used here include bit 0 and bit 6, so even/odd
        // destination states (2*k, 2*k+1) share predecessors (k, k+32) with negated metrics.
        let e0 = std::array::from_fn::<i32, 32, _>(|k| parity_sign(p0, 2 * k));
        let e1 = std::array::from_fn::<i32, 32, _>(|k| parity_sign(p1, 2 * k));
        let mut m = [0i32; 32];
        let mut dec = [0u8; 64];
        for &[g0, g1] in input.as_chunks::<2>().0 {
            let v0 = i32::from(g0);
            let v1 = i32::from(g1);
            for k in 0..32 {
                m[k] = ((v0 ^ e0[k]) - e0[k]) + ((v1 ^ e1[k]) - e1[k]);
            }
            acs_step(&score, &mut next, &m, &mut dec);
            trace.push(pack_decisions(&dec));
            std::mem::swap(&mut score, &mut next);
        }
    } else if let [p0, p1, p2, p3] = *polys
        && (p0 & p1 & p2 & p3 & 1) == 1
    {
        let e0 = std::array::from_fn::<i32, 32, _>(|k| parity_sign(p0, 2 * k));
        let e1 = std::array::from_fn::<i32, 32, _>(|k| parity_sign(p1, 2 * k));
        let e2 = std::array::from_fn::<i32, 32, _>(|k| parity_sign(p2, 2 * k));
        let e3 = std::array::from_fn::<i32, 32, _>(|k| parity_sign(p3, 2 * k));
        let mut m = [0i32; 32];
        let mut dec = [0u8; 64];
        for &[g0, g1, g2, g3] in input.as_chunks::<4>().0 {
            let v0 = i32::from(g0);
            let v1 = i32::from(g1);
            let v2 = i32::from(g2);
            let v3 = i32::from(g3);
            for k in 0..32 {
                m[k] = ((v0 ^ e0[k]) - e0[k])
                    + ((v1 ^ e1[k]) - e1[k])
                    + ((v2 ^ e2[k]) - e2[k])
                    + ((v3 ^ e3[k]) - e3[k]);
            }
            acs_step(&score, &mut next, &m, &mut dec);
            trace.push(pack_decisions(&dec));
            std::mem::swap(&mut score, &mut next);
        }
    } else {
        let signs: Vec<[i32; 64]> = polys
            .iter()
            .map(|&p| std::array::from_fn(|s| parity_sign(p, s)))
            .collect();
        for group in input.chunks_exact(polys.len()) {
            let mut high = 0u64;
            for (s, best) in next.iter_mut().enumerate() {
                let mut metric = 0i32;
                for (&v, sign) in group.iter().zip(&signs) {
                    let v = i32::from(v);
                    metric += (v ^ sign[s]) - sign[s];
                }
                let a = score[s >> 1] + metric;
                let b = score[(s >> 1) + 32] - metric;
                if b > a {
                    high |= 1 << s;
                }
                *best = a.max(b);
            }
            trace.push(high);
            std::mem::swap(&mut score, &mut next);
        }
    }

    let mut out = vec![0; bytes];
    let mut state = 0;
    for (i, t) in trace.into_iter().enumerate().rev() {
        if i < bytes * 8 {
            out[i / 8] |= ((state & 1) as u8) << (7 - i % 8);
        }
        state = (state >> 1) | ((((t >> state) & 1) as usize) << 5);
    }
    out
}

struct Field {
    exp: [u8; 510],
    log: [u16; 256],
    ryfi_mul: [[u8; 256]; 32],
    falcon_mul: [[u8; 256]; 16],
}
impl Field {
    const fn new() -> Self {
        let mut f = Self {
            exp: [0; 510],
            log: [0; 256],
            ryfi_mul: [[0; 256]; 32],
            falcon_mul: [[0; 256]; 16],
        };
        let mut x = 1u16;
        let mut i = 0;
        while i < 255 {
            f.exp[i] = x as u8;
            f.exp[i + 255] = x as u8;
            f.log[x as usize] = i as u16;
            x <<= 1;
            if x >= 256 {
                x ^= 0x187;
            }
            i += 1;
        }
        let mut r = 0;
        while r < 32 {
            let root_log = (1 + r) % 255;
            let mut v = 1;
            while v < 256 {
                f.ryfi_mul[r][v] = f.exp[f.log[v] as usize + root_log];
                v += 1;
            }
            r += 1;
        }
        let mut r = 0;
        while r < 16 {
            let root_log = ((120 + r) * 11) % 255;
            let mut v = 1;
            while v < 256 {
                f.falcon_mul[r][v] = f.exp[f.log[v] as usize + root_log];
                v += 1;
            }
            r += 1;
        }
        f
    }
    #[inline]
    fn mul(&self, a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 {
            0
        } else {
            self.exp[self.log[a as usize] as usize + self.log[b as usize] as usize]
        }
    }
    #[inline]
    fn inverse(&self, a: u8) -> u8 {
        self.exp[255 - self.log[a as usize] as usize]
    }
}
static F: Field = Field::new();

#[inline]
fn syndromes(block: &[u8; 255], tables: &[[u8; 256]], out: &mut [u8]) -> u8 {
    let mut nonzero = 0u8;
    for (chunk_t, chunk_o) in tables
        .as_chunks::<8>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<8>().0.iter_mut())
    {
        let t0 = &chunk_t[0];
        let t1 = &chunk_t[1];
        let t2 = &chunk_t[2];
        let t3 = &chunk_t[3];
        let t4 = &chunk_t[4];
        let t5 = &chunk_t[5];
        let t6 = &chunk_t[6];
        let t7 = &chunk_t[7];
        let (mut s0, mut s1, mut s2, mut s3) = (0u8, 0u8, 0u8, 0u8);
        let (mut s4, mut s5, mut s6, mut s7) = (0u8, 0u8, 0u8, 0u8);
        for &b in block {
            s0 = t0[s0 as usize] ^ b;
            s1 = t1[s1 as usize] ^ b;
            s2 = t2[s2 as usize] ^ b;
            s3 = t3[s3 as usize] ^ b;
            s4 = t4[s4 as usize] ^ b;
            s5 = t5[s5 as usize] ^ b;
            s6 = t6[s6 as usize] ^ b;
            s7 = t7[s7 as usize] ^ b;
        }
        chunk_o[0] = s0;
        chunk_o[1] = s1;
        chunk_o[2] = s2;
        chunk_o[3] = s3;
        chunk_o[4] = s4;
        chunk_o[5] = s5;
        chunk_o[6] = s6;
        chunk_o[7] = s7;
        nonzero |= s0 | s1 | s2 | s3 | s4 | s5 | s6 | s7;
    }
    nonzero
}

// RS(255,239) for Falcon and RS(255,223) for RyFi.
pub(super) fn repair(block: &mut [u8; 255], falcon: bool) -> bool {
    let (first, gap, n) = if falcon { (120, 11, 16) } else { (1, 1, 32) };
    decode(block, first, gap, n)
}
pub(crate) fn uat(block: &mut [u8; 255], short: bool) -> bool {
    decode(block, 120, 1, if short { 12 } else { 14 })
}

// Locate errors with Berlekamp-Massey and Chien search. Use Forney's
// algorithm for the magnitudes, including the first-root adjustment.
fn decode(block: &mut [u8; 255], first: usize, gap: usize, n: usize) -> bool {
    let check = |block: &[u8; 255], synd: &mut [u8]| {
        match (first, gap, n) {
            (1, 1, 32) => syndromes(block, &F.ryfi_mul, synd) == 0,
            (120, 11, 16) => syndromes(block, &F.falcon_mul, synd) == 0,
            // UAT has 12 or 14 roots, so retain the scalar evaluation for it.
            _ => {
                for (i, s) in synd.iter_mut().enumerate() {
                    let root = F.exp[((first + i) * gap) % 255];
                    *s = block.iter().fold(0, |v, c| F.mul(v, root) ^ c);
                }
                synd.iter().all(|&s| s == 0)
            }
        }
    };
    let mut synd = [0u8; 32];
    if check(block, &mut synd[..n]) {
        return true;
    }
    let mut loc = [0u8; 33];
    loc[0] = 1;
    let mut prev = loc;
    let (mut degree, mut shift, mut last) = (0, 1, 1);
    for i in 0..n {
        let mut d = synd[i];
        for j in 1..=degree {
            d ^= F.mul(loc[j], synd[i - j]);
        }
        if d == 0 {
            shift += 1;
            continue;
        }
        let saved = loc;
        let scale = F.mul(d, F.inverse(last));
        for j in shift..=n {
            loc[j] ^= F.mul(scale, prev[j - shift]);
        }
        if 2 * degree <= i {
            degree = i + 1 - degree;
            if degree > n / 2 {
                return false;
            }
            prev = saved;
            last = d;
            shift = 1;
        } else {
            shift += 1;
        }
    }

    // Incremental Chien search for roots alpha^(-gap * p), p in 0..255.
    let mut terms = [(0usize, 0usize); 16];
    let mut nterms = 0;
    for (j, &c) in loc[1..=degree].iter().enumerate() {
        if c != 0 {
            let idx = F.log[c as usize] as usize;
            let step = (255 - ((j + 1) * gap) % 255) % 255;
            terms[nterms] = (idx, step);
            nterms += 1;
        }
    }
    let mut errors = [0usize; 16];
    let mut err_count = 0;
    for p in 0..255 {
        let mut sum = loc[0];
        for (idx, step) in &mut terms[..nterms] {
            sum ^= F.exp[*idx];
            *idx += *step;
            if *idx >= 255 {
                *idx -= 255;
            }
        }
        if sum == 0 {
            errors[err_count] = p;
            err_count += 1;
            if err_count == degree {
                break;
            }
        }
    }
    if err_count != degree {
        return false;
    }

    // Error evaluator polynomial Omega(x) = S(x) * Lambda(x) mod x^degree.
    let mut omega = [0u8; 16];
    for i in 0..degree {
        let mut acc = 0u8;
        for j in 0..=i {
            acc ^= F.mul(synd[i - j], loc[j]);
        }
        omega[i] = acc;
    }

    let odd_top = if degree % 2 == 1 { degree } else { degree - 1 };
    for &p in &errors[..degree] {
        let x_inv = F.exp[255 - (gap * p) % 255];
        let mut num = 0u8;
        for &c in omega[..degree].iter().rev() {
            num = F.mul(num, x_inv) ^ c;
        }
        let x2 = F.mul(x_inv, x_inv);
        let mut deriv = 0u8;
        let mut k = odd_top;
        loop {
            deriv = F.mul(deriv, x2) ^ loc[k];
            if k < 2 {
                break;
            }
            k -= 2;
        }
        if deriv == 0 {
            return false;
        }
        let factor = F.exp[255 - ((first - 1) * gap * p) % 255];
        block[254 - p] ^= F.mul(F.mul(num, factor), F.inverse(deriv));
    }

    check(block, &mut synd[..n])
}

#[cfg(test)]
pub(super) fn encode(bytes: &[u8], poly: &[u8], tail: usize) -> Vec<i8> {
    let mut out = vec![];
    let mut reg = 0;
    for n in 0..bytes.len() * 8 + tail {
        reg = (reg << 1) | ((bytes.get(n / 8).copied().unwrap_or(0) >> (7 - n % 8)) & 1);
        for p in poly {
            out.push(if (reg & p).count_ones() % 2 == 1 {
                100
            } else {
                -100
            });
        }
    }
    out
}
#[test]
fn fec_recovers_errors() {
    for falcon in [true, false] {
        let mut block = [0; 255];
        for i in 0..if falcon { 8 } else { 16 } {
            block[i * 16] = i as u8 + 71;
        }
        assert!(repair(&mut block, falcon));
        assert_eq!(block, [0; 255]);
    }
    let mut encoded = encode(b"radio", &[0o161, 0o127], 8);
    encoded[19] *= -1;
    assert_eq!(viterbi(&encoded, &[0o161, 0o127], 5), b"radio");
}

// Reference parity bytes generated independently with SDR++'s libcorrect.
#[test]
fn interoperate_with_libcorrect() {
    let p16 = &[
        42, 169, 163, 50, 53, 174, 254, 38, 14, 60, 85, 190, 143, 73, 80, 0,
    ];
    let p32 = &[
        250, 21, 66, 72, 244, 243, 22, 41, 243, 8, 201, 34, 14, 179, 56, 133, 151, 84, 252, 148,
        217, 13, 168, 24, 78, 91, 75, 252, 226, 117, 76, 40,
    ];
    for parity in [p16.as_slice(), p32.as_slice()] {
        let mut data = std::array::from_fn(|i| i as u8);
        data[255 - parity.len()..].copy_from_slice(parity);
        let mut rx = data;
        for i in 0..parity.len() / 2 {
            rx[254 - i * 14] ^= 123;
        }
        assert!(repair(&mut rx, parity.len() == 16));
        assert_eq!(data, rx);
    }
    let bits = [54u8, 101, 198, 182, 171, 240, 195, 162, 71, 42, 10, 112]
        .into_iter()
        .flat_map(|b| {
            (0..8)
                .rev()
                .map(move |n| if b & (1 << n) != 0 { 100 } else { -100 })
        })
        .collect::<Vec<_>>();
    assert_eq!(viterbi(&bits, &[0o161, 0o127], 5), b"Radio");
}

#[test]
fn fec_covers_rates_puncturing_and_uncorrectable_blocks() {
    // Rate-1/4 (DAB) with punctured zero symbols and a rate-1/3 fallback.
    let msg = b"sdr-rs-fec!";
    let mut r4 = encode(msg, &[0o155, 0o117, 0o123, 0o155], 8);
    for (i, s) in r4.iter_mut().enumerate() {
        if i % 4 == 3 {
            *s = 0;
        }
    }
    assert_eq!(viterbi(&r4, &[0o155, 0o117, 0o123, 0o155], msg.len()), msg);

    let r3 = encode(msg, &[0o133, 0o165, 0o171], 8);
    assert_eq!(viterbi(&r3, &[0o133, 0o165, 0o171], msg.len()), msg);

    // Uncorrectable RS(255,223) and RS(255,239) blocks return false.
    for falcon in [false, true] {
        let mut block = [0u8; 255];
        let count = if falcon { 12 } else { 20 };
        for i in 0..count {
            block[i * 10] = (i as u8).wrapping_mul(29).wrapping_add(5);
        }
        assert!(!repair(&mut block, falcon));
    }
}

#[test]
fn uat_correction_limits() {
    // The 30- and 48-byte downlinks are left-padded to a full codeword.
    for (short, len, limit) in [(true, 30, 6), (false, 48, 7)] {
        let mut block = [0; 255];
        for i in 0..limit {
            block[255 - len + i * 4] = i as u8 + 1;
        }
        let mut damaged = block;
        assert!(uat(&mut block, short));
        assert_eq!(block, [0; 255]);

        damaged[254] = 123;
        assert!(!uat(&mut damaged, short));
    }
}
