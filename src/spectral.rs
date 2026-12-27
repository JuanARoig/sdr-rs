//! Optional 50% overlap-add speech enhancement. Allocate only on first use.
//! A shared real mask preserves the stereo image. Never used on decoder I/Q.
use crate::dsp::Frame;
use rustfft::{Fft, FftPlanner, num_complex::Complex32 as C};
use std::sync::Arc;
const N: usize = 512;
const H: usize = N / 2;
pub(crate) const VOICE_TOP: usize = 3600 * N / crate::dsp::AUDIO_RATE as usize;

// Each DSB sideband occupies half the selected RF width. Keep the
// speech mask inside it, even when the receiver filter has a soft edge.
pub(crate) fn dsb_top(width: u32) -> usize {
    ((width / 2).min(3600) as usize * N) / crate::dsp::AUDIO_RATE as usize
}
// Estimate the receiver noise before the channel filter removes it. Work
// after decimation, with a short spectrum every 20 ms per automatic VFO.
const PROBE: usize = 256;
pub(crate) struct AutoNoise {
    fft: Arc<dyn Fft<f32>>,
    scratch: Vec<C>,
    bins: [C; PROBE],
    window: [f32; PROBE],
    bin_hz: f32,
    edge: usize,
    period: usize,
    pos: usize,
    snr: Option<f32>,
    fm_guard: Option<[f32; PROBE * 3 / 8]>,
    pub strength: u8,
}

// SNR in dB relative to a 3 kHz reference noise bandwidth. Ramp from
// 0% at 39 dB to 65% at 26 dB, with a bounded change per observation.
pub(crate) fn auto_strength(old: u8, db: u8) -> u8 {
    let target = 39u8.saturating_sub(db).min(13) * 5;
    let old = old.min(65);
    target.clamp(old.saturating_sub(5), old + 8)
}
// Require a large power contrast before overriding the median estimate.
pub(crate) fn fm_background(background: f32, quiet: f32) -> f32 {
    if quiet * 8. < background {
        quiet
    } else {
        background
    }
}

impl AutoNoise {
    pub fn new(rate: f32, width: u32, wide_fm: bool) -> Self {
        let fft = FftPlanner::new().plan_fft_forward(PROBE);
        let bin_hz = rate / PROBE as f32;
        Self {
            scratch: vec![C::ZERO; fft.get_inplace_scratch_len()],
            fft,
            bins: [C::ZERO; PROBE],
            window: std::array::from_fn(|i| {
                let a = std::f32::consts::TAU * i as f32 / PROBE as f32;
                0.42 - 0.5 * a.cos() + 0.08 * (2. * a).cos()
            }),
            bin_hz,
            edge: ((0.5 * width as f32 / bin_hz).ceil() as usize).max(2),
            period: ((rate / 50.) as usize).max(PROBE),
            pos: 0,
            snr: None,
            fm_guard: wide_fm.then_some([0.; PROBE * 3 / 8]),
            strength: 0,
        }
    }
    pub fn push(&mut self, x: C) -> bool {
        if self.pos < PROBE {
            self.bins[self.pos] = x * self.window[self.pos];
        }
        self.pos += 1;
        if self.pos < self.period {
            return false;
        }
        self.pos = 0;
        let db = match self.measure() {
            Some(db) => {
                let mean = self.snr.get_or_insert(db);
                *mean += 0.2 * (db - *mean);
                mean.round() as u8
            }
            None => {
                self.snr = None;
                60
            }
        };
        let previous = self.strength;
        self.strength = auto_strength(previous, db);
        self.strength != previous
    }
    fn measure(&mut self) -> Option<f32> {
        // Leave three bins for window leakage and stay away from the
        // decimator roll-off. Without enough background, favor dry audio.
        let end = PROBE * 3 / 8;
        if self.edge + 12 > end {
            return None;
        }
        self.fft
            .process_with_scratch(&mut self.bins, &mut self.scratch);
        let mut signal = self.bins[0].norm_sqr();
        let mut guard = [0.; PROBE];
        let mut count = 0;
        for i in 1..end {
            for bin in [self.bins[i], self.bins[PROBE - i]] {
                if i <= self.edge {
                    signal += bin.norm_sqr();
                } else if i > self.edge + 3 {
                    guard[count] = bin.norm_sqr();
                    count += 1;
                }
            }
        }
        // Wide sidebands can occupy most of the guard on broadcast FM.
        // Average mirrored bins over time so a gap must occur on both
        // sides and persist across spectra. Ignore isolated low bins.
        let quiet = self.fm_guard.as_mut().map(|means| {
            for (mean, pair) in means.iter_mut().zip(guard[..count].as_chunks::<2>().0) {
                let power = (pair[0] + pair[1]) * 0.5;
                *mean = if self.snr.is_none() {
                    power
                } else {
                    *mean + 0.125 * (power - *mean)
                };
            }
            means[..count / 2]
                .windows(3)
                .map(|w| (w[0] + w[1] + w[2]) / 3.)
                .fold(f32::INFINITY, f32::min)
        });
        // The median rejects isolated neighbors. For Gaussian noise the
        // mean bin power is the median divided by ln(2). The window energy
        // cancels because both measurements use the same transform.
        let median = *guard[..count]
            .select_nth_unstable_by(count / 2, f32::total_cmp)
            .1;
        let background = median / std::f32::consts::LN_2;
        let noise = quiet.map_or(background, |q| fm_background(background, q));
        if signal <= 1e-12 || !signal.is_finite() || !noise.is_finite() {
            return None;
        }
        let wanted = (signal - noise * (2 * self.edge + 1) as f32).max(0.);
        let reference = noise * (3000. / self.bin_hz);
        Some((10. * (wanted / reference.max(1e-20)).log10()).clamp(0., 60.))
    }
}

#[derive(Clone, Copy, Default)]
struct Bin {
    power: f32,
    noise: f32,
    gain: f32,
    age: u16,
}
pub(crate) struct Enhancer {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    win: [f32; N],
    input: [Frame; N],
    output: [Frame; H],
    overlap: [Frame; H],
    pos: usize,
    dry: bool,
    automatic: bool,
    bins: [Bin; H + 1],
    spectrum: [[C; N]; 2],
    scratch: Vec<C>,
}
impl Enhancer {
    pub fn new(automatic: bool) -> Self {
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(N);
        let inverse = planner.plan_fft_inverse(N);
        let n = forward
            .get_inplace_scratch_len()
            .max(inverse.get_inplace_scratch_len());
        Self {
            forward,
            inverse,
            win: std::array::from_fn(|i| {
                (std::f32::consts::PI * (i as f32 + 0.5) / N as f32).sin()
            }),
            input: [[0.; 2]; N],
            output: [[0.; 2]; H],
            overlap: [[0.; 2]; H],
            pos: 0,
            dry: true,
            automatic,
            bins: [Bin::default(); H + 1],
            spectrum: [[C::ZERO; N]; 2],
            scratch: vec![C::ZERO; n],
        }
    }
    pub fn process(
        &mut self,
        frames: &mut [Frame],
        strength: u8,
        notch: bool,
        voice_top: Option<usize>,
        stereo: bool,
    ) {
        for frame in frames {
            self.input[H + self.pos] = *frame;
            *frame = self.output[self.pos];
            self.pos += 1;
            if self.pos == H {
                self.transform(strength.min(100) as f32 * 0.01, notch, voice_top, stereo);
                self.input.copy_within(H.., 0);
                self.pos = 0;
            }
        }
    }
    fn transform(&mut self, amount: f32, notch: bool, voice_top: Option<usize>, stereo: bool) {
        // Auto keeps a fixed delay. A clean block is copied exactly, with
        // no FFT round trip. Seed the first overlap when processing resumes.
        if amount == 0. && !notch && self.dry {
            self.output.copy_from_slice(&self.input[..H]);
            return;
        }
        if self.dry {
            for (i, frame) in self.overlap.iter_mut().enumerate() {
                *frame = self.input[i].map(|x| x * (1. - self.win[i] * self.win[i]));
            }
        }
        self.dry = amount == 0. && !notch;
        let channels = if stereo { 2 } else { 1 };
        let mut p = [0f32; H + 1];
        for (ch, buf) in self.spectrum.iter_mut().take(channels).enumerate() {
            for (i, x) in buf.iter_mut().enumerate() {
                *x = C::new(self.input[i][ch] * self.win[i], 0.);
            }
            self.forward.process_with_scratch(buf, &mut self.scratch);
            for (sum, v) in p.iter_mut().zip(buf) {
                *sum += v.norm_sqr();
            }
        }
        let mut gain = [1f32; H + 1];
        for (i, b) in self.bins.iter_mut().enumerate() {
            let x = p[i];
            b.power += 0.24 * (x - b.power);
            // Seed using neighbors so a transmission already in progress
            // isn't learned as the noise floor. Follow minima faster.
            let side = (p[i.saturating_sub(3)] + p[(i + 3).min(H)]) * 0.5;
            if b.noise == 0. {
                b.noise = x.min(side);
                b.gain = 1.;
            }
            let low = b.power.min(side * 2. + 1e-14);
            b.noise += (low - b.noise) * if low < b.noise { 0.12 } else { 0.008 };
            let prior = (b.power - b.noise).max(0.);
            let wiener = prior / (prior + b.noise + 1e-16);
            let mut target = 0.16 + 0.84 * wiener;
            // Suppress rumble and hiss more than the voice band.
            if voice_top.is_some_and(|top| !(2..=top).contains(&i)) {
                target *= 0.35;
            }
            let mut wanted = 1. + amount * (target - 1.);
            // Outside the speech band, allow a lower floor for hiss only.
            // A strong component has Wiener gain near one and is spared.
            if self.automatic && voice_top.is_some_and(|top| i > top) {
                wanted *= 1. - amount * (1. - wiener);
            }
            b.gain += (wanted - b.gain) * if wanted > b.gain { 0.6 } else { 0.18 };
            gain[i] = b.gain;
            if notch && (3..=40).contains(&i) {
                let peak = x > p[i - 1] && x >= p[i + 1] && x > 40. * (side + 1e-10);
                b.age = notch_age(b.age, peak);
            }
        }
        // A stationary interferer must persist for almost half a second.
        if notch {
            for i in 3..=40 {
                let depth = ((self.bins[i].age as f32 - 80.) / 32.).clamp(0., 1.);
                for g in &mut gain[i - 1..=i + 1] {
                    *g *= 1. - 0.98 * depth;
                }
            }
        }
        for (ch, buf) in self.spectrum.iter_mut().take(channels).enumerate() {
            for (i, x) in buf.iter_mut().enumerate() {
                *x *= gain[i.min(N - i)];
            }
            self.inverse.process_with_scratch(buf, &mut self.scratch);
            for i in 0..H {
                let x = self.overlap[i][ch] + buf[i].re * self.win[i] / N as f32;
                self.output[i][ch] = x.clamp(-1., 1.);
                self.overlap[i][ch] = buf[i + H].re * self.win[i + H] / N as f32;
            }
        }
        if !stereo {
            for f in &mut self.output {
                f[1] = f[0];
            }
        }
    }
}

pub(crate) fn notch_age(age: u16, peak: bool) -> u16 {
    if peak {
        age.saturating_add(1).min(120)
    } else {
        age.saturating_sub(6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broadcast_sidebands_do_not_mask_a_quiet_gap() {
        // Drive exact FFT bins. Most of each guard is occupied, with a gap
        // before the outer bands. A gap on one side alone is insufficient.
        let mut probe = AutoNoise::new(512000., 180000, true);
        let mut spectrum = [C::ZERO; PROBE];
        spectrum[0] = C::new(1., 0.);
        for i in 59..96 {
            spectrum[i] = C::new(0.03, 0.);
            spectrum[PROBE - i] = C::new(0.03, 0.);
        }
        let mut feed = |mut bins: [C; PROBE]| {
            // Center the test impulse in the Blackman window.
            for bin in bins.iter_mut().skip(1).step_by(2) {
                *bin = -*bin;
            }
            FftPlanner::new().plan_fft_inverse(PROBE).process(&mut bins);
            for _ in 0..40 {
                for i in 0..probe.period {
                    probe.push(bins[i % PROBE]);
                }
            }
            probe.strength
        };
        assert_eq!(feed(spectrum), 0);
        spectrum[48..59].fill(C::new(0.03, 0.));
        assert!(feed(spectrum) > 0);
    }

    #[test]
    fn no_background_or_no_input_releases_to_zero() {
        for (rate, width) in [(192000., 180000), (48000., 12500)] {
            let mut auto = AutoNoise::new(rate, width, width == 180000);
            auto.strength = 65;
            for i in 0..13 * auto.period {
                let x = if rate > 48000. {
                    C::new(tone(i, 5432.), tone(i, 16161.))
                } else {
                    C::ZERO
                };
                auto.push(x);
            }
            assert_eq!(auto.strength, 0);
            assert!(auto.snr.is_none());
        }
    }

    #[test]
    fn automatic_hiss_filter_preserves_voice_band() {
        let mut seed = 4321u32;
        let samples: Vec<_> = (0..24000)
            .map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                [0.25 * tone(i, 1500.) + (seed as i32 as f32) * 1e-11; 2]
            })
            .collect();
        let band = |automatic| {
            let mut y = samples.clone();
            Enhancer::new(automatic).process(&mut y, 65, false, Some(VOICE_TOP), false);
            let power = |first: usize, last: usize| {
                let mut buf: Vec<_> = y[12000..].iter().map(|f| C::new(f[0], 0.)).collect();
                FftPlanner::new()
                    .plan_fft_forward(buf.len())
                    .process(&mut buf);
                buf[first / 4..last / 4]
                    .iter()
                    .map(|x| x.norm_sqr())
                    .sum::<f32>()
            };
            (power(1400, 1600), power(4000, 7000))
        };
        let (v, h) = band(false);
        let (v_auto, h_auto) = band(true);
        assert!((v_auto / v - 1.).abs() < 0.001 && h_auto < h * 0.8);
    }

    fn tone(i: usize, hz: f64) -> f32 {
        (std::f64::consts::TAU * i as f64 * hz / 48000.).sin() as f32
    }

    #[test]
    fn dsb_speech_mask_respects_the_selected_sideband_edge() {
        assert_eq!(dsb_top(5400), 28);
        assert_eq!(dsb_top(u32::MAX), VOICE_TOP);
        let level = |hz, width| {
            let mut y: Vec<_> = (0..24000).map(|i| [0.25 * tone(i, hz); 2]).collect();
            Enhancer::new(false).process(&mut y, 65, false, Some(dsb_top(width)), false);
            y[12000..].iter().map(|x| x[0] * x[0]).sum::<f32>()
        };
        // Tune the same test signals with two different channel widths.
        assert!(level(3000., 5400) < 0.5 * level(3000., 8000));
        assert!(level(2400., 5400) > 0.98 * level(2400., 8000));
    }

    #[test]
    fn overlap_is_unity_and_stereo_coherent_across_blocks() {
        let mut y: Vec<_> = (0..48000)
            .map(|i| [tone(i, 355.) * 0.7, tone(i, 2825.) * 0.4])
            .collect();
        let x = y.clone();
        let mut filter = Enhancer::new(false);
        for block in y.chunks_mut(181) {
            filter.process(block, 0, false, None, true);
        }
        assert!(y[..N].iter().flatten().all(|v| v.abs() < 1e-6));
        for (a, b) in x.iter().flatten().zip(y[N..].iter().flatten()) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn notch_spares_short_bursts_and_releases_after_silence() {
        let mut y: Vec<_> = (0..72000)
            .map(|i| {
                [if (48000..60000).contains(&i) {
                    0.
                } else {
                    tone(i, 937.5) * 0.5
                }; 2]
            })
            .collect();
        Enhancer::new(false).process(&mut y, 0, true, Some(VOICE_TOP), false);
        let rms = |a, b| (y[a..b].iter().map(|x| x[0] * x[0]).sum::<f32>() / (b - a) as f32).sqrt();
        assert!(rms(1500, 18000) > 0.34);
        assert!(rms(36000, 48000) < 0.035);
        assert!(rms(62000, 72000) > 0.34);
    }

    #[test]
    fn suppression_preserves_speech_band_components_in_stationary_noise() {
        let mut seed = 1997u32;
        let clean = |i| 0.06 * (tone(i, 300.) + tone(i, 900.) + tone(i, 2600.));
        let x: Vec<_> = (0..96000)
            .map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                [clean(i) + 0.12 * (seed as i32 as f32 / i32::MAX as f32); 2]
            })
            .collect();
        let mut y = x.clone();
        Enhancer::new(false).process(&mut y, 65, false, Some(VOICE_TOP), false);
        let frames = &y[24000 + N..72000 + N];
        let error = |data: &[Frame]| {
            data.iter()
                .enumerate()
                .map(|(i, x)| (x[0] - clean(i + 24000)).powi(2))
                .sum::<f32>()
        };
        assert!(error(frames) < 0.65 * error(&x[24000..72000]));
        for hz in [300., 900., 2600.] {
            let amplitude = frames
                .iter()
                .enumerate()
                .map(|(i, x)| x[0] * tone(i + 24000, hz))
                .sum::<f32>()
                / 24000.;
            assert!((0.050..0.064).contains(&amplitude), "{hz} {amplitude}");
        }
    }
}
