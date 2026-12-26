//! Read existing display counters only. No sample buffering or extra FFT.
use crate::{
    engine::{Display, Health},
    traffic::Board,
};
#[derive(Default)]
pub(crate) struct Monitor {
    pub issue: &'static str,
    last: Health,
    samples: u64,
    pub survey: Survey,
}
pub(crate) fn trouble(
    clips: u64,
    count: u64,
    lost: bool,
    stalled: bool,
    speaker: bool,
) -> &'static str {
    if lost {
        "I/Q loss"
    } else if stalled {
        "Slow input"
    } else if clips > count / 1000 {
        "Near clipping"
    } else if speaker {
        "Audio gaps"
    } else {
        ""
    }
}
impl Monitor {
    pub fn reset(&mut self) {
        let saved = std::mem::take(&mut self.survey.saved);
        *self = Self::default();
        self.survey.saved = saved;
    }
    pub fn update(&mut self, d: &Display, rate: u32, board: Option<&Board>) {
        if rate == 0 {
            return;
        }
        if self.samples > d.samples {
            self.reset();
        }
        let n = d.samples - self.samples;
        if n < u64::from(rate) {
            return;
        }
        let h = d.health;
        let p = self.last;
        self.issue = trouble(
            h.clipped.saturating_sub(p.clipped),
            n,
            h.lost_iq > p.lost_iq,
            h.stalls > p.stalls,
            h.dropped_audio > p.dropped_audio || h.missing_audio > p.missing_audio,
        );
        self.last = h;
        self.samples = d.samples;
        if self.survey.running() {
            let hz = d.channel_hz.first().copied().flatten().unwrap_or(d.center);
            let level = d
                .levels
                .first()
                .copied()
                .filter(|v| v.is_finite())
                .unwrap_or(-140.);
            self.survey.observe(
                hz,
                d.samples * 1000 / u64::from(rate),
                level,
                board.map_or(0, Board::reports_seen),
                board.and_then(Board::extent),
            );
        }
    }
}
#[derive(Default)]
pub(crate) struct Survey {
    slot: Option<usize>,
    start: Option<(u64, u64, u64)>,
    saved: [String; 2],
    level: f64,
    n: u32,
    far: Option<f64>,
    elapsed: u64,
    changed: bool,
}
impl Survey {
    pub fn begin(&mut self, i: usize) {
        let saved = std::mem::take(&mut self.saved);
        *self = Self {
            saved,
            slot: (i < 2).then_some(i),
            ..Default::default()
        };
    }
    pub fn running(&self) -> bool {
        self.slot.is_some()
    }
    fn observe(&mut self, hz: u64, now: u64, db: f32, total: u64, range: Option<f64>) {
        let Some(i) = self.slot else { return };
        let (freq, ms, base) = *self.start.get_or_insert((hz, now, total));
        if freq != hz || total < base || now < ms {
            self.changed = true;
            self.slot = None;
            return;
        }
        self.level += f64::from(db);
        self.n += 1;
        if let Some(n) = range {
            self.far = Some(self.far.unwrap_or(0.).max(n));
        }
        self.elapsed = now - ms;
        if self.elapsed >= 30000 {
            let dist = self
                .far
                .map_or_else(String::new, |r| format!("   {r:.1} NM max"));
            self.saved[i] = format!(
                "{}  {:.6} MHz   {:.1} dBFS mean   {} reports in {:.1} s{dist}",
                ["A", "B"][i],
                freq as f64 / 1e6,
                self.level / f64::from(self.n),
                total - base,
                self.elapsed as f64 / 1000.
            );
            self.slot = None;
        }
    }
    pub fn summary(&self) -> String {
        let mut rows = self
            .saved
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>();
        if let Some(i) = self.slot {
            rows.push(format!(
                "Measuring {}   {} / 30 s",
                ["A", "B"][i],
                self.elapsed / 1000
            ));
        }
        if self.changed {
            rows.push("Measurement stopped after a tuning or decoder change".into())
        }
        rows.join("\n")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_same_channel_and_ignore_old_losses() {
        assert_eq!(trouble(1, 1000, false, false, false), "");
        assert_eq!(trouble(2, 1000, false, false, false), "Near clipping");
        assert_eq!(trouble(0, 0, true, true, false), "I/Q loss");
        let mut m = Monitor::default();
        m.survey.begin(0);
        for i in 0..=30 {
            m.survey
                .observe(99900000, 1000 * i, -28., i + 10, Some(i as f64));
        }
        assert!(!m.survey.running());
        m.reset();
        assert!(
            m.survey
                .summary()
                .contains("30 reports in 30.0 s   30.0 NM")
        );
        m.survey.begin(1);
        m.survey.observe(100, 0, -40., 0, None);
        m.survey.observe(200, 1, -40., 0, None);
        assert!(m.survey.changed && !m.survey.running());
    }
}
