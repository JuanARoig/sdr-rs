//! Scan against received sample time. Display latency and queued old meters
//! cannot advance the scanner or hold the next channel open.
use crate::engine::Tuning;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

/// A queued meter and its decoded station belong to the dial that produced them.
#[cfg(any(feature = "gui", test))]
pub(crate) fn current_sample(measured: Option<u64>, dial: u64) -> bool {
    measured == Some(dial)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct ScanRange {
    pub adaptive: bool,
    pub start: u64,
    pub stop: u64,
    pub step: u64,
    pub dwell_ms: u32,
    pub linger_ms: u32,
    pub threshold: f32,
    pub reverse: bool,
    pub fft_search: bool,
    pub passband_pct: u8,
}
impl Default for ScanRange {
    fn default() -> Self {
        Self {
            start: 88_100_000,
            stop: 107_900_000,
            step: 200_000,
            adaptive: false,
            dwell_ms: 450,
            linger_ms: 1000,
            threshold: -45.,
            reverse: false,
            fft_search: false,
            passband_pct: 80,
        }
    }
}
fn inside(hz: u64, center: u64, limits: (i64, i64)) -> bool {
    (i128::from(limits.0)..=i128::from(limits.1)).contains(&(i128::from(hz) - i128::from(center)))
}
impl ScanRange {
    pub const MIN_THRESHOLD: f32 = -150.;
    fn last(self) -> u64 {
        self.stop - (self.stop - self.start) % self.step
    }
    fn next(self, hz: u64) -> u64 {
        if self.reverse {
            if hz - self.start < self.step {
                self.last()
            } else {
                hz - self.step
            }
        } else if self.step > self.stop - hz {
            self.start
        } else {
            hz + self.step
        }
    }
    pub fn validate(self, t: &Tuning, index: usize, rate: u32, tunable: bool) -> Result<()> {
        ensure!(
            self.start <= self.stop && self.step > 0 && (1..=100).contains(&self.passband_pct),
            "Check scan bounds and step"
        );
        ensure!(
            (100..=60000).contains(&self.dwell_ms)
                && self.linger_ms <= 60000
                && (Self::MIN_THRESHOLD..=0.).contains(&self.threshold),
            "Invalid scan timing or threshold"
        );
        let v = t.vfos.get(index).context("Missing scan VFO")?;
        if v.mode == crate::dsp::Mode::NFM && v.ctcss.is_some_and(|t| t > 0) {
            ensure!(
                self.dwell_ms >= 550,
                "Use at least 550 ms dwell for CTCSS squelch"
            );
        }
        ensure!(
            v.mode != crate::dsp::Mode::NFM || v.dcs.is_none() || self.dwell_ms >= 400,
            "Use at least 400 ms dwell for DCS"
        );
        let limits = v.dial_limits(rate).context("Channel is wider than input")?;
        if !tunable {
            ensure!(
                inside(self.start, t.center, limits) && inside(self.last(), t.center, limits),
                "Scan range exceeds this input's passband"
            );
        }
        Ok(())
    }
}

/// Estimate full-band white noise power. A Hann bin has 1.5 bins of equivalent
/// noise bandwidth and the median exponential power is ln(2) times its mean.
#[derive(Default)]
pub(crate) struct Noise {
    pub density: Option<f32>,
    ticks: u64,
    probe: Option<crate::dsp::Spectrum>,
    guard: Option<f32>,
    carry: Option<f32>,
}

const PROBE_BINS: usize = 256;

fn full_band(median: f32, bins: usize) -> f32 {
    median + 10. * (bins as f32 / (1.5 * std::f32::consts::LN_2)).log10()
}

// Ignore ordinary median jitter. A broad rise must protect the current
// block, before the channel detector can mistake it for a transmission.
pub(crate) fn guarded_density(slow: f32, peak: f32, carry: f32, elapsed_ms: f32) -> (f32, f32) {
    // The maximum of several short-window medians skews high. Reserve
    // 1 dB of the normal 8 dB margin to avoid delaying weak AM attacks.
    let current = if peak >= slow + 3. { peak - 1. } else { slow };
    let gate = current.max(carry);
    (gate, current.max(gate - elapsed_ms))
}

impl Noise {
    pub fn guard_block(&mut self, iq: &[rustfft::num_complex::Complex32], rate: u32) {
        let probe = self
            .probe
            .get_or_insert_with(|| crate::dsp::Spectrum::new(PROBE_BINS));
        let mut peak = f32::NEG_INFINITY;
        // Use samples already in this read. One probe per millisecond,
        // shared by all automatic channels, including the entire group.
        for part in iq.chunks((rate as usize / 1000).max(PROBE_BINS)) {
            probe.feed(part);
            if probe.ready() {
                peak = peak.max(probe.median_power_db());
            }
        }
        let Some(slow) = self.density else { return };
        let peak = full_band(peak, PROBE_BINS);
        // Channel power falls more slowly than the RF input. Keep a new
        // peak through the next block, then release by 1 dB per ms.
        let elapsed = 1000. * iq.len() as f32 / rate.max(1) as f32;
        let (gate, carry) = guarded_density(slow, peak, self.carry.unwrap_or(slow), elapsed);
        self.guard = Some(gate);
        self.carry = (carry > slow).then_some(carry);
    }

    pub fn clear_guard(&mut self) {
        self.probe = None;
        self.guard = None;
        self.carry = None;
    }

    pub fn due(&mut self, n: usize, rate: u32) -> bool {
        self.ticks += n as u64;
        if self.density.is_some() && self.ticks < u64::from(rate) / 10 {
            return false;
        }
        self.ticks = 0;
        true
    }
    pub fn observe(&mut self, mut bins: Vec<f32>) {
        let n = bins.len();
        if n == 0 {
            return;
        }
        let middle = *bins.select_nth_unstable_by(n / 2, f32::total_cmp).1;
        let db = full_band(middle, n);
        if db.is_finite() {
            self.density = Some(self.density.map_or(db, |prev| prev + 0.20 * (db - prev)));
        }
    }
    pub fn threshold(&self, bw: u32, rate: u32) -> f32 {
        self.guard.or(self.density).map_or(0., |noise| {
            (noise + 10. * (bw.max(1) as f32 / rate.max(1) as f32).log10() + 8.).clamp(-119., 0.)
        })
    }
}
#[derive(Default)]
struct Weather {
    power: f64,
    count: u64,
    best: Option<(u64, f64)>,
    done: bool,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Observation {
    pub hz: u64,
    pub end_ms: u64,
    pub samples: u64,
    pub busy: u64,
}
pub(crate) struct Scanner {
    measured: Observation,
    held: bool,
    blocked: std::collections::BTreeSet<u64>,
    weather: Option<Weather>,
    bookmarks: Vec<(u64, crate::dsp::Mode)>,
    position: usize,
    hold_limit: u64,
    avoid: std::collections::VecDeque<u64>,
    range: ScanRange,
    tunable: bool,
    pub index: usize,
    pub hz: u64,
    pub pending: bool,
    dwell: u64,
    linger: u64,
    elapsed: u64,
    until: u64,
    receiving: bool,
}
pub(crate) fn leave_carrier(adaptive: bool, receiving: bool, elapsed: u64, limit: u64) -> bool {
    adaptive && receiving && elapsed >= limit
}
pub(crate) fn settled(n: u64, dwell: u64, elapsed: u64) -> u64 {
    n.saturating_sub((dwell / 4).saturating_sub(elapsed))
}

impl Scanner {
    pub fn new(
        range: ScanRange,
        index: usize,
        rate: u32,
        t: &Tuning,
        tunable: bool,
    ) -> Result<Self> {
        range.validate(t, index, rate, tunable)?;
        let samples = |ms: u32| (u64::from(ms) * u64::from(rate)).div_ceil(1000);
        let dwell = samples(range.dwell_ms);
        Ok(Self {
            measured: Observation::default(),
            held: false,
            blocked: Default::default(),
            weather: None,
            bookmarks: vec![],
            position: 0,
            hold_limit: samples(15_000).max(dwell.saturating_mul(2)),
            avoid: Default::default(),
            range,
            tunable,
            index,
            hz: if range.reverse {
                range.last()
            } else {
                range.start
            },
            pending: true,
            dwell,
            linger: samples(range.linger_ms),
            elapsed: 0,
            until: dwell,
            receiving: false,
        })
    }
    pub fn bookmarks(
        items: Vec<(u64, crate::dsp::Mode)>,
        threshold: f32,
        adaptive: bool,
        rate: u32,
        t: &Tuning,
        tunable: bool,
    ) -> Result<Self> {
        let first = items.first().context("Save a bookmark first")?.0;
        let range = ScanRange {
            start: first,
            stop: first,
            threshold,
            adaptive,
            ..Default::default()
        };
        let mut scan = Self::new(range, 0, rate, t, tunable)?;
        let mut check = t.clone();
        for &(hz, mode) in &items {
            check.vfos[0].set_mode(mode);
            ensure!(
                crate::engine::select_frequency(&mut check, 0, hz, rate, tunable),
                "Bookmark outside capture"
            );
        }
        scan.bookmarks = items;
        Ok(scan)
    }
    pub fn weather(index: usize, rate: u32, t: &Tuning, tunable: bool) -> Result<Self> {
        let mut check = t.clone();
        let v = check.vfos.get_mut(index).context("Missing VFO")?;
        v.set_mode(crate::dsp::Mode::NFM);
        v.ctcss = None;
        v.dcs = None;
        v.bandwidth = 12500;
        let mut s = Self::new(
            ScanRange {
                start: 162400000,
                stop: 162550000,
                step: 25000,
                dwell_ms: 400,
                ..Default::default()
            },
            index,
            rate,
            &check,
            tunable,
        )?;
        s.weather = Some(Weather::default());
        Ok(s)
    }
    pub fn done(&self) -> bool {
        self.weather.as_ref().is_some_and(|w| w.done)
    }
    pub fn hold(&mut self, h: bool) {
        self.held = h
    }
    pub fn exclude(&mut self, items: Vec<u64>) -> bool {
        if self.weather.is_some() {
            return true;
        }
        self.blocked = items.into_iter().collect();
        if self.blocked.contains(&self.hz) {
            self.skip()
        }
        !self.blocked.contains(&self.hz)
    }
    pub fn tune(&mut self, t: &mut Tuning, rate: u32) -> bool {
        if self.weather.is_some() {
            let v = &mut t.vfos[self.index];
            v.set_mode(crate::dsp::Mode::NFM);
            v.ctcss = None;
            v.dcs = None;
            v.bandwidth = 12500;
        }
        if let Some((_, mode)) = self.bookmarks.get(self.position) {
            t.vfos[self.index].set_mode(*mode);
        }
        self.pending = false;
        crate::engine::select_frequency(t, self.index, self.hz, rate, self.tunable)
    }
    pub fn threshold(&mut self, level: f32) {
        if (ScanRange::MIN_THRESHOLD..=0.).contains(&level) {
            self.range.threshold = level;
        }
    }
    pub fn status(&self) -> &'static str {
        if self.held {
            "Holding"
        } else if self.weather.is_some() {
            "Weather"
        } else if self.pending || self.elapsed < self.dwell / 4 {
            "Tuning"
        } else if self.receiving {
            "Receiving"
        } else if self.until > self.dwell {
            "Lingering"
        } else {
            "Scanning"
        }
    }
    pub fn direction(&mut self, reverse: bool) {
        if self.weather.is_some() {
            return;
        }
        self.range.reverse = reverse;
        self.skip();
    }
    pub fn uses_fft(&self) -> bool {
        self.range.fft_search
    }
    pub fn adaptive(&self) -> bool {
        self.range.adaptive
    }
    pub fn learn(&mut self, threshold: f32) {
        self.range.threshold = threshold.max(ScanRange::MIN_THRESHOLD);
    }
    pub fn wants_fft(&self) -> bool {
        self.range.fft_search && self.pending
    }
    /// Examine only grid points whose whole passband is in this capture.
    /// Bound work even for excessively dense grids or very wide channels.
    pub fn search(&mut self, bins: &[f32], t: &Tuning, rate: u32) {
        let v = &t.vfos[self.index];
        let Some(limits) = v.dial_limits(rate) else {
            return;
        };
        if bins.is_empty() || rate == 0 {
            return;
        }
        let scale = bins.len() as f64 / rate as f64;
        let radius =
            (v.bandwidth as f64 * self.range.passband_pct as f64 * 0.005 * scale).ceil() as usize;
        let mut budget = bins.len().saturating_mul(3);
        let first = self.hz;
        while inside(self.hz, t.center, limits) {
            let offset =
                (self.hz as i128 - t.center as i128) as f64 + v.mode.shift(v.bandwidth) as f64;
            let index = (bins.len() as f64 / 2. + offset * scale).round() as usize;
            let lo = index.saturating_sub(radius).min(bins.len());
            let hi = index.saturating_add(radius + 1).min(bins.len());
            if hi <= lo || budget < hi - lo {
                break;
            }
            budget -= hi - lo;
            let band = &bins[lo..hi];
            let detected = if self.range.adaptive {
                // The learned threshold describes integrated power, not a single bin.
                let power: f32 = band.iter().map(|&db| 10f32.powf(db / 10.)).sum();
                power >= 1.5 * 10f32.powf(self.range.threshold / 10.)
            } else {
                band.iter().any(|&db| db >= self.range.threshold)
            };
            if detected {
                break;
            }
            self.hz = self.range.next(self.hz);
            self.skip_avoided();
            if self.hz == first {
                break;
            }
        }
    }
    fn advance(&mut self) {
        if self.bookmarks.is_empty() {
            self.hz = self.range.next(self.hz);
        } else {
            self.position = if self.range.reverse {
                (self.position + self.bookmarks.len() - 1) % self.bookmarks.len()
            } else {
                (self.position + 1) % self.bookmarks.len()
            };
            self.hz = self.bookmarks[self.position].0;
        }
    }
    // Both dwell and FFT steps must consume the same one-sweep exclusions.
    fn skip_avoided(&mut self) {
        let bound = if self.bookmarks.is_empty() {
            self.blocked.len() + 1
        } else {
            self.bookmarks.len()
        };
        for _ in 0..=self.avoid.len() {
            for _ in 0..bound {
                if !self.blocked.contains(&self.hz) {
                    break;
                }
                self.advance();
            }
            let Some(i) = self.avoid.iter().position(|h| *h == self.hz) else {
                break;
            };
            self.avoid.remove(i);
            self.advance();
        }
    }
    pub fn skip(&mut self) {
        if self.weather.is_some() {
            return;
        }
        self.advance();
        self.skip_avoided();
        self.elapsed = 0;
        self.receiving = false;
        self.until = self.dwell;
        self.pending = true;
    }
    // Count only the time actually sampled at this frequency after settling.
    pub fn sample(
        &mut self,
        n: usize,
        level: f32,
        open: bool,
        rate: u32,
        total: u64,
    ) -> Option<Observation> {
        if self.weather.is_some() || self.held || self.pending || !level.is_finite() {
            return None;
        }
        let take = settled(n as u64, self.dwell, self.elapsed);
        let previous = (self.measured.samples > 0 && self.measured.hz != self.hz)
            .then(|| std::mem::take(&mut self.measured));
        let s = &mut self.measured;
        s.hz = self.hz;
        s.samples += take;
        if open && level >= self.range.threshold {
            s.busy += take;
        }
        s.end_ms = total.saturating_mul(1000) / u64::from(rate);
        previous.or_else(|| {
            (s.samples > 0
                && (s.samples >= u64::from(rate) / 5
                    || self.elapsed + n as u64 >= self.until
                        && (!open || level < self.range.threshold)))
                .then(|| std::mem::take(s))
        })
    }
    pub fn observe(&mut self, n: usize, level: f32, tone_open: bool) {
        if self.held {
            return;
        }
        self.elapsed = self.elapsed.saturating_add(n as u64);
        if let Some(w) = &mut self.weather {
            if self.elapsed >= self.dwell / 4 && level.is_finite() {
                w.power += 10f64.powf(level as f64 / 10.) * n as f64;
                w.count += n as u64;
            }
            if self.elapsed >= self.dwell {
                let power = w.power / w.count.max(1) as f64;
                if w.best.is_none_or(|(_, old)| power > old) {
                    w.best = Some((self.hz, power))
                }
                if self.hz == self.range.stop {
                    self.hz = w.best.unwrap().0;
                    w.done = true
                } else {
                    self.hz = self.range.next(self.hz)
                }
                self.pending = true;
                self.elapsed = 0;
                w.power = 0.;
                w.count = 0;
            }
            return;
        }
        // Ignore the first quarter of a dwell while the channel filter settles.
        self.receiving =
            self.elapsed >= self.dwell / 4 && level >= self.range.threshold && tone_open;
        if leave_carrier(
            self.range.adaptive,
            self.receiving,
            self.elapsed,
            self.hold_limit,
        ) {
            if self.avoid.len() == 32 {
                self.avoid.pop_front();
            }
            self.avoid.push_back(self.hz);
            self.skip();
        } else if self.receiving {
            self.until = self.dwell.max(self.elapsed.saturating_add(self.linger));
        } else if self.elapsed >= self.until {
            self.skip();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_wrap_without_overflow_and_fixed_inputs_reject_off_band() {
        let r = ScanRange {
            start: u64::MAX - 10,
            stop: u64::MAX,
            step: 6,
            ..Default::default()
        };
        assert_eq!(r.next(r.start), u64::MAX - 4);
        assert_eq!(r.next(u64::MAX - 4), r.start);
        let t = Tuning::default();
        assert!(r.validate(&t, 0, 48000, false).is_err());
        assert!(
            ScanRange { step: 0, ..r }
                .validate(&t, 0, 48000, true)
                .is_err()
        );
        assert!(
            ScanRange { stop: 0, ..r }
                .validate(&t, 0, 48000, true)
                .is_err()
        );
    }
    #[test]
    fn reverse_grid_and_fft_skip() {
        let mut t = Tuning::default();
        t.vfos[0].bandwidth = 2000;
        let r = ScanRange {
            start: t.center - 20000,
            stop: t.center + 23000,
            step: 10000,
            reverse: true,
            fft_search: true,
            ..Default::default()
        };
        let mut s = Scanner::new(r, 0, 64000, &t, false).unwrap();
        assert_eq!(s.hz, t.center + 20000);
        let mut bins = [-100.; 64];
        bins[22] = -20.;
        s.search(&bins, &t, 64000);
        assert_eq!(s.hz, t.center - 10000);
        s.skip();
        s.skip();
        assert_eq!(s.hz, t.center + 20000);
        s.direction(false);
        assert_eq!(s.hz, r.start);
        s.search(&bins, &t, 64000);
        assert_eq!(s.hz, t.center - 10000);
    }
    #[test]
    fn occupancy_excludes_settling_and_closed_tone_gate() {
        let mut t = Tuning::default();
        let r = ScanRange {
            start: t.center,
            stop: t.center + 10000,
            step: 10000,
            dwell_ms: 100,
            threshold: -40.,
            ..Default::default()
        };
        let mut s = Scanner::new(r, 0, 48000, &t, false).unwrap();
        assert!(s.sample(1000, -10., true, 48000, 1000).is_none());
        s.tune(&mut t, 48000);
        assert!(s.sample(2400, -10., true, 48000, 2400).is_none());
        s.observe(2400, -10., true);
        let o = s.sample(12000, -10., false, 48000, 14400).unwrap();
        assert_eq!(
            (o.hz, o.samples, o.busy, o.end_ms),
            (t.center, 13200, 1200, 300)
        );
    }
    #[test]
    fn signal_holds_then_releases_and_skip_wraps() {
        let mut t = Tuning::default();
        let r = ScanRange {
            start: t.center,
            stop: t.center + 10000,
            step: 10000,
            dwell_ms: 100,
            linger_ms: 200,
            threshold: -40.,
            ..Default::default()
        };
        let mut s = Scanner::new(r, 0, 48000, &t, false).unwrap();
        s.tune(&mut t, 48000);
        s.observe(4800, -10., true);
        s.observe(9599, -90., true);
        assert!(!s.pending);
        s.observe(1, -90., true);
        assert_eq!(s.hz, r.stop);
        s.tune(&mut t, 48000);
        assert_eq!(t.vfos[0].offset, 10000);
        s.observe(4800, -10., false);
        assert_eq!(s.hz, r.start);
    }
}

#[test]
fn sideband_limits_are_shared_by_scan_search_and_tuning() {
    use crate::dsp::Mode;
    for (mode, left, right) in [(Mode::USB, -24000, 21150), (Mode::LSB, -21150, 24000)] {
        let mut t = Tuning::default();
        t.vfos[0].mode = mode;
        t.vfos[0].bandwidth = 2700;
        let center = t.center;
        for delta in [left - 1, left, left + 1, right - 1, right, right + 1] {
            let hz = center.checked_add_signed(delta).unwrap();
            let plan = ScanRange {
                start: hz,
                stop: hz,
                step: 1,
                ..Default::default()
            };
            assert_eq!(
                plan.validate(&t, 0, 48000, false).is_ok(),
                (left..=right).contains(&delta)
            );
        }
        let reverse = mode == Mode::LSB;
        let plan = ScanRange {
            start: center.checked_add_signed(left).unwrap(),
            stop: center.checked_add_signed(right).unwrap(),
            step: 150,
            fft_search: true,
            reverse,
            ..Default::default()
        };
        let mut scan = Scanner::new(plan, 0, 48000, &t, false).unwrap();
        let mut bins = [-100.; 480];
        bins[240] = -10.;
        scan.search(&bins, &t, 48000);
        assert_ne!(scan.hz, if reverse { plan.last() } else { plan.start });
        assert!(scan.tune(&mut t, 48000));
        assert_eq!(t.center, center);
        assert!(t.vfos[0].in_capture(48000));
    }
}

#[test]
fn changing_threshold_does_not_retune() {
    let mut t = Tuning::default();
    let range = ScanRange {
        start: t.center,
        stop: t.center + 10000,
        step: 10000,
        dwell_ms: 100,
        linger_ms: 200,
        threshold: -40.,
        ..Default::default()
    };
    let mut scan = Scanner::new(range, 0, 48000, &t, false).unwrap();
    scan.tune(&mut t, 48000);
    scan.observe(1500, -50., true);
    assert_eq!(scan.status(), "Scanning");
    scan.threshold(-55.);
    scan.observe(120, -50., true);
    assert_eq!(scan.status(), "Receiving");
    scan.threshold(-20.);
    scan.observe(120, -50., true);
    assert_eq!(scan.status(), "Lingering");
    assert_eq!(scan.hz, range.start);
    scan.direction(true);
    assert_eq!(scan.status(), "Tuning");
}

#[test]
fn broadband_guard_tracks_steps_and_releases_without_changing_the_scanner_estimate() {
    use rustfft::num_complex::Complex32 as C;
    let mut floor = Noise::default();
    floor.observe(vec![-90.; 4096]);
    let base = floor.density.unwrap();
    let before = floor.threshold(10000, 1024000);
    let mut rng = 32u32;
    let mut sample = || {
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        (rng as i32 as f32) / (i32::MAX as f32)
    };
    let loud = (0..10240)
        .map(|_| C::new(sample(), sample()) * 0.05)
        .collect::<Vec<_>>();
    floor.guard_block(&loud, 1024000);
    let high = floor.threshold(10000, 1024000);
    assert!(high > before + 20.);
    let tone = (0..10240)
        .map(|i| C::from_polar(0.25, i as f32 * std::f32::consts::FRAC_PI_2))
        .collect::<Vec<_>>();
    for _ in 0..6 {
        floor.guard_block(&tone, 1024000);
    }
    assert_eq!(floor.threshold(10000, 1024000), before);
    assert_eq!(floor.density, Some(base));
    floor.guard_block(&loud, 1024000);
    floor.clear_guard();
    assert_eq!(floor.threshold(10000, 1024000), before);
}

#[test]
fn learned_floor_and_bounded_carrier_skip() -> Result<()> {
    let mut noise = Noise::default();
    let mut bins = vec![-90.; 4096];
    bins[0] = 0.;
    noise.observe(bins);
    let db = noise.threshold(16000, 1024000);
    assert!((-65.0..-63.0).contains(&db), "{db}");
    let t = Tuning::default();
    let mut range = ScanRange {
        start: t.center,
        stop: t.center + 20000,
        step: 10000,
        ..Default::default()
    };
    assert!(!range.adaptive);
    let mut normal = Scanner::new(range, 0, 1024000, &t, false)?;
    normal.observe(1024000 * 20, -15., true);
    assert_eq!(normal.hz, t.center);
    range.adaptive = true;
    let mut scan = Scanner::new(range, 0, 1024000, &t, false)?;
    scan.learn(db);
    scan.observe(1024000 * 15, -15., true);
    assert_eq!(scan.hz, t.center + 10000);
    scan.skip();
    scan.skip();
    assert_eq!(scan.hz, t.center + 10000);
    scan.skip();
    scan.skip();
    assert_eq!(scan.hz, t.center);
    Ok(())
}
#[test]
fn fft_respects_carrier_exclusion_for_one_sweep() -> Result<()> {
    for reverse in [false, true] {
        let mut t = Tuning::default();
        t.vfos[0].bandwidth = 2000;
        let range = ScanRange {
            start: t.center - 10000,
            stop: t.center + 10000,
            step: 10000,
            adaptive: true,
            fft_search: true,
            reverse,
            ..Default::default()
        };
        let mut scan = Scanner::new(range, 0, 64000, &t, false)?;
        let carrier = scan.hz;
        assert!(scan.tune(&mut t, 64000));
        scan.observe(15 * 64000, -10., true);
        assert!(scan.wants_fft());
        let mut bins = [-100.; 64];
        bins[if reverse { 42 } else { 22 }] = -20.;
        scan.search(&bins, &t, 64000);
        assert_eq!(scan.hz, t.center);
        assert!(scan.avoid.is_empty());
        scan.skip();
        scan.search(&bins, &t, 64000);
        assert_eq!(scan.hz, carrier);
    }
    Ok(())
}

#[test]
fn bookmark_scan_wraps_in_order_and_changes_mode() -> Result<()> {
    use crate::dsp::Mode;
    let mut t = Tuning::default();
    let hz = t.center;
    let mut s = Scanner::bookmarks(
        vec![(hz, Mode::WFM), (hz + 10000, Mode::AM)],
        -45.,
        false,
        1024000,
        &t,
        false,
    )?;
    for mode in [Mode::WFM, Mode::AM, Mode::WFM] {
        assert!(s.tune(&mut t, 1024000));
        assert_eq!(t.vfos[0].mode, mode);
        s.skip();
    }
    assert!(Scanner::bookmarks(vec![], -45., false, 1024000, &t, false).is_err());
    Ok(())
}

#[test]
fn weather_selects_the_best_settled_channel() {
    let mut t = Tuning::default();
    let mut s = Scanner::weather(0, 1024000, &t, true).unwrap();
    for i in 0..7 {
        assert_eq!(s.hz, 162400000 + i * 25000);
        assert!(s.tune(&mut t, 1024000));
        s.observe(1024, 0., true);
        s.observe(409600, if i == 3 { -28. } else { -60. }, true);
    }
    assert!(s.done());
    assert_eq!(s.hz, 162475000);
    assert!(s.tune(&mut t, 1024000));
    assert_eq!(t.vfos[0].mode, crate::dsp::Mode::NFM);
}
#[test]
fn hold_and_exclude() {
    let r = ScanRange {
        start: 100000000,
        stop: 100002000,
        step: 1000,
        ..Default::default()
    };
    let mut s = Scanner::new(r, 0, 1024000, &Tuning::default(), true).unwrap();
    s.hold(true);
    s.observe(1024000, -120., true);
    assert_eq!(s.hz, r.start);
    assert!(s.exclude(vec![r.start, r.start + 1000]));
    assert_eq!(s.hz, r.stop);
    s.hold(false);
    s.observe(1024000, -120., true);
    assert_eq!(s.hz, r.stop);
    assert!(!s.exclude(vec![r.start, r.start + 1000, r.stop]));
}

/// Pick a local maximum within 5 kHz only if it stands above the local floor.
pub fn peak_snap(bins: &[f32], rate: u32, offset: i32) -> i32 {
    if bins.len() < 5 || rate == 0 {
        return offset;
    }
    let width = rate as f64 / bins.len() as f64;
    let mid = bins.len() as f64 * 0.5;
    let at = mid + offset as f64 / width;
    if !(0.0..bins.len() as f64).contains(&at) {
        return offset;
    }
    let radius = (5000. / width).ceil() as usize;
    let a = (at as usize).saturating_sub(radius).max(1);
    let z = (at as usize + radius + 2).min(bins.len() - 1);
    if z <= a {
        return offset;
    }
    let mut best = None;
    let mut sum = 0.;
    for i in a..z {
        let b = bins[i];
        sum += b;
        if (at - i as f64).abs() * width <= 5000.
            && b > bins[i - 1]
            && b >= bins[i + 1]
            && best.is_none_or(|j| b > bins[j])
        {
            best = Some(i)
        }
    }
    if let Some(i) = best
        && bins[i] >= sum / (z - a) as f32 + 6.
    {
        return ((i as f64 - mid) * width).round() as i32;
    }
    offset
}
#[test]
fn snap_requires_a_nearby_signal() {
    let mut bins = [-90.; 128];
    assert_eq!(peak_snap(&bins, 128000, 1200), 1200);
    bins[66] = -42.;
    bins[71] = -10.;
    assert_eq!(peak_snap(&bins, 128000, 1200), 2000);
    assert_eq!(peak_snap(&bins, 128000, -4000), -4000);
}
