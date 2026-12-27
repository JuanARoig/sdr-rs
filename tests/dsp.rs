use rustfft::num_complex::Complex32 as C;
use sdr_rs::dsp::{Channel, Frame, Mode, Spectrum, Vfo};
use std::f32::consts::TAU;

fn generate(rate: u32, hz: f32, mode: Mode) -> Vec<C> {
    (0..rate / 4)
        .map(|i| {
            let t = i as f32 * TAU / rate as f32;
            let audio = (t * 1000.).sin();
            let (amp, modulation) = match mode {
                Mode::NFM => (0.7, 1.5 * audio),
                Mode::WFM => (0.7, 50. * audio),
                Mode::AM => (0.5 + 0.3 * audio, 0.),
                Mode::CW => (0.7, 0.),
                Mode::LSB => (0.7, -1000. * t),
                _ => (0.7, 1000. * t),
            };
            C::from_polar(amp, hz * t + modulation)
        })
        .collect()
}
fn tone(frames: &[Frame], hz: f32) -> f32 {
    let last = &frames[frames.len() - 4800..];
    last.iter()
        .enumerate()
        .map(|(i, f)| C::from_polar(f[0], hz * TAU * i as f32 / 48000.))
        .sum::<C>()
        .norm()
        / 2400.
}
#[test]
fn every_radio_mode_recovers_its_test_tone() {
    for mode in Mode::ALL {
        let vfo = Vfo {
            mode,
            bandwidth: mode.bandwidth(),
            offset: 180000,
            ..Default::default()
        };
        let mut channel = Channel::new(&vfo, 1024000);
        let mut out = vec![];
        channel.process(&generate(1024000, 180000., mode), &mut out);
        assert_eq!(out.len(), 12000, "{mode:?}");
        let target = tone(&out, if mode == Mode::CW { 700. } else { 1000. });
        let noise = tone(&out, 1200.);
        assert!(
            target > 0.10 && target > noise * 40.,
            "{mode:?} {target} {noise}"
        );
    }
}
#[test]
fn rejects_opposite_sideband_and_obeys_squelch() {
    let input = generate(240000, 0., Mode::USB);
    let mut vfo = Vfo {
        mode: Mode::LSB,
        bandwidth: 2700,
        agc: false,
        ..Default::default()
    };
    let mut out = vec![];
    Channel::new(&vfo, 240000).process(&input, &mut out);
    assert!(tone(&out, 1000.) < 0.005);
    vfo.mode = Mode::USB;
    vfo.squelch = 0.;
    Channel::new(&vfo, 240000).process(&input, &mut out);
    assert!(out.iter().all(|&x| x == [0.; 2]));
}
#[test]
fn arbitrary_block_boundaries_preserve_phase_and_rate() {
    let input = generate(250003, 0., Mode::NFM);
    let mut reference = vec![];
    Channel::new(&Vfo::default(), 250003).process(&input, &mut reference);
    let mut channel = Channel::new(&Vfo::default(), 250003);
    let mut actual = vec![];
    let mut block = vec![];
    for part in input.chunks(137) {
        channel.process(part, &mut block);
        actual.extend_from_slice(&block);
    }
    assert_eq!(actual, reference);
    assert!(actual.len().abs_diff(input.len() * 48000 / 250003) <= 1);
}
#[test]
fn calibrated_fft_orders_negative_frequencies_first() {
    let mut fft = Spectrum::new(4096);
    let tone: Vec<_> = (0..4096)
        .map(|i| C::from_polar(0.5, -TAU * 100. * i as f32 / 4096.))
        .collect();
    for block in tone.chunks(79) {
        fft.feed(block);
    }
    let bins = fft.bins();
    let (i, db) = bins
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap();
    assert_eq!(i, 1948);
    assert!((*db + 6.0206).abs() < 0.01);
}

#[test]
fn wfm_recovers_a_left_only_signal() {
    for bandwidth in [200000, 250000] {
        let vfo = Vfo {
            mode: Mode::WFM,
            bandwidth,
            agc: false,
            deemphasis: 0,
            volume: 1.,
            ..Default::default()
        };
        let mut phase = 0.0;
        let rate = 480000;
        let input: Vec<_> = (0..rate / 2)
            .map(|i| {
                let t = std::f64::consts::TAU * i as f64 / rate as f64;
                let pilot = (19000. * t).sin();
                let sum = 0.12 * (1000. * t).sin();
                let mpx = sum + 0.09 * pilot + sum * (38000. * t).sin();
                phase = (phase + mpx * std::f64::consts::TAU * 75000. / rate as f64)
                    % std::f64::consts::TAU;
                C::from_polar(0.8, phase as f32)
            })
            .collect();
        let mut out = vec![];
        Channel::new(&vfo, rate).process(&input, &mut out);
        let left = tone(&out, 1000.);
        for f in &mut out {
            f.swap(0, 1);
        }
        let right = tone(&out, 1000.);
        assert!(
            left > 0.18 && right < left * 0.05,
            "left {left} right {right}"
        );
    }
}

#[test]
fn all_modes_obey_the_same_clock_on_uneven_blocks() {
    for rate in [
        8000, 48000, 96000, 250003, 1024000, 2048000, 50000000, 61440000,
    ] {
        let input: Vec<_> = (0..4201)
            .map(|i| C::from_polar(0.2, i as f32 * 0.1))
            .collect();
        for mode in Mode::ALL {
            let mut vfo = Vfo::default();
            vfo.set_mode(mode);
            let mut expected = Vec::new();
            Channel::new(&vfo, rate).process(&input, &mut expected);
            let mut ch = Channel::new(&vfo, rate);
            let mut actual = Vec::new();
            let mut block = Vec::new();
            let mut start = 0;
            for end in [0, 1, 2, 21, 22, 23, 31, 32, 33, 1023, 1024, 2049, 4201] {
                ch.process(&input[start..end], &mut block);
                actual.extend_from_slice(&block);
                assert_eq!(
                    actual.len(),
                    end * 48000 / rate as usize,
                    "{mode:?} {rate} at {end}"
                );
                start = end;
            }
            assert_eq!(actual, expected, "{mode:?} {rate}");
        }
    }
}

#[test]
fn missing_vfo_cannot_change_tuning() {
    use sdr_rs::engine::{Tuning, select_frequency};
    let mut tuning = Tuning::default();
    let original = tuning.clone();
    assert!(!select_frequency(&mut tuning, 1, 1, 1024000, true));
    assert_eq!(tuning, original);
    assert!(select_frequency(&mut tuning, 0, 99900000, 1024000, true));
    assert_eq!((tuning.center, tuning.vfos[0].offset), (100000000, -100000));
}

#[test]
fn ctcss_gates_nfm_across_chunks_and_resets_on_retune() {
    let input: Vec<_> = (0..48000)
        .map(|i| {
            let t = i as f32 * TAU / 48000.;
            C::from_polar(0.5, 3.0 * (100. * t).sin() + 1.1 * (1000. * t).sin())
        })
        .collect();
    for requested in [0, 974, 1000, 1035] {
        let mut v = Vfo {
            ctcss: Some(requested),
            fm_nr: 60,
            blanker_db: 15,
            ..Default::default()
        };
        let mut ch = Channel::new(&v, 48000);
        let mut out = Vec::new();
        let mut chunk = Vec::new();
        for block in input.chunks(997) {
            ch.process(block, &mut chunk);
            out.extend_from_slice(&chunk);
        }
        assert_eq!(ch.tone(), Some(1000));
        assert_eq!(out.len(), 48000);
        if requested != 0 {
            assert!(out[..23999].iter().all(|&x| x == [0.; 2]));
        }
        if requested == 1000 || requested == 0 {
            assert!(tone(&out, 1000.) > 0.1);
        } else {
            assert!(out.iter().all(|&x| x == [0.; 2]));
        }
        v.offset = 2000;
        ch.update(&v, 48000);
        assert_eq!(ch.tone(), None);
    }
}

#[test]
fn routes_preserve_stereo_and_isolate_sides() {
    use sdr_rs::dsp::Route;
    let stereo = [0.75, -0.25];
    assert_eq!(Route::Stereo.apply(stereo), stereo);
    assert_eq!(Route::Left.apply(stereo), [0.25, 0.]);
    assert_eq!(Route::Right.apply(stereo), [0., 0.25]);
    assert_eq!(Route::Silent.apply(stereo), [0., 0.]);
}
#[test]
fn out_of_capture_channels_keep_time_without_playing_aliases() {
    for offset in [-245_000, 245_000] {
        let vfo = Vfo {
            offset,
            ..Default::default()
        };
        assert!(!vfo.in_capture(502_499));
        assert!(vfo.in_capture(502_500));
        let mut channel = Channel::new(&vfo, 256_000);
        let mut frames = vec![];
        let mut count = 0;
        for part in generate(256_000, offset as f32, Mode::NFM).chunks(997) {
            channel.process(part, &mut frames);
            assert!(frames.iter().all(|&f| f == [0.; 2]));
            count += frames.len();
        }
        assert_eq!(count, 12_000);
        channel.update(&vfo, 1_024_000);
        channel.process(&generate(1_024_000, offset as f32, Mode::NFM), &mut frames);
        assert_eq!(frames.len(), count);
        assert!(tone(&frames, 1000.) > 0.1);
    }
}

#[test]
fn tuning_keeps_both_edges_in_capture() {
    use sdr_rs::engine::{Tuning, select_frequency};
    let mut t = Tuning::default();
    for (mode, bw, low, high) in [
        (Mode::WFM, 180000, -422000, 422000),
        (Mode::LSB, 2700, -509150, 512000),
        (Mode::USB, 2700, -512000, 509150),
        (Mode::NFM, 12501, -505749, 505749),
    ] {
        t.vfos[0].set_mode(mode);
        t.vfos[0].bandwidth = bw;
        for (edge, sign) in [(low, -1), (high, 1)] {
            t.center = 100000000;
            let hz = t.center.checked_add_signed(edge).unwrap();
            assert!(select_frequency(&mut t, 0, hz, 1024000, false));
            assert_eq!(i64::from(t.vfos[0].offset), edge);
            let old = t.clone();
            let next = hz.checked_add_signed(sign).unwrap();
            assert!(!select_frequency(&mut t, 0, next, 1024000, false));
            assert_eq!(t, old);
            assert!(select_frequency(&mut t, 0, next, 1024000, true));
            assert_eq!(t.center, next);
            assert!(t.vfos[0].in_capture(1024000));
        }
    }
    t.vfos[0].set_mode(Mode::WFM);
    let old = t.clone();
    assert!(!select_frequency(&mut t, 0, 99900000, 48000, true));
    assert_eq!(t, old);
}

#[test]
fn widest_fm_filters_recover_audio_and_reject_adjacent_carriers() {
    let rate = 768000;
    for (mode, bw) in [(Mode::WFM, 250000), (Mode::NFM, 50000)] {
        let v = Vfo {
            mode,
            bandwidth: bw,
            volume: 1.,
            agc: false,
            deemphasis: 0,
            stereo: false,
            ..Default::default()
        };
        let mut out = vec![];
        let mut ch = Channel::new(&v, rate);
        ch.process(&generate(rate, 0., mode), &mut out);
        assert_eq!(out.len(), 12000);
        assert!(tone(&out, 1000.) > 0.03);
        let mut outside = Channel::new(&v, rate);
        let signal: Vec<_> = (0..rate / 5)
            .map(|i| C::from_polar(0.6, TAU * (bw as f32 * 0.85 / rate as f32) * i as f32))
            .collect();
        outside.process(&signal, &mut out);
        assert!(
            outside.level() < ch.level() - 25.,
            "{mode:?} {}",
            outside.level()
        );
    }
}

#[test]
fn dcs_rejects_unmatched_nfm_and_recovers_audio() {
    // ETSI example 065, independent of the receiver's code generator.
    let mut phase = 0f32;
    let samples = (0..240000u64)
        .map(|i| {
            let bit = (i * 1344 / 2400000) % 23;
            let deviation = if (0b10111010001100000110101 >> bit) & 1 == 0 {
                -550.
            } else {
                550.
            };
            phase += TAU * (deviation + 1300. * (TAU * i as f32 / 240.).sin()) / 240000.;
            C::from_polar(0.5, phase)
        })
        .collect::<Vec<_>>();
    for bw in [12500, 36000] {
        for dcs in [None, Some(0o065), Some(-0o065), Some(0o023)] {
            let v = Vfo {
                mode: Mode::NFM,
                bandwidth: bw,
                dcs,
                offset: 0,
                ..Default::default()
            };
            let mut rx = Channel::new(&v, 240000);
            let mut frames = vec![];
            rx.process(&samples, &mut frames);
            let pass = dcs.is_none() || dcs == Some(0o065);
            assert_eq!(rx.dcs_open(), pass, "{dcs:?} {bw}");
            assert_eq!(tone(&frames, 1000.) > 0.05, pass, "{dcs:?} {bw}");
        }
    }
}

#[path = "dsp/fidelity.rs"]
mod fidelity;
