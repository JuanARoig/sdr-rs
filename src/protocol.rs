//! SDR++ server protocol. See upstream core/src/server_protocol.h and dsp/compression.
//! The server operator selects the input. SmGui carries source controls.
use crate::remote;
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize, clap::ValueEnum)]
#[repr(u8)]
pub enum Pcm {
    I8,
    #[default]
    I16,
    F32,
}
const MAX_PACKET: usize = 16_777_216;
const COMPRESSED: u32 = 3;
const UI_ACTION: u32 = 1;
use crate::source::{Format, Source, SourceConfig, validate_rate};
use anyhow::{Context, Result, bail, ensure};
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
    menu: Option<Vec<remote::Widget>>,
    setup: bool,
    received: u64,
    since: Instant,
    mbps: f64,
    decompressor: zstd::bulk::Decompressor<'static>,
}
impl Client {
    pub fn open(mut socket: TcpStream, cfg: &SourceConfig) -> Result<Self> {
        let mut buf = vec![];
        ensure!(
            receive(&mut socket, &mut buf, 256)? == CMD,
            "Invalid server greeting"
        );
        let rate = parse_rate(&buf)?;
        command(&mut socket, CMD, COMPRESSION, &[cfg.compression as u8])?;
        command(&mut socket, CMD, TYPE, &[cfg.remote_format as u8])?;
        buf.clear();
        let mut decompressor = zstd::bulk::Decompressor::new()?;
        decompressor.window_log_max(24)?;
        let mut client = Self {
            socket,
            rate,
            buf,
            pos: 0,
            fmt: Format::Cs16,
            scale: 1.,
            menu: None,
            setup: cfg.remote_setup,
            received: 0,
            since: Instant::now(),
            mbps: 0.,
            decompressor,
        };
        if cfg.remote_setup {
            command(&mut client.socket, CMD, GET_UI, &[])?;
            client.read_menu()?;
        } else {
            client.begin(cfg.center)?;
        }
        Ok(client)
    }
    fn read_menu(&mut self) -> Result<()> {
        for _ in 0..32 {
            let kind = receive(&mut self.socket, &mut self.buf, MAX_PACKET)?;
            ensure!(self.buf.len() >= 4, "Missing SDR++ UI reply");
            match (kind, number(&self.buf)) {
                (CMD, RATE) => self.rate = parse_rate(&self.buf)?,
                (ACK, GET_UI | UI_ACTION) => {
                    self.menu = Some(remote::parse(&self.buf[4..])?);
                    self.buf.clear();
                    return Ok(());
                }
                _ => bail!("Server refused setup"),
            }
        }
        bail!("No SDR++ menu received")
    }
    fn next_block(&mut self) -> Result<()> {
        loop {
            let kind = receive(&mut self.socket, &mut self.buf, MAX_PACKET)?;
            self.received += (self.buf.len() + 8) as u64;
            let elapsed = self.since.elapsed().as_secs_f64();
            if elapsed >= 0.25 {
                self.mbps = 8e-6 * self.received as f64 / elapsed;
                self.received = 0;
                self.since = Instant::now();
            }
            match kind {
                CMD if self.buf.len() >= 4 => match number(&self.buf) {
                    RATE => ensure!(
                        parse_rate(&self.buf)? == self.rate,
                        "Server sample rate changed, restart receiver"
                    ),
                    DISCONNECT => bail!("SDR++ server busy"),
                    _ => {}
                },
                ACK => {
                    if self.buf.len() >= 4 && matches!(number(&self.buf), GET_UI | UI_ACTION) {
                        self.menu = Some(remote::parse(&self.buf[4..])?);
                    }
                }
                IQ | COMPRESSED => {
                    if kind == COMPRESSED {
                        self.buf = self.decompressor.decompress(&self.buf, MAX_PACKET)?;
                    }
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
    fn transport(&mut self, fmt: Pcm, compress: bool) -> Result<()> {
        command(&mut self.socket, CMD, COMPRESSION, &[compress as u8])?;
        command(&mut self.socket, CMD, TYPE, &[fmt as u8])
    }
    fn throughput(&self) -> f64 {
        self.mbps
    }

    fn begin(&mut self, hz: u64) -> Result<()> {
        self.since = Instant::now();
        self.received = 0;
        self.setup = false;
        self.tune(hz)?;
        command(&mut self.socket, CMD, START, &[])?;
        command(&mut self.socket, CMD, GET_UI, &[])
    }
    fn menu(&mut self) -> Option<Vec<remote::Widget>> {
        self.menu.take()
    }
    fn action(&mut self, action: remote::Action) -> Result<()> {
        command(&mut self.socket, CMD, UI_ACTION, &action.encode()?)?;
        if self.setup {
            self.read_menu()?;
        }
        Ok(())
    }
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
    serve_list(addr, std::slice::from_ref(cfg))
}
pub fn serve_list(addr: &str, choices: &[SourceConfig]) -> Result<()> {
    ensure!((1..=32).contains(&choices.len()), "Choose 1 to 32 sources");
    let listener = TcpListener::bind(addr)?;
    eprintln!("SDR++ server listening on {}", listener.local_addr()?);
    for socket in listener.incoming() {
        let socket = socket?;
        if let Err(err) = session_list(socket, choices) {
            eprintln!("Session ended ({err:#})");
        }
    }
    Ok(())
}

#[cfg(test)]
fn session(socket: TcpStream, cfg: &SourceConfig) -> Result<()> {
    session_list(socket, std::slice::from_ref(cfg))
}
fn session_list(mut socket: TcpStream, choices: &[SourceConfig]) -> Result<()> {
    let cfg = &choices[0];
    // A receiver with a selectable rate is opened only after setup. Avoid
    // filling its USB queue with old samples while a client browses controls.
    let mut deferred = remote::selectable_rate(cfg);
    let mut src = if deferred { None } else { Some(cfg.open()?) };
    let mut rate = src.as_ref().map_or(cfg.rate, |s| s.rate());
    validate_rate(rate)?;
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
        let mut cfg = cfg.clone();
        let mut menu = remote::Server {
            device: remote::DeviceMenu::read(&cfg)?,
            rsp_model: src.as_ref().and_then(|s| s.rsp_model()),
            choices: choices.to_vec(),
            ..Default::default()
        };
        let mut dc = C::ZERO;
        let mut compression = false;
        let mut compressor = zstd::bulk::Compressor::new(1)?;
        let mut kind = 1;
        let mut iq = vec![C::ZERO; (rate as usize / 100).min(32768)];
        let mut bytes = vec![];
        let mut deadline = Instant::now();
        loop {
            let message = if menu.running {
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
                    GET_UI => command(&mut socket, ACK, GET_UI, &menu.menu(&cfg, rate)?)?,
                    UI_ACTION => {
                        let Ok((sync, change)) = remote::Action::parse(&data[4..]) else {
                            packet(&mut socket, 6, &[3])?;
                            continue;
                        };
                        let switching = change.0 == remote::SOURCE_LABEL;
                        let before = cfg.clone();
                        match menu.apply(&mut cfg, change) {
                            Ok(true) => {
                                if let Some(source) = src.as_mut()
                                    && source.configure_hardware(&cfg).is_err()
                                {
                                    cfg = before;
                                    source
                                        .configure_hardware(&cfg)
                                        .context("Receiver did not restore previous settings")?;
                                    packet(&mut socket, 6, &[3])?;
                                    continue;
                                }
                            }
                            Ok(false) => {
                                dc = C::ZERO;
                                if switching {
                                    src = None;
                                    menu.device = remote::DeviceMenu::read(&cfg)?;
                                    deferred = remote::selectable_rate(&cfg);
                                    if !deferred {
                                        src = Some(cfg.open()?);
                                    }
                                    menu.rsp_model = src.as_ref().and_then(|s| s.rsp_model());
                                    rate = src.as_ref().map_or(cfg.rate, |s| s.rate());
                                    validate_rate(rate)?;
                                    iq.resize((rate as usize / 100).min(32768), C::ZERO);
                                    command(&mut socket, CMD, RATE, &(rate as f64).to_le_bytes())?;
                                } else if deferred && cfg.rate != rate {
                                    validate_rate(cfg.rate)?;
                                    rate = cfg.rate;
                                    iq.resize((rate as usize / 100).min(32768), C::ZERO);
                                    command(&mut socket, CMD, RATE, &(rate as f64).to_le_bytes())?;
                                }
                            }
                            Err(_) => {
                                packet(&mut socket, 6, &[3])?;
                                continue;
                            }
                        }
                        if sync {
                            command(&mut socket, ACK, UI_ACTION, &menu.menu(&cfg, rate)?)?;
                        }
                    }
                    5 => command(&mut socket, CMD, RATE, &(rate as f64).to_le_bytes())?,
                    START => {
                        if src.is_none() {
                            let opened = cfg.open()?;
                            if opened.rate() != rate {
                                rate = opened.rate();
                                validate_rate(rate)?;
                                iq.resize((rate as usize / 100).min(32768), C::ZERO);
                                command(&mut socket, CMD, RATE, &(rate as f64).to_le_bytes())?;
                            }
                            menu.rsp_model = opened.rsp_model();
                            src = Some(opened);
                        }
                        menu.running = true;
                        deadline = Instant::now();
                    }
                    STOP => {
                        menu.running = false;
                        if deferred {
                            src = None;
                            dc = C::ZERO;
                        }
                    }
                    TUNE if data.len() == 12 => {
                        let hz = f64::from_le_bytes(data[4..].try_into()?) as u64;
                        if crate::engine::tunable(cfg.kind) {
                            if let Some(source) = src.as_mut() {
                                source.tune(hz)?;
                            }
                            cfg.center = hz;
                            dc = C::ZERO;
                        }
                        command(&mut socket, ACK, TUNE, &[])?;
                    }
                    TYPE if data.len() == 5 && data[4] <= 2 => kind = data[4],
                    COMPRESSION if data.len() == 5 && data[4] <= 1 => compression = data[4] != 0,
                    _ => packet(&mut socket, 6, &[2])?,
                }
            } else {
                let n = src
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("Missing active input"))?
                    .read(&mut iq)?;
                if n == 0 {
                    return Ok(());
                }
                for x in &mut iq[..n] {
                    if menu.swap {
                        std::mem::swap(&mut x.re, &mut x.im);
                    }
                    if menu.dc_block {
                        dc += (*x - dc) * (125. / rate as f32);
                        *x -= dc;
                    }
                }
                encode(&iq[..n], kind, &mut bytes);
                if compression {
                    packet(&mut socket, COMPRESSED, &compressor.compress(&bytes)?)?;
                } else {
                    packet(&mut socket, IQ, &bytes)?;
                }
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
        let mut client = Client::open(TcpStream::connect(addr)?, &SourceConfig::default())?;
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
    fn server_source_selection() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let worker = thread::spawn(move || {
            let _ = session_list(
                listener.accept().unwrap().0,
                &[
                    SourceConfig::default(),
                    SourceConfig {
                        rate: 1200000,
                        ..Default::default()
                    },
                ],
            );
        });
        let cfg = SourceConfig {
            remote_setup: true,
            ..Default::default()
        };
        let mut client = Client::open(TcpStream::connect(addr)?, &cfg)?;
        client.action(remote::Action(
            remote::SOURCE_LABEL.into(),
            remote::Value::Int(1),
        ))?;
        assert_eq!(client.rate(), 1200000);
        client.begin(cfg.center)?;
        assert_eq!(client.read(&mut [C::ZERO; 16])?, 16);
        drop(client);
        worker.join().unwrap();
        Ok(())
    }
    #[test]
    fn remote_rate_round_trip_before_opening_hardware() -> Result<()> {
        for (address, index, expected) in [
            ("hackrf", 1, 4_000_000),
            ("plutosdr", 1, 1_500_000),
            ("plutosdr", 121, 61_440_000),
            ("pluto-ip", 120, 61_000_000),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let addr = listener.local_addr()?;
            let worker = thread::spawn(move || {
                let _ = session(
                    listener.accept().unwrap().0,
                    &SourceConfig {
                        kind: crate::source::Input::Native,
                        address: address.into(),
                        rate: 2_000_000,
                        ..Default::default()
                    },
                );
            });
            let socket = TcpStream::connect(addr)?;
            socket.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut client = Client::open(
                socket,
                &SourceConfig {
                    remote_setup: true,
                    ..Default::default()
                },
            )?;
            assert_eq!(client.rate(), 2_000_000);
            let label = remote::Value::Text(remote::RATE_LABEL.into());
            client.action(remote::Action(
                remote::RATE_LABEL.into(),
                remote::Value::Int(index),
            ))?;
            assert_eq!(client.rate(), expected);
            assert!(
                client
                    .menu()
                    .unwrap()
                    .iter()
                    .any(|w| w.args.first() == Some(&label)
                        && w.args.get(1) == Some(&remote::Value::Int(index)))
            );
            drop(client);
            worker.join().unwrap();
        }
        Ok(())
    }
    #[test]
    fn compressed_formats_and_menu_actions() -> Result<()> {
        for pcm in [Pcm::I8, Pcm::I16, Pcm::F32] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let addr = listener.local_addr()?;
            let worker = thread::spawn(move || {
                let _ = session(listener.accept().unwrap().0, &SourceConfig::default());
            });
            let cfg = SourceConfig {
                remote_setup: true,
                remote_format: pcm,
                compression: true,
                ..Default::default()
            };
            let mut c = Client::open(crate::source::connect(&addr.to_string())?, &cfg)?;
            let menu = c.menu().unwrap();
            assert_eq!(menu.len(), 4);
            c.action(remote::Action(
                remote::RATE_LABEL.into(),
                remote::Value::Int(5),
            ))?;
            assert_eq!(c.rate(), 2048000);
            c.action(remote::Action(
                remote::RATE_LABEL.into(),
                remote::Value::Int(0),
            ))?;
            assert_eq!(c.rate(), 1024000);
            c.action(remote::Action("Swap I/Q".into(), remote::Value::Bool(true)))?;
            assert_eq!(c.menu().unwrap()[1].args[1], remote::Value::Bool(true));
            c.begin(cfg.center)?;
            let mut got = vec![C::ZERO; 10000];
            let n = c.read(&mut got)?;
            assert!(n > 0);
            let mut expected = vec![C::ZERO; n];
            SourceConfig::default().open()?.read(&mut expected)?;
            let tol = match pcm {
                Pcm::I8 => 0.02,
                Pcm::I16 => 0.0001,
                Pcm::F32 => 1e-7,
            };
            assert!(
                got.iter()
                    .zip(expected)
                    .all(|(x, y)| (*x - C::new(y.im, y.re)).norm() < tol)
            );
            assert_eq!(c.fmt.width(), [2, 4, 8][pcm as usize]);
            c.action(remote::Action(
                "DC removal".into(),
                remote::Value::Bool(true),
            ))?;
            for _ in 0..100 {
                c.read(&mut got)?;
                if c.menu
                    .as_ref()
                    .is_some_and(|m| m[2].args[1] == remote::Value::Bool(true))
                {
                    break;
                }
            }
            assert_eq!(c.menu().unwrap()[2].args[1], remote::Value::Bool(true));
            for (format, compression, width) in [(Pcm::F32, false, 8), (Pcm::I8, true, 2)] {
                c.transport(format, compression)?;
                for _ in 0..100 {
                    assert!(c.read(&mut got)? > 0);
                    if c.fmt.width() == width {
                        break;
                    }
                }
                assert_eq!(c.fmt.width(), width);
            }
            c.since = Instant::now() - Duration::from_secs(1);
            for _ in 0..5 {
                c.read(&mut got)?;
            }
            assert!(c.throughput() > 0.);

            drop(c);
            worker.join().unwrap();
        }
        Ok(())
    }
    #[test]
    fn length_bound() {
        assert!(receive(&mut &[255; 8][..], &mut vec![], 65536).is_err());
    }
}
