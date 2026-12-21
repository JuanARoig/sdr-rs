//! Keep the real-time audio callbacks allocation-free and independent of the UI.
use crate::{
    dsp::{AUDIO_RATE, Frame},
    source::Source,
};
use anyhow::{Context, Result, bail, ensure};
use cpal::{
    Device, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use ringbuf::{HeapCons, HeapProd, HeapRb, traits::*};
use rustfft::num_complex::Complex32 as C;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub struct Speaker {
    _stream: Stream,
    queue: HeapProd<Frame>,
    rate: u32,
    phase: u32,
    prev: Frame,
    failed: Arc<AtomicBool>,
}
impl Speaker {
    pub fn open() -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .context("No default audio output")?;
        let default = device.default_output_config()?;
        let cfg = default.config();
        ensure!(
            cfg.channels > 0 && (4..=u32::MAX - (AUDIO_RATE - 1)).contains(&cfg.sample_rate.0),
            "Invalid audio device channel count or sample rate"
        );
        let (queue, cons) = HeapRb::new(cfg.sample_rate.0 as usize / 4).split();
        let failed = Arc::new(AtomicBool::new(false));
        let stream = match default.sample_format() {
            SampleFormat::F32 => output::<f32>(&device, &cfg, cons, failed.clone())?,
            SampleFormat::I16 => output::<i16>(&device, &cfg, cons, failed.clone())?,
            SampleFormat::U16 => output::<u16>(&device, &cfg, cons, failed.clone())?,
            SampleFormat::I32 => output::<i32>(&device, &cfg, cons, failed.clone())?,
            f => bail!("Unsupported audio format {f:?}"),
        };
        stream.play()?;
        Ok(Self {
            _stream: stream,
            queue,
            rate: cfg.sample_rate.0,
            phase: 0,
            prev: [0.; 2],
            failed,
        })
    }
    pub fn write(&mut self, frames: &[Frame]) -> Result<()> {
        ensure!(
            !self.failed.load(Ordering::Relaxed),
            "Audio device disconnected"
        );
        for &next in frames {
            self.phase += self.rate;
            while self.phase >= AUDIO_RATE {
                self.phase -= AUDIO_RATE;
                let k = self.phase as f32 / self.rate as f32;
                let f = std::array::from_fn(|i| next[i] * (1. - k) + self.prev[i] * k);
                let _ = self.queue.try_push(f);
            }
            self.prev = next;
        }
        Ok(())
    }
    pub fn drain(&self) {
        let deadline = Instant::now() + Duration::from_millis(350);
        while self.queue.occupied_len() > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
    }
}
fn output<T: SizedSample + FromSample<f32>>(
    dev: &Device,
    cfg: &StreamConfig,
    mut cons: HeapCons<Frame>,
    failed: Arc<AtomicBool>,
) -> Result<Stream> {
    let channels = cfg.channels as usize;
    Ok(dev.build_output_stream(
        cfg,
        move |buf: &mut [T], _| {
            for frame in buf.chunks_exact_mut(channels) {
                let [l, r] = cons.try_pop().unwrap_or_default();
                frame.fill(T::EQUILIBRIUM);
                if channels == 1 {
                    frame[0] = T::from_sample((l + r) * 0.5);
                } else {
                    frame[0] = T::from_sample(l);
                    frame[1] = T::from_sample(r);
                }
            }
        },
        move |_| failed.store(true, Ordering::Relaxed),
        None,
    )?)
}

struct Soundcard {
    _stream: Stream,
    queue: HeapCons<C>,
    rate: u32,
}
impl Source for Soundcard {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.queue.occupied_len() < dst.len() {
            ensure!(Instant::now() < deadline, "Soundcard input timeout");
            thread::sleep(Duration::from_millis(1));
        }
        Ok(self.queue.pop_slice(dst))
    }
}
pub fn input(rate: u32) -> Result<Box<dyn Source>> {
    let dev = cpal::default_host()
        .default_input_device()
        .context("No default audio input")?;
    let supported = dev
        .supported_input_configs()?
        .find(|c| {
            c.channels() == 2 && c.min_sample_rate().0 <= rate && c.max_sample_rate().0 >= rate
        })
        .context("No stereo input at this sample rate")?
        .with_sample_rate(cpal::SampleRate(rate));
    let cfg = supported.config();
    let (prod, queue) = HeapRb::new(rate as usize / 2).split();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => capture::<f32>(&dev, &cfg, prod)?,
        SampleFormat::I16 => capture::<i16>(&dev, &cfg, prod)?,
        SampleFormat::I32 => capture::<i32>(&dev, &cfg, prod)?,
        SampleFormat::U16 => capture::<u16>(&dev, &cfg, prod)?,
        f => bail!("Unsupported input format {f:?}"),
    };
    stream.play()?;
    Ok(Box::new(Soundcard {
        _stream: stream,
        queue,
        rate,
    }))
}
fn capture<T: SizedSample>(
    dev: &Device,
    cfg: &StreamConfig,
    mut prod: HeapProd<C>,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    Ok(dev.build_input_stream(
        cfg,
        move |buf: &[T], _| {
            for frame in buf.as_chunks::<2>().0 {
                let _ = prod.try_push(C::new(
                    f32::from_sample(frame[0]),
                    f32::from_sample(frame[1]),
                ));
            }
        },
        |e| eprintln!("Audio input error {e}"),
        None,
    )?)
}
