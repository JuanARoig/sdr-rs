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
                t.name = ship_name(b, 143)
            }
        }
        5 if b.len() >= 53 => t.name = ship_name(b, 112),
        24 if b.len() >= 20 && f(38, 2) == 0 => t.name = ship_name(b, 40),
        _ => return None,
    }
    Some(t)
}
fn ship_name(b: &[u8], i: usize) -> String {
    (0..20)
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
    let text = std::str::from_utf8(b.get(i + 2..)?).ok()?.trim_end();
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
    tone: Option<Tones>,
    samples: u64,
    last: u64,
    avg: f32,
}
impl Packet {
    pub fn rejected(&self) -> u64 {
        self.paths.iter().map(|p| p.rejected).sum()
    }
    pub fn new(aprs: bool) -> Self {
        Self {
            paths: Default::default(),
            tone: aprs.then(|| Tones::new(40, 1200., 2200.)),
            samples: 0,
            last: 0,
            avg: 0.,
        }
    }
    pub fn push(&mut self, x: f32) -> Option<Track> {
        self.samples += 1;
        let (path, level) = if let Some(t) = &mut self.tone {
            t.add(x);
            if !self.samples.is_multiple_of(5) {
                return None;
            }
            ((self.samples / 5 % 8) as usize, t.high())
        } else {
            self.avg += 0.36 * (x - self.avg);
            ((self.samples % 5) as usize, self.avg > 0.)
        };
        let frame = self.paths[path].bit(level)?;
        if self.samples - self.last < 48 {
            return None;
        }
        let report = if self.tone.is_some() {
            aprs(&frame)
        } else {
            ais(&frame)
        }?;
        self.last = self.samples;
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
