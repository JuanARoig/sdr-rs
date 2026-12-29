//! Generate periodic complex test signals and score this receiver and optional
//! stereo Float32 reference captures. No driver, network or sound device.
use rustfft::{FftPlanner, num_complex::Complex32 as C};
use sdr_rs::dsp::{Channel, Mode, Vfo};
use std::{f64::consts::TAU, path::Path};

const RATE: u32 = 1_024_000;
const SHIFT: i32 = 125_000;
fn fixture(mode: Mode, difference: f64, error: i32, noisy: bool, f: f64) -> Vec<C> {
    // Independent quadratures, fixed seed, identical samples for both receivers.
    let mut seed = 4831689u64;
    let mut uniform = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed as f64 + 1.) / (u64::MAX as f64)
    };
    (0..RATE / 4)
        .map(|i| {
            let t = TAU * i as f64 / RATE as f64;

            let tone = (f * t).cos();
            let (a, phase) = match mode {
                Mode::WFM => {
                    // Integrate the continuous stereo multiplex before sampling, including
                    // BOTH sidebands. A first-order phase accumulator biases the measurement.
                    let integral = 0.12 * (f * t).sin() / f
                        - 0.09 * (19000. * t).cos() / 19000.
                        - difference
                            * 0.06
                            * (((38000. + f) * t).cos() / (38000. + f)
                                + ((38000. - f) * t).cos() / (38000. - f));
                    (0.6, 75000. * integral)
                }
                Mode::NFM => (0.6, 1250. / f * (f * t).sin()),
                Mode::AM => (0.5 + 0.25 * tone, 0.),
                Mode::USB | Mode::LSB => (0.6, if mode == Mode::USB { f * t } else { -f * t }),
                Mode::DSB => (0.6 * tone, 0.),
                Mode::CW => (0.6, 0.),
                _ => unreachable!(),
            };
            let phi = (SHIFT + error) as f64 * t + phase;
            let z = C::new((a * phi.cos()) as f32, (a * phi.sin()) as f32);
            if noisy {
                z * 0.1
                    + C::from_polar(
                        (0.055 * (-2. * uniform().ln()).sqrt()) as f32,
                        (TAU * uniform()) as f32,
                    )
            } else {
                z
            }
        })
        .collect()
}
fn score(
    name: &str,
    data: &[[f32; 2]],
    hz: usize,
    side: usize,
    limit: usize,
) -> anyhow::Result<()> {
    anyhow::ensure!(data.len() >= 48000, "Need 1 s of audio");
    // Keep the measurement floor below the receiver residual. The input
    // and output samples are still f32, only the meter uses f64.
    let mut fft = FftPlanner::<f64>::new();
    let plan = fft.plan_fft_forward(48000);
    let spectrum = |ch: usize| {
        let mut buf = data[data.len() - 48000..]
            .iter()
            .map(|frame| rustfft::num_complex::Complex64::new(f64::from(frame[ch]), 0.))
            .collect::<Vec<_>>();
        plan.process(&mut buf);
        buf
    };
    let a = spectrum(side);
    let b = spectrum(1 - side);
    let target = a[hz].norm_sqr();
    anyhow::ensure!(
        target.is_finite() && target > 1.,
        "{name} missing test tone"
    );
    let other = a[50..=limit]
        .iter()
        .enumerate()
        .filter(|(i, _)| i + 50 != hz)
        .map(|(_, v)| v.norm_sqr())
        .sum::<f64>();
    let outside = a[50..=limit]
        .iter()
        .enumerate()
        .filter(|(i, _)| (i + 50).abs_diff(hz) > 5)
        .map(|(_, v)| v.norm_sqr())
        .sum::<f64>();
    let db = |x: f64| 10. * (target / x.max(1e-20)).log10();
    println!(
        "{name:21} tone/residual {:6.1} dB  outside 5 Hz {:6.1} dB{}",
        db(other),
        db(outside),
        if name.starts_with("WFM") {
            format!("  channel ratio {:6.1} dB", db(b[hz].norm_sqr()))
        } else {
            String::new()
        }
    );
    Ok(())
}
fn main() -> anyhow::Result<()> {
    let dir = std::env::args_os()
        .nth(1)
        .expect("provide a private scratch directory");
    let dir = Path::new(&dir);
    std::fs::create_dir_all(dir)?;
    for (name, mode, difference, error) in [
        ("AM", Mode::AM, 0., 0),
        ("AM_offset", Mode::AM, 0., 2400),
        ("FM", Mode::NFM, 0., 0),
        ("FM_offset", Mode::NFM, 0., 2400),
        ("WFM_left", Mode::WFM, 1., 0),
        ("WFM_right", Mode::WFM, -1., 0),
        ("USB", Mode::USB, 0., 0),
        ("LSB", Mode::LSB, 0., 0),
        ("CW", Mode::CW, 0., 0),
        ("DSB", Mode::DSB, 0., 0),
        ("AM_high", Mode::AM, 0., 0),
        ("FM_high", Mode::NFM, 0., 0),
        ("USB_high", Mode::USB, 0., 0),
        ("LSB_high", Mode::LSB, 0., 0),
        ("WFM_high", Mode::WFM, 1., 0),
        ("DSB_noise", Mode::DSB, 0., 0),
        ("AM_noise", Mode::AM, 0., 0),
        ("FM_noise", Mode::NFM, 0., 0),
        ("USB_noise", Mode::USB, 0., 0),
        ("LSB_noise", Mode::LSB, 0., 0),
        ("CW_noise", Mode::CW, 0., 0),
        ("WFM_noise", Mode::WFM, 1., 0),
    ] {
        let freq = if name.ends_with("_high") {
            match mode {
                Mode::WFM => 8000,
                Mode::USB | Mode::LSB => 2000,
                _ => 2800,
            }
        } else {
            1000
        };
        let input = fixture(
            mode,
            difference,
            error,
            name.ends_with("_noise"),
            freq as f64,
        );
        let iq = input
            .iter()
            .flat_map(|c| [c.re, c.im])
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let path = dir.join(format!("{name}.cf32"));
        if path.exists() {
            anyhow::ensure!(
                std::fs::read(&path)? == iq,
                "Fixture changed. Use a fresh directory."
            );
        } else {
            anyhow::ensure!(
                !path.with_extension("stereo").exists(),
                "Reference has no matching fixture"
            );
            std::fs::write(path, iq)?;
        }
        let hz = if mode == Mode::CW { 700 } else { freq };
        let limit = if mode == Mode::WFM { 15000 } else { 4000 };
        let side = usize::from(difference < 0.);
        for (label, auto_nr, adaptive) in
            [("sdr-rs", false, 0), ("Auto", true, 0), ("NR65", false, 65)]
        {
            if adaptive != 0 && !name.ends_with("_noise") {
                continue;
            }
            let mut rx = Channel::new(
                &Vfo {
                    mode,
                    bandwidth: mode.bandwidth(),
                    offset: SHIFT,
                    afc: error != 0,
                    auto_nr,
                    adaptive,
                    sync_am: adaptive != 0 && mode == Mode::AM,
                    ..Vfo::for_mode(mode)
                },
                RATE,
            );
            let mut data = vec![];
            let mut v = vec![];
            for i in 0..16 {
                rx.process(&input, &mut v);
                if i >= 12 {
                    data.extend_from_slice(&v);
                }
            }
            score(&format!("{name} {label}"), &data, hz, side, limit)?;
        }
        let file = dir.join(format!("{name}.stereo"));
        if file.is_file() {
            let bytes = std::fs::read(file)?;
            anyhow::ensure!(bytes.len() % 8 == 0, "Truncated reference");
            let reference = bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|v| {
                    [
                        f32::from_le_bytes(v[..4].try_into().unwrap()),
                        f32::from_le_bytes(v[4..].try_into().unwrap()),
                    ]
                })
                .collect::<Vec<_>>();
            score(&format!("{name} SDR++"), &reference, hz, side, limit)?;
        }
    }
    Ok(())
}
