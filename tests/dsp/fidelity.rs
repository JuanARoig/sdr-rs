//! End-to-end channel tests. Generate RF analytically so the modulator
//! does not accidentally cancel the receiver's finite-difference error.
use super::{C, Channel, Frame, Mode, Vfo, tone};
use std::f64::consts::TAU;

fn iq(rate: u32, ms: u32, f: impl Fn(f64) -> (f64, f64)) -> Vec<C> {
    (0..rate * ms / 1000)
        .map(|i| {
            let (a, p) = f(i as f64 * TAU / rate as f64);
            C::new((a * p.cos()) as f32, (a * p.sin()) as f32)
        })
        .collect()
}
fn receive(v: &Vfo, rate: u32, input: &[C]) -> Vec<Frame> {
    let mut audio = vec![];
    Channel::new(v, rate).process(input, &mut audio);
    assert!(
        audio
            .iter()
            .flatten()
            .all(|x| x.is_finite() && x.abs() <= 1.)
    );
    audio
}
#[test]
fn stereo_separates_both_sides_with_pilot_error() {
    for (pilot, bw, f) in [
        (19000., 180000, 1000.),
        (18998., 180000, 7000.),
        (19002., 250000, 3000.),
    ] {
        for side in [1., -1.] {
            let input = iq(1024000, 700, |t| {
                let hi = 2. * pilot + f;
                let lo = 2. * pilot - f;
                (
                    0.6,
                    75000.
                        * (0.12 * (f * t).sin() / f
                            - 0.09 * (pilot * t).cos() / pilot
                            - side * 0.06 * ((hi * t).cos() / hi + (lo * t).cos() / lo)),
                )
            });
            let mut out = receive(
                &Vfo {
                    bandwidth: bw,
                    deemphasis: 0,
                    volume: 1.,
                    ..Vfo::for_mode(Mode::WFM)
                },
                1024000,
                &input,
            );
            if side < 0. {
                for a in &mut out {
                    a.swap(0, 1);
                }
            }
            let wanted = tone(&out, f as f32);
            for a in &mut out {
                a.swap(0, 1);
            }
            let leak = tone(&out, f as f32);
            assert!(
                wanted > 0.20 && leak < wanted * 0.008,
                "{pilot} {side} signal {wanted} leakage {leak}"
            );
        }
    }
}
#[test]
fn correction_restores_am_sidebands_and_releases_on_disable() {
    for offset in [-2400., 2400.] {
        let x = iq(192000, 1000, |t| {
            (0.5 + 0.2 * (3000. * t).cos(), offset * t)
        });
        let mut v = Vfo {
            afc: true,
            agc: false,
            volume: 1.,
            ..Vfo::for_mode(Mode::AM)
        };
        let mut rx = Channel::new(&v, 192000);
        let mut audio = vec![];
        rx.process(&x, &mut audio);
        assert!((rx.assistance().0 - offset as f32).abs() < 10.);
        let recovered = tone(&audio, 3000.);
        v.afc = false;
        rx.update(&v, 192000);
        rx.process(&x, &mut audio);
        assert_eq!(rx.assistance().0, 0.);
        assert!(recovered > 0.19 && recovered > tone(&audio, 3000.) * 1.5);
    }
}
#[test]
fn afc_stays_in_capture_and_rejects_next_carrier() {
    for (dial, delta) in [(0, 4200), (18900, 1200)] {
        let x = iq(48000, 500, |t| (0.5, (dial + delta) as f64 * t));
        let v = Vfo {
            offset: dial,
            afc: true,
            ..Vfo::for_mode(Mode::AM)
        };
        let mut rx = Channel::new(&v, 48000);
        rx.process(&x, &mut vec![]);
        assert_eq!(rx.assistance().0, 0.);
    }
}
#[test]
fn fm_afc_tracks_bias_without_following_loud_modulation() {
    for (mode, rate, dev, delta) in [
        (Mode::NFM, 96000, 1250., 1800.),
        (Mode::WFM, 480000, 58000., -7000.),
    ] {
        let input = iq(rate, 3000, |t| {
            let angle = 1000. * t;
            (
                0.5 + 0.15 * angle.cos(),
                delta * t + dev / 1000. * angle.sin(),
            )
        });
        let mut rx = Channel::new(
            &Vfo {
                afc: true,
                ..Vfo::for_mode(mode)
            },
            rate,
        );
        rx.process(&input, &mut vec![]);
        assert!(
            (rx.assistance().0 - delta as f32).abs() < 100.,
            "{mode:?} {:?}",
            rx.assistance()
        );
    }
}
#[test]
fn ssb_transition_and_cw_edges_follow_hz_at_different_rates() {
    for rate in [960000, 1024000, 1500000, 2400000] {
        for mode in [Mode::USB, Mode::LSB] {
            let v = Vfo {
                agc: false,
                ..Vfo::for_mode(mode)
            };
            let strength = |freq: f64| {
                tone(
                    &receive(&v, rate, &iq(rate, 150, |t| (0.5, t * freq))),
                    300.,
                )
            };
            let sign = if mode == Mode::USB { 1. } else { -1. };
            let wanted = strength(sign * 300.);
            let rejected = strength(-sign * 300.);
            assert!(
                wanted > 0.15 && rejected < 0.0015 * wanted,
                "{rate} {mode:?} {wanted} {rejected}"
            );
        }
        for bw in [50, 99, 100, 500] {
            let v = Vfo {
                agc: false,
                bandwidth: bw,
                ..Vfo::for_mode(Mode::CW)
            };
            let amp = |offset: f64| {
                let audio = receive(&v, rate, &iq(rate, 200, |t| (0.5, t * offset)));
                let end = &audio[4800..];
                (end.iter().map(|f| f[0] * f[0]).sum::<f32>() / 4800.).sqrt()
            };
            let center = amp(0.);
            let edge = amp(bw as f64 / 2.) / center;
            assert!((0.68..0.73).contains(&edge), "{rate} {bw} {edge}");
            assert!(amp(bw as f64) < center * 0.025);
        }
    }
}
#[test]
fn squelch_retains_weak_onset_and_stops_after_release() {
    for mode in [Mode::AM, Mode::NFM] {
        let input = iq(96000, 500, |t| {
            let active = (0.1..0.35).contains(&(t / TAU));
            let a = if active { 0.0113 } else { 0.0002 };
            let w = 1000. * t;
            if mode == Mode::AM {
                (a * (1. + 0.35 * w.cos()), 0.)
            } else {
                (a, 0.55 * w.sin())
            }
        });
        let v = Vfo {
            squelch: -40.,
            auto_nr: false,
            agc: false,
            ..Vfo::for_mode(mode)
        };
        let y = receive(&v, 96000, &input);
        assert!(y[..4700].iter().all(|x| x[0] == 0.));
        assert!(y[5300..5500].iter().any(|x| x[0].abs() > 0.001));
        assert!(y[18000..].iter().all(|x| x[0] == 0.));
    }
}
#[test]
fn am_gain_preserves_modulation_and_fades_to_envelope() {
    let v = Vfo {
        sync_am: true,
        ..Vfo::for_mode(Mode::AM)
    };
    let mut rx = Channel::new(&v, 96000);
    let mut out = vec![];
    let mut levels = vec![];
    for (a, d) in [(0.5, 0.4), (0.5, 0.04), (0., 0.), (0.05, 0.4)] {
        let x = iq(96000, 1200, |t| (a * (1. + d * (1000. * t).cos()), 70. * t));
        rx.process(&x, &mut out);
        levels.push(tone(&out, 1000.));
    }
    assert!(
        (9.5..10.5).contains(&(levels[0] / levels[1]))
            && levels[2] < 1e-6
            && (levels[0] - levels[3]).abs() < 0.004,
        "{levels:?}"
    );
}
#[test]
fn wfm_response_and_level_match_continuous_preemphasis() {
    for us in [50, 75] {
        let v = Vfo {
            stereo: false,
            deemphasis: us,
            volume: 1.,
            ..Vfo::for_mode(Mode::WFM)
        };
        assert!(!v.agc);
        for (hz, a) in [
            (50., 0.2),
            (1000., 0.02),
            (1000., 0.2),
            (5000., 0.2),
            (14000., 0.2),
        ] {
            let x = iq(480000, 250, |t| (0.55, 75000. * a / hz * (hz * t).sin()));
            let got = tone(&receive(&v, 480000, &x), hz as f32);
            let target = a / (1. + (TAU * hz * us as f64 * 1e-6).powi(2)).sqrt();
            assert!(
                (got / target as f32 - 1.).abs() < 0.045,
                "{hz} {us} {got} expected {target}"
            );
        }
    }
}

#[test]
fn adjacent_and_folded_carriers_are_rejected_across_clock_rates() {
    let v = Vfo {
        agc: false,
        volume: 1.,
        ..Vfo::for_mode(Mode::AM)
    };
    for rate in [192000, 1024000, 2400000, 2500001] {
        let level = |carrier: f64| {
            let x = iq(rate, 150, |t| (0.5 + 0.2 * (1000. * t).cos(), carrier * t));
            tone(&receive(&v, rate, &x), 1000.)
        };
        let wanted = level(0.);
        assert!(wanted > 0.19);
        for interferer in [8333., 12500., 25000., 48000., rate as f64 / 2. - 2000.] {
            let leak = level(interferer);
            assert!(leak < wanted * 0.001, "{rate} {interferer} {leak}");
        }
    }
}

#[test]
fn am_carrier_step_is_quieter_than_the_first_syllable() {
    for a in [0.02, 0.2, 0.6] {
        let v = Vfo {
            auto_nr: false,
            ..Vfo::for_mode(Mode::AM)
        };
        let x = iq(1024000, 250, |t| {
            if t < 0.050 * TAU {
                (0., 0.)
            } else if t < 0.054 * TAU {
                (a, 0.)
            } else {
                (a * (1. + 0.5 * (t * 2000.).sin()), 0.)
            }
        });
        let y = receive(&v, 1024000, &x);
        let peak = |seg: &[Frame]| seg.iter().map(|x| x[0].abs()).fold(0., f32::max);
        let key = peak(&y[2400..2630]);
        let syllable = peak(&y[2700..2990]);
        assert!(
            key < 0.06 && syllable > 0.10,
            "{a} key {key} syllable {syllable}"
        );
    }
}

// Fit the wanted tone over a complete 100 ms interval. Use double precision
// so numerical noise from the measurement stays below the receiver noise.
fn tone_score(y: &[Frame], hz: usize) -> (f64, f64) {
    use rustfft::{FftPlanner, num_complex::Complex64};
    let mut spectrum = y[y.len() - 4800..]
        .iter()
        .map(|a| Complex64::new(a[0] as f64, 0.))
        .collect::<Vec<_>>();
    FftPlanner::new()
        .plan_fft_forward(4800)
        .process(&mut spectrum);
    let wanted = spectrum[hz / 10].norm_sqr();
    let rest = (5..=400)
        .filter(|&i| i != hz / 10)
        .map(|i| spectrum[i].norm_sqr())
        .sum::<f64>();
    (wanted.sqrt() / 2400., 10. * (wanted / rest).log10())
}

#[test]
fn voice_agc_preserves_syllable_levels_across_a_pause() {
    let rate = 192000;
    for mode in [Mode::NFM, Mode::DSB] {
        let input = iq(rate, 1250, |t| {
            let ms = t * 1000. / TAU;
            let strength = match ms as u32 {
                150..=449 | 1000..=1249 => 1.,
                750..=949 => 0.2,
                _ => 0.001,
            };
            let carrier = 24000. * t;
            match mode {
                Mode::NFM => (0.3, carrier + strength * 2. * (1000. * t).sin()),
                _ => (0.06 * strength * (1000. * t).cos(), carrier),
            }
        });
        let v = Vfo {
            offset: 24000,
            ..Vfo::for_mode(mode)
        };
        let audio = receive(&v, rate, &input);
        let level = |ms| tone(&audio[..ms * 48], 1000.);
        let strong = level(430usize);
        assert!(strong > 0.15, "{mode:?} {strong}");
        assert!(level(700) < 0.005 * strong);
        assert!(
            (level(940) / strong - 0.2).abs() < 0.015,
            "{mode:?} {strong} {}",
            level(940)
        );
        assert!(
            (level(1230) / strong - 1.).abs() < 0.01,
            "{mode:?} {strong} {}",
            level(1230)
        );
    }
}

#[test]
fn voice_agc_does_not_buffer_an_analysis_window() {
    let rate = 1_024_000;
    for (mode, delay) in [(Mode::NFM, 233usize), (Mode::DSB, 328)] {
        // A repeatable, non-harmonic multitone has an unambiguous delay
        // peak within the search window. Pre-emphasize the FM input.
        let components = [373., 593., 947., 1217., 1667., 2011., 2321.];
        let input = iq(rate, 400, |t| {
            let carrier = 125000. * t;
            let mut x = 0.;
            for f in components {
                x += if mode == Mode::NFM {
                    250. * ((f * t).sin() / f + TAU * 75e-6 * (f * t).cos())
                } else {
                    0.01 * (f * t).cos()
                };
            }
            if mode == Mode::NFM {
                (0.5, carrier + x)
            } else {
                (x, carrier)
            }
        });
        let v = Vfo {
            offset: 125000,
            ..Vfo::for_mode(mode)
        };
        let audio = receive(&v, rate, &input);
        let reference: Vec<f64> = (12000..16800)
            .map(|n| {
                components
                    .iter()
                    .map(|f| (TAU * f * f64::from(n) / 48000.).cos())
                    .sum()
            })
            .collect();
        let score = |lag: usize| {
            reference
                .iter()
                .zip(&audio[12000 + lag..])
                .map(|(a, b)| a * f64::from(b[0]))
                .sum::<f64>()
        };
        let best = (0..1024)
            .max_by(|&a, &b| score(a).total_cmp(&score(b)))
            .unwrap();
        assert_eq!(best, delay, "{mode:?}");
    }
}

// Measure correlation in a known time window, allowing a constant carrier
// phase for SSB. The sine and cosine references are orthogonal and have
// equal energy over any whole number of periods.
fn correlation(audio: &[Frame], reference: &[(f64, f64)]) -> (f64, f64) {
    assert_eq!(audio.len(), reference.len());
    let (mut i, mut q, mut energy, mut norm) = (0., 0., 0., 0.);
    for (frame, &(re, im)) in audio.iter().zip(reference) {
        let sample = f64::from(frame[0]);
        i += sample * re;
        q += sample * im;
        energy += sample * sample;
        norm += re * re;
    }
    let scale = (energy * norm).sqrt();
    (i / scale, i.hypot(q) / scale)
}

#[test]
fn sideband_phase_and_timing_follow_the_input_clock() {
    // Use odd multiples of 50 Hz. The complex signal repeats every 20 ms.
    let signal = |t: f64| {
        (0..21).fold((0., 0.), |(i, q), n| {
            let (s, c) = (t * (350. + 100. * n as f64)).sin_cos();
            (i + c, q + s)
        })
    };
    // Pin the fractional filter delays in 48 kHz samples, including
    // Auto's 512 frames. Rounding first would rotate the reference.
    for (rate, delay) in [
        (1_024_000, 712.046875_f64),
        (960_000, 712.65),
        (2_400_000, 710.38),
    ] {
        let lag = delay.floor() as usize;
        let reference: Vec<_> = (0..4800)
            .map(|i| signal(TAU * (f64::from(i) - delay.fract()) / 48000.))
            .collect();
        for (mode, sign) in [(Mode::USB, 1.), (Mode::LSB, -1.)] {
            for phase in [0., TAU / 4., -TAU / 8.] {
                let v = Vfo {
                    offset: 125000,
                    ..Vfo::for_mode(mode)
                };
                let period = iq(rate, 20, |t| {
                    let (i, q) = signal(t);
                    (0.006 * i.hypot(q), 125000. * t + phase + sign * q.atan2(i))
                });
                let input = period.repeat(18);
                let audio = receive(&v, rate, &input);
                let start = 9600 + lag;
                let (raw, aligned) = correlation(&audio[start..start + 4800], &reference);
                assert!(aligned > 0.999, "{mode:?} {rate} {phase} {raw} {aligned}");
                assert!(
                    (raw - phase.cos()).abs() < 0.015,
                    "{mode:?} {rate} {phase} {raw}"
                );
                if phase == 0. {
                    let mut ch = Channel::new(&v, rate);
                    let mut block = Vec::new();
                    let mut split = Vec::new();
                    for samples in input.chunks(1777) {
                        ch.process(samples, &mut block);
                        split.extend_from_slice(&block);
                    }
                    assert_eq!(split.len(), audio.len());
                    assert!(split == audio);
                }
            }
        }
    }
}

#[test]
fn narrow_fm_preserves_complex_modulation_and_the_existing_delay() {
    // Build an exact one-second periodic multitone with a fixed random phase
    // per bin. Varying peaks at steady average power used to pump the AGC.
    use rustfft::{FftPlanner, num_complex::Complex64};
    let rate = 1_024_000;
    let mut fft = FftPlanner::<f64>::new();
    let mut reference = vec![Complex64::ZERO; 48000];
    let mut deviation = reference.clone();
    let mut phase = vec![Complex64::ZERO; rate as usize];
    let mut seed = 417_u32;
    for k in 350..=2350 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let tone = Complex64::from_polar(1., TAU * f64::from(seed) / 4294967296.);
        let f = k as f64;
        // Pre-emphasize, then integrate the deviation in the frequency
        // domain. Only the positive half is needed for a real projection.
        deviation[k] = tone * Complex64::new(1., TAU * 75e-6 * f);
        phase[k] = deviation[k] / Complex64::new(0., f);
        reference[k] = tone * Complex64::from_polar(1., -TAU * f * 233.0625 / 48000.);
    }
    fft.plan_fft_inverse(48000).process(&mut reference);
    fft.plan_fft_inverse(48000).process(&mut deviation);
    fft.plan_fft_inverse(phase.len()).process(&mut phase);
    let peak = deviation.iter().map(|a| a.re.abs()).fold(0., f64::max);
    let input: Vec<_> = phase
        .iter()
        .enumerate()
        .map(|(i, angle)| {
            let a = TAU * 125000. * i as f64 / f64::from(rate) + 2500. * angle.re / peak;
            C::new((0.2 * a.cos()) as f32, (0.2 * a.sin()) as f32)
        })
        .collect();
    let v = Vfo {
        offset: 125000,
        ..Vfo::for_mode(Mode::NFM)
    };
    let audio = receive(&v, rate, &input.repeat(2));
    let expected: Vec<_> = reference.iter().map(|x| (x.re, 0.)).collect();
    let (score, _) = correlation(&audio[audio.len() - 48000..], &expected);
    assert!(score > 0.9995, "{score}");
}

#[test]
fn sideband_gain_does_not_create_intermodulation() {
    for (mode, sign) in [(Mode::USB, 1.), (Mode::LSB, -1.)] {
        let period = iq(1_024_000, 10, |t| {
            (0.12 * (600. * t).cos(), (125000. + sign * 1300.) * t)
        });
        let y = receive(
            &Vfo {
                offset: 125000,
                ..Vfo::for_mode(mode)
            },
            1_024_000,
            &period.repeat(90),
        );
        let mut spectrum: Vec<_> = y[y.len() - 4800..]
            .iter()
            .map(|s| rustfft::num_complex::Complex64::new(f64::from(s[0]), 0.))
            .collect();
        rustfft::FftPlanner::new()
            .plan_fft_forward(4800)
            .process(&mut spectrum);
        let wanted = spectrum[70].norm_sqr() + spectrum[190].norm_sqr();
        let residual: f64 = (5..=400)
            .filter(|i| !matches!(i, 70 | 190))
            .map(|i| spectrum[i].norm_sqr())
            .sum();
        assert!(
            wanted > 1. && residual < wanted * 1e-10,
            "{mode:?} {wanted} {residual}"
        );
    }
}

#[test]
fn gain_tracks_level_without_modulating_steady_voice_tones() {
    let rate = 1024000;
    for (mode, hz, minimum) in [
        (Mode::DSB, 1000, 122.),
        (Mode::DSB, 1600, 115.),
        (Mode::NFM, 1000, 79.),
        (Mode::NFM, 2800, 131.),
    ] {
        let mut levels = vec![];
        for a in [0.12, 0.6] {
            let v = Vfo {
                offset: 125000,
                ..Vfo::for_mode(mode)
            };
            assert!(v.agc);
            let x = iq(rate, 900, |t| {
                let p = t * 125000.;
                let f = hz as f64;
                if mode == Mode::DSB {
                    (a * (t * f).cos(), p)
                } else {
                    (a, p + (1250. / f) * (t * f).sin())
                }
            });
            let (level, score) = tone_score(&receive(&v, rate, &x), hz);
            assert!(
                (0.25..0.34).contains(&level) && score > minimum,
                "{mode:?} {hz} {a} {level} {score}"
            );
            levels.push(level);
        }
        assert!((levels[0] - levels[1]).abs() < 0.02);
    }
}

#[test]
fn cw_enhancement_follows_a_detuned_signal_without_moving_its_pitch() {
    for detune in [-120, 0, 100] {
        let mut x = iq(192000, 900, |t| (0.06, t * (20000 + detune) as f64));
        let mut seed = 9457u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed as i32 as f32) * 4e-11
        };
        for z in &mut x {
            *z += C::new(noise(), noise());
        }
        let run = |adaptive| {
            let v = Vfo {
                offset: 20000,
                pitch: 800,
                adaptive,
                auto_nr: false,
                ..Vfo::for_mode(Mode::CW)
            };
            tone_score(&receive(&v, 192000, &x), (800 + detune) as usize)
        };
        let (a, before) = run(0);
        let (b, after) = run(65);
        assert!(
            (0.90..1.10).contains(&(b / a)) && after > before + 1.0,
            "{detune} {a} {b} {before} {after}"
        );
    }
}

#[test]
fn cw_filter_releases_between_fast_dots_and_preserves_chunk_boundaries() {
    let input = iq(96000, 192, |t| {
        let key = (t / TAU * 1000.) as usize % 48 < 24;
        (if key { 0.5 } else { 0. }, t * 90.)
    });
    let v = Vfo {
        adaptive: 100,
        auto_nr: false,
        morse_wpm: 50,
        agc: false,
        ..Vfo::for_mode(Mode::CW)
    };
    let expected = receive(&v, 96000, &input);
    let mut ch = Channel::new(&v, 96000);
    let mut frames = vec![];
    let mut part = vec![];
    for chunk in input.chunks(197) {
        ch.process(chunk, &mut part);
        frames.extend_from_slice(&part);
    }
    assert_eq!(expected, frames);
    let peak = |s: &[Frame]| s.iter().map(|x| x[0].abs()).fold(0., f32::max);
    for dot in frames.as_chunks::<2304>().0 {
        assert!(peak(&dot[720..1024]) > 0.18);
        assert!(peak(&dot[2048..]) < 0.012);
    }
}

fn noise(input: &mut [C], scale: f32) {
    let mut seed = 0x3d532179u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed as i32 as f32) * (scale / 2147483648.)
    };
    for x in input {
        *x += C::new(next(), next());
    }
}

#[test]
fn auto_keeps_clean_audio_exact_and_never_filters_raw_iq() {
    for mode in Mode::ALL {
        let v = Vfo {
            auto_nr: false,
            ..Vfo::for_mode(mode)
        };
        let rate = if mode == Mode::WFM { 512000 } else { 192000 };
        let x = iq(rate, 300, |t| {
            let tone = (1000. * t).cos();
            match mode {
                Mode::AM => (0.5 + 0.18 * tone, 0.),
                Mode::DSB => (0.5 * tone, 0.),
                Mode::NFM => (0.5, 2. * tone),
                Mode::WFM => (0.5, 40. * tone + 0.3 * (19000. * t).sin()),
                Mode::USB => (0.5, 1000. * t),
                Mode::LSB => (0.5, -1000. * t),
                _ => (0.5, 70. * t),
            }
        });
        let off = receive(&v, rate, &x);
        let mut auto = Channel::new(
            &Vfo {
                auto_nr: true,
                adaptive: 90,
                ..v
            },
            rate,
        );
        let mut y = vec![];
        auto.process(&x, &mut y);
        let delay = match mode {
            Mode::CW | Mode::RAW | Mode::WFM => 0,
            Mode::NFM | Mode::DSB => 128,
            _ => 512,
        };
        assert_eq!(auto.noise_reduction(), 0, "{mode:?}");
        assert_eq!(off.len(), y.len());
        assert!(y[..delay].iter().all(|f| *f == [0.; 2]));
        assert!(y[delay..] == off[..off.len() - delay], "{mode:?}");
    }
}

#[test]
fn auto_improves_noisy_signals_in_each_audio_mode() {
    let rate = 512000;
    for mode in Mode::ALL.into_iter().filter(|m| *m != Mode::RAW) {
        let mut x = iq(rate, 750, |t| {
            let tone = (1000. * t).cos();
            match mode {
                Mode::AM => (0.06 + 0.028 * tone, 0.),
                Mode::DSB => (0.06 * tone, 0.),
                Mode::NFM => (0.06, 1.25 * tone),
                Mode::WFM => (0.06, 16. * tone),
                Mode::USB => (0.06, 1000. * t),
                Mode::LSB => (0.06, -1000. * t),
                _ => (0.06, 0.),
            }
        });
        noise(&mut x, 0.074);
        let v = Vfo {
            stereo: false,
            auto_nr: false,
            ..Vfo::for_mode(mode)
        };
        let off = receive(&v, rate, &x);
        let hz = if mode == Mode::CW {
            v.pitch as usize
        } else {
            1000
        };
        let mut rx = Channel::new(&Vfo { auto_nr: true, ..v }, rate);
        let mut y = vec![];
        rx.process(&x, &mut y);
        assert!((45..=65).contains(&rx.noise_reduction()), "{mode:?}");
        let (level, before) = tone_score(&off, hz);
        let (after_level, after) = tone_score(&y, hz);
        assert!(
            after > before + 0.5 && after_level > 0.75 * level,
            "{mode:?} {before} {after} {level} {after_level}"
        );
    }
}

#[test]
fn auto_ignores_a_strong_neighbor_and_recovers_after_noise() {
    let rate = 192000;
    let mut x = iq(rate, 600, |t| (0.05 + 0.025 * (1300. * t).sin(), 0.));
    let clean = x.clone();
    for (i, z) in x.iter_mut().enumerate() {
        *z += C::from_polar(0.4, (TAU * 8333.33 * i as f64 / rate as f64) as f32);
    }
    let v = Vfo {
        auto_nr: true,
        adaptive: 37,
        ..Vfo::for_mode(Mode::AM)
    };
    let mut rx = Channel::new(&v, rate);
    let mut y = vec![];
    rx.process(&x, &mut y);
    assert_eq!(rx.noise_reduction(), 0);
    let mut moderate = clean.clone();
    noise(&mut moderate, 0.018);
    rx.process(&moderate, &mut y);
    assert!(
        (10..60).contains(&rx.noise_reduction()),
        "{}",
        rx.noise_reduction()
    );
    let mut dirty = clean.clone();
    noise(&mut dirty, 0.09);
    rx.process(&dirty, &mut y);
    assert_eq!(rx.noise_reduction(), 65);
    rx.process(&clean, &mut y);
    assert_eq!(rx.noise_reduction(), 0);
    rx.process(&dirty, &mut y);
    let mut v = v;
    v.auto_nr = false;
    rx.update(&v, rate);
    assert_eq!(rx.noise_reduction(), 37);
    v.auto_nr = true;
    rx.update(&v, rate);
    assert_eq!(rx.noise_reduction(), 0);
    rx.process(&dirty, &mut y);
    v.offset = 12000;
    rx.update(&v, rate);
    assert_eq!(rx.noise_reduction(), 0);
}

#[test]
fn auto_preserves_timing_across_irregular_input_and_gain_changes() {
    let rate = 1000000;
    for mode in [Mode::CW, Mode::AM, Mode::WFM, Mode::NFM, Mode::DSB] {
        let v = Vfo {
            auto_nr: true,
            ..Vfo::for_mode(mode)
        };
        let mut x = iq(rate, 760, |t| (0.07, 0.4 * (90. * t).sin()));
        noise(&mut x[60000..420000], 0.1);
        let reference = receive(&v, rate, &x);
        let mut stream = Channel::new(&v, rate);
        let mut block = vec![];
        let mut output = vec![];
        for samples in x.chunks(373) {
            stream.process(samples, &mut block);
            output.extend_from_slice(&block);
        }
        assert_eq!(output.len(), reference.len());
        assert!(output == reference, "{mode:?}");
    }
}

#[test]
fn automatic_reduction_preserves_manual_settings_in_saved_sessions() {
    for mode in Mode::ALL {
        let mut channel = Vfo::for_mode(mode);
        assert!(channel.auto_nr);
        channel.auto_nr = false;
        let saved = serde_json::to_string(&channel).unwrap();
        assert!(!serde_json::from_str::<Vfo>(&saved).unwrap().auto_nr);
    }
    let legacy: Vfo = serde_json::from_str(r#"{"adaptive":42}"#).unwrap();
    assert!(!legacy.auto_nr);
    assert_eq!(legacy.adaptive, 42);
    let mut v = Vfo {
        auto_nr: true,
        ..legacy
    };
    v.set_mode(Mode::USB);
    let restored: Vfo = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
    assert!(restored.auto_nr);
    assert_eq!(restored.adaptive, 42);
}
