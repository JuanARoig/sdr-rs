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

// The envelope keeps following the configured attack and release.
// Move the applied level only as far as needed to stay within 3%
// of that envelope. Small cyclic changes no longer modulate the audio.
pub(crate) fn stable_level(previous: f32, envelope: f32, floor: f32) -> f32 {
    let target = envelope.max(floor);
    previous.clamp((target * 0.97).max(floor), target * 1.03)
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
    phase: f32,
    step: f32,
    mean: C,
    power: f32,
    blend: f32,
}
impl SyncAm {
    pub fn step(&mut self, x: C, rate: f32) -> f32 {
        let env = x.norm();
        let base = x * C::from_polar(1., -self.phase);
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

#[cfg(test)]
mod tests {
    use super::*;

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
