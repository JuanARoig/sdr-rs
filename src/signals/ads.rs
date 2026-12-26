//! 1090ES DF17. One half-bit per sample after the channel tap.
use super::{Position, Track, bits};
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Air {
    power: VecDeque<f32>,
    time: u64,
    pub rejected: u64,
    pairs: VecDeque<(u32, bool, u64, u32, u32)>,
}
pub(crate) fn crc(data: &[u8]) -> u32 {
    let mut r = 0u32;
    for &byte in data {
        r ^= u32::from(byte) << 16;
        for _ in 0..8 {
            r = (r << 1) ^ if r & 0x800000 != 0 { 0x1fff409 } else { 0 };
        }
    }
    r
}

fn zones(lat: f64) -> i32 {
    if lat.abs() >= 87. {
        return if lat.abs() == 87. { 2 } else { 1 };
    }
    let angle = 1. - (1. - (std::f64::consts::PI / 30.).cos()) / lat.to_radians().cos().powi(2);
    (std::f64::consts::TAU / angle.clamp(-1., 1.).acos()).floor() as i32
}
/// ADS-B TC 28, subtype 1. Mode A has four interleaved octal digits.
pub(crate) fn squawk(field: u32) -> u16 {
    let digit = |bit: u32| {
        (((field >> bit) & 1) | ((field >> (bit - 2) & 1) << 1) | ((field >> (bit - 4) & 1) << 2))
            as u16
    };
    digit(11) * 1000 + digit(5) * 100 + digit(12) * 10 + digit(4)
}

/// Local surface CPR is only meaningful near a known receiver.
/// Do not use the airborne traffic estimate to resolve the ambiguity.
#[cfg(any(feature = "gui", target_os = "ios", test))]
pub(crate) fn ground_fix((y, x, odd): (u32, u32, bool), (lat, lon): Position) -> Option<Position> {
    let resolve = |home: f64, n: i32, code: u32| {
        let step = 90. / f64::from(n.max(1));
        let fraction = f64::from(code) / 131072.;
        step * ((home / step - fraction + 0.5).floor() + fraction)
    };
    let north = resolve(lat, 60 - i32::from(odd), y);
    if north.abs() > 90. {
        return None;
    }
    let east = resolve(lon, zones(north) - i32::from(odd), x);
    Some((north, (east + 180.).rem_euclid(360.) - 180.))
}
fn global(e: (u32, u32), o: (u32, u32), odd: bool) -> Option<Position> {
    let norm = |x: u32| x as f64 / 131072.;
    let j = (59. * norm(e.0) - 60. * norm(o.0) + 0.5).floor() as i32;
    let lat = |n: i32, x| {
        let y = 360. / n as f64 * (j.rem_euclid(n) as f64 + norm(x));
        if y >= 270. { y - 360. } else { y }
    };
    let (a, b) = (lat(60, e.0), lat(59, o.0));
    let nl = zones(a);
    if a.abs() > 90. || b.abs() > 90. || nl != zones(b) {
        return None;
    }
    let n = (nl - i32::from(odd)).max(1);
    let m = (norm(e.1) * (nl - 1) as f64 - norm(o.1) * nl as f64 + 0.5).floor() as i32;
    let x = 360. / n as f64 * (m.rem_euclid(n) as f64 + norm(if odd { o.1 } else { e.1 }));
    Some((
        if odd { b } else { a },
        if x >= 180. { x - 360. } else { x },
    ))
}
impl Air {
    pub fn push(&mut self, p: f32) -> Option<Track> {
        self.time += 1;
        self.power.push_back(p);
        if self.power.len() < 240 {
            return None;
        }
        let q = &self.power;
        let hi = q[0].min(q[2]).min(q[7]).min(q[9]);
        let mut msg = [0u8; 14];
        let valid = hi > 1e-12
            && hi > q[1].max(q[3]).max(q[6]).max(q[8]).max(q[10])
            && hi * 4. > q[4] + q[5] + q[11] + q[12] + q[13] + q[14] + q[15];
        if valid {
            for i in 0..112 {
                msg[i / 8] |= u8::from(q[16 + 2 * i] > q[17 + 2 * i]) << (7 - i % 8);
                if i == 4 && msg[0] >> 3 != 17 {
                    break;
                }
            }
        }
        self.power.pop_front();
        if !valid || msg[0] >> 3 != 17 {
            return None;
        }
        if crc(&msg) != 0 {
            self.rejected += 1;
            return None;
        }
        self.power.clear();
        self.report(&msg)
    }
    fn report(&mut self, b: &[u8]) -> Option<Track> {
        let f = |i, n| bits(b, i, n);
        let id = f(8, 24);
        let mut t = Track::new(format!("{id:06X}"));
        match f(32, 5) {
            1..=4 => {
                t.name = (0..8)
                    .map(|i| super::letter(f(40 + i * 6, 6)))
                    .collect::<String>()
                    .trim()
                    .into();
            }
            5..=8 => {
                t.surface = Some((f(54, 17), f(71, 17), f(53, 1) != 0));
                t.ground = true;
                t.alt = "Surface".into();
                let m = f(37, 7);
                t.speed = match m {
                    1 => Some(0.),
                    2..=8 => Some(f64::from(m - 1) / 8.),
                    9..=12 => Some(1. + f64::from(m - 9) / 4.),
                    13..=38 => Some(2. + f64::from(m - 13) / 2.),
                    39..=93 => Some(f64::from(m - 24)),
                    94..=108 => Some(70. + 2. * f64::from(m - 94)),
                    109..=123 => Some(100. + 5. * f64::from(m - 109)),
                    _ => None,
                };
                if f(44, 1) == 1 {
                    t.course = Some(f64::from(f(45, 7)) * 360. / 128.);
                }
                if let Some(k) = t.speed {
                    t.motion = format!("{k:.1} kt ground");
                }
                self.pairs.retain(|p| p.0 != id);
            }
            28 if f(37, 3) == 1 => {
                let status = [
                    "No emergency",
                    "General emergency",
                    "Medical",
                    "Minimum fuel",
                    "No communications",
                    "Unlawful interference",
                    "Downed aircraft",
                    "Reserved",
                ][f(40, 3) as usize];
                let code = f(43, 13);
                t.status = if code == 0 {
                    status.to_string()
                } else {
                    format!("Squawk {:04}   {status}", squawk(code))
                };
            }
            9..=18 | 20..=22 => {
                t.airborne = true;
                let alt = f(40, 12);
                if f(32, 5) >= 20 {
                    t.feet = Some((alt as f64 / 0.3048).round() as i32);
                    t.alt = format!("{alt} m GNSS")
                } else if alt & 16 != 0 {
                    t.feet = Some((((alt >> 1) & 0x7f0) | (alt & 15)) as i32 * 25 - 1000);
                    t.alt = format!(
                        "{} ft",
                        (((alt >> 1) & 0x7f0) | (alt & 15)) as i32 * 25 - 1000
                    )
                }
                let odd = f(53, 1) != 0;
                let coord = (f(54, 17), f(71, 17));
                self.pairs.retain(|&(k, o, at, ..)| {
                    self.time - at <= 20_000_000 && (k != id || o != odd)
                });
                if let Some(&(_, _, _, x, y)) = self.pairs.iter().find(|v| v.0 == id) {
                    t.pos = if odd {
                        global((x, y), coord, true)
                    } else {
                        global(coord, (x, y), false)
                    };
                }
                if self.pairs.len() >= 256 {
                    self.pairs.pop_front();
                }
                self.pairs.push_back((id, odd, self.time, coord.0, coord.1));
            }
            19 => {
                t.airborne = true;
                let sub = f(37, 3);
                if !(1..=4).contains(&sub) {
                    return None;
                }
                if let Some(v) = f(69, 9).checked_sub(1) {
                    t.vertical = Some((v as i32) * if f(68, 1) == 0 { 64 } else { -64 });
                }
                let factor = if sub.is_multiple_of(2) { 4. } else { 1. };
                if sub == 1 || sub == 2 {
                    let component = |i| {
                        Some(
                            (f(i + 1, 10).checked_sub(1)? as f64)
                                * factor
                                * if f(i, 1) == 1 { -1. } else { 1. },
                        )
                    };
                    let (e, n) = (component(45)?, component(56)?);
                    t.speed = Some(e.hypot(n));
                    if e != 0. || n != 0. {
                        t.course = Some(e.atan2(n).to_degrees().rem_euclid(360.));
                    }
                    t.motion = if let Some(track) = t.course {
                        format!(
                            "{:.0} kt {:03}° track",
                            e.hypot(n),
                            track.round() as u32 % 360
                        )
                    } else {
                        "0 kt".to_owned()
                    };
                } else if sub == 3 || sub == 4 {
                    if f(45, 1) != 0 {
                        t.motion = format!("{:03.0}° heading", f(46, 10) as f64 * 360. / 1024.)
                    }
                    if let Some(speed) = f(57, 10).checked_sub(1) {
                        t.motion += &format!(" {:.0} kt air", speed as f64 * factor)
                    }
                }
            }
            _ => return None,
        }
        Some(t)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn send(a: &mut Air, msg: &str) -> Option<Track> {
        let b = (0..28)
            .step_by(2)
            .map(|i| u8::from_str_radix(&msg[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>();
        let mut out = None;
        for i in 0..240 {
            let high = if i < 16 {
                [0, 2, 7, 9].contains(&i)
            } else {
                bits(&b, (i - 16) / 2, 1) == 1 - i as u32 % 2
            };
            out = a.push(if high { 1. } else { 0.001 }).or(out);
        }
        out
    }
    #[test]
    fn published_mode_s_frames() {
        let mut a = Air::default();
        assert!(send(&mut a, "8D40621D58C382D690C8AC2863A6").is_none());
        assert_eq!(
            send(&mut a, "8D4840D6202CC371C32CE0576098").unwrap().name,
            "KLM1023"
        );
        assert!(
            send(&mut a, "8D40621D58C386435CC412692AD6")
                .unwrap()
                .pos
                .is_none()
        );
        let t = send(&mut a, "8D40621D58C382D690C8AC2863A7").unwrap();
        assert_eq!(t.alt, "38000 ft");
        let (y, x) = t.pos.unwrap();
        assert!((y - 52.2572).abs() < 0.0001 && (x - 3.91937).abs() < 0.0001);
        a.time += 20_000_001;
        assert!(
            send(&mut a, "8D40621D58C386435CC412692AD6")
                .unwrap()
                .pos
                .is_none()
        );
        let t = send(&mut a, "8D485020994409940838175B284F").unwrap();
        assert!(t.motion.contains("159 kt"));
        assert_eq!(t.vertical, Some(-832));
        assert_eq!(t.course.unwrap().round(), 183.);
        assert!(a.rejected > 0);
    }
}

#[test]
fn aircraft_status_and_ground_vectors() {
    assert_eq!(squawk(0xaaa), 7700);
    assert_eq!(squawk(0x010), 1);
    let mut air = Air::default();
    let mut m = [0u8; 14];
    m[4] = (28 << 3) | 1;
    m[5] = 0x2a;
    m[6] = 0xaa;
    assert_eq!(
        air.report(&m).unwrap().status,
        "Squawk 7700   General emergency"
    );
    m[4] = 5 << 3;
    m[5] = 16;
    m[6] = 0;
    let t = air.report(&m).unwrap();
    assert!(t.ground && t.pos.is_none());
    assert_eq!(ground_fix((0, 0, false), (0.12, 0.1)), Some((0., 0.)));
    assert_eq!(ground_fix((0, 0, true), (0., 0.)), Some((0., 0.)));
}
