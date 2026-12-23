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

pub(crate) struct Scanner {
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
    pub fn tune(&mut self, t: &mut Tuning, rate: u32) -> bool {
        self.pending = false;
        crate::engine::select_frequency(t, self.index, self.hz, rate, self.tunable)
    }
    pub fn threshold(&mut self, level: f32) {
        if (ScanRange::MIN_THRESHOLD..=0.).contains(&level) {
            self.range.threshold = level;
        }
    }
    pub fn status(&self) -> &'static str {
        if self.pending || self.elapsed < self.dwell / 4 {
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
        self.range.reverse = reverse;
        self.skip();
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
            if bins[lo..hi].iter().any(|&db| db >= self.range.threshold) {
                break;
            }
            self.hz = self.range.next(self.hz);
            if self.hz == first {
                break;
            }
        }
    }
    pub fn skip(&mut self) {
        self.hz = self.range.next(self.hz);
        self.elapsed = 0;
        self.receiving = false;
        self.until = self.dwell;
        self.pending = true;
    }
    pub fn observe(&mut self, n: usize, level: f32, tone_open: bool) {
        self.elapsed = self.elapsed.saturating_add(n as u64);
        // Ignore the first quarter of a dwell while the channel filter settles.
        self.receiving =
            self.elapsed >= self.dwell / 4 && level >= self.range.threshold && tone_open;
        if self.receiving {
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
