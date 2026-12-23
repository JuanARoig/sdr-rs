//! Desktop helper protocol. Keep codec libraries and their native dependencies out of mobile builds.
use super::*;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};

pub(super) struct Program {
    child: Child,
    tx: SyncSender<Vec<u8>>,
    rx: Receiver<Vec<Frame>>,
    audio: VecDeque<Frame>,
}
impl Program {
    pub fn start(opt: &Options) -> Result<Option<Self>> {
        if opt.decoder != Kind::Dab || !opt.dab_audio {
            return Ok(None);
        }
        ensure!(
            !cfg!(any(target_os = "ios", target_os = "android")),
            "DAB audio requires the desktop helper"
        );
        let binary = std::env::var_os("SDR_RS_DAB").unwrap_or_else(|| "sdr-rs-dab".into());
        let mut child = Command::new(binary)
            .arg(&opt.dab_service)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Install sdr-rs-dab to play DAB audio")?;
        let mut write = child.stdin.take().context("DAB input")?;
        let mut read = child.stdout.take().context("DAB audio")?;
        let (tx, iq) = mpsc::sync_channel::<Vec<u8>>(64);
        let (frames, rx) = mpsc::sync_channel(24);
        std::thread::spawn(move || {
            while let Ok(block) = iq.recv() {
                if write.write_all(&block).is_err() {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while read.read_exact(&mut buf).is_ok() {
                let samples = buf
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|x| {
                        std::array::from_fn(|i| {
                            let v = f32::from_le_bytes(x[i * 4..i * 4 + 4].try_into().unwrap());
                            if v.is_finite() { v.clamp(-1., 1.) } else { 0. }
                        })
                    })
                    .collect();
                if frames.send(samples).is_err() {
                    break;
                }
            }
        });
        Ok(Some(Self {
            child,
            tx,
            rx,
            audio: VecDeque::new(),
        }))
    }
    pub fn play(&mut self, iq: &[C], v: &Vfo, out: &mut [Frame]) -> Result<()> {
        ensure!(self.child.try_wait()?.is_none(), "DAB decoder exited");
        let bytes = iq
            .iter()
            .flat_map(|s| [s.re, s.im])
            .flat_map(f32::to_le_bytes)
            .collect();
        self.tx.try_send(bytes).map_err(|_| {
            anyhow::anyhow!("DAB helper stopped or overloaded. Use real-time playback.")
        })?;
        for block in self.rx.try_iter().take(24) {
            self.audio.extend(block);
        }
        if self.audio.len() > 96000 {
            self.audio.drain(..self.audio.len() - 48000);
        }
        for y in out {
            let f = self.audio.pop_front().unwrap_or_default();
            *y = if v.muted {
                [0.; 2]
            } else {
                f.map(|x| x * v.volume)
            };
        }
        Ok(())
    }
}
impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
