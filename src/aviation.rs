//! Bounded, simultaneous monitoring. All lanes share one hardware clock.
use crate::{
    dsp::{Channel, Frame, Mode, Vfo},
    options::Options,
    scan::Noise,
};
use anyhow::{Context, Result, ensure};
use rustfft::num_complex::Complex32 as C;
use std::fmt::Write;

// 8.33 kHz designators repeat every 25 kHz. Always start from the
// block boundary to avoid accumulating one-third Hz rounding errors.
pub fn carrier(khz: u32) -> Option<u32> {
    if !(118000..137000).contains(&khz) {
        return None;
    }
    let offset = match khz % 25 {
        0 | 5 => 0,
        10 => 8333,
        15 => 16667,
        _ => return None,
    };
    Some(khz / 25 * 25000 + offset)
}
#[derive(Clone, Debug)]
struct Entry {
    hz: u64,
    mode: Mode,
    narrow: bool,
    name: String,
}
fn parse(text: &str) -> Result<Vec<Entry>> {
    ensure!(text.len() <= 2048, "Group too long");
    let mut entries = Vec::new();
    for line in text.lines().filter(|s| !s.trim().is_empty()) {
        ensure!(entries.len() < 6, "Use up to six channels");
        let mut words = line.split_whitespace();
        let mhz = words.next().context("Enter MHz")?.parse::<f64>()?;
        ensure!((0.1..=6000.).contains(&mhz), "Enter a frequency in MHz");
        let mut hz = (mhz * 1e6).round() as u64;
        let (mode, narrow) = match words.next().unwrap_or("AM").to_ascii_uppercase().as_str() {
            "AM" => (Mode::AM, false),
            "NFM" | "FM" => (Mode::NFM, false),
            "WFM" => (Mode::WFM, false),
            "CH" => {
                ensure!(
                    hz.is_multiple_of(1000),
                    "CH requires a 3-decimal aviation channel"
                );
                let code = (hz / 1000) as u32;
                hz = carrier(code).context("Invalid aviation channel")?.into();
                (Mode::AM, !code.is_multiple_of(25))
            }
            _ => anyhow::bail!("Use MHz AM|CH|NFM|WFM followed by a label"),
        };
        ensure!(
            !entries.iter().any(|e: &Entry| e.hz == hz),
            "Duplicate carrier in group"
        );
        let name = words.collect::<Vec<_>>().join(" ");
        ensure!(name.len() <= 32, "Channel labels are limited to 32 bytes");
        entries.push(Entry {
            hz,
            mode,
            narrow,
            name,
        });
    }
    ensure!(!entries.is_empty(), "Enter at least one frequency");
    Ok(entries)
}
pub fn midpoint(text: &str) -> Result<u64> {
    let e = parse(text)?;
    let (lo, hi) = e
        .iter()
        .fold((u64::MAX, 0), |(l, h), e| (l.min(e.hz), h.max(e.hz)));
    Ok((lo + hi) / 2)
}
// At most six lanes, so a pair of masks is sufficient for arbitration.
pub(crate) fn choose(live: u8, speech: u8, held: u8) -> u8 {
    let priority = live & speech;
    let candidates = if priority != 0 { priority } else { live };
    let keep = candidates & held;
    let options = if keep != 0 { keep } else { candidates };
    options.isolate_lowest_one()
}
struct Lane {
    hz: u64,
    name: String,
    channel: Channel,
    vfo: Vfo,
    last: Option<u64>,
    buf: Vec<Frame>,
}
pub(crate) struct Bank {
    lanes: Vec<Lane>,
    selected: Option<usize>,
    pub active: Option<u64>,
    clock: u64,
}
impl Bank {
    pub fn new(x: &Options, v: &Vfo, center: u64, rate: u32, phase: u64) -> Result<Self> {
        ensure!(
            x.group_gate.is_finite() && (-119.0..=0.).contains(&x.group_gate),
            "Invalid group threshold"
        );
        let mut lanes = Vec::new();
        for entry in parse(&x.monitor_group)? {
            let mut cfg = Vfo::for_mode(entry.mode);
            cfg.offset = (entry.hz as i128 - center as i128)
                .try_into()
                .context("Frequency outside capture")?;
            if entry.narrow {
                cfg.bandwidth = 6200;
            }
            ensure!(
                cfg.in_capture(rate),
                "{:.6} MHz is outside the captured band. Move the center or split the group.",
                entry.hz as f64 / 1e6
            );
            cfg.volume = if v.muted { 0. } else { v.volume };
            cfg.muted = false;
            cfg.auto_squelch = v.auto_squelch;
            cfg.squelch = x.group_gate;
            cfg.hysteresis = true;
            cfg.soft_gate = true;
            cfg.air_voice = x.air_voice && cfg.mode == Mode::AM;
            cfg.auto_nr = v.auto_nr;
            cfg.adaptive = v.adaptive;
            cfg.decode_rds = false;
            let channel = Channel::with_phase(&cfg, rate, phase);
            lanes.push(Lane {
                hz: entry.hz,
                name: entry.name,
                channel,
                vfo: cfg,
                last: None,
                buf: vec![],
            });
        }
        Ok(Self {
            lanes,
            selected: None,
            active: None,
            clock: 0,
        })
    }
    pub fn process(
        &mut self,
        iq: &[C],
        out: &mut Vec<Frame>,
        due: usize,
        noise: &Noise,
        rate: u32,
    ) {
        self.clock += due as u64;
        for l in &mut self.lanes {
            if l.vfo.auto_squelch {
                l.channel.threshold(noise.threshold(l.vfo.bandwidth, rate));
            }
            l.channel.process(iq, &mut l.buf);
            if l.channel.transmitting() {
                l.last = Some(self.clock);
            }
        }
        let mut live = 0;
        let mut speech = 0;
        for (i, l) in self.lanes.iter().enumerate() {
            live |= u8::from(l.last == Some(self.clock)) << i;
            speech |= u8::from(l.vfo.mode == Mode::AM) << i;
        }
        let selected = choose(live, speech, self.selected.map_or(0, |i| 1 << i));
        self.selected = (selected != 0).then(|| selected.trailing_zeros() as usize);
        self.active = self.selected.map(|i| self.lanes[i].hz);
        if let Some(i) = self.selected {
            std::mem::swap(out, &mut self.lanes[i].buf);
        } else {
            out.clear();
            out.resize(due, [0.; 2]);
        }
    }
    pub fn level(&self) -> f32 {
        self.selected.map_or_else(
            || {
                self.lanes
                    .iter()
                    .map(|l| l.channel.level())
                    .fold(-150., f32::max)
            },
            |i| self.lanes[i].channel.level(),
        )
    }
    pub fn activity(&self) -> String {
        let mut out = String::new();
        for (i, l) in self.lanes.iter().enumerate() {
            let status = if self.selected == Some(i) {
                "Listening"
            } else if l.last == Some(self.clock) {
                "Active"
            } else if l.last.is_some_and(|n| self.clock - n < 480000) {
                "Recent"
            } else {
                "Quiet"
            };
            let _ = writeln!(
                out,
                "{:.6}  {}  {status}  {:.0} dBFS",
                l.hz as f64 / 1e6,
                l.name,
                l.channel.level()
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn designators_are_not_decimal_frequencies() {
        for (k, want) in [
            (0, 0),
            (5, 0),
            (10, 8333),
            (15, 16667),
            (25, 25000),
            (30, 25000),
            (35, 33333),
            (40, 41667),
            (990, 991667),
        ] {
            assert_eq!(carrier(118000 + k), Some(118000000 + want));
        }
        for invalid in [117990, 118001, 118020, 118995, 137000] {
            assert_eq!(carrier(invalid), None);
        }
        assert_eq!(
            midpoint("118.100 AM Tower\n118.350 CH Ramp").unwrap(),
            118225000
        );
        for s in [
            "",
            "118 AM\n118.005 CH",
            "NaN WFM",
            "118.020 CH",
            "118.1101 CH",
            "118 USB",
            "118\n119\n120\n121\n122\n123\n124",
        ] {
            assert!(parse(s).is_err());
        }
        let x = Options {
            monitor_group: "99.9 WFM\n118.1 AM".into(),
            ..Default::default()
        };
        assert!(Bank::new(&x, &Vfo::for_mode(Mode::AM), 109000000, 2400000, 0).is_err());
        assert!(Bank::new(&x, &Vfo::for_mode(Mode::AM), 109000000, 20000000, 0).is_ok());
    }
    #[test]
    fn am_preempts_and_releases_fm_without_changing_the_audio_clock() {
        let x = Options {
            monitor_group: "120.150 WFM Bed\n119.850 AM Tower".into(),
            group_gate: -32.,
            ..Default::default()
        };
        let mut v = Vfo::for_mode(Mode::AM);
        v.auto_squelch = false;
        let mut b = Bank::new(&x, &v, 120000000, 1024000, 0).unwrap();
        let mut out = Vec::new();
        let noise = Noise::default();
        for (stage, expected) in [
            (0, Some(120150000)),
            (1, Some(119850000)),
            (2, Some(120150000)),
            (3, None),
        ] {
            let iq = (0..10240)
                .map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / 10240.;
                    let fm = C::from_polar(0.3, a * 1500. + (a * 10.).sin() * 5.);
                    let am = C::from_polar(0.3 + 0.1 * (a * 13.).sin(), -a * 1500.);
                    match stage {
                        1 => fm + am,
                        3 => C::default(),
                        _ => fm,
                    }
                })
                .collect::<Vec<_>>();
            for _ in 0..40 {
                b.process(&iq, &mut out, 480, &noise, 1024000);
                assert_eq!(out.len(), 480);
            }
            assert_eq!(b.active, expected, "{} {}", stage, b.activity());
            assert_eq!(out.iter().any(|s| s[0].abs() > 0.001), expected.is_some());
        }
        assert!(b.activity().contains("Tower  Recent"));
    }
}
