//! Small, sample-clocked policies for live USB receivers.
use crate::source::{Direct, Input, SourceConfig};

#[derive(Default)]
#[cfg(any(
    test,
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
}

pub(crate) fn enabled(c: &SourceConfig) -> bool {
    c.kind == Input::Rtl && c.gain.is_none() && !c.digital_agc && c.direct == Direct::Off
}

// Units are tenths of a dB. Sustained rail hits need a larger first step.
// Occasional peaks alone are normal on burst transmissions such as ADS-B.
pub(crate) fn limit(current: Option<u16>, severe: bool) -> u16 {
    match current {
        None if severe => 77,
        None => 197,
        Some(x) if x > 77 => 77,
        Some(_) => 0,
    }
}

impl Gain {
    pub(crate) fn limited(&self) -> bool {
        self.limit.is_some()
    }

    /// Each decision needs two consecutive half-second windows. Return
    /// Some(None) to hand control back to the tuner after a sustained fade.
    pub(crate) fn observe(
        &mut self,
        rate: u32,
        count: usize,
        rails: u64,
        energy: f64,
        missing_wfm_id: impl FnOnce() -> bool,
    ) -> Option<Option<f32>> {
        self.samples += count as u64;
        self.rails += rails;
        self.energy += energy;
        if self.samples * 2 < u64::from(rate) {
            return None;
        }
        let n = std::mem::take(&mut self.samples);
        let clipped = std::mem::take(&mut self.rails);
        let power = std::mem::take(&mut self.energy) / n as f64;
        let severe = clipped * 100 >= n;
        let hot = severe || (clipped * 1_000_000 >= 4 * n && power >= 0.04 && missing_wfm_id());
        self.hot = if hot { self.hot.saturating_add(1) } else { 0 };
        self.weak = if power < 0.0001 && !hot {
            self.weak.saturating_add(1)
        } else {
            0
        };
        let next = if self.hot >= 2 {
            Some(limit(self.limit, severe))
        } else if self.weak >= 8 {
            None
        } else {
            return None;
        };
        if next == self.limit {
            return None;
        }
        *self = Self {
            limit: next,
            ..Self::default()
        };
        Some(next.map(|x| x as f32 / 10.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn protect_auto_only_and_recover_on_a_fade() {
        let mut c = SourceConfig {
            kind: Input::Rtl,
            ..Default::default()
        };
        assert!(enabled(&c));
        c.gain = Some(36.4);
        assert!(!enabled(&c));
        c.gain = None;
        c.kind = Input::RtlTcp;
        assert!(!enabled(&c));
        let mut g = Gain::default();
        let mut feed =
            |rails, power, missing| g.observe(1024000, 512000, rails, 512000. * power, || missing);
        assert_eq!(feed(369664, 1.1, false), None);
        assert_eq!(feed(0, 0.02, false), None);
        for _ in 0..4 {
            assert_eq!(feed(6, 0.084, false), None);
        }
        assert_eq!(feed(6, 0.084, true), None);
        assert_eq!(feed(6, 0.084, true), Some(Some(19.7)));
        assert_eq!(feed(369664, 1.1, false), None);
        assert_eq!(feed(369664, 1.1, false), Some(Some(7.7)));
        for _ in 0..7 {
            assert_eq!(feed(0, 0.00001, false), None);
        }
        assert_eq!(feed(0, 0.00001, false), Some(None));
    }

    #[test]
    fn noaa_overload_and_aircraft_bursts_are_distinct() {
        let mut g = Gain::default();
        for _ in 0..4 {
            assert_eq!(g.observe(2000000, 1000000, 182, 25., || false), None);
        }
        for _ in 0..99 {
            assert_eq!(g.observe(1024000, 10240, 7393, 12100., || false), None);
        }
        assert_eq!(
            g.observe(1024000, 10240, 7393, 12100., || false),
            Some(Some(7.7))
        );
    }
}
