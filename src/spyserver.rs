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
pub type Capabilities = (Vec<(u32, u32)>, u32);
fn capabilities(info: &[u8]) -> Result<Capabilities> {
    ensure!(info.len() >= 48, "Truncated SpyServer description");
    let max = word(info, 2);
    let rates: Vec<_> = (word(info, 10)..=word(info, 4).min(31))
        .map(|d| (d, max >> d))
        .filter(|(_, hz)| validate_rate(*hz).is_ok())
        .collect();
    ensure!(!rates.is_empty(), "No usable SpyServer sample rate");
    Ok((rates, word(info, 6)))
}
#[cfg(feature = "gui")]
pub fn probe(address: &str) -> Result<Capabilities> {
    capabilities(&Client::handshake(&mut crate::source::connect(address)?)?)
}
fn digital(airspy: bool, limit: u32, gain: Option<u32>, d: u32) -> u32 {
    let db = if airspy {
        limit.saturating_sub(gain.unwrap_or(limit))
    } else {
        0
    };
    db.saturating_add(3 * d)
}
// Resolve saved IDs only after the server identifies its device. The
// sample-rate index is relative to MinimumIQDecimation, not an exponent.
fn saved_settings(
    cfg: &SourceConfig,
    info: &[u8],
    rates: &[(u32, u32)],
) -> crate::source::SpyProfile {
    let name = match word(info, 0) {
        1 => "Airspy One",
        2 => "Airspy HF+",
        3 => "RTL-SDR",
        _ => return Default::default(),
    };
    let key = format!("{name} [{:08X}]", word(info, 1));
    let Some(mut saved) = cfg.hardware.spy_profiles.get(&key).cloned() else {
        return Default::default();
    };
    saved.gain = saved.gain.filter(|g| *g <= word(info, 6));
    saved.rate_id = saved
        .rate_id
        .and_then(|id| word(info, 10).checked_add(id))
        .filter(|d| rates.iter().any(|r| r.0 == *d));
    saved
}

pub struct Client {
    changed: bool,
    caps: Capabilities,
    airspy: bool,
    decimation: u32,
    socket: TcpStream,
    block: Block,
    rate: u32,
}
impl Client {
    fn handshake(socket: &mut TcpStream) -> Result<Vec<u8>> {
        let app = b"sdr-rs";
        let mut hello = [0u32, app.len() as u32 + 4, VERSION]
            .map(u32::to_le_bytes)
            .concat();
        hello.extend(app);
        socket.write_all(&hello)?;
        let mut info = vec![];
        for _ in 0..16 {
            if message(socket, &mut info)? & 0xffff == 0 {
                break;
            }
            info.clear();
        }
        ensure!(info.len() >= 48, "Expected SpyServer device description");
        Ok(info)
    }

    pub fn open(mut socket: TcpStream, cfg: &SourceConfig) -> Result<Self> {
        let info = Self::handshake(&mut socket)?;
        let (rates, limit) = capabilities(&info)?;
        let saved = saved_settings(cfg, &info, &rates);
        let requested = cfg.hardware.spy_decimation.or(saved.rate_id);
        let gain = cfg.gain.map(|g| (g as u32).min(limit)).or(saved.gain);
        let (decimation, rate) = rates
            .iter()
            .copied()
            .filter(|(d, _)| requested.is_none_or(|n| n == *d))
            .min_by_key(|(_, hz)| hz.abs_diff(cfg.rate))
            .context("No usable SpyServer sample rate")?;
        validate_rate(rate)?;
        let format = match word(&info, 11) {
            0 => match cfg.hardware.spy_format.or(saved.format) {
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
        if let Some(gain) = gain {
            setting(&mut socket, 2, gain)?;
        }
        let airspy = word(&info, 0) == 1;
        setting(&mut socket, 103, digital(airspy, limit, gain, decimation))?;
        setting(&mut socket, 1, 1)?;
        Ok(Self {
            changed: true,
            caps: (rates, limit),
            airspy,
            decimation,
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
    fn spy_info(&mut self) -> Option<Capabilities> {
        std::mem::take(&mut self.changed).then(|| self.caps.clone())
    }
    fn configure_hardware(&mut self, cfg: &SourceConfig) -> Result<()> {
        if let Some(g) = cfg.gain {
            ensure!(g.is_finite(), "Invalid SpyServer gain");
            let limit = self.caps.1;
            let gain = (g as u32).min(limit);
            setting(&mut self.socket, 2, gain)?;
            setting(
                &mut self.socket,
                103,
                digital(self.airspy, limit, Some(gain), self.decimation),
            )?;
        }
        Ok(())
    }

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
                if kind == 0 {
                    let updated = capabilities(&b.bytes)?;
                    ensure!(
                        updated.0.contains(&(self.decimation, self.rate)),
                        "Server removed the active sample rate. Reconnect to choose a new one"
                    );
                    self.airspy = word(&b.bytes, 0) == 1;
                    self.changed |= self.caps != updated;
                    self.caps = updated;
                    continue;
                }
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
        let mut updated = info;
        updated[6] = 15;
        stream.write_all(&[VERSION, 0, 0, 0, 48].map(u32::to_le_bytes).concat())?;
        stream.write_all(&updated.map(u32::to_le_bytes).concat())?;
        stream.write_all(&[VERSION, 102, 1, 1, 6].map(u32::to_le_bytes).concat())?;
        stream.write_all(&[0, 0, 64, 0, 0, 128])?;
        for (id, value) in [(2, 15), (103, 3)] {
            let mut b = [0; 16];
            stream.read_exact(&mut b)?;
            assert_eq!((word(&b, 2), word(&b, 3)), (id, value));
        }
        Ok(())
    });
    let mut client = Client::open(TcpStream::connect(addr)?, &SourceConfig::default())?;
    assert_eq!(client.rate(), 1024000);
    assert_eq!(client.spy_info().unwrap().1, 42);
    assert!(client.spy_info().is_none());
    let mut out = [C::ZERO; 2];
    assert_eq!(client.read(&mut out)?, 1);
    assert_eq!(out[0], C::new(0.5, -1.));
    let (rates, max) = client.spy_info().unwrap();
    assert_eq!(rates[5], (5, 64000));
    assert_eq!(max, 15);
    client.configure_hardware(&SourceConfig {
        gain: Some(83.),
        ..Default::default()
    })?;
    assert_eq!(digital(true, 21, Some(14), 2), 13);
    peer.join().unwrap()
}

#[test]
fn saved_ids_require_matching_hardware_and_use_minimum_decimation() {
    let mut cfg = SourceConfig::default();
    cfg.hardware.spy_profiles.insert(
        "Airspy One [00001234]".into(),
        crate::source::SpyProfile {
            gain: Some(5),
            rate_id: Some(1),
            format: Some(Format::Cf32),
        },
    );
    let info = |id, max| {
        [1u32, id, 2048000, 0, 5, 1, max, 0, 1766000000, 8, 2, 0]
            .map(u32::to_le_bytes)
            .concat()
    };
    let rates = capabilities(&info(0x1234, 15)).unwrap().0;
    let s = saved_settings(&cfg, &info(0x1234, 15), &rates);
    assert_eq!(
        (s.gain, s.rate_id, s.format),
        (Some(5), Some(3), Some(Format::Cf32))
    );
    assert_eq!(
        saved_settings(&cfg, &info(0x1235, 15), &rates),
        Default::default()
    );
    assert_eq!(saved_settings(&cfg, &info(0x1234, 4), &rates).gain, None);
}
