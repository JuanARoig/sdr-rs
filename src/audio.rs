//! Keep the real-time audio callbacks allocation-free and independent of the UI.
use crate::{
    dsp::{AUDIO_RATE, Frame, quality::rtl_reserve},
    source::{Input, Source, SourceConfig},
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
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
struct PlaybackState {
    failed: AtomicBool,
    draining: AtomicBool,
    played: AtomicUsize,
    missing: AtomicUsize,
}

struct Playback {
    queue: HeapCons<Frame>,
    prefill: usize,
    waiting: bool,
}

impl Playback {
    fn new(queue: HeapCons<Frame>, prefill: usize) -> Self {
        Self {
            queue,
            prefill,
            waiting: true,
        }
    }

    fn render<T: SizedSample + FromSample<f32>>(
        &mut self,
        buf: &mut [T],
        channels: usize,
        state: &PlaybackState,
    ) {
        buf.fill(T::EQUILIBRIUM);
        let draining = state.draining.load(Ordering::Acquire);
        if self.waiting && !draining && self.queue.occupied_len() < self.prefill {
            // Leave partial bursts queued until there is enough audio to resume.
            // Count rebuffering silence, excluding the initial startup wait.
            if state.missing.load(Ordering::Relaxed) != 0 {
                state
                    .missing
                    .fetch_add(buf.len() / channels, Ordering::Relaxed);
            }
            return;
        }
        self.waiting = false;
        let requested = buf.len() / channels;
        let mut played = 0;
        for frame in buf.chunks_exact_mut(channels) {
            let Some([l, r]) = self.queue.try_pop() else {
                break;
            };
            if channels == 1 {
                frame[0] = T::from_sample((l + r) * 0.5);
            } else {
                frame[0] = T::from_sample(l);
                frame[1] = T::from_sample(r);
            }
            played += 1;
        }
        state.played.fetch_add(played, Ordering::Relaxed);
        if played < requested && !draining {
            self.waiting = true;
            state
                .missing
                .fetch_add(requested - played, Ordering::Relaxed);
        }
    }
}

// USB and playback devices have independent clocks. Smooth the fill level over
// roughly two seconds so that individual USB bursts do not modulate the sound.
struct ClockMatch {
    target: usize,
    average: f64,
}
impl ClockMatch {
    fn new(target: usize) -> Self {
        Self {
            target,
            average: target as f64,
        }
    }

    fn step(&mut self, rate: u32, input_rate: u32, queued: usize, incoming: usize) -> u32 {
        let weight = incoming as f64 / (2. * f64::from(input_rate) + incoming as f64);
        self.average += weight * (queued as f64 - self.average);
        // Correct a sustained 50 ms deficit over five seconds. Keep any pitch
        // adjustment within one percent and the phase accumulator in range.
        let correction = ((self.target as f64 - self.average) / 5.).round() as i32;
        let limit = (rate / 100) as i32;
        rate.saturating_add_signed(correction.clamp(-limit, limit))
            .min(u32::MAX - (input_rate - 1))
    }
}

// Only affects the speaker clock. Never insert, discard or rewrite recorded
// samples. Require a full window of healthy callback headroom before shrinking.
struct Reserve {
    ceiling: usize,
    minimum: usize,
    frames: u64,
    lost: usize,
}
impl Reserve {
    fn new(ceiling: usize) -> Self {
        Self {
            ceiling,
            minimum: usize::MAX,
            frames: 0,
            lost: 0,
        }
    }
    fn observe(
        &mut self,
        target: usize,
        queued: usize,
        incoming: usize,
        input: u32,
        lost: usize,
    ) -> usize {
        if self.lost != lost || queued < self.ceiling / 5 {
            self.lost = lost;
            self.frames = 0;
            self.minimum = usize::MAX;
            return self.ceiling;
        }
        self.minimum = self.minimum.min(queued);
        self.frames = self.frames.saturating_add(incoming as u64);
        if self.frames < u64::from(input) * 10 {
            return target;
        }
        self.frames = 0;
        let next = crate::mobile::stable_reserve(self.ceiling, target, self.minimum);
        self.minimum = usize::MAX;
        next
    }
}
pub struct Speaker {
    reserve: Option<Reserve>,
    clock: Option<ClockMatch>,
    _stream: Stream,
    queue: HeapProd<Frame>,
    rate: u32,
    phase: u32,
    prev: Frame,
    state: Arc<PlaybackState>,
    dropped: usize,
    #[cfg(any(target_os = "android", target_os = "ios"))]
    last_log: Instant,
}
pub fn output_names() -> Result<Vec<String>> {
    let mut names: Vec<_> = cpal::default_host()
        .output_devices()?
        .filter_map(|dev| dev.name().ok())
        .collect();
    names.sort();
    names.dedup();
    Ok(names)
}
fn output_device(name: &str) -> Result<cpal::Device> {
    let host = cpal::default_host();
    if name.is_empty() {
        host.default_output_device()
            .context("No default audio output")
    } else {
        host.output_devices()?
            .find(|d| d.name().as_deref().ok() == Some(name))
            .with_context(|| format!("Audio output unavailable ({name})"))
    }
}
fn compatible(c: &cpal::SupportedStreamConfigRange) -> bool {
    c.channels() > 0
        && matches!(
            c.sample_format(),
            SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16 | SampleFormat::I32
        )
}
pub fn output_rates(name: &str) -> Result<Vec<u32>> {
    let d = output_device(name)?;
    let mut rates = std::collections::BTreeSet::new();
    let default = d.default_output_config()?.sample_rate().0;
    for c in d.supported_output_configs()?.filter(compatible) {
        let lo = c.min_sample_rate().0.max(8000);
        let hi = c.max_sample_rate().0.min(768000);
        for n in [
            lo, hi, default, 8000, 11025, 16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000,
            176400, 192000, 352800, 384000,
        ] {
            if (lo..=hi).contains(&n) {
                rates.insert(n);
            }
        }
    }
    Ok(rates.into_iter().collect())
}

impl Speaker {
    pub fn open() -> Result<Self> {
        Self::open_for_source(None, "", None)
    }
    pub(crate) fn open_for_source(
        source: Option<&SourceConfig>,
        name: &str,
        preferred: Option<u32>,
    ) -> Result<Self> {
        let device = output_device(name)?;
        let default = device.default_output_config()?;
        // Prefer the DSP's native rate where supported by Android's mixer.
        #[cfg(target_os = "android")]
        let default = device
            .supported_output_configs()
            .ok()
            .and_then(|mut configs| {
                configs.find_map(|c| {
                    if c.channels() == default.channels()
                        && c.sample_format() == default.sample_format()
                    {
                        c.try_with_sample_rate(cpal::SampleRate(AUDIO_RATE))
                    } else {
                        None
                    }
                })
            })
            .unwrap_or(default);
        let default = if let Some(hz) = preferred {
            ensure!((8000..=768000).contains(&hz), "Invalid output rate");
            device
                .supported_output_configs()?
                .filter(compatible)
                .filter_map(|r| r.try_with_sample_rate(cpal::SampleRate(hz)))
                .max_by_key(|c| {
                    (
                        c.channels() == default.channels(),
                        c.sample_format() == default.sample_format(),
                        c.channels() == 2,
                    )
                })
                .with_context(|| format!("Output does not support {hz} Hz"))?
        } else {
            default
        };
        let cfg = default.config();
        ensure!(
            cfg.channels > 0 && (4..=u32::MAX - (AUDIO_RATE - 1)).contains(&cfg.sample_rate.0),
            "Invalid audio device channel count or sample rate"
        );
        // Mobile mixers can request several output blocks in quick succession.
        // Reserve 250 ms at startup and leave the same space for USB bursts.
        let rate = cfg.sample_rate.0 as usize;
        let mobile = cfg!(any(target_os = "android", target_os = "ios"));
        let (capacity, prefill) = if mobile {
            let reserve = rate / 4;
            (2 * reserve, reserve)
        } else if let Some(s) = source.filter(|s| s.kind == Input::Rtl) {
            (rate / 4, rtl_reserve(rate, s.rate))
        } else {
            (rate / 4, 0)
        };
        let (queue, cons) = HeapRb::new(capacity).split();
        let playback = Playback::new(cons, prefill);
        let state = Arc::new(PlaybackState::default());
        let stream = match default.sample_format() {
            SampleFormat::F32 => output::<f32>(&device, &cfg, playback, state.clone())?,
            SampleFormat::I16 => output::<i16>(&device, &cfg, playback, state.clone())?,
            SampleFormat::U16 => output::<u16>(&device, &cfg, playback, state.clone())?,
            SampleFormat::I32 => output::<i32>(&device, &cfg, playback, state.clone())?,
            f => bail!("Unsupported audio format {f:?}"),
        };
        stream.play()?;
        Ok(Self {
            reserve: source
                .filter(|s| s.kind == Input::Rtl && s.adaptive_buffer)
                .map(|_| Reserve::new(prefill)),
            clock: source
                .filter(|s| mobile || (s.kind == Input::Rtl && s.adaptive_buffer))
                .map(|_| ClockMatch::new(prefill)),
            _stream: stream,
            queue,
            rate: cfg.sample_rate.0,
            phase: 0,
            prev: [0.; 2],
            state,
            dropped: 0,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            last_log: Instant::now(),
        })
    }
    pub(crate) fn losses(&self) -> (u64, u64) {
        (
            self.state.missing.load(Ordering::Relaxed) as u64,
            self.dropped as u64,
        )
    }
    pub(crate) fn monitor_rate(&self) -> u32 {
        self.rate
    }
    pub fn write(&mut self, frames: &[Frame], input_rate: u32) -> Result<()> {
        self.phase %= input_rate;
        ensure!(
            !self.state.failed.load(Ordering::Relaxed),
            "Audio device disconnected"
        );
        let step = self.clock.as_mut().map_or(self.rate, |clock| {
            if let Some(reserve) = &mut self.reserve {
                clock.target = reserve.observe(
                    clock.target,
                    self.queue.occupied_len(),
                    frames.len(),
                    input_rate,
                    self.state
                        .missing
                        .load(Ordering::Relaxed)
                        .wrapping_add(self.dropped),
                );
            }
            clock.step(
                self.rate,
                input_rate,
                self.queue.occupied_len(),
                frames.len(),
            )
        });
        for &next in frames {
            self.phase += step;
            while self.phase >= input_rate {
                self.phase -= input_rate;
                let k = self.phase as f32 / step as f32;
                let f = std::array::from_fn(|i| next[i] * (1. - k) + self.prev[i] * k);
                if self.queue.try_push(f).is_err() {
                    self.dropped = self.dropped.wrapping_add(1);
                }
            }
            self.prev = next;
        }
        // Log on the producer thread, never inside the device callback.
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if self.last_log.elapsed() >= Duration::from_secs(5) {
            eprintln!(
                "sdr-rs playback: rate={} step={} played={} missing={} dropped={} queued={}",
                self.rate,
                step,
                self.state.played.load(Ordering::Relaxed),
                self.state.missing.load(Ordering::Relaxed),
                self.dropped,
                self.queue.occupied_len()
            );
            self.last_log = Instant::now();
        }
        Ok(())
    }
    pub fn drain(&self) {
        // Even clips shorter than the startup threshold must play to the end.
        self.state.draining.store(true, Ordering::Release);
        let deadline = Instant::now() + Duration::from_millis(600);
        while self.queue.occupied_len() > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
    }
}
fn output<T: SizedSample + FromSample<f32>>(
    dev: &Device,
    cfg: &StreamConfig,
    mut playback: Playback,
    state: Arc<PlaybackState>,
) -> Result<Stream> {
    let channels = cfg.channels as usize;
    let failure = state.clone();
    Ok(dev.build_output_stream(
        cfg,
        move |buf: &mut [T], _| playback.render(buf, channels, &state),
        move |_| failure.failed.store(true, Ordering::Relaxed),
        None,
    )?)
}

struct Soundcard {
    _stream: Stream,
    queue: HeapCons<C>,
    lost: Arc<AtomicU64>,
    rate: u32,
}
impl Source for Soundcard {
    fn lost_samples(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }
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
fn input_device(name: &str) -> Result<Device> {
    let host = cpal::default_host();
    if name.is_empty() {
        return host
            .default_input_device()
            .context("No default audio input");
    }
    host.input_devices()?
        .find(|d| d.name().ok().as_deref() == Some(name))
        .with_context(|| format!("Audio input unavailable ({name})"))
}
fn stereo(c: &cpal::SupportedStreamConfigRange) -> bool {
    compatible(c) && c.channels() == 2
}
pub fn input_names() -> Result<Vec<String>> {
    let mut names = cpal::default_host()
        .input_devices()?
        .filter_map(|dev| {
            dev.supported_input_configs()
                .ok()?
                .any(|c| stereo(&c))
                .then(|| dev.name().ok())
                .flatten()
        })
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    Ok(names)
}
pub fn input_rates(name: &str) -> Result<Vec<u32>> {
    let dev = input_device(name)?;
    let mut rates = std::collections::BTreeSet::new();
    let default = dev
        .default_input_config()
        .ok()
        .map_or(0, |c| c.sample_rate().0);
    for c in dev.supported_input_configs()?.filter(stereo) {
        let lo = c.min_sample_rate().0.max(8000);
        let hi = c.max_sample_rate().0.min(crate::source::MAX_IQ_RATE);
        for n in [
            lo, hi, default, 8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 88200,
            96000, 176400, 192000, 352800, 384000, 768000,
        ] {
            if (lo..=hi).contains(&n) {
                rates.insert(n);
            }
        }
    }
    ensure!(!rates.is_empty(), "No stereo input formats");
    Ok(rates.into_iter().collect())
}
pub fn input(rate: u32) -> Result<Box<dyn Source>> {
    input_named("", rate)
}
pub fn input_named(name: &str, rate: u32) -> Result<Box<dyn Source>> {
    let dev = input_device(name)?;
    let supported = dev
        .supported_input_configs()?
        .find(|c| stereo(c) && c.min_sample_rate().0 <= rate && c.max_sample_rate().0 >= rate)
        .context("No stereo input at this sample rate")?
        .with_sample_rate(cpal::SampleRate(rate));
    let cfg = supported.config();
    let (prod, queue) = HeapRb::new(rate as usize / 2).split();
    let lost = Arc::new(AtomicU64::new(0));
    let stream = match supported.sample_format() {
        SampleFormat::F32 => capture::<f32>(&dev, &cfg, prod, lost.clone())?,
        SampleFormat::I16 => capture::<i16>(&dev, &cfg, prod, lost.clone())?,
        SampleFormat::I32 => capture::<i32>(&dev, &cfg, prod, lost.clone())?,
        SampleFormat::U16 => capture::<u16>(&dev, &cfg, prod, lost.clone())?,
        f => bail!("Unsupported input format {f:?}"),
    };
    stream.play()?;
    Ok(Box::new(Soundcard {
        _stream: stream,
        lost,
        queue,
        rate,
    }))
}
fn capture<T: SizedSample>(
    dev: &Device,
    cfg: &StreamConfig,
    mut prod: HeapProd<C>,
    lost: Arc<AtomicU64>,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    Ok(dev.build_input_stream(
        cfg,
        move |buf: &[T], _| {
            for frame in buf.as_chunks::<2>().0 {
                if prod
                    .try_push(C::new(
                        f32::from_sample(frame[0]),
                        f32::from_sample(frame[1]),
                    ))
                    .is_err()
                {
                    lost.fetch_add(1, Ordering::Relaxed);
                }
            }
        },
        |e| eprintln!("Audio input error {e}"),
        None,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_reserve_restores_on_loss_and_never_exceeds_legacy_delay() {
        let mut r = Reserve::new(12000);
        let mut target = 12000;
        for n in 1..=1200 {
            target = r.observe(target, 10000, 4800, 48000, 0);
            if n < 100 {
                assert_eq!(target, 12000)
            }
            assert!((8000..=12000).contains(&target));
        }
        assert_eq!(target, 8000);
        assert_eq!(r.observe(target, 9000, 4800, 48000, 1), 12000);
        assert_eq!(r.observe(target, 100, 4800, 48000, 1), 12000);
    }
    #[test]
    fn live_clock_handles_burst_delivery_and_both_drift_directions() {
        // One 64 ms USB transfer per cycle, with a 0.75% clock mismatch.
        // Simulate five minutes including pairs of delayed transfers.
        for consumed in [3049, 3095] {
            let mut clock = ClockMatch::new(12000);
            let (mut tx, rx) = HeapRb::new(24000).split();
            let mut playback = Playback::new(rx, 12000);
            let state = PlaybackState::default();
            let mut phase = 0;
            let samples = [[0.25, -0.25]; 3200];
            let mut out = [0.0f32; 6400];
            for i in 0..4700 {
                let bursts = match i % 500 {
                    497 | 498 => 0,
                    499 => 3,
                    _ => 1,
                };
                for _ in 0..bursts {
                    let step = clock.step(48000, AUDIO_RATE, tx.occupied_len(), 3072);
                    assert!((47520..=48480).contains(&step));
                    phase += step * 3072;
                    let produced = (phase / AUDIO_RATE) as usize;
                    phase %= AUDIO_RATE;
                    assert_eq!(tx.push_slice(&samples[..produced]), produced);
                }
                let split = if i % 2 == 0 { 512 } else { 1900 };
                playback.render(&mut out[..split * 2], 2, &state);
                playback.render(&mut out[..(consumed - split) * 2], 2, &state);
            }
            assert_eq!(state.missing.load(Ordering::Relaxed), 0);
            assert!(state.played.load(Ordering::Relaxed) > 14_000_000);
        }
    }

    #[test]
    fn starts_and_recovers_only_with_a_reserve() {
        let (mut tx, rx) = HeapRb::new(8).split();
        let state = PlaybackState::default();
        let mut playback = Playback::new(rx, 4);
        let mut buf = [1.0f32; 6];
        for n in 1..=3 {
            tx.try_push([n as f32, -(n as f32)]).unwrap();
        }
        playback.render(&mut buf, 2, &state);
        assert_eq!(buf, [0.; 6]);
        assert_eq!(tx.occupied_len(), 3);
        assert_eq!(state.missing.load(Ordering::Relaxed), 0);
        tx.try_push([4., -4.]).unwrap();
        playback.render(&mut buf, 2, &state);
        assert_eq!(buf, [1., -1., 2., -2., 3., -3.]);
        playback.render(&mut buf, 2, &state);
        assert_eq!(buf, [4., -4., 0., 0., 0., 0.]);
        assert_eq!(state.missing.load(Ordering::Relaxed), 2);
        tx.try_push([5., -5.]).unwrap();
        playback.render(&mut buf, 2, &state);
        assert_eq!(buf, [0.; 6]);
        assert_eq!(tx.occupied_len(), 1);
        tx.push_slice(&[[6., -6.]; 3]);
        playback.render(&mut buf, 2, &state);
        assert_eq!(buf, [5., -5., 6., -6., 6., -6.]);
        assert_eq!(state.played.load(Ordering::Relaxed), 7);
        assert_eq!(state.missing.load(Ordering::Relaxed), 5);
    }

    #[test]
    fn drain_preserves_short_clips_and_pads_with_device_silence() {
        let (mut tx, rx) = HeapRb::new(8).split();
        let state = PlaybackState::default();
        let mut playback = Playback::new(rx, 4);
        tx.try_push([0.5, 0.25]).unwrap();
        state.draining.store(true, Ordering::Release);
        let mut out = [0u16; 2];
        playback.render(&mut out, 1, &state);
        assert_eq!(out, [45056, 32768]);
        assert_eq!(tx.occupied_len(), 0);
        assert_eq!(state.missing.load(Ordering::Relaxed), 0);
    }
}

#[cfg(test)]
#[test]
fn desktop_rtl_reserve_survives_a_late_transfer() {
    for rate in [44100, 48000, 96000] {
        let target = rtl_reserve(rate, 1_024_000);
        assert_eq!(target, rate * 3 / 50);
        let (mut tx, rx) = HeapRb::new(rate / 4).split();
        let mut playback = Playback::new(rx, target);
        let state = PlaybackState::default();
        let incoming = vec![[0.125; 2]; rate * 16 / 1000];
        let mut buf = vec![0f32; rate * 16 / 1000 * 2];
        for i in 0..100 {
            let count = match i {
                // Three 16 ms deliveries arrive late, then catch up together.
                30..=32 => 0,
                33 => 4,
                _ => 1,
            };
            for _ in 0..count {
                assert_eq!(tx.push_slice(&incoming), incoming.len());
            }
            playback.render(&mut buf, 2, &state);
            assert!(buf.iter().all(|x| *x == if i < 3 { 0. } else { 0.125 }));
        }
        assert_eq!(state.missing.load(Ordering::Relaxed), 0);
        assert_eq!(state.played.load(Ordering::Relaxed), 97 * incoming.len());
    }
    assert_eq!(rtl_reserve(48000, 240000), 6000);
}

#[cfg(test)]
#[test]
fn desktop_rtl_prefill_covers_delayed_usb_with_fractional_callbacks() {
    // Replay a 53 ms gap on a 44.1 kHz device requesting 512 frames
    // every 11.6 ms. Sweep the phase of the audio clock against USB.
    let rate = 44100;
    for phase in (0..512).step_by(16) {
        let (mut tx, rx) = HeapRb::new(rate / 4).split();
        let mut playback = Playback::new(rx, rtl_reserve(rate, 1_024_000));
        let state = PlaybackState::default();
        let mut delivered = 0;
        let mut buf = [0.; 1024];
        for tick in (phase..rate * 2).step_by(512) {
            let ms = tick * 1000 / rate;
            let arrivals = if (960..1013).contains(&ms) { 960 } else { ms };
            let samples = (arrivals / 16) * 16 * rate / 1000;
            while delivered < samples {
                tx.try_push([0.25; 2]).unwrap();
                delivered += 1;
            }
            playback.render(&mut buf, 2, &state);
        }
        assert!(state.played.load(Ordering::Relaxed) > rate);
        assert_eq!(state.missing.load(Ordering::Relaxed), 0, "phase {phase}");
    }
}
