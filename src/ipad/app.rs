//! SwiftUI calls these functions on the main thread. The engine owns USB,
//! DSP, recording and playback on its worker. No mapped pointers reach Swift.
#[cfg(test)]
use super::receiver;
use super::{FFT, Mode};
use crate::{
    engine::{Control, Event, RunOptions, Session},
    sink::Paths,
    source::Input,
};
use anyhow::{Result, bail, ensure};
use std::{
    cell::RefCell,
    ffi::{CStr, c_char},
    path::PathBuf,
};

#[derive(Default)]
struct Panel {
    monitoring: bool,
    group: String,
    gate: f32,
    speech: bool,
    monitor: crate::reception::Monitor,
    board: crate::traffic::Board,
    band: crate::traffic::Band,
    reply: Option<std::ffi::CString>,
    image: Option<([usize; 2], Vec<u8>)>,
    rate: u32,
    session: Option<Session>,
    input: Option<Input>,
    scanning: bool,
    mode: u32,
    note: String,
    stopping: bool,
    started: bool,
    recording: bool,
}

thread_local! {
    static PANEL: RefCell<Panel> = RefCell::new(Panel::default());
}

fn apply(f: impl FnOnce(&mut Panel) -> Result<()>) -> bool {
    PANEL.with_borrow_mut(|p| match f(p) {
        Ok(()) => true,
        Err(e) => {
            p.note = format!("{e:#}");
            false
        }
    })
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Dial {
    hz: u32,
    mode: u32,
    replay_center: u32,
    volume: f32,
    gain: i32,
    relative: i32,
    secondary_mode: u32,
    secondary_level: f32,
    bandwidth: u32,
    secondary_bandwidth: u32,
    automatic: bool,
    hysteresis: bool,
    soft: bool,
    decoder: u8,
    dcs: i16,
    sync_am: bool,
    notch: bool,
    afc: bool,
    reduction: u8,
    auto_nr: bool,
    usb_rate: u32,
    direct: u32,
    ppm: i32,
    digital_agc: bool,
    adjacent: bool,
    multipath: bool,
    adaptive_buffer: bool,
    priority: bool,
}

impl Dial {
    fn settings(&self, input: Input, rate: u32) -> Result<crate::engine::Settings> {
        let hf = input == Input::Rtl && self.direct != 0;
        ensure!(
            !hf || (self.decoder == 0 && self.hz <= 28_800_000),
            "Direct sampling requires a frequency from 0.5 to 28.8 MHz and decoder off"
        );
        let direct = hf || (input == Input::Wav && self.hz < 24_000_000);
        let mut s = super::receiver_at(
            self.hz,
            self.mode,
            self.volume,
            if direct { -1 } else { self.gain },
            input,
            direct,
        )?;
        if input == Input::Rtl {
            use crate::source::Direct;
            ensure!(
                super::valid_usb_rate(rate) && (-200..=200).contains(&self.ppm),
                "Invalid USB sample rate or correction"
            );
            s.source.direct = match self.direct {
                0 => Direct::Off,
                1 => Direct::I,
                2 => Direct::Q,
                _ => bail!("Invalid input branch"),
            };
            s.source.rate = rate;
            s.source.ppm = self.ppm;
            s.source.digital_agc = self.digital_agc;
            s.source.adaptive_buffer = self.adaptive_buffer;
        }
        // Validate the requested filter before checking either edge of a recording.
        let primary = &mut s.tuning.vfos[0];
        if self.decoder == 0 {
            primary.bandwidth = super::channel_width(primary.mode, self.bandwidth)?;
        }
        if input == Input::Wav {
            super::restore_capture(&mut s, self.replay_center, self.hz, rate)?;
        }
        s.tuning.vfos[0].auto_squelch = self.automatic;
        s.tuning.vfos[0].hysteresis = self.hysteresis;
        s.tuning.vfos[0].soft_gate = self.soft;
        let v = &mut s.tuning.vfos[0];
        v.sync_am = self.sync_am && self.mode == 2;
        v.adjacent = self.adjacent && self.decoder == 0;
        v.multipath = self.multipath && self.decoder == 0 && v.mode == Mode::WFM;
        v.auto_notch = self.notch && matches!(self.mode, 0 | 2..=5);
        v.afc = self.afc && self.mode <= 2;
        v.adaptive = self.reduction.min(100);
        v.auto_nr = self.auto_nr && self.decoder == 0 && v.mode != Mode::RAW;
        use crate::decoder::Kind;
        s.extra.decoder = match self.decoder {
            0 => Kind::Off,
            1 => Kind::Adsb,
            2 => Kind::Same,
            3 => Kind::Ais,
            4 => Kind::Aprs,
            5 => Kind::Sstv,
            6 => Kind::AisDual,
            7 => Kind::Uat,
            8 => Kind::Acars,
            9 => Kind::MartinM1,
            10 => Kind::MartinM2,
            11 => Kind::Vor,
            _ => bail!("Unknown decoder"),
        };
        if self.mode == 0 && self.dcs != 0 {
            ensure!(crate::dcs::valid(self.dcs), "Invalid DCS code");
            s.tuning.vfos[0].dcs = Some(self.dcs);
        }
        s.extra.decoder_vfo = 1;
        if self.decoder == 7 {
            ensure!(rate >= 2_083_334, "UAT needs at least 2083334 samples/s");
        }
        if matches!(self.decoder, 1 | 7) {
            ensure!(rate >= 2_000_000, "ADS-B needs 2 MS/s");
            if input != Input::Wav {
                s.source.rate = rate;
                s.source.center = self.hz.into();
                s.tuning.center = self.hz.into();
                s.tuning.vfos[0].offset = 0;
            }
        }
        super::secondary(
            &mut s,
            self.relative,
            self.secondary_mode,
            self.secondary_level,
            self.secondary_bandwidth,
            rate,
        )?;
        if let Some(second) = s.tuning.vfos.get_mut(1) {
            second.auto_squelch = self.priority;
            second.auto_nr = self.auto_nr && self.decoder == 0 && second.mode != Mode::RAW;
        }
        Ok(s)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_group(lines: *const c_char, gate: f32, speech: bool) -> u32 {
    if lines.is_null() {
        return 0;
    }
    let mut center = 0;
    if apply(|p| {
        ensure!(p.session.is_none(), "Stop first");
        // SAFETY: the caller keeps a NUL-terminated UTF-8 string alive for this call.
        let input = unsafe { CStr::from_ptr(lines) }.to_str()?.trim();
        if !input.is_empty() {
            center = crate::aviation::midpoint(input)?.try_into()?;
            ensure!(
                (24_000_000..=2_000_000_000).contains(&center),
                "Invalid capture center"
            );
        }
        p.group = input.to_string();
        p.gate = gate;
        p.speech = speech;
        Ok(())
    }) {
        center
    } else {
        0
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_begin(source: u32, dial: Dial, audio: bool, file: *const c_char) -> bool {
    unsafe { sdr_begin_at(source, dial, audio, file, 0) }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_trend(out: *mut crate::reception::Point, capacity: u32) -> u32 {
    if out.is_null() {
        return 0;
    }
    PANEL.with_borrow(|p| {
        let history = &p.monitor.trend;
        let n = (capacity as usize).min(history.len());
        for (i, value) in history.iter().rev().take(n).enumerate() {
            // SAFETY: caller owns capacity initialized SignalPoint slots.
            unsafe { out.add(i).write(*value) };
        }
        n as u32
    })
}
#[unsafe(no_mangle)]
extern "C" fn sdr_call_at(stamp: u64) -> bool {
    apply(|p| p.send(Control::ReplayAt(stamp)))
}
#[unsafe(no_mangle)]
extern "C" fn sdr_last_call() -> bool {
    apply(|p| p.send(Control::ReplayCall))
}
#[unsafe(no_mangle)]
extern "C" fn sdr_mark() -> bool {
    apply(|p| p.send(Control::MarkRecording))
}
#[unsafe(no_mangle)]
extern "C" fn sdr_report(stamp: u64) -> bool {
    apply(|p| p.send(Control::ReplayReport(stamp)))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_begin_at(
    source: u32,
    dial: Dial,
    audio: bool,
    file: *const c_char,
    ms: u32,
) -> bool {
    apply(|p| {
        ensure!(p.session.is_none(), "Wait for the receiver to stop");
        let input = match source {
            0 => Input::Rtl,
            1 => Input::Demo,
            2 if !file.is_null() => Input::Wav,
            3 if !file.is_null() => Input::RtlTcp,
            4 if !file.is_null() => Input::Sdrpp,
            _ => bail!("Select a receiver"),
        };
        let address = if matches!(input, Input::Wav | Input::RtlTcp | Input::Sdrpp) {
            // SAFETY: Swift passes a NUL-terminated path or address for this call.
            Some(unsafe { CStr::from_ptr(file) }.to_str()?)
        } else {
            None
        };
        let rate = match address {
            Some(path) if input == Input::Wav => hound::WavReader::open(path)?.spec().sample_rate,
            _ if dial.decoder == 7
                || (dial.decoder == 1 && dial.usb_rate == 2_400_000 && input == Input::Rtl) =>
            {
                2_400_000
            }
            _ if dial.decoder == 1 => 2_000_000,
            _ if input == Input::Rtl && dial.usb_rate != 0 => dial.usb_rate,
            _ => super::RATE,
        };
        let mut settings = dial.settings(input, rate)?;
        settings.audio = audio;
        settings.extra.air_voice = p.speech;
        if !p.group.is_empty() && input != Input::Wav {
            ensure!(
                dial.decoder == 0 && dial.secondary_mode == u32::MAX,
                "Turn off the decoder and second channel"
            );
            super::restore_capture(&mut settings, dial.hz, dial.hz, rate)?;
            settings.extra.monitor_group = p.group.clone();
            settings.extra.group_gate = p.gate;
        }
        if let Some(address) = address {
            settings.source.address = address.to_owned();
        }
        if matches!(input, Input::RtlTcp | Input::Sdrpp) {
            let a = settings.source.address.trim();
            ensure!(
                a.rsplit_once(':').is_some_and(
                    |(host, port)| !host.is_empty() && port.parse::<u16>().is_ok_and(|n| n > 0)
                ),
                "Enter host:port"
            );
            settings.source.address = a.to_owned();
        }
        settings.source.wav_start_ms = ms;
        let mut monitor = std::mem::take(&mut p.monitor);
        monitor.reset();
        *p = Panel {
            monitoring: !settings.extra.monitor_group.is_empty(),
            monitor,
            rate,
            input: Some(input),
            mode: dial.mode,
            session: Some(Session::start(
                settings,
                RunOptions {
                    realtime: true,
                    ..Default::default()
                },
            )),
            ..Default::default()
        };
        Ok(())
    })
}

impl Panel {
    fn send(&self, command: Control) -> Result<()> {
        ensure!(!self.stopping, "Stopping");
        let Some(s) = &self.session else {
            bail!("Receiver stopped")
        };
        s.commands.send(command)?;
        Ok(())
    }
}

#[unsafe(no_mangle)]
extern "C" fn sdr_chart(visible: bool) {
    PANEL.with_borrow(|p| {
        if let Some(s) = &p.session {
            let _ = s.commands.send(Control::AircraftView(visible));
        }
    });
}

#[unsafe(no_mangle)]
extern "C" fn sdr_adjust(dial: Dial, gain_changed: bool) -> bool {
    apply(|p| {
        let Some(input) = p.input else {
            bail!("Receiver stopped")
        };
        let mut settings = dial.settings(input, p.rate)?;
        if p.monitoring {
            super::restore_capture(&mut settings, dial.hz, dial.hz, p.rate)?;
        }
        if p.scanning {
            return p.send(Control::ScanVolume(dial.volume));
        }
        if gain_changed && input == Input::Rtl {
            p.send(Control::Rtl(settings.source))?;
        }
        p.mode = dial.mode;
        p.scanning = false;
        p.send(Control::Tune(settings.tuning))
    })
}

#[unsafe(no_mangle)]
extern "C" fn sdr_capture_center(hz: u32, direct: bool) -> u32 {
    super::capture_center(hz, direct)
}

#[unsafe(no_mangle)]
extern "C" fn sdr_channel_shift(mode: u32, width: u32) -> f32 {
    super::Mode::ALL
        .get(mode as usize)
        .map_or(0., |m| m.shift(width))
}

#[unsafe(no_mangle)]
extern "C" fn sdr_shift(delay: u32, paused: bool, hz: u32) -> bool {
    apply(|p| {
        p.send(if hz == 0 {
            Control::Shift(delay, paused)
        } else {
            Control::TuneHistory(0, hz.into(), delay)
        })
    })
}
#[unsafe(no_mangle)]
extern "C" fn sdr_scan(first: u32, last: u32, step: u32, threshold: f32, adaptive: bool) -> bool {
    apply(|p| {
        if first == 0 {
            p.send(if step == 0 {
                Control::Scan(None)
            } else {
                Control::Skip
            })?;
            if step == 0 {
                p.scanning = false;
            }
            return Ok(());
        }
        ensure!(
            first >= 24_000_000 && first <= last && last <= 1_766_000_000 && step > 0,
            "Invalid scan range"
        );
        p.send(Control::Scan(Some((
            0,
            crate::scan::ScanRange {
                start: first.into(),
                stop: last.into(),
                step: step.into(),
                threshold,
                adaptive,
                ..Default::default()
            },
        ))))?;
        p.scanning = true;
        Ok(())
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_scan_list(
    freq: *const u32,
    mode: *const u32,
    count: u32,
    threshold: f32,
    adaptive: bool,
) -> bool {
    apply(|p| {
        ensure!(
            !freq.is_null() && !mode.is_null() && (1..=4096).contains(&count),
            "Select 1 to 4096 bookmarks"
        );
        let mut items = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            // SAFETY: Swift lends two equally sized arrays for this synchronous call.
            let (hz, m) = unsafe { (*freq.add(i), *mode.add(i)) };
            ensure!(
                (24_000_000..=1_766_000_000).contains(&hz),
                "Invalid bookmark frequency"
            );
            let mode = *super::Mode::ALL
                .get(m as usize)
                .ok_or_else(|| anyhow::anyhow!("Invalid mode"))?;
            items.push((hz.into(), mode));
        }
        p.send(Control::ScanList(items, threshold, adaptive))?;
        p.scanning = true;
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn sdr_history(seconds: u32, iq: bool) -> bool {
    apply(|p| p.send(Control::Replay(crate::replay::Config { seconds, iq })))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_save_history(
    file: *const c_char,
    iq: bool,
    end: u32,
    length: u32,
) -> bool {
    apply(|p| {
        ensure!(!file.is_null(), "Missing replay filename");
        // SAFETY: Swift keeps its NUL-terminated path alive through this call.
        let path = PathBuf::from(unsafe { CStr::from_ptr(file) }.to_str()?);
        p.send(if iq {
            Control::SaveCapturedIq(path, crate::replay::Window { end, length })
        } else {
            Control::SaveExcerpt(false, path, crate::replay::Window { end, length })
        })
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_record(file: *const c_char, baseband: bool, split_mib: u32) -> bool {
    apply(|p| {
        let mut paths = Paths::default();
        if !file.is_null() {
            // SAFETY: this path is borrowed only until the function returns.
            let path = PathBuf::from(unsafe { CStr::from_ptr(file) }.to_str()?);
            if baseband {
                paths.iq = Some(path)
            } else {
                paths.audio = Some(path)
            }
        }
        let options = crate::sink::RecordOptions {
            split_mib,
            ..Default::default()
        };
        p.send(Control::Record(paths, options))?;
        p.recording = !file.is_null();
        Ok(())
    })
}

#[unsafe(no_mangle)]
extern "C" fn sdr_stop() {
    PANEL.with_borrow_mut(|p| {
        if let Some(s) = &p.session
            && !p.stopping
        {
            let _ = s.commands.send(Control::Stop);
            p.stopping = true;
        }
    })
}

#[repr(C)]
pub struct Readout {
    samples: u64,
    level: f32,
    state: u32,
    rate: u32,
    second_level: f32,
    bins: [f32; FFT],
    station: [u8; 128],
    message: [u8; 512],
    recording: bool,
    replay_result: u8,
    replay_error: [u8; 256],
    delay: u32,
    available: u32,
    preview: u32,
    scan_hz: u32,
    scan_mode: u32,
    center: u32,
    paused: bool,
    scanning: bool,
    retryable: bool,
    clipped: u64,
    stalls: u64,
    lost: u64,
    missing: u64,
    dropped: u64,
    decoded: [u8; 2048],
    image_width: u32,
    image_height: u32,
    image_size: u32,
    hit: bool,
    issue: [u8; 32],
    audio_ms: u64,
    gain_limit: i32,
    suggested: i32,
    calls: [u32; 32],
    call_clock: u64,
    call_hz: [u64; 32],
    activity: [u8; 512],
}

fn text(dst: &mut [u8], s: &str) {
    let len = s.floor_char_boundary(s.len().min(dst.len() - 1));
    dst[..len].copy_from_slice(&s.as_bytes()[..len]);
    dst[len] = 0;
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_poll(out: *mut Readout) -> bool {
    // SAFETY: the main-thread caller supplies an initialized, exclusive readout.
    let Some(out) = (unsafe { out.as_mut() }) else {
        return false;
    };
    PANEL.with_borrow_mut(|p| {
        let mut changed = false;
        let mut ended = false;
        out.replay_result = 0;
        out.retryable = false;
        out.decoded[0] = 0;
        out.image_size = 0;
        out.hit = false;
        let mut remote = None;
        if let Some(s) = &p.session {
            for e in s.events.try_iter() {
                match e {
                    Event::Started(rate) => {
                        p.started = true;
                        p.rate = rate;
                        out.rate = rate;
                    }
                    Event::Occupancy(o) => p.band.add(o),
                    Event::Decoded(d) => {
                        if let Some(batch) = d.traffic {
                            p.board.ingest(batch);
                        }
                        text(&mut out.decoded, &d.message);
                        if let Some((size, bytes)) = d.image {
                            out.image_size = bytes.len() as u32;
                            out.image_width = size[0] as u32;
                            out.image_height = size[1] as u32;
                            p.image = Some((size, bytes));
                        }
                    }
                    Event::Remote(t) if p.scanning => {
                        if let Some(v) = t.vfos.first() {
                            remote = Some((
                                t.center.saturating_add_signed(v.offset.into()) as u32,
                                t.center as u32,
                            ));
                            p.mode = super::Mode::ALL
                                .iter()
                                .position(|m| *m == v.mode)
                                .unwrap_or(0) as u32;
                        }
                    }
                    Event::ScanStopped => p.scanning = false,
                    Event::Recording(paths) => p.recording = paths != Paths::default(),
                    Event::ReplaySaved(Ok(_)) => out.replay_result = 1,
                    Event::ReplaySaved(Err(error)) => {
                        out.replay_result = 2;
                        text(&mut out.replay_error, &error);
                    }
                    Event::Warning(info) => p.note = info,
                    Event::Ended(result) => {
                        ended = true;
                        match result {
                            Ok(report) => out.samples = report.samples,
                            Err(err) => {
                                p.note = format!("{err:#}");
                                out.retryable = !p.stopping
                                    && p.input == Some(Input::Rtl)
                                    && (!p.started
                                        || p.note.contains("Reading I/Q")
                                        || p.note.contains("USB"));
                            }
                        }
                    }
                    _ => {}
                }
            }
            if let Some(d) = s.display.try_iter().last() {
                p.monitor.update(&d, p.rate, Some(&p.board));
                text(&mut out.issue, p.monitor.issue);
                out.audio_ms = d.audio_ms;
                out.call_clock = d.call_clock;
                text(&mut out.activity, &d.activity);
                out.call_hz.fill(0);
                for (to, from) in out.call_hz.iter_mut().zip(&d.call_hz) {
                    *to = *from;
                }
                out.calls.fill(0);
                for (to, from) in out.calls.iter_mut().zip(&d.calls) {
                    *to = *from;
                }
                out.suggested = p.monitor.advice.map_or(-1, |v| (v * 10.).round() as i32);
                out.gain_limit = d.health.auto_gain.map_or(-1, |v| (10. * v).round() as i32);
                out.delay = d.shift.0;
                out.paused = d.shift.1;
                out.preview = d.history_hz.unwrap_or(0) as u32;
                out.available = d.history_ms;
                out.center = d.center as u32;
                out.scan_hz = d.channel_hz.first().copied().flatten().unwrap_or(0) as u32;
                out.scan_mode = p.mode;
                out.hit = d
                    .scan_state
                    .is_some_and(|(hz, status)| status == "Receiving" && hz == out.scan_hz as u64);
                out.clipped = d.health.clipped;
                out.stalls = d.health.stalls;
                out.lost = d.health.lost_iq;
                out.missing = d.health.missing_audio;
                out.dropped = d.health.dropped_audio;
                if d.bins.len() == FFT {
                    out.bins.copy_from_slice(&d.bins);
                    changed = true;
                }
                if !ended {
                    out.samples = d.samples;
                }
                out.second_level = d.levels.get(1).copied().unwrap_or(-140.);
                out.level = d.levels.first().copied().unwrap_or(-140.);
                let station = d.stations.first().and_then(|s| s.as_deref()).unwrap_or("");
                let tone = d
                    .assistance
                    .first()
                    .map(|a| a.1.as_str())
                    .filter(|s| s.starts_with("DCS "));
                text(&mut out.station, tone.unwrap_or(station));
            }
            if ended {
                p.session = None;
                p.input = None;
            }
        }
        out.state = if p.session.is_none() {
            0
        } else if p.stopping {
            3
        } else if p.started {
            2
        } else {
            1
        };
        if let Some((hz, center)) = remote {
            if out.scan_hz != hz {
                out.hit = false
            }
            out.scan_hz = hz;
            out.scan_mode = p.mode;
            out.center = center;
        }
        out.scanning = p.scanning && !ended;
        out.recording = !ended && p.recording;
        text(&mut out.message, &p.note);
        changed
    })
}

#[cfg(test)]
fn test_dial(volume: f32) -> Dial {
    Dial {
        hz: 99_900_000,
        mode: 1,
        replay_center: 99_655_000,
        volume,
        gain: -1,
        relative: 0,
        secondary_mode: u32::MAX,
        secondary_level: 0.,
        bandwidth: 0,
        secondary_bandwidth: 0,
        automatic: false,
        hysteresis: false,
        soft: false,
        decoder: 0,
        dcs: 0,
        sync_am: false,
        notch: false,
        afc: false,
        reduction: 0,
        auto_nr: false,
        usb_rate: 0,
        direct: 0,
        ppm: 0,
        digital_agc: false,
        adjacent: false,
        multipath: false,
        adaptive_buffer: false,
        priority: false,
    }
}

#[test]
fn ipad_channel_widths_keep_the_dial_and_respect_capture_edges() {
    let mut d = test_dial(0.4);
    let base = d.settings(Input::Rtl, super::RATE).unwrap();
    for (i, mode) in Mode::ALL.iter().enumerate() {
        d.mode = i as u32;
        for width in [0, mode.min_bandwidth(), mode.max_bandwidth()] {
            d.bandwidth = width;
            let s = d.settings(Input::Rtl, super::RATE).unwrap();
            let v = &s.tuning.vfos[0];
            assert_eq!(
                v.bandwidth,
                if width == 0 { mode.bandwidth() } else { width }
            );
            assert_eq!(s.tuning.center, base.tuning.center);
            assert_eq!(v.offset, base.tuning.vfos[0].offset);
        }
        for width in [mode.min_bandwidth() - 1, mode.max_bandwidth() + 1, u32::MAX] {
            d.bandwidth = width;
            assert!(d.settings(Input::Rtl, super::RATE).is_err());
        }
    }
    d.mode = 1;
    d.bandwidth = 150_000;
    d.secondary_mode = 2;
    d.secondary_bandwidth = 6000;
    d.relative = -245000;
    let pair = d.settings(Input::Rtl, super::RATE).unwrap();
    assert_eq!(pair.tuning.vfos[0].bandwidth, 150_000);
    assert_eq!(pair.tuning.vfos[1].bandwidth, 6000);
    d.secondary_bandwidth = 46_001;
    assert!(d.settings(Input::Rtl, super::RATE).is_err());
    d.secondary_mode = u32::MAX;
    d.replay_center = d.hz - 430_000;
    assert!(d.settings(Input::Wav, super::RATE).is_ok());
    d.bandwidth = 180_000;
    assert!(d.settings(Input::Wav, super::RATE).is_err());
    d.decoder = 1;
    d.mode = 0;
    assert_eq!(
        d.settings(Input::Rtl, 2_000_000).unwrap().tuning.vfos[0].bandwidth,
        Mode::NFM.bandwidth()
    );
}

#[test]
fn ipad_controls_rewind_and_scan_a_running_demo() {
    use std::time::{Duration, Instant};

    let mut automatic = test_dial(0.5);
    automatic.auto_nr = true;
    automatic.reduction = 35;
    let configured = automatic.settings(Input::Demo, super::RATE).unwrap();
    let main = &configured.tuning.vfos[0];
    assert!(main.auto_nr && main.adaptive == 35);
    automatic.decoder = 2;
    assert!(
        !automatic
            .settings(Input::Demo, super::RATE)
            .unwrap()
            .tuning
            .vfos[0]
            .auto_nr
    );
    automatic.decoder = 0;
    automatic.mode = 7;
    assert!(
        !automatic
            .settings(Input::Demo, super::RATE)
            .unwrap()
            .tuning
            .vfos[0]
            .auto_nr
    );
    fn until(out: &mut Readout, ready: impl Fn(&Readout) -> bool) {
        let start = Instant::now();
        loop {
            // SAFETY: we own the initialized readout for this synchronous call.
            unsafe {
                sdr_poll(out);
            }
            if ready(out) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "{}: {} Hz, delay {}, preview {}, scanning {}",
                String::from_utf8_lossy(&out.message),
                out.scan_hz,
                out.delay,
                out.preview,
                out.scanning
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    // SAFETY: Readout contains only integers, floats, booleans and arrays.
    let mut out: Readout = unsafe { std::mem::zeroed() };
    // SAFETY: Demo has no file argument.
    assert!(unsafe { sdr_begin(1, test_dial(0.4), false, std::ptr::null()) });
    until(&mut out, |r| r.state == 2);
    assert!(sdr_history(15, true));
    until(&mut out, |r| r.available >= 200);
    let start = out.samples;
    assert!(sdr_shift(100, true, 0));
    until(&mut out, |r| r.paused && r.delay > 100);
    assert!(sdr_shift(100, false, 99_800_000));
    until(&mut out, |r| !r.paused && r.preview == 99_800_000);
    assert_eq!(out.scan_hz, 99_900_000);
    assert!(out.samples > start);
    assert!(sdr_shift(0, false, 0));
    until(&mut out, |r| r.preview == 0 && r.delay == 0);
    assert!(!sdr_scan(99900000, 99800000, 1, -40., false));
    assert!(sdr_scan(99800000, 99900000, 100000, 0., false));
    until(&mut out, |r| r.scanning && r.scan_hz == 99800000);
    assert!(!sdr_adjust(test_dial(f32::NAN), false));
    assert!(sdr_adjust(test_dial(0.), false));
    assert!(sdr_scan(0, 0, 1, 0., false));
    until(&mut out, |r| r.scanning && r.scan_hz == 99900000);
    assert!(sdr_scan(0, 0, 0, 0., false));
    let hz = [99_750_000, 99_795_000];
    let modes = [2, 0];
    // SAFETY: the frequency and mode arrays each contain two entries.
    assert!(unsafe { sdr_scan_list(hz.as_ptr(), modes.as_ptr(), 2, 0., true) });
    until(&mut out, |r| {
        r.scanning && r.scan_hz == 99750000 && r.scan_mode == 2
    });
    assert!(sdr_scan(0, 0, 1, 0., false));
    until(&mut out, |r| {
        r.scanning && r.scan_hz == 99795000 && r.scan_mode == 0
    });
    sdr_stop();
    until(&mut out, |r| r.state == 0);
    assert!(!out.scanning && !out.retryable);
}

#[test]
fn saved_scan_replays_the_actual_offset_even_after_adjustment() -> Result<()> {
    use std::time::{Duration, Instant};
    let dir = std::env::temp_dir().join(format!("sdr-rs-scan-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let mut dial = Dial {
        hz: 99_700_000,
        mode: 1,
        replay_center: 99_655_000,
        volume: 0.4,
        gain: -1,
        relative: 0,
        secondary_mode: u32::MAX,
        secondary_level: 0.,
        bandwidth: 0,
        secondary_bandwidth: 0,
        automatic: false,
        hysteresis: false,
        soft: false,
        decoder: 0,
        dcs: 0,
        sync_am: false,
        notch: false,
        afc: false,
        reduction: 0,
        auto_nr: false,
        usb_rate: 0,
        direct: 0,
        ppm: 0,
        digital_agc: false,
        adjacent: false,
        multipath: false,
        adaptive_buffer: false,
        priority: false,
    };
    let rate = super::RATE;
    let mut capture = receiver(99_900_000, 1, 0.4, -1, Input::Demo)?;
    assert!(crate::engine::select_frequency(
        &mut capture.tuning,
        0,
        dial.hz.into(),
        rate,
        false
    ));
    let path = super::iq_history_path(&dir.join("stale.wav"), &capture.tuning, 1234);
    assert_eq!(
        path.file_name().unwrap(),
        "IQ_99655000_WFM_1234_99700000.wav"
    );
    let mut replay = crate::replay::Replay::default();
    replay.configure(
        crate::replay::Config {
            seconds: 15,
            iq: true,
        },
        rate,
    )?;
    replay.push(&[], &vec![Default::default(); rate as usize]);
    replay.save(true, rate, path.clone())?;
    replay.result(true).unwrap()?;
    let file = std::ffi::CString::new(path.to_str().unwrap())?;
    // SAFETY: the C string is live and all-zero Readout fields have valid representations.
    let mut out: Readout = unsafe { std::mem::zeroed() };
    assert!(unsafe { sdr_begin(2, dial, false, file.as_ptr()) });
    let start = Instant::now();
    let mut adjusted = false;
    loop {
        // SAFETY: no other thread has access to this readout.
        if unsafe { sdr_poll(&mut out) } {
            assert_eq!((out.center, out.scan_hz), (99_655_000, 99_700_000));
            if !adjusted {
                dial.volume = 0.1;
                assert!(sdr_adjust(dial, false));
                adjusted = true;
            } else if out.samples > 300_000 {
                break;
            }
        }
        assert!(out.state != 0 && start.elapsed() < Duration::from_secs(4));
        std::thread::sleep(Duration::from_millis(10));
    }
    sdr_stop();
    while out.state != 0 {
        unsafe { sdr_poll(&mut out) };
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    dial.replay_center = 99_900_000;
    assert_eq!(
        dial.settings(Input::Wav, rate)?.tuning.vfos[0].offset,
        -200_000
    );
    assert!(dial.settings(Input::Wav, 200_000).is_err());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[unsafe(no_mangle)]
extern "C" fn sdr_weather() -> bool {
    apply(|p| {
        p.send(Control::Weather(0))?;
        p.scanning = true;
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn sdr_hold(hold: bool) -> bool {
    apply(|p| p.send(Control::Hold(hold)))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_exclude(items: *const u32, n: u32) -> bool {
    if n > 4096 || (n > 0 && items.is_null()) {
        return false;
    }
    // SAFETY: Swift passes n contiguous frequencies for the duration of the call.
    let list = if n == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(items, n as usize) }
            .iter()
            .map(|&x| x as u64)
            .collect()
    };
    apply(|p| p.send(Control::Lockouts(list)))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_peak(out: *const Readout, offset: i32) -> i32 {
    // SAFETY: Swift passes the current initialized readout.
    unsafe { out.as_ref() }.map_or(offset, |d| crate::scan::peak_snap(&d.bins, d.rate, offset))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_image(dest: *mut u8, n: u32) -> bool {
    PANEL.with_borrow_mut(|p| {
        let Some((_, bytes)) = p.image.take() else {
            return false;
        };
        if dest.is_null() || bytes.len() != n as usize {
            return false;
        }
        // SAFETY: Swift supplies an exclusive output buffer of n bytes.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dest, n as usize) }
        true
    })
}
#[test]
fn aircraft_rate_is_opt_in() {
    let mut d = Dial {
        hz: 1090000000,
        mode: 0,
        replay_center: 0,
        volume: 0.2,
        gain: -1,
        relative: 0,
        secondary_mode: u32::MAX,
        secondary_level: 0.,
        bandwidth: 0,
        secondary_bandwidth: 0,
        automatic: false,
        hysteresis: false,
        soft: false,
        decoder: 1,
        dcs: 0,
        sync_am: false,
        notch: false,
        afc: false,
        reduction: 0,
        auto_nr: false,
        usb_rate: 0,
        direct: 0,
        ppm: 0,
        digital_agc: false,
        adjacent: false,
        multipath: false,
        adaptive_buffer: false,
        priority: false,
    };
    let s = d.settings(Input::Rtl, 2000000).unwrap();
    assert_eq!(s.source.rate, 2000000);
    assert_eq!(s.tuning.vfos[0].offset, 0);
    assert!(
        crate::decoder::Decoder::new(&s.extra, 2000000, &s.tuning)
            .unwrap()
            .is_some()
    );
    for (id, hz) in [
        (1, 1_090_000_000),
        (7, 978_000_000),
        (8, 131_550_000),
        (9, 145_800_000),
        (10, 145_800_000),
        (11, 113_000_000),
    ] {
        d.decoder = id;
        d.hz = hz;
        let rate = if matches!(id, 1 | 7) {
            2_400_000
        } else {
            1_024_000
        };
        if id == 7 {
            assert!(d.settings(Input::Rtl, 2_000_000).is_err());
        }
        let s = d.settings(Input::Rtl, rate).unwrap();
        assert!(
            crate::decoder::Decoder::new(&s.extra, rate, &s.tuning)
                .unwrap()
                .is_some()
        );
        if matches!(id, 1 | 7) {
            assert_eq!(s.tuning.vfos[0].offset, 0);
        }
    }
    d.decoder = 0;
    let mut hf = d;
    hf.hz = 7_100_000;
    hf.direct = 2;
    hf.ppm = 42;
    hf.digital_agc = true;
    hf.adaptive_buffer = true;
    hf.secondary_mode = 2;
    hf.relative = 20_000;
    hf.priority = true;
    let configured = hf.settings(Input::Rtl, 2_048_000).unwrap();
    assert_eq!(configured.source.rate, 2_048_000);
    assert_eq!(configured.source.ppm, 42);
    assert_eq!(configured.source.direct, crate::source::Direct::Q);
    assert!(configured.source.digital_agc && configured.source.adaptive_buffer);
    assert!(configured.tuning.vfos[1].auto_squelch);
    assert_eq!(configured.tuning.center, 6_855_000);
    assert!(hf.settings(Input::Rtl, 960_000).is_err());
    hf.ppm = 201;
    assert!(hf.settings(Input::Rtl, super::RATE).is_err());
    hf.direct = 0;
    assert!(hf.settings(Input::Rtl, super::RATE).is_err());
    assert_eq!(
        d.settings(Input::Rtl, super::RATE).unwrap().source.rate,
        super::RATE
    );
}

// Returned bytes belong to this main-thread panel until the next query or restart.
// Swift copies them synchronously. No work or serialization while the panel is closed.
#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_traffic(
    action: u32,
    options: *const c_char,
    w: f64,
    h: f64,
) -> *const c_char {
    if options.is_null() || !w.is_finite() || !h.is_finite() {
        return std::ptr::null();
    }
    // SAFETY: Swift passes a valid, live NUL-terminated UTF-8 buffer via withCString.
    let options = unsafe { CStr::from_ptr(options) }.to_bytes();
    let Ok(v) = serde_json::from_slice::<crate::traffic::View>(options) else {
        return std::ptr::null();
    };
    #[derive(serde::Serialize)]
    struct Line<'a> {
        utc: &'a str,
        message: std::borrow::Cow<'a, str>,
        matched: bool,
        stamp: u64,
    }
    PANEL.with_borrow_mut(|p| {
        let result = match action {
            0 => {
                p.board.locate(v.location());
                serde_json::to_vec(&*p.board.cached(&v, w.clamp(1., 10000.), h.clamp(1., 10000.)))
            }
            1 => serde_json::to_vec(
                &p.board
                    .reports(&v.query)
                    .into_iter()
                    .map(|r| Line {
                        utc: &r.utc,
                        stamp: r.sample_ms,
                        message: r.display(),
                        matched: p.board.weather()
                            && crate::traffic::matches_area(&v.codes, &r.message),
                    })
                    .collect::<Vec<_>>(),
            ),
            2 | 3 => Ok(p.board.export(&v.query, action == 3)),
            4 => {
                p.board.reset_range();
                Ok(vec![])
            }
            5 => serde_json::to_vec(&p.band.rows(w as u32)),
            6 => serde_json::to_vec(crate::dcs::CODES),
            7 => serde_json::to_vec(&crate::traffic::RINGS),
            8 => Ok(p.board.coverage()),
            9 => serde_json::to_vec(&p.band.timeline(w as u32)),
            10 => {
                if w >= 0. {
                    p.monitor.survey.begin(w as usize);
                }
                serde_json::to_vec(&p.monitor.survey.summary())
            }
            11 => {
                #[derive(serde::Deserialize)]
                struct PlanName {
                    name: String,
                }
                serde_json::to_vec(
                    &crate::bandplans::BANDPLANS
                        .iter()
                        .map(|s| {
                            serde_json::from_str::<PlanName>(s)
                                .map(|p| p.name)
                                .unwrap_or_default()
                        })
                        .collect::<Vec<_>>(),
                )
            }
            13 => {
                p.board.locate(v.location());
                Ok(vec![])
            }
            12 => match crate::bandplans::BANDPLANS.get(w as usize) {
                Some(plan) => Ok(plan.as_bytes().to_vec()),
                None => return std::ptr::null(),
            },
            _ => return std::ptr::null(),
        };
        p.reply = result.ok().and_then(|s| std::ffi::CString::new(s).ok());
        p.reply.as_ref().map_or(std::ptr::null(), |s| s.as_ptr())
    })
}

#[test]
fn ipad_traffic_query_copies_selected_reports_and_plot() {
    use crate::{
        decoder::Kind,
        signals::{Batch, Report, Track},
    };
    PANEL.with_borrow_mut(|p| {
        *p = Panel::default();
        p.board.ingest(Box::new(Batch {
            kind: Kind::Adsb,
            now: 1500,
            valid: 2,
            unique: 1,
            diagnostics: String::new(),
            rejected: 0,
            tracks: std::collections::VecDeque::from([Track {
                id: "123ABC".into(),
                name: "AAL321".into(),
                pos: Some((4., 2.)),
                ..Default::default()
            }]),
            reports: std::collections::VecDeque::from([
                Report::new("AAL321".into()),
                Report::new("other".into()),
            ]),
        }));
    });
    let read = |action| {
        // SAFETY: the literal lives through the call and the result is copied before the next call.
        unsafe {
            let p = sdr_traffic(
                action,
                c"{\"query\":\"aal\",\"lat\":\"4\",\"lon\":\"2\"}".as_ptr(),
                640.,
                480.,
            );
            assert!(!p.is_null());
            CStr::from_ptr(p).to_str().unwrap().to_owned()
        }
    };
    let plot: serde_json::Value = serde_json::from_str(&read(0)).unwrap();
    assert_eq!(plot["marks"][0]["pos"], serde_json::json!([320., 240.]));
    assert_eq!(plot["rows"][0]["distance"], 0.);
    assert_eq!(plot["receiver"], true);
    assert_eq!(plot["center"], "Manual receiver location  4.000, 2.000");
    for i in [1, 2, 3] {
        let s = read(i);
        assert!(s.contains("AAL321") && !s.contains("other"));
    }
    assert!(read(3).starts_with("utc,message"));
    assert!(read(1).contains("\"stamp\":0"));
    assert_eq!(read(8).lines().count(), 9);
    assert_eq!(read(9), "{}");
    let plans = serde_json::from_str::<Vec<String>>(&read(11)).unwrap();
    assert_eq!(plans.len(), 22);
    assert_eq!(plans[7], "General");
    // The C bridge must serve the actual desktop plan, including names and boundaries.
    for (i, expected) in crate::bandplans::BANDPLANS.iter().enumerate() {
        let plan = unsafe { sdr_traffic(12, c"{}".as_ptr(), i as f64, 0.) };
        assert!(!plan.is_null());
        assert_eq!(
            unsafe { CStr::from_ptr(plan) }.to_bytes(),
            expected.as_bytes()
        );
    }
    assert_eq!(
        serde_json::from_str::<Vec<i16>>(&read(6)).unwrap(),
        crate::dcs::CODES
    );
}
