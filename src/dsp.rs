//! Streaming receiver. A VFO retains its filter, oscillator and clock state across input blocks.
pub(crate) mod adaptive;
pub(crate) mod broadcast;
mod interference;
pub(crate) mod quality;
use crate::filters::{Blanker, Ctcss, FmFilter};
use rustfft::{Fft, FftPlanner, num_complex::Complex32 as C};
use serde::{Deserialize, Serialize};
use std::{
    f32::consts::{PI, TAU},
    sync::Arc,
};

pub const AUDIO_RATE: u32 = 48_000;
pub type Frame = [f32; 2];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, clap::ValueEnum)]
#[allow(clippy::upper_case_acronyms)]
pub enum Mode {
    NFM,
    WFM,
    AM,
    USB,
    LSB,
    DSB,
    CW,
    RAW,
}

impl Mode {
    pub const ALL: [Self; 8] = [
        Self::NFM,
        Self::WFM,
        Self::AM,
        Self::USB,
        Self::LSB,
        Self::DSB,
        Self::CW,
        Self::RAW,
    ];
    pub fn bandwidth(self) -> u32 {
        match self {
            Self::NFM => 12500,
            Self::WFM => 180000,
            Self::AM => 10000,
            Self::USB | Self::LSB => 2700,
            Self::DSB => 5400,
            Self::CW => 500,
            Self::RAW => 40000,
        }
    }
    pub fn max_bandwidth(self) -> u32 {
        match self {
            Self::WFM => 250_000,
            Self::NFM => 50_000,
            Self::RAW => 192_000,
            _ => 46_000,
        }
    }
    pub fn min_bandwidth(self) -> u32 {
        if self == Self::CW { 50 } else { 100 }
    }
    fn sideband(self) -> bool {
        matches!(self, Self::USB | Self::LSB)
    }
    fn voice_gain(self) -> bool {
        self.sideband() || matches!(self, Self::NFM | Self::DSB)
    }
    pub fn shift(self, bw: u32) -> f32 {
        match self {
            Self::USB => bw as f32 * 0.5 + 150.,
            Self::LSB => -(bw as f32 * 0.5 + 150.),
            _ => 0.,
        }
    }
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum Route {
    #[default]
    Stereo,
    Left,
    Right,
    Silent,
}
impl Route {
    pub fn apply(self, [l, r]: Frame) -> Frame {
        match self {
            Self::Stereo => [l, r],
            Self::Left => [(l + r) * 0.5, 0.],
            Self::Right => [0., (l + r) * 0.5],
            Self::Silent => [0., 0.],
        }
    }
}
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Vfo {
    /// Retain the manual percentage when automatic reduction is selected.
    pub adaptive: u8,
    /// Older saved channels retain their manual setting, including Off.
    #[serde(default)]
    pub auto_nr: bool,
    pub afc: bool,
    pub morse_wpm: u8,
    pub disabled: bool,
    pub name: String,
    /// Decoder and I/Q-only receivers stay out of the mixed audio bus.
    #[serde(default)]
    pub auxiliary: bool,
    /// Match SDR++ FM discriminator scaling as the passband changes.
    pub fm_follow_bandwidth: bool,
    /// Match the internal I/Q monitor bandwidth to the stereo audio clock.
    pub raw_rate_lock: bool,
    #[serde(default)]
    pub modes: std::collections::BTreeMap<String, ModeSettings>,
    pub offset: i32,
    pub mode: Mode,
    pub bandwidth: u32,
    pub auto_squelch: bool,
    #[serde(default)]
    pub hysteresis: bool,
    #[serde(default)]
    pub soft_gate: bool,
    pub squelch: f32,
    pub volume: f32,
    pub muted: bool,
    pub stereo: bool,
    pub deemphasis: u32,
    pub pitch: u32,
    pub agc: bool,
    /// Impulse threshold above running mean power, in dB. Zero bypasses it.
    pub blanker_db: u8,
    pub fm_nr: u8,
    pub nr_preset: crate::filters::NrPreset,
    pub attack_ms: f32,
    pub decay_ms: f32,
    pub carrier_agc: bool,
    #[serde(default)]
    pub sync_am: bool,
    #[serde(default)]
    pub air_voice: bool,
    #[serde(default)]
    pub auto_notch: bool,
    #[serde(default)]
    pub adjacent: bool,
    #[serde(default)]
    pub multipath: bool,
    pub decode_rds: bool,
    pub incremental_rds: bool,
    pub high_pass: u32,
    pub low_pass: u32,
    /// Zero inherits the global dial step.
    pub snap_hz: u32,
    pub rds_region: crate::rds::Region,
    /// None disables, zero monitors, positive selects a tone in 0.1 Hz.
    pub ctcss: Option<u16>,
    #[serde(default)]
    pub dcs: Option<i16>,
    pub route: Route,
    pub output: String,
    #[serde(default)]
    pub port_device: Option<i32>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModeSettings {
    pub bandwidth: u32,
    pub squelch: f32,
    pub stereo: bool,
    pub deemphasis: u32,
    pub pitch: u32,
    pub agc: bool,
    pub blanker_db: u8,
    pub fm_nr: u8,
    pub nr_preset: crate::filters::NrPreset,
    pub attack_ms: f32,
    pub decay_ms: f32,
    pub carrier_agc: bool,
    #[serde(default)]
    pub sync_am: bool,
    #[serde(default)]
    pub auto_notch: bool,
    #[serde(default)]
    pub adjacent: bool,
    #[serde(default)]
    pub multipath: bool,
    pub decode_rds: bool,
    pub incremental_rds: bool,
    pub high_pass: u32,
    pub low_pass: u32,
    pub snap_hz: u32,
    pub rds_region: crate::rds::Region,
    pub ctcss: Option<u16>,
    #[serde(default)]
    pub dcs: Option<i16>,
}
impl ModeSettings {
    pub fn capture(v: &Vfo) -> Self {
        Self {
            bandwidth: v.bandwidth,
            squelch: v.squelch,
            stereo: v.stereo,
            deemphasis: v.deemphasis,
            pitch: v.pitch,
            agc: v.agc,
            blanker_db: v.blanker_db,
            fm_nr: v.fm_nr,
            nr_preset: v.nr_preset,
            attack_ms: v.attack_ms,
            decay_ms: v.decay_ms,
            carrier_agc: v.carrier_agc,
            sync_am: v.sync_am,
            auto_notch: v.auto_notch,
            adjacent: v.adjacent,
            multipath: v.multipath,
            decode_rds: v.decode_rds,
            incremental_rds: v.incremental_rds,
            high_pass: v.high_pass,
            low_pass: v.low_pass,
            snap_hz: v.snap_hz,
            rds_region: v.rds_region,
            ctcss: v.ctcss,
            dcs: v.dcs,
        }
    }
    fn apply(&self, v: &mut Vfo) {
        v.bandwidth = self.bandwidth;
        v.squelch = self.squelch;
        v.stereo = self.stereo;
        v.deemphasis = self.deemphasis;
        v.pitch = self.pitch;
        v.agc = self.agc;
        v.blanker_db = self.blanker_db;
        v.fm_nr = self.fm_nr;
        v.nr_preset = self.nr_preset;
        v.attack_ms = self.attack_ms;
        v.decay_ms = self.decay_ms;
        v.carrier_agc = self.carrier_agc;
        v.sync_am = self.sync_am;
        v.auto_notch = self.auto_notch;
        v.adjacent = self.adjacent;
        v.multipath = self.multipath;
        v.decode_rds = self.decode_rds;
        v.incremental_rds = self.incremental_rds;
        v.high_pass = self.high_pass;
        v.low_pass = self.low_pass;
        v.snap_hz = self.snap_hz;
        v.rds_region = self.rds_region;
        v.ctcss = self.ctcss;
        v.dcs = self.dcs;
    }
}
impl Default for Vfo {
    fn default() -> Self {
        Self {
            adaptive: 0,
            auto_nr: true,
            afc: false,
            morse_wpm: 0,
            fm_follow_bandwidth: false,
            disabled: false,
            raw_rate_lock: false,
            auxiliary: false,
            modes: Default::default(),
            offset: 0,
            mode: Mode::NFM,
            bandwidth: 12500,
            auto_squelch: false,
            hysteresis: false,
            soft_gate: false,
            squelch: -120.,
            volume: 0.45,
            muted: false,
            stereo: true,
            deemphasis: 75,
            pitch: 700,
            agc: true,
            blanker_db: 0,
            fm_nr: 0,
            nr_preset: Default::default(),
            attack_ms: 25. / 48.,
            decay_ms: 10000. / 48.,
            carrier_agc: true,
            sync_am: false,
            air_voice: false,
            auto_notch: false,
            adjacent: false,
            multipath: false,
            decode_rds: true,
            incremental_rds: true,
            high_pass: 0,
            low_pass: 0,
            snap_hz: 0,
            rds_region: Default::default(),
            ctcss: None,
            dcs: None,
            route: Route::Stereo,
            name: String::new(),
            output: String::new(),
            port_device: None,
        }
    }
}
impl Vfo {
    pub fn label(&self, index: usize) -> String {
        if self.name.trim().is_empty() {
            format!("VFO {}", index + 1)
        } else {
            format!("{} ({})", self.name, index + 1)
        }
    }

    // Integer dial limits, rounded inward. SSB includes the 150 Hz carrier guard.
    pub fn dial_limits(&self, rate: u32) -> Option<(i64, i64)> {
        // A disabled receiver has no occupied band. In spectrum-only
        // operation the dial moves the input center, even on narrow captures.
        if self.disabled {
            return Some((0, 0));
        }
        let half = i64::from(rate / 2);
        let bw = i64::from(self.bandwidth);
        let (left, right) = match self.mode {
            Mode::USB => (0, bw + 150),
            Mode::LSB => (bw + 150, 0),
            _ => {
                let r = (bw + 1) / 2;
                (r, r)
            }
        };
        let lo = left - half;
        let hi = half - right;
        (lo <= hi).then_some((lo, hi))
    }
    pub fn in_capture(&self, rate: u32) -> bool {
        self.dial_limits(rate)
            .is_some_and(|(lo, hi)| (lo..=hi).contains(&i64::from(self.offset)))
    }
    pub fn for_mode(mode: Mode) -> Self {
        Self {
            mode,
            bandwidth: mode.bandwidth(),
            agc: mode != Mode::WFM,
            ..Default::default()
        }
    }
    pub fn set_mode(&mut self, mode: Mode) {
        if self.mode == mode {
            return;
        }
        self.modes
            .insert(format!("{:?}", self.mode), ModeSettings::capture(self));
        self.mode = mode;
        let saved = self
            .modes
            .remove(&format!("{mode:?}"))
            .unwrap_or_else(|| ModeSettings::capture(&Self::for_mode(mode)));
        saved.apply(self);
        self.sync_raw_width();
    }
    pub fn sync_raw_width(&mut self) {
        if self.mode == Mode::RAW && self.raw_rate_lock {
            self.bandwidth = AUDIO_RATE;
        }
    }
    pub fn match_monitor(&mut self, hz: u32) {
        if self.mode == Mode::RAW && self.raw_rate_lock {
            self.bandwidth = hz.clamp(8000, Mode::RAW.max_bandwidth());
        }
    }
    fn fm_deviation(&self) -> f32 {
        if self.fm_follow_bandwidth {
            self.bandwidth
                .clamp(self.mode.min_bandwidth(), self.mode.max_bandwidth()) as f32
                * 0.5
        } else if self.mode == Mode::WFM {
            75000.
        } else {
            2500.
        }
    }
    pub fn limits(&self) -> (f32, f32) {
        let c = self.offset as f32 + self.mode.shift(self.bandwidth);
        (
            c - self.bandwidth as f32 * 0.5,
            c + self.bandwidth as f32 * 0.5,
        )
    }
}

use rustfft::num_complex::Complex64;
struct Osc {
    value: Complex64,
    step: Complex64,
}
impl Osc {
    fn new(hz: f32, rate: f32) -> Self {
        Self {
            value: Complex64::ONE,
            step: Self::rotation(hz, rate),
        }
    }
    fn rotation(hz: f32, rate: f32) -> Complex64 {
        Complex64::from_polar(1., std::f64::consts::TAU * hz as f64 / rate as f64)
    }
    #[inline]
    fn tick64(&mut self) -> Complex64 {
        let v = self.value;
        self.value *= self.step;
        v
    }
    #[inline]
    fn tick(&mut self) -> C {
        let v = self.tick64();
        C::new(v.re as f32, v.im as f32)
    }
}

// Symmetric half-band FIR. Only alternate taps and the center have nonzero coefficients.
#[derive(Default)]
struct HalfBand {
    ring: [C; 32],
    next: usize,
}
impl HalfBand {
    #[inline]
    fn push(&mut self, x: C) -> Option<C> {
        let i = self.next;
        self.ring[i] = x;
        self.next = (i + 1) & 31;
        // Emit on the first sample of each pair. The channel holds any frame
        // computed ahead of its actual 48 kHz deadline.
        if i & 1 != 0 {
            return None;
        }
        let at = |d: usize| self.ring[(i + 32 - d) & 31];
        let mut y = at(15) * 0.5;
        for (k, w) in [
            -0.0017004, 0.0029373, -0.0067301, 0.0140939, -0.026785, 0.049098, -0.096938, 0.31562,
        ]
        .into_iter()
        .enumerate()
        {
            y += (at(k * 2) + at(30 - k * 2)) * w;
        }
        Some(y)
    }
}

// Windowed-sinc polyphase FIR. Integer scheduling avoids drift for arbitrary device rates.
// Each bank filters and interpolates in the same dot product, after coarse decimation.
pub(crate) struct Resampler {
    history: Vec<C>,
    bank: Vec<Vec<f32>>,
    cursor: usize,
    clock: u64,
    input: u64,
    output: u64,
}
impl Resampler {
    pub(crate) fn new(input: u32, divider: u32, output: u32, cutoff: f32, taps: usize) -> Self {
        let input_rate = input as f32 / divider as f32;
        let fc = (cutoff / input_rate)
            .min(0.475)
            .min(0.475 * output as f32 / input_rate);
        // Exact rational phases when possible. Otherwise interpolate between
        // neighboring fractional delays instead of truncating the clock.
        let den = output as u64 * divider as u64;
        let (mut a, mut b) = (input as u64, den);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let phases = (den / a).min(64) as usize;
        let bank = (0..=phases)
            .map(|p| {
                let mut coeff: Vec<_> = (0..taps)
                    .map(|i| {
                        let t = i as f32 - (taps / 2) as f32 + p as f32 / phases as f32;
                        let sinc = if t.abs() < 1e-6 {
                            2. * fc
                        } else {
                            (TAU * fc * t).sin() / (PI * t)
                        };
                        let w = TAU * t / (taps - 1) as f32;
                        sinc * (0.42 + 0.5 * w.cos() + 0.08 * (2. * w).cos())
                    })
                    .collect();
                let sum = coeff.iter().sum::<f32>();
                for c in &mut coeff {
                    *c /= sum;
                }
                coeff
            })
            .collect();
        Self {
            history: vec![C::ZERO; taps * 2],
            bank,
            cursor: 0,
            clock: 0,
            input: input as u64,
            output: output as u64 * divider as u64,
        }
    }
    #[inline]
    pub(crate) fn push(&mut self, x: C, mut emit: impl FnMut(C)) {
        let n = self.history.len() / 2;
        self.history[self.cursor] = x;
        self.history[self.cursor + n] = x;
        self.cursor = (self.cursor + 1) % n;
        self.clock += self.output;
        while self.clock >= self.input {
            self.clock -= self.input;
            let (p, rem) = quality::phase_index(self.clock, self.output, self.bank.len() - 1);
            let samples = &self.history[self.cursor..self.cursor + n];
            let dot = |weights: &[f32]| {
                let mut sum = [C::ZERO; 4];
                for (i, (&s, &w)) in samples.iter().zip(weights).enumerate() {
                    sum[i & 3] += s * w;
                }
                (sum[0] + sum[1]) + (sum[2] + sum[3])
            };
            let mut y = dot(&self.bank[p]);
            if rem != 0 {
                y += (dot(&self.bank[p + 1]) - y) * (rem as f32 / self.output as f32);
            }
            emit(y);
        }
    }
}

pub(crate) fn gate_gain(old: u16, open: bool, soft: bool) -> u16 {
    match (open, soft) {
        (true, true) => old.saturating_add(1).min(240),
        (false, true) => old.saturating_sub(1),
        (true, false) => 240,
        (false, false) => 0,
    }
}
#[derive(Default)]
struct Detector {
    open: bool,
    ramp: u16,
    hp: C,
    lp: C,
    previous: C,
    nr: FmFilter,
    ctcss: Option<Box<Ctcss>>,
    dcs: Option<Box<crate::dcs::Gate>>,
    dc: C,
    level: f32,
    envelope: f32,
    applied_level: f32,
    sideband_peak: f32,
    sideband_dc: f64,
    voice: quality::VoiceGain,
    narrow: quality::NarrowFm,
    cw_average: quality::CwAverage,
    deemph: quality::Deemphasis,
    stereo: quality::Stereo,
    am: quality::SyncAm,
    gate: quality::Gate,
    carrier_start: u8,
    sense: f32,
    power: f32,
    rds: Option<Box<crate::rds::Decoder>>,
    tone_half: Option<f32>,
}
fn pole(hz: u32) -> f32 {
    let a = TAU * hz as f32 / AUDIO_RATE as f32;
    a / (1. + a)
}
impl Detector {
    fn detect(&mut self, x: C, config: &Vfo, bfo: &mut Osc, rate: f32, strength: u8) -> C {
        let power = x.norm_sqr();
        self.level += (power - self.level) * (60. / rate);
        // A faster power estimate gates audio independently of the meter.
        if config.squelch > -120. {
            let attack = if config.mode == Mode::AM && config.air_voice && power > self.sense {
                1400.
            } else {
                600.
            };
            self.sense += (power - self.sense) * (attack / rate);
            self.power += (self.sense - self.power) * (600. / rate);
        }
        match config.mode {
            Mode::RAW => x,
            Mode::AM if config.air_voice => C::new(self.am.voice(x, rate), 0.),
            Mode::AM if config.sync_am => C::new(self.am.step(x, rate), 0.),
            Mode::AM => C::new(x.norm(), 0.),
            Mode::CW if strength != 0 => {
                let y = self.cw_average.push(x, strength, config.morse_wpm);
                C::new((y * bfo.tick()).re, 0.)
            }
            Mode::USB | Mode::LSB => {
                // The complex envelope is independent of the carrier phase.
                // Keep the product and the 7.6 Hz DC blocker in f64 until
                // the end of the single-sideband demodulator.
                if config.agc {
                    self.sideband_peak = power.sqrt();
                }
                let lo = bfo.tick64();
                let sample = f64::from(x.re) * lo.re - f64::from(x.im) * lo.im;
                self.sideband_dc += (sample - self.sideband_dc) * 0.001;
                C::new((sample - self.sideband_dc) as f32, 0.)
            }
            Mode::CW | Mode::DSB => C::new((x * bfo.tick()).re, 0.),
            Mode::WFM | Mode::NFM => {
                let dev = config.fm_deviation();
                let x = if config.fm_nr > 0 {
                    self.nr.push(x, config.fm_nr)
                } else {
                    x
                };
                let audio = (x * self.previous.conj()).arg() * (rate / (TAU * dev));
                self.previous = x;
                if let Some(gate) = &mut self.dcs {
                    if rate == AUDIO_RATE as f32 {
                        gate.push(audio)
                    } else if let Some(last) = self.tone_half.take() {
                        gate.push((last + audio) * 0.5)
                    } else {
                        self.tone_half = Some(audio)
                    }
                } else if let Some(ctcss) = &mut self.ctcss {
                    if rate == AUDIO_RATE as f32 {
                        ctcss.push(audio);
                    } else if let Some(last) = self.tone_half.take() {
                        ctcss.push((last + audio) * 0.5);
                    } else {
                        self.tone_half = Some(audio);
                    }
                }
                if let Some(rds) = &mut self.rds {
                    rds.push(audio);
                }
                if config.mode == Mode::WFM && config.stereo {
                    self.stereo
                        .step(audio, rate, if config.auto_nr { strength } else { 0 })
                } else {
                    C::new(audio, 0.)
                }
            }
        }
    }
    fn finish(&mut self, mut x: C, config: &Vfo, strength: u8) -> Frame {
        if config.mode != Mode::RAW {
            // Keep bass in broadcast audio. Voice channels reject sub-audio
            // drift faster, including AM keying and residual DSB carrier leakage.
            let dc_rate = match config.mode {
                Mode::WFM => 0.001,
                Mode::AM | Mode::DSB => 0.006,
                _ => 0.0039,
            };
            // On a newly keyed AM carrier the DC step is much larger than
            // the voice. Prime the blocker and gain through the filter edge
            // (one third of a millisecond) to avoid a full-scale click.
            if config.mode == Mode::AM && config.agc && config.carrier_agc {
                if x.re > 2.5 * self.dc.re.max(0.0001) {
                    self.carrier_start = 16;
                }
                if self.carrier_start > 0 {
                    self.dc = x;
                    self.envelope = self.envelope.max(x.re);
                    self.carrier_start -= 1;
                }
            }
            // AFC moves the discriminator baseline. Keep its faster DC
            // blocker to reject those tracking steps.
            if config.mode == Mode::NFM && config.agc && config.deemphasis != 0 && !config.afc {
                x = C::new(self.narrow.step(x.re, config.deemphasis), 0.);
            } else if !config.mode.sideband() {
                self.dc += (x - self.dc) * dc_rate;
                x -= self.dc;
                if matches!(config.mode, Mode::WFM | Mode::NFM) {
                    x = self.deemph.step(x, config.deemphasis);
                }
            }
            x = C::new(x.re + x.im, x.re - x.im);
            if config.high_pass > 0 {
                self.hp += (x - self.hp) * pole(config.high_pass);
                x -= self.hp;
            }
            if config.low_pass > 0 {
                self.lp += (x - self.lp) * pole(config.low_pass);
                x = self.lp;
            }
            if config.agc {
                let peak = if config.mode.sideband() {
                    self.sideband_peak
                } else if config.mode == Mode::AM && config.carrier_agc {
                    self.dc.re.abs()
                } else {
                    x.re.abs().max(x.im.abs())
                };
                self.envelope += (peak - self.envelope)
                    * (1.
                        / (48.
                            * if peak > self.envelope {
                                config.attack_ms
                            } else {
                                config.decay_ms
                            }))
                    .clamp(0., 1.);
                // Cap gain on a quiet discriminator so opening FM squelch
                // does not amplify receiver noise by 40 dB.
                let floor = if matches!(config.mode, Mode::WFM | Mode::NFM) {
                    0.04
                } else {
                    0.0065
                };
                self.applied_level =
                    if config.mode.voice_gain() || (config.mode == Mode::CW && strength != 0) {
                        quality::stable_level(self.applied_level, self.envelope, floor)
                    } else {
                        self.envelope.max(floor)
                    };
                let level = if config.mode.voice_gain() {
                    self.voice.level(
                        peak,
                        self.applied_level,
                        floor,
                        config.mode,
                        config.decay_ms,
                    )
                } else {
                    self.applied_level
                };
                let level = if config.mode.sideband() {
                    quality::sideband_level(level, peak, self.level, floor)
                } else {
                    level
                };
                x *= 0.65 / level;
            }
        }
        let tone_closed = self.dcs.as_ref().is_some_and(|d| !d.open())
            || config.mode == Mode::NFM
                && !crate::filters::tone_passes(
                    config.ctcss,
                    self.ctcss.as_ref().and_then(|c| c.tone),
                );
        let speech = config.air_voice && config.mode == Mode::AM;
        let threshold = config.squelch
            - if self.open && (config.hysteresis || speech) {
                3.
            } else {
                0.
            };
        let gated = config.squelch > -120. && config.mode != Mode::RAW;
        let above = config.squelch <= -120.
            || (if gated { self.power } else { self.level }) >= 10_f32.powf(threshold / 10.);
        self.open = above && !tone_closed && !config.muted;
        if gated && !config.muted && !tone_closed {
            (x, self.open) = self.gate.step(x, above);
            if speech && above {
                self.gate.speech_hold();
            }
        } else if !self.gate.history_empty() {
            self.gate = Default::default();
        }
        self.ramp = gate_gain(self.ramp, self.open, config.soft_gate && !config.muted);
        let g = if self.ramp == 240 {
            config.volume
        } else {
            config.volume * (self.ramp as f32 / 240.)
        };
        if config.mode == Mode::RAW {
            [(x.re * g).clamp(-1., 1.), (x.im * g).clamp(-1., 1.)]
        } else {
            [quality::limit(x.re * g), quality::limit(x.im * g)]
        }
    }
}

pub struct Channel {
    adjacent: Option<Box<interference::Adjacent>>,
    echo: Option<Box<interference::Echo>>,
    tracker: crate::listen::Tracker,
    doppler_hz: i32,
    listener: crate::listen::Listen,
    noise: Option<Box<crate::spectral::AutoNoise>>,
    config: Vfo,
    blanker: Blanker,
    mixer: Osc,
    bfo: Osc,
    coarse: Vec<HalfBand>,
    channel: Resampler,
    narrow_cw: Option<Box<quality::MorseFilter>>,
    detector: Detector,
    audio: Option<Resampler>,
    rate: u32,
    frame_phase: u64,
    pending: Option<Frame>,
    pub(crate) monitor_level: Option<f32>,
}
pub(crate) fn effective_squelch(enabled: bool, manual: f32, learned: f32) -> f32 {
    if enabled { learned } else { manual }
}
impl Channel {
    pub fn new(config: &Vfo, sample_rate: u32) -> Self {
        Self::with_phase(config, sample_rate, 0)
    }
    pub(crate) fn with_phase(config: &Vfo, sample_rate: u32, frame_phase: u64) -> Self {
        assert!(frame_phase < sample_rate as u64);
        let bw = config
            .bandwidth
            .clamp(config.mode.min_bandwidth(), config.mode.max_bandwidth());
        let shift = config.mode.shift(bw);
        // Keep an integer multiple of the shared audio clock. The extra
        // headroom leaves room for the filter transition at the top of FM.
        let rate = match config.mode {
            Mode::WFM if bw > 225_000 => 6 * AUDIO_RATE,
            Mode::WFM => 5 * AUDIO_RATE,
            Mode::NFM if bw > 46_000 => 2 * AUDIO_RATE,
            _ => AUDIO_RATE,
        };
        let mut div = 1;
        let mut coarse = vec![];
        while sample_rate / (div * 2) >= rate.max(2 * bw) {
            coarse.push(HalfBand::default());
            div *= 2;
        }
        let (cutoff, taps) = quality::design(config.mode, bw, sample_rate / div, rate);
        // A newly added or retuned VFO must join the session's audio clock.
        // FM has an integral number of intermediate samples per frame. Split the fractional
        // frame between the channel and audio stages without rounding.
        let mut channel = Resampler::new(sample_rate, div, rate, cutoff, taps);
        let intermediate = frame_phase * (rate / AUDIO_RATE) as u64;
        channel.clock = intermediate % channel.input;
        let mut audio = match config.mode {
            Mode::WFM => Some(Resampler::new(
                rate,
                1,
                AUDIO_RATE,
                16600.,
                quality::taps(rate, 4400),
            )),
            Mode::NFM => Some(Resampler::new(
                rate,
                1,
                AUDIO_RATE,
                3650.,
                quality::taps(rate, 2700),
            )),
            _ => None,
        };
        if let Some(filter) = &mut audio {
            filter.clock = (intermediate / channel.input) * AUDIO_RATE as u64;
        }
        let bfo_hz = if config.mode == Mode::CW {
            config.pitch as f32
        } else {
            shift
        };
        let mut bfo = Osc::new(bfo_hz, rate as f32);
        if config.mode.sideband() {
            // The BFO must refer to the same input instant as the filtered I/Q.
            // Correct the known phase once, without buffering another frame.
            let delay = quality::sideband_delay(sample_rate, div, taps, frame_phase);
            bfo.value =
                Complex64::from_polar(1., -std::f64::consts::TAU * f64::from(shift) * delay);
        }
        Self {
            adjacent: None,
            echo: None,
            tracker: Default::default(),
            listener: Default::default(),
            noise: None,
            doppler_hz: 0,
            narrow_cw: (config.mode == Mode::CW).then(|| Box::new(quality::MorseFilter::new(bw))),
            config: config.clone(),
            blanker: Blanker::default(),
            mixer: Osc::new(-(config.offset as f32 + shift), sample_rate as f32),
            bfo,
            coarse,
            channel,
            detector: Detector {
                dcs: config
                    .dcs
                    .filter(|_| config.mode == Mode::NFM)
                    .map(|c| Box::new(crate::dcs::Gate::new(c))),
                ctcss: (config.mode == Mode::NFM && config.ctcss.is_some()).then(Box::default),
                nr: FmFilter::new(config.nr_preset, rate),
                rds: (config.mode == Mode::WFM && config.decode_rds)
                    .then(|| Box::new(crate::rds::Decoder::at_rate(rate))),
                ..Default::default()
            },
            rate,
            audio,
            frame_phase,
            pending: None,
            monitor_level: None,
        }
    }
    pub fn update(&mut self, config: &Vfo, rate: u32) {
        let c = &self.config;
        if self.channel.input != rate as u64 {
            *self = Self::new(config, rate);
        } else if (config.offset, config.mode, config.bandwidth, config.pitch)
            != (c.offset, c.mode, c.bandwidth, c.pitch)
            || config.dcs != c.dcs
            || config.ctcss != c.ctcss
        {
            *self = Self::with_phase(config, rate, self.frame_phase)
        } else {
            if config.afc != c.afc {
                self.tracker = Default::default();
                self.mixer.step = Osc::rotation(
                    -(config.offset as f32
                        + config.mode.shift(config.bandwidth)
                        + self.doppler_hz as f32),
                    rate as f32,
                );
            }
            if config.agc != c.agc
                || (config.mode.voice_gain()
                    && (config.muted != c.muted
                        || config.deemphasis != c.deemphasis
                        || config.afc != c.afc))
            {
                self.detector.applied_level = 0.;
                self.detector.voice = Default::default();
                self.detector.narrow = Default::default();
                if config.mode == Mode::NFM {
                    self.detector.dc = C::ZERO;
                    self.detector.deemph = Default::default();
                }
            }
            if config.auto_nr != c.auto_nr
                || config.adaptive != c.adaptive
                || config.muted != c.muted
            {
                self.noise = None;
                self.detector.cw_average = Default::default();
            }
            if config.offset != c.offset
                || config.adjacent != c.adjacent
                || config.multipath != c.multipath
            {
                self.adjacent = None;
                self.echo = None;
            }
            if config.sync_am != c.sync_am || config.air_voice != c.air_voice {
                self.detector.am = Default::default();
            }
            if config.stereo != c.stereo {
                self.detector.stereo = Default::default();
            }
            if config.muted != c.muted
                || config.auto_notch != c.auto_notch
                || config.auto_nr != c.auto_nr
                || config.morse_wpm != c.morse_wpm
                || config.adaptive != c.adaptive
            {
                self.listener = Default::default();
            }
            if config.blanker_db != c.blanker_db {
                self.blanker = Blanker::default();
            }
            if config.decode_rds != c.decode_rds {
                self.detector.rds =
                    (config.mode == Mode::WFM && config.decode_rds).then(Box::default);
            }
            if config.fm_nr != c.fm_nr || config.nr_preset != c.nr_preset {
                self.detector.nr = FmFilter::new(config.nr_preset, self.rate);
            }
            self.config = config.clone();
            if config.muted && self.pending.is_some() {
                self.pending = Some([0.; 2]);
            }
        }
    }
    pub(crate) fn doppler(&mut self, delta: i32) {
        self.doppler_hz = delta;
        let v = &self.config;
        let shift = v.offset as f32 + v.mode.shift(v.bandwidth) + delta as f32 + self.tracker.hz;
        self.mixer.step = Osc::rotation(-shift, self.channel.input as f32);
    }
    pub fn assistance(&self) -> (f32, String) {
        (
            self.tracker.hz,
            self.detector
                .dcs
                .as_ref()
                .and_then(|g| g.monitor())
                .unwrap_or_else(|| self.listener.text().to_string()),
        )
    }
    pub fn station(&self) -> Option<String> {
        self.detector
            .rds
            .as_ref()?
            .station_with_updates(self.config.incremental_rds)
    }
    pub fn symbols(&self) -> Vec<f32> {
        self.detector
            .rds
            .as_ref()
            .map_or_else(Vec::new, |d| d.symbols())
    }
    pub fn details(&self) -> Option<crate::rds::Details> {
        self.detector.rds.as_ref()?.details()
    }
    pub(crate) fn transmitting(&self) -> bool {
        self.detector.open && self.config.squelch > -120. && self.config.mode != Mode::RAW
    }
    pub fn dcs_open(&self) -> bool {
        self.detector.dcs.as_ref().is_none_or(|gate| gate.open())
    }
    pub fn tone(&self) -> Option<u16> {
        self.detector.ctcss.as_ref()?.tone
    }
    pub(crate) fn monitor_controls(&mut self, v: &Vfo, automatic: f32) {
        self.config.muted = v.muted || v.disabled || v.route == Route::Silent;
        self.config.volume = v.volume;
        self.config.hysteresis = v.hysteresis;
        self.config.soft_gate = v.soft_gate;
        self.config.squelch = effective_squelch(v.auto_squelch, v.squelch, automatic);
    }
    #[cfg(feature = "audio")]
    pub(crate) fn monitor_vfo(&self) -> &Vfo {
        &self.config
    }
    pub(crate) fn threshold(&mut self, db: f32) {
        // This copy belongs to the DSP channel. Never overwrite the saved manual threshold.
        self.config.squelch = db;
    }
    pub fn level(&self) -> f32 {
        self.monitor_level
            .unwrap_or_else(|| 10. * self.detector.level.max(1e-15).log10())
    }
    /// Current audio noise reduction in percent, including automatic changes.
    pub fn noise_reduction(&self) -> u8 {
        if self.config.mode == Mode::RAW {
            0
        } else if self.config.auto_nr {
            self.noise.as_ref().map_or(0, |n| n.strength)
        } else {
            self.config.adaptive.min(100)
        }
    }
    pub fn process(&mut self, input: &[C], out: &mut Vec<Frame>) {
        self.monitor_level = None;
        out.clear();
        let ticks = self.frame_phase as u128 + input.len() as u128 * AUDIO_RATE as u128;
        let due = (ticks / self.channel.input as u128) as usize;
        self.frame_phase = (ticks % self.channel.input as u128) as u64;
        // Preserve the mixer's clock without demodulating an aliased station.
        if !self.config.in_capture(self.channel.input as u32) {
            out.resize(due, [0.; 2]);
            return;
        }
        out.extend(self.pending.take());
        let input_rate = self.channel.input as f32;
        let center = self.config.offset.saturating_add(self.doppler_hz);
        let base = center as f32;
        let room =
            quality::correction_limit(self.channel.input as u32, self.config.bandwidth, center)
                as f32;
        if self.config.auto_nr && self.config.mode != Mode::RAW && !self.config.muted {
            self.noise.get_or_insert_with(|| {
                let rate = input_rate / (1u32 << self.coarse.len()) as f32;
                Box::new(crate::spectral::AutoNoise::new(
                    rate,
                    self.config.bandwidth,
                    self.config.mode == Mode::WFM,
                ))
            });
        } else {
            self.noise = None;
        }
        if self.config.adjacent && self.config.mode != Mode::RAW {
            self.adjacent.get_or_insert_with(|| {
                Box::new(interference::Adjacent::new(
                    self.channel.input as u32 >> self.coarse.len(),
                    self.config.bandwidth,
                ))
            });
        } else {
            self.adjacent = None;
        }
        if self.config.multipath && self.config.mode == Mode::WFM {
            self.echo.get_or_insert_with(Box::default);
        } else {
            self.echo = None;
        }
        let mut strength = self.noise_reduction();
        let mut processed = 0;
        let Self {
            adjacent,
            echo,
            noise,
            listener,
            blanker,
            mixer,
            coarse,
            channel,
            detector,
            bfo,
            config,
            rate,
            audio,
            tracker,
            narrow_cw,
            ..
        } = self;
        let threshold =
            (config.blanker_db != 0).then(|| 10_f32.powf(config.blanker_db as f32 / 10.));
        'samples: for &sample in input {
            let sample = if let Some(ratio) = threshold {
                blanker.push(sample, ratio)
            } else {
                sample
            };
            let mut x = sample * mixer.tick();
            for stage in &mut *coarse {
                let Some(y) = stage.push(x) else {
                    continue 'samples;
                };
                x = y;
            }
            // Split at observation boundaries, not host buffer boundaries.
            if let Some(n) = noise
                && n.push(x)
            {
                listener.process(&mut out[processed..], config, strength);
                processed = out.len();
                strength = n.strength;
            }
            if let Some(f) = adjacent {
                x = f.step(x);
            }
            channel.push(x, |mut iq| {
                if let Some(f) = echo {
                    iq = f.step(iq);
                }
                if let Some(filter) = narrow_cw {
                    iq = filter.step(iq);
                }
                let detected = detector.detect(iq, config, bfo, *rate as f32, strength);
                if config.afc
                    && matches!(config.mode, Mode::NFM | Mode::WFM | Mode::AM)
                    && tracker.observe(
                        iq,
                        *rate,
                        config.bandwidth,
                        room,
                        (config.mode != Mode::AM).then(|| detected.re * config.fm_deviation()),
                    )
                {
                    mixer.step = Osc::rotation(-(base + tracker.hz), input_rate);
                }

                if let Some(filter) = audio {
                    filter.push(detected, |s| out.push(detector.finish(s, config, strength)));
                } else {
                    out.push(detector.finish(detected, config, strength));
                }
            });
        }
        // At most div - 1 extra input ticks have been processed. Decimation
        // runs only when div * AUDIO_RATE <= sample_rate, so one slot suffices.
        if out.len() > due {
            self.pending = out.pop();
        }
        debug_assert_eq!(out.len(), due);
        if config.muted {
            self.listener = Default::default();
        } else {
            self.listener
                .process(&mut out[processed..], config, strength);
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum Window {
    Rectangular,
    #[default]
    Hann,
    Blackman,
    Nuttall,
}
pub struct Spectrum {
    filled: usize,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    history: Vec<C>,
    buf: Vec<C>,
    scratch: Vec<C>,
    cursor: usize,
}
impl Spectrum {
    pub fn new(size: usize) -> Self {
        let fft = FftPlanner::new().plan_fft_forward(size);
        let scratch = vec![C::ZERO; fft.get_inplace_scratch_len()];
        let window = vec![0.; size];
        let mut spec = Self {
            filled: 0,
            fft,
            window,
            history: vec![C::ZERO; size],
            buf: vec![C::ZERO; size],
            scratch,
            cursor: 0,
        };
        spec.set_window(Window::Hann);
        spec
    }
    pub fn set_window(&mut self, kind: Window) {
        let n = self.window.len() as f32;
        for (i, x) in self.window.iter_mut().enumerate() {
            let t = TAU * i as f32 / n;
            *x = match kind {
                Window::Rectangular => 1.,
                Window::Hann => 1. - t.cos(),
                Window::Blackman => (0.42 - 0.5 * t.cos() + 0.08 * (2. * t).cos()) / 0.42,
                Window::Nuttall => {
                    (0.355768 - 0.487396 * t.cos() + 0.144232 * (2. * t).cos()
                        - 0.012604 * (3. * t).cos())
                        / 0.355768
                }
            } / n;
        }
    }
    pub fn reset(&mut self) {
        self.history.fill(C::ZERO);
        self.filled = 0;
        self.cursor = 0;
    }
    pub fn ready(&self) -> bool {
        self.filled == self.history.len()
    }
    pub fn feed(&mut self, input: &[C]) {
        self.filled = (self.filled + input.len()).min(self.history.len());
        let n = self.buf.len();
        let tail = &input[input.len().saturating_sub(n)..];
        let first = tail.len().min(n - self.cursor);
        self.history[self.cursor..self.cursor + first].copy_from_slice(&tail[..first]);
        self.history[..tail.len() - first].copy_from_slice(&tail[first..]);
        self.cursor = (self.cursor + tail.len()) % n;
    }
    fn transform(&mut self) {
        let n = self.buf.len();
        for (i, x) in self.buf.iter_mut().enumerate() {
            *x = self.history[(i + self.cursor) % n] * self.window[i];
        }
        self.fft
            .process_with_scratch(&mut self.buf, &mut self.scratch);
    }

    // For the squelch detector the ordering of the bins does not matter.
    // Reuse the transform buffer, with just one logarithm per observation.
    pub(crate) fn median_power_db(&mut self) -> f32 {
        self.transform();
        for x in &mut self.buf {
            x.re = x.norm_sqr();
        }
        let mid = self.buf.len() / 2;
        let power = self
            .buf
            .select_nth_unstable_by(mid, |a, b| a.re.total_cmp(&b.re))
            .1
            .re;
        10. * power.max(1e-16).log10()
    }

    pub fn bins(&mut self) -> Vec<f32> {
        self.transform();
        let n = self.buf.len();
        self.buf.rotate_left(n / 2);
        self.buf
            .iter()
            .map(|x| 10. * x.norm_sqr().max(1e-16).log10())
            .collect()
    }
}

#[test]
fn windows_preserve_dc_and_reset_history() {
    for w in [
        Window::Rectangular,
        Window::Hann,
        Window::Blackman,
        Window::Nuttall,
    ] {
        let mut s = Spectrum::new(256);
        s.set_window(w);
        s.feed(&[C::ONE; 255]);
        assert!(!s.ready());
        s.feed(&[C::ONE]);
        assert!(s.ready());
        assert!(s.bins()[128].abs() < 0.001);
        s.reset();
        assert!(!s.ready());
        assert!(s.bins().iter().all(|&v| v <= -150.));
    }
}
#[test]
fn late_join_and_retune_keep_the_session_phase() {
    for rate in [
        8000, 48000, 96001, 250003, 1024000, 2400000, 50000000, 61440000, 64000000,
    ] {
        let mut cfg = Vfo::default();
        let mut ch = Channel::new(&cfg, rate);
        let mut phase = 0;
        let mut out = Vec::new();
        for (i, n) in [21, 1, 0, 137, 5, 17, 999, 82, 1023, 22, 113, 401]
            .into_iter()
            .enumerate()
        {
            cfg.set_mode(if i % 2 == 0 { Mode::NFM } else { Mode::WFM });
            if i % 3 == 1 {
                ch = Channel::with_phase(&cfg, rate, phase);
            } else {
                ch.update(&cfg, rate);
            }
            ch.process(&vec![C::ZERO; n], &mut out);
            let ticks = phase + n as u64 * 48000;
            assert_eq!(out.len() as u64, ticks / rate as u64);
            phase = ticks % rate as u64;
        }
    }
}
/// Mixer and multistage anti-aliasing filter for a single complex stream.
pub(crate) fn meteor_fits(input: u32, baud: u32, offset: u32) -> bool {
    input / 2 >= baud && offset <= input / 2 - baud
}
/// Phase and FIR history persist between USB/network reads.
pub(crate) struct Tap {
    mixer: Osc,
    stages: Vec<HalfBand>,
    filter: Option<Resampler>,
    pub(crate) offset: i32,
}
impl Tap {
    pub(crate) fn doppler(&mut self, delta: i32, rate: u32) {
        self.mixer.step = Osc::rotation(-(self.offset as f32 + delta as f32), rate as f32);
    }
    /// Real ADC inputs can tune up to Nyquist. Only the positive-frequency
    /// part of the output passband is independent near DC or the band edge.
    pub(crate) fn real(input: u32, output: u32, offset: i32) -> anyhow::Result<Self> {
        anyhow::ensure!(offset.unsigned_abs() <= input / 2, "Outside ADC band");
        let mut t = Self::new(input, output, 0)?;
        t.offset = offset;
        t.mixer = Osc::new(-(offset as f32), input as f32);
        Ok(t)
    }
    pub(crate) fn new(input: u32, output: u32, offset: i32) -> anyhow::Result<Self> {
        Self::channel(input, output, offset, None)
    }
    // Meteor uses four internal samples/symbol. A narrower capture can
    // contain the entire transmission even if it needs interpolation.
    pub(crate) fn meteor(input: u32, baud: u32, offset: i32) -> anyhow::Result<Self> {
        anyhow::ensure!(matches!(baud, 72000 | 80000), "Unknown Meteor symbol rate");
        anyhow::ensure!(
            meteor_fits(input, baud, offset.unsigned_abs()),
            "Meteor needs two samples per symbol around the channel"
        );
        let output = baud * 4;
        let cutoff = baud * 7 / 10;
        if input >= output && offset.unsigned_abs() <= (input - output) / 2 {
            return Self::channel(input, output, offset, Some(cutoff));
        }
        Ok(Self {
            mixer: Osc::new(-(offset as f32), input as f32),
            offset,
            stages: vec![],
            filter: Some(Resampler::new(input, 1, output, cutoff as f32, 129)),
        })
    }
    pub(crate) fn channel(
        input: u32,
        output: u32,
        offset: i32,
        cutoff: Option<u32>,
    ) -> anyhow::Result<Self> {
        crate::source::validate_rate(output)?;
        anyhow::ensure!(
            output <= input && offset.unsigned_abs() <= (input - output) / 2,
            "I/Q passband outside capture"
        );
        let mut div = 1;
        let mut stages = vec![];
        while input / (div * 2) >= output * 2 {
            stages.push(HalfBand {
                next: 1,
                ..Default::default()
            });
            div *= 2;
        }
        let filter = (input != output || cutoff.is_some()).then(|| {
            Resampler::new(
                input,
                div,
                output,
                cutoff.map_or(output as f32 * 0.43, |hz| hz as f32),
                129,
            )
        });
        Ok(Self {
            mixer: Osc::new(-(offset as f32), input as f32),
            stages,
            filter,
            offset,
        })
    }
    pub(crate) fn process(&mut self, input: &[C], out: &mut Vec<C>) {
        out.clear();
        if self.offset == 0
            && self.mixer.step == Complex64::ONE
            && self.mixer.value == Complex64::ONE
            && self.stages.is_empty()
            && self.filter.is_none()
        {
            out.extend_from_slice(input);
            return;
        }
        'sample: for &s in input {
            let mut x = if self.offset == 0
                && self.mixer.step == Complex64::ONE
                && self.mixer.value == Complex64::ONE
            {
                s
            } else {
                s * self.mixer.tick()
            };
            for stage in &mut self.stages {
                // Emit on the second tick to preserve floor(n / divider).
                let Some(y) = stage.push(x) else {
                    continue 'sample;
                };
                x = y;
            }
            if let Some(f) = &mut self.filter {
                f.push(x, |y| out.push(y));
            } else {
                out.push(x);
            }
        }
    }
}
#[cfg(test)]
mod tap_tests {
    use super::*;
    #[test]
    fn tap_clock_and_rejection() {
        let x: Vec<_> = (0..256000)
            .map(|i| C::from_polar(1., TAU * 0.125 * i as f32))
            .collect();
        let mut tap = Tap::new(256000, 12000, 32000).unwrap();
        let mut out = vec![];
        let mut count = 0;
        for b in x.chunks(211) {
            tap.process(b, &mut out);
            count += out.len();
        }
        assert_eq!(count, 12000);
        assert!(out.last().unwrap().norm() > 0.9);
        let mut reject = Tap::new(256000, 12000, 0).unwrap();
        reject.process(&x, &mut out);
        assert!(out.last().unwrap().norm() < 0.02);
        assert!(Tap::new(256000, 12000, 126000).is_err());
    }
}
#[test]
fn recall_mode_settings() {
    let mut v = Vfo {
        snap_hz: 6250,
        squelch: -53.,
        high_pass: 300,
        bandwidth: 11000,
        ..Default::default()
    };
    v.set_mode(Mode::WFM);
    assert_eq!(v.bandwidth, 180000);
    v.snap_hz = 100000;
    let mut v: Vfo = serde_json::from_slice(&serde_json::to_vec(&v).unwrap()).unwrap();
    v.set_mode(Mode::NFM);
    assert_eq!(
        (v.snap_hz, v.high_pass, v.bandwidth, v.squelch),
        (6250, 300, 11000, -53.)
    );
    v.set_mode(Mode::WFM);
    assert_eq!(v.snap_hz, 100000);
}
/// The receiver, recordings and decoders keep their 48 kHz clock.
pub(crate) struct AudioRate {
    filter: Option<Resampler>,
    frames: Vec<Frame>,
}
impl AudioRate {
    pub fn new(rate: u32) -> anyhow::Result<Self> {
        anyhow::ensure!(
            (8000..=192000).contains(&rate),
            "Audio rate must be 8–192 kHz"
        );
        Ok(Self {
            filter: (rate != AUDIO_RATE).then(|| {
                Resampler::new(AUDIO_RATE, 1, rate, rate.min(AUDIO_RATE) as f32 * 0.43, 129)
            }),
            frames: vec![],
        })
    }
    pub fn convert<'a>(&'a mut self, input: &'a [Frame]) -> &'a [Frame] {
        let Some(filter) = &mut self.filter else {
            return input;
        };
        self.frames.clear();
        for &[l, r] in input {
            filter.push(C::new(l, r), |x| self.frames.push([x.re, x.im]));
        }
        &self.frames
    }
}
#[test]
fn audio_rate_tracks_partial_blocks() {
    for rate in [8000, 44100, 48000, 96000, 192000] {
        let mut sink = AudioRate::new(rate).unwrap();
        let count: usize = vec![[0.1, -0.1]; 4800]
            .chunks(97)
            .map(|a| sink.convert(a).len())
            .sum();
        assert_eq!(count, rate as usize / 10);
    }
}

#[test]
fn narrow_cw_measures_half_power_at_25_hz() {
    let power = |freq: f32| {
        let v = Vfo {
            mode: Mode::CW,
            bandwidth: 50,
            agc: false,
            pitch: 700,
            offset: 0,
            ..Default::default()
        };
        let mut ch = Channel::new(&v, AUDIO_RATE);
        let tone: Vec<_> = (0..24000)
            .map(|i| C::from_polar(0.3, TAU * freq * i as f32 / AUDIO_RATE as f32))
            .collect();
        let mut frames = vec![];
        ch.process(&tone, &mut frames);
        frames[12000..].iter().map(|f| f[0] * f[0]).sum::<f32>()
    };
    let carrier = power(0.);
    assert!(carrier > 0.);
    for side in [-1., 1.] {
        let ratio = power(side * 25.) / carrier;
        assert!((0.44..0.56).contains(&ratio), "{ratio}");
        assert!(power(side * 150.) < 0.002 * carrier);
    }
}

#[test]
fn compatible_bandwidth_tracks_dial_and_mode_changes() {
    let mut v = Vfo {
        fm_follow_bandwidth: true,
        raw_rate_lock: true,
        ..Default::default()
    };
    assert_eq!(v.fm_deviation(), 6250.);
    v.set_mode(Mode::WFM);
    v.bandwidth = 150000;
    assert_eq!(v.fm_deviation(), 75000.);
    v.set_mode(Mode::RAW);
    assert_eq!(v.bandwidth, AUDIO_RATE);
    v.set_mode(Mode::WFM);
    assert_eq!(v.bandwidth, 150000);
}

/// At high output rates the RAW monitor must tap the baseband *before*
/// the 48 kHz recording mixer. The two stereo channels are I and Q.
#[cfg(any(feature = "audio", test))]
pub(crate) struct WideBus {
    pub rate: u32,
    taps: std::collections::HashMap<usize, Tap>,
    temp: Vec<C>,
    raw: Vec<Frame>,
    normal: AudioRate,
    pending: std::collections::VecDeque<Frame>,
}
#[cfg(any(feature = "audio", test))]
impl WideBus {
    pub fn new(rate: u32) -> anyhow::Result<Self> {
        Ok(Self {
            rate,
            taps: Default::default(),
            temp: vec![],
            raw: vec![],
            normal: AudioRate::new(rate)?,
            pending: Default::default(),
        })
    }
    pub fn add(&mut self, i: usize, v: &Vfo, input: u32, iq: &[C]) -> anyhow::Result<f32> {
        if let std::collections::hash_map::Entry::Vacant(entry) = self.taps.entry(i) {
            entry.insert(Tap::new(input, self.rate, v.offset)?);
        }
        self.taps.get_mut(&i).unwrap().process(iq, &mut self.temp);
        // Measure the same band we deliver to the speaker. The recording
        // mixer discards signals outside its 48 kHz passband.
        let power =
            self.temp.iter().map(|z| z.norm_sqr()).sum::<f32>() / self.temp.len().max(1) as f32;
        let level = 10. * power.max(1e-15).log10();
        self.raw.resize(self.temp.len(), [0.; 2]);
        if !v.muted && (v.squelch <= -120. || level >= v.squelch) {
            for (pair, z) in self.raw.iter_mut().zip(&self.temp) {
                let [l, r] = v.route.apply([z.re * v.volume, z.im * v.volume]);
                pair[0] += l;
                pair[1] += r;
            }
        }
        Ok(level)
    }
    pub fn finish(&mut self, standard: &[Frame]) -> &[Frame] {
        self.pending.extend(self.normal.convert(standard));
        for pair in &mut self.raw {
            let [l, r] = self.pending.pop_front().unwrap_or_default();
            pair[0] = (pair[0] + l).clamp(-1., 1.);
            pair[1] = (pair[1] + r).clamp(-1., 1.);
        }
        &self.raw
    }
    pub fn begin(&mut self) {
        self.raw.clear();
    }
}
#[test]
fn wide_raw_preserves_positive_and_negative_frequencies_above_24khz() {
    for rate in [96000, 192000] {
        for tone in [-32000., 32000.] {
            let v = Vfo {
                mode: Mode::RAW,
                bandwidth: rate,
                offset: 40000,
                squelch: -20.,
                volume: 1.,
                route: Route::Stereo,
                ..Default::default()
            };
            let samples: Vec<_> = (0..38400)
                .map(|i| C::from_polar(0.5, TAU * (tone + 40000.) * i as f32 / 384000.))
                .collect();
            let mut bus = WideBus::new(rate).unwrap();
            bus.begin();
            let db = bus.add(0, &v, 384000, &samples).unwrap();
            assert!((-7. ..-5.).contains(&db), "{db} dBFS");
            let out = bus.finish(&vec![[0.; 2]; 4800]);
            assert_eq!(out.len(), rate as usize / 10);
            let freq = out[200..]
                .windows(2)
                .map(|s| (C::new(s[1][0], s[1][1]) * C::new(s[0][0], -s[0][1])).arg())
                .sum::<f32>()
                * rate as f32
                / TAU
                / (out.len() - 201) as f32;
            assert!((freq - tone).abs() < 30., "{freq}");
            assert!(out[401][0].hypot(out[401][1]) > 0.42);
            bus.begin();
            bus.add(0, &Vfo { muted: true, ..v }, 384000, &samples)
                .unwrap();
            assert!(
                bus.finish(&vec![[0.; 2]; 4800])
                    .iter()
                    .flatten()
                    .all(|&v| v == 0.)
            );
        }
    }
}

#[test]
fn optional_squelch_preserves_manual_threshold() {
    let mut v = Vfo {
        squelch: -63.,
        ..Default::default()
    };
    assert!(!v.auto_squelch);
    let mut channel = Channel::new(&v, 1024000);
    channel.monitor_controls(&v, -41.);
    assert_eq!(channel.config.squelch, -63.);
    v.auto_squelch = true;
    channel.monitor_controls(&v, -41.);
    assert_eq!(channel.config.squelch, -41.);
    assert_eq!(v.squelch, -63.);
    v.auto_squelch = false;
    channel.update(&v, 1024000);
    assert_eq!(channel.config.squelch, -63.);
}

#[test]
fn squelch_latch_and_fade() {
    let mut d = Detector::default();
    let mut v = Vfo {
        squelch: -40.,
        hysteresis: true,
        soft_gate: true,
        ..Default::default()
    };
    let mut check = |db: f32, v: &Vfo| {
        d.level = 10f32.powf(db / 10.);
        d.power = d.level;
        // Exercise the latch separately from the audio lookback.
        d.gate = Default::default();
        d.finish(C::ONE, v, v.adaptive);
        d.ramp
    };
    assert_eq!(check(-41., &v), 0);
    assert_eq!(check(-39., &v), 1);
    assert_eq!(check(-42., &v), 2);
    assert_eq!(check(-44., &v), 1);
    for _ in 0..240 {
        check(-30., &v);
    }
    assert_eq!(check(-90., &v), 239);
    v.muted = true;
    assert_eq!(check(-30., &v), 0);
}
