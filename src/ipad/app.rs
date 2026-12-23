//! SwiftUI calls these functions on the main thread. The engine owns USB,
//! DSP, recording and playback on its worker. No mapped pointers reach Swift.
use super::{FFT, receiver};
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
pub struct Dial {
    hz: u32,
    mode: u32,
    volume: f32,
    gain: i32,
    relative: i32,
    secondary_mode: u32,
    secondary_level: f32,
    automatic: bool,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sdr_begin(source: u32, dial: Dial, audio: bool, file: *const c_char) -> bool {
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
        let mut settings = receiver(dial.hz, dial.mode, dial.volume, dial.gain, input)?;
        settings.audio = audio;
        settings.tuning.vfos[0].auto_squelch = dial.automatic;
        super::secondary(
            &mut settings,
            dial.relative,
            dial.secondary_mode,
            dial.secondary_level,
            super::RATE,
        )?;
        if matches!(input, Input::Wav | Input::RtlTcp | Input::Sdrpp) {
            // SAFETY: Swift passes a NUL-terminated file path for this call.
            settings.source.address = unsafe { CStr::from_ptr(file) }.to_str()?.to_owned();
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
        *p = Panel {
            rate: super::RATE,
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
extern "C" fn sdr_adjust(dial: Dial, gain_changed: bool) -> bool {
    apply(|p| {
        let Some(input) = p.input else {
            bail!("Receiver stopped")
        };
        let mut settings = receiver(dial.hz, dial.mode, dial.volume, dial.gain, input)?;
        settings.tuning.vfos[0].auto_squelch = dial.automatic;
        super::secondary(
            &mut settings,
            dial.relative,
            dial.secondary_mode,
            dial.secondary_level,
            p.rate,
        )?;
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
extern "C" fn sdr_capture_center(hz: u32) -> u32 {
    super::capture_center(hz)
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
unsafe extern "C" fn sdr_save_history(file: *const c_char, iq: bool) -> bool {
    apply(|p| {
        ensure!(!file.is_null(), "Missing replay filename");
        // SAFETY: Swift keeps its NUL-terminated path alive through this call.
        let path = PathBuf::from(unsafe { CStr::from_ptr(file) }.to_str()?);
        p.send(Control::SaveReplay(iq, path))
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
        if let Some(s) = &p.session {
            for e in s.events.try_iter() {
                match e {
                    Event::Started(rate) => {
                        p.started = true;
                        p.rate = rate;
                        out.rate = rate;
                    }
                    Event::Remote(t) if p.scanning => {
                        if let Some(v) = t.vfos.first() {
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
                out.delay = d.shift.0;
                out.paused = d.shift.1;
                out.preview = d.history_hz.unwrap_or(0) as u32;
                out.available = d.history_ms;
                out.center = d.center as u32;
                out.scan_hz = d.channel_hz.first().copied().flatten().unwrap_or(0) as u32;
                out.scan_mode = p.mode;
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
                text(&mut out.station, station);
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
        out.scanning = p.scanning && !ended;
        out.recording = !ended && p.recording;
        text(&mut out.message, &p.note);
        changed
    })
}

#[test]
fn ipad_controls_rewind_and_scan_a_running_demo() {
    use std::time::{Duration, Instant};
    fn dial(volume: f32) -> Dial {
        Dial {
            hz: 99_900_000,
            mode: 1,
            volume,
            gain: -1,
            relative: 0,
            secondary_mode: u32::MAX,
            secondary_level: 0.,
            automatic: false,
        }
    }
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
    assert!(unsafe { sdr_begin(1, dial(0.4), false, std::ptr::null()) });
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
    assert!(!sdr_adjust(dial(f32::NAN), false));
    assert!(sdr_adjust(dial(0.), false));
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
