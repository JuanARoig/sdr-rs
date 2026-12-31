//! Receive-only Mode S and 1090ES. All timeouts use the actual tap clock.
use super::{Position, Track, bits};
use std::collections::VecDeque;

type Pair = (u32, bool, u64, u32, u32);
pub(super) struct Air {
    // Mirrored window avoids wrapping or allocating during pulse detection.
    ring: [f32; 576],
    head: usize,
    filled: usize,
    rate: u32,
    time: u64,
    floor: f32,
    overlap: usize,
    next_fit: u64,
    pub recovered: u64,
    pub rejected: u64,
    pub corrected: u64,
    pub unsupported: u64,
    pub jumps: u64,
    pairs: VecDeque<Pair>,
    fixes: VecDeque<(u32, u64, Position)>,
    known: std::collections::BTreeMap<u32, u64>,
}
impl Default for Air {
    fn default() -> Self {
        Self::new(2_000_000)
    }
}
pub(crate) fn repair_allowed(df: u8, tc: u8, known: bool, weak: bool) -> bool {
    df == 17 && matches!(tc, 1..=4 | 19) && known && weak
}
pub(super) fn category(code: u32) -> &'static str {
    match code {
        0xa1 => "Light",
        0xa2 => "Small",
        0xa3 => "Large",
        0xa4 => "High vortex",
        0xa5 => "Heavy",
        0xa6 => "High performance",
        0xa7 => "Helicopter",
        0xb1 => "Glider",
        0xb2 => "Balloon",
        0xb3 => "Parachutist",
        0xb4 => "Ultralight",
        0xb6 => "UAV",
        0xb7 => "Spacecraft",
        0xc1 => "Emergency vehicle",
        0xc2 => "Service vehicle",
        0xc3..=0xc5 => "Obstacle",
        _ => "",
    }
}
fn label(df: u32, cf: u32) -> Option<(&'static str, u32)> {
    Some(match (df, cf) {
        (17, _) | (0, _) => ("", 0),
        (18, 0) => ("DF18", 1),
        (18, 1) => ("Non-ICAO", 2),
        (18, 2) => ("TIS-B", 3),
        (18, 5) => ("TIS-B non-ICAO", 4),
        (18, 6) => ("ADS-R", 5),
        _ => return None,
    })
}
fn distance(a: Position, b: Position) -> f64 {
    let d = |x: f64| (x.to_radians() / 2.).sin().powi(2);
    let h = d(a.0 - b.0) + a.0.to_radians().cos() * b.0.to_radians().cos() * d(a.1 - b.1);
    2. * 3440.065 * h.clamp(0., 1.).sqrt().asin()
}
pub(crate) fn credible(elapsed_ms: u64, metres: u64) -> bool {
    // 700 m/s plus a quantization and message timing allowance.
    elapsed_ms <= 30_000 && metres <= 1000 + elapsed_ms * 7 / 10
}
fn local((y, x): (u32, u32), odd: bool, home: Position) -> Option<Position> {
    let decode = |r: f64, c: u32, n: i32| {
        let s = 360. / f64::from(n.max(1));
        let f = f64::from(c) / 131072.;
        s * ((r / s - f + 0.5).floor() + f)
    };
    let lat = decode(home.0, y, 60 - i32::from(odd));
    let lon = decode(home.1, x, zones(lat) - i32::from(odd));
    (lat.abs() <= 90.).then_some((lat, (lon + 180.).rem_euclid(360.) - 180.))
}
// Byte-at-a-time Mode S parity. The table is built at compile time.
pub(crate) fn crc(data: &[u8]) -> u32 {
    const REMAINDER: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut r = (i as u32) << 16;
            let mut k = 0;
            while k < 8 {
                r = (r << 1) ^ if r & 0x800000 != 0 { 0x1fff409 } else { 0 };
                k += 1;
            }
            table[i] = r;
            i += 1;
        }
        table
    };
    data.iter().fold(0u32, |r, &byte| {
        ((r << 8) & 0xffffff) ^ REMAINDER[((r >> 16) as u8 ^ byte) as usize]
    })
}

// Decode the 100-foot, reflected Gray-code altitude. The ordering of
// D2,D4,A1..A4,B1..B4 and C1..C4 differs from the order on the wire.
fn altitude(ac: u32) -> Option<i32> {
    if ac & 0x40 != 0 {
        return None;
    } // Metric or reserved
    if ac & 0x10 != 0 {
        return Some((((ac >> 2) & 0x7e0) | ((ac >> 1) & 16) | (ac & 15)) as i32 * 25 - 1000);
    }
    let gray = |order: &[u32]| {
        let mut v = 0;
        let mut bit = 0;
        for &shift in order {
            bit ^= ((ac >> shift) & 1) as i32;
            v = 2 * v + bit;
        }
        v
    };
    let coarse = gray(&[2, 0, 11, 9, 7, 5, 3, 1]);
    let fine = match gray(&[12, 10, 8]) {
        7 => 5,
        n @ 1..=4 => n,
        _ => return None,
    };
    let hundreds = if coarse % 2 == 1 { 6 - fine } else { fine };
    Some(500 * coarse + 100 * hundreds - 1300)
}
pub(crate) fn cancellable(strict: bool, repaired: bool, df: u8, strong: bool) -> bool {
    !strict && !repaired && df == 17 && strong
}
pub(crate) fn selected_feet(code: u32) -> Option<u32> {
    (1..=2047).contains(&code).then(|| (code - 1) * 32)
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
// A sample straddling two PPM symbols contains energy from both.
// Fit the four preamble pulses, then retain just the two cheapest paths
// (previous bit 0/1). Match amplitudes, not power, under receiver noise.
// All timing values are tenths of a sample. No resampling or heap buffer.
#[cold]
fn sequence(q: &[f32], step: i32, floor: f32) -> Option<([u8; 14], i32)> {
    let weight =
        |start: i32, j: i32| ((start + step).min(j + 10) - start.max(j)).max(0) as f32 * 0.1;
    let mut phase = 0;
    let mut best = 0.;
    let mut energy = 0.;
    for offset in -6..=6 {
        let (mut dot, mut norm) = (0., 0.);
        for (j, &y) in q.iter().take(14).enumerate() {
            let mut w = 0.;
            for k in [0, 2, 7, 9] {
                w += weight(k * step + offset, j as i32 * 10);
            }
            dot += w * (y - floor);
            norm += w * w;
        }
        if dot > 0. && dot * dot > best * norm {
            best = dot * dot / norm;
            energy = dot / norm;
            phase = offset;
        }
    }
    if energy <= floor * 3. {
        return None;
    }
    let expected: [f32; 11] = std::array::from_fn(|i| (floor + energy * (i as f32 * 0.1)).sqrt());
    let mut cost = [f32::INFINITY, 0.];
    let mut trace = [[0u8; 2]; 112];
    for (i, row) in trace.iter_mut().enumerate() {
        let start = (16 + i as i32 * 2) * step + phase;
        // Adjacent bit cells share at most one sample. Compute the two
        // branch costs together and take just one square root per sample.
        let mut branches = [cost; 2];
        for k in start / 10..(start + 2 * step) / 10 {
            let Some(&y) = q.get(k as usize) else {
                continue;
            };
            let value = y.sqrt();
            let j = k * 10;
            let overlap = |left: i32| ((left + step).min(j + 10) - left.max(j)).max(0) as usize;
            let carry = overlap(start - step);
            for (bit, pair) in branches.iter_mut().enumerate() {
                let w = overlap(start + (1 - bit as i32) * step);
                let a = value - expected[w + carry];
                let b = value - expected[w];
                pair[0] += a * a;
                pair[1] += b * b;
            }
        }
        let mut next = [0.; 2];
        for (bit, pair) in branches.iter().enumerate() {
            row[bit] = u8::from(pair[1] < pair[0]);
            next[bit] = pair[row[bit] as usize];
        }
        cost = next;
    }
    let mut bit = usize::from(cost[1] < cost[0]);
    let mut m = [0u8; 14];
    for (i, row) in trace.iter().enumerate().rev() {
        m[i / 8] |= (bit as u8) << (7 - i % 8);
        bit = row[bit] as usize;
    }
    (m[0] >> 3 == 17 && crc(&m) == 0).then_some((m, phase))
}
// A 2.4 MS/s half-bit spans 12 tenths of a sample. The weights
// repeat after ten cells (five bits). Keep products in their original
// order so equal-power decisions and the weak-bit rule do not change.
#[derive(Clone, Copy)]
struct Bin {
    at: usize,
    weights: [f32; 3],
}
const fn grid(phase: i32) -> [Bin; 10] {
    let mut cells = [Bin {
        at: 0,
        weights: [0.; 3],
    }; 10];
    let mut i = 0;
    while i < 10 {
        let x = ((16 + i as i32) * 12 + phase) as usize;
        let w = x % 10;
        let b = w + 2;
        cells[i] = Bin {
            at: x / 10,
            weights: [
                (10 - w) as f32,
                if b > 10 { 10. } else { b as f32 },
                b.saturating_sub(10) as f32,
            ],
        };
        i += 1;
    }
    cells
}
const FAST_PHASES: [i32; 5] = [0, 3, -3, 5, -5];
const GRIDS: [[Bin; 10]; 5] = [grid(0), grid(3), grid(-3), grid(5), grid(-5)];
impl Air {
    pub fn new(rate: u32) -> Self {
        Self {
            ring: [0.; 576],
            head: 0,
            filled: 0,
            rate,
            time: 0,
            floor: 0.,
            overlap: 0,
            next_fit: 0,
            recovered: 0,
            rejected: 0,
            corrected: 0,
            unsupported: 0,
            jumps: 0,
            pairs: VecDeque::new(),
            fixes: VecDeque::new(),
            known: Default::default(),
        }
    }
    fn known(&self, id: u32) -> bool {
        self.known
            .get(&id)
            .is_some_and(|&at| self.time - at <= u64::from(self.rate) * 30)
    }
    fn remember(&mut self, id: u32) {
        if let Some(at) = self.known.get_mut(&id) {
            *at = self.time;
            return;
        }
        if self.known.len() >= 256
            && let Some((&oldest, _)) = self.known.iter().min_by_key(|&(_, &t)| t)
        {
            self.known.remove(&oldest);
        }
        self.known.insert(id, self.time);
    }
    // Cancel one strong frame in the part of the window which would
    // otherwise be discarded. Never subtract from the next full window.
    fn cancel(&mut self, m: &[u8; 14], peak: f32, noise: f32, phase: i32) {
        let n = if self.rate == 2_400_000 { 288 } else { 240 };
        let step = (n / 24) as i32;
        let mut power = [0f32; 288];
        for i in 0..112 {
            let cell = 16 + 2 * i + usize::from(bits(m, i, 1) == 0);
            let start = cell as i32 * step + phase;
            for j in (start / 10)..=(start + step - 1) / 10 {
                if j < n as i32 {
                    let part = (start + step).min(10 * j + 10) - start.max(10 * j);
                    power[j as usize] += (peak - noise) * part as f32 * 0.1;
                }
            }
        }
        for (i, &v) in power[..n].iter().enumerate() {
            let j = (self.head + i) % n;
            let residual = (self.ring[j] - v).max(0.);
            self.ring[j] = residual;
            self.ring[j + n] = residual;
        }
        // Ignore the original preamble and never chain cancellations.
        self.filled = n - 16;
        self.overlap = n - 16;
    }
    pub fn push(&mut self, p: f32) -> Option<Track> {
        self.time += 1;
        let fast = self.rate == 2_400_000;
        let n = if fast { 288 } else { 240 };
        self.ring[self.head] = p;
        self.ring[self.head + n] = p;
        self.head += 1;
        if self.head == n {
            self.head = 0;
        }
        // Estimate noise from a clipped, decimated power envelope so
        // strong replies have little influence on the weak-signal path.
        if self.time & 31 == 1 && p.is_finite() {
            if self.floor <= 0. {
                self.floor = p;
            } else {
                self.floor += (p.min(self.floor * 5.) - self.floor) * (1. / 128.);
            }
        }
        self.filled += 1;
        if self.filled < n {
            return None;
        }
        self.filled -= 1;
        let collision = self.overlap != 0;
        self.overlap = self.overlap.saturating_sub(1);
        let q = &self.ring[self.head..self.head + n];
        // Scale the threshold to the local quiet intervals. Keep the original
        // exact-phase path for very clean 2 MHz captures.
        let (pulses, gap) = if fast {
            (
                [
                    q[0].max(q[1]),
                    q[2].max(q[3]),
                    q[8].max(q[9]),
                    q[10].max(q[11]),
                ],
                q[5] + q[6] + q[13] + q[14] + q[15] + q[16] + q[17],
            )
        } else {
            (
                [q[0], q[2], q[7], q[9]],
                q[4] + q[5] + q[11] + q[12] + q[13] + q[14] + q[15],
            )
        };
        let [a, b, c, d] = pulses;
        let peak = (a + b + c + d) * 0.25;
        let low = a.min(b).min(c).min(d);
        let legacy = !fast && low > q[1].max(q[3]).max(q[6]).max(q[8]).max(q[10]) && low * 4. > gap;
        let noise = gap * (1. / 7.);
        let marginal = !legacy
            && self.floor > 0.
            && peak > self.floor * 3.8
            && peak > noise * 1.8
            && low >= peak * 0.18
            && low > noise * 0.64;
        if peak <= 1e-12
            || (!legacy
                && !marginal
                && (peak * 2.45 <= gap
                    || low < 0.25 * peak
                    || (!fast && a + b + c + d <= 1.5 * (q[1] + q[3] + q[8] + q[10]))))
        {
            return None;
        }
        let strict = collision
            || (!legacy
                && (peak * 2.45 <= gap
                    || low < 0.25 * peak
                    || (!fast && peak * 4. <= 1.5 * (q[1] + q[3] + q[8] + q[10]))));
        let mut alignment = 0;
        let mut suspect = None;
        let mut accepted = None;
        let mut candidate = false;
        // Integrate over half-bit bins, in tenths of a sample. Try nearby
        // alignments only after a plausible preamble. No RF interpolation buffer.
        let step = if fast { 12 } else { 10 };
        let phases: &[i32] = if fast { &FAST_PHASES } else { &[0, -4, 4] };
        for (idx, &phase) in phases.iter().enumerate() {
            let grid = &GRIDS[idx];
            let cell = |i: usize| {
                if fast {
                    let c = grid[(i - 16) % 10];
                    let j = c.at + 12 * ((i - 16) / 10);
                    let [a, b, d] = c.weights;
                    return a * q[j] + b * q[(j + 1).min(287)] + d * q[(j + 2).min(287)];
                }
                if phase == 0 {
                    return q[i];
                }
                let x = (i as i32 * step + phase) as usize;
                let j = x / 10;
                let w = (x % 10) as i32;
                let remain = step - (10 - w);
                (10 - w) as f32 * q[j.min(n - 1)]
                    + remain.min(10) as f32 * q[(j + 1).min(n - 1)]
                    + (remain - 10).max(0) as f32 * q[(j + 2).min(n - 1)]
            };
            let mut m = [0u8; 14];
            let mut weak = (1.0f32, 0usize);
            let mut size = 112;
            let mut df = 0;
            for i in 0..112 {
                let a = cell(16 + 2 * i);
                let b = cell(17 + 2 * i);
                m[i / 8] |= u8::from(a > b) << (7 - i % 8);
                if i == 4 {
                    df = m[0] >> 3;
                    size = match df {
                        4 | 5 | 11 => 56,
                        17 | 18 | 20 | 21 => 112,
                        _ => 0,
                    };
                    if size == 0 || (strict && df != 17) {
                        size = 0;
                        break;
                    }
                }
                if (40..88).contains(&i) && df == 17 {
                    let quality = (a - b).abs() / (a + b).max(1e-12);
                    if quality < weak.0 {
                        weak = (quality, i)
                    }
                }
                if i + 1 == size {
                    break;
                }
            }
            if size == 0 {
                continue;
            }
            let parity = crc(&m[..size / 8 - 3]) ^ bits(&m, size - 24, 24);
            let id = bits(&m, 8, 24);
            if matches!(df, 4 | 5 | 20 | 21) {
                if (legacy || peak * 1.3 > gap) && self.known(parity) {
                    accepted = Some((m, size, parity, false));
                    break;
                }
                continue;
            }
            if id == 0 || id == 0xffffff {
                continue;
            }
            candidate = true;
            if parity == 0 {
                alignment = phase;
                accepted = Some((m, size, id, false));
                break;
            }
            // Never repair identity, status, altitude or position. A single
            // uncertain callsign/velocity bit on an established address only.
            let weak_bit = weak.0 < 0.15;
            if !strict && repair_allowed(df, m[4] >> 3, weak_bit && self.known(id), weak_bit) {
                m[weak.1 / 8] ^= 1 << (7 - weak.1 % 8);
                if crc(&m) == 0 {
                    suspect = Some((m, size, id, true))
                }
            }
        }
        // Limit expensive rescoring on noise and do not replace a
        // validated result. Only exact extended squitters are eligible.
        if accepted.is_none()
            && suspect.is_none()
            && !collision
            && self.time >= self.next_fit
            && peak > noise * 3.
            && peak > self.floor * 4.
            && low > noise
            && candidate
            && q[16 * step as usize / 10].max(q[16 * step as usize / 10 + usize::from(fast)])
                > noise
        {
            self.next_fit = self.time + 100;
            if let Some((m, offset)) = sequence(q, step, self.floor.min(noise)) {
                let id = bits(&m, 8, 24);
                if id != 0 && id != 0xffffff {
                    alignment = offset;
                    accepted = Some((m, 112, id, false));
                }
            }
        }
        let Some((m, size, id, repaired)) = accepted.or(suspect) else {
            self.rejected += u64::from(candidate);
            return None;
        };
        self.filled = if size == 112 {
            0
        } else {
            n - (16 + size * 2) * n / 240
        };
        let df = m[0] >> 3;
        if cancellable(strict, repaired, df, peak > noise.max(self.floor) * 12.) {
            self.cancel(&m, peak, noise, alignment);
        }
        if !repaired && matches!(df, 17 | 11) {
            self.remember(id);
        }
        let t = if matches!(df, 17 | 18) {
            // Check the selected full frame again at the parser boundary,
            // regardless of which timing or correction path produced it.
            if crc(&m) != 0 {
                self.rejected += 1;
                return None;
            }
            self.report(&m)
        } else {
            let mut t = Track::new(format!("{id:06X}"));
            t.source = "Mode S";
            let ac = bits(&m, 19, 13);
            if matches!(df, 4 | 20)
                && let Some(ft) = altitude(ac)
            {
                t.feet = Some(ft);
                t.alt = format!("{ft} ft");
            } else if matches!(df, 5 | 21) && ac != 0 {
                t.status = format!("Squawk {:04}", squawk(ac));
            }
            // Comm-B BDS 2,0 carries its own register number. Require a
            // known address and legal callsign characters before using it.
            if matches!(df, 20 | 21) && m[4] == 0x20 {
                let name: String = (0..8)
                    .map(|i| super::letter(bits(&m, 40 + 6 * i, 6)))
                    .collect();
                if (0..8).all(|i| matches!(bits(&m,40+6*i,6),1..=26|32|48..=57)) {
                    t.name = name.trim().into();
                }
            }
            Some(t)
        };
        let Some(mut t) = t else {
            self.unsupported += 1;
            return None;
        };
        self.recovered += u64::from(collision);
        t.db = Some(10. * peak.log10());
        t.repaired = repaired;
        self.corrected += u64::from(repaired);
        Some(t)
    }
    fn report(&mut self, b: &[u8]) -> Option<Track> {
        let f = |i, n| bits(b, i, n);
        let addr = f(8, 24);
        let (source, mut group) = label(f(0, 5), f(5, 3))?;
        let tc = f(32, 5);
        if matches!(group, 3 | 5) {
            let imf = match tc {
                5..=8 => 52,
                9..=18 | 20..=22 => 39,
                19 => 40,
                29 => 39,
                28 | 31 => 87,
                _ => 0,
            };
            if imf != 0 && f(imf, 1) != 0 {
                group += 8;
            }
        }
        // Separate CPR histories for each source, even when the address is ICAO.
        let id = addr | group << 24;
        let mut t = Track::new(if matches!(group, 2 | 4 | 11 | 13) {
            format!("~{group:X}-{addr:06X}")
        } else {
            format!("{addr:06X}")
        });
        t.source = source;
        match tc {
            29 if f(37, 2) == 1 => {
                let mut info = Vec::new();
                if let Some(ft) = selected_feet(f(41, 11)) {
                    info.push(format!(
                        "Selected {ft} ft ({})",
                        if f(40, 1) == 1 { "FMS" } else { "MCP" }
                    ));
                }
                if f(78, 1) == 1 {
                    for (index, label) in [
                        (79, "Autopilot"),
                        (80, "VNAV"),
                        (81, "Altitude hold"),
                        (83, "Approach"),
                        (85, "LNAV"),
                    ] {
                        if f(index, 1) == 1 {
                            info.push(label.to_string());
                        }
                    }
                }
                // An empty but valid update clears the previous modes.
                t.intent = Some(info.join("  "));
            }
            31 if f(37, 3) <= 1 && matches!(f(72, 3), 1 | 2) => {
                let nac = f(76, 4);
                let sil = f(82, 2);
                t.quality = format!(
                    "NACp {}  SIL {}",
                    if (1..=11).contains(&nac) {
                        nac.to_string()
                    } else {
                        "unknown".into()
                    },
                    if sil == 0 {
                        "unknown".into()
                    } else {
                        sil.to_string()
                    }
                );
            }
            1..=4 => {
                t.category = category((14 - tc) * 16 + f(37, 3));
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
                self.fixes.retain(|p| p.0 != id);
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
                } else if let Some(ft) = altitude((alt & 0xfc0) << 1 | (alt & 63)) {
                    t.feet = Some(ft);
                    t.alt = format!("{ft} ft");
                }
                let odd = f(53, 1) != 0;
                let coord = (f(54, 17), f(71, 17));
                let hz = u64::from(self.rate);
                let now = self.time;
                self.pairs
                    .retain(|&(k, o, at, ..)| now - at <= 10 * hz && (k != id || o != odd));
                let pair = self.pairs.iter().find(|v| v.0 == id).copied();
                let global_fix = pair.and_then(|(_, _, _, x, y)| {
                    if odd {
                        global((x, y), coord, true)
                    } else {
                        global(coord, (x, y), false)
                    }
                });
                self.fixes.retain(|&(_, at, _)| now - at <= 30 * hz);
                let reference = self.fixes.iter().find(|v| v.0 == id).copied();
                // Only a recent independently paired fix may anchor a local one.
                t.pos = global_fix.or_else(|| {
                    reference
                        .filter(|v| now - v.1 <= 8 * hz)
                        .and_then(|v| local(coord, odd, v.2))
                });
                if let (Some(pos), Some((_, at, home))) = (t.pos, reference)
                    && !credible(
                        (now - at) * 1000 / hz,
                        (distance(pos, home) * 1852.).round() as u64,
                    )
                {
                    self.jumps += 1;
                    self.pairs.retain(|v| v.0 != id);
                    t.pos = None;
                    return Some(t);
                }
                if let Some(p) = global_fix {
                    self.fixes.retain(|v| v.0 != id);
                    if self.fixes.len() >= 256 {
                        self.fixes.pop_front();
                    }
                    self.fixes.push_back((id, now, p));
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
    fn waveform(
        a: &mut Air,
        mut b: [u8; 14],
        overlay: u32,
        weak: Option<usize>,
        phase: usize,
    ) -> Option<Track> {
        let end = if b[0] >> 3 < 16 { 4 } else { 11 };
        let checksum = crc(&b[..end]) ^ overlay;
        b[end..end + 3].copy_from_slice(&checksum.to_be_bytes()[1..]);
        let step = if a.rate == 2_400_000 { 6 } else { 5 };
        let mut out = None;
        for j in 0..48 * step {
            let mut power = 0.;
            for k in 0..5 {
                let i = (j * 5 + k + phase) / step;
                let bit = i.saturating_sub(16) / 2;
                let high = if i < 16 {
                    [0, 2, 7, 9].contains(&i)
                } else if i >= 240 {
                    false
                } else {
                    bits(&b, bit, 1) == 1 - i as u32 % 2
                };
                power += if i >= 16 && weak == Some(bit) {
                    if high { 0.49 } else { 0.51 }
                } else if high {
                    0.9
                } else {
                    0.005
                };
            }
            out = a.push(power / 5.).or(out);
        }
        out
    }
    const TEST: [u8; 14] = [
        0x8d, 0x48, 0x40, 0xd6, 0x25, 0x2c, 0xc3, 0x71, 0xc3, 0x2c, 0xe0, 0, 0, 0,
    ];
    #[test]
    fn native_fractional_timing_quality_and_interrogations() {
        for phase in 0..=2 {
            let mut a = Air::new(2_400_000);
            let t = waveform(&mut a, TEST, 0, None, phase).unwrap();
            assert_eq!(t.name, "KLM1023");
            assert_eq!(t.category, "Heavy");
            assert!(t.db.unwrap().is_finite());
        }
        let mut a = Air::default();
        let mut b = TEST;
        b[0] = 18 << 3 | 1;
        let t = waveform(&mut a, b, 0, None, 0).unwrap();
        assert!(t.id.starts_with('~'));
        assert!(!a.known(0x4840d6));
        b[0] = 0x8d;
        b[4] = 31 << 3;
        b[9] = 0x49;
        b[10] = 0x20;
        assert_eq!(
            waveform(&mut a, b, 0, None, 0).unwrap().quality,
            "NACp 9  SIL 2"
        );
        b = [0; 14];
        b[0] = 4 << 3;
        b[3] = 0x11;
        assert_eq!(
            waveform(&mut a, b, 0x4840d6, None, 0).unwrap().feet,
            Some(-975)
        );
        a.time += 60_000_001;
        assert!(waveform(&mut a, b, 0x4840d6, None, 0).is_none());
        assert!(credible(1000, 1700) && !credible(1000, 1701) && !credible(30001, 0));
    }
    #[test]
    fn conservative_repair_needs_a_known_address_and_a_single_weak_bit() {
        let mut a = Air::default();
        let mut got = false;
        for i in 40..88 {
            a = Air::default();
            let clean = waveform(&mut a, TEST, 0, Some(i), 0);
            if clean.is_some() {
                continue;
            }
            waveform(&mut a, TEST, 0, None, 0).unwrap();
            if let Some(t) = waveform(&mut a, TEST, 0, Some(i), 0)
                && t.repaired
            {
                assert_eq!(t.name, "KLM1023");
                assert_eq!(a.corrected, 1);
                got = true;
                break;
            }
        }
        assert!(got);
        let mut b = TEST;
        b[4] = 11 << 3;
        assert!(waveform(&mut a, b, 1, None, 0).is_none());
        let mut rng = 31u32;
        for _ in 0..200000 {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            assert!(a.push((rng >> 8) as f32 / 16777216.).is_none());
        }
    }
    #[test]
    fn local_cpr_does_not_extend_its_own_reference() {
        let mut a = Air::default();
        let e = "8D40621D58C382D690C8AC2863A7";
        send(&mut a, "8D40621D58C386435CC412692AD6").unwrap();
        a.time += 8_000_000;
        let p = send(&mut a, e).unwrap().pos.unwrap();
        a.time += 13_000_000;
        assert!(distance(p, send(&mut a, e).unwrap().pos.unwrap()) < 0.01);
        a.time += 5_000_000;
        assert!(send(&mut a, e).unwrap().pos.is_none());
        a.fixes.clear();
        a.fixes.push_back((0x40621d, a.time, (0., 0.)));
        assert!(
            send(&mut a, "8D40621D58C386435CC412692AD6")
                .unwrap()
                .pos
                .is_none()
        );
        assert_eq!(a.jumps, 1);
    }
    #[test]
    fn overlap_recovers_a_second_verified_aircraft_only() {
        for corrupt in [false, true] {
            let mut a = Air::default();
            for _ in 0..1024 {
                a.push(0.001);
            }
            let mut power = [0.001f32; 360];
            for (offset, amplitude, frame) in [
                (0, 1., "8D4840D6202CC371C32CE0576098"),
                (
                    64,
                    0.24,
                    if corrupt {
                        "8D485020994409940838175B284E"
                    } else {
                        "8D485020994409940838175B284F"
                    },
                ),
            ] {
                let b = (0..28)
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&frame[i..i + 2], 16).unwrap())
                    .collect::<Vec<_>>();
                for i in 0..240 {
                    if if i < 16 {
                        [0, 2, 7, 9].contains(&i)
                    } else {
                        bits(&b, (i - 16) / 2, 1) == 1 - i as u32 % 2
                    } {
                        power[offset + i] += amplitude;
                    }
                }
            }
            let ids = power
                .into_iter()
                .filter_map(|p| a.push(p))
                .map(|t| t.id)
                .collect::<Vec<_>>();
            assert_eq!(
                ids,
                if corrupt {
                    vec!["4840D6"]
                } else {
                    vec!["4840D6", "485020"]
                }
            );
            assert_eq!(a.recovered, u64::from(!corrupt));
        }
    }
    #[test]
    fn target_state_comm_b_and_gillham() {
        let mut a = Air::default();
        let mut raw = TEST;
        raw[4..].fill(0);
        let mut put = |first: usize, n: usize, v: u32| {
            for i in 0..n {
                raw[(first + i) / 8] |= (((v >> (n - i - 1)) & 1) as u8) << (7 - (first + i) % 8);
            }
        };
        put(32, 5, 29);
        put(37, 2, 1);
        put(40, 1, 1);
        put(41, 11, 1001);
        for pos in [79, 80, 81, 83, 85] {
            put(pos, 1, 1);
        }
        assert_eq!(
            a.report(&raw).unwrap().intent.as_deref(),
            Some("Selected 32000 ft (FMS)")
        );
        raw[9] |= 2;
        let t = a.report(&raw).unwrap();
        assert!(
            t.intent
                .unwrap()
                .contains("Autopilot  VNAV  Altitude hold  Approach  LNAV")
        );
        assert_eq!(selected_feet(0), None);
        assert_eq!(altitude(0x100), Some(-1200));
        assert_eq!(altitude(0x102), Some(-300));
        assert_eq!(altitude(0x40), None);
        assert_eq!(altitude(0), None);
        assert!(waveform(&mut a, TEST, 0, None, 0).is_some());
        let mut reply = TEST;
        reply[..5].copy_from_slice(&[20 << 3, 0, 1, 2, 0x20]);
        let t = waveform(&mut a, reply, 0x4840d6, None, 0).unwrap();
        assert_eq!(t.name, "KLM1023");
        assert_eq!(t.feet, Some(-300));
        assert!(waveform(&mut Air::default(), reply, 0x4840d6, None, 0).is_none());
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

#[test]
fn mode_s_cache_renews_without_extending_other_addresses() {
    let mut a = Air::default();
    for i in 1..=256 {
        a.time += 1;
        a.remember(i);
    }
    a.time += 1;
    a.remember(1);
    a.remember(257);
    assert!(!a.known(2) && a.known(1) && a.known(257));
    assert_eq!(a.known.len(), 256);
    a.time += 60000001;
    assert!(!a.known(1));
    for byte in 0..=255u8 {
        let mut r = u32::from(byte) << 16;
        for _ in 0..8 {
            r = (r << 1) ^ if r & 0x800000 != 0 { 0x1fff409 } else { 0 };
        }
        assert_eq!(crc(&[byte]), r);
    }
}

#[test]
fn polyphase_cells_cover_the_same_samples_for_all_112_bits() {
    for (phase, grid) in FAST_PHASES.into_iter().zip(GRIDS) {
        for i in 0..224 {
            let c = grid[i % 10];
            let x = ((i + 16) as i32 * 12 + phase) as usize;
            let j = c.at + 12 * (i / 10);
            assert!(j < 288);
            assert_eq!(j, x / 10);
            for (tap, w) in c.weights.iter().enumerate() {
                let start = (j + tap) * 10;
                assert_eq!(
                    *w,
                    (x + 12).min(start + 10).saturating_sub(x.max(start)) as f32
                );
            }
        }
    }
}
