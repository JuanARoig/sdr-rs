//! Framing derived from the SDR++ Falcon 9 and RyFi modules (GPL-3.0).
use super::fec::{repair, viterbi};
use std::{
    fs::File,
    io::{self, Write},
};

const FALCON: [u8; 255] = include!("falcon.rs");
const RYFI: [u8; 1020] = include!("ryfi.rs");

fn basis(x: u8, rows: [u8; 8]) -> u8 {
    rows.into_iter()
        .enumerate()
        .filter(|(n, _)| x & (1 << n) != 0)
        .fold(0, |a, (_, b)| a ^ b)
}
pub(super) fn decode(symbols: &[i8], falcon: bool) -> Option<Vec<u8>> {
    if symbols.len() != if falcon { 10200 } else { 16336 } {
        return None;
    }
    let (depth, size) = if falcon { (5, 239) } else { (4, 223) };
    let data = if falcon {
        symbols
            .as_chunks::<8>()
            .0
            .iter()
            .map(|s| s.iter().fold(0, |a, &x| (a << 1) | u8::from(x > 0)))
            .collect::<Vec<_>>()
    } else {
        let mut v = viterbi(symbols, &[0o161, 0o127], 1020);
        for (x, s) in v.iter_mut().zip(RYFI) {
            *x ^= s;
        }
        v
    };
    if data.len() != depth * 255 {
        return None;
    }
    let mut frame = vec![0; depth * size];
    for j in 0..depth {
        let mut block = [0; 255];
        for (x, &v) in block.iter_mut().zip(data.iter().skip(j).step_by(depth)) {
            *x = if falcon {
                basis(v, [0xcc, 0xac, 0x79, 0xf0, 0xfd, 0x2e, 0x42, 0xc5])
            } else {
                v
            };
        }
        if !repair(&mut block, falcon) {
            return None;
        }
        for (i, &b) in block[..size].iter().enumerate() {
            if falcon {
                let k = i * depth + j;
                frame[k] =
                    basis(b, [0x7b, 0xaf, 0x99, 0xfa, 0x86, 0xec, 0xef, 0x8d]) ^ FALCON[k % 255];
            } else {
                frame[j * size + i] = b;
            }
        }
    }
    Some(frame)
}

#[derive(Default)]
pub(super) struct Packets {
    last: Option<u32>,
    partial: Vec<u8>,
    pub video: Vec<Vec<u8>>,
    pub gps: Vec<String>,
    pub count: u64,
}
impl Packets {
    fn emit(&mut self, falcon: bool, out: &mut Option<File>) -> io::Result<()> {
        let packet = &self.partial;
        if falcon {
            if let Some(id) = packet.get(2..10)
                && matches!(
                    u64::from_be_bytes(id.try_into().unwrap()),
                    0x0117fe0800320303 | 0x0112fa0800320303
                )
            {
                // Bytes 25..len-2 contain text. Exclude packet trailer, padding
                // and control sequences before showing telemetry in a terminal.
                if let Some(data) = packet.get(25..packet.len() - 2) {
                    let line: String = data
                        .iter()
                        .take(512)
                        .take_while(|&&c| c != 0)
                        .filter(|&&c| c.is_ascii_graphic() || c == b' ')
                        .map(|&c| char::from(c))
                        .collect();
                    if !line.trim().is_empty() && self.gps.len() < 128 {
                        self.gps.push(line);
                    }
                }
                return Ok(());
            }
            if packet.len() < 965 || packet[2..10] != 0x01123201042e1403u64.to_be_bytes() {
                return Ok(());
            }
            if self.video.len() < 128 {
                self.video.push(packet[25..965].to_vec());
            }
            if let Some(f) = out {
                f.write_all(&packet[25..965])?;
            }
        } else if let Some(f) = out {
            f.write_all(packet)?;
        }
        self.count += 1;
        Ok(())
    }
    fn len(&self, falcon: bool) -> Option<usize> {
        let len = u16::from_be_bytes(self.partial.get(..2)?.try_into().ok()?);
        Some(2 + usize::from(if falcon { len & 0xfff } else { len }))
    }
    pub fn accept(&mut self, frame: &[u8], falcon: bool, out: &mut Option<File>) -> io::Result<()> {
        let word = |i| u16::from_be_bytes([frame[i], frame[i + 1]]);
        let (id, mask, data, first, last, none) = if falcon {
            let h = u32::from_be_bytes(frame[..4].try_into().unwrap());
            (
                (h >> 11) & 0x7ffff,
                0x7ffff,
                &frame[4..],
                (h & 2047) as usize,
                usize::MAX,
                2047,
            )
        } else {
            (
                u32::from(word(0)),
                65535,
                &frame[6..],
                usize::from(word(2)),
                usize::from(word(4)),
                65535,
            )
        };
        if self.last.is_none_or(|v| (v + 1) & mask != id) {
            self.partial.clear();
        }
        self.last = Some(id);
        if first != none && first >= data.len() {
            self.partial.clear();
            return Ok(());
        }
        if !self.partial.is_empty() {
            let upto = first.min(data.len());
            self.partial.extend_from_slice(&data[..upto]);
            if let Some(n) = self.len(falcon)
                && self.partial.len() >= n
            {
                self.partial.truncate(n);
                self.emit(falcon, out)?;
                self.partial.clear();
            }
        }
        if first == none {
            return Ok(());
        }
        self.partial.clear();
        let mut pos = first;
        while pos < data.len() && pos <= last {
            let end = (pos + 2).min(data.len());
            self.partial.extend_from_slice(&data[pos..end]);
            let Some(len) = self.len(falcon) else {
                break;
            };
            if len == 2 {
                self.partial.clear();
                break;
            }
            self.partial
                .extend_from_slice(&data[end..(pos + len).min(data.len())]);
            if self.partial.len() < len {
                break;
            }
            self.emit(falcon, out)?;
            self.partial.clear();
            pos += len;
        }
        Ok(())
    }
}

#[test]
fn reassemble_across_frames_and_discard_after_gap() {
    let mut p = Packets::default();
    p.accept(&[0, 3, 0, 0, 0, 0, 0, 4, 1], false, &mut None)
        .unwrap();
    p.accept(&[0, 4, 255, 255, 255, 255, 2, 3, 4], false, &mut None)
        .unwrap();
    assert_eq!(p.count, 1);
    p.accept(&[0, 5, 0, 0, 0, 0, 0, 4, 1], false, &mut None)
        .unwrap();
    p.accept(&[0, 7, 255, 255, 255, 255, 2, 3, 4], false, &mut None)
        .unwrap();
    assert_eq!(p.count, 1);
    let mut frame = vec![0; 1195];
    frame[4..6].copy_from_slice(&963u16.to_be_bytes());
    frame[6..14].copy_from_slice(&0x01123201042e1403u64.to_be_bytes());
    p.accept(&frame, true, &mut None).unwrap();
    assert_eq!(p.count, 2);
}
#[test]
fn ryfi_coded_frame() {
    let v = super::fec::encode(&RYFI, &[0o161, 0o127], 8);
    assert_eq!(decode(&v, false).unwrap(), vec![0; 892]);
    assert_eq!(&decode(&[-1; 10200], true).unwrap()[..255], &FALCON);
}

#[test]
fn gps_packets_are_separate_from_video() {
    for id in [0x0117fe0800320303u64, 0x0112fa0800320303] {
        let mut p = Packets::default();
        for n in 0..28 {
            p.partial = vec![0; n];
            p.emit(true, &mut None).unwrap();
        }
        let mut frame = vec![0; 4 + 25 + 8 + 2];
        frame[4..6].copy_from_slice(&33u16.to_be_bytes());
        frame[6..14].copy_from_slice(&id.to_be_bytes());
        frame[29..37].copy_from_slice(b"GPS 123\n");
        p.accept(&frame, true, &mut None).unwrap();
        assert_eq!(p.gps, ["GPS 123"]);
        assert!(p.video.is_empty());
    }
}
