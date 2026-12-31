use crate::{
    dsp::{AUDIO_RATE, Frame},
    sink::{Paths, RecordOptions, Recorders},
};
use anyhow::{Result, ensure};
use std::{collections::VecDeque, path::PathBuf};

// Separate histories keep routing and sample rates independent of the live recorder and network.
#[cfg(any(feature = "audio", test))]
#[derive(Default)]
struct Tape {
    hz: u32,
    samples: VecDeque<[i16; 2]>,
}
#[derive(Default)]
pub(crate) struct Shift {
    pub seconds: u32,
    pub pause: bool,
    pub delay_ms: u32,
    held: u64,
    pub(crate) stop_after: Option<u64>,
    #[cfg(any(feature = "audio", test))]
    tapes: std::collections::HashMap<String, Tape>,
}
pub fn retry(attempt: u32) -> u64 {
    if attempt < 8 { 1 << attempt.min(4) } else { 0 }
}
pub fn clamp_delay(wanted: u64, capacity: u64, available: u64) -> u64 {
    wanted.min(capacity).min(available)
}
pub(crate) fn report_delay(now: u64, stamp: u64, available: u64) -> Option<u32> {
    let age = now.checked_sub(stamp)?;
    (age < available).then(|| {
        age.saturating_add(1000)
            .min(available)
            .min(u64::from(u32::MAX)) as u32
    })
}
impl Shift {
    pub fn available(&self) -> u64 {
        #[cfg(any(feature = "audio", test))]
        {
            self.tapes
                .values()
                .filter(|t| t.hz > 0)
                .map(|t| t.samples.len() as u64 * 1000 / u64::from(t.hz))
                .max()
                .unwrap_or(0)
        }
        #[cfg(not(any(feature = "audio", test)))]
        {
            0
        }
    }
    pub fn seek(&mut self, ms: u32, pause: bool) {
        self.delay_ms = ms.min(1000 * self.seconds);
        self.pause = pause;
        self.stop_after = None;
        self.held = 0;
    }
    // Pause and rewind preserve the preview. Returning to Live drops it.
    pub fn seek_output<T>(&mut self, preview: &mut Option<T>, ms: u32, paused: bool) {
        self.seek(ms, paused);
        if self.delay_ms == 0 && !paused {
            *preview = None;
        }
    }
    pub fn advance(&mut self, n: usize) {
        if let Some(remaining) = &mut self.stop_after {
            *remaining = remaining.saturating_sub(n as u64);
            if *remaining == 0 {
                self.seek(0, false);
            }
        }
        if self.pause {
            self.held += n as u64 * 1000;
            self.delay_ms =
                (self.delay_ms + (self.held / AUDIO_RATE as u64) as u32).min(1000 * self.seconds);
            self.held %= AUDIO_RATE as u64;
        }
    }
    #[cfg(any(feature = "audio", test))]
    pub fn feed(&mut self, id: &str, hz: u32, x: &[Frame]) -> Option<Vec<Frame>> {
        if self.seconds == 0 || hz == 0 {
            return None;
        }
        // Bound the total PCM retained across devices. Never alias outputs.
        let cap = hz as usize * self.seconds as usize;
        if !self.tapes.contains_key(id)
            && self
                .tapes
                .values()
                .map(|t| t.hz as usize * self.seconds as usize)
                .sum::<usize>()
                + cap
                > 32 * 1024 * 1024
        {
            return None;
        }
        if !self.tapes.contains_key(id) {
            self.tapes.insert(id.to_owned(), Tape::default());
        }
        let tape = self.tapes.get_mut(id).unwrap();
        if tape.hz != hz {
            *tape = Tape {
                hz,
                ..Default::default()
            };
        }
        let delay = clamp_delay(
            self.delay_ms as u64 * hz as u64 / 1000,
            cap as u64,
            tape.samples.len() as u64,
        ) as usize;
        // Start at the oldest available sample if reception just began.
        let mut playback = (self.pause || delay > 0).then(|| Vec::with_capacity(x.len()));
        for &f in x {
            if let Some(ref mut out) = playback {
                out.push(if self.pause {
                    [0.; 2]
                } else {
                    tape.samples[tape.samples.len() - delay].map(|v| v as f32 / 32767.)
                });
            }
            if tape.samples.len() >= cap {
                tape.samples.pop_front();
            }
            tape.samples
                .push_back(f.map(|s| (s.clamp(-1., 1.) * 32767.).round() as i16));
        }
        playback
    }
    pub fn clear(&mut self, seconds: u32) {
        *self = Self {
            seconds,
            ..Default::default()
        };
    }
}
#[derive(Clone, Debug)]
pub struct Gate {
    pub folder: PathBuf,
    pub index: usize,
    pub threshold: f32,
    pub pre: u32,
    pub tail: u32,
}
pub(crate) struct Trigger {
    cfg: Gate,
    history: VecDeque<Frame>,
    writer: Recorders,
    quiet: u64,
    hz: Option<u64>,
}
#[cfg(any(feature = "gui", test))]
pub(crate) fn trigger_label(
    live: bool,
    armed: bool,
    path: Option<&std::path::Path>,
) -> Option<String> {
    if !live || !armed {
        return None;
    }
    Some(format!(
        "Recording {}",
        path?.file_name()?.to_string_lossy()
    ))
}

pub(crate) fn tail_done(quiet: u64, seconds: u32) -> bool {
    quiet >= u64::from(seconds) * u64::from(AUDIO_RATE)
}

impl Trigger {
    pub fn new(cfg: Gate) -> Result<Self> {
        ensure!(
            cfg.folder.is_dir()
                && cfg.pre <= 10
                && (1..=60).contains(&cfg.tail)
                && (-150.0..=0.).contains(&cfg.threshold),
            "Invalid trigger or output folder"
        );
        Ok(Self {
            cfg,
            history: Default::default(),
            writer: Default::default(),
            quiet: 0,
            hz: None,
        })
    }
    pub fn index(&self) -> usize {
        self.cfg.index
    }
    pub fn recording(&self) -> Option<&std::path::Path> {
        self.writer.paths().audio.as_deref()
    }
    pub fn feed(&mut self, hz: u64, level: f32, frames: &[Frame]) -> Result<()> {
        if self.hz != Some(hz) {
            self.writer.set(Paths::default(), AUDIO_RATE)?;
            self.history.clear();
            self.hz = Some(hz);
            self.quiet = 0;
        }
        if level >= self.cfg.threshold {
            self.quiet = 0;
            if !self.writer.active() {
                let p = self.cfg.folder.join(format!(
                    "signal-{hz}Hz-{}.wav",
                    chrono::Utc::now().format("%Y%m%d-%H%M%S-%9f")
                ));
                self.writer.configure(
                    Paths {
                        audio: Some(p),
                        iq: None,
                    },
                    AUDIO_RATE,
                    RecordOptions::default(),
                )?;
                self.writer.write(&[], self.history.make_contiguous())?;
            }
        } else {
            self.quiet = self.quiet.saturating_add(frames.len() as u64);
        }
        if self.writer.active() {
            self.writer.write(&[], frames)?;
            if tail_done(self.quiet, self.cfg.tail) {
                self.writer.set(Paths::default(), AUDIO_RATE)?;
            }
        }
        self.history.extend(frames);
        let excess = self
            .history
            .len()
            .saturating_sub((self.cfg.pre * AUDIO_RATE) as usize);
        self.history.drain(..excess);
        Ok(())
    }
}
#[test]
fn report_replay_uses_only_available_playback_history() {
    let mut shift = Shift::default();
    assert!(report_delay(1000, 999, shift.available()).is_none());
    shift.clear(2);
    let data: Vec<_> = (0..3000)
        .map(|i| if i == 1500 { [1., -1.] } else { [0., 0.] })
        .collect();
    assert!(shift.feed("out", 1000, &data).is_none());
    assert_eq!(shift.available(), 2000);
    assert!(report_delay(3000, 1000, shift.available()).is_none());
    shift.seek(report_delay(3000, 2500, shift.available()).unwrap(), false);
    assert_eq!(shift.feed("out", 1000, &[[0., 0.]]).unwrap()[0], [1., -1.]);
    shift.clear(0);
    assert_eq!(shift.available(), 0);
}
#[test]
fn delay_and_pause_never_mix_devices() {
    let mut t = Shift::default();
    t.clear(1);
    t.feed("A", 1000, &[[0.2; 2]; 20]);
    t.feed("B", 1000, &[[0.4; 2]; 20]);
    t.seek(10, false);
    for (id, expected) in [("A", 0.2), ("B", 0.4)] {
        let out = t.feed(id, 1000, &[[0.; 2]; 12]).unwrap();
        assert!((out[9][0] - expected).abs() < 0.0001);
        assert_eq!(out[10][0], 0.);
    }
    t.seek(0, true);
    assert_eq!(t.feed("A", 1000, &[[0.8; 2]; 5]).unwrap(), vec![[0.; 2]; 5]);
    t.advance(240);
    t.pause = false;
    assert_eq!(t.delay_ms, 5);
    assert!(t.feed("A", 1000, &[[0.; 2]]).unwrap()[0][0] > 0.79);
}
#[test]
fn trigger_includes_pre_roll_and_resets_at_retune() -> Result<()> {
    let mut gate = Trigger::new(Gate {
        index: 0,
        folder: std::env::temp_dir(),
        threshold: -40.,
        pre: 1,
        tail: 1,
    })?;
    gate.feed(1, -50., &[[0.1; 2]; 7])?;
    gate.feed(2, -50., &[[0.2; 2]; 11])?;
    gate.feed(2, -25., &[[0.9; 2]; 5])?;
    let p = gate.recording().unwrap().to_owned();
    gate.feed(2, -50., &vec![[0.; 2]; 47999])?;
    assert_eq!(gate.recording(), Some(p.as_path()));
    assert!(trigger_label(true, true, gate.recording()).is_some());
    gate.feed(2, -50., &[[0.; 2]])?;
    assert!(gate.recording().is_none());
    assert!(trigger_label(true, true, gate.recording()).is_none());
    assert_eq!(hound::WavReader::open(&p)?.duration(), 48016);
    std::fs::remove_file(p)?;
    Ok(())
}

/// Sample timestamps, independent of display frame delivery. The newest 32
/// openings fit even a busy channel without copying the replay audio.
#[derive(Default)]
pub(crate) struct Calls {
    start: Option<u64>,
    last: u64,
    done: VecDeque<(u64, u64)>,
    frequencies: VecDeque<u64>,
    grouped: bool,
    dial: Option<u64>,
}
impl Calls {
    pub(crate) fn observe(&mut self, dial: Option<u64>, open: bool, now: u64, available: u64) {
        if self.dial != dial || available == 0 {
            self.done.clear();
            self.frequencies.clear();
            self.start = None;
            self.dial = dial;
        }
        if available == 0 || dial.is_none() {
            return;
        }
        while self
            .done
            .front()
            .is_some_and(|&(start, _)| now.saturating_sub(start) > available)
        {
            self.done.pop_front();
            self.frequencies.pop_front();
        }
        if open {
            self.start.get_or_insert(now);
            self.last = now;
        } else if now.saturating_sub(self.last) >= 250 {
            self.finish(now, available);
        }
    }
    fn finish(&mut self, now: u64, available: u64) {
        if let Some(start) = self.start.take()
            && self.last.saturating_sub(start) >= 60
        {
            if self.done.len() == 32 {
                self.done.pop_front();
                self.frequencies.pop_front();
            }
            if now.saturating_sub(start) <= available {
                self.done.push_back((start, self.last));
                self.frequencies.push_back(self.dial.unwrap_or_default());
            }
        }
    }
    pub(crate) fn group(&mut self, hz: Option<u64>, now: u64, available: u64) {
        self.grouped = true;
        if let Some(freq) = hz
            && self.dial != hz
        {
            self.finish(now, available);
            self.dial = Some(freq);
        }
        self.observe(self.dial, hz.is_some(), now, available);
    }
    pub(crate) fn labels(&self, now: u64, available: u64) -> Vec<u64> {
        self.done
            .iter()
            .zip(&self.frequencies)
            .rev()
            .filter_map(|(&(s, e), &f)| retained(s, s, e, now, available).then_some(f))
            .collect()
    }
    pub(crate) fn offsets(&self, now: u64, available: u64) -> Vec<u32> {
        self.done
            .iter()
            .rev()
            .filter_map(|&(start, _)| {
                let age = now.checked_sub(start)?;
                (age <= available).then_some(age as u32)
            })
            .collect()
    }
    pub(crate) fn latest(&self, now: u64, available: u64) -> Option<(u32, u64)> {
        self.select(self.done.back()?.0, now, available)
    }
    pub(crate) fn select(&self, stamp: u64, now: u64, available: u64) -> Option<(u32, u64)> {
        let &(start, end) = self
            .done
            .iter()
            .find(|&&(start, end)| retained(stamp, start, end, now, available))?;
        let age = now.checked_sub(start)?;
        let mut rewind = call_delay(age, available)?;
        let mut tail = 100;
        if self.grouped {
            if let Some(&(_, prev)) = self.done.iter().rev().find(|&&(_, e)| e < start) {
                rewind = rewind.min(now - prev);
            }
            if let Some(next) = self
                .done
                .iter()
                .find(|&&(s, _)| s > end)
                .map(|t| t.0)
                .or(self.start)
            {
                tail = tail.min(next.saturating_sub(end));
            }
        }
        Some((rewind as u32, rewind - now.saturating_sub(end) + tail))
    }
}

pub(crate) fn retained(stamp: u64, start: u64, end: u64, now: u64, capacity: u64) -> bool {
    stamp == start && start <= end && end <= now && now - start <= capacity
}
pub(crate) fn call_delay(age: u64, available: u64) -> Option<u64> {
    (age <= available).then(|| age.saturating_add(100).min(available))
}

#[test]
fn replay_joins_short_fades_and_rejects_expired_or_retuned_calls() {
    let mut c = Calls::default();
    let a = Some(119_000_000);
    for (t, open) in [
        (100, true),
        (170, true),
        (200, false),
        (320, true),
        (450, false),
    ] {
        c.observe(a, open, t, 1000);
    }
    assert!(c.latest(450, 1000).is_none());
    c.observe(a, false, 570, 1000);
    assert_eq!(c.latest(600, 1000), Some((600, 420)));
    assert_eq!(c.offsets(600, 1000), [500]);
    assert!(c.latest(1200, 1000).is_none());
    c.observe(Some(120_000_000), false, 601, 1000);
    assert!(c.latest(601, 1000).is_none());
}

#[test]
fn transmission_selection_tracks_start_instead_of_index() {
    let mut calls = Calls::default();
    calls.done.extend([(1000, 1350), (1760, 2000)]);
    assert_eq!(calls.select(1000, 2500, 2000), Some((1600, 550)));
    assert_eq!(calls.select(1000, 2800, 2000), Some((1900, 550)));
    assert_eq!(calls.select(1000, 3100, 2000), None);
    assert_eq!(calls.select(1001, 2600, 2000), None);
}

#[test]
fn group_replay_marks_frequency_switches_without_joining_calls() {
    let mut c = Calls::default();
    for n in 1..=60 {
        c.group(
            match n {
                1..=15 => Some(118100000),
                16..=30 => Some(118300000),
                _ => None,
            },
            10 * n,
            10 * n,
        );
    }
    assert_eq!(c.offsets(600, 600), [440, 590]);
    assert_eq!(c.labels(600, 600), [118300000, 118100000]);
    assert_eq!(c.labels(600, 500), [118300000]);
    assert_eq!(c.select(10, 600, 600), Some((600, 160)));
    assert_eq!(c.select(160, 600, 600), Some((450, 250)));
    assert_eq!(c.latest(1200, 500), None);
}
