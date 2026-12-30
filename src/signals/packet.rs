//! NRZI framing shared by AIS and Bell 202 packet radio.
use super::{Tones, Track, bits};
#[derive(Default)]
struct Hdlc {
    last: bool,
    shift: u8,
    active: bool,
    raw: Vec<bool>,
    rejected: u64,
}
fn crc(data: &[u8]) -> u16 {
    let mut c = 0xffffu16;
    for &b in data {
        c ^= b as u16;
        for _ in 0..8 {
            c = (c >> 1) ^ if c & 1 == 1 { 0x8408 } else { 0 };
        }
    }
    c
}
impl Hdlc {
    fn bit(&mut self, level: bool) -> Option<Vec<u8>> {
        let bit = self.last == level;
        self.last = level;
        self.shift = self.shift << 1 | bit as u8;
        if self.active {
            self.raw.push(bit)
        }
        if self.shift == 126 {
            self.active = true;
            let len = self.raw.len().saturating_sub(8);
            let result = if len >= 48 {
                let v = frame(&self.raw[..len]);
                if v.is_none() {
                    self.rejected += 1
                }
                v
            } else {
                None
            };
            self.raw.clear();
            return result;
        }
        if self.raw.len() > 4096 {
            self.active = false;
            self.raw.clear()
        }
        None
    }
}
fn frame(raw: &[bool]) -> Option<Vec<u8>> {
    let mut n = 0;
    let mut ones = 0;
    let mut bytes = Vec::with_capacity(raw.len() / 8);
    for &b in raw {
        if ones == 5 {
            if b {
                return None;
            }
            ones = 0;
            continue;
        }
        if n % 8 == 0 {
            bytes.push(0)
        }
        bytes[n / 8] |= u8::from(b) << (n % 8);
        n += 1;
        ones = if b { ones + 1 } else { 0 };
    }
    if n % 8 != 0 || crc(&bytes) != 0xf0b8 {
        return None;
    }
    bytes.truncate(bytes.len() - 2);
    Some(bytes)
}
fn vessel(b: &[u8], ty: usize, radio: Option<usize>, size: Option<usize>) -> String {
    let k = bits(b, ty, 8);
    let name = match k {
        30 => "Fishing",
        31 | 32 => "Tug",
        36 => "Sailing",
        37 => "Pleasure",
        50 => "Pilot",
        52 => "Tug",
        60..=69 => "Passenger",
        70..=79 => "Cargo",
        80..=89 => "Tanker",
        _ => "",
    };
    let mut fields = vec![];
    let call = radio
        .map(|radio| ship_string(b, radio, 7))
        .unwrap_or_default();
    if !call.is_empty() {
        fields.push(call)
    }
    if k != 0 {
        fields.push(format!("{name} type {k}").trim().to_owned())
    }
    if let Some(size) = size {
        let (a, bow, c, d) = (
            bits(b, size, 9),
            bits(b, size + 9, 9),
            bits(b, size + 18, 6),
            bits(b, size + 24, 6),
        );
        if a + bow > 0 && c + d > 0 {
            fields.push(format!("{} x {} m", a + bow, c + d))
        }
    }
    fields.join("  ")
}
fn mic_e(dst: &[u8], raw: &[u8], mut t: Track) -> Option<Track> {
    let mut d = [0u8; 6];
    for (i, &x) in dst.get(..6)?.iter().enumerate() {
        let c = x >> 1;
        d[i] = match c {
            b'0'..=b'9' => c - 48,
            b'A'..=b'J' if i < 3 => c - 65,
            b'P'..=b'Y' => c - 80,
            _ => return None,
        };
    }
    let pos = |i: usize| dst[i] >> 1 >= b'P';
    let north = f64::from(10 * d[0] + d[1])
        + f64::from(10 * d[2] + d[3]) / 60.
        + f64::from(10 * d[4] + d[5]) / 6000.;
    let fields = raw.get(1..7)?;
    if !fields.iter().all(|b| (28..=127).contains(b)) {
        return None;
    }
    let val = |i: usize| u16::from(fields[i] - 28);
    let deg = val(0) + if pos(4) { 100 } else { 0 };
    let deg = match deg {
        180..=189 => deg - 80,
        190..=199 => deg - 190,
        _ => deg,
    };
    let min = if val(1) >= 60 { val(1) - 60 } else { val(1) };
    let east = f64::from(deg) + f64::from(min) / 60. + f64::from(val(2)) / 6000.;
    if north > 90. || d[2] >= 6 || east > 180. || raw.len() < 9 {
        return None;
    }
    t.pos = Some((
        if pos(3) { north } else { -north },
        if pos(5) { -east } else { east },
    ));
    let s = val(3) * 10 + val(4) / 10;
    let a = val(4) % 10 * 100 + val(5);
    let speed = if s >= 800 { s - 800 } else { s };
    let course = if a >= 400 { a - 400 } else { a };
    if course > 360 || speed > 799 {
        return None;
    }
    t.speed = Some(speed.into());
    if course != 0 {
        t.course = Some((course % 360).into())
    }
    t.motion = format!("Mic-E  {speed} kt  {course:03}°");
    t.name = raw[9..]
        .iter()
        .filter(|b| b.is_ascii_graphic() || **b == b' ')
        .map(|&b| b as char)
        .collect();
    Some(t)
}
/// Parallel to fixed timing hypotheses. Track midpoint and symbol phase
/// from transitions. Keep a slow envelope on both sides of the discriminator.
#[derive(Default)]
struct Clock {
    fast: f32,
    upper: f32,
    lower: f32,
    last: bool,
    phase: f32,
    path: Hdlc,
}
impl Clock {
    fn advance(&mut self, x: f32, period: f32) -> Option<Vec<u8>> {
        self.fast += 0.68 * (x - self.fast);
        let y = self.fast;
        self.upper += (y - self.upper) * if y > self.upper { 0.32 } else { 0.004 };
        self.lower += (y - self.lower) * if y < self.lower { 0.32 } else { 0.004 };
        let mid = 0.5 * (self.upper + self.lower);
        let band = (self.upper - self.lower) * 0.055;
        let high = if self.last {
            y > mid - band
        } else {
            y > mid + band
        };
        if high != self.last {
            self.last = high;
            // Pull the next sample toward half a bit past the crossing.
            self.phase += (0.5 * period - self.phase) * 0.55;
        }
        self.phase += 1.;
        if self.phase < period {
            return None;
        }
        self.phase -= period;
        self.path.bit(high)
    }
}
fn ais(b: &[u8]) -> Option<Track> {
    if b.len() < 6 {
        return None;
    }
    let f = |i, n| bits(b, i, n);
    let mmsi = f(8, 30);
    if !(1..=999999999).contains(&mmsi) {
        return None;
    }
    let mut t = Track::new(format!("{mmsi:09}"));
    match f(0, 6) {
        k @ (1..=3 | 18 | 19) if b.len() >= 21 => {
            if k <= 3 {
                t.status = match f(38, 4) {
                    0 => "Under way",
                    1 => "Anchored",
                    2 => "Not under command",
                    3 => "Restricted manoeuvrability",
                    4 => "Constrained by draught",
                    5 => "Moored",
                    6 => "Aground",
                    7 => "Fishing",
                    8 => "Sailing",
                    _ => "",
                }
                .to_owned();
            }
            let i = if k <= 3 { 50 } else { 46 };
            let signed = |p, n| ((f(p, n) << (32 - n)) as i32 >> (32 - n)) as f64 / 600000.;
            let (lat, lon) = (signed(i + 39, 27), signed(i + 11, 28));
            if lat.abs() <= 90. && lon.abs() <= 180. {
                t.pos = Some((lat, lon))
            }
            let speed = f(i, 10);
            let course = f(i + 66, 12);
            if speed < 1023 {
                t.speed = Some(speed as f64 / 10.);
                t.motion = format!("{:.1} kt", speed as f32 / 10.)
            }
            if course < 3600 {
                t.course = Some(course as f64 / 10.);
                t.motion += &format!(" {:.1}°", course as f32 / 10.)
            }
            if k == 19 && b.len() >= 33 {
                t.name = ship_name(b, 143);
                if b.len() >= 39 {
                    t.vessel = vessel(b, 263, None, Some(271))
                }
            }
        }
        5 if b.len() >= 53 => {
            t.name = ship_name(b, 112);
            t.vessel = vessel(b, 232, Some(70), Some(240));
            let dest = ship_name(b, 302);
            if !dest.is_empty() {
                t.vessel += &format!("  Destination {dest}")
            }
        }
        24 if b.len() >= 21 && f(38, 2) == 1 => {
            t.vessel = vessel(b, 40, Some(90), (mmsi / 10_000_000 != 98).then_some(132));
        }
        24 if b.len() >= 20 && f(38, 2) == 0 => t.name = ship_name(b, 40),
        _ => return None,
    }
    Some(t)
}
fn ship_name(b: &[u8], i: usize) -> String {
    ship_string(b, i, 20)
}
fn ship_string(b: &[u8], i: usize, n: usize) -> String {
    (0..n)
        .map(|j| bits(b, i + j * 6, 6) as u8)
        .take_while(|&x| x != 0)
        .map(|x| if x < 32 { (x + 64) as char } else { x as char })
        .collect::<String>()
        .trim()
        .into()
}
fn coord(s: &str, deg: usize, pos: char, neg: char) -> Option<f64> {
    let d = s.get(..deg)?.parse::<u32>().ok()?;
    let min = s.get(deg..deg + 5)?.parse::<f64>().ok()?;
    if !(0.0..60.).contains(&min) {
        return None;
    }
    let sign = match s.chars().last()? {
        c if c == pos => 1.,
        c if c == neg => -1.,
        _ => return None,
    };
    Some(sign * (d as f64 + min / 60.))
}
pub(crate) fn base91(bytes: &[u8]) -> Option<u32> {
    if bytes.len() != 4 {
        return None;
    }
    bytes.iter().try_fold(0u32, |a, &x| {
        (33..=123).contains(&x).then(|| a * 91 + u32::from(x - 33))
    })
}
fn compressed(s: &str, t: &mut Track) -> Option<()> {
    let b = s.as_bytes().get(..13)?;
    if !matches!(b[0], b'/'|b'\\'|b'A'..=b'Z'|b'a'..=b'j') || !(33..=126).contains(&b[9]) {
        return None;
    }
    let y = 90. - f64::from(base91(&b[1..5])?) / 380926.;
    let x = f64::from(base91(&b[5..9])?) / 190463. - 180.;
    if y.abs() > 90. || x.abs() > 180. {
        return None;
    }
    t.pos = Some((y, x));
    if b[9] == b'_' {
        t.name = "Weather ".into();
    }
    if (33..=123).contains(&b[10]) && (33..=123).contains(&b[11]) && (33..=96).contains(&b[12]) {
        let (c, v) = (b[10] - 33, b[11] - 33);
        if (b[12] - 33) & 24 == 16 {
            let ft = 1.002_f64.powi(i32::from(c) * 91 + i32::from(v)).round() as i32;
            t.alt = format!("{ft} ft");
            t.feet = Some(ft);
        } else if c < 90 && b[9] != b'_' {
            let deg = u16::from(c) * 4;
            let speed = 1.08_f64.powi(i32::from(v)) - 1.;
            t.speed = Some(speed);
            t.course = Some(f64::from(deg));
            t.motion = format!("{speed:.0} kt {deg:03}° track");
        }
    }
    Some(())
}
fn aprs(b: &[u8]) -> Option<Track> {
    let src = b.get(7..14)?;
    let mut id = src[..6]
        .iter()
        .map(|c| (c >> 1) as char)
        .collect::<String>()
        .trim()
        .to_string();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let ssid = src[6] >> 1 & 15;
    if ssid > 0 {
        id += &format!("-{ssid}")
    }
    let mut i = 14;
    while b.get(i - 1)? & 1 == 0 {
        i += 7;
        if i > 70 {
            return None;
        }
    }
    if b.get(i..i + 2)? != [3, 240] {
        return None;
    }
    let raw = b.get(i + 2..)?;
    if matches!(raw.first(), Some(b'\'' | b'`')) {
        return mic_e(b, raw, Track::new(id));
    }
    let text = std::str::from_utf8(raw).ok()?.trim_end();
    if !text.is_ascii() || text.chars().any(char::is_control) {
        return None;
    }
    let mut t = Track::new(id);
    let mut body = text;
    let offset = match text.as_bytes().first()? {
        b'!' | b'=' => 1,
        b'/' | b'@' => 8,
        b':' => {
            t.name = format!("To {}  {}", text.get(1..10)?.trim(), text.get(11..)?);
            return Some(t);
        }
        b'_' => 0,
        _ => {
            t.name = text.into();
            return Some(t);
        }
    };
    if offset > 0 {
        let s = text.get(offset..)?;
        if !s.as_bytes().first()?.is_ascii_digit() {
            compressed(s, &mut t)?;
            body = s.get(13..)?;
        } else if let (Some(y), Some(x)) = (
            coord(s.get(..8)?, 2, 'N', 'S'),
            coord(s.get(9..18)?, 3, 'E', 'W'),
        ) {
            if y.abs() <= 90. && x.abs() <= 180. {
                t.pos = Some((y, x))
            }
            body = s.get(19..)?;
            if s.as_bytes()[18] == b'_' {
                t.name.push_str("Weather ")
            }
        }
    } else {
        t.name.push_str("Weather ")
    }
    if t.name.starts_with("Weather") {
        if body.get(3..4) == Some("/") {
            t.motion = format!("wind {}° {} mph", body.get(..3)?, body.get(4..7)?)
        }
        for (code, label, unit, n) in [
            ('t', "temp", "°F", 3),
            ('g', "gust", " mph", 3),
            ('h', "humidity", "%", 2),
            ('r', "rain", " in/h", 3),
        ] {
            if let Some(value) = body
                .split_once(code)
                .and_then(|(_, v)| v.get(..n))
                .and_then(|s| s.parse::<i32>().ok())
            {
                let amount = match code {
                    'r' => format!("{:.2}", value as f32 / 100.),
                    'h' if value == 0 => "100".into(),
                    _ => value.to_string(),
                };
                t.name += &format!("{label} {amount}{unit} ");
            }
        }
    }
    if t.pos.is_some() && !t.name.starts_with("Weather") {
        // Uncompressed APRS course/speed extension. Weather uses the same
        // field for wind direction and mph, never for target motion.
        if text.as_bytes()[offset].is_ascii_digit()
            && let Some((a, s)) = body.get(..7).and_then(|s| s.split_once('/'))
            && a.len() == 3
            && a.bytes().chain(s.bytes()).all(|c| c.is_ascii_digit())
            && let (Ok(track @ 1..=360), Ok(knots)) = (a.parse::<u16>(), s.parse::<u16>())
        {
            t.speed = Some(knots.into());
            t.course = Some((track % 360).into());
            t.motion = format!("{knots} kt {:03}° track", track % 360);
            body = &body[7..];
        }
        if let Some(ft) = body
            .split_once("/A=")
            .and_then(|(_, s)| s.get(..6))
            .and_then(|s| s.parse::<i32>().ok())
        {
            t.feet = Some(ft);
            t.alt = format!("{ft} ft");
        }
    }
    t.name += body;
    Some(t)
}
pub(super) struct Packet {
    paths: [Hdlc; 8],
    clock: Clock,
    pub accepted: u64,
    tone: Option<Tones>,
    samples: u64,
    last: u64,
    avg: f32,
}
impl Packet {
    pub fn rejected(&self) -> u64 {
        self.clock.path.rejected + self.paths.iter().map(|p| p.rejected).sum::<u64>()
    }
    pub fn new(aprs: bool) -> Self {
        Self {
            paths: Default::default(),
            clock: Default::default(),
            accepted: 0,
            tone: aprs.then(|| Tones::new(40, 1200., 2200.)),
            samples: 0,
            last: 0,
            avg: 0.,
        }
    }
    pub fn push(&mut self, x: f32) -> Option<Track> {
        self.samples += 1;
        let (path, level, score, period) = if let Some(t) = &mut self.tone {
            t.add(x);
            if !self.samples.is_multiple_of(5) {
                return None;
            }
            let likelihood = t.contrast();
            (
                (self.samples / 5 % 8) as usize,
                likelihood > 0.,
                likelihood,
                8.,
            )
        } else {
            self.avg += 0.36 * (x - self.avg);
            ((self.samples % 5) as usize, self.avg > 0., x, 5.)
        };
        let adaptive = self.clock.advance(score, period);
        let frame = self.paths[path].bit(level).or(adaptive)?;
        if self.samples - self.last < 48 {
            return None;
        }
        let report = if self.tone.is_some() {
            aprs(&frame)
        } else {
            ais(&frame)
        }?;
        self.last = self.samples;
        self.accepted += 1;
        Some(report)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn wire(mut b: Vec<u8>) -> Vec<bool> {
        b.extend_from_slice(&(!crc(&b)).to_le_bytes());
        let flag = [false, true, true, true, true, true, true, false];
        let mut seq = flag.repeat(6);
        let mut run = 0;
        for v in b {
            for i in 0..8 {
                let bit = v >> i & 1 != 0;
                seq.push(bit);
                run = if bit { run + 1 } else { 0 };
                if run == 5 {
                    seq.push(false);
                    run = 0
                }
            }
        }
        seq.extend(flag.repeat(2));
        seq
    }
    fn feed(b: Vec<u8>, afsk: bool) -> Track {
        let seq = wire(b);
        let mut d = Packet::new(afsk);
        let mut level = false;
        let mut out = vec![];
        let mut phase = 0.0f32;
        for bit in seq {
            level ^= !bit;
            for _ in 0..if afsk { 40 } else { 5 } {
                phase += std::f32::consts::TAU * if level { 1200. } else { 2200. } / 48000.;
                if let Some(t) = d.push(if afsk {
                    phase.sin()
                } else if level {
                    1.
                } else {
                    -1.
                }) {
                    out.push(t)
                }
            }
        }
        assert_eq!(out.len(), 1);
        out.pop().unwrap()
    }
    #[test]
    fn mic_e_and_static_vessel_fields() {
        let dst = b"490S5P".map(|x| x << 1);
        let raw = [39, 100, 29, 103, 30, 78, 118, 62, 47];
        let t = mic_e(&dst, &raw, Track::default()).unwrap();
        assert_eq!(t.speed, Some(25.));
        assert_eq!(t.course, Some(90.));
        let (lat, lon) = t.pos.unwrap();
        assert!((lat - 49.058333).abs() < 0.00001 && (lon + 72.029167).abs() < 0.00001);
        assert!(mic_e(&dst, &raw[..7], Track::default()).is_none());
        let mut b = [0u8; 53];
        for (start, n, x) in [
            (0, 6, 5u32),
            (8, 30, 123456789),
            (70, 6, 1),
            (112, 6, 2),
            (232, 8, 70),
            (240, 9, 52),
            (249, 9, 8),
            (258, 6, 13),
            (264, 6, 4),
            (302, 6, 3),
        ] {
            for j in 0..n {
                b[(start + j) / 8] |= (((x >> (n - 1 - j)) & 1) as u8) << (7 - (start + j) % 8);
            }
        }
        let t = ais(&b).unwrap();
        assert_eq!(t.name, "B");
        assert_eq!(t.vessel, "A  Cargo type 70  60 x 17 m  Destination C");
    }
    #[test]
    fn auxiliary_craft_do_not_inherit_mothership_bits_as_dimensions() {
        let mut b = [0u8; 21];
        b[0] = 24 << 2;
        b[5] = 37;
        b[16..20].fill(255);
        for id in [980123456u32, 123456789] {
            b[1..5].copy_from_slice(&((id << 2) | 1).to_be_bytes());
            let report = ais(&b).unwrap();
            assert_eq!(report.vessel.contains(" x "), id == 123456789);
        }
    }
    #[test]
    fn biased_ais_and_drifting_afsk() {
        for afsk in [false, true] {
            let mut b = vec![0; 21];
            b[0] = 4;
            b[1..5].copy_from_slice(&(123456789u32 << 2).to_be_bytes());
            if afsk {
                b = b"APRS   N0CALL ".iter().map(|x| x << 1).collect();
                b[13] = 0x63;
                b.extend([3, 240]);
                b.extend(b"!4903.50N/07201.75W-Test");
            }
            let mut d = Packet::new(afsk);
            let mut level = false;
            let mut phase = 0f32;
            for (i, bit) in wire(b).into_iter().enumerate() {
                level ^= !bit;
                let len = if afsk {
                    40 + usize::from(i % 6 == 0)
                } else {
                    5 + usize::from(i % 67 == 0)
                };
                for _ in 0..len {
                    phase += std::f32::consts::TAU * if level { 1208. } else { 2208. } / 48000.;
                    d.push(if afsk {
                        phase.sin()
                    } else if level {
                        1.8
                    } else {
                        0.2
                    });
                }
            }
            assert_eq!(d.accepted, 1, "afsk {afsk}");
        }
    }
    #[test]
    fn dual_ais_one_capture_two_ships() {
        use crate::{
            decoder::{Decoder, Kind},
            dsp::Vfo,
            engine::Tuning,
            options::Options,
        };
        use rustfft::num_complex::Complex32 as C;
        const RATE: usize = 1_024_000;
        let opt = Options {
            decoder: Kind::AisDual,
            decoder_vfo: 1,
            ..Default::default()
        };
        let tuning = |offset| Tuning {
            center: 162000000,
            vfos: vec![Vfo {
                offset,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(Decoder::new(&opt, RATE as u32, &tuning(0)).is_err());
        assert!(Decoder::new(&opt, 64000, &tuning(-25000)).is_err());
        let frames = [123456789u32, 987654321].map(|id| {
            let mut b = vec![0; 21];
            b[0] = 4;
            b[1..5].copy_from_slice(&(id << 2).to_be_bytes());
            let mut high = false;
            wire(b)
                .into_iter()
                .map(|bit| {
                    high ^= !bit;
                    high
                })
                .collect::<Vec<_>>()
        });
        let mut phase = [0f64; 2];
        let samples = (0..RATE / 3)
            .map(|i| {
                let mut sum = C::ZERO;
                for (k, bits) in frames.iter().enumerate() {
                    let Some(high) = bits.get(i * 9600 / RATE) else {
                        continue;
                    };
                    let freq = [-25000., 25000.][k] + if *high { 2400. } else { -2400. };
                    phase[k] += std::f64::consts::TAU * freq / RATE as f64;
                    sum += C::from_polar(0.35, phase[k] as f32);
                }
                sum
            })
            .collect::<Vec<_>>();
        for v in [-25000, 25000] {
            let t = tuning(v);
            let mut d = Decoder::new(&opt, RATE as u32, &t).unwrap().unwrap();
            let mut result = None;
            for block in samples.chunks(4073) {
                if let Some(u) = d.process(block, &t.vfos[0], t.center, &mut []).unwrap() {
                    result = u.traffic;
                }
            }
            let r = result.unwrap();
            assert_eq!(r.unique, 2);
            for id in ["123456789", "987654321"] {
                assert!(r.tracks.iter().any(|t| t.id == id));
            }
        }
    }

    // Exercise the complete channel mixer, anti-alias filter, discriminator
    // and packet reader with a stronger unwanted carrier 16 kHz away.
    #[test]
    fn adjacent_carrier_does_not_hide_packets() {
        use crate::{
            decoder::{Decoder, Kind},
            dsp::Vfo,
            engine::Tuning,
            options::Options,
        };
        use rustfft::num_complex::Complex32 as C;
        use std::f64::consts::TAU;
        const RATE: u32 = 1024000;
        for kind in [Kind::Ais, Kind::Aprs] {
            let afsk = kind == Kind::Aprs;
            let frame = if afsk {
                let mut b = b"APRS   N0CALL ".iter().map(|x| x << 1).collect::<Vec<_>>();
                b[13] = 0x63;
                b.extend([3, 240]);
                b.extend(b"!4903.50N/07201.75W-Test");
                b
            } else {
                let mut b = vec![0; 21];
                b[0] = 4;
                b[1..5].copy_from_slice(&(123456789u32 << 2).to_be_bytes());
                b
            };
            let v = Vfo {
                offset: 245000,
                ..Default::default()
            };
            let t = Tuning {
                center: 144145000,
                vfos: vec![v.clone()],
                ..Default::default()
            };
            let opt = Options {
                decoder: kind,
                decoder_vfo: 1,
                ..Default::default()
            };
            let mut d = Decoder::new(&opt, RATE, &t).unwrap().unwrap();
            let baud = if afsk { 1200 } else { 9600 };
            let mut phase = 0.;
            let mut audio: f64 = 0.;
            let mut levels = wire(frame);
            let mut high = false;
            for bit in &mut levels {
                high ^= !*bit;
                *bit = high;
            }
            let mut samples = Vec::new();
            let step = TAU / f64::from(RATE);
            for i in 0..levels.len() * RATE as usize / baud {
                let high = levels[i * baud / RATE as usize];
                audio += step * if high { 1200. } else { 2200. };
                let dev = if afsk {
                    2500. * audio.sin()
                } else if high {
                    2400.
                } else {
                    -2400.
                };
                phase += step * (245000. + 750. + dev);
                let other = step * i as f64 * 261000.;
                samples.push(
                    C::from_polar(0.32, (phase % TAU) as f32)
                        + C::from_polar(0.48, (other % TAU) as f32),
                );
            }
            let mut reports = String::new();
            for block in samples.chunks(4073) {
                if let Some(update) = d.process(block, &v, t.center, &mut []).unwrap() {
                    reports += &update.message;
                }
            }
            assert!(
                reports.contains(if afsk { "N0CALL" } else { "123456789" }),
                "{kind:?}: {reports}"
            );
        }
    }
    #[test]
    fn ships() {
        let mut b = vec![0u8; 21];
        for (i, n, x) in [
            (0, 6, 1),
            (8, 30, 123456789),
            (50, 10, 45),
            (61, 28, -600000),
            (89, 27, 1200000),
            (116, 12, 1000),
        ] {
            for j in 0..n {
                b[(i + j) / 8] |= (((x >> (n - 1 - j)) & 1) as u8) << (7 - (i + j) % 8)
            }
        }
        let t = feed(b, false);
        assert_eq!(t.pos, Some((2., -1.)));
        assert_eq!(t.motion, "4.5 kt 100.0°");
    }
    #[test]
    fn weather_and_message() {
        let mut b = b"APRS   N0CALL ".iter().map(|x| x << 1).collect::<Vec<_>>();
        b[13] = 0x63;
        b.extend([3, 240]);
        let t = feed(
            [&b[..], b"!4903.50N/07201.75W_180/005g007t068h80"].concat(),
            true,
        );
        assert_eq!(t.id, "N0CALL-1");
        assert!(t.name.contains("68°F"));
        assert_eq!(t.course, None);
        let compressed = aprs(&[&b[..], b"!/5L!!<*e7>7P[Mobile"].concat()).unwrap();
        let (y, x) = compressed.pos.unwrap();
        assert!((y - 49.5).abs() < 0.0001 && (x + 72.75).abs() < 0.0001);
        assert_eq!(compressed.name, "Mobile");
        assert_eq!(compressed.course, Some(88.));
        assert!(aprs(&[&b[..], b"!/5L!!<*"].concat()).is_none());
        assert!(aprs(&[&b[..], b"!/5L!!<*e~>7P[Bad"].concat()).is_none());
        let fix = aprs(&[&b[..], b"!4903.50N/07201.75W>360/012/A=001234"].concat()).unwrap();
        assert_eq!(
            (fix.speed, fix.course, fix.feet),
            (Some(12.), Some(0.), Some(1234))
        );
        assert!(t.pos.unwrap().1 < -72.);
        assert_eq!(
            aprs(&[&b[..], b":TEST     :Hello"].concat()).unwrap().name,
            "To TEST  Hello"
        );
    }
}
