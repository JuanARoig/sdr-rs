//! Raw TCP outputs. The DSP thread never waits on a slow socket.
use crate::dsp::Frame;
use anyhow::{Context, Result};
use rustfft::num_complex::Complex32 as C;
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    sync::mpsc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum Sample {
    I8,
    #[default]
    I16,
    I32,
    F32,
}
impl Sample {
    pub(crate) fn encode(self, x: f32, out: &mut Vec<u8>) {
        match self {
            Self::I8 => out.push((x.clamp(-1., 1.) as f64 * 127.).round() as i8 as u8),
            Self::I16 => out.extend_from_slice(
                &((x.clamp(-1., 1.) as f64 * 32767.).round() as i16).to_le_bytes(),
            ),
            Self::I32 => out.extend_from_slice(
                &((x.clamp(-1., 1.) as f64 * i32::MAX as f64).round() as i32).to_le_bytes(),
            ),
            Self::F32 => out.extend_from_slice(&x.to_le_bytes()),
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub address: String,
    pub connect: bool,
    pub mono: bool,
    pub sample: Sample,
}
const TCP_QUEUE: usize = 8;
pub struct Sink {
    connected: Arc<AtomicBool>,
    chunk: Arc<AtomicUsize>,
    pub(crate) port: Option<u16>,
    sample: Sample,
    mono: bool,
    tx: Option<mpsc::SyncSender<Vec<u8>>>,
    worker: Option<thread::JoinHandle<()>>,
    losing: bool,
}
fn prepare(socket: TcpStream) -> std::io::Result<TcpStream> {
    socket.set_nonblocking(false)?;
    socket.set_write_timeout(Some(Duration::from_millis(250)))?;
    socket.set_nodelay(true)?;
    Ok(socket)
}
impl Sink {
    pub fn open(cfg: &Config) -> Result<Option<Self>> {
        if cfg.address.is_empty() {
            return Ok(None);
        }
        let (listener, mut client) = if cfg.connect {
            (None, Some(prepare(crate::source::connect(&cfg.address)?)?))
        } else {
            let listener = TcpListener::bind(&cfg.address).context("Binding TCP output")?;
            listener.set_nonblocking(true)?;
            (Some(listener), None)
        };
        let port = listener
            .as_ref()
            .map(|l| l.local_addr())
            .transpose()?
            .map(|a| a.port());
        let addr = cfg.address.clone();
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(TCP_QUEUE);
        let connected = Arc::new(AtomicBool::new(client.is_some()));
        let chunk = Arc::new(AtomicUsize::new(0));
        let state = connected.clone();
        let limit = chunk.clone();
        let worker = thread::spawn(move || {
            let mut retry = std::time::Instant::now();
            for mut data in &rx {
                if client.is_none() {
                    if let Some(listener) = &listener {
                        // A local connect can return before accept reports a peer.
                        // Hold the newest block briefly while the handshake finishes.
                        // This waits only in the output worker, never in the DSP thread.
                        let mut since = std::time::Instant::now();
                        loop {
                            match listener.accept() {
                                Ok((socket, _)) => {
                                    client = prepare(socket).ok();
                                    break;
                                }
                                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                                Err(e)
                                    if matches!(
                                        e.kind(),
                                        std::io::ErrorKind::Interrupted
                                            | std::io::ErrorKind::ConnectionAborted
                                    ) =>
                                {
                                    continue;
                                }
                                Err(_) => return,
                            }
                            match rx.recv_timeout(Duration::from_millis(2)) {
                                Ok(latest) => {
                                    data = latest;
                                    since = std::time::Instant::now();
                                }
                                Err(mpsc::RecvTimeoutError::Timeout)
                                    if since.elapsed() < Duration::from_millis(50) => {}
                                Err(_) => break,
                            }
                        }
                    } else if std::time::Instant::now() >= retry {
                        client = crate::source::connect(&addr)
                            .ok()
                            .and_then(|s| prepare(s).ok());
                        retry = std::time::Instant::now() + Duration::from_secs(2);
                    }
                }
                let size = match limit.load(Ordering::Relaxed) {
                    0 => data.len(),
                    n => n,
                };
                if let Some(socket) = &mut client
                    && data
                        .chunks(size)
                        .any(|block| socket.write_all(block).is_err())
                {
                    // Never resume a partial frame on a different connection.
                    client = None;
                }
                state.store(client.is_some(), Ordering::Relaxed);
            }
        });
        Ok(Some(Self {
            port,
            connected,
            chunk,
            sample: cfg.sample,
            mono: cfg.mono,
            tx: Some(tx),
            worker: Some(worker),
            losing: false,
        }))
    }
    /// A true return marks the beginning of a new overrun.
    fn send(&mut self, frames: impl Iterator<Item = Frame>, mono: bool) -> bool {
        let mut bytes = Vec::with_capacity(frames.size_hint().0 * 8);
        for [l, r] in frames {
            if mono {
                self.sample.encode((l + r) * 0.5, &mut bytes);
            } else {
                self.sample.encode(l, &mut bytes);
                self.sample.encode(r, &mut bytes);
            }
        }
        if bytes.is_empty() {
            return false;
        }
        let full = self.tx.as_ref().unwrap().try_send(bytes).is_err();
        let start = full && !self.losing;
        self.losing = full;
        start
    }
    pub fn audio(&mut self, a: &[Frame]) -> bool {
        self.send(a.iter().copied(), self.mono)
    }
    pub fn iq(&mut self, iq: &[C]) -> bool {
        self.send(iq.iter().map(|x| [x.re, x.im]), false)
    }
}
impl Drop for Sink {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    #[test]
    fn client_mono_and_complex_formats() -> Result<()> {
        for (sample, width) in [
            (Sample::I8, 1),
            (Sample::I16, 2),
            (Sample::I32, 4),
            (Sample::F32, 4),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let mut sink = Sink::open(&Config {
                address: listener.local_addr()?.to_string(),
                connect: true,
                mono: true,
                sample,
            })?
            .unwrap();
            let mut socket = listener.accept()?.0;
            socket.set_read_timeout(Some(Duration::from_secs(3)))?;
            assert!(!sink.audio(&[[1., -1.]]));
            assert!(!sink.iq(&[C::new(1., -1.)]));
            drop(sink);
            let mut data = vec![];
            socket.read_to_end(&mut data)?;
            assert_eq!(data.len(), width * 3);
            assert_eq!(data[..width], vec![0; width]);
            if sample == Sample::I16 {
                assert_eq!(data, [0, 0, 255, 127, 1, 128]);
            }
        }
        Ok(())
    }
    #[test]
    fn listen_and_stream() -> Result<()> {
        let addr = TcpListener::bind("127.0.0.1:0")?.local_addr()?;
        let mut sink = Sink::open(&Config {
            address: addr.to_string(),
            ..Default::default()
        })?
        .unwrap();
        let mut peer = TcpStream::connect(addr)?;
        peer.set_read_timeout(Some(Duration::from_secs(3)))?;
        // Scaling in f32 would round this exact f32 sample up to
        // 7415.5, yielding 7416 instead of the WAV encoder's 7415.
        sink.audio(&[[0.22631, 1.]]);
        let mut bytes = [0; 4];
        peer.read_exact(&mut bytes)?;
        assert_eq!(bytes, [0xf7, 0x1c, 255, 127]);
        Ok(())
    }
}

// Per-channel outputs keep separate resampling clocks and transport queues.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Route {
    /// Byte limit per UDP datagram or TCP write. Zero inherits the default.
    pub packet: usize,
    pub paused: bool,
    pub vfo: usize,
    pub iq: bool,
    pub udp: bool,
    pub rate: u32,
    #[serde(flatten)]
    pub output: Config,
}
impl Default for Route {
    fn default() -> Self {
        Self {
            packet: 0,
            paused: false,
            vfo: 1,
            iq: false,
            udp: true,
            rate: 48000,
            output: Config::default(),
        }
    }
}
impl Route {
    pub fn validate(&self, count: usize) -> Result<()> {
        anyhow::ensure!(
            self.packet == 0 || (8..=65507).contains(&self.packet),
            "Packet size must be 8 to 65507 bytes"
        );
        anyhow::ensure!(
            (1..=count).contains(&self.vfo) || (self.vfo == 0 && self.iq),
            "Stream VFO {} unavailable",
            self.vfo
        );
        anyhow::ensure!(!self.iq || !self.output.mono, "I/Q needs both components");
        if self.iq {
            if self.vfo != 0 {
                crate::source::validate_rate(self.rate)?;
            }
        } else {
            anyhow::ensure!(
                (8000..=192000).contains(&self.rate),
                "Audio stream needs 8 to 192 kHz"
            );
        }
        Ok(())
    }
}

enum Conversion {
    Baseband,
    Audio(crate::dsp::AudioRate),
    Iq {
        tap: crate::dsp::Tap,
        buffer: Vec<C>,
    },
}
impl Conversion {
    fn new(route: &Route, rate: u32, offset: i32) -> Result<Self> {
        if route.vfo == 0 {
            return Ok(Self::Baseband);
        }
        if route.iq {
            Ok(Self::Iq {
                tap: crate::dsp::Tap::new(rate, route.rate, offset)?,
                buffer: Vec::new(),
            })
        } else {
            Ok(Self::Audio(crate::dsp::AudioRate::new(route.rate)?))
        }
    }
}
pub(crate) struct ChannelOutput {
    pub index: usize,
    route: Route,
    udp: Option<crate::sink::UdpSink>,
    tcp: Option<Sink>,
    conv: Conversion,
}
impl ChannelOutput {
    pub fn open(route: &Route, rate: u32, channels: &[crate::dsp::Vfo]) -> Result<Self> {
        route.validate(channels.len())?;
        // The first channel iteration sends full-band samples once per block.
        let index = route.vfo.saturating_sub(1);
        anyhow::ensure!(index < channels.len(), "Stream needs a receiver");
        let conv = Conversion::new(route, rate, channels[index].offset)?;
        let (udp, tcp) = if route.udp {
            (crate::sink::UdpSink::open(&route.output.address)?, None)
        } else {
            (None, Sink::open(&route.output)?)
        };
        anyhow::ensure!(udp.is_some() || tcp.is_some(), "Stream needs an address");
        if let Some(s) = &tcp {
            s.chunk.store(route.packet, Ordering::Relaxed);
        }
        Ok(Self {
            index,
            route: route.clone(),
            udp,
            tcp,
            conv,
        })
    }
    pub fn tune(&mut self, rate: u32, channels: &[crate::dsp::Vfo]) -> Result<()> {
        let ch = channels.get(self.index).context("Stream channel removed")?;
        if let Conversion::Iq { tap, .. } = &mut self.conv
            && tap.offset != ch.offset
        {
            *tap = crate::dsp::Tap::new(rate, self.route.rate, ch.offset)?;
        }
        Ok(())
    }
    pub fn send(&mut self, iq: &[C], audio: &[Frame], packet: usize) -> Result<bool> {
        let packet = if self.route.packet == 0 {
            packet
        } else {
            self.route.packet
        };
        let cfg = &self.route.output;
        Ok(match &mut self.conv {
            Conversion::Baseband => {
                if let Some(s) = &self.udp {
                    s.baseband(iq, cfg.sample, packet)?;
                }
                !iq.is_empty() && self.tcp.as_mut().is_some_and(|s| s.iq(iq))
            }
            Conversion::Audio(convert) => {
                let frames = convert.convert(audio);
                if let Some(s) = &self.udp {
                    s.send(frames.iter().copied(), cfg.sample, cfg.mono, packet)?;
                }
                !frames.is_empty() && self.tcp.as_mut().is_some_and(|s| s.audio(frames))
            }
            Conversion::Iq { tap, buffer } => {
                tap.process(iq, buffer);
                if let Some(s) = &self.udp {
                    s.send(
                        buffer.iter().map(|z| [z.re, z.im]),
                        cfg.sample,
                        false,
                        packet,
                    )?;
                }
                !buffer.is_empty() && self.tcp.as_mut().is_some_and(|s| s.iq(buffer))
            }
        })
    }
}

// Build replacements away from the DSP thread. The old output remains active
// until the new transport is ready and its VFO still fits the current capture.
#[derive(Default)]
pub(crate) struct Streams {
    pub active: std::collections::BTreeMap<usize, ChannelOutput>,
    pending: std::collections::BTreeMap<usize, thread::JoinHandle<Result<ChannelOutput>>>,
}
impl Streams {
    pub fn statuses(&self) -> std::collections::BTreeMap<usize, &'static str> {
        let mut result: std::collections::BTreeMap<_, _> = self
            .active
            .iter()
            .map(|(&id, ch)| {
                let label = match &ch.tcp {
                    None => "Sending",
                    Some(s) if s.worker.as_ref().is_some_and(|w| w.is_finished()) => "Closed",
                    Some(s) if s.connected.load(Ordering::Relaxed) => "Connected",
                    Some(s) if s.port.is_some() => "Listening",
                    _ => "Reconnecting",
                };
                (id, label)
            })
            .collect();
        for id in self.pending.keys() {
            result.insert(*id, "Opening");
        }
        result
    }

    pub fn start(routes: &[Route], rate: u32, channels: &[crate::dsp::Vfo]) -> Result<Self> {
        let mut streams = Self::default();
        for (id, r) in routes.iter().enumerate() {
            if !r.paused && !r.output.address.trim().is_empty() {
                streams
                    .active
                    .insert(id, ChannelOutput::open(r, rate, channels)?);
            }
        }
        Ok(streams)
    }
    pub fn current(&self, id: usize) -> Option<Route> {
        self.active.get(&id).map(|ch| ch.route.clone())
    }
    pub fn stop(&mut self, id: usize) {
        self.pending.remove(&id);
        if let Some(old) = self.active.remove(&id) {
            old.retire();
        }
    }
    /// True means the change took effect immediately.
    pub fn change(
        &mut self,
        id: usize,
        route: Route,
        rate: u32,
        channels: &[crate::dsp::Vfo],
    ) -> Result<bool> {
        route.validate(channels.len())?;
        anyhow::ensure!(!self.pending.contains_key(&id), "Stream is opening");
        if let Some(old) = self.active.get_mut(&id)
            && old.route.udp == route.udp
            && old.route.output.address == route.output.address
            && (route.udp || route.output.connect == old.route.output.connect)
        {
            // Reuse the socket for a format/rate change, including TCP listeners.
            // The first channel iteration sends full-band samples once per block.
            let index = route.vfo.saturating_sub(1);
            anyhow::ensure!(index < channels.len(), "Stream needs a receiver");
            let conv = Conversion::new(&route, rate, channels[index].offset)?;
            if let Some(tcp) = &mut old.tcp {
                tcp.sample = route.output.sample;
                tcp.mono = route.output.mono;
                tcp.chunk.store(route.packet, Ordering::Relaxed);
            }
            old.index = index;
            old.conv = conv;
            old.route = route;
            return Ok(true);
        }
        let vfos = channels.to_vec();
        self.pending.insert(
            id,
            thread::Builder::new().spawn(move || ChannelOutput::open(&route, rate, &vfos))?,
        );
        Ok(false)
    }
    pub fn poll(&mut self, rate: u32, channels: &[crate::dsp::Vfo]) -> Option<(usize, Result<()>)> {
        let id = self
            .pending
            .iter()
            .find_map(|(&id, t)| t.is_finished().then_some(id))?;
        let task = self.pending.remove(&id)?;
        let result = task
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Stream worker failed")))
            .and_then(|mut out| {
                out.tune(rate, channels)?;
                if let Some(old) = self.active.insert(id, out) {
                    old.retire();
                }
                Ok(())
            });
        Some((id, result))
    }
}
impl ChannelOutput {
    fn retire(mut self) {
        // Do not wait for pending writes to a slow peer on the receiver thread.
        if let Some(tcp) = self.tcp.as_mut() {
            tcp.worker.take();
        }
    }
}

#[test]
fn custom_packet_limits_and_stream_states() -> Result<()> {
    use std::net::UdpSocket;
    let vfos = [crate::dsp::Vfo::default()];
    let receiver = UdpSocket::bind("127.0.0.1:0")?;
    receiver.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut r = Route {
        packet: 17,
        iq: true,
        vfo: 0,
        ..Default::default()
    };
    r.output.address = receiver.local_addr()?.to_string();
    let mut outputs = Streams::start(&[r.clone()], 1024000, &vfos)?;
    assert_eq!(outputs.statuses()[&0], "Sending");
    outputs
        .active
        .get_mut(&0)
        .unwrap()
        .send(&[C::ZERO; 9], &[], 1280)?;
    let mut buf = [0; 64];
    for n in [16, 16, 4] {
        assert_eq!(receiver.recv(&mut buf)?, n);
    }
    r.packet = 7;
    assert!(r.validate(1).is_err());
    r.packet = 65508;
    assert!(r.validate(1).is_err());
    r.packet = 0;
    r.udp = false;
    r.output.address = "127.0.0.1:0".into();
    let mut tcp = Streams::start(&[r], 1024000, &vfos)?;
    assert_eq!(tcp.statuses()[&0], "Listening");
    let port = tcp.active[&0].tcp.as_ref().unwrap().port.unwrap();
    let _client = TcpStream::connect(("127.0.0.1", port))?;
    for _ in 0..100 {
        tcp.active
            .get_mut(&0)
            .unwrap()
            .send(&[C::ZERO; 4], &[], 1280)?;
        if tcp.statuses()[&0] == "Connected" {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(tcp.statuses()[&0], "Connected");
    tcp.stop(0);
    assert!(tcp.statuses().is_empty());
    Ok(())
}

/// The four primary destinations are applied together at a sample block boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct Primary {
    pub udp_audio: String,
    pub udp_iq: String,
    pub tcp_audio: Config,
    pub tcp_iq: Config,
    pub udp_packet: usize,
    pub udp_audio_format: Sample,
    pub udp_iq_format: Sample,
    pub udp_mono: bool,
    pub network_rate: u32,
}
impl Primary {
    pub fn from_settings(s: &crate::engine::Settings) -> Self {
        let x = &s.extra;
        Self {
            udp_audio: s.udp_audio.clone(),
            udp_iq: s.udp_iq.clone(),
            tcp_audio: s.tcp_audio.clone(),
            tcp_iq: s.tcp_iq.clone(),
            udp_packet: x.udp_packet,
            udp_audio_format: x.udp_audio_format,
            udp_iq_format: x.udp_iq_format,
            udp_mono: x.udp_mono,
            network_rate: x.network_rate,
        }
    }
    pub fn save(&self, s: &mut crate::engine::Settings) {
        let x = &mut s.extra;
        s.udp_audio.clone_from(&self.udp_audio);
        s.udp_iq.clone_from(&self.udp_iq);
        s.tcp_audio.clone_from(&self.tcp_audio);
        s.tcp_iq.clone_from(&self.tcp_iq);
        x.udp_packet = self.udp_packet;
        x.udp_audio_format = self.udp_audio_format;
        x.udp_iq_format = self.udp_iq_format;
        x.udp_mono = self.udp_mono;
        x.network_rate = self.network_rate;
    }
    pub(crate) fn prepare(self, old: Option<&Self>) -> Result<Outputs> {
        anyhow::ensure!(
            (8..=65507).contains(&self.udp_packet),
            "Invalid UDP packet size"
        );
        let rate = crate::dsp::AudioRate::new(self.network_rate)?;
        let open = |new: &Config, prior: Option<&Config>| {
            if prior.is_some_and(|c| c.address == new.address && c.connect == new.connect) {
                Ok(None)
            } else {
                Sink::open(new)
            }
        };
        Ok(Outputs {
            audio: open(&self.tcp_audio, old.map(|o| &o.tcp_audio))?,
            iq: open(&self.tcp_iq, old.map(|o| &o.tcp_iq))?,
            udp_audio: crate::sink::UdpSink::open(&self.udp_audio)?,
            udp_iq: crate::sink::UdpSink::open(&self.udp_iq)?,
            rate,
            cfg: self,
        })
    }
}
pub(crate) struct Outputs {
    pub cfg: Primary,
    pub audio: Option<Sink>,
    pub iq: Option<Sink>,
    pub udp_audio: Option<crate::sink::UdpSink>,
    pub udp_iq: Option<crate::sink::UdpSink>,
    pub rate: crate::dsp::AudioRate,
}
impl Outputs {
    pub fn replace(&mut self, mut next: Self) {
        for (old, new, cfg) in [
            (&mut self.audio, &mut next.audio, &next.cfg.tcp_audio),
            (&mut self.iq, &mut next.iq, &next.cfg.tcp_iq),
        ] {
            if new.is_none() && !cfg.address.is_empty() {
                *new = old.take();
                if let Some(s) = new {
                    s.sample = cfg.sample;
                    s.mono = cfg.mono;
                }
            }
            if let Some(s) = old {
                s.worker.take();
            }
        }
        if self.cfg.network_rate == next.cfg.network_rate {
            std::mem::swap(&mut self.rate, &mut next.rate);
        }
        *self = next;
    }
}

#[test]
fn primary_route_swap_keeps_old_listener_on_failure() -> Result<()> {
    let mut config = Primary::from_settings(&crate::engine::Settings::default());
    config.tcp_audio.address = "127.0.0.1:0".into();
    let mut active = config.clone().prepare(None)?;
    let port = active.audio.as_ref().unwrap().port.unwrap();
    let busy = TcpListener::bind("127.0.0.1:0")?;
    config.tcp_iq.address = busy.local_addr()?.to_string();
    assert!(config.clone().prepare(Some(&active.cfg)).is_err());
    let _client = TcpStream::connect(("127.0.0.1", port))?;
    config.tcp_iq.address.clear();
    config.tcp_audio.mono = true;
    let rx = std::net::UdpSocket::bind("127.0.0.1:0")?;
    rx.set_read_timeout(Some(Duration::from_secs(2)))?;
    config.udp_iq = rx.local_addr()?.to_string();
    active.replace(config.clone().prepare(Some(&active.cfg))?);
    assert_eq!(active.audio.as_ref().unwrap().port, Some(port));
    assert!(active.audio.as_ref().unwrap().mono);
    active
        .udp_iq
        .as_ref()
        .unwrap()
        .baseband(&[C::new(1., 0.)], Sample::I16, 1280)?;
    let mut packet = [0; 8];
    assert_eq!(rx.recv(&mut packet)?, 4);
    config.tcp_audio.address.clear();
    active.replace(config.prepare(Some(&active.cfg))?);
    assert!(active.audio.is_none());
    Ok(())
}
