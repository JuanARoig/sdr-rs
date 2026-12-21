//! SpyServer IQ-only client. Protocol by Youssef Touil, with the SDR++ corrections.
//! See source_modules/spyserver_source/src/spyserver_protocol.h in the upstream tree.
use crate::source::{Format, Source, SourceConfig, validate_rate};
use anyhow::{Context, Result, ensure};
use rustfft::num_complex::Complex32 as C;
use std::{
    io::{Read, Write},
    net::TcpStream,
};

const VERSION: u32 = (2 << 24) | 1700;
struct Block {
    bytes: Vec<u8>,
    offset: usize,
    width: usize,
    gain: f32,
}
fn word(b: &[u8], idx: usize) -> u32 {
    u32::from_le_bytes(b[4 * idx..4 * idx + 4].try_into().unwrap())
}
fn message(socket: &mut impl Read, buf: &mut Vec<u8>) -> Result<u32> {
    let mut hdr = [0; 20];
    socket.read_exact(&mut hdr)?;
    let len = word(&hdr, 4) as usize;
    ensure!(len <= 1 << 20, "Oversized SpyServer message");
    buf.resize(len, 0);
    socket.read_exact(buf)?;
    Ok(word(&hdr, 1))
}
fn setting(socket: &mut TcpStream, id: u32, value: u32) -> Result<()> {
    socket.write_all(&[2u32, 8, id, value].map(u32::to_le_bytes).concat())?;
    Ok(())
}
pub struct Client {
    socket: TcpStream,
    block: Block,
    rate: u32,
}
impl Client {
    pub fn open(mut socket: TcpStream, cfg: &SourceConfig) -> Result<Self> {
        let app = b"sdr-rs";
        let mut hello = [0u32, app.len() as u32 + 4, VERSION]
            .map(u32::to_le_bytes)
            .concat();
        hello.extend(app);
        socket.write_all(&hello)?;
        let mut info = vec![];
        for _ in 0..16 {
            if message(&mut socket, &mut info)? & 0xffff == 0 {
                break;
            }
            info.clear();
        }
        ensure!(info.len() >= 48, "Expected SpyServer device description");
        let max = word(&info, 2);
        let first = word(&info, 10);
        let last = word(&info, 4).min(31);
        let decimation = (first..=last)
            .filter(|d| max >> d >= 8000 && cfg.hardware.spy_decimation.is_none_or(|n| n == *d))
            .min_by_key(|d| (max >> d).abs_diff(cfg.rate))
            .context("No usable SpyServer sample rate")?;
        let rate = max >> decimation;
        validate_rate(rate)?;
        let format = match word(&info, 11) {
            0 => match cfg.hardware.spy_format {
                None | Some(Format::Cs16) => 2,
                Some(Format::Cu8) => 1,
                Some(Format::Cf32) => 4,
                _ => anyhow::bail!("Use cu8, cs16 or cf32 for SpyServer"),
            },
            forced => forced,
        };
        ensure!((1..=4).contains(&format), "Unsupported SpyServer encoding");
        setting(&mut socket, 100, format)?;
        setting(&mut socket, 102, decimation)?;
        setting(&mut socket, 101, cfg.center.try_into()?)?;
        setting(&mut socket, 0, 1)?;
        if let Some(gain) = cfg.gain {
            setting(&mut socket, 2, (gain as u32).min(word(&info, 6)))?;
        }
        setting(&mut socket, 103, decimation * 3)?;
        setting(&mut socket, 1, 1)?;
        Ok(Self {
            socket,
            rate,
            block: Block {
                bytes: vec![],
                offset: 0,
                width: 0,
                gain: 1.,
            },
        })
    }
}
impl Source for Client {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        setting(&mut self.socket, 101, hz.try_into()?)
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        let b = &mut self.block;
        if b.offset == b.bytes.len() {
            b.width = 0;
            for _ in 0..64 {
                let tag = message(&mut self.socket, &mut b.bytes)?;
                let kind = tag & 0xffff;
                b.width = match kind {
                    100 => 2,
                    101 => 4,
                    102 => 6,
                    103 => 8,
                    _ => continue,
                };
                ensure!(
                    !b.bytes.is_empty() && b.bytes.len().is_multiple_of(b.width),
                    "Invalid SpyServer I/Q size"
                );
                let db = (tag >> 16) as f32;
                b.gain = 10.0f32.powf(if kind == 103 { db / 20. } else { -db / 20. });
                b.offset = 0;
                break;
            }
        }
        ensure!(
            b.width != 0 && b.offset < b.bytes.len(),
            "Expected SpyServer I/Q"
        );
        let n = dst.len().min((b.bytes.len() - b.offset) / b.width);
        for x in &mut dst[..n] {
            let data = &b.bytes[b.offset..];
            *x = match b.width {
                2 => C::new(data[0] as f32 - 128., data[1] as f32 - 128.) / 128.,
                4 => Format::Cs16.decode(data),
                6 => {
                    let s = |i: usize| {
                        i32::from_le_bytes([0, data[i], data[i + 1], data[i + 2]]) as f32
                            / 2147483648.
                    };
                    C::new(s(0), s(3))
                }
                _ => Format::Cf32.decode(data),
            } * b.gain;
            b.offset += b.width;
        }
        Ok(n)
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = setting(&mut self.socket, 1, 0);
    }
}
#[test]
fn spyserver_negotiates_decimation_and_reads_iq() -> Result<()> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let peer = std::thread::spawn(move || -> Result<()> {
        let mut stream = listener.accept()?.0;
        let mut hello = [0; 12 + b"sdr-rs".len()];
        stream.read_exact(&mut hello)?;
        assert_eq!(word(&hello, 1) as usize, hello.len() - 8);
        assert_eq!(word(&hello, 2), VERSION);
        assert_eq!(&hello[12..], b"sdr-rs");
        let info = [3, 0, 2048000, 0, 5, 1, 42, 0, 1766000000, 8, 0, 0];
        stream.write_all(&[VERSION, 0, 0, 0, 48].map(u32::to_le_bytes).concat())?;
        stream.write_all(&info.map(u32::to_le_bytes).concat())?;
        for id in [100, 102, 101, 0, 103, 1] {
            let mut setting = [0; 16];
            stream.read_exact(&mut setting)?;
            assert_eq!(word(&setting, 2), id);
            if id == 102 {
                assert_eq!(word(&setting, 3), 1);
            }
        }
        stream.write_all(&[VERSION, 102, 1, 1, 6].map(u32::to_le_bytes).concat())?;
        stream.write_all(&[0, 0, 64, 0, 0, 128])?;
        Ok(())
    });
    let mut client = Client::open(TcpStream::connect(addr)?, &SourceConfig::default())?;
    assert_eq!(client.rate(), 1024000);
    let mut out = [C::ZERO; 2];
    assert_eq!(client.read(&mut out)?, 1);
    assert_eq!(out[0], C::new(0.5, -1.));
    peer.join().unwrap()
}
