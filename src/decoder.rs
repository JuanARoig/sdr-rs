//! Optional channel decoders. Each receiver owns its symbol clocks and output.
use crate::{
    dsp::{Frame, Tap, Vfo},
    engine::Tuning,
    options::Options,
};
use anyhow::{Context, Result, ensure};
use m17core::{
    modem::{Demodulator, SoftDemodulator},
    protocol as m17,
};
use rustfft::num_complex::Complex32 as C;
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, f32::consts::TAU, fs::File, io::Write};

const PLOT_POINTS: usize = 384;
mod dab;
pub(crate) mod digital;
pub(crate) mod fec;
mod packets;
mod program;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum Kind {
    Adsb,
    Uat,
    Acars,
    MartinM1,
    MartinM2,
    Ais,
    AisDual,
    Aprs,
    Sstv,
    Same,
    Vor,
    Falcon9,
    KgStv,
    Ryfi,
    Dab,
    Hrpt,
    Off,
    Atv,
    Meteor,
    Pocsag,
    M17,
}
pub struct Update {
    #[cfg_attr(not(any(feature = "gui", target_os = "ios", test)), allow(dead_code))]
    pub(crate) traffic: Option<Box<crate::signals::Batch>>,
    pub instance: usize,
    pub message: String,
    pub image: Option<([usize; 2], Vec<u8>)>,
}
fn decoded_message(s: String) -> Update {
    Update {
        traffic: None,
        instance: 0,
        message: s,
        image: None,
    }
}

pub enum LiveControl {
    ClearHistory,
    Meteor(Option<std::path::PathBuf>),
    Fast(bool),
}
pub struct Live {
    pub id: usize,
    pub state: Monitor,
}
pub enum Monitor {
    Plot {
        kind: Kind,
        points: Vec<C>,
    },
    Symbols {
        values: Vec<f32>,
        speech: bool,
        signal: String,
        count: u64,
        missed: u64,
        history: Vec<String>,
    },
    Meteor {
        active: bool,
        bytes: u64,
    },
    Atv {
        horizontal: bool,
        vertical: bool,
        fast: bool,
    },
}
enum Receiver {
    Signals(Box<crate::signals::Signals>),
    Digital(Box<digital::Digital>),
    Tv(Video),
    Satellite(Meteor),
    Pager(Pager),
    Speech(Box<Speech>),
}
// The receiver never waits for a slow player. A closed pipe only disables
// preview, leaving recording and telemetry active.
struct VideoPlayer {
    tx: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
    child: std::process::Child,
}
impl VideoPlayer {
    fn start() -> Result<Self> {
        use std::process::{Command, Stdio};
        ensure!(
            !cfg!(target_os = "android"),
            "Live preview needs desktop ffplay"
        );
        let child = Command::new("ffplay")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-framedrop",
                "-an",
                "-autoexit",
                "-window_title",
                "Falcon 9",
                "-f",
                "mpegts",
                "-protocol_whitelist",
                "pipe",
                "-i",
                "pipe:0",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .context("Install ffplay for live preview")?;
        Self::attach(child)
    }
    fn attach(mut child: std::process::Child) -> Result<Self> {
        let mut input = child.stdin.take().context("Missing video pipe")?;
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(128);
        let player = Self {
            tx: Some(tx),
            child,
        };
        std::thread::Builder::new()
            .name("falcon-video".into())
            .spawn(move || {
                for data in rx {
                    if input.write_all(&data).is_err() {
                        break;
                    }
                }
            })?;
        Ok(player)
    }
}
impl Drop for VideoPlayer {
    fn drop(&mut self) {
        // Let the writer drain its queue and close stdin before stopping
        // the player. Bound shutdown if the player stops reading.
        drop(self.tx.take());
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
        while std::time::Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(5)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
#[cfg(all(unix, not(target_os = "android")))]
#[test]
fn video_closes_after_last_packet() -> Result<()> {
    use std::{
        io::Read,
        process::{Command, Stdio},
    };
    let mut child = Command::new("cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdout = child.stdout.take().unwrap();
    let player = VideoPlayer::attach(child)?;
    let packet = vec![0x47; 5 * 188];
    player.tx.as_ref().unwrap().try_send(packet.clone())?;
    drop(player);
    let mut received = Vec::new();
    stdout.read_to_end(&mut received)?;
    assert_eq!(received, packet);
    Ok(())
}
#[derive(Default)]
struct FalconOutput {
    packets: u64,
    player: Option<VideoPlayer>,
    log: Option<File>,
    lines: VecDeque<String>,
    skipped: u64,
    closed: bool,
}
impl FalconOutput {
    fn ingest(
        &mut self,
        p: &mut packets::Packets,
        update: &mut Option<Update>,
    ) -> std::io::Result<()> {
        use std::sync::mpsc::TrySendError::*;
        for video in p.video.drain(..) {
            self.packets = self.packets.saturating_add(1);
            if let Some(tx) = self.player.as_ref().and_then(|player| player.tx.as_ref()) {
                match tx.try_send(video) {
                    Ok(()) => {}
                    Err(Full(_)) => self.skipped += 1,
                    Err(Disconnected(_)) => {
                        self.player = None;
                        self.closed = true;
                    }
                }
            }
        }
        for msg in p.gps.drain(..) {
            if let Some(f) = &mut self.log {
                writeln!(f, "{msg}")?;
            }
            if self.lines.len() == 128 {
                self.lines.pop_front();
            }
            self.lines.push_back(msg);
        }
        if let Some(status) = update {
            if self.closed {
                status.message.push_str(" (player closed)");
            }
            if self.skipped != 0 {
                status
                    .message
                    .push_str(&format!(" ({} preview packets skipped)", self.skipped));
            }
            for msg in self.lines.iter().skip(self.lines.len().saturating_sub(8)) {
                status.message.push_str("\nGPS  ");
                status.message.push_str(msg);
            }
        }
        Ok(())
    }
}
pub(crate) struct Decoder {
    program: Option<program::Program>,
    falcon: FalconOutput,
    written: u64,
    fast_lock: bool,
    pub index: usize,
    tap: Tap,
    buffer: Vec<C>,
    prev: C,
    receiver: Receiver,
    file: Option<File>,
    opt: Options,
    input: u32,
    center: u64,
}
pub(crate) fn ais_shift(hz: u64) -> Option<i32> {
    match hz {
        161_975_000 => Some(50_000),
        162_025_000 => Some(-50_000),
        _ => None,
    }
}
impl Decoder {
    pub(crate) fn doppler(&mut self, delta: i32) {
        self.tap.doppler(delta, self.input);
    }
    pub fn new(opt: &Options, input: u32, t: &Tuning) -> Result<Option<Self>> {
        if opt.decoder_disabled || opt.decoder == Kind::Off {
            return Ok(None);
        }
        let index = opt
            .decoder_vfo
            .checked_sub(1)
            .context("Decoder VFO starts at 1")?;
        let offset = t.vfos.get(index).context("Missing decoder VFO")?.offset;
        let (tap, receiver) = Self::setup(opt, input, offset, t.center)?;
        ensure!(
            opt.decoder != Kind::M17 || opt.decoder_out.is_empty(),
            "Use audio recording for M17"
        );
        let mut falcon = FalconOutput::default();
        if opt.decoder == Kind::Falcon9 {
            if opt.falcon_live {
                falcon.player = Some(VideoPlayer::start()?);
            }
            if !opt.falcon_log.is_empty() {
                ensure!(
                    opt.falcon_log != opt.decoder_out,
                    "Use separate GPS and video files"
                );
                falcon.log =
                    Some(File::create_new(&opt.falcon_log).context("Choose a new GPS log")?);
            }
        }
        let file = (!opt.decoder_out.is_empty())
            .then(|| File::create_new(&opt.decoder_out))
            .transpose()
            .context("Create a new decoder file")?;
        Ok(Some(Self {
            program: program::Program::start(opt)?,
            falcon,
            written: 0,
            fast_lock: false,
            index,
            tap,
            receiver,
            prev: C::ZERO,
            file,
            buffer: vec![],
            opt: opt.clone(),
            input,
            center: t.center,
        }))
    }
    fn setup(opt: &Options, input: u32, off: i32, center: u64) -> Result<(Tap, Receiver)> {
        let (rate, rx) = match opt.decoder {
            Kind::Vor | Kind::Dab | Kind::Hrpt | Kind::Falcon9 | Kind::Ryfi | Kind::KgStv => {
                let (rate, d) = digital::Digital::new(opt.decoder);
                (rate, Receiver::Digital(Box::new(d)))
            }
            kind @ (Kind::Adsb
            | Kind::Uat
            | Kind::Acars
            | Kind::MartinM1
            | Kind::MartinM2
            | Kind::Ais
            | Kind::AisDual
            | Kind::Aprs
            | Kind::Same
            | Kind::Sstv) => {
                if kind == Kind::Adsb {
                    ensure!(
                        input >= 2000000 && off.unsigned_abs() <= (input - 2000000) / 2,
                        "ADS-B requires at least 2 MS/s centered on 1090 MHz"
                    );
                }
                let rate = if kind == Kind::Uat {
                    ensure!(
                        input >= 2_083_334 && off.unsigned_abs() <= (input - 2_083_334) / 2,
                        "Center the 978 MHz UAT channel and use at least 2083334 samples/s"
                    );
                    2_083_334
                } else if kind == Kind::Adsb {
                    if input >= 2_400_000 && off.unsigned_abs() <= (input - 2_400_000) / 2 {
                        2_400_000
                    } else {
                        2_000_000
                    }
                } else {
                    48_000
                };
                let mut signals = crate::signals::Signals::new(kind, rate);
                if kind == Kind::AisDual {
                    let hz = center.saturating_add_signed(off.into());
                    let shift = ais_shift(hz).context("Tune dual AIS to 161.975 or 162.025 MHz")?;
                    let other = off.checked_add(shift).context("Invalid AIS offset")?;
                    ensure!(
                        off.unsigned_abs().max(other.unsigned_abs()) + 12_500 <= input / 2,
                        "Both AIS channels must fit in the capture"
                    );
                    signals.dual(Tap::channel(input, rate, other, Some(10000))?, shift < 0);
                }
                (rate, Receiver::Signals(Box::new(signals)))
            }
            Kind::Off => unreachable!(),
            Kind::M17 => (48000, Receiver::Speech(Box::new(Speech::new()))),
            Kind::Pocsag => {
                ensure!(
                    matches!(opt.pager_baud, 512 | 1200 | 2400),
                    "POCSAG rates are 512, 1200 or 2400"
                );
                (
                    48000,
                    Receiver::Pager(Pager {
                        baud: opt.pager_baud,
                        ..Default::default()
                    }),
                )
            }
            Kind::Meteor => {
                ensure!(
                    matches!(opt.meteor_baud, 72000 | 80000),
                    "Meteor uses 72000 or 80000 symbols/s"
                );
                (
                    4 * opt.meteor_baud,
                    Receiver::Satellite(Meteor {
                        oqpsk: opt.oqpsk,
                        broken: opt.meteor_broken,
                        turns: opt.meteor_turns % 4,
                        conjugate: opt.meteor_conjugate,
                        coarse: TAU * opt.meteor_offset as f32 / (4 * opt.meteor_baud) as f32,
                        ..Default::default()
                    }),
                )
            }
            Kind::Atv => {
                let rate = input
                    .saturating_sub(off.unsigned_abs().saturating_mul(2))
                    .min(12_000_000);
                ensure!(
                    rate >= 1_000_000,
                    "ATV requires at least 1 MS/s around the video carrier"
                );
                ensure!(
                    (0.01..=0.8).contains(&opt.atv_level)
                        && (0.0..=0.2).contains(&opt.atv_horizontal)
                        && opt.atv_vertical <= 64,
                    "Invalid ATV sync settings"
                );
                let mut tv = Video::new(rate, opt.ntsc);
                tv.threshold = opt.atv_level;
                tv.left = opt.atv_horizontal;
                tv.extra = opt.atv_vertical;
                tv.invert = opt.atv_invert;
                if opt.atv_interlace {
                    tv.size[0] = ATV_WIDTH;
                    tv.size[1] *= 2;
                }
                (rate, Receiver::Tv(tv))
            }
        };
        // Reject adjacent carriers before the nonlinear FM discriminator.
        // Reuse the resampler, including for already channelized 48 kHz input.
        let cutoff = match opt.decoder {
            Kind::Ais | Kind::AisDual => Some(10000),
            Kind::Aprs => Some(7500),
            Kind::Acars => Some(5500),
            _ => None,
        };
        if opt.decoder == Kind::Meteor {
            return Ok((Tap::meteor(input, opt.meteor_baud, off)?, rx));
        }
        Ok((Tap::channel(input, rate, off, cutoff)?, rx))
    }
    // When the audio channel is bypassed, meter the actual decoder passband.
    pub(crate) fn signal_level(&self) -> Option<f32> {
        if self.buffer.is_empty() {
            return None;
        }
        let mut sums = [0f32; 8];
        for block in self.buffer.chunks(8) {
            for (sum, x) in sums.iter_mut().zip(block) {
                *sum += x.norm_sqr();
            }
        }
        let mean = sums.iter().sum::<f32>() / self.buffer.len() as f32;
        Some(10. * mean.max(1e-15).log10())
    }
    pub(crate) fn aircraft(&self) -> bool {
        matches!(self.opt.decoder, Kind::Adsb | Kind::Uat)
    }
    pub(crate) fn air_metrics(&self) -> Option<crate::mobile::AirWindow> {
        match &self.receiver {
            Receiver::Signals(s) => s.air_metrics(),
            _ => None,
        }
    }
    pub fn status(&self, id: usize) -> Option<Live> {
        let state = match &self.receiver {
            Receiver::Speech(s) => Monitor::Symbols {
                values: s.trace(),
                speech: true,
                signal: s.signal.clone(),
                count: s.frames,
                missed: s.missed,
                history: vec![],
            },
            Receiver::Digital(d) => {
                if let Some((kind, points)) = d.plot() {
                    Monitor::Plot { kind, points }
                } else {
                    Monitor::Symbols {
                        signal: String::new(),
                        values: d.trace()?,
                        speech: false,
                        count: self.falcon.packets,
                        missed: self.falcon.skipped,
                        history: self.falcon.lines.iter().cloned().collect(),
                    }
                }
            }
            Receiver::Satellite(_) => Monitor::Meteor {
                active: self.file.is_some(),
                bytes: self.written,
            },
            Receiver::Tv(v) => Monitor::Atv {
                horizontal: v.h_streak >= if v.fast { 2 } else { 6 } && v.since_h < 2. * v.line,
                vertical: v.since_v < 330. * v.line,
                fast: self.fast_lock,
            },
            _ => return None,
        };
        Some(Live { id, state })
    }
    pub fn control(&mut self, cmd: LiveControl) -> Result<()> {
        match (&mut self.receiver, cmd) {
            (Receiver::Digital(_), LiveControl::ClearHistory)
                if self.opt.decoder == Kind::Falcon9 =>
            {
                self.falcon.lines.clear()
            }
            (Receiver::Satellite(_), LiveControl::Meteor(path)) => {
                if let Some(p) = path {
                    ensure!(self.file.is_none(), "Meteor recording is already active");
                    self.file = Some(File::create_new(p).context("Choose a new Meteor file")?);
                    self.written = 0;
                } else if let Some(mut f) = self.file.take() {
                    f.flush()?;
                }
            }
            (Receiver::Tv(v), LiveControl::Fast(enabled)) => {
                self.fast_lock = enabled;
                v.fast = enabled;
            }
            _ => anyhow::bail!("Wrong decoder control"),
        }
        Ok(())
    }
    pub(crate) fn finish_reports(&mut self) -> Option<Update> {
        match &mut self.receiver {
            Receiver::Signals(s) => s.finish(),
            _ => None,
        }
    }
    pub fn process(
        &mut self,
        iq: &[C],
        v: &Vfo,
        center: u64,
        frames: &mut [Frame],
    ) -> Result<Option<Update>> {
        if self.tap.offset != v.offset || center != self.center {
            self.program = program::Program::start(&self.opt)?;
            (self.tap, self.receiver) = Self::setup(&self.opt, self.input, v.offset, center)?;
            if let Receiver::Tv(tv) = &mut self.receiver {
                tv.fast = self.fast_lock;
            }
            self.center = center;
            self.prev = C::ZERO;
        }
        self.tap.process(iq, &mut self.buffer);
        let mut update = None;
        match &mut self.receiver {
            Receiver::Signals(d) => {
                update = d.receive(iq, &self.buffer, &mut self.file)?;
                if matches!(
                    self.opt.decoder,
                    Kind::Adsb | Kind::Uat | Kind::Acars | Kind::Ais | Kind::AisDual | Kind::Aprs
                ) {
                    frames.fill([0.; 2])
                }
            }
            Receiver::Digital(d) => {
                update = d.push(&self.buffer, &mut self.file)?;
                if let Some(program) = &mut self.program {
                    program.play(&self.buffer, v, frames)?;
                }
                if let Some(p) = d.falcon_packets() {
                    self.falcon.ingest(p, &mut update)?;
                }
            }
            Receiver::Satellite(m) => {
                let symbols = m.push(&self.buffer);
                if let Some(f) = &mut self.file {
                    f.write_all(&symbols)?;
                    self.written = self.written.saturating_add(symbols.len() as u64);
                }
                if m.count >= 18000 {
                    m.count = 0;
                    let carrier = (m.freq + m.coarse) * 4. * self.opt.meteor_baud as f32 / TAU;
                    update = Some(Update {
                        traffic: None,
                        instance: 0,
                        message: format!(
                            "Meteor {} kBd, {} soft symbols, carrier {carrier:+.0} Hz, {}",
                            self.opt.meteor_baud / 1000,
                            m.total,
                            m.quality()
                        ),
                        image: Some(([160, 160], m.constellation())),
                    });
                }
            }
            Receiver::Tv(tv) => {
                for x in &self.buffer {
                    if let Some(pixels) = tv.push(x.norm()) {
                        let [w, h] = tv.size;
                        if let Some(f) = &mut self.file {
                            write!(f, "P5\n{w} {h}\n255\n")?;
                            f.write_all(&pixels)?;
                        }
                        if self.opt.atv_interlace || tv.fields.is_multiple_of(4) {
                            update = Some(Update {
                                traffic: None,
                                instance: 0,
                                message: format!(
                                    "ATV {w}×{h}, field {}, sync {:.0}%",
                                    tv.fields,
                                    tv.threshold * 100.
                                ),
                                image: Some(if self.opt.atv_scope {
                                    ([384, 128], tv.scope())
                                } else {
                                    (tv.size, pixels)
                                }),
                            });
                        }
                    }
                }
            }
            rx => {
                for &x in &self.buffer {
                    let d = (x * self.prev.conj()).arg() * 48000. / TAU;
                    self.prev = x;
                    match rx {
                        Receiver::Pager(p) => {
                            if let Some(page) = p.push(d) {
                                if let Some(f) = &mut self.file {
                                    writeln!(f, "{page}")?;
                                }
                                update = Some(decoded_message(page));
                            }
                        }
                        Receiver::Speech(s) => {
                            if let Some(text) = s.push(d) {
                                update = Some(decoded_message(text))
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                if let Receiver::Speech(s) = rx {
                    for y in frames {
                        let a = s.audio.pop_front().unwrap_or_default();
                        *y = if v.muted { [0.; 2] } else { [a * v.volume; 2] };
                    }
                }
            }
        }
        Ok(update)
    }
}

struct Speech {
    signal: String,
    recent: VecDeque<f32>,
    frames: u64,
    previous: Option<u16>,
    missed: u64,
    power: f32,
    demod: SoftDemodulator,
    codec: codec2::Codec2,
    audio: VecDeque<f32>,
    lich: m17::LichCollection,
    active: Option<m17::LsfFrame>,
    last: f32,
    gap: usize,
}
impl Speech {
    // Choose the phase closest to the four expected FM deviations over
    // the last 192 symbols. Never change the voice decoder timing.
    fn trace(&self) -> Vec<f32> {
        let cost = |p: usize| {
            self.recent
                .iter()
                .skip(p)
                .step_by(10)
                .map(|x| {
                    let a = (x.abs() - 1.).abs().min((x.abs() - 3.).abs());
                    a * a
                })
                .sum::<f32>()
        };
        let phase = (0..10.min(self.recent.len()))
            .min_by(|a, b| cost(*a).total_cmp(&cost(*b)))
            .unwrap_or(0);
        self.recent
            .iter()
            .skip(phase)
            .step_by(10)
            .copied()
            .collect()
    }
    fn new() -> Self {
        Self {
            signal: String::new(),
            recent: Default::default(),
            frames: 0,
            previous: None,
            missed: 0,
            power: 0.,
            demod: SoftDemodulator::new(),
            codec: codec2::Codec2::new(codec2::Codec2Mode::MODE_3200),
            audio: VecDeque::new(),
            lich: m17::LichCollection::new(),
            active: None,
            last: 0.,
            gap: 0,
        }
    }
    fn link(&mut self, lsf: m17::LsfFrame) -> Option<String> {
        self.active = None;
        // TYPE is big-endian. m17core 0.1's data_type getter reads the high byte.
        self.signal.clear();
        if lsf.check_crc() != 0 {
            return None;
        }
        let kind = (lsf.0[13] >> 1) & 3;
        let subtype = (lsf.0[13] >> 5) & 3;
        self.signal = format!(
            "{}   Encryption {:?}   Subtype {subtype}",
            ["Reserved", "Data", "Voice", "Voice and data"][kind as usize],
            lsf.encryption_type()
        );
        if lsf.mode() != m17::Mode::Stream
            || (lsf.0[13] & 6) != 4
            || lsf.encryption_type() != m17::EncryptionType::None
        {
            return None;
        }
        let meta = lsf
            .meta()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let msg = format!(
            "M17 {:?} → {:?} · CAN {} · META {meta} · deviation {:.0} Hz",
            lsf.source(),
            lsf.destination(),
            lsf.channel_access_number(),
            self.power.sqrt()
        );
        self.previous = None;
        self.missed = 0;
        self.active = Some(lsf);
        Some(msg)
    }
    fn push(&mut self, d: f32) -> Option<String> {
        if self.recent.len() == 1920 {
            self.recent.pop_front();
        }
        self.recent.push_back(d / 800.);
        self.power += 0.001 * (d * d - self.power);
        self.gap += 1;
        if self.gap == 9600 {
            self.signal.clear();
            self.active = None;
            self.lich = m17::LichCollection::new();
        }
        let frame = self.demod.demod((d * 10.) as i16)?;
        self.frames = self.frames.saturating_add(1);
        self.gap = 0;
        match frame {
            m17::Frame::Lsf(lsf) => {
                self.lich = m17::LichCollection::new();
                self.link(lsf)
            }
            m17::Frame::Packet(_) => {
                self.active = None;
                None
            }
            m17::Frame::Stream(f) => self.stream(f),
        }
    }
    fn stream(&mut self, f: m17::StreamFrame) -> Option<String> {
        if f.lich_idx >= 6 {
            return None;
        }
        let idx = 5 * f.lich_idx as usize;
        if self
            .active
            .as_ref()
            .is_some_and(|l| l.0[idx..idx + 5] != f.lich_part)
        {
            self.active = None;
            self.lich = m17::LichCollection::new();
        }
        self.lich.set_segment(f.lich_idx, f.lich_part);
        let mut status = if self.active.is_none() {
            self.link(m17::LsfFrame(self.lich.try_assemble()?))
        } else {
            None
        };
        let link = self.active.as_ref()?;
        if let Some(last) = self.previous {
            let skipped = f.frame_number.wrapping_sub(last.wrapping_add(1)) & 0x7fff;
            if skipped < 0x4000 {
                self.missed += u64::from(skipped);
            }
        }
        self.previous = Some(f.frame_number);
        if status.is_none() && (f.frame_number.is_multiple_of(25) || f.end_of_stream) {
            status = Some(format!(
                "M17 {:?} → {:?} · CAN {} · frame {} · {} missed · RMS deviation {:.0} Hz",
                link.source(),
                link.destination(),
                link.channel_access_number(),
                f.frame_number,
                self.missed,
                self.power.sqrt()
            ));
        }
        if self.audio.len() > 4800 {
            self.audio.clear()
        }
        for data in f.stream_data.as_chunks::<8>().0 {
            let mut mono = [0; 160];
            self.codec.decode(&mut mono, data);
            for v in mono {
                let next = v as f32 / 32768.;
                for j in 1..=6 {
                    self.audio
                        .push_back(self.last + (next - self.last) * j as f32 / 6.);
                }
                self.last = next;
            }
        }
        if f.end_of_stream {
            self.active = None;
            self.lich = m17::LichCollection::new();
        }
        status
    }
}

// Negative-modulation AM. Detect the long vertical pulse and short horizontal
// sync tips, then resample each active line to a constant width.
const ATV_WIDTH: usize = 768;

struct Video {
    fast: bool,
    since_h: f32,
    since_v: f32,
    h_streak: u16,
    previous: Option<Vec<u8>>,
    threshold: f32,
    left: f32,
    extra: usize,
    invert: bool,
    last_line: Vec<f32>,
    line: f32,
    size: [usize; 2],
    peak: f32,
    floor: f32,
    sync: usize,
    row: Vec<f32>,
    pixels: Vec<u8>,
    fields: usize,
    skip: usize,
    locked: bool,
}
impl Video {
    fn new(rate: u32, ntsc: bool) -> Self {
        Self {
            previous: None,
            fast: false,
            since_h: f32::INFINITY,
            since_v: f32::INFINITY,
            h_streak: 0,
            threshold: 0.15,
            left: 0.09,
            extra: 0,
            invert: false,
            last_line: vec![],
            line: rate as f32 / if ntsc { 15734.26 } else { 15625. },
            size: [384, if ntsc { 240 } else { 288 }],
            peak: 0.,
            floor: 0.,
            sync: 0,
            row: vec![],
            pixels: vec![],
            fields: 0,
            skip: 0,
            locked: false,
        }
    }
    fn scope(&self) -> Vec<u8> {
        let mut plot = vec![0; 384 * 128];
        for x in 0..384 {
            plot[((1. - self.threshold) * 127.) as usize * 384 + x] = 90;
            if let Some(&v) = self.last_line.get(x * self.last_line.len() / 384) {
                plot[((1. - v) * 127.).clamp(0., 127.) as usize * 384 + x] = 255;
            }
        }
        plot
    }
    fn push(&mut self, a: f32) -> Option<Vec<u8>> {
        self.since_h += 1.;
        self.since_v += 1.;
        let decay = if self.fast && (self.h_streak < 6 || self.since_v > 330. * self.line) {
            0.00015
        } else {
            0.00001
        };
        self.peak = (self.peak * (1. - decay)).max(a);
        self.floor = (self.floor + self.peak * decay).min(a);
        let span = (self.peak - self.floor).max(1e-6);
        let y = if self.invert {
            (a - self.floor) / span
        } else {
            (self.peak - a) / span
        };
        if self.row.len() < (self.line * 1.25) as usize {
            self.row.push(y);
        }
        if y < self.threshold {
            self.sync = self.sync.saturating_add(1);
            return None;
        }
        let pulse = std::mem::take(&mut self.sync) as f32 / self.line;
        let line_pulse = (0.04..0.12).contains(&pulse);
        if line_pulse {
            let relative = self.since_h / self.line;
            if relative > 0.85 {
                self.h_streak = if relative < 1.15 {
                    self.h_streak.saturating_add(1)
                } else {
                    1
                };
                self.since_h = 0.;
            }
        }
        if pulse
            > (if self.fast && !self.locked {
                0.19
            } else {
                0.24
            })
            && pulse < 1.2
        {
            self.since_v = 0.;
            if self.locked && !self.pixels.is_empty() {
                self.previous = None;
            }
            self.locked = true;
            self.skip = self.extra
                + if matches!(self.size[1], 240 | 480) {
                    15
                } else {
                    17
                };
            self.pixels.clear();
            self.row.clear();
        } else if self.locked && line_pulse {
            if self.skip != 0 {
                self.skip -= 1;
            } else if self.row.len() as f32 > self.line * 0.9 {
                let period = self.row.len() as f32;
                if period > self.line * 1.12 {
                    self.locked = false;
                    self.previous = None;
                    self.row.clear();
                    return None;
                }
                self.last_line.clone_from(&self.row);
                let [width, height] = self.size;
                for i in 0..width {
                    let x = (self.left + 0.8 * i as f32 / width as f32) * period;
                    let j = (x as usize).min(self.row.len() - 1);
                    let a = self.row[j];
                    let b = self.row.get(j + 1).copied().unwrap_or(a);
                    self.pixels
                        .push(((a + (b - a) * x.fract() - 0.27) * 350.) as u8);
                }
                let interlace = width == ATV_WIDTH;
                if self.pixels.len() == width * (if interlace { height / 2 } else { height }) {
                    self.fields += 1;
                    self.locked = false;
                    self.row.clear();
                    let pixels = std::mem::take(&mut self.pixels);
                    if !interlace {
                        return Some(pixels);
                    }
                    let first = self.previous.take();
                    if let Some(first) = first {
                        let mut frame = Vec::with_capacity(width * height);
                        for (a, b) in first.chunks_exact(width).zip(pixels.chunks_exact(width)) {
                            frame.extend_from_slice(a);
                            frame.extend_from_slice(b);
                        }
                        return Some(frame);
                    }
                    self.previous = Some(pixels);
                }
            } else {
                // Ignore picture transients that arrive before the sync window.
                return None;
            }
            self.row.clear();
        }
        None
    }
}

// Four samples per symbol. Gardner timing detector and decision-directed
// carrier loop. Preserve the inherent QPSK quadrant ambiguity in soft output.
#[derive(Default)]
struct Meteor {
    broken: bool,
    coarse: f32,
    turns: u8,
    conjugate: bool,
    points: VecDeque<C>,
    phase: f32,
    freq: f32,
    time: f32,
    period: f32,
    last: C,
    middle: C,
    prev: C,
    power: f32,
    oqpsk: bool,
    delay: VecDeque<f32>,
    count: usize,
    total: u64,
}
// Nearest circular reference in the asymmetric Meteor constellation.
// Phase centers match the SDR++ meteor_costas recovery loop.
fn meteor_error(v: C, broken: bool) -> f32 {
    if !broken {
        return (v.im * v.re.signum() - v.re * v.im.signum()).clamp(-1., 1.);
    }
    let phase = v.arg();
    let mut best = TAU;
    for reference in [0.474_399_9, 2.177784, 3.868235, -0.29067248] {
        let err = (phase - reference + TAU * 0.5).rem_euclid(TAU) - TAU * 0.5;
        if err.abs() < best.abs() {
            best = err;
        }
    }
    (best * v.norm()).clamp(-1., 1.)
}
impl Meteor {
    // Decision-directed EVM, normalized to the fitted symbol amplitude.
    // This is a constellation measurement, never a claim of frame lock.
    fn evm(&self) -> Option<f32> {
        if self.points.len() < 512 || self.broken {
            return None;
        }
        let mut power = 0.;
        let mut projection = 0.;
        for v in &self.points {
            power += v.norm_sqr();
            projection += (v.re.abs() + v.im.abs()) * std::f32::consts::FRAC_1_SQRT_2;
        }
        if !power.is_finite() || projection < 1e-4 {
            return None;
        }
        Some(((power * self.points.len() as f32 / projection.powi(2) - 1.).max(0.)).sqrt())
    }
    fn quality(&self) -> String {
        self.evm().map_or_else(
            || "EVM unavailable".into(),
            |e| format!("EVM {:.1}%", 100. * e),
        )
    }
    fn constellation(&self) -> Vec<u8> {
        let mut plot = vec![0u8; 160 * 160];
        for i in 0..160 {
            plot[80 * 160 + i] = 45;
            plot[i * 160 + 80] = 45;
        }
        for p in &self.points {
            let x = (80. + 48. * p.re).clamp(0., 159.) as usize;
            let y = (80. - 48. * p.im).clamp(0., 159.) as usize;
            let px = &mut plot[y * 160 + x];
            *px = px.saturating_add(90);
        }
        plot
    }
    fn correct(&self, v: C) -> C {
        let z = if self.conjugate { v.conj() } else { v };
        match self.turns {
            1 => C::new(-z.im, z.re),
            2 => -z,
            3 => C::new(z.im, -z.re),
            _ => z,
        }
    }
    fn push(&mut self, input: &[C]) -> Vec<u8> {
        let mut bytes = vec![];
        for &s in input {
            let mut x = s * C::from_polar(1., -self.phase);
            self.phase = (self.phase + self.freq + self.coarse).rem_euclid(TAU);
            if self.oqpsk {
                self.delay.push_back(x.re);
                if self.delay.len() < 3 {
                    continue;
                }
                x.re = self.delay.pop_front().unwrap();
            }
            self.power += 0.005 * (x.norm_sqr() - self.power);
            x /= self.power.max(1e-10).sqrt();
            self.time += 1.;
            if self.time >= 2. && self.time < 3. {
                self.middle = x * (3. - self.time) + self.prev * (self.time - 2.);
            }
            if self.time >= 4. {
                let f = self.time - 4.;
                let v = x * (1. - f) + self.prev * f;
                // Positive error advances the next sampling instant. The opposite sign locks to transitions.
                let err = ((v - self.last) * self.middle.conj()).re.clamp(-1., 1.);
                self.last = v;
                self.period = (self.period + 0.00005 * err).clamp(-0.01, 0.01);
                self.time = f + self.period + 0.025 * err;
                let angle = meteor_error(v, self.broken);
                self.freq = (self.freq + 0.0006 * angle).clamp(-0.18, 0.18);
                self.phase += 0.06 * angle;
                let v = self.correct(v);
                if self.points.len() == 2048 {
                    self.points.pop_front();
                }
                self.points.push_back(v);
                bytes.extend([v.re, v.im].map(|y| (y * 100.).clamp(-127., 127.) as i8 as u8));
                self.count += 1;
                self.total += 1;
            }
            self.prev = x;
        }
        bytes
    }
}

const SYNC: u32 = 0x7cd215d8;
const IDLE: u32 = 0x7a89c197;
#[derive(Default)]
struct Pager {
    baud: u32,
    clock: u32,
    prev: bool,
    smooth: f32,
    shift: u32,
    bits: u32,
    slot: Option<u32>,
    invert: bool,
    address: Option<(u32, u32)>,
    data: Vec<bool>,
}
fn syndrome(word: u32) -> u32 {
    let mut rem = word >> 1;
    for i in (10..31).rev() {
        if rem & (1 << i) != 0 {
            rem ^= 0x769 << (i - 10);
        }
    }
    (rem << 1) | (word.count_ones() & 1)
}
fn corrected(word: u32) -> Option<u32> {
    static TABLE: std::sync::OnceLock<[u32; 2048]> = std::sync::OnceLock::new();
    let s = syndrome(word);
    if s == 0 {
        return Some(word);
    }
    let table = TABLE.get_or_init(|| {
        let mut tab = [0; 2048];
        for i in 0..32 {
            for j in 0..=i {
                let mask = (1 << i) | (1 << j);
                tab[syndrome(mask) as usize] = mask;
            }
        }
        tab
    });
    let mask = table[s as usize];
    (mask != 0).then_some(word ^ mask)
}
impl Pager {
    fn push(&mut self, d: f32) -> Option<String> {
        self.smooth += (d - self.smooth) * 0.22;
        let bit = self.smooth < 0.;
        if bit != self.prev {
            self.clock = 0;
            self.prev = bit;
        }
        let old = self.clock;
        self.clock = (self.clock + self.baud) % 48000;
        if old < 24000 && self.clock >= 24000 {
            return self.bit(bit);
        }
        None
    }
    fn bit(&mut self, b: bool) -> Option<String> {
        self.shift = self.shift << 1 | u32::from(b);
        let Some(slot) = self.slot else {
            if (self.shift ^ SYNC).count_ones() <= 2 || (!self.shift ^ SYNC).count_ones() <= 2 {
                self.invert = (!self.shift ^ SYNC).count_ones() <= 2;
                self.slot = Some(0);
                self.bits = 0;
            } else if self.bits > 32 {
                self.address = None;
                self.data.clear();
            }
            self.bits = self.bits.saturating_add(1);
            if self.slot.is_some() {
                self.bits = 0;
            }
            return None;
        };
        self.bits += 1;
        if self.bits != 32 {
            return None;
        }
        self.bits = 0;
        self.slot = (slot < 15).then_some(slot + 1);
        let Some(w) = corrected(if self.invert { !self.shift } else { self.shift }) else {
            self.address = None;
            self.data.clear();
            return None;
        };
        if w >> 31 == 1 {
            if self.address.is_some() && self.data.len() < 4096 {
                self.data.extend((11..31).rev().map(|i| w & (1 << i) != 0));
            }
            return None;
        }
        let old = self.address.take();
        self.address = (w != IDLE).then_some(((w >> 13) * 8 + slot / 2, (w >> 11) & 3));
        let data = std::mem::take(&mut self.data);
        let (addr, func) = old?;
        let text: String = data
            .chunks_exact(if func == 0 { 4 } else { 7 })
            .map(|chunk| {
                let value = chunk.iter().rev().fold(0, |n, b| n * 2 + usize::from(*b));
                if func == 0 {
                    b"0123456789*U -)("[value] as char
                } else if (32..127).contains(&value) {
                    value as u8 as char
                } else {
                    ' '
                }
            })
            .collect();
        Some(format!("POCSAG {addr}/{func} {}", text.trim_end()))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paging_from_fsk_at_all_speeds() {
        let encode = |data: u32| {
            let mut w = data << 11;
            w |= syndrome(w) & !1;
            w | (w.count_ones() & 1)
        };
        assert_eq!(encode(IDLE >> 11), IDLE);
        for baud in [512, 1200, 2400] {
            for inverted in [false, true] {
                let mut text = 1;
                for byte in b"HI" {
                    for i in 0..7 {
                        text = text * 2 + ((byte >> i) & 1) as u32;
                    }
                }
                let words = [
                    0xaaaaaaaa,
                    SYNC,
                    encode(16 * 4 + 3),
                    encode(text << 6) ^ 0x101,
                    IDLE,
                ];
                let mut pager = Pager {
                    baud,
                    ..Default::default()
                };
                let mut pages = vec![];
                for sample in 0..160 * 48000 / baud {
                    let n = sample * baud / 48000;
                    let one = (words[(n / 32) as usize] >> (31 - n % 32)) & 1 != 0;
                    if let Some(msg) = pager.push(if one ^ inverted { -4500. } else { 4500. }) {
                        pages.push(msg);
                    }
                }
                assert_eq!(pages, ["POCSAG 128/3 HI"]);
            }
        }
    }
    #[test]
    fn meteor_clock_tracks_symbol_centers_instead_of_transitions() {
        // Triangular pulses with alternating phase, starting one sample late.
        let mut receiver = Meteor {
            power: 1.,
            ..Default::default()
        };
        let signal: Vec<_> = (0..12000)
            .map(|i| {
                let y = match i % 8 {
                    0 | 4 => 0.,
                    1 | 3 => 0.5,
                    2 => 1.,
                    6 => -1.,
                    _ => -0.5,
                };
                C::new(y, y)
            })
            .collect();
        for chunk in signal.chunks(137) {
            receiver.push(chunk);
        }
        assert!(
            receiver
                .points
                .iter()
                .rev()
                .take(500)
                .all(|s| s.norm() > 1.2)
        );
    }
    #[test]
    fn low_rate_meteor_tracks_clock_and_constellation_quality() {
        assert!(Tap::meteor(143999, 72000, 0).is_err());
        assert!(Tap::meteor(222222, 72000, 40000).is_err());
        assert!(Tap::new(222222, 288000, 0).is_err());
        let mut tap = Tap::meteor(222222, 72000, 0).unwrap();
        let mut result = vec![];
        let mut m = Meteor::default();
        assert_eq!(m.evm(), None);
        let mut ticks = 0;
        for part in vec![C::new(0.6, -0.6); 222222].chunks(1993) {
            tap.process(part, &mut result);
            ticks += result.len();
            m.push(&result);
        }
        assert_eq!(ticks, 288000);
        // The recovering clock can move by 0.01 tick per symbol.
        assert!(m.total.abs_diff(72000) <= 181);
        assert!(m.evm().unwrap() < 0.01);
        m.points.iter_mut().step_by(2).for_each(|p| *p = C::ZERO);
        assert!(m.evm().unwrap() > 0.9);
        m.broken = true;
        assert!(m.evm().is_none());
    }
    #[test]
    fn quadrant_corrections_and_scope() {
        let mut m = Meteor {
            turns: 1,
            conjugate: true,
            ..Default::default()
        };
        assert_eq!(m.correct(C::new(1., 2.)), C::new(2., 1.));
        m.push(&[C::ONE; 10000]);
        assert_eq!(m.points.len(), 2048);
        assert_eq!(m.constellation().len(), 160 * 160);
        let tv = Video::new(2000000, false);
        assert_eq!(tv.scope().len(), 384 * 128);
    }
    #[test]
    fn meteor_stays_aligned_across_reads() {
        let data: Vec<_> = (0..4000)
            .map(|i| C::new(if i % 8 < 4 { 1. } else { -1. }, 1.))
            .collect();
        for oqpsk in [true, false] {
            let mut m = Meteor {
                oqpsk,
                ..Default::default()
            };
            let out: Vec<u8> = data.chunks(93).flat_map(|s| m.push(s)).collect();
            let mut m = Meteor {
                oqpsk,
                ..Default::default()
            };
            assert_eq!(out, m.push(&data));
            assert!((1980..2020).contains(&out.len()));
            assert!(out.contains(&(-71i8 as u8)) || out.iter().any(|v| *v > 128));
        }
    }
    #[test]
    fn video_recovers_a_field_after_long_sync() {
        for ntsc in [true, false] {
            let mut tv = Video::new(1600000, ntsc);
            let mut frame = None;
            for a in std::iter::repeat_n(1., 40)
                .chain(std::iter::repeat_n(0.6, 60))
                .chain((0..320).flat_map(|_| {
                    (0..102).map(|i| {
                        if i < 7 {
                            1.
                        } else if i < 50 {
                            0.7
                        } else {
                            0.2
                        }
                    })
                }))
            {
                if let Some(f) = tv.push(a) {
                    frame = Some(f);
                    break;
                }
            }
            let f = frame.unwrap();
            assert_eq!(f.len(), 384 * if ntsc { 240 } else { 288 });
            assert!(f[40] < f[300]);
        }
    }
    #[test]
    fn m17_voice_from_modulated_frames() {
        use m17core::{
            address::Address,
            modem::{Modulator, ModulatorFrame as Tx, SoftModulator},
        };
        let mut m = SoftModulator::new();
        let link = m17::LsfFrame::new_voice(&Address::Broadcast, &Address::Broadcast);
        let mut rx = Speech::new();
        let mut other = link.clone();
        other.set_encryption_type(m17::EncryptionType::Aes);
        assert!(rx.link(other).is_none() && rx.active.is_none());
        assert!(
            rx.signal.contains("Voice")
                && rx.signal.contains("Aes")
                && rx.signal.contains("Subtype")
        );
        let mut damaged = link.clone();
        damaged.0[3] ^= 1;
        assert!(rx.link(damaged).is_none() && rx.signal.is_empty());
        let f = m17::StreamFrame {
            lich_part: link.0[..5].try_into().unwrap(),
            ..Default::default()
        };
        let mut samples = [0i16; 4096];
        let mut heard = false;
        for frame in [
            Tx::Preamble { tx_delay: 0 },
            Tx::Lsf(link),
            Tx::Stream(f),
            Tx::EndOfTransmission,
        ] {
            m.provide_next_frame(Some(frame));
            let count = m.read_output_samples(&mut samples);
            for &s in &samples[..count] {
                heard |= rx.push(s as f32 / 10.).is_some();
            }
        }
        assert!(heard);
        assert_eq!(rx.audio.len(), 1920);
        assert!(rx.audio.iter().all(|v| v.is_finite()));
    }
}

#[test]
fn meteor_adjusted_reference_wraps() {
    for a in [0.474_399_9, 2.177784, 3.868235, -0.29067248] {
        let symbol = C::from_polar(1., a);
        assert!(meteor_error(symbol, true).abs() < 0.00001);
        assert!(meteor_error(symbol, false).abs() > 0.05);
    }
}
#[test]
fn woven_video() {
    for ntsc in [false, true] {
        let mut v = Video::new(1_600_000, ntsc);
        v.size = [768, if ntsc { 480 } else { 576 }];
        let mut frames = Vec::new();
        for value in [0.65, 0.35] {
            for y in std::iter::repeat_n(1., 40)
                .chain(std::iter::repeat_n(0.6, 60))
                .chain((0..320).flat_map(|_| (0..102).map(|i| if i < 7 { 1. } else { value })))
            {
                if let Some(f) = v.push(y) {
                    frames.push(f);
                }
            }
        }
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].len(), 768 * v.size[1]);
        assert!(frames[0][200] < frames[0][968]);
    }
}

#[test]
fn diagnostic_buffers_preserve_symbol_levels_and_bound_history() -> Result<()> {
    let mut m = Speech::new();
    for _ in 0..205 {
        for n in 0..10 {
            m.push(if n == 4 { 2400. } else { 0. });
        }
    }
    assert_eq!(m.trace(), vec![3.; 192]);
    let (_, mut f) = digital::Digital::new(Kind::Falcon9);
    f.push(&vec![C::new(1., 0.); 2000], &mut None)?;
    assert_eq!(f.trace().unwrap().len(), 256);
    let mut out = FalconOutput::default();
    let mut packets = packets::Packets::default();
    packets.gps = (0..150).map(|i| i.to_string()).collect();
    out.ingest(&mut packets, &mut None)?;
    assert_eq!(out.lines.len(), 128);
    assert_eq!(out.lines.front().unwrap(), "22");
    Ok(())
}
