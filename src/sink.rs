//! Stereo audio and baseband sinks. Recording never replaces an existing file.
use crate::dsp::{AUDIO_RATE, Frame};
use anyhow::{Context, Result, ensure};
use hound::{SampleFormat, WavSpec, WavWriter};
use rustfft::num_complex::Complex32 as C;
use serde::{Deserialize, Serialize};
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
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, clap::ValueEnum)]
pub enum Encoding {
    Pcm8,
    Pcm16,
    Pcm24,
    Pcm32,
    Float32,
}
impl Encoding {
    pub const ALL: [Self; 5] = [
        Self::Pcm8,
        Self::Pcm16,
        Self::Pcm24,
        Self::Pcm32,
        Self::Float32,
    ];
    fn bits(self) -> u16 {
        match self {
            Self::Pcm8 => 8,
            Self::Pcm16 => 16,
            Self::Pcm24 => 24,
            _ => 32,
        }
    }
    fn write(self, w: &mut Wav, x: f32) -> Result<()> {
        if self == Self::Float32 {
            w.write_sample(x)?;
        } else {
            let peak = ((1u64 << (self.bits() - 1)) - 1) as f64;
            w.write_sample((x.clamp(-1., 1.) as f64 * peak).round() as i32)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RecordOptions {
    pub audio_rate: u32,
    pub muted: bool,
    pub gain_db: f32,
    pub audio: Encoding,
    pub iq: Encoding,
    pub mono: bool,
    /// Zero-based channel, or None for the whole mix.
    pub vfo: Option<usize>,
    pub skip_silence: bool,
    pub threshold_db: f32,
    pub hang_ms: u32,
}
impl Default for RecordOptions {
    fn default() -> Self {
        Self {
            audio_rate: AUDIO_RATE,
            muted: false,
            gain_db: 0.,
            audio: Encoding::Pcm16,
            iq: Encoding::Float32,
            mono: false,
            vfo: None,
            skip_silence: false,
            threshold_db: -60.,
            hang_ms: 250,
        }
    }
}
#[derive(Default)]
struct SilenceGate {
    remaining: u32,
}
impl SilenceGate {
    fn keep(&mut self, peak: f32, threshold: f32, hang: u32) -> bool {
        if peak >= threshold {
            self.remaining = hang;
            true
        } else if self.remaining > 0 {
            self.remaining -= 1;
            true
        } else {
            false
        }
    }
}
type Wav = WavWriter<BufWriter<File>>;
fn wav(path: &Path, rate: u32, encoding: Encoding, channels: u16) -> Result<Wav> {
    let spec = WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: encoding.bits(),
        sample_format: if encoding == Encoding::Float32 {
            SampleFormat::Float
        } else {
            SampleFormat::Int
        },
    };
    let file = File::create_new(path)
        .with_context(|| format!("Cannot create {} (choose a new filename)", path.display()))?;
    Ok(WavWriter::new(BufWriter::new(file), spec)?)
}
fn capacity(w: &Wav, count: usize) -> Result<()> {
    let spec = w.spec();
    let bytes = (w.len() as u64 + u64::from(spec.channels) * count as u64)
        * u64::from(spec.bits_per_sample / 8);
    ensure!(bytes < 4294967200, "WAV reached the RIFF size limit");
    Ok(())
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Meter {
    pub recording: bool,
    pub seconds: f64,
    pub peaks: [f32; 2],
}
#[derive(Default)]
pub struct Recorders {
    peaks: [f32; 2],
    audio: Option<Wav>,
    iq: Option<Wav>,
    paths: Paths,
    opts: RecordOptions,
    gate: SilenceGate,
    converter: Option<crate::dsp::Resampler>,
    converted: Vec<Frame>,
}
impl Recorders {
    pub fn meter(&mut self) -> Meter {
        let duration = |w: &Wav| f64::from(w.duration()) / f64::from(w.spec().sample_rate);
        Meter {
            recording: self.active(),
            seconds: self
                .audio
                .iter()
                .chain(self.iq.iter())
                .map(duration)
                .fold(0., f64::max),
            peaks: std::mem::take(&mut self.peaks),
        }
    }
    pub fn switch(
        &mut self,
        job: Option<crate::options::RecorderProfile>,
        rate: u32,
        count: usize,
    ) -> Result<()> {
        let Some(job) = job else {
            return self.set(Paths::default(), rate);
        };
        ensure!(!self.active(), "Recorder is already running");
        ensure!(
            job.options.vfo.is_none_or(|i| i < count),
            "Missing recorder channel"
        );
        ensure!(
            !job.audio.is_empty() || !job.iq.is_empty(),
            "Choose a new audio or I/Q path"
        );
        let mut next = Self::default();
        let paths = Paths {
            audio: (!job.audio.is_empty()).then(|| job.audio.into()),
            iq: (!job.iq.is_empty()).then(|| job.iq.into()),
        };
        next.configure(paths, rate, job.options)?;
        *self = next;
        Ok(())
    }

    pub fn active(&self) -> bool {
        self.audio.is_some() || self.iq.is_some()
    }
    pub fn set(&mut self, paths: Paths, rate: u32) -> Result<()> {
        self.configure(paths, rate, self.opts)
    }
    pub fn selected(&self) -> Option<usize> {
        self.audio.as_ref().and(self.opts.vfo)
    }
    pub fn configure(&mut self, paths: Paths, rate: u32, opts: RecordOptions) -> Result<()> {
        ensure!(
            self.opts == opts || self.paths == Paths::default(),
            "Stop recording to change format"
        );
        ensure!(
            (-120.0..=24.).contains(&opts.gain_db)
                && (-120.0..=0.).contains(&opts.threshold_db)
                && opts.hang_ms <= 60000,
            "Invalid recording gain or silence gate"
        );
        ensure!(
            matches!(
                opts.audio_rate,
                8000 | 12000 | 16000 | 22050 | 24000 | 32000 | 44100 | 48000 | 96000 | 192000
            ),
            "Invalid recorder rate"
        );
        let change_audio = paths.audio != self.paths.audio;
        let change_iq = paths.iq != self.paths.iq;
        if let (Some(audio), Some(iq)) = (&paths.audio, &paths.iq)
            && change_audio
            && change_iq
        {
            ensure!(audio != iq, "Audio and I/Q need different files");
            // Avoid creating a stray audio file on a known I/Q collision.
            // wav() still uses create_new for both opens.
            ensure!(
                !iq.try_exists()?,
                "Cannot create {} (choose a new filename)",
                iq.display()
            );
        }
        // Prepare both replacements before touching either live writer.
        let audio = if change_audio && let Some(path) = &paths.audio {
            Some(wav(
                path,
                opts.audio_rate,
                opts.audio,
                if opts.mono { 1 } else { 2 },
            )?)
        } else {
            None
        };
        let iq = if change_iq && let Some(path) = &paths.iq {
            Some(wav(path, rate, opts.iq, 2)?)
        } else {
            None
        };
        self.commit(paths, opts, audio, iq)
    }

    pub(crate) fn paths(&self) -> &Paths {
        &self.paths
    }

    fn commit(
        &mut self,
        paths: Paths,
        opts: RecordOptions,
        audio: Option<Wav>,
        iq: Option<Wav>,
    ) -> Result<()> {
        // finalize consumes its writer. Always publish the resulting paths,
        // even if finalizing one of the retired files reports an error.
        let mut retired = [None, None];
        if paths.audio != self.paths.audio {
            self.gate = SilenceGate::default();
            self.converter = (audio.is_some() && opts.audio_rate != AUDIO_RATE).then(|| {
                crate::dsp::Resampler::new(
                    AUDIO_RATE,
                    1,
                    opts.audio_rate,
                    0.45 * opts.audio_rate.min(AUDIO_RATE) as f32,
                    127,
                )
            });
            self.peaks = [0.; 2];
            retired[0] = std::mem::replace(&mut self.audio, audio);
        }
        if paths.iq != self.paths.iq {
            retired[1] = std::mem::replace(&mut self.iq, iq);
        }
        self.opts = opts;
        self.paths = paths;
        let mut result = Ok(());
        for writer in retired.into_iter().flatten() {
            if let Err(e) = writer.finalize() {
                result = Err(e).context("Could not finalize recording");
            }
        }
        result
    }
    pub fn write(&mut self, iq: &[C], audio: &[Frame]) -> Result<()> {
        if let Some(w) = &mut self.iq {
            capacity(w, iq.len())?;
            for x in iq {
                self.opts.iq.write(w, x.re)?;
                self.opts.iq.write(w, x.im)?;
            }
        }
        if let Some(w) = &mut self.audio {
            let audio = if let Some(filter) = &mut self.converter {
                self.converted.clear();
                for &[a, b] in audio {
                    filter.push(C::new(a, b), |s| self.converted.push([s.re, s.im]));
                }
                &self.converted[..]
            } else {
                audio
            };
            capacity(w, audio.len())?;
            let threshold = 10f32.powf(self.opts.threshold_db / 20.);
            let hang = ((self.opts.hang_ms as u64 * self.opts.audio_rate as u64) / 1000) as u32;
            let gain = if self.opts.muted {
                0.
            } else {
                10f32.powf(self.opts.gain_db / 20.)
            };
            for &[l, r] in audio {
                let (l, r) = ((l * gain).clamp(-1., 1.), (r * gain).clamp(-1., 1.));
                let avg = (l + r) * 0.5;
                self.peaks[0] = self.peaks[0].max(if self.opts.mono { avg.abs() } else { l.abs() });
                self.peaks[1] = self.peaks[1].max(if self.opts.mono { avg.abs() } else { r.abs() });
                let peak = if self.opts.mono {
                    avg.abs()
                } else {
                    l.abs().max(r.abs())
                };
                if self.opts.skip_silence && !self.gate.keep(peak, threshold, hang) {
                    continue;
                }
                if self.opts.mono {
                    self.opts.audio.write(w, avg)?;
                } else {
                    self.opts.audio.write(w, l)?;
                    self.opts.audio.write(w, r)?;
                }
            }
        }
        Ok(())
    }
}

/// Format a single portable file name. Paths are handled separately.
pub fn recording_name(
    template: &str,
    utc: bool,
    audio: bool,
    settings: &crate::engine::Settings,
    now: std::time::SystemTime,
) -> Result<String> {
    recording_name_for(
        template,
        utc,
        audio,
        &settings.tuning,
        settings.recording.vfo,
        now,
    )
}
pub(crate) fn recording_name_for(
    template: &str,
    utc: bool,
    audio: bool,
    t: &crate::engine::Tuning,
    channel_index: Option<usize>,
    now: std::time::SystemTime,
) -> Result<String> {
    use chrono::{DateTime, Local, Utc};
    let dt = DateTime::<Utc>::from(now);
    let format = |fmt: &str| {
        if utc {
            dt.format(fmt).to_string()
        } else {
            dt.with_timezone(&Local).format(fmt).to_string()
        }
    };
    let mut hz = t.center;
    let mut channel = if audio { "Mix" } else { "IQ" }.to_owned();
    let mut mode = channel.clone();
    if audio && let Some(i) = channel_index {
        let v = t.vfos.get(i).context("Recording VFO unavailable")?;
        hz = hz.saturating_add_signed(v.offset as i64);
        channel = if v.name.trim().is_empty() {
            format!("VFO{}", i + 1)
        } else {
            v.name.clone()
        };
        mode = format!("{:?}", v.mode);
    }
    let name = template
        .replace("{type}", if audio { "audio" } else { "baseband" })
        .replace("{year}", &format("%Y"))
        .replace("{month}", &format("%m"))
        .replace("{day}", &format("%d"))
        .replace("{hour}", &format("%H"))
        .replace("{minute}", &format("%M"))
        .replace("{second}", &format("%S"))
        .replace("{date}", &format("%Y-%m-%d"))
        .replace("{time}", &format("%H-%M-%S"))
        .replace("{ms}", &format("%3f"))
        .replace("{kind}", if audio { "Audio" } else { "Baseband" })
        .replace("{hz}", &hz.to_string())
        .replace("{mode}", &mode)
        .replace("{vfo}", &channel);
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    ensure!(
        !stem.is_empty()
            && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !(stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit())
            && !name.ends_with([' ', '.'])
            && name.len() <= 255
            && !name
                .chars()
                .any(|c| c.is_control() || r#"/\:*?"<>|{}"#.contains(c)),
        "Invalid file name or unknown template field"
    );
    Ok(name)
}
pub struct UdpSink {
    socket: UdpSocket,
}
impl UdpSink {
    pub(crate) fn baseband(
        &self,
        iq: &[C],
        sample: crate::stream::Sample,
        packet: usize,
    ) -> Result<()> {
        self.send(iq.iter().map(|z| [z.re, z.im]), sample, false, packet)
    }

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
    pub fn send(
        &self,
        frames: impl Iterator<Item = Frame>,
        sample: crate::stream::Sample,
        mono: bool,
        packet: usize,
    ) -> Result<()> {
        use crate::stream::Sample;
        let width = match sample {
            Sample::I8 => 1,
            Sample::I16 => 2,
            _ => 4,
        } * if mono { 1 } else { 2 };
        ensure!(
            (width..=65507).contains(&packet),
            "Invalid UDP payload size"
        );
        let mut bytes = Vec::with_capacity(packet);
        for [l, r] in frames {
            if bytes.len() + width > packet {
                self.socket.send(&bytes)?;
                bytes.clear();
            }
            if mono {
                sample.encode((l + r) * 0.5, &mut bytes);
            } else {
                sample.encode(l, &mut bytes);
                sample.encode(r, &mut bytes);
            }
        }
        if !bytes.is_empty() {
            self.socket.send(&bytes)?;
        }
        Ok(())
    }
    pub fn audio(&self, audio: &[Frame]) -> Result<()> {
        self.send(
            audio.iter().copied(),
            crate::stream::Sample::I16,
            false,
            1280,
        )
    }
    pub fn iq(&self, iq: &[C]) -> Result<()> {
        self.send(
            iq.iter().map(|x| [x.re, x.im]),
            crate::stream::Sample::F32,
            false,
            1280,
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_utc_filename_uses_the_selected_dial() {
        let mut s = crate::engine::Settings::default();
        s.recording.vfo = Some(0);
        s.tuning.vfos[0].offset = -100000;
        let name = |tpl: &str, audio| recording_name(tpl, true, audio, &s, std::time::UNIX_EPOCH);
        assert_eq!(
            name("{kind}_{date}_{time}_{ms}_{vfo}_{mode}_{hz}.wav", true).unwrap(),
            "Audio_1970-01-01_00-00-00_000_VFO1_NFM_99900000.wav"
        );
        assert_eq!(name("{kind}_{hz}", false).unwrap(), "Baseband_100000000");
        for bad in ["../escape", "{x}", "C:\\a", "NUL.wav", ""] {
            assert!(name(bad, true).is_err());
        }
    }
}
