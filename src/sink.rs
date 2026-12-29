//! Stereo audio and baseband sinks. Recording never replaces an existing file.
use crate::dsp::{AUDIO_RATE, Frame};
use anyhow::{Context, Result, ensure};
use hound::{SampleFormat, WavSpec, WavWriter};
use rustfft::num_complex::Complex32 as C;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{BufWriter, Write},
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
    pub(crate) fn bits(self) -> u16 {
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
    /// Zero keeps a single WAV. Otherwise rotate at a whole-frame payload boundary.
    pub split_mib: u32,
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
            split_mib: 0,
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
    #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
    let file = crate::android_usb::create_wav(path)?;
    #[cfg(not(all(target_os = "android", feature = "gui", feature = "rtl")))]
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

/// Leave room for the largest header and align to complete frames.
pub(crate) fn part_frames(mib: u32, bytes: u32) -> u32 {
    ((u64::from(mib) << 20).min(4_294_967_199) / u64::from(bytes.max(1))) as u32
}
// A zero limit disables splitting. A full part needs a successful rotation
// before any more frames can be accepted.
pub(crate) fn part_room(limit: u32, used: u32, pending: usize) -> usize {
    if limit == 0 {
        pending
    } else {
        pending.min(limit.saturating_sub(used) as usize)
    }
}

#[derive(Default)]
struct Series {
    part: u32,
    prior: u64,
    limit: u32,
}
impl Series {
    fn new(mib: u32, writer: &Option<Wav>) -> Self {
        let limit = writer.as_ref().map_or(0, |w| {
            let s = w.spec();
            part_frames(
                mib,
                u32::from(s.bits_per_sample / 8) * u32::from(s.channels),
            )
        });
        Self {
            limit,
            ..Default::default()
        }
    }
    fn room(&mut self, w: &mut Wav, path: &Path, enc: Encoding) -> Result<usize> {
        if self.limit == 0 {
            return Ok(usize::MAX);
        }
        if w.duration() >= self.limit {
            let n = self
                .part
                .checked_add(1)
                .filter(|n| *n < u32::MAX)
                .context("Too many WAV parts")?;
            let mut name = path
                .file_stem()
                .context("Missing recording name")?
                .to_os_string();
            name.push(format!(".part{:04}.wav", n + 1));
            let spec = w.spec();
            let next = wav(
                &path.with_file_name(name),
                spec.sample_rate,
                enc,
                spec.channels,
            )?;
            self.prior += u64::from(w.duration());
            self.part = n;
            std::mem::replace(w, next).finalize()?;
        }
        Ok(part_room(self.limit, w.duration(), usize::MAX))
    }
    fn seconds(&self, w: &Wav) -> f64 {
        (self.prior + u64::from(w.duration())) as f64 / f64::from(w.spec().sample_rate)
    }
}
#[derive(Clone, Copy, Default, Debug)]
pub struct Meter {
    pub recording: bool,
    pub seconds: f64,
    pub peaks: [f32; 2],
}
pub(crate) fn marker_ms(frames: u32, rate: u32) -> Option<u64> {
    (u64::from(frames.checked_sub(1)?) * 1000).checked_div(u64::from(rate))
}
#[derive(Default)]
pub struct Recorders {
    annotations: [Option<(PathBuf, File, u16)>; 2],
    peaks: [f32; 2],
    audio_parts: Series,
    iq_parts: Series,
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
        Meter {
            recording: self.active(),
            seconds: self
                .audio
                .as_ref()
                .map_or(0., |w| self.audio_parts.seconds(w))
                .max(self.iq.as_ref().map_or(0., |w| self.iq_parts.seconds(w))),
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
            self.opts == opts || self.paths == Paths::default() || paths == Paths::default(),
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

    /// Store offsets in each part's own sample clock, after silence gating and resampling.
    pub(crate) fn mark(&mut self) -> Result<()> {
        self.annotate(None)
    }
    pub(crate) fn gap(&mut self, lost: u64, elapsed: u64) -> Result<()> {
        if !self.active() {
            return Ok(());
        }
        self.annotate(Some(if lost != 0 {
            ("IQ", lost)
        } else {
            ("READ", elapsed)
        }))
    }
    fn annotate(&mut self, lost: Option<(&str, u64)>) -> Result<()> {
        ensure!(self.active(), "No active WAV recording");
        for (i, (wav, base, part)) in [
            (&self.audio, &self.paths.audio, self.audio_parts.part),
            (&self.iq, &self.paths.iq, self.iq_parts.part),
        ]
        .into_iter()
        .enumerate()
        {
            let (Some(w), Some(base)) = (wav, base) else {
                continue;
            };
            // A manual mark points at the last frame. A discontinuity is at
            // the boundary just before the next frame arrives (possibly zero).
            let frames = w
                .duration()
                .checked_add(u32::from(lost.is_some()))
                .context("Recording marker overflow")?;
            let ms =
                marker_ms(frames, w.spec().sample_rate).context("Recording has no samples yet")?;
            let path = if part == 0 {
                base.clone()
            } else {
                base.with_extension(format!("part{:04}.wav", part + 1))
            };
            let side = path.with_extension("wav.marks");
            let slot = &mut self.annotations[i];
            if slot.as_ref().is_none_or(|(p, _, _)| *p != side) {
                *slot = Some((
                    side.clone(),
                    File::create_new(&side).context("Cannot create marker file")?,
                    0,
                ));
            }
            let (_, file, count) = slot.as_mut().unwrap();
            ensure!(*count < 256, "Marker limit reached for this WAV part");
            if let Some((label, n)) = lost {
                writeln!(file, "{ms} {label} {n}")?;
            } else {
                writeln!(file, "{ms}")?;
            }
            *count += 1;
        }
        Ok(())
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
            self.annotations[0] = None;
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
            self.audio_parts = Series::new(opts.split_mib, &audio);
            retired[0] = std::mem::replace(&mut self.audio, audio);
        }
        if paths.iq != self.paths.iq {
            self.annotations[1] = None;
            self.iq_parts = Series::new(opts.split_mib, &iq);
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
            let mut data = iq;
            while !data.is_empty() {
                let count = data.len().min(self.iq_parts.room(
                    w,
                    self.paths.iq.as_deref().unwrap(),
                    self.opts.iq,
                )?);
                capacity(w, count)?;
                for x in &data[..count] {
                    self.opts.iq.write(w, x.re)?;
                    self.opts.iq.write(w, x.im)?;
                }
                data = &data[count..];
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
            // Validate the exact batch that can fit in this part. Rotate only
            // after the silence gate accepts the first frame of the next part.
            let mut room = part_room(self.audio_parts.limit, w.duration(), audio.len());
            capacity(w, room)?;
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
                if room == 0 {
                    room = self
                        .audio_parts
                        .room(w, self.paths.audio.as_deref().unwrap(), self.opts.audio)?
                        .min(audio.len());
                    capacity(w, room)?;
                }
                room -= 1;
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
// Exercise the actual rotation, including a refused open, with small limits
// so the Lean comparison does not need gigabytes of test audio.
#[cfg(test)]
pub(crate) fn compare_rotation(
    limit: u32,
    used: u32,
    pending: usize,
    opened: bool,
) -> Result<(usize, usize)> {
    let dir = std::env::temp_dir().join(format!(
        "sdr-rotate-{}-{limit}-{used}-{pending}-{opened}",
        std::process::id()
    ));
    std::fs::create_dir(&dir)?;
    let file = dir.join("audio.wav");
    let next = dir.join("audio.part0002.wav");
    let enc = Encoding::Pcm16;
    let mut writer = wav(&file, 48000, enc, 1)?;
    let mut series = Series {
        limit,
        ..Default::default()
    };
    for _ in 0..used {
        enc.write(&mut writer, 0.)?;
    }
    if !opened {
        std::fs::write(&next, b"existing")?;
    }
    let mut n = part_room(limit, writer.duration(), pending);
    if n == 0 && pending > 0 {
        match series.room(&mut writer, &file, enc) {
            Ok(room) => n = pending.min(room),
            Err(e) if opened => return Err(e),
            Err(_) => assert_eq!(writer.duration(), used),
        }
    }
    for _ in 0..n {
        enc.write(&mut writer, 0.1)?;
    }
    writer.finalize()?;
    let mut total = hound::WavReader::open(&file)?.duration();
    if !opened {
        assert_eq!(std::fs::read(&next)?, b"existing");
    } else if next.exists() {
        total += hound::WavReader::open(&next)?.duration();
    }
    std::fs::remove_dir_all(dir)?;
    Ok(((total - used) as usize, pending - n))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markers_seek_by_part_without_overwriting() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("sdr-marks-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("capture.wav");
        let mut r = Recorders::default();
        assert!(r.mark().is_err());
        r.set(
            Paths {
                iq: Some(path.clone()),
                audio: Some(dir.join("sound.wav")),
            },
            48000,
        )?;
        assert!(r.mark().is_err());
        r.iq_parts.limit = 480;
        let iq: Vec<_> = (0..576).map(|x| C::new(x as f32 / 1024., 0.)).collect();
        r.write(&iq[..480], &[[0., 0.]; 480])?;
        r.mark()?;
        r.gap(1880, 0)?;
        r.gap(0, 271)?;
        r.gap(0, 0)?;
        r.write(&iq[480..], &[[0., 0.]; 96])?;
        r.mark()?;
        r.set(Paths::default(), 48000)?;
        for (file, expected) in [
            (
                "capture.wav.marks",
                "9
10 IQ 1880
10 READ 271
10 READ 0
",
            ),
            (
                "capture.part0002.wav.marks",
                "1
",
            ),
            (
                "sound.wav.marks",
                "9
10 IQ 1880
10 READ 271
10 READ 0
11
",
            ),
        ] {
            assert_eq!(std::fs::read_to_string(dir.join(file))?, expected);
        }
        let mut cfg = crate::source::SourceConfig {
            kind: crate::source::Input::Wav,
            address: path.to_string_lossy().into_owned(),
            wav_start_ms: 9,
            ..Default::default()
        };
        let mut reader = cfg.open()?;
        let mut data = [C::default(); 64];
        assert_eq!(reader.read(&mut data)?, 48);
        assert_eq!(data[0], iq[432]);
        cfg.wav_start_ms = 10;
        assert!(cfg.open().is_err());
        drop(reader);
        let new = dir.join("other.wav");
        std::fs::write(new.with_extension("wav.marks"), b"keep")?;
        r.set(
            Paths {
                iq: Some(new.clone()),
                audio: None,
            },
            48000,
        )?;
        r.write(&iq, &[])?;
        assert!(r.mark().is_err());
        r.set(Paths::default(), 48000)?;
        assert_eq!(std::fs::read(new.with_extension("wav.marks"))?, b"keep");
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
    #[test]
    fn parts_keep_complete_frames_and_refuse_collisions() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("sdr-parts-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let paths = Paths {
            audio: Some(dir.join("a.wav")),
            iq: Some(dir.join("b.wav")),
        };
        let mut rec = Recorders::default();
        assert_eq!(RecordOptions::default().split_mib, 0);
        rec.configure(
            paths.clone(),
            48000,
            RecordOptions {
                split_mib: 1,
                ..Default::default()
            },
        )?;
        assert_eq!(
            (rec.audio_parts.limit, rec.iq_parts.limit),
            (262144, 131072)
        );
        assert_eq!(part_frames(u32::MAX, 6), 4_294_967_199 / 6);
        rec.audio_parts.limit = 3;
        rec.iq_parts.limit = 4;
        let iq: Vec<_> = (0..8).map(|i| C::new(i as f32 / 8., -0.25)).collect();
        rec.write(&iq[..2], &[[0.25, -0.5]; 2])?;
        rec.write(&iq[2..], &[[0.25, -0.5]; 6])?;
        assert_eq!(rec.meter().seconds, 8. / 48000.);
        rec.configure(Paths::default(), 48000, RecordOptions::default())?;
        for (file, frames) in [
            ("a.wav", 3),
            ("a.part0002.wav", 3),
            ("a.part0003.wav", 2),
            ("b.wav", 4),
            ("b.part0002.wav", 4),
        ] {
            let mut wav = hound::WavReader::open(dir.join(file))?;
            assert_eq!(wav.duration(), frames);
            if file.starts_with('b') {
                let start = if file == "b.wav" { 0 } else { 4 };
                let samples = wav
                    .samples::<f32>()
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                assert_eq!(
                    samples,
                    iq[start..start + 4]
                        .iter()
                        .flat_map(|x| [x.re, x.im])
                        .collect::<Vec<_>>()
                );
            }
        }
        let mut input = crate::source::SourceConfig {
            kind: crate::source::Input::Wav,
            address: dir.join("b.wav").to_string_lossy().into_owned(),
            repeat: false,
            ..Default::default()
        }
        .open()?;
        let mut played = [C::ZERO; 10];
        assert_eq!(input.read(&mut played)?, 4);
        assert_eq!(input.read(&mut played[4..])?, 4);
        assert_eq!(input.read(&mut played[8..])?, 0);
        assert_eq!(&played[..8], &iq[..]);
        drop(input);
        let collision = dir.join("c.part0003.wav");
        std::fs::write(&collision, b"keep")?;
        rec.configure(
            Paths {
                iq: Some(dir.join("c.wav")),
                audio: None,
            },
            48000,
            RecordOptions {
                split_mib: 1,
                ..Default::default()
            },
        )?;
        rec.iq_parts.limit = 2;
        assert!(rec.write(&iq, &[]).is_err());
        assert_eq!(std::fs::read(dir.join("c.part0003.wav"))?, b"keep");
        assert_eq!((rec.iq_parts.part, rec.iq_parts.prior), (1, 2));
        rec.set(Paths::default(), 48000)?;
        for name in ["c.wav", "c.part0002.wav"] {
            assert_eq!(hound::WavReader::open(dir.join(name))?.duration(), 2);
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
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
