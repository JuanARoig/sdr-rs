//! Calendar jobs use the wall clock. File writers and tuning stay on the receiver thread.
use crate::{
    decoder::{Decoder, Kind, LiveControl},
    dsp::{Frame, Mode},
    engine::{Tuning, select_frequency},
    options::Options,
    sink::{Paths, Recorders},
};
use anyhow::{Context, Result, ensure};
use chrono::{Days, Local, NaiveDateTime, TimeZone};
use rustfft::num_complex::Complex32;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Repeat {
    Once,
    Daily,
    Weekly,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Action {
    Tune,
    Audio,
    IQ,
    Meteor,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Job {
    pub start: String,
    pub utc: bool,
    pub repeat: Repeat,
    pub seconds: u32,
    pub vfo: usize,
    pub hz: u64,
    pub mode: Mode,
    pub action: Action,
}
impl Default for Job {
    fn default() -> Self {
        Self {
            start: (Local::now() + chrono::Duration::minutes(5))
                .format("%Y-%m-%d %H:%M")
                .to_string(),
            utc: false,
            repeat: Repeat::Once,
            seconds: 300,
            vfo: 1,
            hz: 99_900_000,
            mode: Mode::WFM,
            action: Action::Audio,
        }
    }
}
pub(crate) fn due(start: i64, seconds: u32, now: i64, last: Option<i64>) -> bool {
    start <= now && now < start.saturating_add(i64::from(seconds)) && last.is_none_or(|t| t < start)
}
impl Job {
    fn first(&self) -> Result<NaiveDateTime> {
        let s = self.start.trim();
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
            .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M"))
            .context("Enter YYYY-MM-DD HH:MM or YYYY-MM-DD HH:MM:SS")
    }
    pub fn validate(&self) -> Result<()> {
        let t = self.first()?;
        ensure!(
            self.utc || Local.from_local_datetime(&t).earliest().is_some(),
            "This local time does not exist"
        );
        ensure!(
            (1..=100_000_000_000).contains(&self.hz)
                && self.vfo > 0
                && (1..=86400).contains(&self.seconds),
            "Choose a frequency, VFO and duration of 1 to 86400 seconds"
        );
        Ok(())
    }
    // Include yesterday for overnight recordings. Use calendar dates across DST changes.
    fn occurrence(&self, now: i64) -> Option<i64> {
        let first = self.first().ok()?;
        let date = chrono::DateTime::from_timestamp(now, 0)?;
        let today = if self.utc {
            date.date_naive()
        } else {
            date.with_timezone(&Local).date_naive()
        };
        for back in 0..=2 {
            let day = today.checked_sub_days(Days::new(back))?;
            let n = day.signed_duration_since(first.date()).num_days();
            if n < 0
                || match self.repeat {
                    Repeat::Once => n != 0,
                    Repeat::Daily => false,
                    Repeat::Weekly => n % 7 != 0,
                }
            {
                continue;
            }
            let t = day.and_time(first.time());
            let start = if self.utc {
                t.and_utc().timestamp()
            } else if let Some(t) = Local.from_local_datetime(&t).earliest() {
                t.timestamp()
            } else {
                continue;
            };
            if start <= now {
                return Some(start);
            }
        }
        None
    }
}
struct Running {
    job: Job,
    until: i64,
    center: u64,
    writer: Recorders,
    path: PathBuf,
    part: u32,
    written: u64,
    meteor: Option<Box<Decoder>>,
}
impl Running {
    fn write_wav(&mut self, iq: &[Complex32], frames: &[Frame], rate: u32) -> Result<()> {
        let count = match self.job.action {
            Action::Audio => frames.len() as u64 * 4,
            Action::IQ => iq.len() as u64 * 8,
            _ => return Ok(()),
        };
        if self.written + count >= 4_294_967_200 {
            self.part += 1;
            let next = self.path.with_extension(format!("part{}.wav", self.part));
            let mut paths = Paths::default();
            if self.job.action == Action::Audio {
                paths.audio = Some(next);
            } else {
                paths.iq = Some(next);
            }
            self.writer.set(paths, rate)?;
            self.written = 0;
        }
        self.writer.write(iq, frames)?;
        self.written += count;
        Ok(())
    }
}
#[derive(Default)]
pub(crate) struct Planner {
    dir: PathBuf,
    jobs: Vec<(Job, Option<i64>)>,
    current: Option<Running>,
    checked: Option<i64>,
}
impl Planner {
    pub fn configure(&mut self, jobs: Vec<Job>, dir: PathBuf, rate: u32) -> Result<()> {
        for j in &jobs {
            j.validate()?;
        }
        ensure!(
            dir.is_dir() || jobs.iter().all(|j| j.action == Action::Tune),
            "Choose an existing recording folder"
        );
        self.finish(rate)?;
        self.jobs = jobs.into_iter().map(|j| (j, None)).collect();
        self.dir = dir;
        self.checked = None;
        Ok(())
    }
    pub fn finish(&mut self, rate: u32) -> Result<()> {
        if let Some(mut r) = self.current.take() {
            if let Some(mut decoder) = r.meteor.take() {
                decoder.control(LiveControl::Meteor(None))?;
            }
            r.writer.set(Paths::default(), rate)?;
        }
        Ok(())
    }
    // One receiver per session. A conflict consumes the occurrence so it cannot
    // unexpectedly start after the winning recording finishes.
    pub fn tick(
        &mut self,
        now: i64,
        t: &mut Tuning,
        rate: u32,
        can_tune: bool,
        busy: bool,
        options: &Options,
    ) -> Result<(bool, Vec<String>)> {
        let mut notices = Vec::new();
        let mut changed = false;
        if let Some(r) = &self.current {
            let interrupted = busy
                || r.center != t.center
                || t.vfos.get(r.job.vfo - 1).is_none_or(|v| {
                    v.disabled
                        || v.mode != r.job.mode
                        || t.center.checked_add_signed(i64::from(v.offset)) != Some(r.job.hz)
                });
            if now >= r.until || interrupted {
                self.finish(rate)?;
                notices.push(
                    if interrupted {
                        "Scheduled job stopped after receiver change"
                    } else {
                        "Scheduled job finished"
                    }
                    .into(),
                );
            }
        }
        if self.checked == Some(now) || self.jobs.is_empty() {
            return Ok((false, notices));
        }
        self.checked = Some(now);
        for (j, last) in &mut self.jobs {
            let Some(start) = j.occurrence(now) else {
                continue;
            };
            if !due(start, j.seconds, now, *last) {
                continue;
            }
            *last = Some(start);
            if busy || self.current.is_some() {
                notices.push(format!(
                    "Skipped {} Hz at {} because the receiver is busy",
                    j.hz, j.start
                ));
                continue;
            }
            let run = (|| -> Result<(Running, Tuning)> {
                let mut next = t.clone();
                let v = next
                    .vfos
                    .get_mut(j.vfo - 1)
                    .context("Missing scheduled VFO")?;
                ensure!(!v.disabled, "Scheduled VFO is disabled");
                v.set_mode(j.mode);
                ensure!(
                    select_frequency(&mut next, j.vfo - 1, j.hz, rate, can_tune),
                    "Scheduled frequency is out of range"
                );
                let mut writer = Recorders::default();
                let mut meteor = None;
                let path = self
                    .dir
                    .join(format!("scheduled-{start}-{}-{:?}", j.hz, j.action));
                let mut paths = Paths::default();
                match j.action {
                    Action::Tune => {}
                    Action::Audio => paths.audio = Some(path.with_extension("wav")),
                    Action::IQ => paths.iq = Some(path.with_extension("wav")),
                    Action::Meteor => {
                        let mut cfg = options.clone();
                        cfg.decoder = Kind::Meteor;
                        cfg.decoder_vfo = j.vfo;
                        cfg.decoder_disabled = false;
                        cfg.decoder_out.clear();
                        let mut d =
                            Decoder::new(&cfg, rate, &next)?.context("Meteor unavailable")?;
                        d.control(LiveControl::Meteor(Some(path.with_extension("s"))))?;
                        meteor = Some(Box::new(d));
                    }
                }
                writer.set(paths, rate)?;
                Ok((
                    Running {
                        job: j.clone(),
                        until: start + i64::from(j.seconds),
                        center: next.center,
                        writer,
                        path,
                        part: 1,
                        written: 0,
                        meteor,
                    },
                    next,
                ))
            })();
            match run {
                Ok((running, next)) => {
                    *t = next;
                    changed = true;
                    notices.push(format!("Scheduled {:?} at {} Hz started", j.action, j.hz));
                    self.current = Some(running);
                }
                Err(e) => notices.push(format!("Skipped {} Hz ({e:#})", j.hz)),
            }
        }
        Ok((changed, notices))
    }
    pub fn write(
        &mut self,
        index: usize,
        t: &Tuning,
        iq: &[Complex32],
        frames: &[Frame],
        rate: u32,
    ) -> Result<()> {
        if let Some(r) = &mut self.current
            && r.job.vfo == index + 1
        {
            let result = if let Some(d) = &mut r.meteor {
                d.process(iq, &t.vfos[index], t.center, &mut []).map(|_| ())
            } else {
                r.write_wav(iq, frames, rate)
            };
            if result.is_err() {
                self.finish(rate)?;
            }
            result?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn job() -> Job {
        Job {
            utc: true,
            start: "2026-12-01 23:59".into(),
            seconds: 120,
            repeat: Repeat::Weekly,
            action: Action::Tune,
            ..Default::default()
        }
    }
    #[test]
    fn midnight_repeat_skips_expired_intervals() {
        let j = job();
        let t = j.first().unwrap().and_utc().timestamp();
        assert_eq!(j.occurrence(t - 1), None);
        assert_eq!(j.occurrence(t + 80), Some(t));
        assert_eq!(j.occurrence(t + 7 * 86400 + 80), Some(t + 7 * 86400));
        assert!(due(t, 120, t + 119, None));
        assert!(!due(t, 120, t + 120, None));
        assert!(!due(t, 120, t, Some(t)));
        let daily = Job {
            repeat: Repeat::Daily,
            ..j
        };
        assert_eq!(daily.occurrence(t + 86400 + 80), Some(t + 86400));
        assert!(
            Job {
                seconds: 0,
                ..daily
            }
            .validate()
            .is_err()
        );
    }
    #[test]
    fn wake_conflict_and_interruption() -> Result<()> {
        let j = job();
        let mut t = Tuning::default();
        let start = j.first()?.and_utc().timestamp();
        let mut p = Planner::default();
        p.configure(
            vec![
                j.clone(),
                Job {
                    hz: 110_000_000,
                    ..j
                },
            ],
            PathBuf::new(),
            1024000,
        )?;
        let tick = |p: &mut Planner, t: &mut Tuning, sec| {
            p.tick(start + sec, t, 1024000, true, false, &Options::default())
        };
        let (changed, msg) = tick(&mut p, &mut t, 65)?;
        assert!(changed && msg[1].contains("busy"));
        assert_eq!(t.vfos[0].offset, -100000);
        t.vfos[0].offset += 1;
        assert!(!tick(&mut p, &mut t, 66)?.0 && p.current.is_none());
        assert!(!tick(&mut p, &mut t, 1)?.0);
        assert!(!tick(&mut p, &mut t, 7 * 86400 + 120)?.0);
        Ok(())
    }
    #[test]
    fn audio_iq_and_satellite_files_are_exclusive() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("sdr-plan-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        for action in [Action::Audio, Action::IQ, Action::Meteor] {
            let j = Job { action, ..job() };
            let mut t = Tuning::default();
            let start = j.first()?.and_utc().timestamp();
            let mut p = Planner::default();
            let rate = 1024000;
            let tick = |p: &mut Planner, t: &mut Tuning| {
                p.tick(start, t, rate, true, false, &Options::default())
            };
            p.configure(vec![j.clone()], dir.clone(), rate)?;
            let (ok, msg) = tick(&mut p, &mut t)?;
            assert!(ok, "{msg:?}");
            p.write(
                0,
                &t,
                &vec![Complex32::new(0.2, 0.4); 32768],
                &[[0.1, 0.2]; 256],
                rate,
            )?;
            if action == Action::IQ {
                let active = p.current.as_mut().unwrap();
                active.written = 4_294_967_192;
                p.write(0, &t, &[Complex32::new(0.1, 0.2); 4], &[], rate)?;
            }
            p.finish(rate)?;
            let path = dir
                .join(format!("scheduled-{start}-{}-{action:?}", j.hz))
                .with_extension(if action == Action::Meteor { "s" } else { "wav" });
            if action == Action::Meteor {
                assert!(path.metadata()?.len() > 0);
            } else {
                assert_eq!(
                    hound::WavReader::open(&path)?.duration(),
                    if action == Action::Audio { 256 } else { 32768 }
                );
            }
            p.configure(vec![j], dir.clone(), rate)?;
            let mut original = Tuning::default();
            assert!(!tick(&mut p, &mut original)?.0);
            assert_eq!(original, Tuning::default());
            if action == Action::IQ {
                let next = path.with_extension("part2.wav");
                assert_eq!(hound::WavReader::open(&next)?.duration(), 4);
                std::fs::remove_file(next)?;
            }
            std::fs::remove_file(path)?;
        }
        std::fs::remove_dir(dir)?;
        Ok(())
    }
}
