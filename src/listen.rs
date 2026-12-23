//! Per-channel tracking and audio enhancement. No state shared across retunes.
use crate::dsp::Frame;
use rustfft::num_complex::Complex32 as C;
use std::f32::consts::TAU;

#[derive(Default)]
pub(crate) struct Tracker {
    previous: C,
    residual: C,
    power: f32,
    n: u32,
    pub hz: f32,
    phase: f32,
    rot: C,
}
impl Tracker {
    pub fn apply(&mut self, x: C, rate: u32, bw: u32) -> C {
        if self.rot == C::ZERO {
            self.rot = C::ONE;
        }
        let z = x * self.rot;
        self.phase = (self.phase - self.hz * TAU / rate as f32) % TAU;
        self.rot = C::from_polar(1., self.phase);
        self.residual += z * self.previous.conj();
        self.previous = z;
        self.power += z.norm_sqr();
        self.n += 1;
        if self.n >= rate / 10 {
            if self.power > 1e-7 && self.residual.norm() > 0.45 * self.power {
                let error = self.residual.arg() * rate as f32 / TAU;
                let bound = (bw as f32 * 0.3).min(18000.);
                self.hz = (self.hz + error * 0.24).clamp(-bound, bound);
            }
            self.residual = C::ZERO;
            self.power = 0.;
            self.n = 0;
        }
        z
    }
}

// Normalized least-mean-squares predictor. A short delay decorrelates broadband noise.
#[derive(Default)]
struct Predictor {
    history: [f32; 32],
    weights: [f32; 24],
    pos: usize,
}
impl Predictor {
    fn sample(&mut self, x: f32, blend: f32) -> f32 {
        self.history[self.pos] = x;
        let mut y = 0.;
        let mut energy = 0.00001;
        for (i, w) in self.weights.iter().enumerate() {
            let a = self.history[(self.pos + 32 - 5 - i) % 32];
            energy += a * a;
            y += a * w;
        }
        let step = 0.12 * (x - y) / energy;
        for (i, w) in self.weights.iter_mut().enumerate() {
            *w = (*w * 0.99999 + step * self.history[(self.pos + 32 - 5 - i) % 32]).clamp(-2., 2.);
        }
        self.pos = (self.pos + 1) % 32;
        (x + (y - x) * blend).clamp(-1., 1.)
    }
}
#[derive(Default)]
pub(crate) struct Listen {
    filters: [Predictor; 2],
    decoder: Morse,
}
impl Listen {
    pub fn process(&mut self, out: &mut [Frame], strength: u8, cw: u8, pitch: u32) {
        for f in out {
            if cw != 0 {
                self.decoder
                    .sample((f[0] + f[1]) * 0.5, pitch, cw.clamp(5, 50));
            }
            if strength > 0 {
                for (x, p) in f.iter_mut().zip(&mut self.filters) {
                    *x = p.sample(*x, strength.min(100) as f32 * 0.01);
                }
            }
        }
    }
    pub fn text(&self) -> &str {
        &self.decoder.text
    }
}
const CODES: &str = " ETIANMSURWDKGOHVF?L?PJBXCYZQ??54?3???2???????16???????7???8?90";
#[derive(Default)]
struct Morse {
    phase: f32,
    sum: C,
    energy: f32,
    count: u32,
    on: bool,
    run: u32,
    code: usize,
    text: String,
}
pub(crate) fn symbol(code: usize, dash: bool) -> usize {
    (code * 2 + 1 + usize::from(dash)).min(63)
}
impl Morse {
    fn sample(&mut self, x: f32, pitch: u32, wpm: u8) {
        self.phase = (self.phase + TAU * pitch as f32 / 48000.) % TAU;
        self.sum += x * C::from_polar(1., self.phase);
        self.energy += x * x;
        self.count += 1;
        if self.count == 480 {
            let tone = self.energy > 1e-6
                && self.sum.norm_sqr() > self.energy * 480. * if self.on { 0.10 } else { 0.18 };
            self.tick(tone, (120 + wpm as u32 / 2) / wpm as u32);
            self.sum = C::ZERO;
            self.energy = 0.;
            self.count = 0;
        }
    }
    fn tick(&mut self, tone: bool, dot: u32) {
        if self.on != tone {
            if self.on && self.run * 2 >= dot {
                self.code = symbol(self.code, self.run >= 2 * dot);
            }
            self.on = tone;
            self.run = 0;
        }
        self.run = (self.run + 1).min(10000);
        if !tone && self.run >= 2 * dot && self.code > 0 {
            self.text
                .push(CODES.as_bytes().get(self.code).copied().unwrap_or(b'?') as char);
            self.code = 0;
        }
        if !tone && self.run >= 5 * dot && !self.text.is_empty() && !self.text.ends_with(' ') {
            self.text.push(' ');
        }
        if self.text.len() > 256 {
            self.text.drain(..64);
        }
    }
}
#[test]
fn tone_lock_morse_and_adaptation() {
    let mut t = Tracker::default();
    for i in 0..144000 {
        t.apply(C::from_polar(1., TAU * i as f32 / 96.), 48000, 12000);
    }
    assert!((t.hz - 500.).abs() < 4.);
    let mut m = Morse::default();
    for ch in ["...", "---", "..."] {
        for code in ch.chars() {
            for i in 0..(if code == '.' { 2880 } else { 8640 }) {
                m.sample((i as f32 * TAU * 700. / 48000.).sin(), 700, 20);
            }
            for _ in 0..2880 {
                m.sample(0., 700, 20);
            }
        }
        for _ in 0..5760 {
            m.sample(0., 700, 20);
        }
    }
    assert_eq!(m.text, "SOS");
    let mut p = Predictor::default();
    let mut err = 0.;
    let mut seed = 1u32;
    for i in 0..48000 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let a = 0.4 * (i as f32 * 0.12).sin();
        let x = a + (seed as i32 as f32) * 1e-10;
        err += (p.sample(x, 0.8) - a).powi(2) - (x - a).powi(2);
    }
    assert!(err < -100.);
}
