//! 978 MHz UAT downlink. At 25/12 MS/s, alternate discriminator
//! samples span the center of each symbol. Each alignment owns its sync.
use super::{Track, bits};

#[derive(Default)]
pub(super) struct Uat {
    paths: [Path; 2],
    phase: usize,
    ticks: u64,
    last: u64,
    pub corrected: u64,
    pub rejected: u64,
    pub unsupported: u64,
}
#[derive(Default)]
struct Path {
    word: u64,
    bytes: Vec<u8>,
    remaining: usize,
}
impl Path {
    fn push(&mut self, bit: bool) -> Option<(Vec<u8>, bool)> {
        self.word = (self.word << 1) | u64::from(bit);
        if self.remaining == 0 {
            if ((self.word ^ 0xeacdda4e2) & 0xfffffffff).count_ones() <= 2 {
                self.bytes.clear();
                self.remaining = 384;
            }
            return None;
        }
        self.remaining -= 1;
        if !self.remaining.is_multiple_of(8) {
            return None;
        }
        self.bytes.push(self.word as u8);
        if self.bytes.len() != 30 && self.remaining != 0 {
            return None;
        }
        let short = self.bytes.len() == 30;
        let mut block = [0; 255];
        let pad = 255 - self.bytes.len();
        block[pad..].copy_from_slice(&self.bytes);
        if crate::decoder::fec::uat(&mut block, short)
            && block[..pad].iter().all(|&x| x == 0)
            && (block[pad] >> 3 == 0) == short
        {
            self.remaining = 0;
            return Some((block[pad..].to_vec(), block[pad..] != self.bytes));
        }
        None
    }
}
impl Uat {
    pub fn push(&mut self, x: f32) -> Option<Track> {
        self.ticks += 1;
        self.phase ^= 1;
        let p = &mut self.paths[self.phase];
        let before = p.remaining;
        let Some((b, fixed)) = p.push(x > 0.) else {
            if before == 1 && self.ticks.saturating_sub(self.last) > 310 {
                self.rejected += 1;
            }
            return None;
        };
        if self.ticks - self.last < 100 {
            return None;
        }
        self.last = self.ticks;
        let Some(mut t) = decode_downlink(&b) else {
            self.unsupported += 1;
            return None;
        };
        t.repaired = fixed;
        self.corrected += u64::from(fixed);
        Some(t)
    }
}
pub(crate) fn vertical(code: u32, down: bool) -> Option<i32> {
    (1..=511)
        .contains(&code)
        .then(|| (code as i32 - 1) * if down { -64 } else { 64 })
}
fn decode_downlink(b: &[u8]) -> Option<Track> {
    let ty = b.first()? >> 3;
    if ty > 10 || b.len() < if ty == 0 { 18 } else { 34 } {
        return None;
    }
    let field = |i, n| bits(b, i, n);
    let id = field(8, 24);
    let addr = b[0] & 7;
    let mut t = Track::new(if addr == 0 {
        format!("{id:06X}")
    } else {
        format!("U{addr}-{id:06X}")
    });
    t.source = "978 UAT";
    let (y, x) = (field(32, 23), field(55, 24));
    let nic = field(92, 4);
    if y != 0 || x != 0 || nic != 0 {
        let angle = |v| f64::from(v) * 360. / 16777216.;
        let (lat, lon) = (angle(y), angle(x));
        t.pos = Some((
            if lat > 90. { lat - 180. } else { lat },
            if lon > 180. { lon - 360. } else { lon },
        ));
    }
    t.quality = format!("NIC {nic}");
    if let Some(a) = field(80, 12).checked_sub(1) {
        let ft = a as i32 * 25 - 1000;
        t.feet = Some(ft);
        t.alt = format!("{ft} ft{}", if field(79, 1) == 1 { " GNSS" } else { "" });
    }
    let state = field(96, 2);
    t.ground = state == 2;
    t.airborne = state < 2;
    if t.ground {
        t.speed = field(100, 10).checked_sub(1).map(f64::from);
        let angle = f64::from(field(112, 9)) * 360. / 512.;
        if let Some(k) = t.speed {
            t.motion = format!("{k:.0} kt ground");
        }
        match field(110, 2) {
            1 => t.course = Some(angle),
            2 => t
                .motion
                .push_str(&format!("  {:03}°M heading", angle.round() as u32 % 360)),
            3 => t
                .motion
                .push_str(&format!("  {:03}°T heading", angle.round() as u32 % 360)),
            _ => {}
        }
    }
    if t.airborne {
        t.vertical = vertical(field(123, 9), field(122, 1) != 0);
        let vel = |start| {
            Some(
                f64::from(field(start + 1, 10).checked_sub(1)?)
                    * if state == 1 { 4. } else { 1. }
                    * if field(start, 1) == 1 { -1. } else { 1. },
            )
        };
        if let (Some(n), Some(e)) = (vel(99), vel(110)) {
            let speed = e.hypot(n);
            t.speed = Some(speed);
            if speed > 0. {
                t.course = Some(e.atan2(n).to_degrees().rem_euclid(360.))
            }
            t.motion = format!("{speed:.0} kt");
        }
    }
    if matches!(ty, 1 | 3) {
        let code = field(136, 16) / (40 * 40);
        if code < 24 {
            t.category = super::ads::category(0xa0 + (code / 8) * 16 + code % 8);
        }
        let mut name = String::new();
        for i in 0..3 {
            let v = field(136 + i * 16, 16);
            for j in (0..if i == 0 { 2 } else { 3 }).rev() {
                name.push(
                    b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ  .."[(v / 40u32.pow(j) % 40) as usize]
                        as char,
                );
            }
        }
        if b[26] & 2 != 0 {
            t.name = name.trim().to_string()
        } else if name.trim().len() == 4 && name.trim().bytes().all(|b| matches!(b, b'0'..=b'7')) {
            t.status = format!("Squawk {}", name.trim());
        }
    }
    Some(t)
}

#[test]
fn short_downlink_repair_and_rejection() {
    // Downlink test vector from FlightAware dump978 sample-data.
    let hex = "00a66ef135445d525a0c05191190212048006cb82bc4d53a5b2bb0a8ec6e";
    for errors in [0, 1, 6, 8] {
        let mut b = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>();
        for (i, x) in b.iter_mut().take(errors).enumerate() {
            *x ^= i as u8 + 1;
        }
        let mut d = Uat::default();
        let mut events = vec![];
        for v in (0..36)
            .rev()
            .map(|i| ((0xeacdda4e2u64 >> i) & 1) as u32)
            .chain((0..240).map(|i| bits(&b, i, 1)))
            .chain(std::iter::repeat_n(0, 144))
        {
            for _ in 0..2 {
                if let Some(t) = d.push(if v == 1 { 1. } else { -1. }) {
                    events.push(t);
                }
            }
        }
        if errors > 6 {
            assert!(events.is_empty());
            continue;
        }
        assert_eq!(events.len(), 1);
        let t = &events[0];
        assert_eq!(t.id, "A66EF1");
        assert_eq!(t.feet, Some(1000));
        assert_eq!(t.repaired, errors > 0);
        assert!((t.pos.unwrap().0 - 37.45338).abs() < 0.0001);
    }
}

#[test]
fn downward_velocity_and_surface_movement_are_exclusive() {
    let mut raw = [0u8; 34];
    raw[0] = 8;
    raw[17..19].copy_from_slice(&(5u16 * 1600).to_be_bytes());
    raw[15] = 0x20;
    raw[16] = 0xb0;
    let t = decode_downlink(&raw).unwrap();
    assert_eq!(t.vertical, Some(-640));
    assert_eq!(t.category, "Heavy");
    assert!(t.airborne);
    raw[12] = 0x80;
    raw[13] = 0x55;
    raw[14] = 64;
    let t = decode_downlink(&raw).unwrap();
    assert!(t.ground && !t.airborne);
    assert_eq!(t.vertical, None);
    assert_eq!(t.speed, Some(20.));
    assert_eq!(t.course, Some(90.));
    raw[13] = 0;
    assert!(decode_downlink(&raw).unwrap().speed.is_none());
}
