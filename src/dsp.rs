//! Streaming receiver. A VFO retains its filter, oscillator and clock state across input blocks.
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
    pub adaptive: u8,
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
            carrier_agc: false,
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
    pub fn set_mode(&mut self, mode: Mode) {
        if self.mode == mode {
            return;
        }
        self.modes
            .insert(format!("{:?}", self.mode), ModeSettings::capture(self));
        self.mode = mode;
        let saved = self.modes.remove(&format!("{mode:?}")).unwrap_or_else(|| {
            ModeSettings::capture(&Vfo {
                mode,
                bandwidth: mode.bandwidth(),
                ..Default::default()
            })
        });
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

struct Osc {
    value: C,
    step: C,
    count: u16,
}
impl Osc {
    fn new(hz: f32, rate: f32) -> Self {
        Self {
            value: C::ONE,
            step: C::from_polar(1., TAU * hz / rate),
            count: 0,
        }
    }
    fn tick(&mut self) -> C {
        let v = self.value;
        self.value *= self.step;
        self.count += 1;
        if self.count == 1024 {
            self.value /= self.value.norm();
            self.count = 0;
        }
        v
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
        let phases = if input == output * divider { 1 } else { 64 };
        let bank = (0..phases)
            .map(|p| {
                let mut coeff: Vec<_> = (0..taps)
                    .map(|i| {
                        let t = i as f32 - (taps / 2) as f32 + p as f32 / phases as f32;
                        let sinc = if t.abs() < 1e-6 {
                            2. * fc
                        } else {
                            (TAU * fc * t).sin() / (PI * t)
                        };
                        sinc * (0.54 - 0.46 * (TAU * i as f32 / (taps - 1) as f32).cos())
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
            let p = (self.clock * self.bank.len() as u64 / self.output) as usize;
            let mut y = C::ZERO;
            for (&s, &w) in self.history[self.cursor..self.cursor + n]
                .iter()
                .zip(&self.bank[p])
            {
                y += s * w;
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
    deemph: C,
    pilot: C,
    phase: f32,
    blend: f32,
    rds: Option<Box<crate::rds::Decoder>>,
    tone_half: Option<f32>,
}
fn pole(hz: u32) -> f32 {
    let a = TAU * hz as f32 / AUDIO_RATE as f32;
    a / (1. + a)
}
impl Detector {
    fn detect(&mut self, x: C, config: &Vfo, bfo: &mut Osc, rate: f32) -> C {
        self.level += (x.norm_sqr() - self.level) * (60. / rate);
        match config.mode {
            Mode::RAW => x,
            Mode::AM => C::new(x.norm(), 0.),
            Mode::CW | Mode::USB | Mode::LSB | Mode::DSB => C::new((x * bfo.tick()).re, 0.),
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
                    // Quadrature lock-in tracks the 19 kHz pilot. Recreate the 38 kHz
                    // suppressed carrier from twice the pilot phase and blend on lock.
                    let reference = C::from_polar(1., self.phase);
                    self.phase = (self.phase + TAU * 19000. / rate) % TAU;
                    self.pilot += (reference.conj() * audio - self.pilot) * (TAU * 30. / rate);
                    let power = self.pilot.norm_sqr();
                    let target = ((power - 0.0001) * 1500.).clamp(0., 1.);
                    self.blend += (target - self.blend) * (25. / rate);
                    let p = self.pilot * reference;
                    // The pilot is a sine. Its analytic phase is delayed by π/2,
                    // so doubling its phase also flips the subcarrier sign.
                    let carrier = -2. * p.re * p.im / power.max(1e-8);
                    C::new(audio, audio * carrier * 2. * self.blend)
                } else {
                    C::new(audio, 0.)
                }
            }
        }
    }
    fn finish(&mut self, mut x: C, config: &Vfo) -> Frame {
        if config.mode != Mode::RAW {
            self.dc += (x - self.dc) * 0.0039;
            x -= self.dc;
            if matches!(config.mode, Mode::WFM | Mode::NFM) && config.deemphasis > 0 {
                self.deemph += (x - self.deemph) / (1. + 0.048 * config.deemphasis as f32);
                x = self.deemph;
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
                let peak = if config.mode == Mode::AM && config.carrier_agc {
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
                x *= 0.65 / self.envelope.max(0.0065);
            }
        }
        let tone_closed = self.dcs.as_ref().is_some_and(|d| !d.open())
            || config.mode == Mode::NFM
                && !crate::filters::tone_passes(
                    config.ctcss,
                    self.ctcss.as_ref().and_then(|c| c.tone),
                );
        let threshold = config.squelch
            - if self.open && config.hysteresis {
                3.
            } else {
                0.
            };
        self.open = !config.muted
            && !tone_closed
            && (config.squelch <= -120. || self.level >= 10_f32.powf(threshold / 10.));
        self.ramp = gate_gain(self.ramp, self.open, config.soft_gate && !config.muted);
        let g = if self.ramp == 240 {
            config.volume
        } else {
            config.volume * (self.ramp as f32 / 240.)
        };
        [(x.re * g).clamp(-1., 1.), (x.im * g).clamp(-1., 1.)]
    }
}

pub struct Channel {
    tracker: crate::listen::Tracker,
    listener: crate::listen::Listen,
    config: Vfo,
    blanker: Blanker,
    mixer: Osc,
    bfo: Osc,
    coarse: Vec<HalfBand>,
    channel: Resampler,
    narrow_cw: Option<(f32, [C; 4])>,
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
        let taps = match config.mode {
            Mode::CW => 385,
            Mode::USB | Mode::LSB => 255,
            Mode::WFM => 79,
            _ => 127,
        };
        // A newly added or retuned VFO must join the session's audio clock.
        // FM has an integral number of intermediate samples per frame. Split the fractional
        // frame between the channel and audio stages without rounding.
        let mut channel = Resampler::new(sample_rate, div, rate, bw as f32 * 0.5, taps);
        let intermediate = frame_phase * (rate / AUDIO_RATE) as u64;
        channel.clock = intermediate % channel.input;
        let mut audio = match config.mode {
            Mode::WFM => Some(Resampler::new(rate, 1, AUDIO_RATE, 15000., 161)),
            Mode::NFM => Some(Resampler::new(rate, 1, AUDIO_RATE, 3600., 63)),
            _ => None,
        };
        if let Some(filter) = &mut audio {
            filter.clock = (intermediate / channel.input) * AUDIO_RATE as u64;
        }
        Self {
            tracker: Default::default(),
            listener: Default::default(),
            // At 48 kHz the FIR alone cannot resolve a 50 Hz channel.
            // Four cascaded poles give approximately -3 dB at half-width.
            narrow_cw: (config.mode == Mode::CW && bw < 100).then(|| {
                let corner = bw as f32 * 0.5 / (2_f32.powf(0.25) - 1.).sqrt();
                (1. - (-TAU * corner / rate as f32).exp(), [C::default(); 4])
            }),
            config: config.clone(),
            blanker: Blanker::default(),
            mixer: Osc::new(-(config.offset as f32 + shift), sample_rate as f32),
            bfo: Osc::new(
                if config.mode == Mode::CW {
                    config.pitch as f32
                } else {
                    shift
                },
                rate as f32,
            ),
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
            }
            if config.morse_wpm != c.morse_wpm || config.adaptive != c.adaptive {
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
        let v = &self.config;
        let shift = v.offset as f32 + v.mode.shift(v.bandwidth) + delta as f32;
        self.mixer.step = C::from_polar(1., -TAU * shift / self.channel.input as f32);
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
        let Self {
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
            channel.push(x, |mut iq| {
                if let Some((alpha, stages)) = narrow_cw {
                    for stage in stages {
                        *stage += (iq - *stage) * *alpha;
                        iq = *stage;
                    }
                }
                if config.afc && matches!(config.mode, Mode::NFM | Mode::WFM | Mode::AM) {
                    iq = tracker.apply(iq, *rate, config.bandwidth);
                }
                let detected = detector.detect(iq, config, bfo, *rate as f32);
                if let Some(filter) = audio {
                    filter.push(detected, |s| out.push(detector.finish(s, config)));
                } else {
                    out.push(detector.finish(detected, config));
                }
            });
        }
        // At most div - 1 extra input ticks have been processed. Decimation
        // runs only when div * AUDIO_RATE <= sample_rate, so one slot suffices.
        if out.len() > due {
            self.pending = out.pop();
        }
        debug_assert_eq!(out.len(), due);
        if config.mode != Mode::RAW && (config.adaptive != 0 || config.morse_wpm != 0) {
            self.listener.process(
                out,
                config.adaptive,
                if config.mode == Mode::CW {
                    config.morse_wpm
                } else {
                    0
                },
                config.pitch,
            );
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
        for &x in &input[input.len().saturating_sub(n)..] {
            self.history[self.cursor] = x;
            self.cursor = (self.cursor + 1) % n;
        }
    }
    pub fn bins(&mut self) -> Vec<f32> {
        let n = self.buf.len();
        for (i, x) in self.buf.iter_mut().enumerate() {
            *x = self.history[(i + self.cursor) % n] * self.window[i];
        }
        self.fft
            .process_with_scratch(&mut self.buf, &mut self.scratch);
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
/// Phase and FIR history persist between USB/network reads.
pub(crate) struct Tap {
    mixer: Osc,
    stages: Vec<HalfBand>,
    filter: Option<Resampler>,
    pub(crate) offset: i32,
}
impl Tap {
    pub(crate) fn doppler(&mut self, delta: i32, rate: u32) {
        self.mixer.step =
            C::from_polar(1., -TAU * (self.offset as f32 + delta as f32) / rate as f32);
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
        'sample: for &s in input {
            let mut x =
                if self.offset == 0 && self.mixer.step == C::ONE && self.mixer.value == C::ONE {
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
        d.finish(C::ONE, v);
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
