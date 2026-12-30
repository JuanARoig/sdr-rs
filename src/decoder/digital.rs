//! Streaming channel measurements and burst decoders. Keep synchronization
//! across read boundaries and rebuild every loop on retune.
use super::{C, Kind, TAU, Update, dab::Dab, decoded_message, fec::viterbi, packets};
use std::{
    fs::File,
    io::{self, Write},
};

pub(super) enum Digital {
    Vor(Vor),
    Dab(Box<Dab>),
    Symbols(Box<Symbols>),
}
impl Digital {
    pub(super) fn plot(&self) -> Option<(Kind, Vec<C>)> {
        match self {
            Self::Dab(d) => Some((Kind::Dab, d.points.clone())),
            Self::Symbols(s) if matches!(s.kind, Kind::Ryfi | Kind::KgStv) => {
                Some((s.kind, s.points.iter().copied().collect()))
            }
            _ => None,
        }
    }
    pub fn trace(&self) -> Option<Vec<f32>> {
        match self {
            Self::Symbols(s) if s.kind == Kind::Falcon9 => Some(s.trace.iter().copied().collect()),
            _ => None,
        }
    }

    pub fn new(kind: Kind) -> (u32, Self) {
        let (rate, baud) = match kind {
            Kind::Vor => return (48000, Self::Vor(Vor::default())),
            Kind::Dab => return (2048000, Self::Dab(Box::default())),
            Kind::Hrpt => (3000000, 1330800),
            Kind::KgStv => (12000, 1200),
            Kind::Falcon9 => (6000000, 3571400),
            Kind::Ryfi => (1000000, 500000),
            _ => unreachable!(),
        };
        (
            rate,
            Self::Symbols(Box::new(Symbols::new(kind, rate, baud))),
        )
    }
    pub fn falcon_packets(&mut self) -> Option<&mut packets::Packets> {
        match self {
            Self::Symbols(s) if s.kind == Kind::Falcon9 => Some(&mut s.packets),
            _ => None,
        }
    }
    pub fn push(&mut self, iq: &[C], file: &mut Option<File>) -> io::Result<Option<Update>> {
        match self {
            Self::Vor(v) => v.push(iq, file),
            Self::Dab(d) => d.push(iq, file),
            Self::Symbols(s) => s.push(iq, file),
        }
    }
}

// 50 ms integrates 51 complete cycles of the 1020 Hz identifier.
// Adjacent bins reject voice and broadband noise.
#[derive(Default)]
struct Ident {
    sum: [C; 3],
    level: f32,
    on: bool,
    run: u16,
    code: usize,
    pending: String,
    id: String,
    age: u16,
}
pub(crate) fn pulse(ticks: u16) -> u8 {
    match ticks {
        2..=5 => 1,
        6..=15 => 2,
        _ => 0,
    }
}
impl Ident {
    fn push(&mut self, a: f32, i: usize) {
        let p = TAU * (i % 2400) as f32 / 2400.;
        self.level += a;
        for (sum, k) in self.sum.iter_mut().zip([51., 46., 56.]) {
            *sum += C::from_polar(a, p * k);
        }
        if i % 2400 != 2399 {
            return;
        }
        let mag = self.sum[0].norm();
        self.tick(
            mag > self.level * 0.009 && mag > 2. * self.sum[1].norm().max(self.sum[2].norm()),
        );
        self.sum.fill(C::ZERO);
        self.level = 0.;
    }
    fn tick(&mut self, on: bool) {
        self.age = self.age.saturating_add(1);
        if self.age >= 600 {
            self.id.clear()
        }
        if self.on != on {
            if self.on {
                self.code = match pulse(self.run) {
                    1 => crate::listen::symbol(self.code, false),
                    2 => crate::listen::symbol(self.code, true),
                    _ => 63,
                };
            }
            self.on = on;
            self.run = 0;
        }
        self.run = self.run.saturating_add(1);
        if !on && self.run == 6 && self.code != 0 {
            if self.pending.len() < 5 {
                self.pending.push(
                    *crate::listen::CODES
                        .as_bytes()
                        .get(self.code)
                        .unwrap_or(&b'?') as char,
                );
            }
            self.code = 0;
        }
        if !on && self.run == 17 {
            if (2..=4).contains(&self.pending.len())
                && self.pending.bytes().all(|b| b.is_ascii_uppercase())
            {
                self.id.clone_from(&self.pending);
                self.age = 0;
            }
            self.pending.clear();
        }
    }
}
#[derive(Default)]
pub(super) struct Vor {
    pos: usize,
    am: [f32; 4],
    fm: [C; 4],
    last: C,
    variable: C,
    reference: C,
    energy: [f32; 2],
    sum_am: f32,
    previous: Option<f32>,
    stable: u8,
    ident: Ident,
}
impl Vor {
    fn push(&mut self, iq: &[C], file: &mut Option<File>) -> io::Result<Option<Update>> {
        let mut msg = None;
        for x in iq {
            // Use matched low-pass sections on AM and the 9960 Hz subcarrier.
            let phase = -TAU * (self.pos % 1600) as f32 / 1600.;
            let mut a = x.norm();
            self.sum_am += a;
            self.ident.push(a, self.pos);
            let mut z = C::from_polar(a, phase * 332.);
            for j in 0..4 {
                self.am[j] += 0.16 * (a - self.am[j]);
                a = self.am[j];
                self.fm[j] += (z - self.fm[j]) * 0.16;
                z = self.fm[j];
            }
            let d = (z * self.last.conj()).arg();
            self.last = z;
            let osc = C::from_polar(1., phase);
            self.variable += osc * a;
            self.reference += osc * d;
            self.energy[0] += z.norm();
            self.energy[1] += d * d;
            self.pos += 1;
            if self.pos == 48000 {
                let depth = 2. * self.variable.norm() / self.sum_am.max(1e-9);
                let quality = (2. * self.reference.norm_sqr()
                    / (48000. * self.energy[1]).max(1e-10))
                .clamp(0., 1.);
                let bearing = ((self.reference * self.variable.conj()).arg() + TAU / 3200.)
                    .to_degrees()
                    .rem_euclid(360.);
                let carrier = self.energy[0] > self.sum_am * 0.01;
                let plausible = depth > 0.012 && carrier && quality > 0.12;
                self.stable = if !plausible {
                    0
                } else if self
                    .previous
                    .is_some_and(|p| ((bearing - p + 180.).rem_euclid(360.) - 180.).abs() < 4.)
                {
                    self.stable.saturating_add(1)
                } else {
                    1
                };
                self.previous = plausible.then_some(bearing);
                let state = if (depth > 0.025 && carrier && quality > 0.2) || self.stable >= 3 {
                    format!("VOR radial {bearing:.1} deg")
                } else if !carrier {
                    "VOR searching for subcarrier".into()
                } else if depth <= 0.012 {
                    "VOR searching for 30 Hz modulation".into()
                } else {
                    "VOR searching for stable phase".into()
                };
                let mut text = format!(
                    "{state}, depth {:.1}%, coherence {:.0}%",
                    depth * 100.,
                    quality * 100.
                );
                if !self.ident.id.is_empty() && carrier {
                    text.push_str("  ID ");
                    text.push_str(&self.ident.id);
                }
                if let Some(f) = file {
                    writeln!(f, "{text}")?;
                }
                msg = Some(decoded_message(text));
                self.pos = 0;
                self.variable = C::ZERO;
                self.reference = C::ZERO;
                self.energy = [0.; 2];
                self.sum_am = 0.;
            }
        }
        Ok(msg)
    }
}

const HRPT: u64 = 0x0a116fd719d83c95;
const RYFI: u64 = 0x341cc540819d8963;
const KG: u64 = 0x07091b2d7798a9fa;
const FALCON: u64 = 0x1acffc1d;
struct Framer {
    sync: u64,
    mask: u64,
    threshold: u32,
    shift: [u64; 4],
    rotation: Option<usize>,
    length: usize,
    bits: Vec<i8>,
    qpsk: bool,
}
impl Framer {
    fn new(kind: Kind) -> Self {
        let (sync, width, threshold, length) = match kind {
            Kind::Hrpt => (HRPT, 60, 2, (11090 - 6) * 10),
            Kind::Ryfi => (RYFI, 64, 5, 8168 * 2),
            Kind::Falcon9 => (FALCON, 32, 0, 10200),
            Kind::KgStv => (KG, 63, 4, 108),
            _ => unreachable!(),
        };
        Self {
            sync,
            mask: u64::MAX >> (64 - width),
            threshold,
            shift: [0; 4],
            rotation: None,
            length,
            bits: Vec::with_capacity(length),
            qpsk: kind == Kind::Ryfi,
        }
    }
    fn feed(&mut self, z: C) -> bool {
        let rot = |n| match n {
            0 => z,
            1 => -z,
            2 => C::new(z.im, -z.re),
            _ => C::new(-z.im, z.re),
        };
        if let Some(turn) = self.rotation {
            let v = rot(turn);
            let soft = |f: f32| (f * 96.).clamp(-127., 127.) as i8;
            self.bits.push(soft(v.re));
            if self.qpsk {
                self.bits.push(soft(v.im));
            }
            if self.bits.len() == self.length {
                self.rotation = None;
                self.shift = [0; 4];
                return true;
            }
        } else {
            for i in 0..if self.qpsk { 4 } else { 2 } {
                let v = rot(i);
                let s = &mut self.shift[i];
                *s = (*s << 1) | u64::from(v.re > 0.);
                if self.qpsk {
                    *s = (*s << 1) | u64::from(v.im > 0.);
                }
                if ((*s & self.mask) ^ self.sync).count_ones() <= self.threshold {
                    self.rotation = Some(i);
                    self.bits.clear();
                    break;
                }
            }
        }
        false
    }
}

pub(super) struct Symbols {
    trace: std::collections::VecDeque<f32>,
    points: std::collections::VecDeque<C>,
    kind: Kind,
    frame: Framer,
    second: Option<Framer>,
    even: bool,
    prev: C,
    carrier: f32,
    drift: f32,
    power: f32,
    clock: f32,
    step: f32,
    period: f32,
    integral: C,
    last: C,
    packets: packets::Packets,
    lines: Vec<u8>,
    total: u64,
}
impl Symbols {
    fn new(kind: Kind, rate: u32, baud: u32) -> Self {
        Self {
            kind,
            trace: Default::default(),
            points: Default::default(),
            frame: Framer::new(kind),
            second: (kind == Kind::Hrpt).then(|| Framer::new(kind)),
            even: false,
            prev: C::ZERO,
            carrier: 0.,
            drift: 0.,
            power: 0.,
            clock: 0.,
            step: baud as f32 / rate as f32,
            period: 0.,
            integral: C::ZERO,
            last: C::ZERO,
            packets: Default::default(),
            lines: vec![],
            total: 0,
        }
    }
    fn symbol(&mut self, x: C) -> Option<C> {
        let v = match self.kind {
            Kind::Ryfi | Kind::Hrpt => {
                let z = x * C::from_polar(1., -self.carrier);
                self.power += 0.001 * (z.norm_sqr() - self.power);
                let z = z / self.power.max(1e-9).sqrt();
                let err = if self.kind == Kind::Hrpt {
                    z.re.signum() * z.im
                } else {
                    z.re.signum() * z.im - z.im.signum() * z.re
                }
                .clamp(-1., 1.);
                self.drift = (self.drift + 0.0001 * err).clamp(-0.12, 0.12);
                self.carrier = (self.carrier + self.drift + 0.017 * err).rem_euclid(TAU);
                z
            }
            _ => {
                let d = (x * self.prev.conj()).arg();
                self.prev = x;
                C::new(
                    if self.kind == Kind::KgStv {
                        d * 12000. / (TAU * 300.)
                    } else {
                        d * 3. / TAU
                    },
                    0.,
                )
            }
        };
        // Integrate fractional sample intervals and track transition timing.
        let delta = self.step + self.period;
        let next = self.clock + delta;
        if next < 1. {
            self.clock = next;
            self.integral += v * delta;
            return None;
        }
        self.integral += v * (1. - self.clock);
        let symbol = self.integral;
        let excess = next - 1.;
        self.integral = v * excess;
        // Decision-directed Mueller and Müller timing error. Estimating
        // error from the last ADC sample alone biases every transition.
        let sign = |z: C| {
            C::new(
                z.re.signum(),
                if self.kind == Kind::Ryfi {
                    z.im.signum()
                } else {
                    0.
                },
            )
        };
        let err = if self.step >= 1. {
            0.
        } else {
            (self.last * sign(symbol).conj() - symbol * sign(self.last).conj())
                .re
                .clamp(-1., 1.)
        };
        self.period = (self.period + err * 0.0000001).clamp(-0.00005, 0.00005);
        self.clock = (excess + 0.002 * err).clamp(0., 0.999);
        Some(symbol)
    }
    fn push(&mut self, iq: &[C], file: &mut Option<File>) -> io::Result<Option<Update>> {
        let mut update = None;
        for &x in iq {
            let Some(sym) = self.symbol(x) else {
                continue;
            };
            if matches!(self.kind, Kind::KgStv | Kind::Ryfi)
                && sym.re.is_finite()
                && sym.im.is_finite()
            {
                if self.points.len() == super::PLOT_POINTS {
                    self.points.pop_front();
                }
                self.points.push_back(sym);
            }
            if self.kind == Kind::Falcon9 {
                if self.trace.len() == 256 {
                    self.trace.pop_front();
                }
                self.trace.push_back(sym.re);
            }
            let prior = self.last;
            self.last = sym;
            let fr = if let Some(odd) = self.second.as_mut() {
                self.even = !self.even;
                if self.even { &mut self.frame } else { odd }
            } else {
                &mut self.frame
            };
            if !fr.feed(if self.kind == Kind::Hrpt {
                (sym - prior) * 0.5
            } else {
                sym
            }) {
                continue;
            }
            self.total += 1;
            let bits = &mut fr.bits;
            match self.kind {
                Kind::Hrpt => {
                    let mut line = vec![];
                    for b in bits[(750 - 6) * 10..(750 - 6 + 10240) * 10]
                        .as_chunks::<10>()
                        .0
                        .iter()
                    {
                        let sample = b.iter().fold(0u16, |a, &v| (a << 1) | u16::from(v > 0));
                        if file.is_some() {
                            line.extend(sample.to_be_bytes());
                        }
                        self.lines.push((sample >> 2) as u8);
                    }
                    if let Some(f) = file {
                        f.write_all(&line)?;
                    }
                    if self.lines.len() > 2048 * 5 * 256 {
                        self.lines.drain(..2048 * 5);
                    }
                    update = Some(Update {
                        traffic: None,
                        instance: 0,
                        message: format!("NOAA HRPT line {}", self.total),
                        image: Some(([2048, self.lines.len() / (2048 * 5)], self.lines.clone())),
                    });
                }
                Kind::KgStv => {
                    for (i, v) in bits.iter_mut().enumerate() {
                        if (0xecc49cf9046a9b4a16197f5bbc7u128 >> (107 - i)) & 1 == 1 {
                            *v = -*v;
                        }
                    }
                    // 108 coded bits carry 48 data bits and six trellis tail bits.
                    let bytes = viterbi(bits, &[0o155, 0o117], 6);
                    if let Some(f) = file {
                        f.write_all(&bytes)?;
                    }
                    update = Some(decoded_message(format!("KG-STV header {bytes:02X?}")));
                }
                _ => {
                    let falcon = self.kind == Kind::Falcon9;
                    if let Some(frame) = packets::decode(bits, falcon) {
                        self.packets.accept(&frame, falcon, file)?;
                        update = Some(decoded_message(format!(
                            "{:?} frame {}, {} packets",
                            self.kind, self.total, self.packets.count
                        )));
                    }
                }
            }
        }
        Ok(update)
    }
}

#[test]
fn simulated_radial() {
    for deg in [15f32, 90., 230., 350.] {
        let iq = (0..96000)
            .map(|i| {
                let p = TAU * (i % 1600) as f32 / 1600.;
                C::new(
                    1. + 0.3 * (p - deg.to_radians()).cos()
                        + 0.3 * (p * 332. + 16. * p.sin()).cos(),
                    0.,
                )
            })
            .collect::<Vec<_>>();
        let mut v = Vor::default();
        let mut msg = String::new();
        for buf in iq.chunks(987) {
            if let Some(m) = v.push(buf, &mut None).unwrap() {
                msg = m.message;
            }
        }
        let bearing = msg
            .split_whitespace()
            .nth(2)
            .unwrap()
            .parse::<f32>()
            .unwrap();
        assert!((bearing - deg).abs() < 2., "{deg} {msg}");
    }
}
#[test]
fn rotated_sync_and_hrpt_lines() {
    let mut rx = Symbols::new(Kind::Hrpt, 1330800, 1330800);
    let mut iq = vec![];
    for i in 0..110900 {
        let bit = if i < 60 {
            (HRPT >> (59 - i)) & 1 != 0
        } else {
            true
        };
        let x = C::new(if bit { 1. } else { -1. }, 0.);
        iq.extend([-x, x]);
    }
    let frame = rx.push(&iq, &mut None).unwrap().unwrap();
    let (size, pixels) = frame.image.unwrap();
    assert_eq!(size, [2048, 1]);
    assert_eq!(pixels.len(), 2048 * 5);
    assert!(pixels.iter().all(|&p| p == 255));
    let mut f = Framer::new(Kind::Ryfi);
    for i in (0..32).rev() {
        let b = (RYFI >> (i * 2)) & 3;
        let s = |x| if x { 1. } else { -1. };
        f.feed(C::new(-s(b & 1 != 0), s(b & 2 != 0)));
    }
    assert!(f.rotation.is_some());
}

#[test]
fn diagnostic_points_are_bounded_across_blocks() {
    for kind in [Kind::KgStv, Kind::Ryfi] {
        let (_, mut channel) = Digital::new(kind);
        let signal = (0..65536)
            .map(|n| C::from_polar(0.5, n as f32 * 0.05))
            .collect::<Vec<_>>();
        for input in signal.chunks(401) {
            channel.push(input, &mut None).unwrap();
        }
        let (label, points) = channel.plot().unwrap();
        assert_eq!(kind, label);
        assert_eq!(points.len(), 384);
        assert!(points.iter().all(|x| x.norm_sqr().is_finite()));
    }
}

#[test]
fn weak_vor_requires_stability_and_ident_expires() {
    let mut v = Vor::default();
    let one = (0..48000)
        .map(|i| {
            let p = TAU * (i % 1600) as f32 / 1600.;
            C::new(
                1. + 0.018 * p.sin() + 0.3 * (332. * p + 16. * p.sin()).cos(),
                0.,
            )
        })
        .collect::<Vec<_>>();
    for i in 1..=3 {
        let text = v.push(&one, &mut None).unwrap().unwrap().message;
        assert_eq!(text.starts_with("VOR radial"), i == 3, "{text}");
    }
    let mut id = Ident::default();
    // A B
    for (on, frames) in [
        (true, 3),
        (false, 3),
        (true, 10),
        (false, 10),
        (true, 10),
        (false, 3),
        (true, 3),
        (false, 3),
        (true, 3),
        (false, 3),
        (true, 3),
        (false, 18),
    ] {
        for i in 0..frames * 2400 {
            let p = TAU * (i % 2400) as f32 / 2400.;
            id.push(
                1. + 0.2 * (p * 46.).sin() + if on { 0.06 * (p * 51.).sin() } else { 0. },
                i,
            );
        }
    }
    assert!(id.id.is_empty());
    for (on, frames) in [
        (true, 3),
        (false, 3),
        (true, 10),
        (false, 10),
        (true, 10),
        (false, 3),
        (true, 3),
        (false, 3),
        (true, 3),
        (false, 3),
        (true, 3),
        (false, 18),
    ] {
        for i in 0..frames * 2400 {
            let p = TAU * (i % 2400) as f32 / 2400.;
            id.push(1. + if on { 0.06 * (p * 51.).sin() } else { 0. }, i);
        }
    }
    assert_eq!(id.id, "AB");
    for _ in 0..600 {
        id.tick(false)
    }
    assert!(id.id.is_empty());
}
