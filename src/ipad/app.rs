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
        super::secondary(
            &mut settings,
            dial.relative,
            dial.secondary_mode,
            dial.secondary_level,
            p.rate,
        )?;
        if gain_changed && input == Input::Rtl {
            p.send(Control::Rtl(settings.source))?;
        }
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
unsafe extern "C" fn sdr_record(file: *const c_char, baseband: bool) -> bool {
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
        p.send(Control::Record(paths, Default::default()))?;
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
        if let Some(s) = &p.session {
            for e in s.events.try_iter() {
                match e {
                    Event::Started(rate) => {
                        p.started = true;
                        p.rate = rate;
                        out.rate = rate;
                    }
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
                            Err(err) => p.note = format!("{err:#}"),
                        }
                    }
                    _ => {}
                }
            }
            if let Some(d) = s.display.try_iter().last() {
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
        out.recording = !ended && p.recording;
        text(&mut out.message, &p.note);
        changed
    })
}
