use crate::{
    dsp::{AUDIO_RATE, Channel, Frame, Spectrum, Vfo},
    rig::Rig,
    sink::{Paths, Recorders, UdpSink},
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
    pub fft: usize,
    pub rigctl: String,
    pub udp_audio: String,
    pub udp_iq: String,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            source: SourceConfig::default(),
            tuning: Tuning::default(),
            audio: cfg!(feature = "audio"),
            fft: 4096,
            rigctl: String::new(),
            udp_audio: String::new(),
            udp_iq: String::new(),
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.fft.is_power_of_two() && (256..=65536).contains(&self.fft),
            "Choose a power-of-two FFT from 256 to 65536"
        );
        ensure!(
            (1..=MAX_VFOS).contains(&self.tuning.vfos.len()),
            "Expected 1 to {MAX_VFOS} VFOs"
        );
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
    Tune(Tuning),
    Record(Paths),
    #[cfg(feature = "audio")]
    Playback(bool),
}
pub enum Event {
    Started(u32),
    Remote(Tuning),
    Warning(String),
    Ended(Result<Report>),
}
pub struct Display {
    pub bins: Vec<f32>,
    pub stations: Vec<Option<String>>,
    pub levels: Vec<f32>,
    pub samples: u64,
}
#[derive(Default, Debug)]
pub struct Report {
    pub rate: u32,
    pub samples: u64,
    pub frames: u64,
    pub stations: Vec<Option<String>>,
    pub levels: Vec<f32>,
}
#[derive(Default)]
pub struct RunOptions {
    pub record: Paths,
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
    let mut rig = Rig::bind(&settings.rigctl)?;
    #[cfg(feature = "audio")]
    let open_audio = || match crate::audio::Speaker::open_for_source(!settings.source.paced()) {
        Ok(s) => Some(s),
        Err(e) => {
            let _ = events.send(Event::Warning(format!("Audio disabled ({e:#})")));
            None
        }
    };
    #[cfg(feature = "audio")]
    let mut speaker = settings.audio.then(open_audio).flatten();
    #[cfg(not(feature = "audio"))]
    ensure!(
        !settings.audio,
        "Rebuild with the audio feature for playback"
    );
    recorder.set(opts.record, rate)?;
    events.send(Event::Started(rate))?;
    let mut channels = Vec::<Channel>::new();
    let mut scratch = Vec::new();
    let mut mix = Vec::<Frame>::new();
    let mut frame_phase = 0u64;
    let mut buf = vec![C::ZERO; (rate as usize / 100).clamp(64, 32768)];
    let mut fft = Spectrum::new(settings.fft);
    let mut dc = C::ZERO;
    let mut deadline = Instant::now();
    let mut screen = Instant::now();
    let mut changed = true;
    'rx: while report.samples < limit {
        let old_center = tuning.center;
        for cmd in commands.try_iter() {
            match cmd {
                Control::Stop => break 'rx,
                Control::Tune(t) => {
                    ensure!((1..=MAX_VFOS).contains(&t.vfos.len()), "Invalid VFO count");
                    tuning = t;
                    changed = true;
                }
                Control::Record(paths) => recorder.set(paths, rate)?,
                #[cfg(feature = "audio")]
                Control::Playback(enabled) => {
                    settings.audio = enabled;
                    speaker = enabled.then(open_audio).flatten();
                    deadline = Instant::now();
                }
            }
        }
        if let Some(rig) = &mut rig
            && rig.poll(&mut tuning, rate, tunable(settings.source.kind))
        {
            events.send(Event::Remote(tuning.clone()))?;
            changed = true;
        }
        if old_center != tuning.center {
            src.tune(tuning.center)?;
            dc = C::ZERO;
            channels.clear();
        }
        if changed {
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
        let ticks = frame_phase + n as u64 * AUDIO_RATE as u64;
        let due = (ticks / rate as u64) as usize;
        frame_phase = ticks % rate as u64;
        mix.clear();
        mix.resize(due, [0.; 2]);
        for ch in &mut channels {
            ch.process(iq, &mut scratch);
            ensure!(
                scratch.len() == due,
                "Channel audio clock lost synchronization"
            );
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
        recorder.write(iq, &mix)?;
        if let Some(sink) = &udp_audio {
            sink.audio(&mix)?;
        }
        if let Some(sink) = &udp_iq {
            sink.iq(iq)?;
        }
        #[cfg(feature = "audio")]
        if let Some(s) = &mut speaker
            && let Err(e) = s.write(&mix)
        {
            events.send(Event::Warning(e.to_string()))?;
            speaker = None;
        }
        if Instant::now() >= screen {
            let _ = display.try_send(Display {
                bins: fft.bins(),
                stations: channels.iter().map(Channel::station).collect(),
                levels: channels.iter().map(Channel::level).collect(),
                samples: report.samples,
            });
            screen = Instant::now() + Duration::from_millis(30);
        }
        if (opts.realtime || settings.audio) && settings.source.paced() {
            deadline += Duration::from_secs_f64(n as f64 / rate as f64);
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
    }
    recorder.set(Paths::default(), rate)?;
    #[cfg(feature = "audio")]
    if let Some(s) = speaker {
        s.drain();
    }
    report.stations = channels.iter().map(Channel::station).collect();
    report.levels = channels.iter().map(Channel::level).collect();
    Ok(report)
}
