use sdr_rs::{
    dsp::{Mode, Vfo},
    engine::{Control, Event, RunOptions, Session, Settings, select_frequency},
    gui::import_profile,
    protocol::Pcm,
    sink::{Paths, Recorders},
    source::{Input, recording_center},
};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, time::Duration};
struct Scratch(PathBuf);
impl std::ops::Deref for Scratch {
    type Target = std::path::Path;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn root(case: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!(
        "sdr-rs-{case}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::create_dir(&dir).unwrap();
    Scratch(dir)
}
fn run(case: &str, src: &str, file: &str, data: Value) -> Settings {
    let dir = root(case);
    fs::write(dir.join("config.json"),json!({"frequency":99900000,"source":src,"moduleInstances":{"Radio":{"module":"radio","enabled":true}}}).to_string()).unwrap();
    fs::write(dir.join(format!("{}_config.json", file)), data.to_string()).unwrap();
    import_profile(&dir).unwrap()
}
#[test]
fn server_default_port() {
    let s=run("port","SDR++ Server","sdrpp_server_source",json!({"hostname":"localhost","port":5259,"servers":{"localhost:05259":{"compression":true,"sampleType":"Float32"}}})).source;
    assert_eq!((s.compression, s.remote_format), (true, Pcm::F32));
}
#[test]
fn server_5_digit_port_control() {
    let s=run("five","SDR++ Server","sdrpp_server_source",json!({"hostname":"localhost","port":15259,"servers":{"localhost:15259":{"compression":true,"sampleType":"Float32"}}})).source;
    assert_eq!((s.compression, s.remote_format), (true, Pcm::F32));
}
#[test]
fn rfspace_port2() {
    let s=run("port2","RFspace","rfspace_source",json!({"hostname":"radio","port":50000,"devices":{"radio:50000":{"gain":-20,"sampleRate":1228800,"rfPort":"Port 2"}}})).source;
    assert_eq!(s.gain, Some(-20.));
    assert_eq!(s.hardware.antenna, Some(1));
}
#[test]
fn rfspace_selected_host() {
    let s=run("host","RFspace","rfspace_source",json!({"hostname":"z","port":50000,"devices":{"a:50000":{"gain":-10,"sampleRate":256000},"z:50000":{"gain":-30,"sampleRate":1228800}}})).source;
    assert_eq!((s.gain, s.rate), (Some(-30.), 1228800));
}
#[test]
fn spyserver_gain_import() {
    let s=run("spy","SpyServer","spyserver",json!({"hostname":"localhost","port":5555,"devices":{"Airspy One [00001234]":{"gainId":5,"sampleRateId":1,"sampleBitDepthId":2}}})).source;
    let saved = &s.hardware.spy_profiles["Airspy One [00001234]"];
    assert_eq!(saved.gain, Some(5));
    assert_eq!(saved.rate_id, Some(1));
    assert_eq!(saved.format, Some(sdr_rs::source::Format::Cf32));
    assert!(
        s.gain.is_none(),
        "do not apply a different radio's gain before connecting"
    );
}
#[test]
fn recorder_failed_switch_keeps_previous_writer() {
    let dir = root("switch");
    let original = Paths {
        audio: Some(dir.join("old.wav")),
        iq: None,
    };
    let taken = dir.join("taken.wav");
    fs::write(&taken, b"in use").unwrap();
    let mut r = Recorders::default();
    r.set(original.clone(), 1024000).unwrap();
    assert!(
        r.set(
            Paths {
                audio: Some(taken.clone()),
                iq: None
            },
            1024000
        )
        .is_err()
    );
    assert_eq!(fs::read(taken).unwrap(), b"in use");
    r.set(original, 1024000).unwrap();
    assert!(r.active());
}
#[test]
fn duplicate_live_recording_filename_does_not_stop_radio() {
    let dir = root("live");
    let taken = dir.join("taken.wav");
    fs::write(&taken, b"in use").unwrap();
    let dest = dir.join("retry.wav");
    let s = Settings {
        audio: false,
        ..Default::default()
    };
    assert_eq!(s.source.kind, Input::Demo);
    let rx = Session::start(
        s,
        RunOptions {
            realtime: true,
            seconds: Some(3.),
            ..Default::default()
        },
    );
    let send = |path: PathBuf| {
        rx.commands
            .send(Control::Record(
                Paths {
                    audio: Some(path),
                    iq: None,
                },
                Default::default(),
            ))
            .unwrap()
    };
    let mut warned = false;
    let mut retried = false;
    loop {
        match rx.events.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Started(_) => send(taken.clone()),
            Event::Warning(w) => {
                assert!(w.contains("Cannot create"));
                warned = true;
            }
            Event::Recording(paths) if paths == Paths::default() => {
                assert!(warned && !retried);
                send(dest.clone());
                retried = true;
            }
            Event::Recording(paths) => {
                assert_eq!(paths.audio.as_ref(), Some(&dest));
                let first = rx
                    .display
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap()
                    .samples;
                assert!(
                    rx.display
                        .recv_timeout(Duration::from_secs(2))
                        .unwrap()
                        .samples
                        > first
                );
                rx.commands.send(Control::Stop).unwrap();
            }
            Event::Ended(result) => {
                assert!(result.unwrap().samples > 0 && retried);
                assert_eq!(fs::read(taken).unwrap(), b"in use");
                assert!(hound::WavReader::open(dest).unwrap().duration() > 0);
                break;
            }
            _ => {}
        }
    }
}
#[test]
fn tuning_limits_property() {
    let mut n = 0;
    for rate in [
        8000, 8001, 48000, 96000, 192000, 250000, 1024000, 2048000, 50000000, 61440000,
    ] {
        for mode in Mode::ALL {
            for bandwidth in [100, 101, 2399, 12500, 180000, 350000] {
                for delta in [
                    -50000001, -1024000, -512000, -24001, -100, 0, 100, 23999, 24000, 512000,
                    1024000, 50000001,
                ] {
                    for can_tune in [true, false] {
                        let mut t = sdr_rs::engine::Tuning::default();
                        t.vfos[0] = Vfo {
                            mode,
                            bandwidth,
                            ..Default::default()
                        };
                        let prev = t.clone();
                        let hz = (t.center as i64 + delta) as u64;
                        let ok = select_frequency(&mut t, 0, hz, rate, can_tune);
                        if ok {
                            assert!(t.vfos[0].in_capture(rate));
                            assert_eq!(t.center as i64 + t.vfos[0].offset as i64, hz as i64);
                            if !can_tune {
                                assert_eq!(t.center, prev.center)
                            }
                        } else {
                            assert_eq!(prev, t)
                        };
                        n += 1;
                    }
                }
            }
        }
    }
    println!("tuning cases {n}");
}
#[test]
fn recording_filename_examples() {
    assert_eq!(
        recording_center("baseband_99900000Hz_14-52-38_17-09-2026.wav"),
        Some(99900000)
    );
    assert_eq!(recording_center("iq_99.9MHz.wav"), Some(99900000));
}

#[test]
fn valid_cw_profile_bandwidth() {
    let s = run(
        "cw",
        "RTL-SDR",
        "radio",
        json!({"Radio":{"selectedDemodId":5,"CW":{"bandwidth":50,"tone":800}}}),
    );
    assert_eq!(s.tuning.vfos[0].mode, Mode::CW);
    assert_eq!(s.tuning.vfos[0].bandwidth, 50);
}
#[test]
fn all_eight_profile_modes() {
    for (i, m) in [
        Mode::NFM,
        Mode::WFM,
        Mode::AM,
        Mode::DSB,
        Mode::USB,
        Mode::CW,
        Mode::LSB,
        Mode::RAW,
    ]
    .iter()
    .enumerate()
    {
        let s = run(
            &format!("mode{i}"),
            "RTL-SDR",
            "radio",
            json!({"Radio":{"selectedDemodId":i}}),
        );
        assert_eq!(s.tuning.vfos[0].mode, *m);
    }
}
#[test]
fn scan_sideband_on_fixed_recording() {
    let mut t = sdr_rs::engine::Tuning::default();
    let mut rejected = vec![];
    for (mode, d) in [(Mode::USB, -23000_i64), (Mode::LSB, 23000)] {
        t.vfos[0] = Vfo {
            mode,
            bandwidth: 2700,
            ..Default::default()
        };
        let hz = t.center.checked_add_signed(d).unwrap();
        assert!(select_frequency(&mut t, 0, hz, 48000, false));
        assert!(t.vfos[0].in_capture(48000));
        let plan = sdr_rs::scan::ScanRange {
            start: hz,
            stop: hz,
            ..Default::default()
        };
        if let Err(e) = plan.validate(&t, 0, 48000, false) {
            rejected.push((mode, d, e.to_string()));
        }
    }
    assert!(
        rejected.is_empty(),
        "manual tuning passed, scan rejected: {:?}",
        rejected
    );
}
#[test]
fn identity_99_9_mhz_wfm() {
    let mut s = Settings {
        audio: false,
        ..Default::default()
    };
    s.source.kind = Input::Demo;
    s.source.rate = 1024000;
    s.tuning.center = 99655000;
    s.source.center = 99655000;
    s.tuning.vfos[0] = Vfo {
        mode: Mode::WFM,
        bandwidth: 180000,
        offset: 245000,
        ..Default::default()
    };
    let rx = Session::start(
        s,
        RunOptions {
            seconds: Some(1.0),
            ..Default::default()
        },
    );
    loop {
        if let Event::Ended(result) = rx.events.recv_timeout(Duration::from_secs(10)).unwrap() {
            let report = result.unwrap();
            assert_eq!(report.samples, 1024000);
            assert_eq!(report.frames, 48000);
            assert!(report.levels[0] > -45.);
            break;
        }
    }
}
#[test]
fn decimation_and_audio_clock_matrix() {
    use rustfft::num_complex::Complex32;
    use sdr_rs::dsp::Channel;
    let mut n = 0;
    for rate in [
        44100, 48000, 96000, 192000, 240000, 250000, 1024000, 2048000, 2400000, 3200000, 10000000,
    ] {
        for mode in Mode::ALL {
            let mut v = Vfo {
                mode,
                bandwidth: mode.bandwidth(),
                ..Default::default()
            };
            let mut ch = Channel::new(&v, rate);
            let (mut samples, mut frames) = (0u64, 0u64);
            let mut out = vec![];
            for (j, len) in [
                1, 2, 31, 63, 64, 127, 113, 333, 997, 4097, 41, 727, 47, 1201, 4951,
            ]
            .into_iter()
            .enumerate()
            {
                if j % 3 == 2 {
                    v.offset += 7;
                    ch.update(&v, rate);
                }
                let iq = vec![Complex32::new(0.3, 0.2); len];
                ch.process(&iq, &mut out);
                assert!(out.iter().flatten().all(|x| x.is_finite() && x.abs() <= 1.));
                samples += len as u64;
                frames += out.len() as u64;
                assert_eq!(
                    frames,
                    samples * 48000 / (rate as u64),
                    "rate {rate}, mode {mode:?}, block {j}"
                );
                n += 1;
            }
        }
    }
    println!("audio clock cases {n}");
}
#[test]
fn reject_output_pair_without_activating_partial_recording() {
    let d = root("partial");
    let mut w = Recorders::default();
    let bad = d.join("already.wav");
    fs::write(&bad, b"exists").unwrap();
    let a = d.join("audio.wav");
    assert!(
        w.set(
            Paths {
                audio: Some(a.clone()),
                iq: Some(bad.clone())
            },
            1024000
        )
        .is_err()
    );
    assert_eq!(fs::read(bad).unwrap(), b"exists");
    assert!(!a.exists());
    w.set(Default::default(), 1024000).unwrap();
    assert!(
        !w.active(),
        "still active after failed start and stop, audio file exists: {}",
        a.exists()
    );
}
#[test]
fn profile_source_with_invalid_rate() {
    let dir = root("badrate");
    fs::write(
        dir.join("config.json"),
        json!({"frequency":99900000,"source":"RTL-TCP"}).to_string(),
    )
    .unwrap();
    fs::write(
        dir.join("rtl_tcp_config.json"),
        json!({"sampleRate":0}).to_string(),
    )
    .unwrap();
    assert!(import_profile(&dir).is_err());
}
#[test]
fn intentional_network_destination_policy() {
    let s = run(
        "noserver",
        "SDR++ Server",
        "sdrpp_server_source",
        json!({"hostname":"radio.example","port":5259}),
    );
    assert!(!s.source.address.contains("radio.example"));
    assert!(!s.source.bias_tee);
}
#[test]
fn profile_active_radio_network_sink_format() {
    let dir = root("audio");
    fs::write(dir.join("config.json"),json!({"frequency":99900000,"moduleInstances":{"Radio":"radio"},"streams":{"Radio":{"sink":"Network"}}}).to_string()).unwrap();
    fs::write(
        dir.join("network_sink_config.json"),
        json!({"Radio":{"sampleRate":48000,"protocol":1,"stereo":false}}).to_string(),
    )
    .unwrap();
    let s = import_profile(&dir).unwrap();
    let ch = &s.extra.streams[0];
    assert!(ch.udp && ch.output.mono && ch.rate == 48000);
}

#[test]
fn spectran_selects_the_right_settings_file() {
    let dir = root("spectran");
    for (file, rate) in [("spectran", 2_400_000), ("spectran_http", 1_200_000)] {
        fs::write(
            dir.join(format!("{file}_config.json")),
            json!({"sampleRate":rate}).to_string(),
        )
        .unwrap();
    }
    for (name, rate) in [("Spectran", 2_400_000), ("Spectran HTTP", 1_200_000)] {
        fs::write(
            dir.join("config.json"),
            json!({"frequency":99900000,"source":name}).to_string(),
        )
        .unwrap();
        assert_eq!(import_profile(&dir).unwrap().source.rate, rate);
    }
}
#[test]
fn unpadded_legacy_port_and_numeric_rfspace_port() {
    let s=run("legacy","SDR++ Server","sdrpp_server_source",json!({"hostname":"local","port":5259,"servers":{"local:5259":{"compression":true,"sampleType":"Int8"}}})).source;
    assert_eq!((s.compression, s.remote_format), (true, Pcm::I8));
    let s = run(
        "numeric",
        "RFspace",
        "rfspace_source",
        json!({"hostname":"radio","port":9000,"devices":{"radio:09000":{"rfPort":1}}}),
    )
    .source;
    assert_eq!(s.hardware.antenna, Some(1));
}
