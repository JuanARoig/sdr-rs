//! Optional causal RF filters. Neither path queues an output frame.
use super::C;

/// A complex notch rejects one side of the channel only. Estimate a dominant
/// carrier from normalized lag-one correlation, over several complete cycles.
/// The mixer has already put the wanted channel center at zero.
pub(super) struct Adjacent {
    previous: C,
    difference: C,
    refined: C,
    correlation: C,
    power: f32,
    count: u32,
    block: u32,
    edge: f32,
    radius: f32,
    pole: C,
    scale: C,
    state: C,
    candidate: f32,
    active: bool,
}
impl Adjacent {
    pub(super) fn new(rate: u32, bandwidth: u32) -> Self {
        let width = bandwidth as f32 / rate as f32;
        Self {
            previous: C::ZERO,
            difference: C::ZERO,
            refined: C::ZERO,
            correlation: C::ZERO,
            power: 0.,
            count: 0,
            block: (rate / 100).max(128),
            edge: width * 0.62,
            radius: 1. - (width * 0.15).clamp(0.0005, 0.04),
            pole: C::ZERO,
            scale: C::ONE,
            state: C::ZERO,
            candidate: 0.,
            active: false,
        }
    }
    pub(super) fn step(&mut self, x: C) -> C {
        self.power += x.norm_sqr();
        self.correlation += x * self.previous.conj();
        // First differences reject the desired center carrier from the phase
        // estimate. Retain the original power for the dominance check.
        let diff = x - self.previous;
        self.refined += diff * self.difference.conj();
        self.difference = diff;
        self.previous = x;
        self.count += 1;
        if self.count == self.block {
            let f = self.refined.arg() / std::f32::consts::TAU;
            let dominant = self.power > 1e-8
                && self.correlation.norm() > self.power * 0.97
                && self.correlation.arg().abs() > self.edge * std::f32::consts::TAU
                && f.abs() > self.edge
                && f.abs() < 0.45;
            let stable = dominant && (f - self.candidate).abs() < (1. - self.radius) * 0.1;
            self.candidate = if dominant { f } else { 0. };
            if stable {
                let zero = C::from_polar(1., f * std::f32::consts::TAU);
                self.pole = zero * self.radius;
                self.scale = (C::ONE - self.pole) / (C::ONE - zero);
            } else {
                self.state = C::ZERO;
            }
            self.active = stable;
            self.count = 0;
            self.refined = C::ZERO;
            self.correlation = C::ZERO;
            self.power = 0.;
        }
        if !self.active {
            return x;
        }
        let y = x + self.state;
        self.state = self.pole * y - self.pole / self.radius * x;
        self.scale * y
    }
}

/// Short-delay FM multipath equalizer. The direct path is fixed at unity.
/// A normalized constant-modulus update learns only delayed reflections.
/// Bound the total correction so a fade cannot invert the direct path.
#[derive(Default)]
pub(super) struct Echo {
    past: [C; 4],
    weights: [C; 4],
    level: f32,
    warm: u32,
}
impl Echo {
    pub(super) fn step(&mut self, x: C) -> C {
        self.level += (x.norm_sqr() - self.level) * 0.002;
        let y = self
            .weights
            .iter()
            .zip(self.past)
            .fold(x, |y, (w, z)| y + w * z);
        self.warm = self.warm.saturating_add(1);
        if self.warm >= 2048 && self.level > 1e-9 {
            let error = (1. - y.norm_sqr() / self.level).clamp(-1., 1.);
            let delta = y * (0.0006 * error / self.level);
            let mut power = 0.;
            for (w, z) in self.weights.iter_mut().zip(self.past) {
                *w = *w * 0.999999 + delta * z.conj();
                power += w.norm_sqr();
            }
            if power > 0.09 {
                for w in &mut self.weights {
                    *w *= 0.3 / power.sqrt();
                }
            }
        }
        self.past.rotate_right(1);
        self.past[0] = x;
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adjacent_keeps_center_and_rejects_either_side() {
        for sign in [-1., 1.] {
            let mut f = Adjacent::new(96_000, 12_000);
            let mut error = 0.;
            for i in 0..9600 {
                let wanted = C::new(0.1, 0.);
                let y = f.step(
                    wanted + C::from_polar(1., sign * std::f32::consts::TAU * (i % 8) as f32 / 8.),
                );
                if i >= 9000 {
                    error += (y - wanted).norm_sqr();
                }
            }
            assert!(error / 600. < 1e-5, "{error}");
            for _ in 0..3000 {
                f.step(C::ONE);
            }
            assert_eq!(f.step(C::ONE), C::ONE);
        }
    }
    #[test]
    fn equalizer_reduces_fm_envelope_ripple_without_lookahead() {
        let mut filter = Echo::default();
        let mut last = C::ZERO;
        let mut phase: f32 = 0.;
        let (mut before, mut after) = (0., 0.);
        let (mut raw_error, mut fixed_error) = (0., 0.);
        let (mut x0, mut y0, mut z0) = (C::ZERO, C::ZERO, C::ZERO);
        for i in 0..100_000 {
            phase += 1.6 * (i as f32 * 0.21).sin();
            let z = C::from_polar(1., phase);
            let x = z + last * C::new(0., 0.21);
            last = z;
            let y = filter.step(x);
            if i == 0 {
                assert_eq!(x, y)
            }
            if i >= 90000 {
                let reference = (z * z0.conj()).arg();
                raw_error += ((x * x0.conj()).arg() - reference).powi(2);
                fixed_error += ((y * y0.conj()).arg() - reference).powi(2);
                before += (1. - x.norm()).powi(2);
                after += (1. - y.norm()).powi(2);
            }
            (x0, y0, z0) = (x, y, z);
        }
        assert!(fixed_error < raw_error, "{raw_error} vs {fixed_error}");
        assert!(after < before * 0.5, "{before} vs {after}");
    }
}
