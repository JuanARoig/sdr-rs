//! Optional signal decoders. No chart, tracking table or demodulator exists until selected.
pub(crate) mod acars;
pub(crate) mod ads;
mod martin;
pub(crate) mod packet;
mod robot;
pub(crate) mod same;
pub(crate) mod uat;
use crate::decoder::{Kind, Update};
use rustfft::num_complex::Complex32 as C;
use std::{collections::VecDeque, fs::File, io::Write};
pub(crate) type Position = (f64, f64);

fn bits(b: &[u8], i: usize, n: usize) -> u32 {
    (i..i + n).fold(0, |a, j| a << 1 | u32::from(b[j / 8] >> (7 - j % 8) & 1))
}
fn letter(v: u32) -> char {
    match v {
        1..=26 => (64 + v as u8) as char,
        48..=57 => v as u8 as char,
        _ => ' ',
    }
}
struct Tones {
    buf: VecDeque<f32>,
    coeff: [f32; 2],
}
impl Tones {
    fn new(n: usize, a: f32, b: f32) -> Self {
        Self {
            buf: vec![0.; n].into(),
            coeff: [a, b].map(|f| 2. * (std::f32::consts::TAU * f / 48000.).cos()),
        }
    }
    fn add(&mut self, x: f32) {
        self.buf.pop_front();
        self.buf.push_back(x)
    }
    fn high(&self) -> bool {
        self.contrast() > 0.
    }
    fn contrast(&self) -> f32 {
        let [hi, lo] = self.coeff.map(|k| {
            let (mut u, mut v) = (0., 0.);
            for &x in &self.buf {
                (u, v) = (x + k * u - v, u)
            }
            u * u + v * v - k * u * v
        });
        (hi - lo) / (hi + lo).max(1e-15)
    }
}
#[derive(Default, Clone)]
pub(crate) struct Track {
    pub id: String,
    pub name: String,
    pub category: &'static str,
    pub source: &'static str,
    pub db: Option<f32>,
    pub repaired: bool,
    pub clean_at: Option<u64>,
    pub quality: String,
    pub quality_at: u64,
    pub vessel: String,
    pub alt: String,
    pub status: String,
    pub intent: Option<String>,
    pub intent_at: u64,
    pub ground: bool,
    pub airborne: bool,
    pub surface: Option<(u32, u32, bool)>,
    pub alt_time: u64,
    pub status_time: u64,
    pub climb_time: u64,
    pub motion: String,
    pub pos: Option<Position>,
    pub feet: Option<i32>,
    pub speed: Option<f64>,
    pub course: Option<f64>,
    pub vertical: Option<i32>,
    pub at: u64,
    pub fix: u64,
    pub(crate) moving: u64,
    pub trail: VecDeque<(u64, Position)>,
}
impl Track {
    fn new(id: String) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }
    pub fn text(&self) -> String {
        let p = self
            .pos
            .map(|(y, x)| format!("{y:.5}, {x:.5}"))
            .unwrap_or_default();
        let climb = self
            .vertical
            .map(|v| format!("{v:+} ft/min"))
            .unwrap_or_default();
        let strength = self.db.map(|x| format!("{x:.1} dBFS")).unwrap_or_default();
        let repair = if self.repaired { "corrected" } else { "" };
        [
            self.id.as_str(),
            self.source,
            self.category,
            &self.quality,
            &strength,
            repair,
            &self.vessel,
            &self.name,
            &self.alt,
            &self.motion,
            &climb,
            &self.status,
            self.intent.as_deref().unwrap_or_default(),
            &p,
        ]
        .into_iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("  ")
    }
    fn expire(&mut self, now: u64, air: bool) {
        if !fresh(now, self.fix, if air { 30000 } else { 900000 }) {
            self.pos = None;
            self.surface = None;
            self.ground = false;
            self.airborne = false;
            self.trail.clear()
        }
        if !fresh(now, self.alt_time, if air { 30000 } else { 900000 }) {
            self.alt.clear();
            self.feet = None;
        }
        if !fresh(now, self.intent_at, 15000) {
            self.intent = None;
        }
        if !fresh(now, self.quality_at, 30000) {
            self.quality.clear();
        }
        if !fresh(now, self.status_time, 30000) {
            self.status.clear();
        }
        if !fresh(now, self.climb_time, 10000) {
            self.vertical = None;
        }
        if !fresh(now, self.moving, if air { 10000 } else { 120000 }) {
            self.course = None;
            self.speed = None;
            self.motion.clear()
        }
    }
}
pub(crate) fn fresh(now: u64, stamp: u64, limit: u64) -> bool {
    stamp <= now && now - stamp < limit
}
enum Reader {
    Acars(Box<acars::Acars>),
    Uat(Box<uat::Uat>),
    Martin(martin::Martin),
    Air(Box<ads::Air>),
    Packet(packet::Packet),
    Weather(same::Same),
    Robot(robot::Robot),
}
struct Other {
    tap: crate::dsp::Tap,
    packet: packet::Packet,
    prev: C,
    buf: Vec<C>,
}
#[derive(Clone, serde::Serialize)]
pub(crate) struct Report {
    pub utc: String,
    pub message: String,
    #[serde(skip)]
    pub sample_ms: u64,
}
impl Report {
    #[cfg(any(feature = "gui", target_os = "ios", test))]
    pub fn display(&self) -> std::borrow::Cow<'_, str> {
        if self.message.contains("  County codes ")
            && same::expired(&self.message, chrono::Utc::now().naive_utc())
        {
            format!("Expired  {}", self.message).into()
        } else {
            self.message.as_str().into()
        }
    }
    pub fn new(message: String) -> Self {
        Self {
            utc: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            message,
            sample_ms: 0,
        }
    }
}
// Send a bounded snapshot to the UI. Never rasterize a map on the DSP thread.
#[cfg_attr(not(any(feature = "gui", target_os = "ios", test)), allow(dead_code))]
pub(crate) struct Batch {
    pub kind: Kind,
    pub tracks: VecDeque<Track>,
    pub now: u64,
    pub valid: u64,
    pub rejected: u64,
    pub diagnostics: String,
    pub unique: usize,
    pub reports: VecDeque<Report>,
}
pub struct Signals {
    rx: Reader,
    kind: Kind,
    other: Option<Box<Other>>,
    main_b: bool,
    prev: C,
    time: u64,
    rate: u32,
    // Move a pointer rather than every string and trail when changing recency.
    tracks: VecDeque<Box<Track>>,
    last: u64,
    valid: u64,
    fixes: u64,
    unique: std::collections::BTreeSet<String>,
    pending: VecDeque<Report>,
}
// Full chunks lower to interleaved SIMD loads and vector multiply/add
// on arm64 and x86_64. Retain scalar ordering (no fused rounding).
fn powers(block: &[C], dst: &mut [f32]) {
    assert_eq!(block.len(), dst.len());
    for (x, y) in block.iter().zip(dst) {
        *y = x.re * x.re + x.im * x.im;
    }
}
impl Signals {
    pub fn new(kind: Kind, rate: u32) -> Self {
        let rx = match kind {
            Kind::Adsb => Reader::Air(Box::new(ads::Air::new(rate))),
            Kind::Uat => Reader::Uat(Box::default()),
            Kind::Acars => Reader::Acars(Box::default()),
            Kind::MartinM1 | Kind::MartinM2 => Reader::Martin(Default::default()),
            Kind::Sstv => Reader::Robot(Default::default()),
            Kind::Same => Reader::Weather(same::Same::new()),
            _ => Reader::Packet(packet::Packet::new(kind == Kind::Aprs)),
        };
        Self {
            rx,
            kind,
            rate,
            other: None,
            main_b: false,
            prev: C::ZERO,
            time: 0,
            tracks: Default::default(),
            last: 0,
            valid: 0,
            fixes: 0,
            unique: Default::default(),
            pending: Default::default(),
        }
    }
    pub fn dual(&mut self, tap: crate::dsp::Tap, main_b: bool) {
        self.main_b = main_b;
        self.other = Some(Box::new(Other {
            tap,
            packet: packet::Packet::new(false),
            prev: C::ZERO,
            buf: vec![],
        }))
    }
    fn now(&self) -> u64 {
        self.time.saturating_mul(1000) / u64::from(self.rate)
    }
    fn record(&mut self, mut t: Track) {
        let air = matches!(self.kind, Kind::Adsb | Kind::Uat);
        let now = self.now();
        if self.unique.len() < 4096 && !self.unique.contains(&t.id) {
            self.unique.insert(t.id.clone());
        }
        if !t.repaired {
            t.clean_at = Some(now);
            self.fixes += u64::from(t.pos.is_some());
        }
        t.at = now;
        t.fix = now;
        t.moving = now;
        t.alt_time = now;
        t.climb_time = now;
        t.status_time = now;
        t.intent_at = now;
        t.quality_at = now;
        let mut slot = self
            .tracks
            .iter()
            .position(|q| q.id == t.id)
            .and_then(|i| self.tracks.remove(i));
        if let Some(prev) = &mut slot {
            let mut old = std::mem::take(&mut **prev);
            old.expire(now, air);
            t.clean_at = t.clean_at.or(old.clean_at);
            if t.category.is_empty() {
                t.category = old.category;
            }
            if t.quality.is_empty() {
                t.quality = old.quality;
                t.quality_at = old.quality_at;
            }
            if t.vessel.is_empty() {
                t.vessel = old.vessel;
            }
            if t.name.is_empty() {
                t.name = old.name
            }
            if t.status.is_empty() {
                t.status = old.status;
                t.status_time = old.status_time;
            }
            // A transition between surface and airborne cannot inherit a fix or motion.
            let change = t.ground && !old.ground || t.airborne && old.ground;
            if !change && t.intent.is_none() {
                t.intent = old.intent;
                t.intent_at = old.intent_at;
            }
            if change {
                old.pos = None;
                old.surface = None;
                old.trail.clear();
                old.ground = false;
            }
            if !change && t.vertical.is_none() {
                t.vertical = old.vertical;
                t.climb_time = old.climb_time;
            }
            if !change && t.alt.is_empty() {
                t.alt_time = old.alt_time;
                t.alt = old.alt;
                t.feet = old.feet
            }
            if !change && t.motion.is_empty() && !t.ground {
                t.motion = old.motion;
                t.course = old.course;
                t.speed = old.speed;
                t.moving = old.moving;
            }
            t.trail = old.trail;
            if t.pos.is_none() && !t.ground {
                t.surface = old.surface;
                t.ground = old.ground;
                t.airborne |= old.airborne && !t.ground;
                t.pos = old.pos;
                t.fix = old.fix;
            } else if let Some(p) = old.pos
                && Some(p) != t.pos
                && t.trail
                    .back()
                    .is_none_or(|v| old.fix.saturating_sub(v.0) >= if air { 2000 } else { 10000 })
            {
                if t.trail.len() >= 24 {
                    t.trail.pop_front();
                }
                t.trail.push_back((old.fix, p));
            }
        }
        if self.tracks.len() >= 128 {
            slot = self.tracks.pop_back();
        }
        let mut slot = slot.unwrap_or_default();
        *slot = t;
        self.tracks.push_front(slot);
    }
    fn log(&mut self, message: String, file: &mut Option<File>) -> anyhow::Result<()> {
        if let Some(f) = file {
            writeln!(f, "{message}")?;
        }
        self.valid += 1;
        if self.pending.len() == 256 {
            self.pending.pop_front();
        }
        let mut r = Report::new(message);
        r.sample_ms = self.now();
        self.pending.push_back(r);
        Ok(())
    }
    pub fn receive(
        &mut self,
        iq: &[C],
        buf: &[C],
        file: &mut Option<File>,
    ) -> anyhow::Result<Option<Update>> {
        if let Some(other) = &mut self.other {
            other.tap.process(iq, &mut other.buf);
        }
        let mut update = None;
        if matches!(self.rx, Reader::Air(_)) {
            let mut power = [0.; 1024];
            for chunk in buf.chunks(power.len()) {
                let slice = &mut power[..chunk.len()];
                powers(chunk, slice);
                for &p in slice.iter() {
                    self.time += 1;
                    let Reader::Air(air) = &mut self.rx else {
                        unreachable!()
                    };
                    if let Some(t) = air.push(p) {
                        self.record(t);
                        self.log(self.tracks[0].text(), file)?;
                    }
                }
            }
        } else {
            for (i, &x) in buf.iter().enumerate() {
                self.time += 1;
                let t = match &mut self.rx {
                    Reader::Acars(a) => a.push(x.norm()),
                    Reader::Air(_) => unreachable!(),
                    rx => {
                        let audio = (x * self.prev.conj()).arg();
                        self.prev = x;
                        match rx {
                            Reader::Uat(u) => u.push(audio),
                            Reader::Acars(_) => unreachable!(),
                            Reader::Martin(m) => {
                                if let Some(u) = m.push(audio, self.kind == Kind::MartinM2, file)? {
                                    update = Some(u)
                                }
                                None
                            }
                            Reader::Weather(w) => {
                                if let Some(m) = w.push(audio) {
                                    self.log(m, file)?;
                                }
                                None
                            }
                            Reader::Robot(r) => {
                                if let Some(u) = r.push(audio, file)? {
                                    update = Some(u)
                                }
                                None
                            }
                            Reader::Packet(p) => p.push(audio),
                            Reader::Air(_) => unreachable!(),
                        }
                    }
                };
                if let Some(mut t) = t {
                    if self.kind == Kind::AisDual {
                        t.source = if self.main_b { "AIS B" } else { "AIS A" };
                    }
                    self.record(t);
                    self.log(self.tracks[0].text(), file)?;
                }
                if let Some(other) = &mut self.other {
                    let y = other.buf[i];
                    let audio = (y * other.prev.conj()).arg();
                    other.prev = y;
                    if let Some(mut t) = other.packet.push(audio) {
                        t.source = if self.main_b { "AIS A" } else { "AIS B" };
                        self.record(t);
                        self.log(self.tracks[0].text(), file)?;
                    }
                }
            }
        }
        if matches!(self.kind, Kind::Sstv | Kind::MartinM1 | Kind::MartinM2) {
            return Ok(update);
        }
        let now = self.now();
        if now - self.last
            < if self.pending.is_empty() {
                1000
            } else if self.last == 0 {
                0
            } else {
                250
            }
        {
            return Ok(None);
        }
        Ok(Some(self.snapshot()))
    }
    pub(crate) fn air_metrics(&self) -> Option<crate::mobile::AirWindow> {
        if let Reader::Air(a) = &self.rx {
            let now = self.now();
            Some(crate::mobile::AirWindow {
                clean: self.valid.saturating_sub(a.corrected),
                power: self.tracks.front().and_then(|t| t.db),
                fixes: self.fixes,
                aircraft: self
                    .tracks
                    .iter()
                    .take_while(|t| fresh(now, t.at, 4000))
                    .filter(|t| t.clean_at.is_some_and(|v| fresh(now, v, 4000)))
                    .count() as u64,
            })
        } else {
            None
        }
    }
    pub(crate) fn diagnostics(&self) -> String {
        match &self.rx {
            Reader::Packet(a) if self.kind == Kind::AisDual => {
                let Some(b) = self.other.as_ref().map(|o| &o.packet) else {
                    return String::new();
                };
                let (a, b) = if self.main_b { (b, a) } else { (a, b) };
                format!(
                    "AIS A  {} valid / {} rejected    B  {} valid / {} rejected",
                    a.accepted,
                    a.rejected(),
                    b.accepted,
                    b.rejected()
                )
            }
            Reader::Uat(u) => format!("{} corrected  {} unsupported", u.corrected, u.unsupported),
            Reader::Air(a) => format!(
                "{} clean  {} corrected  {} unsupported  {} position jumps  {} overlaps",
                self.valid.saturating_sub(a.corrected),
                a.corrected,
                a.unsupported,
                a.jumps,
                a.recovered
            ),
            _ => String::new(),
        }
    }
    pub fn finish(&mut self) -> Option<Update> {
        (!self.pending.is_empty()).then(|| self.snapshot())
    }
    fn snapshot(&mut self) -> Update {
        let now = self.now();
        self.last = now;
        let air = matches!(self.kind, Kind::Adsb | Kind::Uat);
        self.tracks
            .retain(|t| fresh(now, t.at, if air { 60000 } else { 900000 }));
        for t in &mut self.tracks {
            t.expire(now, air)
        }
        let mut message = if self.kind == Kind::Same {
            self.pending
                .back()
                .map_or(String::new(), |r| r.message.clone())
        } else {
            format!("{} tracked", self.tracks.len())
        };
        let details = self.diagnostics();
        if !details.is_empty() {
            message.push_str("  ");
            message.push_str(&details);
        }
        for t in self.tracks.iter().take(12) {
            message.push('\n');
            message += &t.text()
        }
        let rejected = match &self.rx {
            Reader::Air(a) => a.rejected,
            Reader::Uat(u) => u.rejected,
            Reader::Packet(p) => {
                p.rejected() + self.other.as_ref().map_or(0, |s| s.packet.rejected())
            }
            _ => 0,
        };
        Update {
            instance: 0,
            message,
            image: None,
            traffic: if cfg!(any(feature = "gui", target_os = "ios", test)) {
                Some(Box::new(Batch {
                    kind: self.kind,
                    tracks: self.tracks.iter().map(|t| (**t).clone()).collect(),
                    now,
                    valid: self.valid,
                    diagnostics: details,
                    rejected,
                    unique: self.unique.len(),
                    reports: std::mem::take(&mut self.pending),
                }))
            } else {
                self.pending.clear();
                None
            },
        }
    }
}
#[test]
fn aircraft_quality_and_fractional_clocks_expire_without_motion() {
    let mut s = Signals::new(Kind::Uat, 2_083_334);
    s.time = 2_083_334 * 123;
    assert_eq!(s.now(), 123000);
    let mut t = Track::new("X".into());
    t.quality = "NIC 8".into();
    s.record(t);
    for age in [29, 30] {
        s.time = u64::from(s.rate) * (123 + age);
        let mut t = Track::new("X".into());
        t.name = "ID".into();
        s.record(t);
        assert_eq!(s.tracks[0].quality.is_empty(), age == 30);
    }
}

#[test]
fn bounded_tracks() {
    let mut s = Signals::new(Kind::Adsb, 2000000);
    for i in 0..200 {
        s.record(Track::new(i.to_string()))
    }
    let mut t = Track::new("100".into());
    t.name = "AAL12".into();
    t.pos = Some((1., 2.));
    t.speed = Some(200.);
    t.motion = "moving".into();
    s.record(t);
    s.time = 20_000_000;
    s.record(Track::new("100".into()));
    assert_eq!(s.tracks.len(), 128);
    assert!(s.tracks[0].speed.is_none());
    assert!(s.tracks[0].pos.is_some());
    s.time = 60_000_000;
    s.record(Track::new("100".into()));
    assert_eq!(s.tracks[0].name, "AAL12");
    assert!(s.tracks[0].pos.is_none());
}

#[test]
fn final_short_batch_is_delivered_once() {
    let mut d = Signals::new(Kind::Same, 48000);
    d.log("first".into(), &mut None).unwrap();
    assert!(
        d.receive(&[], &[C::ZERO; 480], &mut None)
            .unwrap()
            .is_some()
    );
    d.log("last".into(), &mut None).unwrap();
    assert!(
        d.receive(&[], &[C::ZERO; 480], &mut None)
            .unwrap()
            .is_none()
    );
    assert_eq!(d.finish().unwrap().message, "last");
    assert!(d.finish().is_none());
}

#[test]
fn identity_does_not_renew_aircraft_fields() {
    let mut s = Signals::new(Kind::Adsb, 2_000_000);
    let mut a = Track::new("ABC".into());
    a.feet = Some(5000);
    a.alt = "5000 ft".into();
    a.vertical = Some(64);
    a.status = "Squawk 1200".into();
    s.record(a);
    for time in [9, 12, 29, 30] {
        s.time = time * 2_000_000;
        s.record(Track::new("ABC".into()));
        let t = &s.tracks[0];
        assert_eq!(t.vertical.is_some(), time < 10);
        assert_eq!(t.feet.is_some(), time < 30);
        assert_eq!(t.status.is_empty(), time >= 30);
    }
}

#[test]
fn aircraft_powers_cover_unaligned_vectors_and_tail() {
    let input: Vec<_> = (0..1030)
        .map(|i| C::new(i as f32 / 997., -(i as f32) / 337.))
        .collect();
    for len in [0, 1, 4, 7, 64, 1023, 1024] {
        let mut dst = vec![0.; len];
        powers(&input[1..len + 1], &mut dst);
        for (x, got) in input[1..].iter().zip(dst) {
            assert_eq!(got, x.norm_sqr());
        }
    }
}
