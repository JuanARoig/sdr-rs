//! Receiver design rules. All rates in Hz. No shared state between VFOs.
use super::{C, Mode, TAU};

// Hold the transition in Hz as the last half-band stage changes. A Blackman
// window needs about six taps per inverse transition width. Bound the work
// for exceptional input rates and very narrow filters.
pub(crate) fn taps(rate: u32, transition: u32) -> usize {
    let n = (6u64 * rate as u64).div_ceil(transition.max(1) as u64);
    2 * (n.clamp(63, 767) as usize / 2) + 1
}
pub(super) fn design(mode: Mode, bw: u32, input: u32, output: u32) -> (f32, usize) {
    let transition = match mode {
        Mode::WFM => 30000,
        Mode::NFM => 3500,
        Mode::AM => 2400,
        Mode::USB | Mode::LSB | Mode::DSB => 760,
        Mode::CW => 1800,
        Mode::RAW => (bw / 6).max(2500),
    };
    // For CW the final width is set by the baseband low-pass cascade.
    let width = if mode == Mode::CW {
        bw + transition
    } else {
        bw
    };
    let guard = output.saturating_sub(width).max(transition / 2);
    (width as f32 * 0.5, taps(input, transition.min(guard)))
}

// Time from the input origin back to the center of the first SSB output.
// The half-band delays form 15 * (1 + 2 + ... + div/2). The resampler
// emits on the sample before its clock crosses the first audio deadline.
pub(crate) fn sideband_delay(input: u32, div: u32, taps: usize, phase: u64) -> f64 {
    let ticks = 15 * (div - 1) + div * (taps as u32 / 2 + 1);
    let audio = f64::from(super::AUDIO_RATE);
    (f64::from(ticks) + phase as f64 / audio) / f64::from(input) - 1. / audio
}

// Follow small amplitude errors only when mean power is close to the
// squared peak level. Back off on modulated signals to avoid intermodulation.
pub(crate) fn sideband_level(level: f32, peak: f32, power: f32, floor: f32) -> f32 {
    let steady = ((power / (level * level) - 0.65) / 0.15).clamp(0., 1.);
    let trim = ((peak - level) * 0.05).clamp(-0.005 * level, 0.005 * level);
    (level + steady * trim).max(floor)
}

// The envelope keeps following the configured attack and release.
// Move the applied level only as far as needed to stay within 3%
// of that envelope. Small cyclic changes no longer modulate the audio.
pub(crate) fn stable_level(previous: f32, envelope: f32, floor: f32) -> f32 {
    let target = envelope.max(floor);
    previous.clamp((target * 0.97).max(floor), target * 1.03)
}

// Digital gain control for a changing voice signal. The ordinary peak
// follower stays active during the hold, including its attack and decay.
const WINDOW: u16 = 480;
const HOLD: u16 = 150;
pub(crate) fn voice_hold(old: u16, changed: bool) -> u16 {
    if changed { HOLD } else { old.saturating_sub(1) }
}

pub(crate) fn voice_changed(power: f32, low: f32, high: f32) -> bool {
    power > low * 16. || high > power * 16.
}
pub(crate) fn voice_blend(old: u16, active: bool) -> u16 {
    if active {
        old.saturating_add(50).min(10000)
    } else {
        old.saturating_sub(1)
    }
}

// Sustained high crest factors identify complex audio even when its
// average power is steady. SSB uses the complex magnitude, NFM real audio.
const CREST_WINDOWS: u8 = 5;
pub(crate) fn crest_windows(old: u8, mode: Mode, peak_power: f32, mean: f32) -> u8 {
    let ratio = match mode {
        Mode::NFM => 5.,
        Mode::USB | Mode::LSB => 3.,
        _ => return 0,
    };
    if peak_power > ratio * mean {
        old.saturating_add(1).min(CREST_WINDOWS)
    } else {
        0
    }
}

#[derive(Default)]
pub(super) struct VoiceGain {
    samples: u16,
    energy: f32,
    peak_power: f32,
    consecutive: u8,
    low: f32,
    high: f32,
    hold: u16,
    blend: u16,
    anchor: f32,
    age: u32,
}
impl VoiceGain {
    pub fn level(
        &mut self,
        peak: f32,
        ordinary: f32,
        floor: f32,
        mode: Mode,
        decay_ms: f32,
    ) -> f32 {
        let power = peak * peak;
        self.energy += power;
        self.peak_power = self.peak_power.max(power);
        self.samples += 1;
        if self.samples == WINDOW {
            // Detect a 12 dB rise or fall against recent 10 ms windows.
            // Ignore fluctuations well below the maximum gain threshold.
            let power = (self.energy / f32::from(WINDOW)).max(floor * floor / 16.);
            self.consecutive = crest_windows(self.consecutive, mode, self.peak_power, power);
            self.peak_power = 0.;
            self.energy = 0.;
            self.samples = 0;
            if self.low == 0. {
                self.low = power;
                self.high = power;
            } else {
                let changed = voice_changed(power, self.low, self.high);
                self.hold = voice_hold(self.hold, changed || self.consecutive == CREST_WINDOWS);
                self.low = power.min(self.low * 1.14);
                self.high = power.max(self.high * 0.88);
            }
        }
        // A single spike should not set the listening level for a whole
        // phrase. Give the attack envelope 6 dB of headroom.
        let peak = peak.min(2. * ordinary);
        if peak >= 0.5 * self.anchor {
            self.age = 0;
        } else {
            self.age = self.age.saturating_add(1);
        }
        if self.hold == 0 || self.age > u32::from(HOLD) * u32::from(WINDOW) {
            self.anchor -= self.anchor / (48. * decay_ms).max(1.);
        }
        // Match the steady follower's 3% tolerance. A small overshoot
        // when the next syllable starts should not change the gain.
        if peak > self.anchor * 1.03 || self.hold == 0 {
            self.anchor = self.anchor.max(peak);
        }
        self.blend = voice_blend(self.blend, self.hold > 0);
        if self.blend == 0 {
            return ordinary;
        }
        // FM is normalized to rated deviation. Keep unity gain over
        // normal speech, with boost for quiet modulation and protection
        // for overdeviation. DSB and SSB have no nominal carrier amplitude.
        let target = if mode == Mode::NFM {
            (self.anchor * 1.3).min(0.65).max(0.6 * ordinary)
        } else {
            self.anchor * 0.85
        }
        .max(floor);
        if self.blend == 10000 {
            target
        } else {
            ordinary + (f32::from(self.blend) / 10000.) * (target - ordinary)
        }
    }
}

// AC coupling and de-emphasis for NFM at 48 kHz. Move the blocker
// corner down to 7.6 Hz to reduce phase error on low voice frequencies.
// A half-sample aperture correction avoids increasing the total delay.
#[derive(Default)]
pub(super) struct NarrowFm {
    dc: f64,
    pole: f64,
    last: f64,
    older: f64,
    us: u32,
    alpha: f64,
}
impl NarrowFm {
    pub fn step(&mut self, x: f32, us: u32) -> f32 {
        let x = f64::from(x);
        self.dc += (x - self.dc) * 0.001;
        let x = x - self.dc;
        if us != self.us {
            self.us = us;
            self.alpha = 1. - (-1. / (0.048 * f64::from(us))).exp();
            self.pole = x;
            self.last = x;
            self.older = x;
        }
        self.pole += (x - self.pole) * self.alpha;
        let y = self.last
            + (self.pole + self.older - self.last * 2.) * 0.175
            + (self.pole - self.older) * 0.25;
        self.older = self.last;
        self.last = self.pole;
        y as f32
    }
}

// Smooth over at most one eighth of a Morse dot, capped at 5 ms.
// The decoder can be off (0 WPM). Allow for fast keying in that case.
pub(crate) fn cw_span(wpm: u8) -> u16 {
    let speed = if wpm == 0 { 50 } else { wpm.clamp(5, 50) };
    (7200 / u16::from(speed)).min(240)
}

#[derive(Default)]
pub(super) struct CwAverage {
    previous: C,
    rotation: C,
    average: C,
}
impl CwAverage {
    // Average in the rotating complex baseband. The lag-one correlation
    // follows a detuned carrier without moving the user's listening pitch.
    pub fn push(&mut self, x: C, strength: u8, wpm: u8) -> C {
        let delay = cw_span(wpm) as f32;
        self.rotation += (x * self.previous.conj() - self.rotation) * (0.5 / delay);
        self.previous = x;
        let unit = self.rotation / self.rotation.norm().max(1e-16);
        let predicted = unit * self.average;
        self.average = predicted + (x - predicted) * (1. / delay);
        x + (self.average - x) * (strength.min(100) as f32 * 0.01)
    }
}

// Three state-variable sections form a sixth-order Butterworth low-pass.
// Integrator states avoid subtracting nearly equal coefficients at 50 Hz.
pub(super) struct MorseFilter {
    sections: [Section; 3],
}
struct Section {
    a: f32,
    b: f32,
    c: f32,
    high: C,
    low: C,
}
impl MorseFilter {
    pub fn new(bw: u32) -> Self {
        let g = (std::f32::consts::PI * bw as f32 / 96000.).tan();
        Self {
            sections: std::array::from_fn(|i| {
                let damping = 2. * (std::f32::consts::PI * (2 * i + 1) as f32 / 12.).cos();
                let a = 1. / (1. + g * (g + damping));
                Section {
                    a,
                    b: g * a,
                    c: g * g * a,
                    high: C::ZERO,
                    low: C::ZERO,
                }
            }),
        }
    }
    pub fn step(&mut self, mut x: C) -> C {
        for s in &mut self.sections {
            let d = x - s.low;
            let y = s.high * s.a + d * s.b;
            x = s.low + s.high * s.b + d * s.c;
            s.high = y * 2. - s.high;
            s.low = x * 2. - s.low;
        }
        x
    }
}

// Preserve headroom for wanted peaks. Asymptotic, odd and C1 at the knee.
pub(super) fn limit(x: f32) -> f32 {
    let r = x.abs() - 0.85;
    if r <= 0. {
        x
    } else {
        (0.85 + 0.15 * r / (0.15 + r)).copysign(x)
    }
}

#[derive(Default)]
pub(super) struct Deemphasis {
    pole: C,
    x1: C,
    x2: C,
    us: u32,
    alpha: f32,
}
impl Deemphasis {
    pub fn step(&mut self, x: C, us: u32) -> C {
        if us != self.us {
            self.us = us;
            self.alpha = 1. - (-1. / (0.048 * us.max(1) as f32)).exp();
            self.pole = x;
            self.x1 = x;
            self.x2 = x;
        }
        if us == 0 {
            return x;
        }
        self.pole += (x - self.pole) * self.alpha;
        // Matched exponential has excess HF gain relative to analog RC.
        // A symmetric three-tap aperture equalizer preserves relative phase.
        let y = self.x1 + (self.pole + self.x2 - self.x1 * 2.) * 0.05;
        self.x2 = self.x1;
        self.x1 = self.pole;
        y
    }
}

// Scale the stereo pilot time constant from 1 to 1.5 as Auto increases.
// In units of 1/130 the endpoint is exact for each integer percentage.
pub(crate) fn pilot_scale(reduction: u8) -> u16 {
    130 + u16::from(reduction.min(65))
}

#[derive(Default)]
pub(super) struct Stereo {
    phase: f64,
    fast: C,
    slow: C,
    last: C,
    noise: f32,
    blend: f32,
    gain: f32,
}
impl Stereo {
    pub fn step(&mut self, audio: f32, rate: f32, reduction: u8) -> C {
        let r = C::from_polar(1., self.phase as f32);
        self.phase += std::f64::consts::TAU * 19000. / rate as f64;
        if self.phase >= std::f64::consts::TAU {
            self.phase -= std::f64::consts::TAU;
        }
        if self.gain == 0. {
            // The FM discriminator averages over one sample. The difference
            // sidebands have an extra sinc loss relative to the sum channel.
            let x = std::f32::consts::PI * 38000. / rate;
            self.gain = x / x.sin();
        }
        // Narrow the pilot filter from 60 to 40 Hz in noisy reception.
        let narrow = f32::from(pilot_scale(reduction)) / 130.;
        let alpha = TAU * 60. / (rate * narrow);
        self.fast += (r.conj() * audio - self.fast) * alpha;
        self.slow += (self.fast - self.slow) * alpha;
        self.last += (self.slow - self.last) * alpha;
        // Extrapolate two filter delays. Zero first-order phase lag for a
        // slightly offset pilot, while rejecting leakage from mono audio.
        let pilot = self.slow * 3. - self.last * 2.;
        let power = pilot.norm_sqr();
        // The difference of the smoothed estimates rejects a stationary
        // pilot. Blend down when nearby noise rises even at fixed injection.
        self.noise += ((self.slow - self.last).norm_sqr() - self.noise) * (12. / rate);
        let lock = ((power - 0.0001) * 1500.).clamp(0., 1.);
        // A fixed pilot offset produces a phase lag proportional to the
        // time constant. Scale its power allowance by the square.
        let quality = power
            / (power + 4000. * (self.noise - power * (0.0015 * narrow * narrow)).max(0.) + 1e-12);
        let target = lock * quality;
        self.blend +=
            (target - self.blend) * ((if target < self.blend { 50. } else { 12. }) / rate);
        let p = pilot * r;
        let carrier = -2. * p.re * p.im / power.max(1e-8);
        C::new(audio, audio * carrier * (2. * self.gain * self.blend))
    }
}

// Phase-locked carrier tracking for full-carrier AM. Fade to
// envelope detection during acquisition, a carrier null or loss of lock.
#[derive(Default)]
pub(super) struct SyncAm {
    quadrature: f32,
    previous: f32,
    corr: f32,
    derivative_power: f32,
    phase: f32,
    step: f32,
    mean: C,
    power: f32,
    blend: f32,
}
impl SyncAm {
    // Full-carrier AM speech is in phase. A single unwanted side tone
    // also appears in quadrature. Cancel only a sustained correlation
    // with the quadrature derivative. No extra delay line or lookahead.
    pub fn voice(&mut self, x: C, rate: f32) -> f32 {
        let detected = self.step(x, rate);
        let delta = self.quadrature - self.previous;
        self.previous = self.quadrature;
        let ac = detected - self.mean.re;
        let factor = 1. / 1024.;
        self.corr += factor * (ac * delta - self.corr);
        self.derivative_power += factor * (delta * delta - self.derivative_power);
        let coeff =
            (self.corr / (self.derivative_power + self.power * 0.00001 + 1e-15)).clamp(-3., 3.);
        detected - self.blend * self.blend * delta * coeff
    }
    pub fn step(&mut self, x: C, rate: f32) -> f32 {
        let env = x.norm();
        let base = x * C::from_polar(1., -self.phase);
        self.quadrature = base.im - self.mean.im;
        let error = base.arg();
        let a = TAU * 75. / rate;
        self.power += (x.norm_sqr() - self.power) * a;
        self.mean += (base - self.mean) * a;
        if env * env > 0.06 * self.power && env > 1e-7 {
            self.step = (self.step + 0.5 * a * a * error).clamp(-0.35, 0.35);
            self.phase += a * error;
        }
        self.phase = (self.phase + self.step) % TAU;
        let locked = self.mean.re > 0.
            && self.mean.norm_sqr() > self.power * 0.5
            && self.mean.im.abs() < self.mean.re * 0.3
            && env * env > 0.01 * self.power;
        self.blend += (u8::from(locked) as f32 - self.blend) * if locked { 0.002 } else { 0.02 };
        env + (base.re - env) * self.blend
    }
}

// Keep 8 ms of ungated audio only while a power gate is selected.
// Delay closing by the same interval to preserve the end of a transmission.
pub(crate) const LOOKBACK: usize = 384;
#[derive(Default)]
pub(super) struct Gate {
    history: Vec<C>,
    pos: usize,
    hold: usize,
}
impl Gate {
    pub fn speech_hold(&mut self) {
        self.hold = LOOKBACK + 5760;
    }
    pub fn history_empty(&self) -> bool {
        self.history.is_empty()
    }
    pub fn step(&mut self, x: C, above: bool) -> (C, bool) {
        if self.history.is_empty() {
            self.history.resize(LOOKBACK, C::ZERO);
        }
        let prev = std::mem::replace(&mut self.history[self.pos], x);
        self.pos = (self.pos + 1) % LOOKBACK;
        self.hold = gate_hold(self.hold, above);
        (prev, self.hold != 0)
    }
}
pub(crate) fn gate_hold(hold: usize, above: bool) -> usize {
    if above {
        LOOKBACK + 1
    } else {
        hold.saturating_sub(1)
    }
}

/// Neighboring interpolation phases always include a bank for the endpoint.
#[inline]
pub(crate) fn phase_index(clock: u64, output: u64, phases: usize) -> (usize, u64) {
    let phase = clock * phases as u64;
    ((phase / output) as usize, phase % output)
}

pub(crate) fn correction_limit(rate: u32, width: u32, offset: i32) -> u32 {
    let room = rate.saturating_sub(width) / 2;
    (width.saturating_mul(3) / 10)
        .min(18000)
        .min(room.saturating_sub(offset.unsigned_abs()))
}

// Allow at least two 16,384-sample USB transfers on a desktop RTL
// receiver and keep headroom for a late transfer. At high rates reserve
// 60 ms to cover a delayed delivery and a mixer callback.
#[cfg(any(feature = "audio", test))]
pub(crate) fn rtl_reserve(rate: usize, iq_rate: u32) -> usize {
    let burst = (16_384_u64 * rate as u64 / u64::from(iq_rate.max(1))) as usize;
    (burst.saturating_mul(2)).clamp(rate.saturating_mul(3) / 50, rate / 8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sustained_crests_hold_gain_but_a_single_peak_and_steady_tones_do_not() {
        for mode in [Mode::NFM, Mode::USB, Mode::LSB, Mode::DSB] {
            let mut gain = VoiceGain::default();
            let mut window = |high_crest: bool| {
                for i in 0..WINDOW {
                    let x = if high_crest && i == 0 { 0.8 } else { 0.2 };
                    gain.level(x, 0.5, 0.04, mode, 200.);
                }
                (gain.consecutive, gain.hold)
            };
            assert_eq!(window(false), (0, 0));
            assert_eq!(window(true).1, 0);
            assert_eq!(window(false), (0, 0));
            for _ in 1..CREST_WINDOWS {
                assert_eq!(window(true).1, 0);
            }
            if mode == Mode::DSB {
                assert_eq!(window(true), (0, 0));
            } else {
                assert_eq!(window(true), (CREST_WINDOWS, HOLD));
                assert_eq!(window(false), (0, HOLD - 1));
            }
        }
    }

    #[test]
    fn sideband_trim_leaves_modulation_alone_and_never_exceeds_half_a_percent() {
        for peak in [0., 0.1, 1., 1.1, 5.] {
            assert_eq!(sideband_level(1., peak, 0.6, 0.1), 1.);
            for power in [0., 0.65, 0.73, 0.8, 1.] {
                let adjusted = sideband_level(1., peak, power, 0.1);
                assert!((0.995..=1.005).contains(&adjusted));
            }
        }
        assert_eq!(sideband_level(1., 0., 1., 1.), 1.);
        assert_eq!(sideband_level(1., 3., 1., 0.1), 1.005);
    }

    #[test]
    fn voice_gain_holds_for_a_pause_then_recovers_for_a_weaker_sender() {
        for mode in [Mode::NFM, Mode::DSB, Mode::USB, Mode::LSB] {
            let fm = mode == Mode::NFM;
            let floor = if fm { 0.04 } else { 0.0065 };
            let loud = if fm { 0.8 } else { 0.08 };
            let weak = loud / 8.;
            let mut gain = VoiceGain::default();
            let mut drive = |level: f32, samples: usize| {
                let mut result = 0.;
                for _ in 0..samples {
                    result = gain.level(level, level.max(floor), floor, mode, 200.);
                }
                result
            };
            drive(0., 4800);
            let strong = drive(loud, 4800);
            let pause = drive(0., 24000);
            assert!(pause >= 0.99 * strong, "{fm} {pause} {strong}");
            let quiet = drive(weak, 144000);
            assert_eq!(quiet, weak);
            let recovered = drive(loud, 4800);
            assert_eq!(recovered, strong);
        }
    }

    #[test]
    fn isolated_impulse_cannot_set_the_phrase_level() {
        let mut gain = VoiceGain::default();
        for _ in 0..4800 {
            gain.level(0.05, 0.05, 0.0065, Mode::DSB, 200.);
        }
        gain.level(1., 0.09, 0.0065, Mode::DSB, 200.);
        assert!(gain.anchor <= 0.18);
    }

    #[test]
    fn narrow_deemphasis_keeps_voice_levels_and_rejects_dc() {
        for us in [50, 75] {
            for hz in [350., 1000., 2200., 3400.] {
                let mut filter = NarrowFm::default();
                let w = std::f64::consts::TAU * hz / 48000.;
                let mut sum = 0.;
                let mut bias = 0.;
                for n in 0..24000 {
                    let y = f64::from(filter.step((0.4 + (w * f64::from(n)).sin()) as f32, us));
                    if n >= 14400 {
                        sum += y * y;
                        bias += y;
                    }
                }
                let gain = (sum / 4800.).sqrt();
                let expected = (1. + (w * 0.048 * f64::from(us)).powi(2)).sqrt().recip();
                assert!(
                    (gain / expected - 1.).abs() < 0.003,
                    "{us} {hz} {gain} {expected}"
                );
                assert!(bias.abs() / 9600. < 1e-6);
            }
        }
    }

    #[test]
    fn small_gain_ripple_is_ignored_but_level_steps_and_floor_are_respected() {
        let mut applied = 0.5;
        for envelope in [0.501, 0.49, 0.51, 0.5] {
            applied = stable_level(applied, envelope, 0.04);
            assert_eq!(applied, 0.5);
        }
        for envelope in [1., 0.5, 0.01, 0., 0.25] {
            applied = stable_level(applied, envelope, 0.04);
            let target = envelope.max(0.04);
            assert!(applied >= 0.04 && (applied / target - 1.).abs() <= 0.03001);
            assert_eq!(stable_level(applied, envelope, 0.04), applied);
        }
    }

    #[test]
    fn limiter_is_transparent_below_knee_and_bounded_above() {
        let mut last = 0.;
        for i in 0..20000 {
            let x = i as f32 * 0.001;
            let y = limit(x);
            if x <= 0.85 {
                assert_eq!(x, y);
            }
            assert_eq!(limit(-x), -y);
            assert!((last..=1.).contains(&y));
            last = y;
        }
    }
    #[test]
    fn noisy_stereo_holds_lock_with_a_small_pilot_offset() {
        for offset in [-2., 0., 2.] {
            let mut stereo = Stereo::default();
            for i in 0..240000 {
                let t = std::f64::consts::TAU * i as f64 / 240000.;
                let x = 0.09 * (t * (19000. + offset)).sin() + 0.01 * (t * 19120.).sin();
                let value = stereo.step(x as f32, 240000., 65);
                assert!(value.is_finite());
            }
            assert!(stereo.blend > 0.94, "{offset} {}", stereo.blend);
        }
    }

    #[test]
    fn pilot_noise_reduces_stereo_width_and_clean_pilot_recovers() {
        for reduction in [0, 35, 65] {
            let mut s = Stereo::default();
            for noise in [0., 0.04, 0.] {
                for i in 0..240000 {
                    let t = std::f64::consts::TAU * i as f64 / 240000.;
                    let x = 0.09 * (t * 19000.).sin() + noise * (t * 19070.).sin();
                    s.step(x as f32, 240000., reduction);
                }
                if noise == 0. {
                    assert!(s.blend > 0.99, "{}", s.blend);
                } else {
                    assert!(s.blend < 0.6, "{}", s.blend);
                }
            }
        }
    }
}

#[test]
fn speech_filter_rejects_a_side_tone_and_preserves_modulation() {
    let mut sync = SyncAm::default();
    let mut speech = SyncAm::default();
    let mut sums = [[0f64; 3]; 2];
    for n in 0..48000 {
        let x = n as f32 * TAU / 48000.;
        let wanted = (x * 1000.).sin();
        let high = (x * 3200.).sin();
        let iq = C::new(1. + 0.25 * wanted + 0.10 * high, 0.) + C::from_polar(0.12, x * 2500.);
        for (row, v) in sums
            .iter_mut()
            .zip([sync.step(iq, 48000.), speech.voice(iq, 48000.)])
        {
            if n >= 24000 {
                for (sum, reference) in row.iter_mut().zip([wanted, high, (x * 2500.).cos()]) {
                    *sum += f64::from(v * reference);
                }
            }
        }
    }
    for k in [0, 1] {
        assert!((sums[1][k] / sums[0][k] - 1.).abs() < 0.02, "{sums:?}");
    }
    assert!(sums[1][2].abs() < sums[0][2].abs() * 0.4, "{sums:?}");
}

#[test]
fn am_speech_keeps_the_existing_lookback_and_only_extends_the_tail() {
    let mut gate = Gate::default();
    assert_eq!(gate.step(C::ONE, false).0, C::ZERO);
    for _ in 1..LOOKBACK {
        gate.step(C::ZERO, false);
    }
    assert_eq!(gate.step(C::ZERO, true), (C::ONE, true));
    gate.speech_hold();
    for _ in 1..LOOKBACK + 5760 {
        assert!(gate.step(C::ZERO, false).1);
    }
    assert!(!gate.step(C::ZERO, false).1);
}
