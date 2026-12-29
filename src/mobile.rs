//! Small, sample-clocked policies for live USB receivers.
use crate::source::{Direct, Input, SourceConfig};

#[cfg(any(test, feature = "audio"))]
pub(crate) fn stable_reserve(ceiling: usize, target: usize, minimum: usize) -> usize {
    let floor = ceiling * 2 / 3;
    let spare = minimum.saturating_sub(ceiling / 3);
    target.saturating_sub(spare.min(ceiling / 20)).max(floor)
}

#[derive(Default)]
#[cfg(any(
    test,
    target_os = "ios",
    all(
        feature = "rtl",
        any(
            target_os = "android",
            target_os = "macos",
            target_os = "linux",
            target_os = "windows"
        )
    )
))]
pub(crate) struct Recovery {
    remaining: u32,
}

#[cfg(any(
    test,
    target_os = "ios",
    all(
        feature = "rtl",
        any(
            target_os = "android",
            target_os = "macos",
            target_os = "linux",
            target_os = "windows"
        )
    )
))]
impl Recovery {
    /// A few good transfers must not turn a persistent stall into a retry loop.
    pub(crate) fn request(&mut self, rate: u32) -> bool {
        if self.remaining != 0 {
            return false;
        }
        self.remaining = rate.max(1);
        true
    }
    pub(crate) fn received(&mut self, n: usize) {
        self.remaining = self
            .remaining
            .saturating_sub(n.try_into().unwrap_or(u32::MAX));
    }
}

#[derive(Default)]
pub(crate) struct Gain {
    samples: u64,
    rails: u64,
    energy: f64,
    hot: u8,
    weak: u8,
    limit: Option<u16>,
    settling: bool,
    failed: bool,
}

pub(crate) fn enabled(c: &SourceConfig) -> bool {
    c.kind == Input::Rtl && c.gain.is_none() && !c.digital_agc && c.direct == Direct::Off
}

// Nominal requests in tenths of a dB. RTLBridge and the Rust driver round
// these to their respective hardware steps.
pub(crate) fn limit(current: Option<u16>, severe: bool) -> u16 {
    match current {
        // Hardware Auto has no known starting point. The first cut can
        // already be large, especially on a strong narrow carrier.
        None => 144,
        Some(x) if x > 197 && !severe => 197,
        Some(x) if x > 144 && !severe => 144,
        Some(x) if x > 77 => 77,
        Some(_) => 0,
    }
}

pub(crate) fn release(current: Option<u16>, faded: bool) -> Option<u16> {
    if faded {
        return None;
    }
    match current {
        Some(x) if x < 77 => Some(77),
        Some(x) if x < 144 => Some(144),
        Some(x) if x < 197 => Some(197),
        Some(x) if x < 254 => Some(254),
        _ => None,
    }
}

// Rail hits and mean I² + Q², both in millionths of full scale. Brief
// impulses in a quiet passband must not turn down a burst receiver.
pub(crate) fn pressure(rails: u64, power: u64) -> (bool, bool, bool, bool) {
    let severe = rails >= 10_000;
    // A few dozen peaks per million are normal in a wide noise floor.
    // Even a loud passband needs evidence of clipping before we intervene.
    let hot = severe || (rails >= 100 && power >= 160_000) || (rails >= 250 && power >= 40_000);
    (hot, severe, !hot && power < 8_000, power < 100)
}

impl Gain {
    pub(crate) fn setting(&self) -> Option<f32> {
        self.limit.map(|db| f32::from(db) / 10.)
    }

    // A rejected USB command should not cause repeated writes or warnings.
    pub(crate) fn suspend(&mut self) {
        *self = Self {
            failed: true,
            ..Self::default()
        };
    }

    pub(crate) fn observe(
        &mut self,
        rate: u32,
        iq: &[rustfft::num_complex::Complex32],
    ) -> Option<Option<f32>> {
        if self.failed || iq.is_empty() {
            return None;
        }
        if !self.settling {
            for x in iq {
                self.rails += u64::from(x.re.abs() >= 0.99 || x.im.abs() >= 0.99);
                self.energy += f64::from(x.norm_sqr());
            }
        }
        self.samples += iq.len() as u64;
        if self.samples * 2 < u64::from(rate) {
            return None;
        }
        let n = std::mem::take(&mut self.samples);
        // Transfers already queued before a command can contain old data.
        if std::mem::take(&mut self.settling) {
            return None;
        }
        let rails = std::mem::take(&mut self.rails) * 1_000_000 / n;
        let power = (std::mem::take(&mut self.energy) * 1_000_000. / n as f64) as u64;
        let (hot, severe, weak, faded) = pressure(rails, power);
        self.hot = if hot { self.hot.saturating_add(1) } else { 0 };
        self.weak = if weak { self.weak.saturating_add(1) } else { 0 };
        let next = decision(self.limit, self.hot, self.weak, severe, faded);
        if next == self.limit {
            return None;
        }
        *self = Self {
            limit: next,
            settling: true,
            ..Self::default()
        };
        Some(self.setting())
    }
}

// Two hot windows to reduce, eight weak windows to recover. Unknown tuner
// gain is represented by None. It always remains the user's saved policy.
pub(crate) fn decision(
    current: Option<u16>,
    hot: u8,
    weak: u8,
    severe: bool,
    faded: bool,
) -> Option<u16> {
    if hot >= 2 {
        Some(limit(current, severe))
    } else if weak >= 8 {
        release(current, faded)
    } else {
        current
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustfft::num_complex::Complex32 as C;

    #[test]
    fn restart_requires_a_second_of_new_data_to_rearm() {
        for rate in [1024000, 2000000] {
            let mut r = Recovery::default();
            assert!(r.request(rate));
            assert!(!r.request(rate));
            r.received(rate as usize - 1);
            assert!(!r.request(rate));
            r.received(1);
            assert!(r.request(rate));
        }
    }

    #[test]
    fn direct_usb_auto_only() {
        let c = SourceConfig {
            kind: Input::Rtl,
            ..Default::default()
        };
        assert!(enabled(&c));
        for changed in [
            SourceConfig {
                gain: Some(0.),
                ..c.clone()
            },
            SourceConfig {
                gain: Some(36.4),
                ..c.clone()
            },
            SourceConfig {
                kind: Input::RtlTcp,
                ..c.clone()
            },
            SourceConfig {
                digital_agc: true,
                ..c.clone()
            },
            SourceConfig {
                direct: Direct::Q,
                ..c
            },
        ] {
            assert!(!enabled(&changed));
        }
    }

    #[test]
    fn sustained_peaks_and_weak_recovery() {
        let mut g = Gain::default();
        let mut feed = |x| {
            let mut block = vec![C::new(x, 0.); 512000];
            if x >= 0.45 {
                block[..52].fill(C::new(1., 0.));
            }
            g.observe(1024000, &block)
        };
        assert_eq!(feed(0.45), None);
        assert_eq!(feed(0.25), None);
        assert_eq!(feed(0.45), None);
        assert_eq!(feed(0.45), Some(Some(14.4)));
        assert_eq!(feed(1.), None); // queued before the change
        assert_eq!(feed(1.), None);
        for _ in 0..20 {
            assert_eq!(feed(0.18), None);
        }
        for _ in 0..7 {
            assert_eq!(feed(0.04), None);
        }
        assert_eq!(feed(0.04), Some(Some(19.7)));
        for _ in 0..8 {
            assert_eq!(feed(0.005), None);
        }
        assert_eq!(feed(0.005), Some(None));
    }

    #[test]
    fn severe_overload_and_aircraft_bursts_are_distinct() {
        let mut g = Gain::default();
        let mut burst = vec![C::default(); 10000];
        burst[..30].fill(C::new(0., 1.));
        for _ in 0..400 {
            assert_eq!(g.observe(2_000_000, &burst), None);
        }
        burst[..8000].fill(C::new(0., 1.));
        for _ in 0..199 {
            assert_eq!(g.observe(2_000_000, &burst), None);
        }
        assert_eq!(g.observe(2_000_000, &burst), Some(Some(14.4)));
        for _ in 0..299 {
            assert_eq!(g.observe(2_000_000, &burst), None);
        }
        assert_eq!(g.observe(2_000_000, &burst), Some(Some(7.7)));
        for _ in 0..299 {
            assert_eq!(g.observe(2_000_000, &burst), None);
        }
        assert_eq!(g.observe(2_000_000, &burst), Some(Some(0.)));
        for _ in 0..400 {
            assert_eq!(g.observe(2_000_000, &burst), None);
        }
        assert_eq!(g.setting(), Some(0.));
    }

    #[test]
    fn narrow_carrier_recovers_headroom_without_reopening_auto() {
        let mut g = Gain::default();
        let mut feed = |x| g.observe(1_024_000, &[C::new(x, 0.); 1024]);
        // Each block spans 1 ms. A strong carrier can clip at hardware
        // Auto but leave very little signal after a first manual step.
        for _ in 0..999 {
            assert_eq!(feed(1.), None);
        }
        assert_eq!(feed(1.), Some(Some(14.4)));
        for (rms, gain) in [(0.056, 19.7), (0.077, 25.4)] {
            for _ in 0..4499 {
                assert_eq!(feed(rms), None);
            }
            assert_eq!(feed(rms), Some(Some(gain)));
        }
        for _ in 0..12000 {
            assert_eq!(feed(0.186), None);
        }
        assert_eq!(g.setting(), Some(25.4));
    }

    #[test]
    fn rare_airband_peaks_leave_tuner_in_control() {
        let mut g = Gain::default();
        let mut block = vec![C::new(0.34, 0.); 512_000];
        // Approximately 0.115 mean power and 41 rail hits per million.
        for _ in 0..20 {
            block[..21].fill(C::new(0., -1.));
            assert_eq!(g.observe(1_024_000, &block), None);
        }
        block.fill(C::new(0.52, 0.));
        for _ in 0..4 {
            assert_eq!(g.observe(1_024_000, &block), None);
        }
        assert_eq!(g.setting(), None);
    }

    #[test]
    fn isolated_clips_require_sustained_power_and_failures_latch() {
        let mut g = Gain::default();
        let mut samples = vec![C::new(0., 0.25); 250000];
        samples[..63].fill(C::new(1., 0.));
        assert_eq!(g.observe(500000, &samples), None);
        assert_eq!(g.observe(500000, &samples), Some(Some(14.4)));
        g.suspend();
        for _ in 0..20 {
            assert_eq!(g.observe(500000, &samples), None);
        }
        assert_eq!(g.setting(), None);
        assert!(!pressure(99, 160_000).0);
        assert!(pressure(100, 160_000).0);
        assert!(!pressure(249, 159_999).0);
        assert!(!pressure(250, 39_999).0);
        assert!(pressure(250, 40_000).0);
    }
}
