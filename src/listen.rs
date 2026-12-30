//! Per-channel tracking and audio enhancement. No state shared across retunes.
use crate::dsp::Frame;
use rustfft::num_complex::Complex32 as C;
use std::f32::consts::TAU;

#[derive(Default)]
pub(crate) struct Tracker {
    previous: C,
    residual: C,
    power: f32,
    deviation: f64,
    n: u32,
    pub hz: f32,
}
impl Tracker {
    // Estimate residual rotation after filtering. Apply corrections at
    // the upstream mixer, preserving phase, once per observation window.
    pub fn observe(&mut self, x: C, rate: u32, bw: u32, room: f32, fm_hz: Option<f32>) -> bool {
        self.residual += x * self.previous.conj();
        self.previous = x;
        self.power += x.norm_sqr();
        self.n += 1;
        if let Some(f) = fm_hz {
            self.deviation += f as f64;
        }
        if self.n < rate / if fm_hz.is_some() { 5 } else { 20 } {
            return false;
        }
        let corr = self.residual.norm() / self.power.max(1e-15);
        // FM carries programme information in the phase. Averaging phasors
        // biases the estimate toward loud excursions and multipath fades.
        let error = if fm_hz.is_some() {
            (self.deviation / self.n as f64) as f32
        } else {
            self.residual.arg() * rate as f32 / TAU
        };
        self.deviation = 0.;
        let strong = self.power > self.n as f32 * 1e-12;
        self.residual = C::ZERO;
        self.power = 0.;
        self.n = 0;
        let width = std::f32::consts::PI * bw as f32 / rate as f32;
        let background = width.sin() / width.max(1e-6);
        // At high broadcast modulation the one-sample correlation drops
        // even on a clean signal. Keep a margin over band-limited noise.
        let margin = if fm_hz.is_some() && rate >= 240000 {
            0.16
        } else {
            0.45
        };
        // Reject uncorrelated samples, filtered noise and carriers outside
        // the acquisition range instead of walking to the edge of a channel.
        if !strong
            || corr < margin + (1. - margin) * background.max(0.)
            || (self.hz + error).abs() > room + 1.
        {
            return false;
        }
        if error.abs() < (bw as f32 * 0.0003).max(0.5) {
            return false;
        }
        self.hz = (self.hz + error * 0.35).clamp(-room, room);
        true
    }
}

#[derive(Default)]
pub(crate) struct Listen {
    decoder: Morse,
    spectral: Option<Box<crate::spectral::Enhancer>>,
    fast: Option<Box<crate::dsp::adaptive::Adaptive>>,
    broadcast: Option<Box<crate::dsp::broadcast::Broadcast>>,
}
impl Listen {
    pub fn process(&mut self, out: &mut [Frame], v: &crate::dsp::Vfo, strength: u8) {
        use crate::dsp::Mode;
        let voice_top = match v.mode {
            Mode::RAW => return,
            Mode::CW => {
                if v.morse_wpm != 0 {
                    for f in out {
                        self.decoder
                            .sample((f[0] + f[1]) * 0.5, v.pitch, v.morse_wpm.clamp(5, 50));
                    }
                }
                return;
            }
            Mode::WFM => None,
            Mode::DSB => Some(crate::spectral::dsb_top(v.bandwidth)),
            _ => Some(crate::spectral::VOICE_TOP),
        };
        let notch = v.auto_notch && voice_top.is_some();
        if v.auto_nr && !notch && matches!(v.mode, Mode::WFM | Mode::DSB | Mode::NFM) {
            if !out.is_empty() {
                self.fast
                    .get_or_insert_with(|| {
                        Box::new(crate::dsp::adaptive::Adaptive::new(v.mode == Mode::WFM))
                    })
                    .process(out, strength, voice_top);
            }
            return;
        }
        if v.auto_nr || strength != 0 || notch {
            let e = self
                .spectral
                .get_or_insert_with(|| Box::new(crate::spectral::Enhancer::new(v.auto_nr)));
            e.process(out, strength, notch, voice_top, v.mode == Mode::WFM);
        }
        if v.mode == Mode::WFM && !out.is_empty() {
            self.broadcast
                .get_or_insert_with(Default::default)
                .process(out);
        }
    }
    pub fn text(&self) -> &str {
        &self.decoder.text
    }
}
pub(crate) const CODES: &str = " ETIANMSURWDKGOHVF?L?PJBXCYZQ??54?3???2???????16???????7???8?90";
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
fn tone_lock_and_morse() {
    let mut t = Tracker::default();
    for i in 0..144000 {
        t.observe(
            C::from_polar(1., TAU * (500. - t.hz) * (i % 2400) as f32 / 48000.),
            48000,
            12000,
            6000.,
            None,
        );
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
}
