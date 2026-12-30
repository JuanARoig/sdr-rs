//! Rate 1/n, constraint length 7 and CCSDS-field radio error correction.
//! Soft samples are positive for one. Zero marks a punctured symbol.
pub(super) fn viterbi(input: &[i8], polys: &[u8], bytes: usize) -> Vec<u8> {
    let mut score = [i32::MIN / 2; 64];
    score[0] = 0;
    let mut trace = Vec::with_capacity(input.len() / polys.len());
    for group in input.chunks_exact(polys.len()) {
        let mut next = [i32::MIN; 64];
        let mut high = 0u64;
        for (s, best) in next.iter_mut().enumerate() {
            // All the codes used here include the oldest bit in each polynomial.
            let metric: i32 = group
                .iter()
                .zip(polys)
                .map(|(&v, &p)| {
                    if (p & s as u8).count_ones() % 2 == 1 {
                        i32::from(v)
                    } else {
                        -i32::from(v)
                    }
                })
                .sum();
            let a = score[s >> 1] + metric;
            let b = score[(s >> 1) + 32] - metric;
            if b > a {
                high |= 1 << s;
            }
            *best = a.max(b);
        }
        trace.push(high);
        score = next;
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
    log: [usize; 256],
}
impl Field {
    const fn new() -> Self {
        let mut f = Self {
            exp: [0; 510],
            log: [0; 256],
        };
        let mut x = 1u16;
        let mut i = 0;
        while i < 255 {
            f.exp[i] = x as u8;
            f.exp[i + 255] = x as u8;
            f.log[x as usize] = i;
            x <<= 1;
            if x >= 256 {
                x ^= 0x187;
            }
            i += 1;
        }
        f
    }
    fn mul(&self, a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 {
            0
        } else {
            self.exp[self.log[a as usize] + self.log[b as usize]]
        }
    }
    fn inverse(&self, a: u8) -> u8 {
        self.exp[255 - self.log[a as usize]]
    }
    fn eval(&self, p: &[u8], x: u8) -> u8 {
        p.iter().fold(0, |v, c| self.mul(v, x) ^ c)
    }
}
static F: Field = Field::new();

// RS(255,239) for Falcon and RS(255,223) for RyFi. Locate symbol errors
// with Berlekamp-Massey, then solve the short syndrome system for magnitudes.
pub(super) fn repair(block: &mut [u8; 255], falcon: bool) -> bool {
    let (first, gap, n) = if falcon { (120, 11, 16) } else { (1, 1, 32) };
    decode(block, first, gap, n)
}
pub(crate) fn uat(block: &mut [u8; 255], short: bool) -> bool {
    decode(block, 120, 1, if short { 12 } else { 14 })
}
fn decode(block: &mut [u8; 255], first: usize, gap: usize, n: usize) -> bool {
    let root = |i: usize| F.exp[((first + i) * gap) % 255];
    let mut synd = [0; 32];
    for (i, s) in synd[..n].iter_mut().enumerate() {
        *s = F.eval(block, root(i));
    }
    if synd[..n].iter().all(|&s| s == 0) {
        return true;
    }
    let mut loc = [0; 33];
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
    loc[..=degree].reverse();
    let errors: Vec<_> = (0..255)
        .filter(|p| F.eval(&loc[..=degree], F.exp[255 - (gap * p) % 255]) == 0)
        .collect();
    if errors.len() != degree {
        return false;
    }
    let mut rows = [[0; 17]; 16];
    for i in 0..degree {
        for (j, p) in errors.iter().enumerate() {
            rows[i][j] = F.exp[(gap * (first + i) * p) % 255];
        }
        rows[i][degree] = synd[i];
    }
    for i in 0..degree {
        let Some(pivot) = (i..degree).find(|&r| rows[r][i] != 0) else {
            return false;
        };
        rows.swap(i, pivot);
        let scale = F.inverse(rows[i][i]);
        for x in &mut rows[i][i..=degree] {
            *x = F.mul(*x, scale);
        }
        let base = rows[i];
        for (j, row) in rows[..degree].iter_mut().enumerate() {
            if i == j {
                continue;
            }
            let k = row[i];
            for c in i..=degree {
                row[c] ^= F.mul(k, base[c]);
            }
        }
    }
    for (j, p) in errors.iter().enumerate() {
        block[254 - p] ^= rows[j][degree];
    }
    (0..n).all(|i| F.eval(block, root(i)) == 0)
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
