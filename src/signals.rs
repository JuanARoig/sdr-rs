//! Optional signal decoders. No chart, tracking table or demodulator exists until selected.
pub(crate) mod ads;
pub(crate) mod packet;
mod robot;
pub(crate) mod same;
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
        let [hi, lo] = self.coeff.map(|k| {
            let (mut u, mut v) = (0., 0.);
            for &x in &self.buf {
                (u, v) = (x + k * u - v, u)
            }
            u * u + v * v - k * u * v
        });
        hi > lo
    }
}
#[derive(Default, Clone)]
pub(crate) struct Track {
    pub id: String,
    pub name: String,
    pub alt: String,
    pub status: String,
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
        [
            &self.id,
            &self.name,
            &self.alt,
            &self.motion,
            &climb,
            &self.status,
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
            self.trail.clear()
        }
        if !fresh(now, self.alt_time, if air { 30000 } else { 900000 }) {
            self.alt.clear();
            self.feet = None;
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
    Air(ads::Air),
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
    pub unique: usize,
    pub reports: VecDeque<Report>,
}
pub struct Signals {
    rx: Reader,
    kind: Kind,
    other: Option<Box<Other>>,
    prev: C,
    time: u64,
    rate: u32,
    tracks: VecDeque<Track>,
    last: u64,
    valid: u64,
    unique: std::collections::BTreeSet<String>,
    pending: VecDeque<Report>,
}
impl Signals {
    pub fn new(kind: Kind, rate: u32) -> Self {
        let rx = match kind {
            Kind::Adsb => Reader::Air(Default::default()),
            Kind::Sstv => Reader::Robot(Default::default()),
            Kind::Same => Reader::Weather(same::Same::new()),
            _ => Reader::Packet(packet::Packet::new(kind == Kind::Aprs)),
        };
        Self {
            rx,
            kind,
            rate,
            other: None,
            prev: C::ZERO,
            time: 0,
            tracks: Default::default(),
            last: 0,
            valid: 0,
            unique: Default::default(),
            pending: Default::default(),
        }
    }
    pub fn dual(&mut self, tap: crate::dsp::Tap) {
        self.other = Some(Box::new(Other {
            tap,
            packet: packet::Packet::new(false),
            prev: C::ZERO,
            buf: vec![],
        }))
    }
    fn now(&self) -> u64 {
        self.time / (self.rate as u64 / 1000)
    }
    fn record(&mut self, mut t: Track) {
        let air = self.kind == Kind::Adsb;
        let now = self.now();
        if self.unique.len() < 4096 {
            self.unique.insert(t.id.clone());
        }
        t.at = now;
        t.fix = now;
        t.moving = now;
        t.alt_time = now;
        t.climb_time = now;
        t.status_time = now;
        if let Some(i) = self.tracks.iter().position(|q| q.id == t.id) {
            let mut old = self.tracks.remove(i).unwrap();
            old.expire(now, air);
            if t.name.is_empty() {
                t.name = old.name
            }
            if t.status.is_empty() {
                t.status = old.status;
                t.status_time = old.status_time;
            }
            // A transition between surface and airborne cannot inherit a fix or motion.
            let change = t.ground && !old.ground || t.airborne && old.ground;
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
            self.tracks.pop_back();
        }
        self.tracks.push_front(t);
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
        for (i, &x) in buf.iter().enumerate() {
            self.time += 1;
            let t = match &mut self.rx {
                Reader::Air(air) => air.push(x.norm_sqr()),
                rx => {
                    let audio = (x * self.prev.conj()).arg();
                    self.prev = x;
                    match rx {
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
            if let Some(t) = t {
                self.record(t);
                self.log(self.tracks[0].text(), file)?;
            }
            if let Some(other) = &mut self.other {
                let y = other.buf[i];
                let audio = (y * other.prev.conj()).arg();
                other.prev = y;
                if let Some(t) = other.packet.push(audio) {
                    self.record(t);
                    self.log(self.tracks[0].text(), file)?;
                }
            }
        }
        if self.kind == Kind::Sstv {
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
    pub fn finish(&mut self) -> Option<Update> {
        (!self.pending.is_empty()).then(|| self.snapshot())
    }
    fn snapshot(&mut self) -> Update {
        let now = self.now();
        self.last = now;
        let air = self.kind == Kind::Adsb;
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
        for t in self.tracks.iter().take(12) {
            message.push('\n');
            message += &t.text()
        }
        let rejected = match &self.rx {
            Reader::Air(a) => a.rejected,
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
                    tracks: self.tracks.clone(),
                    now,
                    valid: self.valid,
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
