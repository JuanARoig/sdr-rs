//! Optional signal decoders. No chart, tracking table or demodulator exists until selected.
pub(crate) mod ads;
mod packet;
mod robot;
pub(crate) mod same;
use crate::decoder::{Kind, Update};
use rustfft::num_complex::Complex32 as C;
use std::{collections::VecDeque, fs::File, io::Write};
type Position = (f64, f64);
type Image = ([usize; 2], Vec<u8>);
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
#[derive(Default)]
struct Track {
    id: String,
    name: String,
    alt: String,
    motion: String,
    pos: Option<Position>,
    at: u64,
}
impl Track {
    fn new(id: String) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }
    fn text(&self) -> String {
        let p = self
            .pos
            .map(|(y, x)| format!("{y:.5}, {x:.5}"))
            .unwrap_or_default();
        [&self.id, &self.name, &self.alt, &self.motion, &p]
            .into_iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("  ")
    }
}
enum Reader {
    Air(ads::Air),
    Packet(packet::Packet),
    Weather(same::Same),
    Robot(robot::Robot),
}
pub struct Signals {
    rx: Reader,
    prev: C,
    time: u64,
    ttl: u64,
    tracks: VecDeque<Track>,
    origin: Option<Position>,
    last: u64,
    dirty: bool,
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
            prev: C::ZERO,
            time: 0,
            ttl: u64::from(rate) * if kind == Kind::Adsb { 60 } else { 900 },
            tracks: Default::default(),
            origin: None,
            last: 0,
            dirty: false,
        }
    }
    fn record(&mut self, mut t: Track) {
        if let Some(i) = self.tracks.iter().position(|q| q.id == t.id) {
            let old = self.tracks.remove(i).unwrap();
            if t.name.is_empty() {
                t.name = old.name
            }
            if t.alt.is_empty() {
                t.alt = old.alt
            }
            if t.motion.is_empty() {
                t.motion = old.motion
            }
            t.pos = t.pos.or(old.pos);
        }
        if self.tracks.len() >= 128 {
            self.tracks.pop_back();
        }
        t.at = self.time;
        self.tracks.push_front(t);
        self.dirty = true;
    }
    // Keep north at the top and anchor to the first position. This needs no map tiles or location access.
    fn chart(&mut self) -> Option<Image> {
        let (lat, lon) = self
            .origin
            .or_else(|| self.tracks.iter().find_map(|v| v.pos))?;
        self.origin = Some((lat, lon));
        let mut pixels = vec![8; 240 * 240];
        for y in -120i32..120 {
            for x in -120i32..120 {
                let r = ((x * x + y * y) as f32).sqrt();
                if x == 0 || y == 0 || (r.round() as i32 % 40 == 0 && r < 120.) {
                    pixels[((y + 120) * 240 + x + 120) as usize] = 55
                }
            }
        }
        for (i, t) in self.tracks.iter().enumerate().rev() {
            if let Some((y, x)) = t.pos {
                let dx = ((x - lon + 180.).rem_euclid(360.) - 180.) * 60. * lat.to_radians().cos();
                let dy = (lat - y) * 60.;
                for j in -2..=2 {
                    for k in -2..=2 {
                        let (x, y) = (120 + dx.round() as i32 + j, 120 + dy.round() as i32 + k);
                        if (0..240).contains(&x) && (0..240).contains(&y) {
                            pixels[(240 * y + x) as usize] = if i == 0 { 255 } else { 155 }
                        }
                    }
                }
            }
        }
        Some(([240, 240], pixels))
    }
    pub fn push(&mut self, buf: &[C], file: &mut Option<File>) -> anyhow::Result<Option<Update>> {
        let mut update = None;
        for &x in buf {
            self.time += 1;
            let t = if let Reader::Air(air) = &mut self.rx {
                air.push(x.norm_sqr())
            } else {
                let audio = (x * self.prev.conj()).arg();
                self.prev = x;
                match &mut self.rx {
                    Reader::Weather(w) => {
                        if let Some(message) = w.push(audio) {
                            if let Some(f) = file {
                                writeln!(f, "{message}")?
                            }
                            update = Some(Update {
                                instance: 0,
                                message,
                                image: None,
                            });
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
            };
            if let Some(t) = t {
                self.record(t);
                if let Some(f) = file {
                    writeln!(f, "{}", self.tracks[0].text())?
                }
            }
        }
        while self
            .tracks
            .back()
            .is_some_and(|t| self.time - t.at > self.ttl)
        {
            self.tracks.pop_back();
            self.dirty = true;
        }
        if self.dirty
            && (self.last == 0
                || self.time - self.last
                    >= if matches!(self.rx, Reader::Air(_)) {
                        500000
                    } else {
                        12000
                    })
        {
            self.last = self.time;
            self.dirty = false;
            if self.tracks.is_empty() {
                self.origin = None
            }
            let image = self.chart();
            let mut message = format!("{} tracked", self.tracks.len());
            if let Some((y, x)) = self.origin {
                message += &format!("  North up, 40 NM rings from {y:.3}, {x:.3}")
            }
            for t in self.tracks.iter().take(12) {
                message.push('\n');
                message += &t.text()
            }
            update = Some(Update {
                instance: 0,
                message,
                image,
            });
        }
        Ok(update)
    }
}
#[test]
fn bounded_chart() {
    let mut s = Signals::new(Kind::Ais, 48000);
    for i in 0..200 {
        s.record(Track::new(i.to_string()))
    }
    let mut name = Track::new("100".into());
    name.name = "Ship".into();
    s.record(name);
    let mut pos = Track::new("100".into());
    pos.pos = Some((44., -71.));
    s.record(pos);
    assert_eq!(s.tracks.len(), 128);
    assert_eq!(s.tracks[0].name, "Ship");
    assert_eq!(s.chart().unwrap().1[120 * 240 + 120], 255);
}
