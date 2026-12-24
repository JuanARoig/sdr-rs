use super::Tones;
use chrono::{Datelike, Duration, NaiveDate, Utc};

pub(crate) fn minutes(s: &str) -> Option<u32> {
    if s.len() != 4 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = s.parse::<u32>().ok()?;
    (n % 100 < 60).then_some(n / 100 * 60 + n % 100)
}
fn parse(header: &str, year: i32) -> Option<String> {
    let (head, tail) = header.split_once('+')?;
    let mut parts = head.split('-');
    if parts.next()? != "ZCZC" {
        return None;
    }
    let org = parts.next()?;
    let event = parts.next()?;
    if ![org, event]
        .iter()
        .all(|s| s.len() == 3 && s.bytes().all(|x| x.is_ascii_uppercase()))
    {
        return None;
    }
    let areas = parts.collect::<Vec<_>>();
    if !(1..=31).contains(&areas.len())
        || areas
            .iter()
            .any(|s| s.len() != 6 || !s.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let mut parts = tail.split('-');
    let length = minutes(parts.next()?)?;
    let stamp = parts.next()?;
    if !(1..=360).contains(&length)
        || stamp.len() != 7
        || parts.next()?.len() != 8
        || !parts.next()?.is_empty()
        || parts.next().is_some()
    {
        return None;
    }
    let time = minutes(stamp.get(3..)?)?;
    if time >= 1440 {
        return None;
    }
    let day = stamp.get(..3)?.parse().ok()?;
    let date = NaiveDate::from_yo_opt(year, day)?.and_hms_opt(time / 60, time % 60, 0)?;
    let end = date + Duration::minutes(length as i64);
    let label = match event {
        "TOR" => "Tornado warning",
        "SVR" => "Severe thunderstorm warning",
        "FFW" => "Flash flood warning",
        "FLW" => "Flood warning",
        "HUR" => "Hurricane warning",
        "SMW" => "Special marine warning",
        "WSW" => "Winter storm warning",
        "TOA" => "Tornado watch",
        "SVA" => "Severe thunderstorm watch",
        "RWT" => "Weekly test",
        "RMT" => "Monthly test",
        _ => "Event",
    };
    Some(format!(
        "{org} {label} ({event})  County codes {}  Expires {} UTC",
        areas.join(", "),
        end.format("%b %d %H:%M")
    ))
}
#[derive(Default)]
struct Path {
    shift: u64,
    buf: String,
    count: u8,
}
impl Path {
    fn bit(&mut self, one: bool) -> Option<String> {
        self.shift = (self.shift >> 1) | (u64::from(one) << 39);
        if self.shift == u64::from_le_bytes(*b"ZCZC-\0\0\0") {
            self.buf = "ZCZC-".into();
            self.count = 0;
            return None;
        }
        if self.buf.is_empty() {
            return None;
        }
        self.count += 1;
        if self.count < 8 {
            return None;
        }
        self.count = 0;
        let b = (self.shift >> 32) as u8;
        if !(32..=126).contains(&b) || self.buf.len() >= 268 {
            self.buf.clear();
            return None;
        }
        self.buf.push(b as char);
        if self.buf.split_once('+').is_some_and(|(_, s)| s.len() == 22) {
            return Some(std::mem::take(&mut self.buf));
        }
        None
    }
}
pub(super) struct Same {
    tone: Tones,
    paths: [Path; 8],
    phase: usize,
    index: usize,
    time: u64,
    seen: std::collections::VecDeque<(String, u64, bool)>,
}
impl Same {
    pub fn new() -> Self {
        Self {
            tone: Tones::new(92, 2083.3333, 1562.5),
            paths: Default::default(),
            phase: 0,
            index: 0,
            time: 0,
            seen: Default::default(),
        }
    }
    pub fn push(&mut self, x: f32) -> Option<String> {
        self.time += 1;
        self.tone.add(x);
        self.phase += 200;
        if self.phase < 2304 {
            return None;
        }
        self.phase -= 2304;
        self.index = (self.index + 1) % 8;
        let s = self.paths[self.index].bit(self.tone.high())?;
        self.seen.retain(|v| self.time - v.1 < 48_000 * 20);
        if let Some((_, time, sent)) = self.seen.iter_mut().find(|v| v.0 == s) {
            if *sent || self.time - *time < 24000 {
                return None;
            }
            *sent = true;
            let now = Utc::now();
            let day = s.split_once('+')?.1.get(5..8)?.parse::<i32>().ok()?;
            let diff = day - now.ordinal() as i32;
            return parse(
                &s,
                now.year()
                    + if diff > 180 {
                        -1
                    } else if diff < -180 {
                        1
                    } else {
                        0
                    },
            );
        }
        if self.seen.len() >= 16 {
            self.seen.pop_front();
        }
        self.seen.push_back((s, self.time, false));
        None
    }
}
#[test]
fn repeated_warning() {
    let s = "ZCZC-WXR-TOR-012345-012346+0030-3652350-KXXX/NWS-";
    let report = parse(s, 2025).unwrap();
    assert!(report.contains("Jan 01 00:20") && report.contains("012346"));
    assert!(parse(&s.replace("0030", "0060"), 2025).is_none());
    let mut d = Same::new();
    let mut hits = 0;
    let mut phase = 0.0f32;
    for _ in 0..3 {
        let mut tick = 0;
        for b in [0xabu8; 16].into_iter().chain(s.bytes()) {
            for i in 0..8 {
                while tick < 2304 {
                    phase += std::f32::consts::TAU
                        * if b >> i & 1 == 1 { 2083.3333 } else { 1562.5 }
                        / 48000.;
                    hits += d.push(phase.sin()).is_some() as i32;
                    tick += 25;
                }
                tick -= 2304;
            }
        }
        for _ in 0..48000 {
            hits += d.push(0.).is_some() as i32
        }
    }
    assert_eq!(hits, 1);
}
