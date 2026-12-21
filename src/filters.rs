//! Optional per-channel processing. State persists across I/Q reads.
use rustfft::num_complex::Complex32 as C;
use std::f32::consts::TAU;

const BLANK_LIMIT: u8 = 16;
const IF_WEIGHT: u32 = 24;

#[derive(Default)]
pub(crate) struct Blanker {
    mean: f32,
    run: u8,
}
impl Blanker {
    /// Exclude impulses from the running reference. Reacquire a sustained
    /// level change after 16 samples so a stronger carrier cannot lock us out.
    pub fn push(&mut self, sample: C, ratio: f32) -> C {
        let p = sample.norm_sqr();
        if self.mean > 0. && p > ratio * self.mean && self.run < BLANK_LIMIT {
            self.run += 1;
            return C::ZERO;
        }
        if self.mean == 0. || self.run == BLANK_LIMIT {
            self.mean = p;
        } else {
            self.mean += (p - self.mean) / 1024.;
        }
        self.run = 0;
        sample
    }
}

#[derive(Default)]
pub(crate) struct FmFilter {
    previous: C,
    older: C,
}
impl FmFilter {
    /// Symmetric three-tap complex IF low-pass. The center tap outweighs
    /// both neighbors together even at full strength, avoiding phase flips.
    pub fn push(&mut self, x: C, strength: u8) -> C {
        let a = strength.min(100) as f32 * (IF_WEIGHT as f32 / 10_000.);
        let y = self.previous * (1. - 2. * a) + (self.older + x) * a;
        self.older = self.previous;
        self.previous = x;
        y
    }
}

/// Standard CTCSS frequencies in tenths of a hertz.
pub const TONES: [u16; 50] = [
    670, 693, 719, 744, 770, 797, 825, 854, 885, 915, 948, 974, 1000, 1035, 1072, 1109, 1148, 1188,
    1230, 1273, 1318, 1365, 1413, 1462, 1514, 1567, 1598, 1622, 1655, 1679, 1713, 1738, 1773, 1799,
    1835, 1862, 1899, 1928, 1966, 1995, 2035, 2065, 2107, 2181, 2257, 2291, 2336, 2418, 2503, 2541,
];
const DECIMATION: u32 = 40;
const RATE: u32 = crate::dsp::AUDIO_RATE / DECIMATION;
const WINDOW: u32 = RATE / 2;

pub(crate) struct Ctcss {
    coeff: [f32; TONES.len()],
    bins: [[f32; 2]; TONES.len()],
    low: [f32; 6],
    dc: f32,
    decim: u32,
    count: u32,
    energy: f32,
    pub tone: Option<u16>,
}
impl Default for Ctcss {
    fn default() -> Self {
        Self {
            coeff: TONES.map(|t| 2. * (TAU * t as f32 / (10. * RATE as f32)).cos()),
            bins: [[0.; 2]; TONES.len()],
            low: [0.; 6],
            dc: 0.,
            decim: 0,
            count: 0,
            energy: 0.,
            tone: None,
        }
    }
}
impl Ctcss {
    /// NFM discriminator runs at 48 kHz. Reject DC and attenuate voice before
    /// decimation. Goertzel energies are evaluated at the actual tone frequencies.
    pub fn push(&mut self, mut x: f32) {
        self.dc += 0.005 * (x - self.dc);
        x -= self.dc;
        for pole in &mut self.low {
            *pole += 0.045 * (x - *pole);
            x = *pole;
        }
        self.decim += 1;
        if self.decim < DECIMATION {
            return;
        }
        self.decim = 0;
        self.energy += x * x;
        for (s, &k) in self.bins.iter_mut().zip(&self.coeff) {
            *s = [x + k * s[0] - s[1], s[0]];
        }
        self.count += 1;
        if self.count == WINDOW {
            let mut best = 0.;
            let mut second = 0.;
            let mut winner = None;
            for ((&[a, b], &k), t) in self.bins.iter().zip(&self.coeff).zip(TONES) {
                let p = a * a + b * b - k * a * b;
                if p > best {
                    second = best;
                    best = p;
                    winner = Some(t);
                } else if p > second {
                    second = p;
                }
            }
            // A clean sinusoid puts about N * energy / 2 into a single bin.
            self.tone = if self.energy > 1e-6 * WINDOW as f32
                && best > self.energy * WINDOW as f32 * 0.18
                && best > second * 2.
            {
                winner
            } else {
                None
            };
            self.energy = 0.;
            self.count = 0;
            self.bins.fill([0.; 2]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blanker_ignores_an_impulse_and_recovers_after_a_level_step() {
        let mut b = Blanker::default();
        assert_eq!(b.push(C::ONE, 10.), C::ONE);
        assert_eq!(b.push(C::ONE * 50., 10.), C::ZERO);
        assert_eq!(b.push(C::ONE, 10.), C::ONE);
        for _ in 0..16 {
            assert_eq!(b.push(C::ONE * 4., 10.), C::ZERO);
        }
        assert_eq!(b.push(C::ONE * 4., 10.), C::ONE * 4.);
    }

    #[test]
    fn fm_filter_suppresses_high_frequency_interference() {
        let mut f = FmFilter::default();
        let signal = C::new(0.5, -0.3);
        for i in 0..100 {
            let sample = signal + C::I * if i % 2 == 0 { 0.2 } else { -0.2 };
            let y = f.push(sample, 100);
            if i > 2 {
                assert!((y - signal).norm() < 0.01);
            }
        }
    }

    #[test]
    fn distinguishes_all_standard_tones_and_releases_on_silence() {
        for tone in TONES {
            let mut c = Ctcss::default();
            for i in 0..24_000 {
                let t = TAU * i as f32 / 48000.;
                c.push(0.12 * (t * tone as f32 / 10.).sin() + 0.5 * (t * 1000.).sin());
            }
            assert_eq!(c.tone, Some(tone));
            for _ in 0..24_000 {
                c.push(0.);
            }
            assert_eq!(c.tone, None);
        }
    }
}
