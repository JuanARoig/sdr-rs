//! VHF ACARS, 2400 baud MSK on AM. Keep all state local to the selected channel.
use super::Track;
use rustfft::num_complex::Complex32 as C;
use std::f32::consts::PI;
#[derive(Default)]
struct Frame {
    shift: u32,
    count: u8,
    active: bool,
    data: Vec<u8>,
    end: usize,
    flip: bool,
}
pub(crate) fn can_append(length: usize, ones: u32) -> bool {
    length < 240 && ones % 2 == 1
}
impl Frame {
    fn push(&mut self, bit: bool) -> Option<&[u8]> {
        self.shift = (self.shift >> 1) | (u32::from(bit) << 23);
        if !self.active {
            if matches!(self.shift, 0x011616 | 0xfee9e9) {
                self.active = true;
                self.count = 0;
                self.flip = self.shift == 0xfee9e9;
                self.end = 0;
                self.data.clear();
            }
            return None;
        }
        self.count += 1;
        if self.count < 8 {
            return None;
        }
        self.count = 0;
        let byte = (self.shift >> 16) as u8 ^ if self.flip { 255 } else { 0 };
        if self.end == 0 {
            if !can_append(self.data.len(), byte.count_ones()) {
                self.active = false;
                return None;
            }
            if matches!(byte, 0x83 | 0x97) {
                self.end = self.data.len() + 3;
            }
        }
        self.data.push(byte);
        if self.end != self.data.len() {
            return None;
        }
        self.active = false;
        if self.end < 15 {
            return None;
        }
        let mut residue = 0u16;
        for &b in &self.data {
            residue ^= u16::from(b);
            for _ in 0..8 {
                residue = (residue >> 1) ^ if residue & 1 != 0 { 0x8408 } else { 0 };
            }
        }
        if residue != 0 {
            return None;
        }
        Some(&self.data[..self.end - 3])
    }
}
pub(super) struct Acars {
    ring: [f32; 40],
    taps: [C; 40],
    phases: [Frame; 40],
    at: usize,
    last: usize,
    mean: f32,
}
impl Default for Acars {
    fn default() -> Self {
        Self {
            ring: [0.; 40],
            taps: std::array::from_fn(|i| {
                let x = (i as f32 + 0.5) * PI / 40.;
                C::from_polar(x.sin(), -3. * x)
            }),
            phases: std::array::from_fn(|_| Frame::default()),
            at: 0,
            last: 0,
            mean: 0.,
        }
    }
}
impl Acars {
    pub fn push(&mut self, x: f32) -> Option<Track> {
        self.mean += 0.018 * (x - self.mean);
        self.ring[self.at % 40] = x - self.mean;
        self.at += 1;
        if !self.at.is_multiple_of(2) {
            return None;
        }
        // Matched half-sinusoid over two bits. A one-symbol shift advances
        // the carrier by 3/4 turn, cancelling the next quadrature rotation.
        let mut z = C::ZERO;
        for (i, h) in self.taps.iter().enumerate() {
            z += h * self.ring[(self.at + i) % 40]
        }
        let v = z;
        let mut result = None;
        for (i, y) in [v.re, v.im, v.re + v.im, v.re - v.im]
            .into_iter()
            .enumerate()
        {
            let Some(data) = self.phases[self.at % 20 * 2 + i].push(y > 0.) else {
                continue;
            };
            if self.at - self.last < 80 {
                continue;
            }
            let read = |s: &[u8]| {
                s.iter()
                    .map(|b| b & 127)
                    .map(|b| if b.is_ascii_graphic() { b as char } else { ' ' })
                    .collect::<String>()
                    .trim()
                    .to_string()
            };
            let mut t = Track::new(read(&data[1..8]));
            if t.id.is_empty() {
                continue;
            }
            t.name = format!("ACARS {}  {}", read(&data[9..11]), read(&data[12..]));
            self.last = self.at;
            result = Some(t);
        }
        result
    }
}

#[test]
fn msk_rejects_corrupt_payloads_and_handles_chunk_phase() {
    let mut payload = b"2TEST123AQ01\x02CHECK\x03".to_vec();
    let mut crc = 0u16;
    for x in &mut payload {
        if x.count_ones() % 2 == 0 {
            *x |= 128;
        }
        crc ^= u16::from(*x);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0x8408 } else { 0 };
        }
    }
    payload.extend(crc.to_le_bytes());
    for bad in [false, true] {
        let mut a = Acars::default();
        if bad {
            payload[14] ^= 3;
        }
        let mut wave = vec![0.; 20 * (payload.len() + 5) * 8 + 80];
        for (i, b) in [0x16, 0x16, 1].iter().chain(&payload).enumerate() {
            for j in 0..8 {
                let sign = if b >> j & 1 == 1 { 1. } else { -1. };
                for k in 0..40 {
                    let x = (k as f32 + 0.5) * PI / 40.;
                    wave[7 + 20 * (i * 8 + j) + k] += sign * x.sin() * (x * 3.).cos();
                }
            }
        }
        let reports: Vec<_> = wave
            .into_iter()
            .filter_map(|x| a.push(0.5 + x * 0.2))
            .collect();
        if bad {
            assert!(reports.is_empty())
        } else {
            assert_eq!(reports.len(), 1);
            assert_eq!(reports[0].id, "TEST123");
            assert!(reports[0].name.contains("CHECK"))
        }
    }
}
