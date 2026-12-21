//! SDR++ server protocol. See upstream core/src/server_protocol.h and dsp/compression.
//! The source is selected at the server. Remote GUI draw lists are left empty.
use crate::source::{Format, Source, SourceConfig, validate_rate};
use anyhow::{Result, bail, ensure};
use rustfft::num_complex::Complex32 as C;
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const CMD: u32 = 0;
const ACK: u32 = 1;
const IQ: u32 = 2;
const GET_UI: u32 = 0;
const START: u32 = 2;
const STOP: u32 = 3;
const TUNE: u32 = 4;
const TYPE: u32 = 6;
const COMPRESSION: u32 = 7;
const RATE: u32 = 128;
const DISCONNECT: u32 = 129;

fn packet(s: &mut impl Write, kind: u32, data: &[u8]) -> Result<()> {
    let mut hdr = [0u8; 8];
    hdr[..4].copy_from_slice(&kind.to_le_bytes());
    hdr[4..].copy_from_slice(&(8 + data.len() as u32).to_le_bytes());
    s.write_all(&hdr)?;
    s.write_all(data)?;
    Ok(())
}
fn command(s: &mut impl Write, kind: u32, code: u32, body: &[u8]) -> Result<()> {
    let mut data = code.to_le_bytes().to_vec();
    data.extend(body);
    packet(s, kind, &data)
}
fn number(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}
fn receive(s: &mut impl Read, buf: &mut Vec<u8>, max: usize) -> Result<u32> {
    let mut hdr = [0; 8];
    s.read_exact(&mut hdr)?;
    let size = number(&hdr[4..]) as usize;
    ensure!(
        (8..=max).contains(&size),
        "Invalid SDR++ packet size {size}"
    );
    buf.resize(size - 8, 0);
    s.read_exact(buf)?;
    Ok(number(&hdr))
}
fn parse_rate(buf: &[u8]) -> Result<u32> {
    ensure!(
        buf.len() == 12 && number(buf) == RATE,
        "Expected SDR++ sample rate, server may be busy"
    );
    let rate = f64::from_le_bytes(buf[4..].try_into()?).round() as u32;
    validate_rate(rate)?;
    Ok(rate)
}
pub struct Client {
    socket: TcpStream,
    rate: u32,
    buf: Vec<u8>,
    pos: usize,
    fmt: Format,
    scale: f32,
}
impl Client {
    pub fn open(mut socket: TcpStream, hz: u64) -> Result<Self> {
        let mut buf = vec![];
        ensure!(
            receive(&mut socket, &mut buf, 256)? == CMD,
            "Invalid server greeting"
        );
        let rate = parse_rate(&buf)?;
        command(&mut socket, CMD, COMPRESSION, &[0])?;
        command(&mut socket, CMD, TYPE, &[1])?;
        command(&mut socket, CMD, TUNE, &(hz as f64).to_le_bytes())?;
        command(&mut socket, CMD, START, &[])?;
        buf.clear();
        Ok(Self {
            socket,
            rate,
            buf,
            pos: 0,
            fmt: Format::Cs16,
            scale: 1.,
        })
    }
    fn next_block(&mut self) -> Result<()> {
        loop {
            match receive(&mut self.socket, &mut self.buf, 16 * 1024 * 1024)? {
                CMD if self.buf.len() >= 4 => match number(&self.buf) {
                    RATE => ensure!(
                        parse_rate(&self.buf)? == self.rate,
                        "Server sample rate changed, restart receiver"
                    ),
                    DISCONNECT => bail!("SDR++ server busy"),
                    _ => {}
                },
                ACK => {}
                IQ => {
                    let b = &self.buf;
                    ensure!(b.len() > 8, "Empty baseband packet");
                    self.fmt = match u16::from_le_bytes([b[2], b[3]]) {
                        0 => Format::Cs8,
                        1 => Format::Cs16,
                        2 => Format::Cf32,
                        _ => bail!("Unknown sample type"),
                    };
                    ensure!(
                        (b.len() - 8).is_multiple_of(self.fmt.width()),
                        "Incomplete baseband sample"
                    );
                    self.scale = if self.fmt == Format::Cf32 {
                        1.
                    } else {
                        f32::from_le_bytes(b[4..8].try_into()?)
                    };
                    self.pos = 8;
                    return Ok(());
                }
                kind => bail!("Unexpected SDR++ packet {kind}"),
            }
        }
    }
}
impl Source for Client {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        if self.pos == self.buf.len() {
            self.next_block()?;
        }
        let n = dst
            .len()
            .min((self.buf.len() - self.pos) / self.fmt.width());
        for x in &mut dst[..n] {
            *x = self.fmt.decode(&self.buf[self.pos..]) * self.scale;
            self.pos += self.fmt.width();
        }
        Ok(n)
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        command(&mut self.socket, CMD, TUNE, &(hz as f64).to_le_bytes())
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = command(&mut self.socket, CMD, STOP, &[]);
    }
}

fn encode(iq: &[C], kind: u8, bytes: &mut Vec<u8>) {
    bytes.clear();
    bytes.extend_from_slice(&[0, 0, kind, 0]);
    let peak = iq
        .iter()
        .map(|x| x.re.abs().max(x.im.abs()))
        .fold(1e-10f32, f32::max);
    bytes.extend_from_slice(&peak.to_le_bytes());
    for x in iq {
        for v in [x.re, x.im] {
            match kind {
                0 => bytes.push((v / peak * 127.).round() as i8 as u8),
                1 => bytes.extend_from_slice(&((v / peak * 32767.).round() as i16).to_le_bytes()),
                _ => bytes.extend_from_slice(&v.to_le_bytes()),
            }
        }
    }
}
pub fn serve(addr: &str, cfg: &SourceConfig) -> Result<()> {
    let listener = TcpListener::bind(addr)?;
    eprintln!("SDR++ server listening on {}", listener.local_addr()?);
    for socket in listener.incoming() {
        let socket = socket?;
        if let Err(err) = session(socket, cfg) {
            eprintln!("Session ended ({err:#})");
        }
    }
    Ok(())
}

fn session(mut socket: TcpStream, cfg: &SourceConfig) -> Result<()> {
    let mut src = cfg.open()?;
    let rate = src.rate();
    socket.set_write_timeout(Some(Duration::from_secs(3)))?;
    command(&mut socket, CMD, RATE, &(rate as f64).to_le_bytes())?;
    let mut reader = socket.try_clone()?;
    let (tx, rx) = mpsc::sync_channel(8);
    let worker = thread::spawn(move || {
        loop {
            let mut buf = vec![];
            if !matches!(receive(&mut reader, &mut buf, 65536), Ok(CMD))
                || buf.len() < 4
                || tx.send(buf).is_err()
            {
                break;
            }
        }
    });
    let result = (|| -> Result<()> {
        let mut running = false;
        let mut kind = 1;
        let mut iq = vec![C::ZERO; (rate as usize / 100).min(32768)];
        let mut bytes = vec![];
        let mut deadline = Instant::now();
        loop {
            let message = if running {
                match rx.try_recv() {
                    Ok(msg) => Some(msg),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(_) => return Ok(()),
                }
            } else {
                Some(rx.recv_timeout(Duration::from_secs(60))?)
            };
            if let Some(data) = message {
                match number(&data) {
                    GET_UI => command(&mut socket, ACK, GET_UI, &[])?,
                    START => {
                        running = true;
                        deadline = Instant::now();
                    }
                    STOP => running = false,
                    TUNE if data.len() == 12 => {
                        let hz = f64::from_le_bytes(data[4..].try_into()?) as u64;
                        if matches!(
                            cfg.kind,
                            crate::source::Input::Rtl
                                | crate::source::Input::RtlTcp
                                | crate::source::Input::Soapy
                                | crate::source::Input::Sdrpp
                        ) {
                            src.tune(hz)?;
                        }
                        command(&mut socket, ACK, TUNE, &[])?;
                    }
                    TYPE if data.len() == 5 && data[4] <= 2 => kind = data[4],
                    COMPRESSION => {} // Uncompressed packets are legal regardless of the client preference.
                    _ => packet(&mut socket, 6, &[2])?,
                }
            } else {
                let n = src.read(&mut iq)?;
                if n == 0 {
                    return Ok(());
                }
                encode(&iq[..n], kind, &mut bytes);
                packet(&mut socket, IQ, &bytes)?;
                if cfg.paced() {
                    deadline += Duration::from_secs_f64(n as f64 / rate as f64);
                    thread::sleep(deadline.saturating_duration_since(Instant::now()));
                }
            }
        }
    })();
    drop(rx);
    let _ = socket.shutdown(Shutdown::Both);
    let _ = worker.join();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_server_streams_iq() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let worker = thread::spawn(move || {
            let _ = session(listener.accept().unwrap().0, &SourceConfig::default());
        });
        let mut client = Client::open(TcpStream::connect(addr)?, 100000000)?;
        assert_eq!(client.rate(), 1024000);
        let mut expected = vec![C::ZERO; 11000];
        SourceConfig::default().open()?.read(&mut expected)?;
        let mut got = vec![C::ZERO; 11000];
        let mut pos = 0;
        while pos < got.len() {
            pos += client.read(&mut got[pos..])?;
        }
        assert!(
            got.iter()
                .zip(expected)
                .all(|(x, y)| (*x - y).norm() < 0.00005)
        );
        drop(client);
        worker.join().unwrap();
        Ok(())
    }
    #[test]
    fn length_bound() {
        assert!(receive(&mut &[255; 8][..], &mut vec![], 65536).is_err());
    }
}
