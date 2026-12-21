//! Scan against received sample time. Display latency and queued old meters
//! cannot advance the scanner or hold the next channel open.
use crate::{
    dsp::{Mode, Vfo},
    engine::Tuning,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct ScanRange {
    pub start: u64,
    pub stop: u64,
    pub step: u64,
    pub dwell_ms: u32,
    pub linger_ms: u32,
    pub threshold: f32,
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
        }
    }
}
// A sideband occupies the full bandwidth on one side of the dial, plus
// the 150 Hz carrier guard. Keep the complete passband inside the capture.
fn usable_offset(v: &Vfo, rate: u32) -> Option<u64> {
    let radius = match v.mode {
        Mode::USB | Mode::LSB => u64::from(v.bandwidth) + 150,
        _ => u64::from(v.bandwidth).div_ceil(2),
    };
    (u64::from(rate) / 2).checked_sub(radius)
}
impl ScanRange {
    fn next(self, hz: u64) -> u64 {
        if self.step > self.stop - hz {
            self.start
        } else {
            hz + self.step
        }
    }
    pub fn validate(self, t: &Tuning, index: usize, rate: u32, tunable: bool) -> Result<()> {
        ensure!(
            self.start <= self.stop && self.step > 0,
            "Check scan bounds and step"
        );
        ensure!(
            (100..=60000).contains(&self.dwell_ms)
                && self.linger_ms <= 60000
                && (-150.0..=0.).contains(&self.threshold),
            "Invalid scan timing or threshold"
        );
        let v = t.vfos.get(index).context("Missing scan VFO")?;
        if v.mode == crate::dsp::Mode::NFM && v.ctcss.is_some_and(|t| t > 0) {
            ensure!(
                self.dwell_ms >= 550,
                "Use at least 550 ms dwell for CTCSS squelch"
            );
        }
        let edge = usable_offset(v, rate).context("Channel is wider than input")?;
        if !tunable {
            ensure!(
                self.start.abs_diff(t.center) <= edge && self.stop.abs_diff(t.center) <= edge,
                "Scan range exceeds this input's passband"
            );
        }
        Ok(())
    }
}

pub(crate) struct Scanner {
    range: ScanRange,
    pub index: usize,
    pub hz: u64,
    pub pending: bool,
    dwell: u64,
    linger: u64,
    elapsed: u64,
    until: u64,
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
            index,
            hz: range.start,
            pending: true,
            dwell,
            linger: samples(range.linger_ms),
            elapsed: 0,
            until: dwell,
        })
    }
    pub fn tune(&mut self, t: &mut Tuning, rate: u32) {
        let v = &mut t.vfos[self.index];
        if self.hz.abs_diff(t.center) > usable_offset(v, rate).unwrap_or(0) {
            t.center = self.hz;
            v.offset = 0;
        } else {
            v.offset = (self.hz as i128 - t.center as i128) as i32;
        }
        self.pending = false;
    }
    pub fn skip(&mut self) {
        self.hz = self.range.next(self.hz);
        self.elapsed = 0;
        self.until = self.dwell;
        self.pending = true;
    }
    pub fn observe(&mut self, n: usize, level: f32, tone_open: bool) {
        self.elapsed = self.elapsed.saturating_add(n as u64);
        // Ignore the first quarter of a dwell while the channel filter settles.
        if self.elapsed >= self.dwell / 4 && level >= self.range.threshold && tone_open {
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
    fn signal_holds_then_releases_and_skip_wraps() {
        let mut t = Tuning::default();
        let r = ScanRange {
            start: t.center,
            stop: t.center + 10000,
            step: 10000,
            dwell_ms: 100,
            linger_ms: 200,
            threshold: -40.,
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
