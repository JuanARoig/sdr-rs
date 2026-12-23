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
        for (index, c) in self.chunks.iter().enumerate() {
            let start = if index == 0 { self.skip } else { 0 };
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
    pub fn save(&mut self, iq: bool, rate: u32, path: PathBuf) -> Result<()> {
        ensure!(
            self.writer.is_none(),
            "Wait for the previous replay to finish"
        );
        let ring = if iq { &self.iq } else { &self.audio };
        ensure!(ring.bytes > 0, "No replay samples yet");
        let snapshot = ring.clone();
        self.writer = Some(
            std::thread::Builder::new()
                .name("save-replay".into())
                .spawn(move || {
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

#[cfg(test)]
mod tests {
    use super::*;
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
