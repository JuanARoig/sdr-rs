//! Both iPad drivers expose byte counters and a two-MiB I/Q ring.
//! The driver may advance its read count on overflow. Keep our own cursor.
use crate::dsp::{Mode, Vfo};
use crate::engine::Settings;
use crate::source::Input;
use anyhow::{Result, ensure};

#[cfg(any(test, target_os = "ios"))]
mod app;
#[cfg(target_os = "ios")]
pub(crate) mod usb;

const CAPACITY: u64 = 2 * 1024 * 1024;
const RATE: u32 = 1_024_000;
const OFFSET: u32 = 245_000;
const FFT: usize = 1024;

#[derive(Debug, PartialEq)]
struct Window {
    start: u64,
    end: u64,
}

impl Window {
    fn live_edge(written: u64) -> u64 {
        written & !1
    }

    fn plan(cursor: u64, written: u64, pairs: usize) -> Result<Self> {
        ensure!(
            written >= cursor && cursor.is_multiple_of(2),
            "USB counter reset"
        );
        // Round the oldest surviving byte UP to the next I component,
        // and leave any trailing unpaired I byte for the next read.
        let oldest = written.saturating_sub(CAPACITY).next_multiple_of(2);
        let start = cursor.max(oldest);
        let available = (written - start) / 2;
        let count = available.min(pairs as u64);
        Ok(Self {
            start,
            end: start + count * 2,
        })
    }

    fn spans(&self) -> (usize, usize, usize) {
        let offset = (self.start % CAPACITY) as usize;
        let len = (self.end - self.start) as usize;
        let first = len.min(CAPACITY as usize - offset);
        (offset, first, len - first)
    }

    fn intact(&self, published: u64) -> bool {
        published >= self.end && published - self.start <= CAPACITY
    }
}

fn valid_usb_rate(rate: u32) -> bool {
    matches!(rate, RATE | 2_000_000 | 2_048_000 | 2_400_000)
}

fn stuck(bytes: &[u8]) -> bool {
    bytes.len() >= 7520 && bytes[3760..] == bytes[..bytes.len() - 3760]
}

#[test]
fn stale_transfer_requires_two_full_identical_hardware_periods() {
    let mut v: Vec<_> = (0..8192).map(|i| (i % 3760) as u8).collect();
    assert!(stuck(&v));
    assert!(!stuck(&v[..7519]));
    v[7519] ^= 1;
    assert!(!stuck(&v));
}

fn capture_center(hz: u32, direct: bool) -> u32 {
    hz.saturating_sub(OFFSET)
        .max(if direct { 255_000 } else { 24_000_000 })
}

#[cfg(test)]
fn receiver(hz: u32, mode: u32, volume: f32, gain: i32, input: Input) -> Result<Settings> {
    receiver_at(hz, mode, volume, gain, input, false)
}
fn receiver_at(
    hz: u32,
    mode: u32,
    volume: f32,
    gain: i32,
    input: Input,
    hf: bool,
) -> Result<Settings> {
    ensure!(
        (if hf { 500_000 } else { 24_000_000 }..=1_766_000_000).contains(&hz),
        "Tune between 24 and 1766 MHz"
    );
    ensure!((0.0..=1.0).contains(&volume), "Invalid volume");
    ensure!((-1..=496).contains(&gain), "Invalid tuner gain");
    let mode = *Mode::ALL
        .get(mode as usize)
        .ok_or_else(|| anyhow::anyhow!("Invalid mode"))?;
    let capture = capture_center(hz, hf);
    let offset = hz - capture;
    let center = u64::from(capture);
    let mut settings = Settings {
        fft: FFT,
        fft_fps: 20,
        ..Default::default()
    };
    settings.source.kind = input;
    settings.source.center = center;
    settings.source.rate = RATE;
    settings.source.gain = (gain >= 0).then_some(gain as f32 / 10.);
    settings.tuning.center = center;
    settings.tuning.dc_block = true;
    settings.tuning.vfos[0] = Vfo {
        offset: offset as i32,
        mode,
        bandwidth: mode.bandwidth(),
        volume,
        muted: volume == 0.,
        ..Vfo::for_mode(mode)
    };
    settings.validate()?;
    Ok(settings)
}

// A saved scanner dial need not be 245 kHz above the hardware center.
fn restore_capture(s: &mut Settings, center: u32, hz: u32, rate: u32) -> Result<()> {
    crate::source::validate_rate(rate)?;
    ensure!(
        (255_000..=1_766_000_000).contains(&center),
        "Invalid recording center"
    );
    s.tuning.center = center.into();
    ensure!(
        crate::engine::select_frequency(&mut s.tuning, 0, hz.into(), rate, false),
        "Station outside recorded bandwidth"
    );
    s.source.center = center.into();
    s.source.rate = rate;
    Ok(())
}

pub(crate) fn iq_history_path(
    path: &std::path::Path,
    tuning: &crate::engine::Tuning,
    stamp: i64,
) -> std::path::PathBuf {
    let v = &tuning.vfos[0];
    let hz = tuning.center.saturating_add_signed(i64::from(v.offset));
    path.with_file_name(format!(
        "IQ_{}_{:?}_{stamp}_{hz}.wav",
        tuning.center, v.mode
    ))
}

fn channel_width(mode: Mode, requested: u32) -> Result<u32> {
    if requested == 0 {
        return Ok(mode.bandwidth());
    }
    ensure!(
        (mode.min_bandwidth()..=mode.max_bandwidth()).contains(&requested),
        "Invalid bandwidth for {mode:?}"
    );
    Ok(requested)
}

fn secondary(
    settings: &mut Settings,
    relative: i32,
    mode: u32,
    level: f32,
    width: u32,
    rate: u32,
) -> Result<()> {
    if mode == u32::MAX {
        return Ok(());
    }
    ensure!((0.0..=1.).contains(&level), "Invalid second channel volume");
    let mode = *Mode::ALL
        .get(mode as usize)
        .ok_or_else(|| anyhow::anyhow!("Unknown channel mode"))?;
    let first = &settings.tuning.vfos[0];
    let offset = first
        .offset
        .checked_add(relative)
        .ok_or_else(|| anyhow::anyhow!("Invalid channel offset"))?;
    let channel = Vfo {
        offset,
        mode,
        bandwidth: channel_width(mode, width)?,
        volume: level,
        muted: level == 0.,
        ..Vfo::for_mode(mode)
    };
    ensure!(
        channel.in_capture(rate),
        "Second channel outside receiver bandwidth"
    );
    settings.tuning.vfos.push(channel);
    Ok(())
}
#[test]
fn network_pair_in_passband() -> Result<()> {
    for kind in [Input::Rtl, Input::Sdrpp, Input::RtlTcp, Input::Demo] {
        let mut s = receiver(99900000, 1, 0.5, -1, kind)?;
        secondary(&mut s, -245000, 0, 0.15, 0, RATE)?;
        assert_eq!(s.tuning.vfos[1].offset, 0);
        assert_eq!(s.tuning.vfos[1].mode, Mode::NFM);
        assert!(secondary(&mut s, 500000, 1, 0.1, 0, RATE).is_err());
        assert_eq!(s.tuning.vfos.len(), 2);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ring_wrap_partial_lap_reset_and_counter_limit() -> Result<()> {
        let n = CAPACITY;
        let w = Window::plan(n - 4, n + 7, 16)?;
        assert_eq!(w.spans(), (n as usize - 4, 4, 6));
        assert_eq!(Window::plan(w.end, n + 7, 16)?.end, w.end);
        assert_eq!(Window::plan(0, n + 7, 8)?, Window { start: 8, end: 24 });
        assert!(w.intact(2 * n - 4));
        assert!(!w.intact(2 * n - 3));
        assert!(!w.intact(n));
        assert!(Window::plan(4, 2, 64).is_err());
        assert!(Window::plan(3, 4, 64).is_err());
        assert_eq!(Window::plan(0, u64::MAX, usize::MAX)?.end, u64::MAX - 1);
        Ok(())
    }

    #[test]
    fn start_after_mixer_setup_skips_only_the_old_pairs() -> Result<()> {
        for bytes in [0, 1, 1_250_000, CAPACITY + 3] {
            let cursor = Window::live_edge(bytes);
            assert_eq!(Window::plan(cursor, bytes, 8192)?.end, cursor);
            let next = Window::plan(cursor, bytes + 512, 8192)?;
            assert_eq!((next.start, next.end), (cursor, cursor + 512));
        }
        Ok(())
    }

    #[test]
    fn windows_match_contiguous_pairs() -> Result<()> {
        for cursor in [0, 2, CAPACITY - 14, CAPACITY - 2, CAPACITY * 2] {
            for delta in [
                0,
                1,
                2,
                3,
                64,
                CAPACITY - 1,
                CAPACITY,
                CAPACITY + 1,
                2 * CAPACITY + 17,
            ] {
                for limit in [0, 1, 7, 16, 1024, usize::MAX] {
                    let written = cursor + delta;
                    let win = Window::plan(cursor, written, limit)?;
                    let (off, a, b) = win.spans();
                    assert!(win.intact(written));
                    assert!((off + a) <= CAPACITY as usize && b <= off);
                    assert_eq!((off | a | b) & 1, 0);
                    assert!(win.start >= cursor && (a + b) / 2 <= limit);
                    assert_eq!(win.end - win.start, (a + b) as u64);
                    assert!(win.end + 1 >= written || (a + b) / 2 == limit);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn usb_profile_matches_pixel_station() -> Result<()> {
        let s = receiver(99_900_000, 1, 0.45, -1, Input::Rtl)?;
        assert_eq!(s.tuning.center, 99_655_000);
        assert_eq!(s.tuning.vfos[0].offset, 245_000);
        assert_eq!(s.tuning.vfos[0].mode, Mode::WFM);
        assert!(!s.source.bias_tee && s.source.gain.is_none());
        for mode in 0..8 {
            for hz in [24_000_000, 24_001_000, 99_900_000, 1_766_000_000] {
                let s = receiver(hz, mode, 0., 297, Input::Rtl)?;
                let v = &s.tuning.vfos[0];
                assert!(v.muted && v.in_capture(s.source.rate));
                assert_eq!(s.tuning.center + v.offset as u64, u64::from(hz));
            }
        }
        assert!(receiver(0, 1, 0., 0, Input::Rtl).is_err());
        assert!(receiver(99_900_000, 8, 0., 0, Input::Rtl).is_err());
        assert!(receiver(99_900_000, 1, f32::NAN, 0, Input::Rtl).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod model_comparison {
    use super::*;
    use crate::engine::{Tuning, select_frequency};

    #[test]
    #[ignore = "run via verification/compare.sh with fresh Lean results"]
    fn lean_vs_rust() {
        let path = std::path::Path::new("verification/logs/vectors.txt");
        let (mut rings, mut tunings, mut centers) = (0, 0, 0);
        let (mut history, mut jobs, mut media) = (0, 0, 0);
        let mut listening = 0;
        let mut receiver_tools = 0;
        let mut signals = 0;
        let mut mobile = 0;
        let mut usb25 = [0; 4];
        let mut flight = [0usize; 8];
        let mut dec26 = [0; 10];
        let mut field = [0; 7];
        let mut fidelity = [0; 21];
        let mut tracking = [0; 11];
        let mut widths = [0; 2];
        let mut transitions = [0; 6];
        let (mut rates, mut returns) = (0, 0);
        for row in std::fs::read_to_string(path).unwrap().lines() {
            let v = row.split_whitespace().collect::<Vec<_>>();
            let n = |i: usize| v[i].parse::<u64>().unwrap();
            if matches!(
                v[0],
                "lag" | "clip" | "retry" | "cw" | "af" | "sample" | "indicator" | "tail"
            ) {
                listening += 1;
            }
            if matches!(v[0], "window" | "part" | "hold" | "gate" | "health") {
                receiver_tools += 1;
            }
            match v[0] {
                "filterWidth" => {
                    let m = Mode::ALL[n(1) as usize];
                    assert_eq!(m.bandwidth(), n(3) as u32);
                    assert_eq!(channel_width(m, n(2) as u32).unwrap_or(0), n(4) as u32);
                    widths[0] += 1;
                }
                "filterDrag" => {
                    let m = Mode::ALL[n(1) as usize];
                    let w = n(4) as u32;
                    assert_eq!(channel_width(m, w).unwrap(), w);
                    widths[1] += 1;
                }
                "gate27" => {
                    let db = |i: usize| v[i].parse::<f32>().unwrap() / 1000.;
                    let (level, carry) = crate::scan::guarded_density(db(1), db(2), db(3), db(4));
                    assert!(
                        (level - db(5)).abs() < 0.0001 && (carry - db(6)).abs() < 0.0001,
                        "{row}"
                    );
                    flight[7] += 1;
                }
                "air27" => {
                    assert_eq!(
                        crate::aviation::carrier(n(1) as u32).unwrap_or_default(),
                        n(2) as u32,
                        "{row}"
                    );
                    flight[0] += 1;
                }
                "alt27" => {
                    assert_eq!(
                        crate::signals::ads::selected_feet(n(1) as u32).unwrap_or(99999),
                        n(2) as u32,
                        "{row}"
                    );
                    flight[1] += 1;
                }
                "vv27" => {
                    assert_eq!(
                        crate::signals::uat::vertical(n(1) as u32, v[2] == "true").unwrap_or(99999),
                        v[3].parse::<i32>().unwrap(),
                        "{row}"
                    );
                    flight[2] += 1;
                }
                "trail27" => {
                    assert_eq!(crate::traffic::connect(n(1), n(2)), v[3] == "true", "{row}");
                    flight[3] += 1;
                }
                "pick27" => {
                    assert_eq!(
                        crate::aviation::choose(n(1) as u8, n(2) as u8, n(3) as u8),
                        n(4) as u8,
                        "{row}"
                    );
                    flight[4] += 1;
                }
                "cancel27" => {
                    assert_eq!(
                        crate::signals::ads::cancellable(
                            v[1] == "true",
                            v[2] == "true",
                            n(3) as u8,
                            v[4] == "true"
                        ),
                        v[5] == "true",
                        "{row}"
                    );
                    flight[5] += 1;
                }
                "keep27" => {
                    use crate::mobile::{AirWindow, keep_gain};
                    let old = AirWindow {
                        clean: 12,
                        aircraft: 3,
                        fixes: 2,
                        power: None,
                    };
                    let new = AirWindow {
                        clean: n(1),
                        aircraft: n(3),
                        fixes: n(4),
                        power: None,
                    };
                    assert_eq!(keep_gain(old, new, n(2)), v[5] == "true", "{row}");
                    flight[6] += 1;
                }
                "credible26" => {
                    assert_eq!(
                        crate::signals::ads::credible(n(1), n(2)),
                        v[3] == "true",
                        "{row}"
                    );
                    dec26[0] += 1;
                }
                "gain26" => {
                    assert_eq!(
                        crate::mobile::better_air(n(1), n(2), n(3)),
                        v[4] == "true",
                        "{row}"
                    );
                    dec26[1] += 1;
                }
                "repair26" => {
                    assert_eq!(
                        crate::signals::ads::repair_allowed(
                            n(1) as u8,
                            n(2) as u8,
                            v[3] == "true",
                            v[4] == "true"
                        ),
                        v[5] == "true",
                        "{row}"
                    );
                    dec26[2] += 1;
                }
                "vote26" => {
                    assert_eq!(
                        crate::signals::same::vote(n(1) as u8, n(2) as u8, n(3) as u8)
                            .map_or(256, u64::from),
                        n(4),
                        "{row}"
                    );
                    dec26[3] += 1;
                }
                "meteor26" => {
                    assert_eq!(
                        crate::dsp::meteor_fits(n(1) as u32, n(2) as u32, n(3) as u32),
                        v[4] == "true",
                        "{row}"
                    );
                    dec26[4] += 1;
                }
                "sync26" => {
                    assert_eq!(
                        crate::rds::repair_window(n(1) as u32),
                        v[2] == "true",
                        "{row}"
                    );
                    dec26[5] += 1;
                }
                "pulse26" => {
                    assert_eq!(
                        crate::decoder::digital::pulse(n(1) as u16),
                        n(2) as u8,
                        "{row}"
                    );
                    dec26[6] += 1;
                }
                "retained26" => {
                    assert_eq!(
                        crate::monitor::retained(n(1), n(2), n(3), n(4), n(5)),
                        v[6] == "true",
                        "{row}"
                    );
                    dec26[7] += 1;
                }
                "acars26" => {
                    assert_eq!(
                        crate::signals::acars::can_append(n(1) as usize, n(2) as u32),
                        v[3] == "true",
                        "{row}"
                    );
                    dec26[8] += 1;
                }
                "positions26" => {
                    let tracks = v[3..5]
                        .iter()
                        .map(|s| {
                            let fix = (*s != "-1").then(|| s.parse::<u64>().unwrap());
                            crate::signals::Track {
                                pos: fix.map(|_| (0., 0.)),
                                fix: fix.unwrap_or(n(2)),
                                ..Default::default()
                            }
                        })
                        .collect();
                    assert_eq!(
                        crate::traffic::recent_positions(&tracks, n(2), v[1] == "true"),
                        n(5) as usize,
                        "{row}"
                    );
                    dec26[9] += 1;
                }
                "stableReserve" => {
                    assert_eq!(
                        crate::mobile::stable_reserve(n(1) as usize, n(2) as usize, n(3) as usize),
                        n(4) as usize,
                        "{row}"
                    );
                    usb25[0] += 1;
                }
                "callRewind" => {
                    assert_eq!(
                        crate::monitor::call_delay(n(1), n(2)).map_or(-1, |v| v as i64),
                        v[3].parse::<i64>().unwrap(),
                        "{row}"
                    );
                    usb25[1] += 1;
                }
                "usb25" => {
                    assert_eq!(valid_usb_rate(n(1) as u32), v[2] == "true", "{row}");
                    usb25[2] += 1;
                }
                "repeat25" => {
                    let mut block = vec![0; n(1) as usize];
                    if v[2] == "false"
                        && let Some(z) = block.last_mut()
                    {
                        *z = 1;
                    }
                    assert_eq!(stuck(&block), v[3] == "true", "{row}");
                    usb25[3] += 1;
                }
                "audioPair" => {
                    use crate::dsp::{adaptive, broadcast};
                    let delay = if n(1) == 0 {
                        broadcast::DELAY
                    } else {
                        adaptive::VOICE_DELAY
                    };
                    assert_eq!(
                        adaptive::pair(delay, n(2) as usize),
                        (n(3) as usize, n(4) as usize)
                    );
                    fidelity[9] += 1;
                }
                "audioCursor" => {
                    assert_eq!(crate::dsp::broadcast::next(n(1) as usize), n(2) as usize);
                    fidelity[10] += 1;
                }
                "pilotGroup" => {
                    let sum: i64 = crate::dsp::broadcast::TAPS
                        .iter()
                        .skip(n(1) as usize)
                        .step_by(48)
                        .map(|x| (x * 1e12).round() as i64)
                        .sum();
                    assert_eq!(sum, v[2].parse::<i64>().unwrap());
                    fidelity[11] += 1;
                }
                "audioHop" => {
                    assert_eq!(crate::dsp::adaptive::mix_step(n(1) as usize), n(2) as usize);
                    let expected = n(3) as f64 / (1_u64 << 63) as f64;
                    let weight = crate::dsp::adaptive::fade(n(1) as usize);
                    assert!((weight - expected).abs() < 1e-12);
                    fidelity[12] += 1;
                }
                "crest" => {
                    let mode = [Mode::NFM, Mode::USB, Mode::LSB, Mode::DSB][n(1) as usize];
                    assert_eq!(
                        crate::dsp::quality::crest_windows(
                            n(2) as u8,
                            mode,
                            n(3) as f32,
                            n(4) as f32
                        ),
                        n(5) as u8,
                        "{row}"
                    );
                    fidelity[18] += 1;
                }
                "sidebandLevel" => {
                    let level = crate::dsp::quality::sideband_level(
                        1.,
                        n(2) as f32 / 100.,
                        n(1) as f32 / 100.,
                        n(3) as f32 / 30000.,
                    );
                    assert!((level - n(4) as f32 / 30000.).abs() < 2e-7, "{row}");
                    fidelity[19] += 1;
                }
                "sidebandOrigin" => {
                    let seconds = crate::dsp::quality::sideband_delay(
                        n(1) as u32,
                        n(2) as u32,
                        n(3) as usize,
                        n(4),
                    );
                    let ticks = seconds * n(1) as f64 * f64::from(crate::dsp::AUDIO_RATE);
                    assert!((ticks - n(5) as f64).abs() < 1e-5, "{row}");
                    fidelity[20] += 1;
                }
                "voiceHold" => {
                    assert_eq!(
                        crate::dsp::quality::voice_hold(n(1) as u16, v[2] == "true"),
                        n(3) as u16
                    );
                    fidelity[15] += 1;
                }
                "voiceBlend" => {
                    assert_eq!(
                        crate::dsp::quality::voice_blend(n(1) as u16, v[2] == "true"),
                        n(3) as u16
                    );
                    fidelity[16] += 1;
                }
                "voiceChanged" => {
                    assert_eq!(
                        crate::dsp::quality::voice_changed(n(1) as f32, n(2) as f32, n(3) as f32),
                        v[4] == "true"
                    );
                    fidelity[17] += 1;
                }
                "voiceMask" => {
                    let (memory, weight) =
                        crate::dsp::adaptive::voice_mask(n(1) as f32 / 1000., n(2) as f32 / 1000.);
                    assert!((memory - n(3) as f32 / 11000.).abs() < 1e-6);
                    assert!((weight - n(4) as f32 / 5060.).abs() < 1e-6);
                    fidelity[14] += 1;
                }
                "rtlReserve" => {
                    assert_eq!(
                        crate::dsp::quality::rtl_reserve(n(1) as usize, n(2) as u32),
                        n(3) as usize
                    );
                    fidelity[13] += 1;
                }
                "design" => {
                    use crate::dsp::quality;
                    assert_eq!(quality::taps(n(1) as u32, n(2) as u32), n(4) as usize);
                    assert_eq!(
                        quality::correction_limit(n(1) as u32, n(2) as u32, n(3) as i32),
                        n(5) as u32
                    );
                    fidelity[0] += 1;
                }
                "phaseBank" => {
                    assert_eq!(
                        crate::dsp::quality::phase_index(n(1), n(2), n(3) as usize),
                        (n(4) as usize, n(5))
                    );
                    fidelity[1] += 1;
                }
                "dspHold" => {
                    assert_eq!(
                        crate::dsp::quality::gate_hold(n(1) as usize, v[2] == "true"),
                        n(3) as usize
                    );
                    assert_eq!(
                        crate::spectral::notch_age(n(4) as u16, v[2] == "true"),
                        n(5) as u16
                    );
                    fidelity[2] += 1;
                }
                "fmBackground" => {
                    assert_eq!(
                        crate::spectral::fm_background(n(1) as f32, n(2) as f32),
                        n(3) as f32,
                        "{row}"
                    );
                    fidelity[8] += 1;
                }
                "pilotScale" => {
                    assert_eq!(
                        crate::dsp::quality::pilot_scale(n(1) as u8),
                        n(2) as u16,
                        "{row}"
                    );
                    fidelity[7] += 1;
                }
                "autoStrength" => {
                    assert_eq!(
                        crate::spectral::auto_strength(n(1) as u8, n(2) as u8),
                        n(3) as u8,
                        "{row}"
                    );
                    fidelity[6] += 1;
                }
                "dsbTop" => {
                    assert_eq!(crate::spectral::dsb_top(n(1) as u32), n(2) as usize);
                    fidelity[5] += 1;
                }
                "cwSpan" => {
                    assert_eq!(crate::dsp::quality::cw_span(n(1) as u8), n(2) as u16);
                    fidelity[3] += 1;
                }
                "stableLevel" => {
                    let level = crate::dsp::quality::stable_level(
                        n(1) as f32 / 100.,
                        n(2) as f32,
                        n(3) as f32,
                    );
                    assert_eq!((level * 100.).round() as u64, n(4), "{row}");
                    fidelity[4] += 1;
                }
                "squawk" => {
                    assert_eq!(
                        crate::signals::ads::squawk(n(1) as u32),
                        n(2) as u16,
                        "{row}"
                    );
                    field[0] += 1;
                }
                "aprs91" => {
                    let bytes = [n(1) as u8, n(2) as u8, n(3) as u8, n(4) as u8];
                    assert_eq!(
                        crate::signals::packet::base91(&bytes).unwrap_or(99999999),
                        n(5) as u32,
                        "{row}"
                    );
                    field[1] += 1;
                }
                "altFilter" => {
                    let f = |i: usize| v[i].parse::<i32>().ok().filter(|&a| a != 999999);
                    assert_eq!(
                        crate::traffic::in_band(f(1), f(2), f(3)),
                        v[4] == "true",
                        "{row}"
                    );
                    field[2] += 1;
                }
                "reportDelay" => {
                    assert_eq!(
                        crate::monitor::report_delay(n(1), n(2), n(3)).unwrap_or(999999),
                        n(4) as u32,
                        "{row}"
                    );
                    field[3] += 1;
                }
                "markerMs" => {
                    assert_eq!(
                        crate::sink::marker_ms(n(1) as u32, n(2) as u32).unwrap_or(9999999999),
                        n(3),
                        "{row}"
                    );
                    field[4] += 1;
                }
                "activityCell" => {
                    assert_eq!(
                        crate::traffic::Band::cell(n(1), n(2) as u32).unwrap_or(99),
                        n(3) as usize,
                        "{row}"
                    );
                    field[5] += 1;
                }
                "rxIssue" => {
                    assert_eq!(
                        crate::reception::trouble(
                            n(1),
                            n(2),
                            v[3] == "true",
                            v[4] == "true",
                            v[5] == "true"
                        ),
                        ["", "I/Q loss", "Slow input", "Near clipping", "Audio gaps"]
                            [n(6) as usize],
                        "{row}"
                    );
                    field[6] += 1;
                }
                "bandEdge" => continue, // Swift
                "freshFix" => {
                    assert_eq!(
                        crate::signals::fresh(n(1), n(2), n(3)),
                        v[4] == "true",
                        "{row}"
                    );
                    tracking[0] += 1;
                }
                "centerReady" => {
                    assert_eq!(
                        crate::traffic::center_ready(n(1), n(2) as usize),
                        v[3] == "true",
                        "{row}"
                    );
                    tracking[8] += 1;
                }
                "centerGate" => {
                    assert_eq!(
                        crate::traffic::near_center(n(1), n(2)),
                        v[3] == "true",
                        "{row}"
                    );
                    tracking[9] += 1;
                }
                "ringCenter" => {
                    let position = |i| (n(i) != 0).then_some((n(i) as f64, 0.));
                    assert_eq!(
                        crate::traffic::ring_center(position(1), position(2), position(3)),
                        position(4),
                        "{row}"
                    );
                    tracking[10] += 1;
                }
                "sector" => {
                    assert_eq!(crate::traffic::sector(n(1) as u32), n(2) as usize, "{row}");
                    tracking[1] += 1;
                }
                "projection" => {
                    assert_eq!(
                        crate::traffic::vector_nm(n(1) as f64, n(2) as u8),
                        n(3) as f64 / 60.,
                        "{row}"
                    );
                    tracking[2] += 1;
                }
                "trackGap" => {
                    let coord = |i: usize| v[i].parse::<f64>().unwrap();
                    assert_eq!(
                        crate::traffic::clear_of_track(
                            [coord(1), coord(2), coord(3), coord(4)],
                            [coord(5), coord(6)],
                            [coord(7), coord(8)]
                        ),
                        v[9] == "true",
                        "{row}"
                    );
                    tracking[7] += 1;
                }
                "otherShip" => {
                    assert_eq!(
                        crate::decoder::ais_shift(n(1))
                            .map_or(0, |shift| n(1).saturating_add_signed(shift.into())),
                        n(2),
                        "{row}"
                    );
                    tracking[3] += 1;
                }
                "settled" => {
                    assert_eq!(crate::scan::settled(n(1), n(2), n(3)), n(4), "{row}");
                    tracking[4] += 1;
                }
                "county" => {
                    assert_eq!(
                        crate::traffic::area_match(n(1) as u32, n(2) as u32),
                        v[3] == "true",
                        "{row}"
                    );
                    tracking[5] += 1;
                }
                "dcsWord" => {
                    let c = n(1) as i16;
                    assert_eq!(
                        (crate::dcs::codeword(c), crate::dcs::codeword(-c)),
                        (n(2) as u32, n(3) as u32),
                        "{row}"
                    );
                    tracking[6] += 1;
                }
                "textPrefix" => {
                    let mask = ((1_u32 << n(4)) - 1) as u16;
                    let prefix = crate::rds::text_prefix(
                        v[1] == "true",
                        v[2] == "true",
                        v[3] == "true",
                        mask,
                    );
                    assert_eq!(prefix.unwrap_or(99) as u64, n(5), "{row}");
                    mobile += 1;
                }
                "autoGain" => {
                    use crate::source::{Direct, SourceConfig};
                    let c = SourceConfig {
                        kind: if v[1] == "true" {
                            Input::Rtl
                        } else {
                            Input::RtlTcp
                        },
                        gain: (v[2] == "true").then_some(0.),
                        digital_agc: v[3] == "true",
                        direct: if v[4] == "true" {
                            Direct::I
                        } else {
                            Direct::Off
                        },
                        ..Default::default()
                    };
                    assert_eq!(crate::mobile::enabled(&c), v[5] == "true", "{row}");
                    mobile += 1;
                }
                "gainPressure" => {
                    assert_eq!(
                        crate::mobile::pressure(n(1), n(2)),
                        (
                            v[3] == "true",
                            v[4] == "true",
                            v[5] == "true",
                            v[6] == "true"
                        ),
                        "{row}"
                    );
                    mobile += 1;
                }
                "gainStep" => {
                    let current = (n(1) != 999).then_some(n(1) as u16);
                    let next = crate::mobile::decision(
                        current,
                        n(2) as u8,
                        n(3) as u8,
                        v[4] == "true",
                        v[5] == "true",
                    );
                    assert_eq!(next.unwrap_or(999) as u64, n(6), "{row}");
                    mobile += 1;
                }
                "limitGain" => {
                    let current = (n(1) != 999).then_some(n(1) as u16);
                    assert_eq!(
                        crate::mobile::limit(current, v[2] == "true") as u64,
                        n(3),
                        "{row}"
                    );
                    mobile += 1;
                }
                "usbRetry" => {
                    let mut usb = crate::mobile::Recovery::default();
                    assert!(usb.request(n(1) as u32));
                    usb.received(n(2) as usize);
                    assert_eq!(usb.request(n(1) as u32), v[3] == "true", "{row}");
                    mobile += 1;
                }
                "liveEdge" => {
                    assert_eq!(Window::live_edge(n(1)), n(2), "{row}");
                    mobile += 1;
                }
                "ramp" => {
                    assert_eq!(
                        crate::dsp::gate_gain(n(1) as u16, v[2] == "true", v[3] == "true") as u64,
                        n(4),
                        "{row}"
                    );
                    signals += 1;
                }
                "excerpt" => {
                    let clip = crate::replay::clip(
                        n(1) as usize,
                        n(2) as u32,
                        crate::replay::Window {
                            end: n(3) as u32,
                            length: n(4) as u32,
                        },
                    );
                    assert_eq!(
                        clip.unwrap_or_default(),
                        (n(5) as usize, n(6) as usize),
                        "{row}"
                    );
                    signals += 1;
                }
                "sameTime" => {
                    assert_eq!(
                        crate::signals::same::minutes(&format!("{:04}", n(1))).unwrap_or(99999)
                            as u64,
                        n(2),
                        "{row}"
                    );
                    signals += 1;
                }
                "weatherBand" => {
                    let mut t = Tuning::default();
                    let mut scan = crate::scan::Scanner::weather(0, 1024000, &t, true).unwrap();
                    for _ in 0..n(1) {
                        assert!(scan.tune(&mut t, 1024000));
                        scan.observe(409600, -50., true)
                    }
                    assert_eq!(scan.hz, n(2), "{row}");
                    signals += 1;
                }
                "nearby" => {
                    let mut bins = [-90.; 64];
                    bins[32 + n(1) as usize] += n(2) as f32;
                    assert_eq!(
                        crate::scan::peak_snap(&bins, 64000, 0) as u64,
                        n(3),
                        "{row}"
                    );
                    signals += 1;
                }
                "exclude" => {
                    let t = Tuning::default();
                    let base = t.center;
                    let mut scan = crate::scan::Scanner::new(
                        crate::scan::ScanRange {
                            start: base,
                            stop: base + 2,
                            step: 1,
                            ..Default::default()
                        },
                        0,
                        1024000,
                        &t,
                        true,
                    )
                    .unwrap();
                    let ok = scan.exclude(
                        (0..3)
                            .filter(|i| n(2) & (1 << i) != 0)
                            .map(|i| base + i)
                            .collect(),
                    );
                    assert_eq!(if ok { scan.hz - base } else { 99 }, n(3), "{row}");
                    if ok {
                        scan.hold(v[1] == "true");
                        scan.observe(1024000, -140., false);
                        assert_eq!(scan.hz - base, n(4), "{row}");
                    }
                    signals += 1;
                }
                // The iPad suite checks these against Swift using the same vector file.
                "lock" | "usb" | "historyMenu" | "predictionMenu" => continue,
                "sweep" => {
                    let mut t = Tuning::default();
                    t.vfos[0].bandwidth = 2000;
                    let plan = crate::scan::ScanRange {
                        start: t.center - 10000,
                        stop: t.center + 10000,
                        step: 10000,
                        adaptive: true,
                        fft_search: true,
                        reverse: v[1] == "true",
                        ..Default::default()
                    };
                    let mut scan = crate::scan::Scanner::new(plan, 0, 64000, &t, false).unwrap();
                    assert!(scan.tune(&mut t, 64000));
                    scan.observe(64000 * 15, -10., true);
                    let mut bins = [-100.; 64];
                    for i in 0..3 {
                        if n(2) & (1 << i) != 0 {
                            bins[22 + 10 * i] = -20.;
                        }
                    }
                    scan.search(&bins, &t, 64000);
                    assert_eq!(scan.hz, plan.start + n(3) * plan.step, "{row}");
                    transitions[0] += 1;
                }
                "capture" => {
                    let mut s = receiver(n(2) as u32, 1, 0.4, -1, Input::Wav).unwrap();
                    let ok = restore_capture(&mut s, n(1) as u32, n(2) as u32, n(3) as u32).is_ok();
                    assert_eq!(ok, v[4] == "true", "{row}");
                    if ok {
                        assert_eq!(
                            (s.source.center, s.tuning.center, s.tuning.vfos[0].offset),
                            (n(5), n(5), v[6].parse::<i32>().unwrap()),
                            "{row}"
                        );
                    }
                    transitions[1] += 1;
                }
                "seek" => {
                    let mut s = crate::monitor::Shift::default();
                    s.clear(15);
                    let mut iq = (v[1] == "true").then_some(());
                    s.seek_output(&mut iq, n(3) as u32, v[2] == "true");
                    s.advance(n(4) as usize * 48);
                    assert_eq!(
                        (u64::from(s.delay_ms), s.pause, iq.is_some()),
                        (n(5), v[6] == "true", v[7] == "true"),
                        "{row}"
                    );
                    transitions[2] += 1;
                }
                "rotate" => {
                    let batch = crate::sink::compare_rotation(
                        n(1) as u32,
                        n(2) as u32,
                        n(3) as usize,
                        v[4] == "true",
                    )
                    .unwrap();
                    assert_eq!(batch, (n(5) as usize, n(6) as usize), "{row}");
                    transitions[3] += 1;
                }
                "noise" => {
                    let mut noise = crate::scan::Noise::default();
                    for median in &v[1..=2] {
                        let mut bins = vec![median.parse::<f32>().unwrap(); 1024];
                        bins[0] = 0.;
                        noise.observe(bins);
                    }
                    let actual = noise.threshold(n(3) as u32, 1024000);
                    let expected = v[4].parse::<f32>().unwrap() / 1000.;
                    assert!((actual - expected).abs() < 0.001, "{row}, got {actual}");
                    transitions[4] += 1;
                }
                "ppm" => {
                    let ppm = crate::source::correction(n(1), n(2), v[3].parse().unwrap());
                    assert_eq!(
                        ppm,
                        (v[4] == "true").then(|| v[5].parse().unwrap()),
                        "{row}"
                    );
                    transitions[5] += 1;
                }
                "window" => assert_eq!(
                    crate::replay::history_skip(n(1) as usize, n(2) as usize, n(3) as usize),
                    (v[4] == "true").then(|| n(5) as usize),
                    "{row}"
                ),
                "part" => assert_eq!(
                    crate::sink::part_frames(n(1) as u32, n(2) as u32),
                    n(3) as u32,
                    "{row}"
                ),
                "hold" => assert_eq!(
                    crate::scan::leave_carrier(v[1] == "true", v[2] == "true", n(3), 15000),
                    v[4] == "true",
                    "{row}"
                ),
                "gate" => assert_eq!(
                    crate::dsp::effective_squelch(
                        v[1] == "true",
                        v[2].parse().unwrap(),
                        v[3].parse().unwrap()
                    ),
                    v[4].parse::<f32>().unwrap(),
                    "{row}"
                ),
                "health" => {
                    let mut h = crate::engine::Health {
                        stalls: 2,
                        longest_ms: 500,
                        ..Default::default()
                    };
                    h.read_time(n(1));
                    assert_eq!((h.stalls, h.longest_ms), (n(2), n(3)), "{row}");
                }
                "sample" => assert_eq!(
                    crate::scan::current_sample((n(2) != 0).then(|| n(2)), n(1)),
                    v[3] == "true",
                    "{row}"
                ),
                "indicator" => assert_eq!(
                    crate::monitor::trigger_label(
                        v[1] == "true",
                        v[2] == "true",
                        (v[3] == "true").then_some(std::path::Path::new("test.wav"))
                    )
                    .is_some(),
                    v[4] == "true",
                    "{row}"
                ),
                "tail" => assert_eq!(
                    crate::monitor::tail_done(n(1), n(2) as u32),
                    v[3] == "true",
                    "{row}"
                ),
                "lag" => assert_eq!(crate::monitor::clamp_delay(n(1), n(2), n(3)), n(4)),
                "clip" => {
                    let actual = crate::archive::selection(1000, n(1), n(2), n(3) as u32);
                    if n(5) == 0 {
                        assert!(actual.is_err())
                    } else {
                        assert_eq!(actual.unwrap(), (n(4) as u32, n(5) as u32));
                    }
                }
                "af" => assert_eq!(u64::from(crate::rds::alternative(n(1) as u8)), n(2)),
                "cw" => assert_eq!(
                    crate::listen::symbol(n(1) as usize, v[2] == "true"),
                    n(3) as usize
                ),
                "retry" => assert_eq!(crate::monitor::retry(n(1) as u32), n(2)),
                "h" => {
                    let (skip, keep) = crate::replay::retention(n(1) as usize, n(2) as usize);
                    assert_eq!((skip, keep), (n(3) as usize, n(4) as usize), "{row}");
                    history += 1;
                }
                "j" => {
                    let last = (n(3) > 0).then(|| n(3) as i64);
                    assert_eq!(
                        crate::schedule::due(100, n(1) as u32, n(2) as i64, last),
                        v[4] == "true",
                        "{row}"
                    );
                    jobs += 1;
                }
                "m" => {
                    use crate::android_usb::Media;
                    let actual = match crate::android_usb::media(n(1) as i32) {
                        Media::Stop => 0,
                        Media::Idle => 1,
                        Media::Audio(false) => 2,
                        Media::Audio(true) => 3,
                    };
                    assert_eq!(actual, n(2), "{row}");
                    media += 1;
                }
                "s" => {
                    let menu = [
                        7999, 8000, 768000, 2048000, 50000000, 61440000, 64000000, 64000001,
                    ];
                    assert_eq!(
                        crate::remote::chosen_rate(&menu, n(1) as i32, v[2] == "true").unwrap_or(0),
                        n(3) as u32,
                        "{row}"
                    );
                    rates += 1;
                }
                "b" => {
                    let selected = (n(2) as usize).checked_sub(1);
                    assert_eq!(
                        crate::engine::blocks_recording(n(1) as usize, selected, v[3] == "true"),
                        v[4] == "true",
                        "{row}"
                    );
                    returns += 1;
                }
                "r" => {
                    let w = Window::plan(n(1), n(2), n(3) as usize).unwrap();
                    assert_eq!((w.start, w.end), (n(4), n(5)), "{row}");
                    assert_eq!(
                        w.spans(),
                        (n(6) as usize, n(7) as usize, n(8) as usize),
                        "{row}"
                    );
                    rings += 1;
                }
                "i" => {
                    let s = receiver(n(1) as u32, 1, 0.45, -1, Input::Rtl).unwrap();
                    assert_eq!(
                        (s.tuning.center, s.tuning.vfos[0].offset),
                        (n(2), n(3) as i32),
                        "{row}"
                    );
                    centers += 1;
                }
                "t" => {
                    let mut t = Tuning {
                        center: n(4),
                        ..Default::default()
                    };
                    let vfo = &mut t.vfos[0];
                    vfo.mode = Mode::ALL[n(1) as usize];
                    vfo.bandwidth = n(2) as u32;
                    vfo.offset = -13;
                    let ok = select_frequency(&mut t, 0, n(5), n(3) as u32, v[6] == "true");
                    if v[6] == "false" {
                        let range = crate::scan::ScanRange {
                            start: n(5),
                            stop: n(5),
                            ..Default::default()
                        };
                        assert_eq!(
                            range.validate(&t, 0, n(3) as u32, false).is_ok(),
                            v[7] == "true",
                            "scan: {row}"
                        );
                    }
                    assert_eq!(
                        (ok, t.center, t.vfos[0].offset),
                        (v[7] == "true", n(8), v[9].parse::<i32>().unwrap()),
                        "{row}"
                    );
                    tunings += 1;
                }
                _ => panic!("unknown reference {row}"),
            }
        }
        assert_eq!(widths, [56, 56]);
        assert_eq!(transitions, [16, 54, 96, 96, 80, 200]);
        println!(
            "matched Lean: {} scanner, capture, replay, WAV, noise and calibration cases",
            transitions.iter().sum::<usize>()
        );
        assert_eq!(receiver_tools, 356);
        assert_eq!(signals, 271);
        assert_eq!(flight, [19002, 2049, 1026, 24, 3136, 256, 135, 560]);
        println!(
            "matched Lean: {} aircraft and monitoring cases",
            flight.iter().sum::<usize>()
        );
        assert_eq!(dec26, [49, 90, 512, 64, 30, 30, 24, 144, 54, 256]);
        println!(
            "matched Lean: {} decoder and replay cases",
            dec26.iter().sum::<usize>()
        );
        assert_eq!(usb25, [168, 48, 10, 14]);
        println!(
            "matched Lean: {} USB, buffer and transmission cases",
            usb25.iter().sum::<usize>()
        );
        assert_eq!(mobile, 1056);
        assert_eq!(
            fidelity,
            [
                288, 60, 772, 256, 224, 13, 4026, 256, 325, 215, 257, 48, 128, 30, 84, 302, 22, 81,
                840, 440, 72
            ]
        );
        println!("matched Lean: {} DSP cases", fidelity.iter().sum::<usize>());
        assert_eq!(field, [8192, 768, 80, 150, 49, 50, 160]);
        println!(
            "matched Lean: {} field and recording cases",
            field.iter().sum::<usize>()
        );
        assert_eq!(tracking, [35, 721, 56, 6, 120, 35, 511, 625, 25, 40, 8]);
        println!(
            "matched Lean: {} tracking, DCS, SAME, dual AIS and scan cases",
            tracking.iter().sum::<usize>()
        );
        println!("matched Lean: {mobile} RDS, gain and USB cases");
        println!("matched Lean: {signals} signal, scan and replay cases");
        println!("matched Lean: {receiver_tools} receiver, scanning and file boundary cases");
        assert_eq!(listening, 656);
        println!("matched Lean: {listening} listening and recording cases");
        assert_eq!((history, jobs, media), (297, 120, 8));
        println!(
            "matched Lean: {history} history windows, {jobs} scheduled starts and {media} Android commands"
        );
        assert_eq!((rates, returns), (20, 2312));
        println!("matched Lean: {rates} sample rates, {returns} recording decisions");
        println!("matched Lean: {rings} ring windows, {tunings} tunings, {centers} iPad centers");
        assert_eq!((rings, tunings, centers), (900, 6336, 8));
    }

    #[test]
    fn ipad_iq_name_should_preserve_capture_center() {
        for hz in [
            24_000_000,
            24_000_001,
            24_245_000,
            99_900_000,
            1_766_000_000,
        ] {
            let s = receiver(hz, 1, 0.45, -1, Input::Rtl).unwrap();
            let name = format!("IQ_{}_WFM_1781000000000.wav", capture_center(hz, false));
            assert_eq!(
                crate::source::recording_center(&name),
                Some(s.source.center)
            );
        }
    }
}
