use crate::{
    dsp::{AUDIO_RATE, Channel, Frame, Spectrum, Vfo},
    rig::Rig,
    scan::{ScanRange, Scanner},
    sink::{Paths, RecordOptions, Recorders, UdpSink},
    source::{Input, SourceConfig},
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
pub const MAX_VFOS: usize = 8;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tuning {
    pub center: u64,
    pub vfos: Vec<Vfo>,
    pub swap: bool,
    pub dc_block: bool,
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
        ensure!(
            self.fft.is_power_of_two()
                && (256..=MAX_FFT).contains(&self.fft)
                && (1..=60).contains(&self.fft_fps),
            "Choose a power-of-two FFT from 256 to 524288 and 1 to 60 FPS"
        );
        ensure!(
            (1..=MAX_VFOS).contains(&self.tuning.vfos.len()),
            "Expected 1 to {MAX_VFOS} VFOs"
        );
        for v in &self.tuning.vfos {
            ensure!(
                v.ctcss
                    .is_none_or(|t| t == 0 || crate::filters::TONES.contains(&t)),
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
        Ok(())
    }
}
pub fn tunable(kind: Input) -> bool {
    matches!(
        kind,
        Input::RtlTcp | Input::Rtl | Input::Soapy | Input::Sdrpp | Input::Spyserver
    )
}
pub fn select_frequency(t: &mut Tuning, index: usize, hz: u64, rate: u32, can_tune: bool) -> bool {
    let Some(vfo) = t.vfos.get_mut(index) else {
        return false;
    };
    let delta = hz as i128 - t.center as i128;
    if delta.abs() <= rate as i128 / 2 {
        vfo.offset = delta as i32;
    } else if can_tune {
        t.center = hz;
        vfo.offset = 0;
    } else {
        return false;
    }
    true
}
pub enum Control {
    Stop,
    Action(crate::remote::Action),
    Begin,
    Tune(Tuning),
    Record(Paths, RecordOptions),
    Rtl(SourceConfig),
    Scan(Option<(usize, ScanRange)>),
    Skip,
    Direction(bool),
    #[cfg(feature = "audio")]
    Playback(bool),
}
pub enum Event {
    Started(u32),
    Menu(Vec<crate::remote::Widget>),
    ScanStopped,
    Remote(Tuning),
    Warning(String),
    Ended(Result<Report>),
}
pub struct Display {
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
        let (commands, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let (screen, display) = mpsc::sync_channel(2);
        let worker = thread::spawn(move || {
            let result = run(settings, options, rx, &tx, screen);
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

fn run(
    mut settings: Settings,
    opts: RunOptions,
    commands: Receiver<Control>,
    events: &Sender<Event>,
    display: SyncSender<Display>,
) -> Result<Report> {
    settings.validate()?;
    let mut tuning = settings.tuning;
    settings.source.center = tuning.center;
    #[cfg(all(target_os = "android", feature = "rtl"))]
    let mut src = if settings.source.kind == Input::Rtl {
        let fd = opts
            .usb
            .context("RTL-SDR requires Android USB permission")?;
        crate::source::validate_rate(settings.source.rate)?;
        crate::source::rtl::open(&settings.source, fd)?
    } else {
        settings.source.open()?
    };
    #[cfg(not(all(target_os = "android", feature = "rtl")))]
    let mut src = settings.source.open()?;
    if settings.source.kind == Input::Sdrpp && settings.source.remote_setup {
        loop {
            if let Some(menu) = src.menu() {
                events.send(Event::Menu(menu))?;
            }
            match commands.recv()? {
                Control::Action(action) => src.action(action)?,
                Control::Begin => {
                    src.begin(tuning.center)?;
                    break;
                }
                Control::Stop => return Ok(Report::default()),
                Control::Tune(t) if (1..=MAX_VFOS).contains(&t.vfos.len()) => tuning = t,
                _ => {}
            }
        }
    }
    let rate = src.rate();
    let mut report = Report {
        rate,
        ..Default::default()
    };
    let limit = opts
        .seconds
        .map(|secs| (secs * rate as f64).round() as u64)
        .unwrap_or(u64::MAX);
    let mut recorder = Recorders::default();
    let udp_audio = UdpSink::open(&settings.udp_audio)?;
    let udp_iq = UdpSink::open(&settings.udp_iq)?;
    let mut tcp_audio = crate::stream::Sink::open(&settings.tcp_audio)?;
    let mut tcp_iq = crate::stream::Sink::open(&settings.tcp_iq)?;
    let mut rig = Rig::bind(&settings.rigctl)?;
    #[cfg(feature = "audio")]
    let mut outputs = std::collections::HashMap::<String, OutputBus>::new();
    #[cfg(not(feature = "audio"))]
    ensure!(
        !settings.audio,
        "Rebuild with the audio feature for playback"
    );
    let can_tune = tunable(settings.source.kind);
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
    recorder.configure(opts.record, rate, settings.recording)?;
    events.send(Event::Started(rate))?;
    let mut channels = Vec::<Channel>::new();
    let mut scratch = Vec::new();
    let mut mix = Vec::<Frame>::new();
    let mut frame_phase = 0u64;
    let mut buf = vec![C::ZERO; (rate as usize / 100).clamp(64, 32768)];
    let mut fft = Spectrum::new(settings.fft);
    if settings.window != crate::dsp::Window::Hann {
        fft.set_window(settings.window);
    }
    let mut search_fft = Spectrum::new(4096);
    let mut dc = C::ZERO;
    let mut deadline = Instant::now();
    let mut screen = Instant::now();
    let mut changed = true;
    'rx: while report.samples < limit {
        let old_center = tuning.center;
        let mut rtl = None;
        for cmd in commands.try_iter() {
            match cmd {
                Control::Begin => {}
                Control::Action(action) => src.action(action)?,
                Control::Stop => break 'rx,
                Control::Tune(t) => {
                    ensure!((1..=MAX_VFOS).contains(&t.vfos.len()), "Invalid VFO count");
                    if let Some(scan) = &scanner
                        && (t.center != tuning.center
                            || t.vfos.len() != tuning.vfos.len()
                            || t.vfos[scan.index].offset != tuning.vfos[scan.index].offset
                            || t.vfos[scan.index].mode != tuning.vfos[scan.index].mode
                            || t.vfos[scan.index].bandwidth != tuning.vfos[scan.index].bandwidth
                            || t.vfos[scan.index].ctcss != tuning.vfos[scan.index].ctcss)
                    {
                        scanner = None;
                        events.send(Event::ScanStopped)?;
                    }
                    tuning = t;
                    changed = true;
                }
                Control::Record(paths, opts) => recorder.configure(paths, rate, opts)?,
                Control::Rtl(cfg) => rtl = Some(cfg),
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
                    settings.audio = enabled;
                    changed = true;
                    deadline = Instant::now();
                }
            }
        }
        if let Some(rig) = &mut rig
            && rig.poll(&mut tuning, rate, can_tune)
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
            scan.tune(&mut tuning, rate);
            events.send(Event::Remote(tuning.clone()))?;
            changed = true;
        }
        if old_center != tuning.center {
            src.tune(tuning.center)?;
            dc = C::ZERO;
            channels.clear();
            fft.reset();
            search_fft.reset();
        }
        if let Some(mut cfg) = rtl {
            cfg.center = tuning.center;
            src.configure_rtl(&cfg)
                .context("Applying live RTL controls")?;
        }
        if changed {
            #[cfg(feature = "audio")]
            {
                use crate::dsp::Route;
                outputs.retain(|name, _| {
                    settings.audio
                        && tuning
                            .vfos
                            .iter()
                            .any(|v| v.route != Route::Silent && v.output == *name)
                });
                if settings.audio {
                    for v in &tuning.vfos {
                        if v.route == Route::Silent || outputs.contains_key(&v.output) {
                            continue;
                        }
                        let speaker = match crate::audio::Speaker::open_for_source(
                            !settings.source.paced(),
                            &v.output,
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
            channels.truncate(tuning.vfos.len());
            for (i, cfg) in tuning.vfos.iter().enumerate() {
                if let Some(ch) = channels.get_mut(i) {
                    ch.update(cfg, rate);
                } else {
                    channels.push(Channel::with_phase(cfg, rate, frame_phase));
                }
            }
            changed = false;
        }
        let size = (limit - report.samples).min(buf.len() as u64) as usize;
        let n = src.read(&mut buf[..size]).context("Reading I/Q")?;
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
            if tuning.swap {
                std::mem::swap(&mut x.re, &mut x.im);
            }
            if tuning.dc_block {
                dc += (*x - dc) * (125. / rate as f32);
                *x -= dc;
            }
        }
        fft.feed(iq);
        search_fft.feed(iq);
        let ticks = frame_phase + n as u64 * AUDIO_RATE as u64;
        let due = (ticks / rate as u64) as usize;
        frame_phase = ticks % rate as u64;
        mix.clear();
        mix.resize(due, [0.; 2]);
        #[cfg(feature = "audio")]
        for bus in outputs.values_mut() {
            bus.frames.clear();
            bus.frames.resize(due, [0.; 2]);
        }
        let record_vfo = recorder.selected();
        ensure!(
            record_vfo.is_none_or(|i| i < channels.len()),
            "Recording VFO unavailable"
        );
        for (i, ch) in channels.iter_mut().enumerate() {
            ch.process(iq, &mut scratch);
            ensure!(
                scratch.len() == due,
                "Channel audio clock lost synchronization"
            );
            if record_vfo == Some(i) {
                selected.clone_from(&scratch);
            }
            #[cfg(feature = "audio")]
            {
                let v = &tuning.vfos[i];
                if let Some(bus) = outputs.get_mut(&v.output) {
                    for (a, &b) in bus.frames.iter_mut().zip(&scratch) {
                        let frame = v.route.apply(b);
                        a[0] += frame[0];
                        a[1] += frame[1];
                    }
                }
            }
            for (a, b) in mix.iter_mut().zip(&scratch) {
                a[0] += b[0];
                a[1] += b[1];
            }
        }
        for x in mix.iter_mut().flatten() {
            *x = x.clamp(-1., 1.);
        }
        report.samples += n as u64;
        report.frames += mix.len() as u64;
        if let Some(scan) = &mut scanner {
            let ch = &channels[scan.index];
            let v = &tuning.vfos[scan.index];
            let open = v.mode != crate::dsp::Mode::NFM
                || v.ctcss.is_none_or(|t| t == 0 || ch.tone() == Some(t));
            scan.observe(n, ch.level(), open);
            if scan.wants_fft() && search_fft.ready() {
                scan.search(&search_fft.bins(), &tuning, rate);
            }
        }
        recorder.write(
            iq,
            if record_vfo.is_some() {
                &selected
            } else {
                &mix
            },
        )?;
        if tcp_audio.as_mut().is_some_and(|s| s.audio(&mix)) {
            events.send(Event::Warning(
                "TCP audio queue full, dropping blocks".into(),
            ))?;
        }
        if tcp_iq.as_mut().is_some_and(|s| s.iq(iq)) {
            events.send(Event::Warning("TCP I/Q queue full, dropping blocks".into()))?;
        }
        if let Some(sink) = &udp_audio {
            sink.audio(&mix)?;
        }
        if let Some(sink) = &udp_iq {
            sink.iq(iq)?;
        }
        #[cfg(feature = "audio")]
        for bus in outputs.values_mut() {
            for x in bus.frames.iter_mut().flatten() {
                *x = x.clamp(-1., 1.);
            }
            if let Some(s) = &mut bus.speaker
                && let Err(e) = s.write(&bus.frames)
            {
                events.send(Event::Warning(e.to_string()))?;
                bus.speaker = None;
            }
        }
        if Instant::now() >= screen {
            let _ = display.try_send(Display {
                bins: fft.bins(),
                details: channels.iter().map(Channel::details).collect(),
                stations: channels.iter().map(Channel::station).collect(),
                levels: channels.iter().map(Channel::level).collect(),
                tones: channels.iter().map(Channel::tone).collect(),
                samples: report.samples,
            });
            screen = Instant::now() + Duration::from_secs_f64(1. / settings.fft_fps as f64);
        }
        if (opts.realtime || settings.audio) && settings.source.paced() {
            deadline += Duration::from_secs_f64(n as f64 / rate as f64);
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
    }
    recorder.set(Paths::default(), rate)?;
    #[cfg(feature = "audio")]
    for s in outputs.into_values().filter_map(|b| b.speaker) {
        s.drain();
    }
    report.stations = channels.iter().map(Channel::station).collect();
    report.levels = channels.iter().map(Channel::level).collect();
    report.details = channels.iter().map(Channel::details).collect();
    report.tones = channels.iter().map(Channel::tone).collect();
    Ok(report)
}
