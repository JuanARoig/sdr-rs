use crate::{
    dsp::{AUDIO_RATE, Channel, Frame, Spectrum, Vfo},
    rig::Rig,
    scan::{ScanRange, Scanner},
    sink::{Paths, RecordOptions, Recorders},
    source::{Input, Source, SourceConfig},
};
use anyhow::{Context, Result, ensure};
use rustfft::num_complex::Complex32 as C;
use serde::{Deserialize, Serialize};
use std::{
    sync::mpsc::{self, Receiver, Sender, SyncSender},
    thread,
    time::{Duration, Instant},
};

pub const MAX_FFT: usize = 524288;
pub const MAX_FPS: u32 = 240;
pub const MIN_VFOS: usize = 1;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tuning {
    pub center: u64,
    pub vfos: Vec<Vfo>,
    pub swap: bool,
    pub dc_block: bool,
}
impl Tuning {
    fn validate_widths(&self) -> Result<()> {
        for (i, v) in self.vfos.iter().enumerate() {
            let mode = v.mode;
            ensure!(
                (mode.min_bandwidth()..=mode.max_bandwidth()).contains(&v.bandwidth),
                "Channel {} has a {} Hz filter. Choose {} to {} Hz for {mode:?}",
                i + 1,
                v.bandwidth,
                mode.min_bandwidth(),
                mode.max_bandwidth()
            );
        }
        Ok(())
    }

    /// Append a dedicated channel. Bindings outside the DSP use one-based indices.
    pub fn auxiliary(&mut self, offset: i32) -> usize {
        self.vfos.push(Vfo {
            offset,
            route: crate::dsp::Route::Silent,
            auxiliary: true,
            auto_nr: false,
            ..Default::default()
        });
        self.vfos.len()
    }
}
impl Default for Tuning {
    fn default() -> Self {
        Self {
            center: 100000000,
            vfos: vec![Vfo::default()],
            swap: false,
            dc_block: false,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub extra: crate::options::Options,
    pub source: SourceConfig,
    pub tuning: Tuning,
    pub audio: bool,
    pub recording: RecordOptions,
    pub fft: usize,
    pub window: crate::dsp::Window,
    pub fft_fps: u32,
    pub rigctl: String,
    pub udp_audio: String,
    pub udp_iq: String,
    pub tcp_audio: crate::stream::Config,
    pub tcp_iq: crate::stream::Config,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            extra: Default::default(),
            source: SourceConfig::default(),
            tuning: Tuning::default(),
            recording: RecordOptions::default(),
            audio: cfg!(feature = "audio"),
            fft: 4096,
            window: Default::default(),
            fft_fps: 33,
            rigctl: String::new(),
            udp_audio: String::new(),
            udp_iq: String::new(),
            tcp_audio: Default::default(),
            tcp_iq: crate::stream::Config {
                sample: crate::stream::Sample::F32,
                ..Default::default()
            },
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        self.validate_saved()?;
        self.tuning.validate_widths()
    }
    // A legacy width must not discard the entire saved workspace. Let
    // the user edit it, but check the mode limits before reception.
    pub(crate) fn validate_saved(&self) -> Result<()> {
        ensure!(
            self.fft.is_power_of_two()
                && (256..=MAX_FFT).contains(&self.fft)
                && (1..=MAX_FPS).contains(&self.fft_fps),
            "Choose a power-of-two FFT from 256 to 524288 and 1 to 240 FPS"
        );
        ensure!(
            self.tuning.vfos.len() >= MIN_VFOS,
            "Expected at least one VFO"
        );
        let x = &self.extra;
        ensure!(x.rig_vfo <= self.tuning.vfos.len(), "Missing rig VFO");
        if let Some(id) = x.rig_meteor {
            let valid = if id == 0 {
                !x.decoder_disabled && x.decoder == crate::decoder::Kind::Meteor
            } else {
                x.decoders
                    .get(id - 1)
                    .is_some_and(|p| p.enabled && p.decoder == crate::decoder::Kind::Meteor)
            };
            ensure!(valid, "Select an enabled Meteor decoder for rigctl");
        }
        ensure!(x.rig_recorder <= x.recorders.len(), "Missing rig recorder");
        for route in &x.streams {
            route.validate(self.tuning.vfos.len())?;
        }

        ensure!(
            (8..=65507).contains(&x.udp_packet),
            "UDP packet must be 8 to 65507 bytes"
        );
        ensure!(
            x.decimate.is_power_of_two() && x.decimate <= 64,
            "Invalid decimation"
        );
        if let Some(i) = x.iq_vfo {
            ensure!(
                (1..=self.tuning.vfos.len()).contains(&i),
                "I/Q channel unavailable"
            );
            crate::source::validate_rate(x.iq_rate)?;
        }
        ensure!(
            x.rig_if == 0 || (!x.rig_client.is_empty() && x.converter == 0),
            "Fixed IF needs a rig client and no converter"
        );
        for channel in &self.tuning.vfos {
            ensure!(
                channel.modes.len() <= crate::dsp::Mode::ALL.len(),
                "Invalid mode table"
            );
            for (min_width, v) in std::iter::once((
                channel.mode.min_bandwidth(),
                crate::dsp::ModeSettings::capture(channel),
            ))
            .chain(channel.modes.iter().map(|(name, v)| {
                let min = if name == "CW" {
                    crate::dsp::Mode::CW.min_bandwidth()
                } else {
                    100
                };
                (min, v.clone())
            })) {
                ensure!(
                    (min_width..=350000).contains(&v.bandwidth),
                    "Invalid receiver bandwidth"
                );
                ensure!(
                    v.snap_hz <= 1_000_000
                        && v.high_pass <= 20000
                        && v.low_pass <= 22000
                        && (v.low_pass == 0 || v.high_pass < v.low_pass),
                    "Invalid step or audio passband"
                );
                ensure!(
                    v.dcs
                        .is_none_or(|c| crate::dcs::valid(c) && v.ctcss.is_none()),
                    "Select a valid DCS code or CTCSS tone, one at a time"
                );
                ensure!(
                    v.ctcss
                        .is_none_or(|t| matches!(t, 0 | crate::filters::ANY_TONE)
                            || crate::filters::TONES.contains(&t)),
                    "Unsupported CTCSS tone"
                );
                ensure!(
                    (0.1..=500.).contains(&v.attack_ms)
                        && (1.0..=5000.).contains(&v.decay_ms)
                        && v.fm_nr <= 100
                        && v.blanker_db <= 60,
                    "Invalid noise controls"
                );
            }
        }
        Ok(())
    }
}
pub fn tunable(kind: Input) -> bool {
    matches!(
        kind,
        Input::Native | Input::RtlTcp | Input::Rtl | Input::Soapy | Input::Sdrpp | Input::Spyserver
    )
}
pub fn select_frequency(t: &mut Tuning, index: usize, hz: u64, rate: u32, can_tune: bool) -> bool {
    let Some(vfo) = t.vfos.get_mut(index) else {
        return false;
    };
    let delta = hz as i128 - t.center as i128;
    let Some((lo, hi)) = vfo.dial_limits(rate) else {
        return false;
    };
    if (i128::from(lo)..=i128::from(hi)).contains(&delta) {
        vfo.offset = delta as i32;
    } else if can_tune {
        let offset = 0i64.clamp(lo, hi);
        let Some(center) = hz.checked_add_signed(-offset) else {
            return false;
        };
        t.center = center;
        vfo.offset = offset as i32;
    } else {
        return false;
    }
    true
}
pub enum Control {
    AircraftView(bool),
    Marker(usize, u32, i32),
    Plugins {
        dsp: Vec<String>,
        modules: Vec<String>,
        return_mode: String,
        view_port: Option<u16>,
    },
    RigServer(bool),
    RigClient(bool),
    RigVfo(usize),
    Parameter(usize, usize, f32),
    TextParameter(usize, usize, String),
    AddRecorder,
    RemoveRecorder(usize),
    SetDecoder(usize, Box<crate::options::DecoderProfile>),
    RemoveDecoder(usize),
    Recorder(usize, Option<crate::options::RecorderProfile>),
    Decoder(usize, crate::decoder::LiveControl),
    Spectrum(usize, crate::dsp::Window, u32),
    Transport(crate::protocol::Pcm, bool),
    #[cfg(feature = "audio")]
    SpeakerRate(String, Option<u32>),

    Primary(Box<crate::stream::Primary>),
    Stream(usize, Option<crate::stream::Route>),
    Stop,
    Action(crate::remote::Action),
    Begin,
    Tune(Tuning),
    Replay(crate::replay::Config),
    Doppler(Option<(usize, i32)>),
    SigMf(Option<std::path::PathBuf>),
    Shift(u32, bool),
    ReplayReport(u64),
    MarkRecording,
    ReplayCall,
    ReplayAt(u64),
    TuneHistory(usize, u64, u32),
    Trigger(Option<crate::monitor::Gate>),
    SaveReplay(bool, std::path::PathBuf),
    SaveExcerpt(bool, std::path::PathBuf, crate::replay::Window),
    #[cfg(any(test, target_os = "ios"))]
    SaveCapturedIq(std::path::PathBuf, crate::replay::Window),
    Schedule(Vec<crate::schedule::Job>, std::path::PathBuf),
    Record(Paths, RecordOptions),
    Hardware(SourceConfig),
    Rtl(SourceConfig),
    Scan(Option<(usize, ScanRange)>),
    ScanList(Vec<(u64, crate::dsp::Mode)>, f32, bool),
    Skip,
    Direction(bool),
    ScanThreshold(f32),
    Weather(usize),
    Hold(bool),
    Lockouts(Vec<u64>),
    /// Adjust listening level without racing the scanner's next retune.
    ScanVolume(f32),
    #[cfg(feature = "audio")]
    Playback(bool),
}
pub enum Event {
    #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
    BackgroundAudio(bool),
    RigPower(bool),
    Rig(bool, bool),
    Spy(crate::spyserver::Capabilities),
    Panels(Vec<crate::plugins::PanelInfo>),
    SpeakerRate(String, Option<u32>),
    Primary(Box<crate::stream::Primary>),
    Stream(usize, Option<crate::stream::Route>),
    Decoded(crate::decoder::Update),
    RspModel(u8),
    Started(u32),
    Menu(Vec<crate::remote::Widget>),
    HardwareRestored(Box<SourceConfig>),
    Occupancy(crate::scan::Observation),
    ScanStopped,
    Remote(Tuning),
    Recording(Paths),
    /// Sent after the WAV is finalized or a save fails, including during shutdown.
    ReplaySaved(Result<std::path::PathBuf, String>),
    Warning(String),
    Ended(Result<Report>),
}
#[derive(Default, Clone, Copy, Debug)]
pub struct Health {
    /// Temporary nominal USB gain in dB. None leaves gain with the receiver or user.
    pub auto_gain: Option<f32>,
    pub clipped: u64,
    pub stalls: u64,
    pub longest_ms: u64,
    pub missing_audio: u64,
    pub dropped_audio: u64,
    pub lost_iq: u64,
}
impl Health {
    pub(crate) fn read_time(&mut self, ms: u64) {
        self.longest_ms = self.longest_ms.max(ms);
        if ms >= 250 {
            self.stalls += 1;
        }
    }
}
pub struct Display {
    pub center: u64,
    pub history_hz: Option<u64>,
    pub history_ms: u32,
    pub audio_ms: u64,
    pub calls: Vec<u32>,
    pub call_hz: Vec<u64>,
    pub activity: String,
    pub call_clock: u64,
    pub passband: Option<(f32, f32)>,
    pub requested_gain: Option<f32>,
    pub health: Health,
    pub noise: Option<f32>,
    /// Dial frequency of each enabled channel when this sample block was processed.
    pub channel_hz: Vec<Option<u64>>,
    pub capturing: bool,
    pub trigger_file: Option<std::path::PathBuf>,
    pub shift: (u32, bool, bool),
    pub assistance: Vec<(f32, String)>,
    pub rds_symbols: Vec<Vec<f32>>,
    pub scan_state: Option<(u64, &'static str)>,
    pub stream_status: std::collections::BTreeMap<usize, &'static str>,
    pub overlays: Vec<crate::plugins::Marker>,
    pub plots: Vec<(usize, Vec<f32>)>,
    pub buffering: Vec<usize>,
    pub return_status: String,
    pub skipped_displays: u64,
    pub companion_count: usize,
    pub active_returns: String,
    pub monitor_rates: Vec<Option<u32>>,
    pub meters: Vec<crate::sink::Meter>,
    pub monitors: Vec<crate::decoder::Live>,
    pub throughput: f64,
    pub bins: Vec<f32>,
    pub stations: Vec<Option<String>>,
    pub details: Vec<Option<crate::rds::Details>>,
    pub levels: Vec<f32>,
    pub tones: Vec<Option<u16>>,
    pub samples: u64,
}
#[derive(Default, Debug)]
pub struct Report {
    pub rate: u32,
    pub samples: u64,
    pub frames: u64,
    pub stations: Vec<Option<String>>,
    pub details: Vec<Option<crate::rds::Details>>,
    pub levels: Vec<f32>,
    pub tones: Vec<Option<u16>>,
}
#[derive(Default)]
pub struct RunOptions {
    #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
    pub background: Option<crate::android_usb::Background>,
    #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
    pub folder: Option<(crate::android_usb::Access, std::path::PathBuf)>,
    pub record: Paths,
    pub scan: Option<ScanRange>,
    pub seconds: Option<f64>,
    pub realtime: bool,
    #[cfg(all(target_os = "android", feature = "rtl"))]
    pub usb: Option<std::os::fd::OwnedFd>,
}
pub struct Session {
    pub commands: Sender<Control>,
    pub events: Receiver<Event>,
    pub display: Receiver<Display>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Session {
    pub fn start(settings: Settings, options: RunOptions) -> Self {
        Self::with_listener(settings, options, None)
    }
    pub(crate) fn with_listener(
        settings: Settings,
        options: RunOptions,
        listener: Option<Rig>,
    ) -> Self {
        let (commands, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let (screen, display) = mpsc::sync_channel(2);
        let worker = thread::spawn(move || {
            let result = run(settings, options, rx, &tx, screen, listener);
            let _ = tx.send(Event::Ended(result));
        });
        Self {
            commands,
            events,
            display,
            worker: Some(worker),
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.commands.send(Control::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
#[cfg(feature = "audio")]
struct OutputBus {
    speaker: Option<crate::audio::Speaker>,
    frames: Vec<Frame>,
}

fn open_input(
    cfg: &SourceConfig,
    x: &crate::options::Options,
    #[cfg(all(target_os = "android", feature = "rtl"))] usb: Option<&std::os::fd::OwnedFd>,
) -> Result<Box<dyn Source>> {
    Ok(if let Some(path) = &x.plugin_source {
        ensure!(
            cfg.kind == Input::Demo,
            "Select Demo before using a plugin as input"
        );
        crate::plugins::input(path, cfg.rate, cfg.center)?
    } else {
        #[cfg(all(target_os = "android", feature = "rtl"))]
        let selected = if cfg.kind == Input::Rtl {
            let fd = usb
                .context("RTL-SDR requires Android USB permission")?
                .try_clone()?;
            crate::source::validate_rate(cfg.rate)?;
            crate::source::rtl::open(cfg, fd)?
        } else if cfg.kind == Input::Native && crate::native::family(&cfg.address).is_some() {
            crate::source::validate_rate(cfg.rate)?;
            crate::native::usb(cfg, usb.context("USB permission required")?.try_clone()?)?
        } else {
            cfg.open()?
        };
        #[cfg(not(all(target_os = "android", feature = "rtl")))]
        let selected = cfg.open()?;
        selected
    })
}
/// Target zero is full-band I/Q. Audio returns are numbered from one.
/// A mixed recording depends on every audio return.
pub(crate) fn blocks_recording(target: usize, selected: Option<usize>, buffering: bool) -> bool {
    buffering && (target == 0 || selected.is_none_or(|i| i == target - 1))
}
// Never substitute local demodulation in a recording of an SDR++ return.
// Keep one frame per clock tick, even when only one input of the mix stalls.
fn add_record_channel(dst: &mut [Frame], input: &[Frame], available: bool) {
    if available {
        for (out, v) in dst.iter_mut().zip(input) {
            out[0] += v[0];
            out[1] += v[1];
        }
    }
}
fn run(
    mut settings: Settings,
    opts: RunOptions,
    commands: Receiver<Control>,
    events: &Sender<Event>,
    display: SyncSender<Display>,
    listener: Option<Rig>,
) -> Result<Report> {
    settings.validate()?;
    #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
    let mut background = opts.background;
    #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
    crate::android_usb::set_folder(opts.folder);
    let mut deferred = Vec::new();
    let initial_outputs = crate::stream::Primary::from_settings(&settings);
    let mut tuning = settings.tuning;
    let x = &settings.extra;
    let physical = |hz| {
        if x.rig_if > 0 {
            Ok(x.rig_if)
        } else {
            crate::frontend::hardware_hz(hz, x.converter)
        }
    };
    settings.source.center = physical(tuning.center)?;
    let open = |cfg: &SourceConfig| {
        open_input(
            cfg,
            x,
            #[cfg(all(target_os = "android", feature = "rtl"))]
            opts.usb.as_ref(),
        )
    };
    let mut source_config = settings.source.clone();
    let mut src = open(&source_config)?;
    if (settings.source.kind == Input::Sdrpp
        || (settings.source.kind == Input::Native
            && crate::native::hosted(&settings.source.address)))
        && settings.source.remote_setup
    {
        loop {
            if let Some(menu) = src.menu() {
                events.send(Event::Menu(menu))?;
            }
            match commands.recv()? {
                Control::Action(action) => src.action(action)?,
                Control::Begin => {
                    src.begin(physical(tuning.center)?)?;
                    break;
                }
                Control::Stop => return Ok(Report::default()),
                Control::Tune(t) if t.vfos.len() >= MIN_VFOS => {
                    t.validate_widths()?;
                    tuning = t;
                }
                cmd @ (Control::Replay(_) | Control::Schedule(..)) => deferred.push(cmd),
                _ => {}
            }
        }
    }
    if let Some(info) = src.spy_info() {
        events.send(Event::Spy(info))?;
    }
    if let Some(model) = src.rsp_model() {
        events.send(Event::RspModel(model))?;
    }
    let src = crate::frontend::Front::new(src, x.decimate, x.converter)?;
    let rate = src.rate();
    let mut filters = crate::plugins::Chain::open(&x.plugins, rate)?;
    let mut active_plugins = (
        x.plugins.clone(),
        x.sdrpp_plugins.clone(),
        if x.sdrpp_plugins.is_empty() {
            String::new()
        } else {
            x.sdrpp_return.clone()
        },
    );
    let mut receiver = Some(src);
    let panels = |src: &mut Option<crate::frontend::Front>, filters: &crate::plugins::Chain| {
        let mut panels = src
            .as_mut()
            .and_then(Source::plugin_chain)
            .map(|c| c.panels())
            .unwrap_or_default();
        panels.extend(filters.panels());
        panels
    };
    let initial = panels(&mut receiver, &filters);
    if !initial.is_empty() {
        events.send(Event::Panels(initial))?;
    }

    let publish_report = |id: usize, i: usize, mut update: crate::decoder::Update, end_ms: u64| {
        // Decoder time may start after a retune. Align each report to the
        // source sample clock, preserving its offset inside this batch.
        if let Some(batch) = &mut update.traffic {
            for r in &mut batch.reports {
                r.sample_ms = end_ms.saturating_sub(batch.now.saturating_sub(r.sample_ms));
            }
        }
        update.instance = id;
        if id != 0 && !update.message.is_empty() {
            update.message = format!("Decoder {id} · VFO {} · {}", i + 1, update.message);
        }
        let _ = events.send(Event::Decoded(update));
    };
    let mut decoders = Vec::new();
    for (id, mut options) in std::iter::once((0, x.clone())).chain(
        x.decoders
            .iter()
            .enumerate()
            .filter(|(_, p)| p.enabled)
            .map(|(i, p)| (i + 1, p.options())),
    ) {
        if x.rig_meteor == Some(id) {
            options.decoder_out.clear();
        }
        if let Some(d) = crate::decoder::Decoder::new(&options, rate, &tuning)? {
            decoders.push((id, d));
        }
    }
    let mut recorders = vec![];
    for (index, job) in x.recorders.iter().enumerate() {
        let remote = x.rig_meteor.is_none()
            && x.rig_recorder == index + 1
            && !settings.rigctl.is_empty()
            && !x.rig_record_dir.is_empty();
        let mut writer = Recorders::default();
        if remote || job.enabled {
            ensure!(
                job.options.vfo.is_none_or(|i| i < tuning.vfos.len()),
                "Missing recorder channel"
            );
            let paths = if remote {
                Paths::default()
            } else {
                ensure!(
                    !job.audio.is_empty() || !job.iq.is_empty(),
                    "Specify a recorder output file"
                );
                Paths {
                    audio: (!job.audio.is_empty()).then(|| job.audio.clone().into()),
                    iq: (!job.iq.is_empty()).then(|| job.iq.clone().into()),
                }
            };
            writer.configure(paths, rate, job.options)?;
        }
        recorders.push(writer);
    }
    let mut iq_tap: Option<crate::dsp::Tap> = None;
    let mut exported = Vec::new();
    let mut lost_returns = Vec::new();
    let mut companion = crate::native::host::Companion::open(
        &x.sdrpp_plugins,
        rate,
        tuning.center,
        x.view_port,
        &x.sdrpp_return,
        tuning.vfos.len(),
    )?;
    let mut presence = crate::presence::Presence::new(&x.discord_id)?;
    let mut client = if x.rig_client_manual {
        None
    } else {
        match crate::rig::Follower::new(&x.rig_client) {
            Ok(c) => c,
            Err(e) => {
                events.send(Event::Warning(format!("Rig client not connected ({e})")))?;
                None
            }
        }
    };
    let mut connecting: Option<std::thread::JoinHandle<Result<Option<crate::rig::Follower>>>> =
        None;
    let mut target = x.rig_vfo;
    let dial = |t: &Tuning, id: usize| {
        t.center.saturating_add_signed(
            id.checked_sub(1)
                .and_then(|n| t.vfos.get(n))
                .map_or(0, |v| i64::from(v.offset)),
        )
    };
    let mut paused = false;

    let mut report = Report {
        rate,
        ..Default::default()
    };
    let limit = opts
        .seconds
        .map(|secs| (secs * rate as f64).round() as u64)
        .unwrap_or(u64::MAX);
    let mut recorder = Recorders::default();
    let mut primary = initial_outputs.prepare(None)?;
    let mut switching: Option<thread::JoinHandle<Result<crate::stream::Outputs>>> = None;
    let mut streams = crate::stream::Streams::start(&x.streams, rate, &tuning.vfos)?;
    let notify_stream = |id: usize,
                         active: Option<crate::stream::Route>,
                         err: Option<anyhow::Error>|
     -> Result<()> {
        events.send(Event::Stream(id, active))?;
        if let Some(e) = err {
            events.send(Event::Warning(format!("Stream {}: {e:#}", id + 1)))?;
        }
        Ok(())
    };
    let mut rig = if listener.is_some() {
        listener
    } else if x.rig_server_manual {
        None
    } else {
        match Rig::bind(&settings.rigctl) {
            Ok(r) => r,
            Err(e) => {
                events.send(Event::Warning(format!("Rig server not started ({e})")))?;
                None
            }
        }
    };
    if let Some(r) = &mut rig {
        r.permissions(x);
        r.select(target);
    }
    #[cfg(feature = "audio")]
    let mut ports =
        std::collections::HashMap::<Option<i32>, (crate::native::playback::Port, Vec<Frame>)>::new(
        );
    #[cfg(feature = "audio")]
    let mut speaker_rates = x.speaker_rates.clone();
    #[cfg(feature = "audio")]
    let mut wide = std::collections::HashMap::<String, crate::dsp::WideBus>::new();
    #[cfg(feature = "audio")]
    let mut outputs = std::collections::HashMap::<String, OutputBus>::new();
    #[cfg(not(feature = "audio"))]
    ensure!(
        !settings.audio,
        "Rebuild with the audio feature for playback"
    );
    let can_tune = x.plugin_source.is_some() || tunable(settings.source.kind) || x.rig_if != 0;
    let mut scanner = opts
        .scan
        .map(|r| Scanner::new(r, 0, rate, &tuning, can_tune))
        .transpose()?;
    let mut selected = Vec::new();
    if opts.record.audio.is_some()
        && let Some(i) = settings.recording.vfo
    {
        ensure!(i < tuning.vfos.len(), "Recording VFO unavailable");
    }
    let mut live_record = opts.record == Paths::default();
    recorder.configure(opts.record, rate, settings.recording)?;
    events.send(Event::Started(rate))?;
    if !settings.rigctl.is_empty() || !x.rig_client.is_empty() {
        events.send(Event::Rig(rig.is_some(), client.is_some()))?;
    }
    let mut channels = Vec::<Option<Channel>>::new();
    let mut doppler = None;
    let mut scratch = Vec::new();
    let mut mix = Vec::<Frame>::new();
    let mut capture: Option<crate::archive::Capture> = None;
    let mut shift = crate::monitor::Shift::default();
    let mut trigger: Option<crate::monitor::Trigger> = None;
    let mut replay = crate::replay::Replay::default();
    let mut preview = None::<crate::replay::Preview>;
    let mut planner = crate::schedule::Planner::default();
    let mut recorded_mix = Vec::<Frame>::new();
    let mut silent = Vec::<Frame>::new();
    let mut blank_iq = Vec::<C>::new();
    let mut frame_phase = 0u64;
    let mut buf = vec![C::ZERO; (rate as usize / 100).clamp(64, 32768)];
    let mut fft = Spectrum::new(settings.fft);
    if settings.window != crate::dsp::Window::Hann {
        fft.set_window(settings.window);
    }
    let mut search_fft = None::<Spectrum>;
    let mut floor = crate::scan::Noise::default();
    let mut calls = crate::monitor::Calls::default();
    let mut bank = None::<crate::aviation::Bank>;
    let mut bypassed = false;
    let mut health = Health::default();
    let mut gain_guard = crate::mobile::Gain::default();
    let mut air_gain = crate::mobile::AirGain::default();
    let mut air_active = false;
    let mut gain_fault = false;
    let mut dc = C::ZERO;
    let mut deadline = Instant::now();
    let mut screen = Instant::now();
    let mut map_visible = false;
    let mut skipped_displays = 0u64;
    let mut changed = true;
    'rx: while report.samples < limit {
        let was_paused = paused;
        let old_center = tuning.center;
        let mut old_dial = dial(&tuning, target);
        if connecting.as_ref().is_some_and(|j| j.is_finished()) {
            match connecting.take().unwrap().join() {
                Ok(Ok(c)) => client = c,
                Ok(Err(e)) => events.send(Event::Warning(format!("Rig client failed ({e})")))?,
                Err(_) => events.send(Event::Warning("Rig client failed".into()))?,
            }
            events.send(Event::Rig(rig.is_some(), client.is_some()))?;
        }
        if switching.as_ref().is_some_and(|t| t.is_finished()) {
            match switching
                .take()
                .unwrap()
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Output worker stopped")))
            {
                Ok(next) => primary.replace(next),
                Err(e) => {
                    events.send(Event::Warning(format!("Network outputs unchanged ({e})")))?
                }
            }
            events.send(Event::Primary(Box::new(primary.cfg.clone())))?;
        }
        let mut rtl = None;
        while let Some((id, result)) = streams.poll(rate, &tuning.vfos) {
            notify_stream(id, streams.current(id), result.err())?;
        }
        #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
        if let Some(bg) = &mut background {
            match bg.poll() {
                crate::android_usb::Media::Stop => break 'rx,
                crate::android_usb::Media::Audio(on) => {
                    settings.audio = on;
                    changed = true;
                    deadline = Instant::now();
                    events.send(Event::BackgroundAudio(on))?;
                }
                crate::android_usb::Media::Idle => {}
            }
        }
        for cmd in deferred.drain(..).chain(commands.try_iter()) {
            match cmd {
                Control::Plugins {
                    dsp,
                    modules,
                    return_mode,
                    view_port,
                } => {
                    let result = (|| -> Result<()> {
                        let next = (dsp != active_plugins.0)
                            .then(|| filters.prepare(&dsp, rate))
                            .transpose()?;
                        if let Some(host) = companion.as_mut()
                            && !modules.is_empty()
                            && view_port.is_none()
                            && host.hot_swap()
                        {
                            host.change(
                                &active_plugins.1,
                                &modules,
                                &return_mode,
                                tuning.vfos.len(),
                            )?;
                        } else if active_plugins.1 != modules
                            || active_plugins.2 != return_mode
                            || view_port.is_some()
                        {
                            companion = crate::native::host::Companion::open(
                                &modules,
                                rate,
                                tuning.center,
                                view_port,
                                &return_mode,
                                tuning.vfos.len(),
                            )?;
                        }
                        if let Some(next) = next {
                            filters.commit(next);
                        }
                        active_plugins.0 = dsp;
                        active_plugins.1 = modules;
                        if !companion.as_ref().is_some_and(|host| host.pending()) {
                            active_plugins.2 = if active_plugins.1.is_empty() {
                                String::new()
                            } else {
                                return_mode
                            };
                        }
                        Ok(())
                    })();
                    if let Err(e) = result {
                        events.send(Event::Warning(format!("Plugin update failed ({e:#})")))?;
                    }
                    events.send(Event::Panels(panels(&mut receiver, &filters)))?;
                }
                Control::RigVfo(n) if n <= tuning.vfos.len() => {
                    target = n;
                    old_dial = dial(&tuning, n);
                    if let Some(r) = &mut rig {
                        r.select(n);
                    }
                }
                Control::RigVfo(_) => events.send(Event::Warning("Missing rig VFO".into()))?,
                Control::RigServer(on) => {
                    if on && rig.is_none() {
                        match Rig::bind(&settings.rigctl) {
                            Ok(Some(mut r)) => {
                                r.permissions(x);
                                r.select(target);
                                rig = Some(r);
                            }
                            Ok(None) => {
                                events.send(Event::Warning("Set a rigctl bind address".into()))?
                            }
                            Err(e) => {
                                events.send(Event::Warning(format!("Rig server failed ({e})")))?
                            }
                        }
                    } else if !on && let Some(mut r) = rig.take() {
                        let rec = match x.rig_recorder.checked_sub(1) {
                            Some(i) => recorders.get_mut(i).context("Missing rig recorder")?,
                            None => &mut recorder,
                        };
                        r.disconnect(
                            crate::rig::Target::select(rec, x.rig_meteor, &mut decoders),
                            rate,
                        );
                        paused = false;
                    }
                    events.send(Event::Rig(
                        rig.is_some(),
                        client.is_some() || connecting.is_some(),
                    ))?;
                }
                Control::RigClient(on) => {
                    if !on {
                        client = None;
                        connecting = None;
                    } else if client.is_none() && connecting.is_none() && !x.rig_client.is_empty() {
                        let addr = x.rig_client.clone();
                        connecting =
                            Some(std::thread::spawn(move || crate::rig::Follower::new(&addr)));
                    }
                    events.send(Event::Rig(
                        rig.is_some(),
                        client.is_some() || connecting.is_some(),
                    ))?;
                }
                Control::TextParameter(index, n, text) => {
                    let result = if index == 0 {
                        receiver
                            .as_mut()
                            .and_then(Source::plugin_chain)
                            .context("No source plugin")
                            .and_then(|c| c.set_text(index, n, text))
                    } else {
                        filters.set_text(index, n, text)
                    };
                    if let Err(e) = result {
                        events.send(Event::Warning(e.to_string()))?;
                        events.send(Event::Panels(panels(&mut receiver, &filters)))?;
                    }
                }
                Control::Marker(owner, index, offset) => {
                    if offset.unsigned_abs() <= rate / 2
                        && let Err(e) = filters.move_marker(
                            receiver.as_mut().and_then(|s| s.plugin_chain()),
                            owner,
                            index,
                            offset,
                        )
                    {
                        events.send(Event::Warning(e.to_string()))?;
                    }
                }
                Control::Parameter(index, n, val) => {
                    let result = if index == 0 {
                        receiver
                            .as_mut()
                            .and_then(Source::plugin_chain)
                            .context("No source plugin")
                            .and_then(|c| c.set(index, n, val))
                    } else {
                        filters.set(index, n, val)
                    };
                    if let Err(e) = result {
                        events.send(Event::Warning(e.to_string()))?;
                        events.send(Event::Panels(panels(&mut receiver, &filters)))?;
                    }
                }
                Control::AddRecorder => {
                    if recorders.try_reserve(1).is_ok() {
                        recorders.push(Recorders::default());
                    } else {
                        events.send(Event::Warning(
                            "Insufficient memory for another recorder".into(),
                        ))?;
                    }
                }
                Control::RemoveRecorder(id) => {
                    if (1..=recorders.len()).contains(&id) && id > x.rig_recorder {
                        let mut writer = recorders.remove(id - 1);
                        if let Err(e) = writer.set(Paths::default(), rate) {
                            events.send(Event::Warning(e.to_string()))?;
                        }
                    } else {
                        events.send(Event::Warning(
                            "Cannot remove a reserved recorder or change its number".into(),
                        ))?;
                    }
                }
                Control::SetDecoder(id, profile) => {
                    let result = (|| -> Result<()> {
                        ensure!(
                            x.rig_meteor != Some(id),
                            "Stop before replacing the rigctl decoder"
                        );
                        ensure!(id < usize::MAX, "Invalid decoder slot");
                        let next = if profile.enabled {
                            crate::decoder::Decoder::new(&profile.options(), rate, &tuning)?
                        } else {
                            None
                        };
                        // Construct successfully before discarding any active decoder.
                        decoders.retain(|(i, _)| *i != id);
                        if let Some(d) = next {
                            decoders.push((id, d));
                            decoders.sort_by_key(|(i, _)| *i);
                        }
                        Ok(())
                    })();
                    if let Err(e) = result {
                        events.send(Event::Warning(format!("Decoder {id}: {e:#}")))?;
                    }
                }
                Control::RemoveDecoder(id) => {
                    if id > 0 && x.rig_meteor.is_none_or(|target| id > target) {
                        decoders.retain(|(i, _)| *i != id);
                        for (i, _) in &mut decoders {
                            if *i > id {
                                *i -= 1;
                            }
                        }
                    }
                }
                Control::Recorder(id, job) => {
                    let result = (|| -> Result<()> {
                        ensure!(
                            id > 0
                                && !(x.rig_meteor.is_none()
                                    && x.rig_recorder == id
                                    && !settings.rigctl.is_empty()
                                    && !x.rig_record_dir.is_empty()),
                            "Recorder unavailable or controlled by rigctl"
                        );
                        recorders
                            .get_mut(id - 1)
                            .context("Missing recorder")?
                            .switch(job, rate, tuning.vfos.len())
                    })();
                    if let Err(e) = result {
                        events.send(Event::Warning(format!("{e:#}")))?;
                    }
                }
                Control::Decoder(id, cmd) => {
                    if x.rig_meteor == Some(id) {
                        events.send(Event::Warning("Rigctl controls this decoder".into()))?;
                        continue;
                    }
                    let result = decoders
                        .iter_mut()
                        .find(|(i, _)| *i == id)
                        .context("Missing decoder")
                        .and_then(|(_, d)| d.control(cmd));
                    if let Err(e) = result {
                        events.send(Event::Warning(format!("{e:#}")))?;
                    }
                }
                Control::Spectrum(size, window, fps) => {
                    if !size.is_power_of_two()
                        || !(256..=MAX_FFT).contains(&size)
                        || !(1..=MAX_FPS).contains(&fps)
                    {
                        events.send(Event::Warning("Invalid FFT settings".into()))?;
                        continue;
                    }
                    let resize = settings.fft != size;
                    if resize {
                        fft = Spectrum::new(size);
                        settings.fft = size;
                    }
                    if settings.window != window || resize {
                        fft.set_window(window);
                    }
                    settings.window = window;
                    settings.fft_fps = fps;
                    screen = Instant::now();
                }
                Control::Transport(fmt, z) => {
                    if let Some(src) = receiver.as_mut() {
                        src.transport(fmt, z)?;
                    }
                }
                #[cfg(feature = "audio")]
                Control::SpeakerRate(name, hz) => {
                    if let Some(bus) = outputs.get_mut(&name) {
                        match crate::audio::Speaker::open_for_source(
                            (!settings.source.paced()).then_some(&settings.source),
                            &name,
                            hz,
                        ) {
                            Ok(s) => bus.speaker = Some(s),
                            Err(e) => {
                                events
                                    .send(Event::Warning(format!("Output rate unchanged: {e}")))?;
                                events.send(Event::SpeakerRate(
                                    name.clone(),
                                    speaker_rates.get(&name).copied(),
                                ))?;
                                continue;
                            }
                        }
                    }
                    changed = true;
                    if let Some(rate) = hz {
                        speaker_rates.insert(name, rate);
                    } else {
                        speaker_rates.remove(&name);
                    }
                }
                Control::Primary(cfg) => {
                    if switching.is_none() {
                        let old = primary.cfg.clone();
                        switching = Some(thread::spawn(move || cfg.prepare(Some(&old))));
                    } else {
                        events
                            .send(Event::Warning("An output change is already pending".into()))?;
                    }
                }
                Control::Stream(id, None) => {
                    streams.stop(id);
                    notify_stream(id, None, None)?;
                }
                Control::Stream(id, Some(route)) => {
                    match streams.change(id, route, rate, &tuning.vfos) {
                        Ok(true) => notify_stream(id, streams.current(id), None)?,
                        Ok(false) => {}
                        Err(e) => notify_stream(id, streams.current(id), Some(e))?,
                    }
                }
                Control::Begin => {}
                Control::Action(action) => {
                    if let Some(src) = receiver.as_mut() {
                        src.action(action)?;
                    }
                }
                Control::AircraftView(shown) => {
                    map_visible = shown;
                    screen = Instant::now();
                }
                Control::Stop => break 'rx,
                Control::Tune(t) => {
                    ensure!(t.vfos.len() >= MIN_VFOS, "Invalid VFO count");
                    if let Err(e) = t.validate_widths() {
                        events.send(Event::Warning(e.to_string()))?;
                        continue;
                    }
                    if let Some(scan) = &scanner
                        && (t.center != tuning.center
                            || t.vfos.len() != tuning.vfos.len()
                            || t.vfos[scan.index].offset != tuning.vfos[scan.index].offset
                            || t.vfos[scan.index].mode != tuning.vfos[scan.index].mode
                            || t.vfos[scan.index].bandwidth != tuning.vfos[scan.index].bandwidth
                            || t.vfos[scan.index].dcs != tuning.vfos[scan.index].dcs
                            || t.vfos[scan.index].ctcss != tuning.vfos[scan.index].ctcss)
                    {
                        scanner = None;
                        events.send(Event::ScanStopped)?;
                    }
                    tuning = t;
                    changed = true;
                }
                Control::Doppler(track) => doppler = track,
                Control::SigMf(path) => {
                    if let Some(previous) = capture.take()
                        && let Err(e) = previous.finish()
                    {
                        events.send(Event::Warning(format!("Finalize SigMF: {e}")))?;
                    }
                    if let Some(p) = path {
                        match crate::archive::Capture::create(&p, tuning.center, rate) {
                            Ok(c) => capture = Some(c),
                            Err(e) => events.send(Event::Warning(format!("SigMF: {e}")))?,
                        }
                    }
                }
                Control::MarkRecording => {
                    let note = recorder
                        .mark()
                        .map_or_else(|e| e.to_string(), |_| "Recording marker saved".to_string());
                    events.send(Event::Warning(note))?;
                }
                Control::ReplayCall | Control::ReplayAt(_) => {
                    let now = report.samples * 1000 / u64::from(rate);
                    let found = if let Control::ReplayAt(stamp) = cmd {
                        calls.select(stamp, now, shift.available())
                    } else {
                        calls.latest(now, shift.available())
                    };
                    if let Some((ms, len)) = found {
                        preview = None;
                        shift.seek(ms, false);
                        shift.stop_after = Some(len * u64::from(AUDIO_RATE) / 1000);
                    } else {
                        events.send(Event::Warning("No complete transmission in replay. Enable squelch on the first channel.".into()))?;
                    }
                }
                Control::ReplayReport(stamp) => {
                    if let Some(ms) = crate::monitor::report_delay(
                        report.samples * 1000 / u64::from(rate),
                        stamp,
                        shift.available(),
                    ) {
                        preview = None;
                        shift.seek(ms, false);
                    } else {
                        events.send(Event::Warning("Report outside buffered audio".into()))?;
                    }
                }
                Control::Shift(ms, paused) => {
                    shift.seek_output(&mut preview, ms, paused);
                }
                Control::TuneHistory(index, hz, ms) => {
                    let delay = ms.min(replay.available_ms(rate));
                    if delay < 25 {
                        events.send(Event::Warning(
                            "Wait for I/Q history or choose an earlier time".into(),
                        ))?;
                    } else {
                        match crate::replay::Preview::new(index, hz, &tuning, rate, frame_phase) {
                            Ok(p) => {
                                preview = Some(p);
                                shift.seek(delay, false);
                            }
                            Err(e) => events.send(Event::Warning(e.to_string()))?,
                        }
                    }
                }
                Control::Trigger(gate) => {
                    match gate.map(crate::monitor::Trigger::new).transpose() {
                        Ok(t) => trigger = t,
                        Err(e) => events.send(Event::Warning(e.to_string()))?,
                    }
                }
                Control::Replay(cfg) => {
                    if let Err(e) = replay.configure(cfg, rate) {
                        events.send(Event::Warning(e.to_string()))?;
                    } else {
                        preview = None;
                        shift.clear(cfg.seconds);
                        calls = Default::default();
                    }
                }
                #[cfg(any(test, target_os = "ios"))]
                Control::SaveCapturedIq(path, window) => {
                    // The UI may still show the previous scan step. Name the clip
                    // from the tuning that actually supplied the buffered samples.
                    let path = crate::ipad::iq_history_path(
                        &path,
                        &tuning,
                        chrono::Utc::now().timestamp_millis(),
                    );
                    if tuning.center != old_center {
                        events.send(Event::ReplaySaved(Err(
                            "Wait for samples at the new center.".into(),
                        )))?;
                    } else if let Err(e) = replay.export(true, rate, path, window) {
                        events.send(Event::ReplaySaved(Err(e.to_string())))?;
                    }
                }
                Control::SaveReplay(iq, path) => {
                    if let Err(e) = replay.export(iq, rate, path, Default::default()) {
                        events.send(Event::ReplaySaved(Err(e.to_string())))?;
                    }
                }
                Control::SaveExcerpt(iq, path, window) => {
                    if let Err(e) = replay.export(iq, rate, path, window) {
                        events.send(Event::ReplaySaved(Err(e.to_string())))?;
                    }
                }
                Control::Schedule(jobs, dir) => {
                    if let Err(e) = planner.configure(jobs, dir, rate) {
                        events.send(Event::Warning(e.to_string()))?;
                    }
                }
                Control::Record(paths, opts) => {
                    let result = if paths.audio.is_some()
                        && opts.vfo.is_some_and(|i| i >= tuning.vfos.len())
                    {
                        Err(anyhow::anyhow!("Recording VFO unavailable"))
                    } else {
                        recorder.configure(paths, rate, opts)
                    };
                    if let Err(e) = result {
                        events.send(Event::Warning(format!("{e:#}")))?;
                    } else {
                        live_record = true;
                        if x.rig_meteor.is_none()
                            && x.rig_recorder == 0
                            && let Some(r) = &mut rig
                        {
                            r.detach_recorder();
                        }
                    }
                    events.send(Event::Recording(recorder.paths().clone()))?;
                }
                Control::Hardware(cfg) | Control::Rtl(cfg) => rtl = Some(cfg),
                Control::Weather(index) => {
                    scanner = match Scanner::weather(index, rate, &tuning, can_tune) {
                        Ok(s) => Some(s),
                        Err(e) => {
                            events.send(Event::Warning(e.to_string()))?;
                            events.send(Event::ScanStopped)?;
                            None
                        }
                    }
                }
                Control::Hold(h) => {
                    if let Some(s) = &mut scanner {
                        s.hold(h)
                    }
                }
                Control::Lockouts(list) => {
                    if let Some(s) = &mut scanner
                        && !s.exclude(list)
                    {
                        scanner = None;
                        events.send(Event::ScanStopped)?;
                        events.send(Event::Warning("All scan channels excluded".into()))?;
                    }
                }
                Control::ScanList(items, threshold, adaptive) => {
                    scanner = match Scanner::bookmarks(
                        items, threshold, adaptive, rate, &tuning, can_tune,
                    ) {
                        Ok(scan) => Some(scan),
                        Err(e) => {
                            events.send(Event::Warning(e.to_string()))?;
                            events.send(Event::ScanStopped)?;
                            None
                        }
                    }
                }
                Control::Scan(plan) => {
                    scanner = match plan {
                        Some((index, range)) => {
                            match Scanner::new(range, index, rate, &tuning, can_tune) {
                                Ok(scan) => Some(scan),
                                Err(e) => {
                                    events.send(Event::Warning(e.to_string()))?;
                                    events.send(Event::ScanStopped)?;
                                    None
                                }
                            }
                        }
                        None => None,
                    }
                }
                Control::ScanVolume(volume) => {
                    if let Some(scan) = &scanner
                        && (0.0..=1.).contains(&volume)
                    {
                        let v = &mut tuning.vfos[scan.index];
                        v.volume = volume;
                        v.muted = volume == 0.;
                        changed = true;
                    }
                }
                Control::ScanThreshold(level) => {
                    if let Some(s) = &mut scanner {
                        s.threshold(level);
                    }
                }
                Control::Direction(reverse) => {
                    if let Some(s) = &mut scanner {
                        s.direction(reverse);
                    }
                }
                Control::Skip => {
                    if let Some(s) = &mut scanner {
                        s.skip();
                    }
                }
                #[cfg(feature = "audio")]
                Control::Playback(enabled) => {
                    #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
                    if let Some(bg) = &background {
                        bg.audio(enabled);
                    }
                    settings.audio = enabled;
                    changed = true;
                    deadline = Instant::now();
                }
            }
        }
        let mut followed = false;
        if target > tuning.vfos.len() {
            target = 0;
            old_dial = tuning.center;
        }
        if let Some(c) = &client {
            match c.latest() {
                Ok(Some(freq)) if old_dial == dial(&tuning, target) && old_dial != freq => {
                    if target == 0 {
                        tuning.center = freq;
                        followed = true;
                    } else {
                        followed = select_frequency(&mut tuning, target - 1, freq, rate, can_tune);
                    }
                    if followed {
                        changed = true;
                        events.send(Event::Remote(tuning.clone()))?;
                    }
                }
                Err(e) => {
                    client = None;
                    events.send(Event::Rig(rig.is_some(), false))?;
                    events.send(Event::Warning(e.to_string()))?;
                }
                _ => {}
            }
        }
        if let Some(rig) = &mut rig
            && rig.poll(
                &mut tuning,
                rate,
                can_tune,
                crate::rig::Target::select(
                    match x.rig_recorder.checked_sub(1) {
                        Some(i) => recorders.get_mut(i).context("Missing rig recorder")?,
                        None => &mut recorder,
                    },
                    x.rig_meteor,
                    &mut decoders,
                ),
                &x.rig_record_dir,
                &mut paused,
            )
        {
            if scanner.take().is_some() {
                events.send(Event::ScanStopped)?;
            }
            events.send(Event::Remote(tuning.clone()))?;
            changed = true;
        }
        if let Some(scan) = &mut scanner
            && scan.pending
        {
            if scan.tune(&mut tuning, rate) {
                events.send(Event::Remote(tuning.clone()))?;
                if scan.done() {
                    scanner = None;
                    events.send(Event::ScanStopped)?;
                }
                changed = true;
            } else {
                scanner = None;
                events.send(Event::ScanStopped)?;
                events.send(Event::Warning("Scan channel outside the capture".into()))?;
            }
        }
        if let Some(saved) = replay.result(false) {
            events.send(Event::ReplaySaved(
                saved.map_err(|e| format!("Replay failed ({e:#})")),
            ))?;
        }
        match planner.tick(
            chrono::Utc::now().timestamp(),
            &mut tuning,
            rate,
            can_tune,
            paused
                || scanner.is_some()
                || recorder.active()
                || recorders.iter().any(Recorders::active),
            x,
        ) {
            Ok((tuned, notices)) => {
                if tuned {
                    changed = true;
                    events.send(Event::Remote(tuning.clone()))?;
                }
                for msg in notices {
                    events.send(Event::Warning(msg))?;
                }
            }
            Err(e) => events.send(Event::Warning(format!("Schedule error ({e:#})")))?,
        }
        if !followed
            && old_dial != dial(&tuning, target)
            && let Some(client) = &client
        {
            client.tune(dial(&tuning, target));
        }
        if paused && let Some(cfg) = &rtl {
            source_config = cfg.clone();
        }
        if was_paused != paused {
            events.send(Event::RigPower(!paused))?;
        }
        if paused {
            // Files retain their position. Release live inputs while control and recording
            // state stay with this session, even after the rig client disconnects.
            if !settings.source.paced() || x.plugin_source.is_some() {
                receiver.take();
            }
            thread::sleep(Duration::from_millis(10));
            deadline = Instant::now();
            continue;
        }
        let reopened = receiver.is_none();
        if was_paused {
            iq_tap = None;
            dc = C::ZERO;
            channels.clear();
            fft.reset();
            if let Some(spec) = &mut search_fft {
                spec.reset();
            }
            floor = Default::default();
            changed = true;
        }
        if reopened {
            source_config.center = physical(tuning.center)?;
            source_config.remote_setup = false;
            let front =
                crate::frontend::Front::new(open(&source_config)?, x.decimate, x.converter)?;
            ensure!(
                front.rate() == rate,
                "Input rate changed while stopped. Restart reception."
            );
            receiver = Some(front);
            changed = true;
            rtl = None;
            events.send(Event::Panels(panels(&mut receiver, &filters)))?;
        }
        let src = receiver.as_mut().context("Receiver unavailable")?;
        if old_center != tuning.center || reopened {
            if preview.is_some() {
                shift.seek_output(&mut preview, 0, false);
            }
            replay.retuned();
            calls = Default::default();
            if !reopened && x.rig_if == 0 {
                src.tune(tuning.center)?;
            }
            iq_tap = None;
            dc = C::ZERO;
            channels.clear();
            fft.reset();
            if let Some(spec) = &mut search_fft {
                spec.reset();
            }
            floor = Default::default();
        }
        if reopened || rtl.is_some() || old_center != tuning.center || scanner.is_some() {
            // Retuning or starting a scan must not inherit a strong station's
            // temporary gain limit. An explicit user change always wins.
            if (gain_guard.setting().is_some() || air_gain.setting().is_some())
                && !reopened
                && rtl.is_none()
            {
                let mut auto = source_config.clone();
                auto.center = tuning.center;
                src.configure_hardware(&auto)?;
            }
            gain_guard = Default::default();
            air_gain = Default::default();
            air_active = false;
            gain_fault = false;
        }
        if let Some(mut cfg) = rtl {
            cfg.center = if x.rig_if > 0 {
                x.rig_if
            } else {
                tuning.center
            };
            if let Err(error) = src.configure_hardware(&cfg) {
                source_config.center = cfg.center;
                src.configure_hardware(&source_config)
                    .context("Restoring receiver settings after rejected change")?;
                events.send(Event::HardwareRestored(Box::new(source_config.clone())))?;
                events.send(Event::Warning(format!(
                    "Receiver rejected setting ({error:#})"
                )))?;
            } else {
                source_config = cfg;
            }
        }
        if changed {
            if trigger
                .as_ref()
                .is_some_and(|g| tuning.vfos.get(g.index()).is_none_or(|v| v.disabled))
            {
                trigger = None;
                events.send(Event::Warning(
                    "Signal trigger disarmed because the channel is unavailable".into(),
                ))?;
            }
            ensure!(
                decoders.iter().all(|(_, d)| d.index < tuning.vfos.len())
                    && recorders
                        .iter()
                        .all(|r| r.selected().is_none_or(|i| i < tuning.vfos.len())),
                "Decoder channel removed"
            );
            streams
                .active
                .retain(|&id, ch| match ch.tune(rate, &tuning.vfos) {
                    Ok(()) => true,
                    Err(e) => {
                        let _ = notify_stream(id, None, Some(e));
                        false
                    }
                });
            if let Some(p) = &mut presence {
                p.update(&tuning);
            }
            if let Some(i) = x.iq_vfo {
                let off = tuning
                    .vfos
                    .get(i - 1)
                    .context("I/Q channel was removed")?
                    .offset;
                if iq_tap.as_ref().is_none_or(|t| t.offset != off) {
                    iq_tap = Some(crate::dsp::Tap::new(rate, x.iq_rate, off)?);
                }
            }
            #[cfg(feature = "audio")]
            {
                use crate::dsp::Route;
                wide.clear();
                outputs.retain(|name, _| {
                    settings.audio
                        && tuning
                            .vfos
                            .iter()
                            .any(|v| !v.disabled && v.route != Route::Silent && v.output == *name)
                });
                ports.retain(|id, _| {
                    settings.audio
                        && x.portaudio
                        && tuning.vfos.iter().any(|v| {
                            !v.disabled
                                && v.route != Route::Silent
                                && v.port_device.or(x.portaudio_device) == *id
                        })
                });
                if settings.audio && x.portaudio {
                    for v in tuning
                        .vfos
                        .iter()
                        .filter(|v| !v.disabled && v.route != Route::Silent)
                    {
                        let id = v.port_device.or(x.portaudio_device);
                        if let std::collections::hash_map::Entry::Vacant(slot) = ports.entry(id) {
                            let hz = *speaker_rates
                                .get(&format!("portaudio:{id:?}"))
                                .unwrap_or(&x.portaudio_rate);
                            slot.insert((crate::native::playback::Port::open(id, hz)?, vec![]));
                        }
                    }
                }
                if settings.audio && !x.portaudio {
                    for v in &tuning.vfos {
                        if v.disabled || v.route == Route::Silent || outputs.contains_key(&v.output)
                        {
                            continue;
                        }
                        let speaker = match crate::audio::Speaker::open_for_source(
                            (!settings.source.paced()).then_some(&settings.source),
                            &v.output,
                            speaker_rates.get(&v.output).copied(),
                        ) {
                            Ok(s) => Some(s),
                            Err(e) => {
                                events.send(Event::Warning(format!("Audio disabled ({e:#})")))?;
                                None
                            }
                        };
                        outputs.insert(
                            v.output.clone(),
                            OutputBus {
                                speaker,
                                frames: Vec::new(),
                            },
                        );
                    }
                }
            }
            #[cfg(feature = "audio")]
            for v in &mut tuning.vfos {
                let id = v.port_device.or(x.portaudio_device);
                let hz = if x.portaudio {
                    speaker_rates
                        .get(&format!("portaudio:{id:?}"))
                        .copied()
                        .unwrap_or(x.portaudio_rate)
                } else {
                    outputs
                        .get(&v.output)
                        .and_then(|b| b.speaker.as_ref())
                        .map(|s| s.monitor_rate())
                        .or_else(|| speaker_rates.get(&v.output).copied())
                        .unwrap_or(AUDIO_RATE)
                };
                v.match_monitor(hz);
            }
            for v in &mut tuning.vfos {
                v.air_voice = x.air_voice && v.mode == crate::dsp::Mode::AM;
            }
            if !x.monitor_group.trim().is_empty() {
                ensure!(
                    tuning.vfos.len() == 1
                        && !tuning.vfos[0].disabled
                        && decoders.is_empty()
                        && scanner.is_none()
                        && trigger.is_none(),
                    "Groups require one enabled channel with scanning, decoders and recording triggers off"
                );
                bank = Some(crate::aviation::Bank::new(
                    x,
                    &tuning.vfos[0],
                    tuning.center,
                    rate,
                    frame_phase,
                )?);
            }
            channels.resize_with(tuning.vfos.len(), || None);
            for (slot, cfg) in channels.iter_mut().zip(&tuning.vfos) {
                if cfg.disabled {
                    *slot = None;
                } else if let Some(ch) = slot {
                    ch.update(cfg, rate);
                } else {
                    *slot = Some(Channel::with_phase(cfg, rate, frame_phase));
                }
            }
            changed = false;
        }
        let chunk = rate.div_ceil(settings.fft_fps.max(100)).max(64) as usize;
        let size = (limit - report.samples).min(buf.len().min(chunk) as u64) as usize;
        let before_read = Instant::now();
        let protect = scanner.is_none()
            && x.rig_if == 0
            && x.plugin_source.is_none()
            && crate::mobile::enabled(&source_config);
        // A gain trial must never disturb a second voice channel or a scan.
        let air = if protect && !gain_fault && tuning.vfos.len() == 1 && decoders.len() == 1 {
            decoders[0].1.air_metrics()
        } else {
            None
        };
        let mut update = None;
        if air_active != air.is_some() {
            if (gain_guard.setting().is_some() || air_gain.setting().is_some())
                && crate::mobile::enabled(&source_config)
            {
                update = Some(None);
            }
            air_gain = Default::default();
            gain_guard = Default::default();
            air_active = air.is_some();
        }
        let n = src
            .read_observed(&mut buf[..size], |raw| {
                if protect && update.is_none() {
                    update = if let Some(metrics) = air {
                        air_gain.observe(source_config.rate, raw, metrics)
                    } else if gain_fault {
                        None
                    } else {
                        gain_guard.observe(source_config.rate, raw)
                    };
                }
            })
            .context("Reading I/Q");
        let elapsed = before_read.elapsed().as_millis() as u64;
        health.read_time(elapsed);
        let lost = src.lost_samples();
        if lost > health.lost_iq
            || n.is_err()
            || (elapsed >= 250 && source_config.kind == Input::Rtl)
        {
            let delta = lost.saturating_sub(health.lost_iq);
            calls = Default::default();
            for writer in std::iter::once(&mut recorder).chain(recorders.iter_mut()) {
                if let Err(e) = writer.gap(delta, if n.is_err() { 0 } else { elapsed }) {
                    events.send(Event::Warning(format!("Cannot mark missing I/Q: {e}")))?;
                }
            }
        }
        health.lost_iq = lost;
        let n = n?;
        if let Some(info) = src.spy_info() {
            events.send(Event::Spy(info))?;
        }
        if let Some(menu) = src.menu() {
            events.send(Event::Menu(menu))?;
        }
        if n == 0 {
            break;
        }
        let iq = &mut buf[..n];
        for x in &mut *iq {
            if !x.re.is_finite() || !x.im.is_finite() || x.norm_sqr() > 1e12 {
                *x = C::ZERO;
            }
            health.clipped += u64::from(x.re.abs() >= 0.99 || x.im.abs() >= 0.99);
            if tuning.swap {
                std::mem::swap(&mut x.re, &mut x.im);
            }
            if tuning.dc_block {
                dc += (*x - dc) * (125. / rate as f32);
                *x -= dc;
            }
        }
        if let Some(gain) = update {
            let mut adjusted = source_config.clone();
            adjusted.center = tuning.center;
            adjusted.gain = gain;
            if let Err(error) = src.configure_hardware(&adjusted) {
                adjusted.gain = None;
                src.configure_hardware(&adjusted)
                    .context("Restoring automatic gain")?;
                gain_guard.suspend();
                air_gain = Default::default();
                gain_fault = true;
                events.send(Event::Warning(format!(
                    "USB gain adjustment failed ({error:#})"
                )))?;
            }
        }
        health.auto_gain = if air_active {
            air_gain.setting()
        } else {
            gain_guard.setting()
        };
        filters.process(iq, tuning.center)?;
        if let Some(host) = &mut companion {
            if let Some(update) = host.update_result() {
                match update {
                    Ok(mode) => active_plugins.2 = mode,
                    Err((old, msg)) => {
                        active_plugins.1 = old;
                        events.send(Event::Warning(msg))?;
                    }
                }
            }
            let updating = host.pending();
            let result = host.push(iq).and_then(|full| {
                for (target, b) in &mut host.bridges {
                    let offset = if *target == 0 {
                        0
                    } else {
                        tuning
                            .vfos
                            .get(*target - 1)
                            .context("Return VFO removed")?
                            .offset
                    };
                    if let Err(err) = b.advance(tuning.center, offset)
                        && !updating
                    {
                        events.send(Event::Warning(err.to_string()))?;
                    }
                    if *target == 0 {
                        b.iq(iq);
                    }
                }
                Ok(full)
            });
            match result {
                Ok(true) => events.send(Event::Warning("SDR++ plugin queue full".into()))?,
                Ok(false) => {}
                Err(e) => {
                    lost_returns = host.bridges.iter().map(|(id, _)| *id).collect();
                    companion = None;
                    active_plugins.1.clear();
                    events.send(Event::Warning(e.to_string()))?;
                }
            }
        }
        // ADS-B and UAT replace the channel's audio with silence. A
        // single decoder can go straight to its own independent I/Q tap.
        let aircraft = decoders.len() == 1
            && decoders[0].1.aircraft()
            && tuning.vfos.len() == 1
            && scanner.is_none()
            && trigger.is_none()
            && !tuning.vfos[0].auto_squelch
            && !tuning.vfos[0].raw_rate_lock
            && tuning.vfos[0].squelch <= -120.;
        fft.feed(iq);
        // One optional Hann spectrum for all noise gates and the range scanner.
        let automatic = tuning.vfos.iter().any(|v| v.auto_squelch && !v.disabled);
        let measure = automatic || scanner.as_ref().is_some_and(|s| s.adaptive());
        if measure || scanner.as_ref().is_some_and(|s| s.uses_fft()) {
            let spec = search_fft.get_or_insert_with(|| Spectrum::new(4096));
            spec.feed(iq);
            if measure && spec.ready() && floor.due(n, rate) {
                floor.observe(spec.bins());
            }
            if automatic {
                floor.guard_block(iq, rate);
            } else {
                floor.clear_guard();
            }
        } else if search_fft.take().is_some() {
            floor = Default::default();
        }
        if let Some(s) = &mut scanner
            && s.adaptive()
        {
            s.learn(floor.threshold(tuning.vfos[s.index].bandwidth, rate));
        }
        let block_phase = frame_phase;
        let ticks = frame_phase + n as u64 * AUDIO_RATE as u64;
        let due = (ticks / rate as u64) as usize;
        frame_phase = ticks % rate as u64;
        mix.clear();
        mix.resize(due, [0.; 2]);
        recorded_mix.clear();
        recorded_mix.resize(due, [0.; 2]);
        silent.resize(due, [0.; 2]);
        #[cfg(feature = "audio")]
        for bus in wide.values_mut() {
            bus.begin();
        }
        #[cfg(feature = "audio")]
        for (_, frames) in ports.values_mut() {
            frames.clear();
            frames.resize(due, [0.; 2]);
        }
        #[cfg(feature = "audio")]
        for bus in outputs.values_mut() {
            bus.frames.clear();
            bus.frames.resize(due, [0.; 2]);
        }
        let ready_for_recording = |companion: &Option<crate::native::host::Companion>,
                                   channel: Option<usize>| {
            active_plugins.2.trim().is_empty()
                || if let Some(host) = companion {
                    host.bridges
                        .iter()
                        .all(|(id, b)| !blocks_recording(*id, channel, b.buffering()))
                } else {
                    lost_returns
                        .iter()
                        .all(|&id| !blocks_recording(id, channel, true))
                }
        };
        // A missing audio return cannot affect an unrelated baseband file.
        let record_iq: &[C] = if !active_plugins.2.split(',').any(|s| s.trim() == "iq")
            || companion.as_ref().is_some_and(|host| {
                host.bridges
                    .iter()
                    .any(|(id, b)| *id == 0 && !b.buffering())
            }) {
            iq
        } else {
            blank_iq.resize(iq.len(), C::ZERO);
            &blank_iq
        };
        let record_vfo = recorder.selected();
        ensure!(
            record_vfo.is_none_or(|i| i < channels.len()),
            "Recording VFO unavailable"
        );
        for (i, ch) in channels.iter_mut().enumerate() {
            let Some(ch) = ch else {
                for writer in recorders.iter_mut().filter(|r| r.selected() == Some(i)) {
                    writer.write(record_iq, &silent)?;
                }
                if record_vfo == Some(i) {
                    selected.clear();
                    selected.resize(due, [0.; 2]);
                }
                continue;
            };
            let delta = doppler
                .filter(|(id, _)| *id == i)
                .map_or(0, |(_, hz)| hz.clamp(-100000, 100000));
            ch.doppler(delta);
            if tuning.vfos[i].auto_squelch {
                ch.threshold(floor.threshold(tuning.vfos[i].bandwidth, rate));
            }
            if let Some(b) = &mut bank {
                b.process(iq, &mut scratch, due, &floor, rate);
                ch.monitor_level = Some(b.level());
            } else if aircraft && i == decoders[0].1.index {
                bypassed = true;
                scratch.clear();
                scratch.resize(due, [0.; 2]);
            } else {
                if i == 0 && std::mem::take(&mut bypassed) {
                    *ch = Channel::with_phase(&tuning.vfos[i], rate, block_phase);
                }
                ch.process(iq, &mut scratch);
            }
            ensure!(
                scratch.len() == due,
                "Channel audio clock lost synchronization"
            );
            for (id, d) in &mut decoders {
                if i == d.index {
                    d.doppler(delta);
                }
                if i == d.index
                    && let Some(update) =
                        d.process(iq, &tuning.vfos[i], tuning.center, &mut scratch)?
                {
                    publish_report(
                        *id,
                        i,
                        update,
                        (report.samples + n as u64) * 1000 / u64::from(rate),
                    );
                }
            }
            if aircraft {
                ch.monitor_level = decoders[0].1.signal_level();
            }
            if let Some(host) = &mut companion {
                for (target, bridge) in &mut host.bridges {
                    if *target == i + 1 {
                        bridge.audio(&mut scratch);
                    }
                }
            }
            let available = ready_for_recording(&companion, Some(i));
            if let Some(gate) = &mut trigger
                && gate.index() == i
            {
                let hz = tuning
                    .center
                    .saturating_add_signed(tuning.vfos[i].offset as i64);
                if let Err(e) =
                    gate.feed(hz, ch.level(), if available { &scratch } else { &silent })
                {
                    trigger = None;
                    events.send(Event::Warning(format!("Trigger stopped: {e}")))?;
                }
            }
            if let Err(e) = planner.write(
                i,
                &tuning,
                record_iq,
                if available { &scratch } else { &silent },
                rate,
            ) {
                events.send(Event::Warning(format!(
                    "Scheduled recording stopped ({e:#})"
                )))?;
            }
            for r in recorders.iter_mut().filter(|r| r.selected() == Some(i)) {
                r.write(record_iq, if available { &scratch } else { &silent })?;
            }
            filters.audio(
                &mut scratch,
                i + 1,
                tuning
                    .center
                    .saturating_add_signed(tuning.vfos[i].offset as i64),
            )?;
            let mut failed = None;
            for (&id, ch) in streams.active.iter_mut().filter(|(_, ch)| ch.index == i) {
                match ch.send(iq, &scratch, x.udp_packet) {
                    Ok(true) => events.send(Event::Warning(format!(
                        "VFO {} TCP output queue full",
                        i + 1
                    )))?,
                    Ok(false) => {}
                    Err(e) => {
                        notify_stream(id, None, Some(e))?;
                        failed.get_or_insert_with(Vec::new).push(id);
                    }
                }
            }
            for id in failed.into_iter().flatten() {
                streams.stop(id);
            }
            if record_vfo == Some(i) {
                selected.clone_from(if available { &scratch } else { &silent });
            }
            #[cfg(feature = "audio")]
            {
                let v = &tuning.vfos[i];
                if let Some(frames) = if x.portaudio {
                    ports
                        .get_mut(&v.port_device.or(x.portaudio_device))
                        .map(|(_, frames)| frames)
                } else {
                    outputs.get_mut(&v.output).map(|bus| &mut bus.frames)
                } {
                    if v.raw_rate_lock
                        && v.mode == crate::dsp::Mode::RAW
                        && v.bandwidth > AUDIO_RATE
                        && v.in_capture(rate)
                        && v.route != crate::dsp::Route::Silent
                    {
                        let key = if x.portaudio {
                            format!("portaudio:{:?}", v.port_device.or(x.portaudio_device))
                        } else {
                            v.output.clone()
                        };
                        if let std::collections::hash_map::Entry::Vacant(slot) =
                            wide.entry(key.clone())
                        {
                            slot.insert(crate::dsp::WideBus::new(v.bandwidth)?);
                        }
                        ch.monitor_level = Some(wide.get_mut(&key).unwrap().add(
                            i,
                            ch.monitor_vfo(),
                            rate,
                            iq,
                        )?);
                    } else {
                        for (a, &b) in frames.iter_mut().zip(&scratch) {
                            let frame = v.route.apply(b);
                            a[0] += frame[0];
                            a[1] += frame[1];
                        }
                    }
                }
            }
            if tuning.vfos[i].auxiliary {
                continue;
            }
            add_record_channel(&mut recorded_mix, &scratch, available);
            for (a, b) in mix.iter_mut().zip(&scratch) {
                a[0] += b[0];
                a[1] += b[1];
            }
        }
        for x in mix.iter_mut().chain(&mut recorded_mix).flatten() {
            *x = x.clamp(-1., 1.);
        }
        report.samples += n as u64;
        report.frames += mix.len() as u64;
        if let Some(scan) = &mut scanner
            && let Some(ch) = &channels[scan.index]
        {
            let v = &tuning.vfos[scan.index];
            let open = v.mode != crate::dsp::Mode::NFM
                || (crate::filters::tone_passes(v.ctcss, ch.tone()) && ch.dcs_open());
            if let Some(o) = scan.sample(n, ch.level(), open, rate, report.samples) {
                let _ = events.send(Event::Occupancy(o));
            }
            scan.observe(n, ch.level(), open);
            if scan.wants_fft()
                && let Some(search_fft) = &mut search_fft
                && search_fft.ready()
            {
                scan.search(&search_fft.bins(), &tuning, rate);
            }
        }
        for r in recorders.iter_mut().filter(|r| r.selected().is_none()) {
            r.write(record_iq, &recorded_mix)?;
        }
        if capture.as_ref().is_some_and(|c| c.hz != tuning.center) {
            if let Some(c) = capture.take() {
                c.finish()?;
            }
            events.send(Event::Warning("Stopped SigMF on retune".into()))?;
        }
        if let Some(c) = &mut capture
            && let Err(e) = c.write(record_iq)
        {
            capture = None;
            events.send(Event::Warning(format!("SigMF stopped: {e}")))?;
        }
        if !shift.pause
            && let Some(player) = preview.as_mut()
            && !tuning
                .vfos
                .get(player.index)
                .is_some_and(|v| player.process(&replay, v, rate, shift.delay_ms, n, &floor))
        {
            shift.seek_output(&mut preview, 0, false);
            events.send(Event::Warning(
                "I/Q history expired. Returned to live audio.".into(),
            ))?;
        }
        replay.push(&recorded_mix, record_iq);
        let record_audio: &[Frame] = if record_vfo.is_some() {
            &selected
        } else {
            &recorded_mix
        };
        if let Err(e) = recorder.write(record_iq, record_audio) {
            if !live_record {
                return Err(e);
            }
            let stopped = recorder.set(Paths::default(), rate);
            if x.rig_meteor.is_none()
                && x.rig_recorder == 0
                && let Some(r) = &mut rig
            {
                r.detach_recorder();
            }
            events.send(Event::Recording(recorder.paths().clone()))?;
            events.send(Event::Warning(format!("Recording stopped: {e:#}")))?;
            if let Err(e) = stopped {
                events.send(Event::Warning(format!("{e:#}")))?;
            }
        }
        let crate::stream::Outputs {
            audio: tcp_audio,
            iq: tcp_iq,
            udp_audio,
            udp_iq,
            rate: net_rate,
            cfg: network_cfg,
        } = &mut primary;
        let network_audio = if tcp_audio.is_some() || udp_audio.is_some() {
            net_rate.convert(&mix)
        } else {
            &mix
        };
        if !network_audio.is_empty() && tcp_audio.as_mut().is_some_and(|s| s.audio(network_audio)) {
            events.send(Event::Warning(
                "TCP audio queue full, dropping blocks".into(),
            ))?;
        }
        let wire_iq: &[C] = if let Some(tap) = &mut iq_tap {
            tap.process(iq, &mut exported);
            &exported
        } else {
            iq
        };
        if tcp_iq.as_mut().is_some_and(|s| s.iq(wire_iq)) {
            events.send(Event::Warning("TCP I/Q queue full, dropping blocks".into()))?;
        }
        if let Some(sink) = udp_audio {
            sink.send(
                network_audio.iter().copied(),
                network_cfg.udp_audio_format,
                network_cfg.udp_mono,
                network_cfg.udp_packet,
            )?;
        }
        if let Some(sink) = udp_iq {
            sink.send(
                wire_iq.iter().map(|z| [z.re, z.im]),
                network_cfg.udp_iq_format,
                false,
                network_cfg.udp_packet,
            )?;
        }
        #[cfg(feature = "audio")]
        for (id, (p, port_frames)) in &mut ports {
            for x in port_frames.iter_mut().flatten() {
                *x = x.clamp(-1., 1.);
            }
            if let Some(w) = wide.get_mut(&format!("portaudio:{id:?}")) {
                let hz = w.rate;
                let data = w.finish(port_frames);
                let delayed = shift.feed(&format!("portaudio:{id:?}"), hz, data);
                p.write(delayed.as_deref().unwrap_or(data), true)?;
            } else {
                let delayed = shift.feed(&format!("portaudio:{id:?}"), AUDIO_RATE, port_frames);
                let prior = preview.as_ref().filter(|p| {
                    !shift.pause
                        && tuning
                            .vfos
                            .get(p.index)
                            .is_some_and(|v| v.port_device.or(x.portaudio_device) == *id)
                });
                p.write(
                    prior.map_or_else(|| delayed.as_deref().unwrap_or(port_frames), |p| &p.frames),
                    false,
                )?;
            }
        }
        #[cfg(feature = "audio")]
        for (name, bus) in &mut outputs {
            for x in bus.frames.iter_mut().flatten() {
                *x = x.clamp(-1., 1.);
            }
            let (samples, hz) = if let Some(w) = wide.get_mut(name) {
                let hz = w.rate;
                (w.finish(&bus.frames), hz)
            } else {
                (bus.frames.as_slice(), AUDIO_RATE)
            };
            let delayed = shift.feed(name, hz, samples);
            let prior = preview.as_ref().filter(|p| {
                !shift.pause && tuning.vfos.get(p.index).is_some_and(|v| &v.output == name)
            });
            let (samples, hz) = prior.map_or((delayed.as_deref().unwrap_or(samples), hz), |p| {
                (&p.frames[..], AUDIO_RATE)
            });
            if let Some(s) = &mut bus.speaker
                && let Err(e) = s.write(samples, hz)
            {
                events.send(Event::Warning(e.to_string()))?;
                bus.speaker = None;
            }
        }
        shift.advance(due);
        if shift.seconds != 0 {
            if let Some(b) = &bank {
                calls.group(
                    b.active,
                    report.samples * 1000 / u64::from(rate),
                    shift.available(),
                );
            } else {
                calls.observe(
                    tuning
                        .vfos
                        .first()
                        .filter(|v| !v.disabled)
                        .map(|v| tuning.center.saturating_add_signed(i64::from(v.offset))),
                    channels
                        .first()
                        .and_then(Option::as_ref)
                        .is_some_and(|ch| ch.transmitting()),
                    report.samples * 1000 / u64::from(rate),
                    shift.available(),
                );
            }
        }
        if Instant::now() >= screen {
            #[cfg(feature = "audio")]
            {
                (health.missing_audio, health.dropped_audio) = outputs
                    .values()
                    .filter_map(|b| b.speaker.as_ref())
                    .map(|s| s.losses())
                    .fold((0u64, 0u64), |(a, b), (c, d)| {
                        (a.saturating_add(c), b.saturating_add(d))
                    });
            }
            if display
                .try_send(Display {
                    history_hz: preview.as_ref().map(|p| p.hz),
                    history_ms: replay.available_ms(rate),
                    audio_ms: shift.available(),
                    call_clock: report.samples * 1000 / u64::from(rate),
                    call_hz: calls
                        .labels(report.samples * 1000 / u64::from(rate), shift.available()),
                    activity: bank
                        .as_ref()
                        .map_or_else(String::new, crate::aviation::Bank::activity),
                    calls: calls
                        .offsets(report.samples * 1000 / u64::from(rate), shift.available()),
                    passband: tuning.vfos.first().map(|v| v.limits()),
                    requested_gain: source_config.gain,
                    center: tuning.center,
                    health,
                    noise: floor.density,
                    channel_hz: tuning
                        .vfos
                        .iter()
                        .enumerate()
                        .map(|(i, v)| (!v.disabled).then(|| dial(&tuning, i + 1)))
                        .collect(),
                    skipped_displays,
                    active_returns: active_plugins.2.clone(),
                    #[cfg(feature = "audio")]
                    monitor_rates: tuning
                        .vfos
                        .iter()
                        .map(|v| {
                            if !settings.audio || v.disabled || v.route == crate::dsp::Route::Silent
                            {
                                return None;
                            }
                            if x.portaudio {
                                let id = v.port_device.or(x.portaudio_device);
                                ports.contains_key(&id).then(|| {
                                    speaker_rates
                                        .get(&format!("portaudio:{id:?}"))
                                        .copied()
                                        .unwrap_or(x.portaudio_rate)
                                })
                            } else {
                                outputs
                                    .get(&v.output)?
                                    .speaker
                                    .as_ref()
                                    .map(|s| s.monitor_rate())
                            }
                        })
                        .collect(),
                    #[cfg(not(feature = "audio"))]
                    monitor_rates: Vec::new(),
                    companion_count: companion
                        .as_ref()
                        .map_or(0, |host| host.confirmed_count(active_plugins.1.len())),
                    scan_state: scanner.as_ref().map(|s| (s.hz, s.status())),
                    stream_status: streams.statuses(),
                    return_status: if active_plugins.2.trim().is_empty() {
                        if companion.is_some() {
                            "SDR++ one-way feed".into()
                        } else {
                            String::new()
                        }
                    } else if companion.as_ref().is_some_and(|host| {
                        !host.bridges.is_empty() && host.bridges.iter().all(|(_, b)| !b.buffering())
                    }) {
                        format!("SDR++ return active   {}", active_plugins.2)
                    } else {
                        "SDR++ buffering. Missing recording samples are silent".into()
                    },
                    buffering: if let Some(host) = &companion {
                        host.bridges
                            .iter()
                            .filter_map(|(id, b)| b.buffering().then_some(*id))
                            .collect()
                    } else if active_plugins.2.trim().is_empty() {
                        Vec::new()
                    } else {
                        lost_returns.clone()
                    },
                    plots: filters.plots(src.plugin_chain())?,
                    overlays: filters.exchange(src.plugin_chain())?,
                    monitors: decoders
                        .iter()
                        .filter_map(|(id, d)| d.status(*id))
                        .collect(),
                    meters: std::iter::once(&mut recorder)
                        .chain(recorders.iter_mut())
                        .map(Recorders::meter)
                        .collect(),
                    throughput: src.throughput(),
                    bins: fft.bins(),
                    details: channels
                        .iter()
                        .map(|ch| ch.as_ref().and_then(Channel::details))
                        .collect(),
                    rds_symbols: channels
                        .iter()
                        .map(|ch| ch.as_ref().map_or_else(Vec::new, Channel::symbols))
                        .collect(),
                    stations: channels
                        .iter()
                        .map(|ch| ch.as_ref().and_then(Channel::station))
                        .collect(),
                    levels: channels
                        .iter()
                        .map(|ch| ch.as_ref().map_or(-150., Channel::level))
                        .collect(),
                    capturing: capture.is_some(),
                    trigger_file: trigger
                        .as_ref()
                        .and_then(|gate| gate.recording())
                        .map(ToOwned::to_owned),
                    shift: (shift.delay_ms, shift.pause, trigger.is_some()),
                    assistance: channels
                        .iter()
                        .map(|c| c.as_ref().map(Channel::assistance).unwrap_or_default())
                        .collect(),
                    tones: channels
                        .iter()
                        .map(|ch| ch.as_ref().and_then(Channel::tone))
                        .collect(),
                    samples: report.samples,
                })
                .is_err()
            {
                skipped_displays = skipped_displays.saturating_add(1);
            }
            let period = Duration::from_secs_f64(1. / settings.fft_fps as f64);
            let period = if aircraft && map_visible {
                period.max(Duration::from_millis(160))
            } else {
                period
            };
            screen += period;
            if screen < Instant::now() {
                screen = Instant::now() + period;
            }
        }
        if (opts.realtime || settings.audio) && settings.source.paced() {
            deadline += Duration::from_secs_f64(n as f64 / rate as f64);
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
    }
    for r in &mut recorders {
        r.set(Paths::default(), rate)?;
    }
    for (id, d) in &mut decoders {
        if let Some(update) = d.finish_reports() {
            publish_report(
                *id,
                d.index,
                update,
                report.samples * 1000 / u64::from(rate),
            );
        }
    }
    planner.finish(rate)?;
    if let Some(c) = capture {
        c.finish()?;
    }
    if let Some(result) = replay.result(true) {
        match result {
            Ok(path) => events.send(Event::ReplaySaved(Ok(path)))?,
            Err(error) => {
                events.send(Event::ReplaySaved(Err(format!(
                    "Replay failed ({error:#})"
                ))))?;
                return Err(error);
            }
        }
    }
    recorder.set(Paths::default(), rate)?;
    #[cfg(feature = "audio")]
    for s in outputs.into_values().filter_map(|b| b.speaker) {
        s.drain();
    }
    report.stations = channels
        .iter()
        .map(|ch| ch.as_ref().and_then(Channel::station))
        .collect();
    report.levels = channels
        .iter()
        .map(|ch| ch.as_ref().map_or(-150., Channel::level))
        .collect();
    report.details = channels
        .iter()
        .map(|ch| ch.as_ref().and_then(Channel::details))
        .collect();
    report.tones = channels
        .iter()
        .map(|ch| ch.as_ref().and_then(Channel::tone))
        .collect();
    Ok(report)
}

#[test]
fn recording_clock_survives_buffering_without_leaking_local_audio() {
    let mut mix = [[0.; 2]; 4];
    let mut isolated = mix;
    for (index, ready) in [true, false, false, true].into_iter().enumerate() {
        let r = &mut mix[index..=index];
        add_record_channel(r, &[[0.25, -0.25]], true);
        add_record_channel(r, &[[0.5, 0.5]], ready);
        add_record_channel(&mut isolated[index..=index], &[[0.5, 0.5]], ready);
    }
    assert_eq!(
        mix,
        [[0.75, 0.25], [0.25, -0.25], [0.25, -0.25], [0.75, 0.25]]
    );
    assert_eq!(isolated, [[0.5; 2], [0.; 2], [0.; 2], [0.5; 2]]);
}

#[test]
fn health_distinguishes_slow_and_stalled_reads() {
    let mut h = Health::default();
    for ms in [249, 250, 812, 1] {
        h.read_time(ms);
    }
    assert_eq!((h.stalls, h.longest_ms), (2, 812));
}
