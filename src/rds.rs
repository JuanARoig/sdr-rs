//! Recover broadcast FM RDS program service names and RadioText.
//! The FM discriminator runs at 240 or 288 kHz. Mix down the 57 kHz subcarrier,
//! integrate to 19 kHz, and try each of the 16 biphase symbol timings.
use rustfft::num_complex::Complex32 as C;
use std::f32::consts::TAU;

const GROUP_GUARD: u32 = 1600;
const RDS_TIMEOUT: u32 = 95_000;
// PI assignments from the SDR++ rds.cpp tables (GPL-3.0).
// https://github.com/AlexandreRouma/SDRPlusPlus/blob/cd06c7d19214b6c5250d9d46c21d5294f8d89fa0/decoder_modules/radio/src/rds.cpp
fn special_call(pi: u16) -> Option<&'static str> {
    let key = if (0xb000..=0xefff).contains(&pi) {
        ((pi >> 12) << 8) | (pi & 255)
    } else if (0x9950..=0x9eff).contains(&pi) {
        pi
    } else {
        return None;
    };
    Some(match key {
        0x9950 => "KEX",
        0x9951 => "KFH",
        0x9952 => "KFI",
        0x9953 => "KGA",
        0x9954 => "KGO",
        0x9955 => "KGU",
        0x9956 => "KGW",
        0x9957 => "KGY",
        0x9958 => "KID",
        0x9959 => "KIT",
        0x995A => "KJR",
        0x995B => "KLO",
        0x995C => "KLZ",
        0x995D => "KMA",
        0x995E => "KMJ",
        0x995F => "KNX",
        0x9960 => "KOA",
        0x9964 => "KQV",
        0x9965 => "KSL",
        0x9966 => "KUJ",
        0x9967 => "KVI",
        0x9968 => "KWG",
        0x996B => "KYW",
        0x996D => "WBZ",
        0x996E => "WDZ",
        0x996F => "WEW",
        0x9971 => "WGL",
        0x9972 => "WGN",
        0x9973 => "WGR",
        0x9975 => "WHA",
        0x9976 => "WHB",
        0x9977 => "WHK",
        0x9978 => "WHO",
        0x997A => "WIP",
        0x997B => "WJR",
        0x997C => "WKY",
        0x997D => "WLS",
        0x997E => "WLW",
        0x9981 => "WOC",
        0x9983 => "WOL",
        0x9984 => "WOR",
        0x9988 => "WWJ",
        0x9989 => "WWL",
        0x9990 => "KDB",
        0x9991 => "KGB",
        0x9992 => "KOY",
        0x9993 => "KPQ",
        0x9994 => "KSD",
        0x9995 => "KUT",
        0x9996 => "KXL",
        0x9997 => "KXO",
        0x9999 => "WBT",
        0x999A => "WGH",
        0x999B => "WGY",
        0x999C => "WHP",
        0x999D => "WIL",
        0x999E => "WMC",
        0x999F => "WMT",
        0x99A0 => "WOI",
        0x99A1 => "WOW",
        0x99A2 => "WRR",
        0x99A3 => "WSB",
        0x99A4 => "WSM",
        0x99A5 => "KBW",
        0x99A6 => "KCY",
        0x99A7 => "KDF",
        0x99AA => "KHQ",
        0x99AB => "KOB",
        0x99B3 => "WIS",
        0x99B4 => "WJW",
        0x99B5 => "WJZ",
        0x99B9 => "WRC",
        0xB01 => "NPR-1",
        0xB02 => "CBC - Radio One",
        0xB03 => "CBC - Radio Two",
        0xB04 => "Radio-Canada - Première Chaîne",
        0xB05 => "Radio-Canada - Espace Musique",
        0xB06 => "CBC",
        0xB07 => "CBC",
        0xB08 => "CBC",
        0xB09 => "CBC",
        0xB0A => "NPR-2",
        0xB0B => "NPR-3",
        0xB0C => "NPR-4",
        0xB0D => "NPR-5",
        0xB0E => "NPR-6",
        _ => return None,
    })
}

#[derive(Default)]
struct Phase {
    previous: C,
    bits: u128,
    weak: u128,
}
pub(crate) fn repair_window(age: u32) -> bool {
    let period = age.saturating_add(832) / 1664;
    (1..=4).contains(&period) && age.abs_diff(period * 1664) <= 16
}
impl Phase {
    fn symbol(&mut self, x: C, pi: Option<u16>, age: u32) -> Option<[u16; 4]> {
        let delta = x * self.previous.conj();
        let bit = delta.re < 0.;
        self.weak = (self.weak << 1) | u128::from(delta.re.abs() < 0.3 * delta.im.abs());
        self.previous = x;
        self.bits = (self.bits << 1) | bit as u128;
        Self::group(self.bits).or_else(|| self.recover(pi?, age))
    }
    // Only try a questionable symbol in C/D after an independently acquired
    // station. Never repair the station ID, segment index or block offsets.
    fn recover(&self, pi: u16, age: u32) -> Option<[u16; 4]> {
        let mask = self.weak & ((1u128 << 52) - 1);
        if !repair_window(age) || !mask.is_power_of_two() || mask.trailing_zeros() % 26 < 10 {
            return None;
        }
        let g = Self::group(self.bits ^ mask)?;
        let kind = g[1] >> 11;
        (g[0] == pi && matches!(kind, 0 | 1 | 4 | 5) && (mask.trailing_zeros() < 26 || kind == 4))
            .then_some(g)
    }
    fn group(bits: u128) -> Option<[u16; 4]> {
        let mut group = [0u16; 4];
        // The newest 26-bit block must be D, then C or C', B, A.
        for (i, offset) in [0x1b4, 0x168, 0x198, 0xfc].into_iter().enumerate() {
            let block = ((bits >> (26 * i)) & 0x3ffffff) as u32;
            let rem = remainder(block);
            if !(rem == offset || (i == 1 && rem == 0x350)) {
                return None;
            }
            group[3 - i] = (block >> 10) as u16;
        }
        Some(group)
    }
}
fn remainder(mut block: u32) -> u32 {
    for shift in (0..16).rev() {
        if block & (1 << (shift + 10)) != 0 {
            block ^= 0x5b9 << shift;
        }
    }
    block & 0x3ff
}

#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    clap::ValueEnum,
)]
pub enum Region {
    #[default]
    NorthAmerica,
    Europe,
}

#[derive(Default, Clone, Debug)]
pub struct Details {
    pub frequencies: Vec<u32>,
    pub clock: String,
    pub tags: Vec<String>,
    pub service: String,
    pub rt_group: Option<u8>,
    pub pi: u16,
    pub pty: u8,
    pub traffic_program: bool,
    pub traffic: Option<bool>,
    pub music: Option<bool>,
    pub groups: u64,
    pub last_group: u8,
    pub version_b: bool,
    pub age_ms: u32,
    pub pty_name: String,
}
impl Details {
    pub fn program(&self, region: Region) -> &'static str {
        const US: [&str; 32] = [
            "None",
            "News",
            "Information",
            "Sports",
            "Talk",
            "Rock",
            "Classic rock",
            "Adult hits",
            "Soft rock",
            "Top 40",
            "Country",
            "Oldies",
            "Soft",
            "Nostalgia",
            "Jazz",
            "Classical",
            "Rhythm and blues",
            "Soft R&B",
            "Foreign language",
            "Religious music",
            "Religious talk",
            "Personality",
            "Public",
            "College",
            "Spanish talk",
            "Spanish music",
            "Hip hop",
            "Unassigned",
            "Unassigned",
            "Weather",
            "Emergency test",
            "Emergency",
        ];
        const EU: [&str; 32] = [
            "None",
            "News",
            "Current affairs",
            "Information",
            "Sport",
            "Education",
            "Drama",
            "Culture",
            "Science",
            "Varied",
            "Pop",
            "Rock",
            "Easy listening",
            "Light classical",
            "Classical",
            "Other music",
            "Weather",
            "Finance",
            "Children",
            "Social affairs",
            "Religion",
            "Phone in",
            "Travel",
            "Leisure",
            "Jazz",
            "Country",
            "National music",
            "Oldies",
            "Folk",
            "Documentary",
            "Alarm test",
            "Alarm",
        ];
        (if region == Region::Europe { EU } else { US })[usize::from(self.pty & 31)]
    }
    pub fn callsign(&self) -> Option<String> {
        if let Some(name) = special_call(self.pi) {
            return Some(name.to_owned());
        }
        let pi = match self.pi {
            0xaf00..=0xafff => self.pi << 8,
            0xa000..=0xaeff => ((self.pi & 0xf00) << 4) | (self.pi & 255),
            p if p & 255 == 0 || p & 0x0f00 == 0 => return None,
            p => p,
        };
        if !(0x1000..=0x994f).contains(&pi) {
            return None;
        }
        let n = pi - 0x1000;
        let letter = |v: u16| (b'A' + (v % 26) as u8) as char;
        Some(format!(
            "{}{}{}{}",
            if n < 17576 { 'K' } else { 'W' },
            letter(n / 676),
            letter(n / 26),
            letter(n)
        ))
    }
    pub fn summary(&self, region: Region) -> String {
        let call = if region == Region::NorthAmerica {
            self.callsign().unwrap_or_default()
        } else {
            String::new()
        };
        let yes = |v: Option<bool>| match v {
            None => "–",
            Some(true) => "Yes",
            Some(false) => "No",
        };
        let coverage = match (self.pi >> 8) & 15 {
            0 => "Local".into(),
            1 => "International".into(),
            2 => "National".into(),
            3 => "Supra-regional".into(),
            n => format!("Regional {}", n - 3),
        };
        let id = if region == Region::Europe {
            format!(
                "Country code {:X} · {coverage} · Ref {:02X}",
                self.pi >> 12,
                self.pi & 255
            )
        } else {
            call
        };
        format!(
            "PI {:04X} {id}\nPTY {} · {}{}\nTraffic program {} · Announcement {} · Music {}\n{} valid groups · Last {}{} · {} ms ago{}{}{}",
            self.pi,
            self.pty,
            self.program(region),
            if self.pty_name.is_empty() || self.pty_name.eq_ignore_ascii_case(self.program(region))
            {
                String::new()
            } else {
                format!(" · {}", self.pty_name)
            },
            yes(Some(self.traffic_program)),
            yes(self.traffic),
            yes(self.music),
            self.groups,
            self.last_group,
            if self.version_b { 'B' } else { 'A' },
            self.age_ms,
            if self.clock.is_empty() {
                String::new()
            } else {
                format!("\nBroadcast clock {}", self.clock)
            },
            if self.frequencies.is_empty() {
                String::new()
            } else {
                format!(
                    "\nAlternate MHz {}",
                    self.frequencies
                        .iter()
                        .map(|v| format!("{:.1}", *v as f32 / 1e6))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            },
            if self.tags.is_empty() {
                String::new()
            } else {
                format!("\nRT+ {}", self.tags.join("  "))
            }
        )
    }
}
pub(crate) fn alternative(code: u8) -> u32 {
    87_500_000 + 100_000 * u32::from(code)
}
pub struct Decoder {
    details: Details,
    carrier: Vec<C>,
    rate_khz: u32,
    plot: std::collections::VecDeque<f32>,
    plot_prev: C,
    position: usize,
    clock: u32,
    integral: C,
    history: [C; 16],
    phase: usize,
    phases: [Phase; 16],
    pi: Option<u16>,
    ps_mask: u8,
    text_mask: u16,
    complete_ps: [u8; 8],
    complete_text: [u8; 64],
    text_ready: bool,
    service: [u8; 8],
    text: [u8; 64],
    text_flag: bool,
    text_b: bool,
    ages: [u32; 3],
    pty_flag: bool,
    pty_name: [u8; 8],
    age: u32,
}
// Only expose consecutive segments from the start of the message.
pub(crate) fn text_prefix(incremental: bool, ready: bool, short: bool, mask: u16) -> Option<usize> {
    (incremental && !ready).then(|| mask.trailing_ones() as usize * if short { 2 } else { 4 })
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            carrier: (0..80)
                .map(|i| C::from_polar(1., -TAU * ((19 * i) % 80) as f32 / 80.))
                .collect(),
            rate_khz: 240,
            plot: Default::default(),
            plot_prev: C::ZERO,
            position: 0,
            clock: 0,
            integral: C::ZERO,
            history: [C::ZERO; 16],
            phase: 0,
            phases: Default::default(),
            pi: None,
            details: Details::default(),
            ps_mask: 0,
            text_mask: 0,
            complete_ps: [b' '; 8],
            complete_text: [b' '; 64],
            text_ready: false,
            service: [b' '; 8],
            text: [b' '; 64],
            text_flag: false,
            text_b: false,
            ages: [0; 3],
            pty_flag: false,
            pty_name: [b' '; 8],
            age: 0,
        }
    }
}
impl Decoder {
    pub(crate) fn at_rate(rate: u32) -> Self {
        let mut decoder = Self::default();
        if rate == 288000 {
            decoder.rate_khz = 288;
            decoder.carrier = (0..96)
                .map(|i| C::from_polar(1., -TAU * ((19 * i) % 96) as f32 / 96.))
                .collect();
        }
        decoder
    }
    pub(crate) fn symbols(&self) -> Vec<f32> {
        self.plot.iter().copied().collect()
    }
    pub fn push(&mut self, mpx: f32) {
        self.integral += self.carrier[self.position] * mpx;
        self.position = (self.position + 1) % self.carrier.len();
        self.clock += 19;
        if self.clock < self.rate_khz {
            return;
        }
        self.clock -= self.rate_khz;
        self.history[self.phase] = std::mem::take(&mut self.integral);
        self.phase = (self.phase + 1) % 16;
        let mut symbol = C::ZERO;
        for i in 0..8 {
            symbol += self.history[(self.phase + i) % 16] - self.history[(self.phase + i + 8) % 16];
        }
        if self.phase == 0 {
            let delta = symbol * self.plot_prev.conj();
            self.plot_prev = symbol;
            if self.plot.len() == 256 {
                self.plot.pop_front();
            }
            self.plot.push_back(delta.re / delta.norm().max(1e-10));
        }
        // Several phases can recover one group. Groups are 104 bits
        // (1664 ticks) apart. Allow for clock and phase drift.
        if let Some(group) = self.phases[self.phase].symbol(symbol, self.pi, self.age)
            && (self.pi.is_none() || self.age >= GROUP_GUARD)
        {
            self.decode(group);
        }
        self.age = self.age.saturating_add(1);
        for age in &mut self.ages {
            *age = age.saturating_add(1);
        }
        if self.ages[0] == RDS_TIMEOUT {
            self.ps_mask = 0;
            self.complete_ps.fill(b' ');
            self.service.fill(b' ');
            self.details.service.clear();
            self.details.music = None;
            self.details.traffic = None;
        }
        if self.ages[1] == RDS_TIMEOUT {
            self.details.tags.clear();
            self.text_mask = 0;
            self.complete_text.fill(b' ');
            self.text_ready = false;
            self.text.fill(b' ');
        }
        if self.ages[2] == RDS_TIMEOUT {
            self.pty_name.fill(b' ');
            self.details.pty_name.clear();
        }
        if self.age > RDS_TIMEOUT {
            self.pi = None;
        }
    }
    fn decode(&mut self, [a, b, c, d]: [u16; 4]) {
        if self.pi != Some(a) {
            self.pi = Some(a);
            self.pty_name.fill(b' ');
            self.ages = [0; 3];
            self.ps_mask = 0;
            self.text_mask = 0;
            self.complete_ps.fill(b' ');
            self.complete_text.fill(b' ');
            self.text_ready = false;
            self.details = Details {
                pi: a,
                ..Default::default()
            };
            self.service.fill(b' ');
            self.text.fill(b' ');
        }
        self.age = 0;
        self.details.pty = ((b >> 5) & 31) as u8;
        self.details.traffic_program = b & 1024 != 0;
        self.details.groups = self.details.groups.saturating_add(1);
        self.details.last_group = (b >> 12) as u8;
        self.details.version_b = b & 2048 != 0;
        if self.details.rt_group == Some((b >> 11) as u8) {
            self.details.tags.clear();
            if b & 8 != 0 {
                for (kind, pos, len) in [
                    (
                        ((b & 7) << 3) | (c >> 13),
                        (c >> 7) & 63,
                        ((c >> 1) & 63) + 1,
                    ),
                    (((c & 1) << 5) | (d >> 11), (d >> 5) & 63, (d & 31) + 1),
                ] {
                    if kind != 0
                        && let Some(bytes) =
                            self.complete_text.get(pos as usize..(pos + len) as usize)
                    {
                        let label = match kind {
                            1 => "Title",
                            2 => "Album",
                            4 => "Artist",
                            _ => "Text",
                        };
                        let s = String::from_utf8_lossy(bytes);
                        if !s.trim().is_empty() {
                            self.details.tags.push(format!("{label} {}", s.trim()));
                        }
                    }
                }
            }
        }
        match b >> 12 {
            3 if b & 2048 == 0 && d == 0x4bd7 => self.details.rt_group = Some((b & 31) as u8),
            4 if b & 2048 == 0 => {
                let day = (u32::from(b & 3) << 15) | u32::from(c >> 1);
                let hour = ((c & 1) << 4) | (d >> 12);
                let min = (d >> 6) & 63;
                let delta = i64::from(d & 31) * 1800 * if d & 32 == 0 { 1 } else { -1 };
                if hour < 24
                    && min < 60
                    && let Some(time) = chrono::DateTime::from_timestamp(
                        (i64::from(day) - 40587) * 86400
                            + i64::from(hour) * 3600
                            + i64::from(min) * 60
                            + delta,
                        0,
                    )
                {
                    self.details.clock = time.format("%Y-%m-%d %H:%M").to_string();
                }
            }
            0 => {
                self.ages[0] = 0;
                if b & 2048 == 0 {
                    for af in c.to_be_bytes() {
                        if (1..=204).contains(&af) {
                            let hz = alternative(af);
                            if !self.details.frequencies.contains(&hz)
                                && self.details.frequencies.len() < 25
                            {
                                self.details.frequencies.push(hz);
                            }
                        }
                    }
                }
                self.details.music = Some(b & 8 != 0);
                self.details.traffic = Some(b & 16 != 0);
                let start = 2 * (b & 3) as usize;
                self.service[start..start + 2].copy_from_slice(&d.to_be_bytes());
                self.ps_mask |= 1 << (b & 3);
                if self.ps_mask == 15 {
                    self.complete_ps = self.service;
                    self.details.service = String::from_utf8_lossy(&self.service)
                        .trim_matches(|ch: char| ch.is_whitespace() || ch.is_control())
                        .to_owned();
                    self.ps_mask = 0;
                }
            }
            2 => {
                let flag = b & 16 != 0;
                self.ages[1] = 0;
                if flag != self.text_flag || self.text_b != self.details.version_b {
                    self.text_b = self.details.version_b;
                    self.text.fill(b' ');
                    self.text_mask = 0;
                    self.complete_text.fill(b' ');
                    self.text_ready = false;
                    self.details.tags.clear();
                    self.text_flag = flag;
                }
                let index = (b & 15) as usize;
                if b & 0x800 == 0 {
                    self.text[index * 4..index * 4 + 2].copy_from_slice(&c.to_be_bytes());
                    self.text[index * 4 + 2..index * 4 + 4].copy_from_slice(&d.to_be_bytes());
                } else {
                    self.text[index * 2..index * 2 + 2].copy_from_slice(&d.to_be_bytes());
                }
                self.text_mask |= 1 << index;
                let width = if self.text_b { 2 } else { 4 };
                let last = self
                    .text
                    .iter()
                    .position(|&b| b == 13)
                    .map_or(15, |n| n / width)
                    .min(15);
                let mask = u16::MAX >> (15 - last);
                if self.text_mask & mask == mask {
                    if self.complete_text != self.text {
                        self.details.tags.clear();
                    }
                    self.complete_text = self.text;
                    self.text_ready = true;
                    self.text_mask = 0;
                    self.text.fill(b' ');
                }
            }
            10 if !self.details.version_b => {
                self.ages[2] = 0;
                let flag = b & 16 != 0;
                if flag != self.pty_flag {
                    self.pty_name.fill(b' ');
                    self.pty_flag = flag;
                }
                let i = usize::from(b & 1) * 4;
                self.pty_name[i..i + 2].copy_from_slice(&c.to_be_bytes());
                self.pty_name[i + 2..i + 4].copy_from_slice(&d.to_be_bytes());
                self.details.pty_name = self
                    .pty_name
                    .iter()
                    .map(|x| {
                        if x.is_ascii_graphic() {
                            *x as char
                        } else {
                            ' '
                        }
                    })
                    .collect::<String>()
                    .trim()
                    .to_owned();
            }
            _ => {}
        }
    }
    pub fn details(&self) -> Option<Details> {
        self.pi?;
        Some(Details {
            age_ms: self.age / 19,
            ..self.details.clone()
        })
    }
    pub fn station(&self) -> Option<String> {
        self.station_with_updates(true)
    }
    pub fn station_with_updates(&self, incremental: bool) -> Option<String> {
        self.pi.map(|pi| {
            let string = |buf: &[u8]| {
                buf.iter()
                    .take_while(|&&x| x != 13)
                    .map(|x| {
                        if x.is_ascii_graphic() {
                            *x as char
                        } else {
                            ' '
                        }
                    })
                    .collect::<String>()
            };
            format!(
                "{pi:04X}  {}  {}",
                string(if incremental && self.details.service.is_empty() {
                    &self.service
                } else {
                    &self.complete_ps
                })
                .trim(),
                // A repeat starts a fresh assembly, not a new announcement.
                string(
                    if let Some(n) =
                        text_prefix(incremental, self.text_ready, self.text_b, self.text_mask)
                    {
                        &self.text[..n]
                    } else {
                        &self.complete_text
                    }
                )
                .trim()
            )
            .trim_end()
            .to_owned()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::{Channel, Mode, Vfo};
    #[test]
    fn regional_metadata_resets_on_station_change() {
        let mut d = Decoder::default();
        d.decode([0x6ff2, (10 << 5) | 24, 0, 0x4142]);
        let info = d.details().unwrap();
        assert_eq!(info.callsign().as_deref(), Some("WKIS"));
        assert_eq!(info.program(Region::NorthAmerica), "Country");
        assert_eq!(info.program(Region::Europe), "Pop");
        assert_eq!((info.traffic, info.music), (Some(true), Some(true)));
        d.decode([0x6ff2, 0xa000, 0x4c49, 0x5645]);
        assert_eq!(d.details().unwrap().pty_name, "LIVE");
        assert_eq!(special_call(0x9950), Some("KEX"));
        d.decode([0x1234, 0x2800, 0, 0x5445]);
        let next = d.details().unwrap();
        assert!(next.version_b && next.groups == 1 && next.traffic.is_none());
        assert!(!d.station().unwrap().contains("AB"));
    }
    #[test]
    fn whole_service_and_text_wait_for_all_segments() {
        let mut d = Decoder::default();
        d.decode([1, 0, 0, 0x4b49]);
        assert!(d.station().unwrap().contains("KI"));
        assert!(!d.station_with_updates(false).unwrap().contains("KI"));
        for (i, v) in [(2, 0x3939), (3, 0x2e39), (1, 0x5353)] {
            d.decode([1, i, 0, v]);
        }
        assert!(d.station_with_updates(false).unwrap().contains("KISS99.9"));
        d.decode([1, 0x2001, 0x210d, 0]);
        assert!(!d.station_with_updates(false).unwrap().contains('!'));
        d.decode([1, 0x2000, 0x5445, 0x5354]);
        assert!(d.station_with_updates(false).unwrap().contains("TEST!"));
        d.decode([2, 0, 0, 0]);
        assert!(!d.station_with_updates(false).unwrap().contains("TEST!"));
    }
    #[test]
    fn repeats_hold_complete_labels_and_a_new_generation_restarts_the_prefix() {
        let mut d = Decoder::default();
        let first = [1, 0x2000, 0x534f, 0x4e47];
        let last = [1, 0x2001, 0x2031, 0x0d20];
        d.decode(last);
        assert_eq!(d.station().unwrap(), "0001");
        d.decode(first);
        for group in [first, first, last, last] {
            d.decode(group);
            assert_eq!(d.station().unwrap(), "0001    SONG 1");
        }
        d.decode([1, 0x2010, 0x4e45, 0x5854]);
        assert_eq!(d.station().unwrap(), "0001    NEXT");
        assert_eq!(d.station_with_updates(false).unwrap(), "0001");
        d.decode([1, 0x2810, 1, 0x410d]);
        assert_eq!(d.station().unwrap(), "0001    A");
        d.details.tags.push("Title A".into());
        d.ages[1] = RDS_TIMEOUT - 1;
        d.clock = d.rate_khz - 19;
        d.push(0.);
        assert!(d.details.tags.is_empty());
        assert_eq!(d.station().unwrap(), "0001");
        d.decode(first);
        assert_eq!(d.station().unwrap(), "0001    SONG");
    }

    #[test]
    fn service_updates_atomically_and_expires_in_details_too() {
        let mut d = Decoder::default();
        for i in 0..4 {
            d.decode([1, i, 0, 0x4141]);
        }
        d.decode([1, 0, 0, 0x4242]);
        assert!(d.station().unwrap().ends_with("AAAAAAAA"));
        for i in 1..4 {
            d.decode([1, i, 0, 0x4242]);
        }
        assert!(d.station().unwrap().ends_with("BBBBBBBB"));
        d.ages[0] = RDS_TIMEOUT - 1;
        d.clock = d.rate_khz - 19;
        d.push(0.);
        assert_eq!(d.details().unwrap().service, "");
        assert_eq!(d.station().unwrap(), "0001");
    }

    #[test]
    fn fm_station_and_radiotext() {
        let mut signs = vec![1.; 23];
        let mut sign = 1.;
        for (b, c, d) in [
            (0, 0, 0x5255),
            (1, 0, 0x5354),
            (2, 0, 0x2046),
            (3, 0, 0x4d20),
            (0x2000, 0x5445, 0x5354),
        ] {
            for (data, offset) in [(0x1234, 0xfc), (b, 0x198), (c, 0x168), (d, 0x1b4)] {
                let block = (data << 10) | (remainder(data << 10) ^ offset);
                for i in (0..26).rev() {
                    if block & (1 << i) != 0 {
                        sign = -sign;
                    }
                    signs.push(sign);
                }
            }
        }
        signs.extend([1.; 3]);
        for (rate, bandwidth) in [(240000, 180000), (288000, 250000)] {
            let mut phase = 0.;
            let mut input = vec![];

            for i in 0..signs.len() * rate * 2 / 2375 {
                let t = i as f64 / rate as f64;
                let symbol = t * 1187.5;
                let biphase = if symbol.fract() < 0.5 { 1. } else { -1. };
                let mpx = 0.14 * (std::f64::consts::TAU * 1000. * t).sin()
                    + 0.05
                        * biphase
                        * signs[symbol as usize]
                        * (std::f64::consts::TAU * 57000. * t + 0.3).sin();
                phase += std::f64::consts::TAU * 75000. * mpx / rate as f64;
                input.push(C::from_polar(0.6, phase as f32));
            }
            let mut rx = Channel::new(
                &Vfo {
                    mode: Mode::WFM,
                    bandwidth,
                    ..Default::default()
                },
                rate as u32,
            );
            rx.process(&input, &mut vec![]);
            assert_eq!(rx.details().unwrap().groups, 5);
            assert_eq!(rx.station().as_deref(), Some("1234  RUST FM  TEST"));
            assert_eq!(rx.symbols().len(), 256);
        }
    }
}

#[test]
fn extended_fields_follow_valid_groups() {
    let mut r = Decoder::default();
    r.decode([9, 16, (124 << 8) | 124, 0]);
    assert_eq!(r.details.frequencies, vec![99900000]);
    assert_eq!(r.details.traffic, Some(true));
    r.decode([9, 0x4001, (40587u32 << 1) as u16, (9 << 12) | (30 << 6) | 1]);
    assert_eq!(r.details.clock, "1970-01-01 10:00");
    r.decode([9, 0x3016, 0, 0x4bd7]);
    r.decode([9, 0x2000, 0x4142, 0x430d]);
    r.decode([9, 0xb008, 0x2004, 0]);
    assert_eq!(r.details.tags, vec!["Title ABC"]);
    r.decode([10, 0x0800, 0, 0]);
    assert!(
        r.details.tags.is_empty() && r.details.frequencies.is_empty() && r.details.clock.is_empty()
    );
}

#[test]
fn only_recover_weak_text_in_synchronized_groups() {
    let data = [0x1234, 0x2000, 0x4142, 0x4344];
    let mut bits = 0;
    for (value, offset) in data.into_iter().zip([0xfc, 0x198, 0x168, 0x1b4]) {
        let word = u32::from(value) << 10;
        bits = (bits << 26) | u128::from(word | (remainder(word) ^ offset));
    }
    let mut p = Phase {
        bits: bits ^ (1 << 15),
        weak: 1 << 15,
        ..Default::default()
    };
    assert!(Phase::group(p.bits).is_none());
    assert_eq!(p.recover(data[0], 1667), Some(data));
    assert!(p.recover(9, 1664).is_none() && p.recover(data[0], 1740).is_none());
    p.weak |= 1 << 13;
    assert!(p.recover(data[0], 1664).is_none());
    p.weak = 1 << 90;
    p.bits = bits ^ p.weak;
    assert!(p.recover(data[0], 1664).is_none());
}
