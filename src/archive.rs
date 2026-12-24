//! Portable captures. Treat a SigMF metadata file and its adjacent data file as a pair.
use crate::source::{Format, Input, SourceConfig};
use anyhow::{Context, Result, bail, ensure};
use rustfft::num_complex::Complex32;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

pub fn load(path: &Path, source: &mut SourceConfig) -> Result<u64> {
    let meta = path.with_extension("sigmf-meta");
    ensure!(meta.metadata()?.len() <= 2_000_000, "Metadata too large");
    let root: Value = serde_json::from_reader(File::open(meta)?)?;
    let g = &root["global"];
    ensure!(
        g.get("core:dataset").is_none()
            && g["core:offset"].as_u64().unwrap_or(0) == 0
            && g["core:num_channels"].as_u64().unwrap_or(1) == 1,
        "Only single-channel companion files are supported"
    );
    let fmt = match g["core:datatype"].as_str() {
        Some("cf32_le") => Format::Cf32,
        Some("ci16_le") => Format::Cs16,
        Some("ci32_le") => Format::Cs32,
        Some("cu8") => Format::Cu8,
        Some("ci8") => Format::Cs8,
        _ => bail!("Unsupported SigMF sample format"),
    };
    let rate = g["core:sample_rate"]
        .as_f64()
        .context("Missing sample rate")?;
    ensure!(rate.fract() == 0., "Use an integral sample rate");
    crate::source::validate_rate(rate as u32)?;
    let captures = root["captures"].as_array().context("Missing captures")?;
    ensure!(
        captures.len() == 1
            && captures[0]["core:sample_start"].as_u64() == Some(0)
            && captures[0]["core:header_bytes"].as_u64().unwrap_or(0) == 0,
        "Use one headerless capture starting at zero"
    );
    let hz = captures[0]["core:frequency"]
        .as_f64()
        .context("Missing frequency")?;
    ensure!((0.0..=1e12).contains(&hz), "Invalid frequency");
    let data = path.with_extension("sigmf-data");
    let md = data.metadata()?;
    ensure!(md.is_file() && md.len() > 0, "Empty SigMF data file");
    ensure!(md.len() % fmt.width() as u64 == 0, "Incomplete I/Q pairs");
    let address = data.to_str().context("Use a UTF-8 path")?.to_owned();
    source.kind = Input::Raw;
    source.format = fmt;
    source.rate = rate as u32;
    source.center = hz.round() as u64;
    source.address = address;
    Ok(source.center)
}

pub(crate) struct Capture {
    out: BufWriter<File>,
    pub hz: u64,
}
impl Capture {
    pub fn create(path: &Path, hz: u64, rate: u32) -> Result<Self> {
        let data = path.with_extension("sigmf-data");
        let meta = path.with_extension("sigmf-meta");
        let out = BufWriter::new(File::create_new(&data)?);
        let header = json!({"global":{"core:datatype":"cf32_le","core:sample_rate":rate,"core:version":"1.2.0","core:recorder":concat!("sdr-rs ",env!("CARGO_PKG_VERSION"))},
        "captures":[{"core:sample_start":0,"core:frequency":hz,"core:datetime":chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis,true)}],"annotations":[]});
        if let Err(e) =
            File::create_new(meta).and_then(|mut f| f.write_all(header.to_string().as_bytes()))
        {
            drop(out);
            let _ = std::fs::remove_file(data);
            return Err(e.into());
        }
        Ok(Self { out, hz })
    }
    pub fn write(&mut self, iq: &[Complex32]) -> Result<()> {
        for x in iq {
            self.out.write_all(&x.re.to_le_bytes())?;
            self.out.write_all(&x.im.to_le_bytes())?;
        }
        Ok(())
    }
    pub fn finish(mut self) -> Result<()> {
        self.out.flush()?;
        Ok(())
    }
}

pub fn selection(rate: u32, start_ms: u64, end_ms: u64, total: u32) -> Result<(u32, u32)> {
    let sample = |t: u64| (t.saturating_mul(rate as u64) / 1000).min(total as u64) as u32;
    let a = sample(start_ms);
    let b = if end_ms == 0 { total } else { sample(end_ms) };
    ensure!(a < b, "Select a nonempty range");
    Ok((a, b - a))
}
pub fn trim(path: &Path, dest: &Path, start: u64, end: u64) -> Result<()> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let (offset, len) = selection(spec.sample_rate, start, end, reader.duration())?;
    reader.seek(offset)?;
    let mut writer = hound::WavWriter::new(BufWriter::new(File::create_new(dest)?), spec)?;
    let count = len as usize * spec.channels as usize;
    match spec.sample_format {
        hound::SampleFormat::Int => {
            for s in reader.samples::<i32>().take(count) {
                writer.write_sample(s?)?
            }
        }
        hound::SampleFormat::Float => {
            for s in reader.samples::<f32>().take(count) {
                writer.write_sample(s?)?
            }
        }
    }
    writer.finalize()?;
    Ok(())
}
#[cfg(feature = "audio")]
pub fn preview(
    path: &Path,
    start: u64,
    end: u64,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<()> {
    let mut r = hound::WavReader::open(path)?;
    let spec = r.spec();
    ensure!(
        matches!(spec.channels, 1 | 2) && (8000..=192000).contains(&spec.sample_rate),
        "Preview requires mono or stereo audio"
    );
    let (first, mut count) = selection(spec.sample_rate, start, end, r.duration())?;
    r.seek(first)?;
    let mut speaker = crate::audio::Speaker::open_for_source(false, "", None)?;
    let start_clock = std::time::Instant::now();
    let mut frames = Vec::with_capacity(1024);
    let mut cursor = path.to_owned();
    let mut played = 0u64;
    loop {
        let mut samples: Box<dyn Iterator<Item = Result<f32, hound::Error>> + '_> =
            if spec.sample_format == hound::SampleFormat::Float {
                Box::new(r.samples::<f32>())
            } else {
                let gain = 2f32.powi(1 - i32::from(spec.bits_per_sample));
                Box::new(r.samples::<i32>().map(move |v| v.map(|x| x as f32 * gain)))
            };
        let mut sample = || {
            samples
                .next()
                .context("Incomplete recording")?
                .map(|x| if x.is_finite() { x.clamp(-1., 1.) } else { 0. })
                .map_err(anyhow::Error::from)
        };
        for i in 0..count {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(());
            }
            let x = sample()?;
            frames.push([x, if spec.channels == 2 { sample()? } else { x }]);
            if frames.len() == 1024 || i + 1 == count {
                speaker.write(&frames, spec.sample_rate)?;
                frames.clear();
                std::thread::sleep(
                    std::time::Duration::from_secs_f64(
                        (played + u64::from(i) + 1) as f64 / spec.sample_rate as f64,
                    )
                    .saturating_sub(start_clock.elapsed()),
                );
            }
        }
        drop(samples);
        played += u64::from(count);
        if end != 0 || cancel.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        let Some(next) = next_part(&cursor) else {
            break;
        };
        if !next.is_file() {
            break;
        }
        let next_file = hound::WavReader::open(&next)?;
        ensure!(next_file.spec() == spec, "Split WAV format changed");
        cursor = next;
        r = next_file;
        count = r.duration();
        if count == 0 {
            break;
        }
    }
    speaker.drain();
    Ok(())
}

#[test]
fn captures_are_portable_and_trim_by_frame() -> Result<()> {
    use crate::sink::*;
    let dir = std::env::temp_dir().join(format!("sdrrs-capture-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let p = dir.join("demo.sigmf-meta");
    let mut capture = Capture::create(&p, 99900000, 1024000)?;
    capture.write(&[Complex32::new(-0.5, 0.25); 123])?;
    capture.finish()?;
    let mut cfg = SourceConfig::default();
    assert_eq!(load(&p, &mut cfg)?, 99900000);
    assert_eq!(cfg.rate, 1024000);
    let mut input = cfg.open()?;
    let mut data = [Complex32::default(); 123];
    assert_eq!(input.read(&mut data)?, data.len());
    assert!(data.iter().all(|s| *s == Complex32::new(-0.5, 0.25)));
    drop(input);
    assert!(Capture::create(&p, 1, 1).is_err());
    std::fs::write(p.with_extension("sigmf-data"), [1, 2, 3])?;
    let mut existing = SourceConfig::default();
    let old = existing.clone();
    assert!(load(&p, &mut existing).is_err());
    assert_eq!(existing, old);
    for rate in [8000, 44100, 48000, 96000, 192000] {
        let a = dir.join(format!("a{rate}.wav"));
        let b = dir.join(format!("b{rate}.wav"));
        let mut r = Recorders::default();
        r.configure(
            Paths {
                audio: Some(a.clone()),
                iq: None,
            },
            1024000,
            RecordOptions {
                audio_rate: rate,
                ..Default::default()
            },
        )?;
        for _ in 0..16 {
            r.write(&[], &[[0.1, -0.1]; 300])?;
        }
        r.set(Paths::default(), 1024000)?;
        assert_eq!(hound::WavReader::open(&a)?.duration(), rate / 10);
        trim(&a, &b, 20, 70)?;
        assert_eq!(hound::WavReader::open(&b)?.duration(), rate / 20);
        assert!(trim(&a, &b, 0, 0).is_err());
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

pub(crate) fn next_part(path: &Path) -> Option<std::path::PathBuf> {
    if !path.extension()?.eq_ignore_ascii_case("wav") {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let (name, n) = match stem.rsplit_once(".part") {
        Some((s, num)) if num.len() >= 4 && num.bytes().all(|c| c.is_ascii_digit()) => {
            (s, num.parse::<u32>().ok()?.checked_add(1)?)
        }
        _ => (stem, 2),
    };
    Some(path.with_file_name(format!("{name}.part{n:04}.wav")))
}
#[test]
fn split_names() {
    for (file, next) in [
        ("x.wav", "x.part0002.wav"),
        ("x.part0009.wav", "x.part0010.wav"),
        ("x.part9999.wav", "x.part10000.wav"),
    ] {
        assert_eq!(next_part(Path::new(file)).unwrap(), Path::new(next));
    }
    assert!(next_part(Path::new("x.raw")).is_none());
}
