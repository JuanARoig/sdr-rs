//! Recover broadcast FM RDS program service names and RadioText.
//! The FM discriminator runs at 240 kHz. Mix down the 57 kHz subcarrier,
//! integrate to 19 kHz, and try each of the 16 biphase symbol timings.
use rustfft::num_complex::Complex32 as C;
use std::f32::consts::TAU;

#[derive(Default)]
struct Phase {
    previous: C,
    bits: u128,
}
impl Phase {
    fn symbol(&mut self, x: C) -> Option<[u16; 4]> {
        let bit = (x * self.previous.conj()).re < 0.;
        self.previous = x;
        self.bits = (self.bits << 1) | bit as u128;
        let mut group = [0u16; 4];
        // The newest 26-bit block must be D, then C or C', B, A.
        for (i, offset) in [0x1b4, 0x168, 0x198, 0xfc].into_iter().enumerate() {
            let block = ((self.bits >> (26 * i)) & 0x3ffffff) as u32;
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

pub struct Decoder {
    carrier: [C; 80],
    position: usize,
    clock: u32,
    integral: C,
    history: [C; 16],
    phase: usize,
    phases: [Phase; 16],
    pi: Option<u16>,
    service: [u8; 8],
    text: [u8; 64],
    text_flag: bool,
    age: u32,
}
impl Default for Decoder {
    fn default() -> Self {
        Self {
            carrier: std::array::from_fn(|i| {
                C::from_polar(1., -TAU * ((19 * i) % 80) as f32 / 80.)
            }),
            position: 0,
            clock: 0,
            integral: C::ZERO,
            history: [C::ZERO; 16],
            phase: 0,
            phases: Default::default(),
            pi: None,
            service: [b' '; 8],
            text: [b' '; 64],
            text_flag: false,
            age: 0,
        }
    }
}
impl Decoder {
    pub fn push(&mut self, mpx: f32) {
        self.integral += self.carrier[self.position] * mpx;
        self.position = (self.position + 1) % 80;
        self.clock += 19;
        if self.clock < 240 {
            return;
        }
        self.clock -= 240;
        self.history[self.phase] = std::mem::take(&mut self.integral);
        self.phase = (self.phase + 1) % 16;
        let mut symbol = C::ZERO;
        for i in 0..8 {
            symbol += self.history[(self.phase + i) % 16] - self.history[(self.phase + i + 8) % 16];
        }
        if let Some(group) = self.phases[self.phase].symbol(symbol) {
            self.decode(group);
        }
        self.age = self.age.saturating_add(1);
        if self.age > 19000 * 10 {
            self.pi = None;
        }
    }
    fn decode(&mut self, [a, b, c, d]: [u16; 4]) {
        if self.pi != Some(a) {
            self.pi = Some(a);
            self.service.fill(b' ');
            self.text.fill(b' ');
        }
        self.age = 0;
        match b >> 12 {
            0 => {
                let start = 2 * (b & 3) as usize;
                self.service[start..start + 2].copy_from_slice(&d.to_be_bytes());
            }
            2 => {
                let flag = b & 16 != 0;
                if flag != self.text_flag {
                    self.text.fill(b' ');
                    self.text_flag = flag;
                }
                let index = (b & 15) as usize;
                if b & 0x800 == 0 {
                    self.text[index * 4..index * 4 + 2].copy_from_slice(&c.to_be_bytes());
                    self.text[index * 4 + 2..index * 4 + 4].copy_from_slice(&d.to_be_bytes());
                } else {
                    self.text[index * 2..index * 2 + 2].copy_from_slice(&d.to_be_bytes());
                }
            }
            _ => {}
        }
    }
    pub fn station(&self) -> Option<String> {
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
                string(&self.service).trim(),
                string(&self.text).trim()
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
        let mut phase = 0.;
        let mut input = vec![];
        let rate = 240000;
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
                bandwidth: 180000,
                ..Default::default()
            },
            rate as u32,
        );
        rx.process(&input, &mut vec![]);
        assert_eq!(rx.station().as_deref(), Some("1234  RUST FM  TEST"));
    }
}
