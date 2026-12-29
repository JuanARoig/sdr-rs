//! Estimate noise from the last 512 samples. Apply the estimate directly
//! to the audio history, without waiting for a second block to overlap it.
use super::{
    Frame,
    broadcast::{self, Broadcast, LENGTH},
};
use rustfft::{Fft, FftPlanner, num_complex::Complex32 as C};
use std::sync::Arc;

const N: usize = 512;
const BINS: usize = N / 2 + 1;
pub(crate) const HOP: usize = 128;
pub(crate) const VOICE_DELAY: usize = LENGTH / 2;
const EDGE: usize = 150;
const POWER_FLOOR: f32 = 1e-14;

pub(crate) fn pair(delay: usize, i: usize) -> (usize, usize) {
    let mid = LENGTH - 1 - delay;
    (mid - i, mid + i)
}

pub(crate) fn mix_step(position: usize) -> usize {
    (position + 1) % HOP
}

// Match the value and first four derivatives at both ends. A linear
// ramp introduces broadband sidebands at each change of slope.
pub(crate) fn fade(i: usize) -> f64 {
    let x = i as f64 / HOP as f64;
    x.powi(5) * (126. + x * (-420. + x * (540. + x * (-315. + x * 70.))))
}

// Median/mean power separates isolated lines, speech and flat noise.
// Remember a voiced interval across short pauses. Suppress hiss in
// those gaps and around strong tones, sparing the changing spectrum
// of speech. A sustained broadband signal gradually passes unchanged.
pub(crate) fn voice_mask(previous: f32, density: f32) -> (f32, f32) {
    let memory = (previous - 0.002).max(((0.48 - density) / 0.22).clamp(0., 1.));
    let line = ((0.09 - density) / 0.055).clamp(0., 1.);
    let quiet = ((density - 0.58) / 0.46).clamp(0., 1.);
    (memory, quiet.max(line))
}

struct Kernel {
    base: Frame,
    weights: [Frame; VOICE_DELAY + 1],
}
impl Default for Kernel {
    fn default() -> Self {
        Self {
            base: [1.; 2],
            weights: [[0.; 2]; VOICE_DELAY + 1],
        }
    }
}

pub(crate) struct Adaptive {
    fm: bool,
    history: Broadcast,
    input: [Frame; N],
    pos: usize,
    active: bool,
    old: Kernel,
    new: Kernel,
    fft: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    scratch: Vec<C>,
    bins: [C; N],
    window: [f32; N],
    taper: [f32; VOICE_DELAY + 1],
    power: [[f32; BINS]; 2],
    sum: [f32; BINS],
    diff: f32,
    speech: f32,
    tilt: [f32; BINS],
}

fn median(values: &[f32]) -> f32 {
    let mut v = [0.; BINS];
    v[..values.len()].copy_from_slice(values);
    *v[..values.len()]
        .select_nth_unstable_by(values.len() / 2, f32::total_cmp)
        .1
}

impl Adaptive {
    pub(crate) fn new(fm: bool) -> Self {
        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(N);
        let inverse = planner.plan_fft_inverse(N);
        let size = fft
            .get_inplace_scratch_len()
            .max(inverse.get_inplace_scratch_len());
        let radius = if fm { broadcast::DELAY } else { VOICE_DELAY };
        Self {
            history: Broadcast::default(),
            fm,
            pos: 0,
            active: false,
            old: Kernel::default(),
            new: Kernel::default(),
            input: [[0.; 2]; N],
            fft,
            inverse,
            scratch: vec![C::ZERO; size],
            bins: [C::ZERO; N],
            window: std::array::from_fn(|i| {
                0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (N - 1) as f32).cos()
            }),
            taper: std::array::from_fn(|i| {
                let a = std::f32::consts::PI * i as f32 / radius as f32;
                let w = if fm {
                    0.35875
                        + 0.48829 * a.cos()
                        + 0.14128 * (2. * a).cos()
                        + 0.01168 * (3. * a).cos()
                } else {
                    0.54 + 0.46 * a.cos()
                };
                w / N as f32
            }),
            power: [[0.; BINS]; 2],
            sum: [0.; BINS],
            diff: 0.,
            speech: 0.,
            tilt: std::array::from_fn(|i| {
                1. + (i as f32 * super::AUDIO_RATE as f32 / (N as f32 * 2300.)).powi(2)
            }),
        }
    }

    pub(crate) fn process(&mut self, frames: &mut [Frame], strength: u8, voice_top: Option<usize>) {
        for frame in frames {
            let i = self.pos;
            self.input[N - HOP + i] = *frame;
            let buf = self.history.push(*frame);
            let mut y = if self.fm {
                Broadcast::filtered(buf)
            } else {
                buf[VOICE_DELAY].map(f64::from)
            };
            if self.active {
                let radius = if self.fm {
                    broadcast::DELAY
                } else {
                    VOICE_DELAY
                };
                let t = fade(i);
                for (ch, value) in y.iter_mut().enumerate().take(if self.fm { 2 } else { 1 }) {
                    let gain = |a: Frame, b: Frame| {
                        let value = f64::from(a[ch]);
                        value + t * (f64::from(b[ch]) - value)
                    };
                    *value *= gain(self.old.base, self.new.base);
                    let center = LENGTH - 1 - radius;
                    *value +=
                        f64::from(buf[center][ch]) * gain(self.old.weights[0], self.new.weights[0]);
                    for j in 1..=radius {
                        let (l, r) = pair(radius, j);
                        *value += (f64::from(buf[l][ch]) + f64::from(buf[r][ch]))
                            * gain(self.old.weights[j], self.new.weights[j]);
                    }
                }
                if !self.fm {
                    y[1] = y[0];
                }
            }
            *frame = y.map(|v| v.clamp(-1., 1.) as f32);
            self.pos = mix_step(i);
            if self.pos == 0 {
                self.update(strength, voice_top);
                self.input.copy_within(HOP.., 0);
            }
        }
    }

    fn update(&mut self, strength: u8, voice_top: Option<usize>) {
        if strength == 0 && !self.active {
            return;
        }
        std::mem::swap(&mut self.old, &mut self.new);
        if strength == 0 {
            self.active =
                self.old.base != [1.; 2] || self.old.weights.iter().any(|f| *f != [0.; 2]);
            self.new = Kernel::default();
            self.sum.fill(0.);
            self.diff = 0.;
            self.speech = 0.;
            self.power.fill([0.; BINS]);
            return;
        }
        self.active = true;
        // A complex FFT of L + iR contains both real spectra. Mono voice
        // uses only the real part. The stereo sum is usually much quieter
        // than the difference on FM, even when the programme is mono.
        for ((z, f), &w) in self.bins.iter_mut().zip(&self.input).zip(&self.window) {
            *z = C::new(f[0] * w, if self.fm { f[1] * w } else { 0. });
        }
        self.fft
            .process_with_scratch(&mut self.bins, &mut self.scratch);
        let mut difference = 0.;
        for i in 0..BINS {
            let a = self.bins[i];
            let b = self.bins[(N - i) % N].conj();
            let l = (a + b) * 0.5;
            let r = (a - b) * C::new(0., -0.5);
            let mid = if self.fm { (l + r) * 0.5 } else { l };
            self.sum[i] += 0.22 * (mid.norm_sqr() - self.sum[i]);
            if self.fm && (20..145).contains(&i) {
                difference += 0.25 * (l - r).norm_sqr() * self.tilt[i];
            }
            self.power[0][i] += 0.44 * (l.norm_sqr() - self.power[0][i]);
            self.power[1][i] += 0.44 * (r.norm_sqr() - self.power[1][i]);
        }
        self.diff += 0.22 * (difference / 125. - self.diff);
        let top = voice_top.unwrap_or(28).clamp(3, 38);
        let amount = f32::from(strength.min(65)) * 0.01;
        let amount = if self.fm {
            // Preserve dense, broadband modulation. Compare the middle of
            // the sum spectrum to the side noise and the upper audio edge.
            let high = median(&self.sum[140..157]);
            let density = median(&self.sum[26..128]) / (self.diff.max(64. * high) + POWER_FLOOR);
            amount * ((0.12 - density) / 0.08).clamp(0., 1.)
        } else {
            let band = &self.sum[2..top];
            let density =
                median(band) / (band.iter().sum::<f32>() / band.len() as f32 + POWER_FLOOR);
            let (memory, weight) = voice_mask(self.speech, density);
            self.speech = memory;
            amount * memory * weight
        };
        let edge = if self.fm { EDGE } else { 45 };
        let mut gains = [[0.; EDGE]; 2];
        for (ch, g) in gains
            .iter_mut()
            .enumerate()
            .take(if self.fm { 2 } else { 1 })
        {
            let p = &self.power[ch];
            // Estimate the local floor after compensating for the typical
            // FM de-emphasis slope. Cap it by the top of the audio band so
            // a busy programme does not become its own noise estimate.
            let floor = if self.fm {
                let equalized: [f32; BINS] = std::array::from_fn(|i| p[i] * self.tilt[i]);
                let high = p[140..161].iter().sum::<f32>()
                    / self.tilt[140..161].iter().map(|x| x.recip()).sum::<f32>();
                median(&equalized[4..157]).min(1.55 * high)
            } else {
                median(&p[2..=top])
            };
            // Protect the full main lobe of a strong line. Otherwise
            // truncating the inverse transform attenuates the peak itself.
            let mut protect = [0f32; EDGE];
            for (i, &power) in p[..edge].iter().enumerate() {
                let (ratio, limit, span, width) = if self.fm {
                    (power / (floor / self.tilt[i] + POWER_FLOOR), 6., 12., 7)
                } else {
                    (power / (floor + POWER_FLOOR), 20., 15., 2)
                };
                if ratio > limit {
                    let peak = ((ratio - limit) / span).min(1.);
                    for x in &mut protect[i.saturating_sub(width)..(i + width + 1).min(edge)] {
                        *x = x.max(peak);
                    }
                }
            }
            for (i, y) in g[..edge].iter_mut().enumerate() {
                let suppression = if self.fm {
                    1.6 - 0.32 * p[i] / (floor / self.tilt[i] + POWER_FLOOR)
                } else {
                    1.4 - 0.12 * p[i] / (floor + POWER_FLOOR)
                };
                *y = 1. - amount * suppression.clamp(0., 1. - protect[i]);
            }
            self.new.base[ch] = g[edge - 6..edge].iter().sum::<f32>() / 6.;
        }
        // Synthesize the difference from the base response. Tapering limits
        // its support to the existing lookahead. Interpolate between updates.
        self.bins.fill(C::ZERO);
        for i in 0..edge {
            let v = C::new(
                gains[0][i] - self.new.base[0],
                if self.fm {
                    gains[1][i] - self.new.base[1]
                } else {
                    0.
                },
            );
            self.bins[i] = v;
            self.bins[(N - i) % N] = v;
        }
        self.inverse
            .process_with_scratch(&mut self.bins, &mut self.scratch);
        for (i, w) in self.new.weights.iter_mut().enumerate() {
            let x = self.bins[i] * self.taper[i];
            *w = [x.re, x.im];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    #[test]
    fn mix_is_bounded_symmetric_and_flat_at_both_ends() {
        assert_eq!((fade(0), fade(HOP)), (0., 1.));
        assert!(fade(1) < 1e-8);
        for i in 0..HOP {
            assert!(fade(i) <= fade(i + 1));
            assert!((fade(i) + fade(HOP - i) - 1.).abs() < 1e-12);
        }
    }

    #[test]
    fn changing_suppression_does_not_modulate_treble_into_the_pilot_band() {
        // Alternate strong and weak suppression on a high audio tone plus
        // broadband noise. Check a whole band around the pilot, since the
        // clock of the control updates need not coincide with the pilot.
        let mut rng = 63u32;
        let mut noise = || {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            0.02 * f64::from(rng as i32) / f64::from(i32::MAX)
        };
        let mut x: Vec<Frame> = (0..24000)
            .map(|i| {
                let tone = 0.14 * (TAU * 14600. * i as f64 / 48000.).sin();
                [(tone + noise()) as f32, (tone + noise()) as f32]
            })
            .collect();
        let mut filter = Adaptive::new(true);
        for (i, block) in x.chunks_mut(7 * HOP).enumerate() {
            filter.process(block, if i % 2 == 0 { 65 } else { 0 }, None);
        }
        let x = &x[4800..];
        let mut power = 0.;
        for k in 7592..=7608 {
            let mut re = 0.;
            let mut im = 0.;
            for (i, frame) in x.iter().enumerate() {
                let a = TAU * i as f64 / x.len() as f64;
                let y = f64::from(frame[0]) * (1. - a.cos());
                let (s, c) = (a * k as f64).sin_cos();
                re += y * c;
                im += y * s;
            }
            power += re * re + im * im;
        }
        let amplitude = 2. * power.sqrt() / x.len() as f64;
        assert!(amplitude < 1e-8, "pilot band amplitude {amplitude}");
    }

    #[test]
    fn pauses_keep_noise_reduction_without_damping_syllables() {
        let (mut memory, syllable) = voice_mask(0., 0.24);
        assert_eq!((memory, syllable), (1., 0.));
        for _ in 0..75 {
            let (next, pause) = voice_mask(memory, 1.);
            assert!(next * pause > 0.75);
            memory = next;
        }
        assert_eq!(voice_mask(memory, 0.35).1, 0.);
        for _ in 0..500 {
            memory = voice_mask(memory, 1.).0;
        }
        assert_eq!(memory, 0.);
    }

    #[test]
    fn steady_tones_retain_level_and_quiet_channel_separation() {
        for (fm, delay) in [(true, broadcast::DELAY), (false, VOICE_DELAY)] {
            let mut state = 1982u32;
            let mut random = || {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                state as i32 as f32 / i32::MAX as f32
            };
            let tone = |i: usize| (0.12 * (TAU * 1375. * i as f64 / 48000.).sin()) as f32;
            let mut data: Vec<_> = (0..48000)
                .map(|i| {
                    let x = tone(i) + 0.04 * random();
                    [x, if fm { 0.04 * random() } else { x }]
                })
                .collect();
            let input = data.clone();
            let mut rx = Adaptive::new(fm);
            for samples in data.chunks_mut(157) {
                rx.process(samples, 65, (!fm).then_some(28));
            }
            let mut signal = 0.;
            let mut corr = 0.;
            let mut before = 0.;
            let mut after = 0.;
            for i in 12000..36000 {
                let x = tone(i);
                let y = data[i + delay];
                signal += x * x;
                corr += x * y[0];
                before += (input[i][0] - x).powi(2);
                after += (y[0] - x).powi(2);
                if !fm {
                    assert_eq!(y[0], y[1]);
                }
            }
            assert!((corr / signal - 1.).abs() < 0.04, "{fm}: {}", corr / signal);
            assert!(after < 0.65 * before, "{fm}: {after} vs {before}");
        }
    }

    #[test]
    fn broadband_programme_is_not_learned_as_hiss() {
        // Generate a repeatable multitone with equal power across the passband.
        for fm in [false, true] {
            let hz = if fm { 12_000 } else { 2400 };
            let mut x = vec![[0.; 2]; 16384];
            for i in 3..=hz / 94 {
                let phase = i * i * 19 % 71;
                for (n, frame) in x[..512].iter_mut().enumerate() {
                    let amp = (TAU * (n * i + phase) as f64 / 512.).sin() as f32 * 0.003;
                    *frame = [frame[0] + amp; 2];
                }
            }
            for i in 512..x.len() {
                x[i] = x[i % 512];
            }
            let mut expected = x.clone();
            if fm {
                Broadcast::default().process(&mut expected);
            } else {
                expected.rotate_right(VOICE_DELAY);
            }
            Adaptive::new(fm).process(&mut x, 65, (!fm).then_some(28));
            let err = x[8192..]
                .iter()
                .zip(&expected[8192..])
                .map(|(a, b)| (a[0] - b[0]).abs())
                .fold(0., f32::max);
            assert!(err < 1e-5, "{fm}: {err}");
        }
    }

    #[test]
    fn strength_changes_do_not_move_the_sample_clock_or_leave_a_stale_mask() {
        for fm in [true, false] {
            let mut filter = Adaptive::new(fm);
            let mut data: Vec<_> = (0..4096)
                .map(|i| [(i as f32 * 0.1).sin() * 0.1; 2])
                .collect();
            let mut baseline = data.clone();
            if fm {
                Broadcast::default().process(&mut baseline);
            } else {
                baseline.rotate_right(VOICE_DELAY);
            }
            filter.process(&mut data[..1349], 65, None);
            filter.process(&mut data[1349..], 0, None);
            assert_eq!(data[1349 + HOP * 2..], baseline[1349 + HOP * 2..]);
        }
    }
}
