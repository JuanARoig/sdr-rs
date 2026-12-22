//! DAB Mode I fast information channel. EN 300 401 framing, with
//! differential phase detection and CRC checks on each 32-byte FIB.
use super::{C, Update, decoded_message, fec::viterbi};
use std::{
    fs::File,
    io::{self, Write},
};

const FFT: usize = 2048;
const PREFIX: usize = 504;
const SYMBOL: usize = FFT + PREFIX;
const CODE: [u8; 4] = [0o155, 0o117, 0o123, 0o155];
fn carriers() -> Vec<usize> {
    let mut map = Vec::with_capacity(1536);
    let mut n = 0;
    for _ in 0..FFT {
        n = (13 * n + 511) % FFT;
        if (256..=1792).contains(&n) && n != 1024 {
            map.push((n + 1024) % 2048);
        }
    }
    map
}
fn transmitted(i: usize) -> bool {
    if i < 21 * 128 {
        i % 4 != 3
    } else if i < 24 * 128 {
        i % 4 != 3 && i % 32 != 30
    } else {
        i % 4 < 2
    }
}
fn disperse(data: &mut [u8]) {
    let mut reg = 0x1ffu16;
    for x in data {
        for k in (0..8).rev() {
            let bit = ((reg >> 8) ^ (reg >> 4)) & 1;
            reg = (reg << 1) | bit;
            *x ^= (bit as u8) << k;
        }
    }
}
fn crc(data: &[u8]) -> u16 {
    let mut v = 0xffffu16;
    for x in data {
        v ^= u16::from(*x) << 8;
        for _ in 0..8 {
            v = (v << 1) ^ if v & 0x8000 != 0 { 0x1021 } else { 0 };
        }
    }
    !v
}
fn fibs(bits: &[i8]) -> Vec<[u8; 32]> {
    let mut out = vec![];
    for codeword in bits.as_chunks::<2304>().0 {
        let mut it = codeword.iter();
        let full = (0..3096)
            .map(|i| {
                if transmitted(i) {
                    *it.next().unwrap()
                } else {
                    0
                }
            })
            .collect::<Vec<_>>();
        let mut decoded = viterbi(&full, &CODE, 96);
        disperse(&mut decoded);
        for b in decoded.as_chunks::<32>().0 {
            if crc(&b[..30]).to_be_bytes() == b[30..] {
                out.push(*b);
            }
        }
    }
    out
}
fn labels(fib: &[u8; 32]) -> Vec<String> {
    let mut pos = 0;
    let mut out = vec![];
    while pos < 30 && fib[pos] != 255 {
        let n = usize::from(fib[pos] & 31);
        if n == 0 || pos + 1 + n > 30 {
            break;
        }
        let data = &fib[pos + 1..pos + 1 + n];
        if fib[pos] >> 5 == 1 && matches!(data[0] & 7, 0 | 1 | 5) && n >= 21 {
            let label = String::from_utf8_lossy(&data[n - 18..n - 2])
                .trim_matches(['\0', ' '])
                .to_string();
            if !label.is_empty() {
                out.push(label);
            }
        }
        pos += 1 + n;
    }
    out
}
#[derive(Default)]
pub(super) struct Dab {
    pub(super) points: Vec<C>,
    power: f32,
    energy: f32,
    samples: usize,
    low: usize,
    buf: Vec<C>,
    capture: bool,
    frames: u64,
    valid: u64,
}
impl Dab {
    fn fic(&mut self) -> (Vec<[u8; 32]>, f32) {
        self.points.clear();
        let mut fft = rustfft::FftPlanner::new();
        let forward = fft.plan_fft_forward(FFT);
        // The coarse null edge is within a 64-sample window. The capture
        // starts at the end of the first high window. Stay inside the guard.
        let mut corr = C::ZERO;
        let mut norm = 0.;
        for j in 0..4 {
            let base = j * SYMBOL;
            for k in base..base + 320 {
                let (a, b) = (self.buf[k], self.buf[k + FFT]);
                corr += a.conj() * b;
                norm += a.norm_sqr() + b.norm_sqr();
            }
        }
        if norm < 1e-9 || 2. * corr.norm() < 0.5 * norm {
            return (vec![], 0.);
        }
        let error = corr.arg() / std::f32::consts::TAU;
        let indices = carriers();
        let mut prev = vec![];
        let mut bits = vec![0; 9216];
        for j in 0..4 {
            let base = j * SYMBOL + 320;
            let mut bins = (base..base + FFT)
                .map(|k| self.buf[k] * C::from_polar(1., -corr.arg() * k as f32 / FFT as f32))
                .collect::<Vec<_>>();
            forward.process(&mut bins);
            if j != 0 {
                for (i, &k) in indices.iter().enumerate() {
                    let v: C = bins[k] * C::conj(&prev[k]);
                    if self.points.len() < super::PLOT_POINTS
                        && i.is_multiple_of(12)
                        && v.norm_sqr() > 1e-14
                    {
                        self.points.push(v / v.norm());
                    }
                    let scale = -110. / v.norm().max(1e-7);
                    bits[(j - 1) * 3072 + i] = (v.re * scale) as i8;
                    bits[(j - 1) * 3072 + i + 1536] = (v.im * scale) as i8;
                }
            }
            prev = bins;
        }
        (fibs(&bits), error * 1000.)
    }
    pub fn push(&mut self, iq: &[C], file: &mut Option<File>) -> io::Result<Option<Update>> {
        let mut msg = None;
        for &x in iq {
            if self.capture {
                self.buf.push(x);
                if self.buf.len() == 4 * SYMBOL {
                    self.capture = false;
                    let (blocks, hz) = self.fic();
                    self.frames += 1;
                    self.valid += blocks.len() as u64;
                    if let Some(f) = file {
                        for b in &blocks {
                            f.write_all(b)?;
                        }
                    }
                    let names = blocks
                        .iter()
                        .flat_map(labels)
                        .collect::<Vec<_>>()
                        .join(", ");
                    msg = Some(decoded_message(format!(
                        "DAB Mode I, {}/12 FIBs, {hz:+.0} Hz, {names}",
                        blocks.len()
                    )));
                }
                continue;
            }
            self.energy += x.norm_sqr();
            self.samples += 1;
            if !self.samples.is_multiple_of(64) {
                continue;
            }
            if self.energy < self.power * 0.12 {
                self.low += 64;
            } else {
                if (2048..=3328).contains(&self.low) {
                    self.buf.clear();
                    self.capture = true;
                }
                self.low = 0;
                self.power = if self.power == 0. {
                    self.energy
                } else {
                    self.power * 0.98 + self.energy * 0.02
                };
            }
            self.energy = 0.;
        }
        Ok(msg)
    }
}
#[test]
fn service_label_from_mode_i_symbols() {
    let map = carriers();
    assert_eq!(map.len(), 1536);
    let mut fib = [255; 32];
    fib[..4].copy_from_slice(&[0x35, 1, 0, 7]);
    fib[4..20].copy_from_slice(b"Test station    ");
    let check = crc(&fib[..30]);
    fib[30..].copy_from_slice(&check.to_be_bytes());
    let mut plain = fib.repeat(3);
    disperse(&mut plain);
    let bits = super::fec::encode(&plain, &CODE, 6)
        .into_iter()
        .enumerate()
        .filter(|(i, _)| transmitted(*i))
        .map(|(_, v)| v)
        .collect::<Vec<_>>()
        .repeat(4);
    assert_eq!(bits.len(), 9216);
    let mut bins = vec![C::ZERO; FFT];
    for &k in &map {
        bins[k] = C::from_polar(1., (k * k % 237) as f32);
    }
    let mut signal = vec![C::new(0.02, 0.); 4096];
    signal.extend([C::ZERO; 2656]);
    let inv = rustfft::FftPlanner::new().plan_fft_inverse(FFT);
    for j in 0..4 {
        if j > 0 {
            for (i, &k) in map.iter().enumerate() {
                let a = (j - 1) * 3072 + i;
                bins[k] *= C::new(-f32::from(bits[a]), -f32::from(bits[a + 1536])) / 141.42136;
            }
        }
        let mut td = bins.clone();
        inv.process(&mut td);
        td.iter_mut().for_each(|v| *v /= 2048.);
        signal.extend_from_slice(&td[FFT - PREFIX..]);
        signal.extend(td);
    }
    signal.extend([C::ZERO; 512]);
    let mut dab = Dab::default();
    let result = dab.push(&signal, &mut None).unwrap().unwrap();
    assert_eq!(dab.valid, 12);
    assert_eq!(dab.points.len(), 384);
    assert!(dab.points.iter().all(|v| (v.norm() - 1.).abs() < 1e-4));
    assert!(result.message.contains("Test station"));
}
