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
        "{org} {label} ({event})  County codes {}  Expires {} UTC  Issued {} UTC",
        areas.join(", "),
        end.format("%b %d %H:%M %Y"),
        date.format("%b %d %H:%M %Y")
    ))
}
// Keep the event, originator, time, duration and sender intact. Never
// combine two different, valid sets of area codes into a new warning.
pub(crate) fn vote(a: u8, b: u8, c: u8) -> Option<u8> {
    if a == b || a == c {
        Some(a)
    } else if b == c {
        Some(b)
    } else {
        None
    }
}
fn consensus(a: &str, b: &str, c: &str) -> Option<String> {
    let split = a.find('+')?;
    if split < 19
        || ![a, b, c].iter().all(|s| {
            s.is_ascii()
                && s.len() == a.len()
                && s.starts_with(&a[..13])
                && s.ends_with(&a[split..])
                && s.find('+') == Some(split)
        })
    {
        return None;
    }
    let mut result = String::with_capacity(a.len());
    for ((x, y), z) in a.bytes().zip(b.bytes()).zip(c.bytes()) {
        result.push(vote(x, y, z)? as char);
    }
    for s in [a, b, c] {
        let mut diff = s.bytes().zip(result.bytes()).filter(|(x, y)| x != y);
        let (x, y) = diff.next()?;
        if x.is_ascii_digit() || !y.is_ascii_digit() || diff.next().is_some() {
            return None;
        }
    }
    Some(result)
}

#[cfg(any(feature = "gui", target_os = "ios", test))]
pub(crate) fn expired(message: &str, now: chrono::NaiveDateTime) -> bool {
    message
        .split_once("  Expires ")
        .and_then(|(_, s)| s.split_once(" UTC"))
        .and_then(|(end, _)| chrono::NaiveDateTime::parse_from_str(end, "%b %d %H:%M %Y").ok())
        .is_some_and(|end| end <= now)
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
        self.accept(s)
    }
    fn accept(&mut self, s: String) -> Option<String> {
        self.seen.retain(|v| self.time - v.1 < 48_000 * 20);
        if let Some((_, time, sent)) = self.seen.iter_mut().find(|v| v.0 == s) {
            if *sent || self.time - *time < 24_000 {
                return None;
            }
            *sent = true;
            return Self::confirmed(&s);
        }
        for (i, (a, first, sent)) in self.seen.iter().enumerate() {
            if *sent || self.time - first < 48_000 {
                continue;
            }
            for (b, second, used) in self.seen.iter().skip(i + 1) {
                if *used || second - first < 24_000 || self.time - second < 24_000 {
                    continue;
                }
                if let Some(header) = consensus(a, b, &s)
                    && !self.seen.iter().any(|p| p.0 == header && p.2)
                    && let Some(alert) = Self::confirmed(&header)
                {
                    if self.seen.len() >= 16 {
                        self.seen.pop_front();
                    }
                    self.seen.push_back((header, self.time, true));
                    return Some(alert);
                }
            }
        }
        if self.seen.len() >= 16 {
            self.seen.pop_front();
        }
        self.seen.push_back((s, self.time, false));
        None
    }
    fn confirmed(s: &str) -> Option<String> {
        let now = Utc::now();
        let day = s.split_once('+')?.1.get(5..8)?.parse::<i32>().ok()?;
        let diff = day - now.ordinal() as i32;
        parse(
            s,
            now.year()
                + if diff > 180 {
                    -1
                } else if diff < -180 {
                    1
                } else {
                    0
                },
        )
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

#[test]
fn recover_only_three_separate_erased_bursts() {
    let h = "ZCZC-WXR-RWT-012345+0030-3652350-KXXX/NWS-";
    let mut d = Same::new();
    for (i, area) in ["?12345", "0?2345", "01?345"].iter().enumerate() {
        d.time = i as u64 * 48000;
        let s = h.replace("012345", area);
        let r = d.accept(s.clone());
        assert_eq!(r.is_some(), i == 2);
        assert!(d.accept(s).is_none());
    }
    assert!(
        consensus(
            h,
            &h.replace("012345", "012346"),
            &h.replace("012345", "012245")
        )
        .is_none()
    );
    let alert = parse(h, 2025).unwrap();
    let at = NaiveDate::from_ymd_opt(2026, 1, 1)
        .unwrap()
        .and_hms_opt(0, 20, 0)
        .unwrap();
    assert!(expired(&alert, at));
    assert!(!expired(&alert, at - Duration::seconds(1)));
}
