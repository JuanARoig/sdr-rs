//! Bounded, opt-in capture history. Snapshots share immutable blocks with
//! the live ring, so disk latency cannot block the receiver's sample clock.
use crate::dsp::{AUDIO_RATE, Frame};
use anyhow::{Context, Result, ensure};
use rustfft::num_complex::Complex32;
use std::{
    collections::VecDeque, fs::File, io::BufWriter, path::PathBuf, sync::Arc, thread::JoinHandle,
};

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    pub seconds: u32,
    pub iq: bool,
}
pub const LIMIT: usize = if cfg!(target_os = "android") {
    128 << 20
} else {
    256 << 20
};
impl Config {
    pub fn sizes(self, rate: u32) -> Result<(usize, usize)> {
        ensure!(
            matches!(self.seconds, 0 | 15..=60),
            "Choose 15 to 60 seconds"
        );
        let audio = self.seconds as usize * AUDIO_RATE as usize;
        let iq = if self.iq {
            u64::from(self.seconds) * u64::from(rate)
        } else {
            0
        };
        ensure!(
            iq * 2 + audio as u64 * 4 <= LIMIT as u64,
            "Replay needs more than {} MiB. Shorten the window or disable I/Q.",
            LIMIT >> 20
        );
        Ok((audio, iq as usize))
    }
}

#[derive(Default, Clone)]
struct Ring {
    chunks: VecDeque<Arc<[u8]>>,
    skip: usize,
    bytes: usize,
    cap: usize,
}
pub(crate) fn retention(cap: usize, bytes: usize) -> (usize, usize) {
    (bytes.saturating_sub(cap), bytes.min(cap))
}
impl Ring {
    fn push(&mut self, mut block: Vec<u8>) {
        if self.cap == 0 || block.is_empty() {
            return;
        }
        if block.len() >= self.cap {
            block.drain(..block.len() - self.cap);
            self.chunks.clear();
            self.skip = 0;
            self.bytes = 0;
        }
        self.bytes += block.len();
        self.chunks.push_back(block.into());
        let (skip, keep) = retention(self.cap, self.bytes);
        self.skip += skip;
        self.bytes = keep;
        while self.chunks.front().is_some_and(|c| c.len() <= self.skip) {
            self.skip -= self.chunks.pop_front().unwrap().len();
        }
    }
    fn slice(&self, rate: u32, width: usize, window: Window) -> Result<Self> {
        let mut part = self.clone();
        let (offset, len) = clip(self.bytes / width, rate, window)
            .context("No samples in the selected time range")?;
        part.skip += offset * width;
        part.bytes = len * width;
        while part.chunks.front().is_some_and(|c| c.len() <= part.skip) {
            part.skip -= part.chunks.pop_front().unwrap().len()
        }
        Ok(part)
    }
    fn write(&self, file: File, rate: u32, iq: bool) -> Result<()> {
        let bits = if iq { 8 } else { 16 };
        let mut w = hound::WavWriter::new(
            BufWriter::new(file),
            hound::WavSpec {
                channels: 2,
                sample_rate: rate,
                bits_per_sample: bits,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        let mut left = self.bytes;
        for (index, c) in self.chunks.iter().enumerate() {
            if left == 0 {
                break;
            }
            let start = if index == 0 { self.skip } else { 0 };
            let c = &c[..c.len().min(start + left)];
            left -= c.len() - start;
            if iq {
                for &byte in &c[start..] {
                    w.write_sample(byte as i8)?;
                }
            } else {
                for pair in c[start..].as_chunks::<2>().0 {
                    w.write_sample(i16::from_le_bytes([pair[0], pair[1]]))?;
                }
            }
        }
        w.finalize()?;
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Replay {
    audio: Ring,
    iq: Ring,
    writer: Option<JoinHandle<Result<PathBuf>>>,
}
impl Replay {
    pub fn configure(&mut self, cfg: Config, rate: u32) -> Result<()> {
        let (audio, iq) = cfg.sizes(rate)?;
        self.audio = Ring {
            cap: audio * 4,
            ..Default::default()
        };
        self.iq = Ring {
            cap: iq * 2,
            ..Default::default()
        };
        Ok(())
    }
    pub fn retuned(&mut self) {
        self.iq = Ring {
            cap: self.iq.cap,
            ..Default::default()
        };
    }
    pub fn push(&mut self, frames: &[Frame], iq: &[Complex32]) {
        if self.audio.cap != 0 {
            self.audio.push(
                frames
                    .iter()
                    .flatten()
                    .flat_map(|v| ((v.clamp(-1., 1.) * 32767.).round() as i16).to_le_bytes())
                    .collect(),
            );
        }
        if self.iq.cap != 0 {
            self.iq.push(
                iq.iter()
                    .flat_map(|v| [v.re, v.im])
                    .map(|v| (v * 128.).round() as i8 as u8)
                    .collect(),
            );
        }
    }
    pub fn available_ms(&self, rate: u32) -> u32 {
        (self.iq.bytes as u64 * 500 / u64::from(rate.max(1))) as u32
    }
    #[cfg(test)]
    pub fn save(&mut self, iq: bool, rate: u32, path: PathBuf) -> Result<()> {
        self.export(iq, rate, path, Window::default())
    }
    pub fn export(&mut self, iq: bool, rate: u32, path: PathBuf, window: Window) -> Result<()> {
        ensure!(
            self.writer.is_none(),
            "Wait for the previous replay to finish"
        );
        let ring = if iq { &self.iq } else { &self.audio };
        ensure!(ring.bytes > 0, "No replay samples yet");
        let snapshot = ring.slice(
            if iq { rate } else { AUDIO_RATE },
            if iq { 2 } else { 4 },
            window,
        )?;
        #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
        let destination = crate::android_usb::current_folder();
        self.writer = Some(
            std::thread::Builder::new()
                .name("save-replay".into())
                .spawn(move || {
                    #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
                    let f = {
                        crate::android_usb::set_folder(destination);
                        crate::android_usb::create_wav(&path)?
                    };
                    #[cfg(not(all(target_os = "android", feature = "gui", feature = "rtl")))]
                    let f = File::create_new(&path)
                        .with_context(|| format!("Cannot create {}", path.display()))?;
                    snapshot.write(f, if iq { rate } else { AUDIO_RATE }, iq)?;
                    Ok(path)
                })?,
        );
        Ok(())
    }
    pub fn result(&mut self, wait: bool) -> Option<Result<PathBuf>> {
        if !wait && !self.writer.as_ref()?.is_finished() {
            return None;
        }
        Some(
            self.writer
                .take()?
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Replay writer failed"))),
        )
    }
}
impl Drop for Replay {
    fn drop(&mut self) {
        let _ = self.result(true);
    }
}

/// Read a window measured from the end, without flattening the retained I/Q.
pub(crate) fn history_skip(bytes: usize, delay: usize, count: usize) -> Option<usize> {
    if count == 0 || count > delay || delay > bytes / 2 {
        return None;
    }
    Some((delay - count) * 2)
}
fn history_block(ring: &Ring, delay: usize, count: usize, out: &mut Vec<Complex32>) -> bool {
    out.clear();
    let Some(mut skip) = history_skip(ring.bytes, delay, count) else {
        return false;
    };
    out.resize(count, Complex32::ZERO);
    let mut end = count;
    for block in ring.chunks.iter().rev() {
        if skip >= block.len() {
            skip -= block.len();
            continue;
        }
        let right = block.len() - skip;
        let n = (right / 2).min(end);
        for (pair, z) in block[right - n * 2..right]
            .as_chunks::<2>()
            .0
            .iter()
            .zip(&mut out[end - n..end])
        {
            *z = Complex32::new(pair[0] as i8 as f32 / 128., pair[1] as i8 as f32 / 128.);
        }
        end -= n;
        if end == 0 {
            return true;
        }
        skip = 0;
    }
    false
}

pub(crate) struct Preview {
    pub index: usize,
    pub hz: u64,
    channel: crate::dsp::Channel,
    iq: Vec<Complex32>,
    pub frames: Vec<Frame>,
}
impl Preview {
    pub fn new(
        index: usize,
        hz: u64,
        t: &crate::engine::Tuning,
        rate: u32,
        phase: u64,
    ) -> Result<Self> {
        let mut config = t.vfos.get(index).context("Select a channel")?.clone();
        config.offset =
            i32::try_from(i128::from(hz) - i128::from(t.center)).context("Outside the capture")?;
        ensure!(
            !config.disabled && config.in_capture(rate),
            "Choose a channel inside the I/Q history"
        );
        ensure!(
            !config.auxiliary
                && config.route != crate::dsp::Route::Silent
                && config.mode != crate::dsp::Mode::RAW,
            "Select a demodulated audio channel"
        );
        config.decode_rds = false;
        Ok(Self {
            index,
            hz,
            channel: crate::dsp::Channel::with_phase(&config, rate, phase),
            iq: vec![],
            frames: vec![],
        })
    }
    pub fn process(
        &mut self,
        replay: &Replay,
        v: &crate::dsp::Vfo,
        rate: u32,
        delay_ms: u32,
        n: usize,
        noise: &crate::scan::Noise,
    ) -> bool {
        let delay = (u64::from(rate) * u64::from(delay_ms) / 1000) as usize;
        if !history_block(&replay.iq, delay, n, &mut self.iq) {
            return false;
        }
        self.channel
            .monitor_controls(v, noise.threshold(v.bandwidth, rate));
        self.channel.process(&self.iq, &mut self.frames);
        for frame in &mut self.frames {
            *frame = v.route.apply(*frame);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn buffered_tuner_uses_saved_samples_and_does_not_move_the_radio() -> Result<()> {
        let mut replay = Replay::default();
        let rate = 1024000;
        replay.configure(
            Config {
                seconds: 15,
                iq: true,
            },
            rate,
        )?;
        let t = crate::engine::Tuning::default();
        let hz = t.center + 125000;
        let mut p = Preview::new(0, hz, &t, rate, 0)?;
        assert!(Preview::new(0, t.center + rate as u64, &t, rate, 0).is_err());
        let mut phase = 0.0f32;
        let signal: Vec<_> = (0..102400)
            .map(|i| {
                let wave = (std::f32::consts::TAU * 1000. * i as f32 / rate as f32).sin();
                phase = (phase + std::f32::consts::TAU * (125000. + 30000. * wave) / rate as f32)
                    % std::f32::consts::TAU;
                Complex32::from_polar(0.8, phase)
            })
            .collect();
        replay.push(&[], &signal);
        let noise = crate::scan::Noise::default();
        assert!(p.process(&replay, &t.vfos[0], rate, 100, signal.len(), &noise));
        assert_eq!(p.frames.len(), 4800);
        assert!(
            p.frames
                .iter()
                .skip(1000)
                .any(|frame| frame[0].abs() > 0.01)
        );
        assert_eq!(t.vfos[0].offset, 0);
        replay.retuned();
        assert!(!p.process(&replay, &t.vfos[0], rate, 100, signal.len(), &noise));
        Ok(())
    }
    #[test]
    fn history_is_bounded_even_with_an_evicted_partial_chunk() {
        let mut ring = Ring {
            cap: 10,
            ..Default::default()
        };
        ring.push(vec![1, 0, 2, 0, 3, 0]);
        ring.push(vec![4, 0, 5, 0, 6, 0]);
        let mut out = vec![];
        assert!(history_block(&ring, 5, 4, &mut out));
        assert_eq!(
            out.iter().map(|z| z.re * 128.).collect::<Vec<_>>(),
            [2., 3., 4., 5.]
        );
        assert!(history_block(&ring, 1, 1, &mut out));
        assert_eq!(out[0].re * 128., 6.);
        for (ms, n) in [(0, 0), (1, 2), (6, 1), (usize::MAX, 1)] {
            assert!(!history_block(&ring, ms, n, &mut out));
            assert!(out.is_empty());
        }
    }
    #[test]
    fn partial_blocks_and_snapshot_are_sample_exact() {
        let mut ring = Ring {
            cap: 16,
            ..Default::default()
        };
        let mut seq = vec![];
        for i in 1..=64 {
            let data = vec![i; 2 * (i as usize % 11 + 1)];
            ring.push(data.clone());
            seq.extend(data);
            let mut actual: Vec<_> = ring.chunks.iter().flat_map(|c| c.iter().copied()).collect();
            actual.drain(..ring.skip);
            assert_eq!(actual, seq[seq.len().saturating_sub(16)..]);
        }
    }
    #[test]
    fn saving_during_reception_preserves_both_channels() -> Result<()> {
        let mut r = Replay::default();
        assert!(
            Config {
                seconds: 60,
                iq: true
            }
            .sizes(64_000_000)
            .is_err()
        );
        r.configure(
            Config {
                seconds: 15,
                iq: true,
            },
            8000,
        )?;
        for iq in [false, true] {
            let path = std::env::temp_dir().join(format!("replay-{}-{iq}.wav", std::process::id()));
            r.push(&[[0.5, -0.5]; 4], &[Complex32::new(-0.5, 0.5); 5]);
            r.save(iq, 8000, path.clone())?;
            r.configure(
                Config {
                    seconds: 15,
                    iq: true,
                },
                8000,
            )?;
            assert_eq!(r.result(true).unwrap()?, path);
            let mut w = hound::WavReader::open(&path)?;
            if iq {
                assert_eq!(w.duration(), 5);
                assert_eq!(w.spec().sample_rate, 8000);
                assert_eq!(
                    w.samples::<i8>().take(2).collect::<Result<Vec<_>, _>>()?,
                    [-64, 64]
                );
            } else {
                assert_eq!(w.duration(), 4);
                assert_eq!(
                    w.samples::<i16>().take(2).collect::<Result<Vec<_>, _>>()?,
                    [16384, -16384]
                );
            }
            drop(w);
            std::fs::remove_file(path)?;
        }
        Ok(())
    }
}

/// Seconds before the live edge. Zero length selects all earlier samples.
#[derive(Clone, Copy, Debug, Default)]
pub struct Window {
    pub end: u32,
    pub length: u32,
}
pub(crate) fn clip(frames: usize, rate: u32, w: Window) -> Option<(usize, usize)> {
    let samples = |s: u32| (s as usize).saturating_mul(rate as usize);
    let end = frames.checked_sub(samples(w.end))?;
    let n = if w.length == 0 {
        end
    } else {
        end.min(samples(w.length))
    };
    (n > 0).then_some((end - n, n))
}
#[test]
fn clip_across_evicted_chunks() -> Result<()> {
    let mut r = Ring {
        cap: 16,
        ..Default::default()
    };
    for i in 0..4 {
        r.push(vec![i; 6])
    }
    let part = r.slice(1, 2, Window { end: 2, length: 3 })?;
    assert_eq!(
        (part.bytes, part.skip, part.chunks[0][part.skip]),
        (6, 2, 2)
    );
    assert_eq!(r.bytes, 16);
    assert!(r.slice(1, 2, Window { end: 8, length: 0 }).is_err());
    assert_eq!(clip(123, 48, Window::default()), Some((0, 123)));
    Ok(())
}

#[test]
fn exported_excerpt_preserves_live_history() -> Result<()> {
    let mut replay = Replay::default();
    replay.configure(
        Config {
            seconds: 15,
            iq: true,
        },
        48000,
    )?;
    for i in 0..5 {
        let block = vec![Complex32::new(0., 0.); 48000];
        replay.push(&vec![[i as f32 / 8., 0.]; 48000], &block);
    }
    for iq in [false, true] {
        let path = std::env::temp_dir().join(format!("clip-{}-{iq}.wav", std::process::id()));
        replay.export(iq, 48000, path.clone(), Window { end: 1, length: 2 })?;
        replay.result(true).unwrap()?;
        let mut wav = hound::WavReader::open(&path)?;
        assert_eq!(wav.duration(), 96000);
        if !iq {
            let mut it = wav.samples::<i16>();
            assert_eq!(it.next().unwrap()?, 8192);
            assert!(it.nth(95999).unwrap()? >= 12286);
        }
        drop(wav);
        std::fs::remove_file(path)?;
        assert_eq!(replay.available_ms(48000), 5000);
    }
    Ok(())
}
