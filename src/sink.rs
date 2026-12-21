//! Stereo audio and baseband sinks. Recording never replaces an existing file.
use crate::dsp::{AUDIO_RATE, Frame};
use anyhow::{Context, Result, ensure};
use hound::{SampleFormat, WavSpec, WavWriter};
use rustfft::num_complex::Complex32 as C;
use std::{
    fs::File,
    io::BufWriter,
    net::{ToSocketAddrs, UdpSocket},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Paths {
    pub audio: Option<PathBuf>,
    pub iq: Option<PathBuf>,
}
type Wav = WavWriter<BufWriter<File>>;
fn wav(path: &Path, rate: u32, float: bool) -> Result<Wav> {
    let spec = WavSpec {
        channels: 2,
        sample_rate: rate,
        bits_per_sample: if float { 32 } else { 16 },
        sample_format: if float {
            SampleFormat::Float
        } else {
            SampleFormat::Int
        },
    };
    let file = File::create_new(path)
        .with_context(|| format!("Cannot create {} (choose a new filename)", path.display()))?;
    Ok(WavWriter::new(BufWriter::new(file), spec)?)
}
fn pcm(x: f32) -> i16 {
    (x.clamp(-1., 1.) * 32767.).round() as i16
}

#[derive(Default)]
pub struct Recorders {
    audio: Option<Wav>,
    iq: Option<Wav>,
    paths: Paths,
}
impl Recorders {
    pub fn set(&mut self, paths: Paths, rate: u32) -> Result<()> {
        for (path, old, writer, r, float) in [
            (
                &paths.audio,
                &self.paths.audio,
                &mut self.audio,
                AUDIO_RATE,
                false,
            ),
            (&paths.iq, &self.paths.iq, &mut self.iq, rate, true),
        ] {
            if path != old {
                if let Some(w) = writer.take() {
                    w.finalize()?;
                }
                if let Some(path) = path {
                    *writer = Some(wav(path, r, float)?);
                }
            }
        }
        self.paths = paths;
        Ok(())
    }
    pub fn write(&mut self, iq: &[C], audio: &[Frame]) -> Result<()> {
        if let Some(w) = &mut self.iq {
            ensure!(
                (w.len() as u64 + 2 * iq.len() as u64) * 4 < 4294967200,
                "I/Q WAV reached the RIFF size limit"
            );
            for x in iq {
                w.write_sample(x.re)?;
                w.write_sample(x.im)?;
            }
        }
        if let Some(w) = &mut self.audio {
            ensure!(
                (w.len() as u64 + 2 * audio.len() as u64) * 2 < 4294967200,
                "Audio WAV reached the RIFF size limit"
            );
            for f in audio {
                w.write_sample(pcm(f[0]))?;
                w.write_sample(pcm(f[1]))?;
            }
        }
        Ok(())
    }
}

pub struct UdpSink {
    socket: UdpSocket,
}
impl UdpSink {
    pub fn open(addr: &str) -> Result<Option<Self>> {
        if addr.is_empty() {
            return Ok(None);
        }
        let dest = addr
            .to_socket_addrs()?
            .next()
            .context("No UDP destination")?;
        let socket = UdpSocket::bind(if dest.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })?;
        socket.connect(dest)?;
        Ok(Some(Self { socket }))
    }
    pub fn audio(&self, audio: &[Frame]) -> Result<()> {
        let mut buf = [0; 1280];
        for chunk in audio.chunks(320) {
            for (out, &x) in buf
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .zip(chunk.iter().flatten())
            {
                out.copy_from_slice(&pcm(x).to_le_bytes());
            }
            self.socket.send(&buf[..chunk.len() * 4])?;
        }
        Ok(())
    }
    pub fn iq(&self, iq: &[C]) -> Result<()> {
        let mut buf = [0; 1280];
        for chunk in iq.chunks(160) {
            for (out, x) in buf.as_chunks_mut::<8>().0.iter_mut().zip(chunk) {
                out[..4].copy_from_slice(&x.re.to_le_bytes());
                out[4..].copy_from_slice(&x.im.to_le_bytes());
            }
            self.socket.send(&buf[..chunk.len() * 8])?;
        }
        Ok(())
    }
}
