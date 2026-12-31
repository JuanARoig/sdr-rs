use anyhow::Result;
use rustfft::num_complex::Complex32 as C;
use sdr_rs::{
    dsp::Mode,
    engine::{Event, Report, RunOptions, Session, Settings},
    sink::Paths,
    source::{Format, Input, SourceConfig},
};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, UdpSocket},
    thread,
    time::Duration,
};

fn run(settings: Settings, options: RunOptions) -> Result<Report> {
    let session = Session::start(settings, options);
    loop {
        if let Event::Ended(result) = session.events.recv_timeout(Duration::from_secs(10))? {
            return result;
        }
    }
}
#[test]
fn automatic_squelch_rejects_broadband_steps_without_delaying_am() -> Result<()> {
    // Raise the broadband floor between read boundaries, then key an AM tone.
    // Also render the same call against a constant loud background as a timing reference.
    let dir = std::env::temp_dir().join(format!("sdr-rs-squelch-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let source = dir.join("noise.cu8");
    let rate = 1_024_000;
    let mut rng = 73u32;
    let mut bytes = Vec::new();
    let mut reference = Vec::new();
    let start = rate * 3 / 4;
    let end = rate * 7 / 8;
    for i in 0..rate {
        let high = (rate / 4 + 177..rate / 2 + 227).contains(&i) || i >= 5 * rate / 8 + 197;
        let amp = if !high {
            4.
        } else if i < rate / 2 {
            16.
        } else {
            50.
        };
        let x = if (start..end).contains(&i) {
            let t = std::f32::consts::TAU * (i % 2048) as f32 / rate as f32;
            C::from_polar(0.36 + 0.12 * (1000. * t).sin(), -312500. * t)
        } else {
            C::ZERO
        };
        for signal in [x.re, x.im] {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (rng >> 24) as f32 / 127.5 - 1.;
            bytes.push((127.5 + amp * noise + signal * 127.5).round() as u8);
            reference.push((127.5 + 50. * noise + signal * 127.5).round() as u8);
        }
    }
    for group in [false, true] {
        let mut s = Settings {
            audio: false,
            ..Default::default()
        };
        s.source.kind = Input::Raw;
        s.source.format = Format::Cu8;
        s.source.address = source.to_string_lossy().into_owned();
        s.source.rate = rate;
        s.source.center = 119_612_500;
        s.tuning.center = s.source.center;
        s.extra.air_voice = true;
        if group {
            s.extra.monitor_group =
                "119.300 CH Tower\n119.200 AM Clearance\n120.025 CH Ground".into();
        }
        let v = &mut s.tuning.vfos[0];
        v.set_mode(Mode::AM);
        v.auto_squelch = true;
        v.offset = -312500;
        let render = |input: &[u8]| -> Result<Vec<i16>> {
            fs::write(&source, input)?;
            let audio = dir.join(format!("{group}.wav"));
            let r = run(
                s.clone(),
                RunOptions {
                    record: Paths {
                        audio: Some(audio.clone()),
                        iq: None,
                    },
                    ..Default::default()
                },
            )?;
            assert_eq!(r.frames, 48000);
            let pcm = hound::WavReader::open(&audio)?
                .into_samples::<i16>()
                .collect::<Result<Vec<_>, _>>()?;
            fs::remove_file(audio)?;
            Ok(pcm)
        };
        let fixed = render(&reference)?;
        let stepped = render(&bytes)?;
        let onset = |samples: &[i16]| {
            samples
                .as_chunks::<2>()
                .0
                .iter()
                .position(|x| x[0].abs_diff(0) > 8)
                .unwrap()
        };
        assert!(
            stepped[..72000].iter().all(|&x| x == 0),
            "noise opened group={group}"
        );
        let first = onset(&stepped);
        // Compare the first audible sample to the same call at steady gain.
        // Bound both runs independently so a block of added latency cannot pass.
        let limit = if group { 36600 } else { 36480 };
        assert!(
            first <= limit && onset(&fixed) <= limit && first.abs_diff(onset(&fixed)) <= 2,
            "group={group}, stepped={first}, steady={}",
            onset(&fixed)
        );
        assert!(stepped[74000..83000].iter().any(|x| x.abs_diff(0) > 256));
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn direct_aircraft_and_group_channels_keep_the_signal_meter_live() -> Result<()> {
    let mut settings = Settings {
        audio: false,
        ..Default::default()
    };
    settings.extra.monitor_group = "99.940 AM Tower\n100.245 WFM Music".into();
    settings.extra.group_gate = -32.;
    let sample = |s| {
        run(
            s,
            RunOptions {
                seconds: Some(0.125),
                ..Default::default()
            },
        )
    };
    let report = sample(settings.clone())?;
    assert_eq!(report.frames, 6000);
    assert!(report.levels[0] > -40., "{:?}", report.levels);
    settings.extra.monitor_group.clear();
    settings.extra.decoder = sdr_rs::decoder::Kind::Adsb;
    settings.extra.decoder_vfo = 1;
    settings.tuning.vfos[0].offset = 0;
    settings.tuning.vfos[0].set_mode(Mode::RAW);
    settings.source.rate = 2_000_000;
    let report = sample(settings)?;
    assert_eq!(report.frames, 6000);
    assert!(report.levels[0] > -40., "{:?}", report.levels);
    Ok(())
}

#[test]
fn record_replay_and_refuse_overwrite() -> Result<()> {
    let temp = std::env::temp_dir().join(format!(
        "sdr-rs-test-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::create_dir(&temp)?;
    let audio = temp.join("mix.wav");
    let iq = temp.join("baseband.wav");
    let mut config = Settings {
        audio: false,
        ..Default::default()
    };
    config.tuning.vfos[0].set_mode(Mode::AM);
    config.tuning.vfos[0].offset = -60000;
    let capture = run(
        config.clone(),
        RunOptions {
            seconds: Some(0.125),
            record: Paths {
                audio: Some(audio.clone()),
                iq: Some(iq.clone()),
            },
            ..Default::default()
        },
    )?;
    assert_eq!((capture.samples, capture.frames), (128000, 6000));
    let original = fs::read(&audio)?;
    let wav = hound::WavReader::open(&audio)?;
    assert_eq!(
        (wav.spec().channels, wav.spec().sample_rate, wav.duration()),
        (2, 48000, 6000)
    );
    drop(wav);
    config.source.kind = Input::Wav;
    config.source.address = iq.to_string_lossy().into_owned();
    config.source.rate = 48000;
    let replay = run(config.clone(), RunOptions::default())?;
    assert_eq!(replay.rate, 1024000);
    assert_eq!(capture.levels, replay.levels);
    let duplicate = run(
        config,
        RunOptions {
            record: Paths {
                audio: Some(audio.clone()),
                iq: None,
            },
            ..Default::default()
        },
    );
    assert!(duplicate.is_err());
    assert_eq!(fs::read(&audio)?, original);
    fs::remove_file(audio)?;
    fs::remove_file(iq)?;
    fs::remove_dir(temp)?;
    Ok(())
}
#[test]
fn rtl_tcp_header_commands_and_sample_boundaries() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?.to_string();
    let peer = thread::spawn(move || -> Result<()> {
        let mut socket = listener.accept()?.0;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        socket.write_all(b"RTL0")?;
        socket.write_all(&[0; 8])?;
        for (code, value) in [
            (2, 1024000),
            (1, 100000000),
            (5, -12),
            (3, 1),
            (4, 143),
            (8, 0),
            (9, 0),
            (10, 0),
            (1, 101000000),
            (5, 13),
            (3, 0),
            (8, 1),
            (9, 2),
            (10, 1),
        ] {
            let mut cmd = [0; 5];
            socket.read_exact(&mut cmd)?;
            assert_eq!(cmd[0], code);
            assert_eq!(i32::from_be_bytes(cmd[1..].try_into()?), value);
        }
        socket.write_all(&[0])?;
        socket.write_all(&[255, 255, 0])?;
        Ok(())
    });
    let cfg = SourceConfig {
        kind: Input::RtlTcp,
        address,
        gain: Some(14.3),
        ppm: -12,
        ..Default::default()
    };
    let mut radio = cfg.open()?;
    radio.tune(101000000)?;
    radio.configure_rtl(&SourceConfig {
        ppm: 13,
        gain: None,
        digital_agc: true,
        offset_tuning: true,
        direct: sdr_rs::source::Direct::Q,
        ..cfg
    })?;
    let mut out = [C::ZERO; 2];
    assert_eq!(radio.read(&mut out)?, 2);
    assert_eq!(out, [C::new(-1., 1.), C::new(1., -1.)]);
    peer.join().unwrap()
}
#[test]
fn udp_export_respects_stereo_order() -> Result<()> {
    let receiver = UdpSocket::bind("127.0.0.1:0")?;
    receiver.set_read_timeout(Some(Duration::from_secs(2)))?;
    let sink = sdr_rs::sink::UdpSink::open(&receiver.local_addr()?.to_string())?.unwrap();
    let data = [C::new(-0.25, 0.75), C::new(0.1, -0.4)];
    sink.iq(&data)?;
    let mut buf = [0; 128];
    assert_eq!(receiver.recv(&mut buf)?, 16);
    assert_eq!(Format::Cf32.decode(&buf), data[0]);
    assert_eq!(Format::Cf32.decode(&buf[8..]), data[1]);
    sink.audio(&[[1., -1.]])?;
    assert_eq!(receiver.recv(&mut buf)?, 4);
    assert_eq!(&buf[..4], &[255, 127, 1, 128]);
    Ok(())
}
#[test]
fn raw_sample_formats() {
    assert_eq!(Format::Cs8.decode(&[128, 64]), C::new(-1., 0.5));
    assert_eq!(Format::Cs16.decode(&[0, 128, 0, 32]), C::new(-1., 0.25));
}

#[test]
fn short_mixed_capture_is_independent_of_channel_order() -> Result<()> {
    for modes in [[Mode::NFM, Mode::WFM], [Mode::WFM, Mode::NFM]] {
        let mut settings = Settings {
            audio: false,
            ..Default::default()
        };
        settings.source.rate = 1024000;
        settings.tuning.vfos.resize_with(2, Default::default);
        for (vfo, mode) in settings.tuning.vfos.iter_mut().zip(modes) {
            vfo.set_mode(mode);
        }
        let report = run(
            settings,
            RunOptions {
                seconds: Some(22. / 1024000.),
                ..Default::default()
            },
        )?;
        assert_eq!((report.samples, report.frames), (22, 1));
    }
    Ok(())
}

#[test]
fn bias_requires_explicit_local_request_and_is_never_restored() -> Result<()> {
    let cfg = SourceConfig {
        kind: Input::RtlTcp,
        bias_tee: true,
        ..Default::default()
    };
    assert!(cfg.open().is_err());
    let mut saved = serde_json::to_value(cfg)?;
    assert!(saved.get("bias_tee").is_none());
    saved["bias_tee"] = true.into();
    assert!(!serde_json::from_value::<SourceConfig>(saved)?.bias_tee);
    let old: Settings =
        serde_json::from_str(r#"{"source":{"kind":"Rtl"},"tuning":{"vfos":[{"mode":"WFM"}]}}"#)?;
    assert!(!old.source.bias_tee && !old.source.digital_agc);
    assert_eq!(old.tuning.vfos[0].ctcss, None);
    Ok(())
}

#[test]
fn wave_encodings_skip_only_audio_and_keep_exact_tail() -> Result<()> {
    use sdr_rs::sink::{Encoding, RecordOptions, Recorders};
    let root = std::env::temp_dir().join(format!("sdr-rs-formats-{}", std::process::id()));
    fs::create_dir(&root)?;
    for (enc, bits) in Encoding::ALL.into_iter().zip([8, 16, 24, 32, 32]) {
        let audio = root.join(format!("{enc:?}.wav"));
        let iq = root.join(format!("iq-{enc:?}.wav"));
        let mut r = Recorders::default();
        let opts = RecordOptions {
            audio: enc,
            iq: enc,
            mono: true,
            skip_silence: true,
            hang_ms: 1,
            ..Default::default()
        };
        r.configure(
            Paths {
                audio: Some(audio.clone()),
                iq: Some(iq.clone()),
            },
            48000,
            opts,
        )?;
        r.write(&[C::new(0.25, -0.5); 20], &[[0., 0.]; 20])?;
        r.write(&[C::ONE], &[[0.75, 0.25]])?;
        r.write(&[C::ZERO; 30], &[[0., 0.]; 30])?;
        r.write(&[C::ZERO; 50], &[[0., 0.]; 50])?;
        r.set(Paths::default(), 48000)?;
        let reader = hound::WavReader::open(&audio)?;
        assert_eq!(
            (
                reader.spec().bits_per_sample,
                reader.spec().channels,
                reader.duration()
            ),
            (bits, 1, 49)
        );
        let base = hound::WavReader::open(&iq)?;
        assert_eq!(
            (
                base.spec().bits_per_sample,
                base.spec().channels,
                base.duration()
            ),
            (bits, 2, 101)
        );
        let cfg = SourceConfig {
            kind: Input::Wav,
            address: iq.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let mut input = cfg.open()?;
        let mut buf = [C::ZERO; 101];
        assert_eq!(input.read(&mut buf)?, 101);
        assert!((buf[0] - C::new(0.25, -0.5)).norm() < 0.01);
        drop((input, reader, base));
        fs::remove_file(audio)?;
        fs::remove_file(iq)?;
    }
    fs::remove_dir(root)?;
    Ok(())
}

#[test]
fn single_vfo_recording_is_independent_of_speaker_and_mix() -> Result<()> {
    use sdr_rs::dsp::{Route, Vfo};
    let audio = std::env::temp_dir().join(format!("sdr-rs-vfo-{}.wav", std::process::id()));
    let mut settings = Settings {
        audio: false,
        ..Default::default()
    };
    settings.tuning.vfos.push(Vfo {
        route: Route::Silent,
        offset: -60000,
        mode: Mode::AM,
        bandwidth: 10000,
        ..Default::default()
    });
    settings.recording.vfo = Some(1);
    run(
        settings,
        RunOptions {
            seconds: Some(0.2),
            record: Paths {
                audio: Some(audio.clone()),
                iq: None,
            },
            ..Default::default()
        },
    )?;
    let samples = hound::WavReader::open(&audio)?
        .into_samples::<i16>()
        .step_by(2)
        .collect::<Result<Vec<_>, _>>()?;
    let tone = |hz: f32| {
        samples
            .iter()
            .enumerate()
            .map(|(i, &x)| C::from_polar(x as f32, std::f32::consts::TAU * i as f32 * hz / 48000.))
            .sum::<C>()
            .norm()
    };
    assert!(tone(600.) > 10. * tone(1000.));
    fs::remove_file(audio)?;
    Ok(())
}

#[test]
fn range_scan_visits_every_step_in_sample_time_and_wraps() -> Result<()> {
    use sdr_rs::scan::ScanRange;
    let s = Settings {
        audio: false,
        ..Default::default()
    };
    let scan = ScanRange {
        start: 100000000,
        stop: 100025000,
        step: 10000,
        dwell_ms: 100,
        threshold: 0.,
        ..Default::default()
    };
    let session = Session::start(
        s,
        RunOptions {
            scan: Some(scan),
            seconds: Some(0.35),
            ..Default::default()
        },
    );
    let mut offsets = Vec::new();
    loop {
        match session.events.recv_timeout(Duration::from_secs(5))? {
            Event::Remote(t) => offsets.push(t.vfos[0].offset),
            Event::Ended(r) => {
                assert_eq!(r?.frames, 16800);
                break;
            }
            _ => {}
        }
    }
    assert_eq!(offsets, [0, 10000, 20000, 0]);
    Ok(())
}
#[test]
fn scan_volume_does_not_interrupt_bookmark_mode_or_traversal() -> Result<()> {
    use sdr_rs::dsp::Mode;
    use sdr_rs::engine::Control;
    let cfg = Settings {
        audio: false,
        ..Default::default()
    };
    let center = cfg.tuning.center;
    let session = Session::start(
        cfg,
        RunOptions {
            seconds: Some(4.),
            realtime: true,
            ..Default::default()
        },
    );
    session
        .commands
        .send(Control::ScanList(
            vec![(center, Mode::WFM), (center + 10000, Mode::AM)],
            0.,
            false,
        ))
        .unwrap();
    let next = || -> Result<_> {
        loop {
            match session.events.recv_timeout(Duration::from_secs(5))? {
                Event::Remote(t) => return Ok(t),
                Event::ScanStopped | Event::Ended(_) => anyhow::bail!("Scan stopped early"),
                _ => {}
            }
        }
    };
    assert_eq!(next()?.vfos[0].mode, Mode::WFM);
    for (volume, mode) in [(0., Mode::AM), (0.4, Mode::WFM)] {
        session.commands.send(Control::ScanVolume(volume)).unwrap();
        session.commands.send(Control::Skip).unwrap();
        let t = next()?;
        assert_eq!(t.vfos[0].mode, mode);
        assert_eq!((t.vfos[0].volume, t.vfos[0].muted), (volume, volume == 0.));
    }
    session.commands.send(Control::Stop).unwrap();
    Ok(())
}
#[test]
fn channel_export_and_full_band_file_have_distinct_clocks() -> Result<()> {
    let rx = UdpSocket::bind("127.0.0.1:0")?;
    rx.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut s = Settings {
        audio: false,
        udp_iq: rx.local_addr()?.to_string(),
        ..Default::default()
    };
    s.extra.decimate = 2;
    s.extra.iq_rate = 12000;
    s.extra.iq_vfo = Some(1);
    s.tuning.vfos[0].offset = -60000;
    let path = std::env::temp_dir().join(format!("sdr-rs-clock-{}.wav", std::process::id()));
    let r = run(
        s,
        RunOptions {
            seconds: Some(0.01),
            record: Paths {
                iq: Some(path.clone()),
                audio: None,
            },
            ..Default::default()
        },
    )?;
    let mut bytes = [0; 1300];
    assert_eq!(rx.recv(&mut bytes)?, 120 * 8);
    assert_eq!(r.rate, 512000);
    let file = hound::WavReader::open(&path)?;
    assert_eq!((file.spec().sample_rate, file.duration()), (512000, 5120));
    drop(file);
    fs::remove_file(path)?;
    Ok(())
}
#[test]
fn fixed_if_follows_rig_and_sends_dial_changes() -> Result<()> {
    use sdr_rs::engine::Control;
    use std::io::{BufRead, BufReader};
    let server = TcpListener::bind("127.0.0.1:0")?;
    let mut settings = Settings {
        audio: false,
        ..Default::default()
    };
    settings.extra.rig_client = server.local_addr()?.to_string();
    settings.extra.rig_if = 10_700_000;
    let session = Session::start(
        settings,
        RunOptions {
            realtime: true,
            ..Default::default()
        },
    );
    let (mut socket, _) = server.accept()?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut lines = BufReader::new(socket.try_clone()?).lines();
    assert_eq!(lines.next().unwrap()?, "f");
    socket.write_all(b"99900000\n")?;
    loop {
        match session.events.recv_timeout(Duration::from_secs(2))? {
            Event::Remote(mut t) => {
                assert_eq!(t.center, 99900000);
                t.center = 100100000;
                session.commands.send(Control::Tune(t))?;
                break;
            }
            Event::Ended(e) => anyhow::bail!("{e:?}"),
            _ => {}
        }
    }
    assert_eq!(lines.next().unwrap()?, "F 100100000");
    socket.write_all(b"RPRT 0\n")?;
    session.commands.send(Control::Stop)?;
    Ok(())
}
#[test]
fn independent_module_files_and_network_rate() -> Result<()> {
    use sdr_rs::decoder::Kind;
    use sdr_rs::options::{DecoderProfile, RecorderProfile};
    let rx = UdpSocket::bind("127.0.0.1:0")?;
    rx.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut s = Settings {
        audio: false,
        udp_audio: rx.local_addr()?.to_string(),
        ..Default::default()
    };
    let dir = std::env::temp_dir().join(format!("sdr-rs-modules-{}", std::process::id()));
    fs::create_dir(&dir)?;
    s.extra.udp_packet = 81;
    s.extra.udp_mono = true;
    s.extra.network_rate = 8000;
    s.extra.udp_audio_format = sdr_rs::stream::Sample::I8;
    s.tuning.vfos.push(sdr_rs::dsp::Vfo {
        offset: -60000,
        mode: Mode::AM,
        ..Default::default()
    });
    for id in 0..2 {
        s.extra.recorders.push(RecorderProfile {
            enabled: true,
            audio: dir.join(format!("{id}.wav")).to_string_lossy().into_owned(),
            options: sdr_rs::sink::RecordOptions {
                vfo: Some(id),
                mono: true,
                ..Default::default()
            },
            ..Default::default()
        });
        s.extra.decoders.push(DecoderProfile {
            decoder: Kind::Meteor,
            decoder_vfo: id + 1,
            decoder_out: dir.join(format!("{id}.s")).to_string_lossy().into_owned(),
            ..Default::default()
        });
    }
    let r = run(
        s,
        RunOptions {
            seconds: Some(0.02),
            ..Default::default()
        },
    )?;
    let mut buf = [0; 128];
    let mut count = 0;
    while count < 160 {
        let n = rx.recv(&mut buf)?;
        assert!((1..=81).contains(&n));
        count += n;
    }
    assert_eq!(count, 160);
    for id in 0..2 {
        assert_eq!(
            hound::WavReader::open(dir.join(format!("{id}.wav")))?.duration(),
            r.frames as u32
        );
        assert!(fs::metadata(dir.join(format!("{id}.s")))?.len() > 2000);
    }
    assert_ne!(fs::read(dir.join("0.wav"))?, fs::read(dir.join("1.wav"))?);
    fs::remove_dir_all(dir)?;
    Ok(())
}
#[test]
fn hermes_loopback() -> Result<()> {
    let u = UdpSocket::bind("127.0.0.1:0")?;
    u.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut c = SourceConfig {
        kind: Input::Native,
        address: "hermes".into(),
        rate: 192000,
        center: 7100000,
        ..Default::default()
    };
    c.hardware.endpoint = u.local_addr()?.to_string();
    let mut src = c.open()?;
    let mut data = [0; 1032];
    for id in [0, 1, 2] {
        assert_eq!(u.recv(&mut data)?, 1032);
        assert_eq!(data[11], id << 1);
    }
    let (n, a) = u.recv_from(&mut data)?;
    assert_eq!(n, 64);
    assert_eq!(&data[..4], &[239, 254, 4, 129]);
    data.fill(0);
    data[..4].copy_from_slice(&[239, 254, 1, 6]);
    data[8..11].fill(127);
    data[520..523].fill(127);
    data[19] = 64;
    u.send_to(&data, a)?;
    let mut b = [C::ZERO; 128];
    assert_eq!(src.read(&mut b[..3])?, 3);
    assert_eq!(b[0].re, 0.5);
    assert_eq!(src.read(&mut b)?, 123);
    drop(src);
    assert_eq!(u.recv(&mut data)?, 64);
    assert_eq!(data[3], 0);
    Ok(())
}

#[test]
fn channel_nine_udp_audio_and_separate_iq() -> Result<()> {
    let receive = || -> Result<_> {
        let s = UdpSocket::bind("127.0.0.1:0")?;
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        Ok(s)
    };
    let audio = receive()?;
    let iq = receive()?;
    let mut cfg = Settings {
        audio: false,
        ..Default::default()
    };
    cfg.tuning.vfos.resize(9, cfg.tuning.vfos[0].clone());
    cfg.tuning.vfos[8].set_mode(Mode::AM);
    cfg.tuning.vfos[8].offset = -60000;
    cfg.extra.streams = vec![
        serde_json::from_value(serde_json::json!({
            "vfo":9,"rate":24000,"address":audio.local_addr()?.to_string(),"mono":true
        }))?,
        serde_json::from_value(serde_json::json!({
            "vfo":1,"rate":96000,"iq":true,"sample":"F32","address":iq.local_addr()?.to_string()
        }))?,
    ];
    cfg.extra.streams[0].vfo = 10;
    assert!(cfg.validate().is_err());
    cfg.extra.streams[0].vfo = 9;
    let report = run(
        cfg,
        RunOptions {
            seconds: Some(0.025),
            ..Default::default()
        },
    )?;
    assert_eq!(report.frames, 1200);
    for (s, expected) in [(audio, 600 * 2), (iq, 2400 * 8)] {
        let mut data = vec![];
        let mut buf = [0; 65536];
        while data.len() < expected {
            let n = s.recv(&mut buf)?;
            data.extend_from_slice(&buf[..n]);
        }
        assert_eq!(data.len(), expected);
        assert!(data.iter().any(|&b| b != 0));
    }
    Ok(())
}

#[test]
fn pluto_iiod_discovery_tune_and_split_refill() -> Result<()> {
    for rate in [2_000_000u32, 61_440_000] {
        check_pluto_clock(rate)?;
    }
    Ok(())
}
fn check_pluto_clock(rate: u32) -> Result<()> {
    use std::io::{BufRead, BufReader};
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut cfg = SourceConfig {
        kind: Input::Native,
        address: "pluto-ip".into(),
        rate,
        center: 99900000,
        ..Default::default()
    };
    cfg.hardware.endpoint = listener.local_addr()?.to_string();
    let peer = thread::spawn(move || -> Result<()> {
        let mut conn = BufReader::new(listener.accept()?.0);
        conn.get_ref()
            .set_read_timeout(Some(Duration::from_secs(3)))?;
        let request = |s: &mut BufReader<std::net::TcpStream>, cmd: &str| -> Result<()> {
            let mut line = String::new();
            s.read_line(&mut line)?;
            assert_eq!(line, format!("{cmd}\r\n"));
            Ok(())
        };
        request(&mut conn, "PRINT")?;
        let xml = "<context><device id='iio:device2' name='ad9361-phy'/><device id='iio:device7' name='cf-ad9361-lpc'/></context>";
        writeln!(conn.get_mut(), "{}\n{xml}", xml.len())?;
        let hz = rate.to_string();
        let width = if rate == 2_000_000 {
            "2000000"
        } else {
            "52000000"
        };
        for (key, v) in [
            ("INPUT voltage0 sampling_frequency", hz.as_str()),
            ("INPUT voltage0 rf_bandwidth", width),
            ("OUTPUT altvoltage0 frequency", "99900000"),
        ] {
            request(&mut conn, &format!("WRITE iio:device2 {key} {}", v.len()))?;
            let mut value = vec![0; v.len()];
            conn.read_exact(&mut value)?;
            assert_eq!(value, v.as_bytes());
            writeln!(conn.get_mut(), "{}", v.len())?;
        }
        request(&mut conn, "OPEN iio:device7 8192 00000003")?;
        conn.get_mut().write_all(b"0\n")?;
        request(&mut conn, "READBUF iio:device7 32768")?;
        conn.get_mut()
            .write_all(b"4\n00000003\n\x00\x04\x00\xfc32764\n")?;
        conn.get_mut().write_all(&[0; 32764])?;
        request(&mut conn, "READBUF iio:device7 32768")?;
        conn.get_mut().write_all(b"32769\n")?;
        Ok(())
    });
    let mut src = cfg.open()?;
    let mut samples = vec![C::ZERO; 8192];
    assert_eq!(src.read(&mut samples[..1])?, 1);
    assert_eq!(samples[0], C::new(0.5, -0.5));
    assert_eq!(src.read(&mut samples)?, 8191);
    assert!(src.read(&mut samples).is_err());
    peer.join().unwrap()
}

#[test]
fn reconfigure_streams_without_stopping_the_receiver() -> Result<()> {
    use sdr_rs::{
        engine::Control,
        stream::{Config, Route, Sample},
    };
    let mut s = Settings {
        audio: false,
        ..Default::default()
    };
    let aux = s.tuning.auxiliary(-60000);
    assert_eq!(aux, 2);
    assert!(s.tuning.vfos[1].auxiliary);
    assert_eq!(s.tuning.vfos[0].offset, 0);
    let session = Session::start(
        s,
        RunOptions {
            seconds: Some(6.),
            realtime: true,
            ..Default::default()
        },
    );
    let socket = UdpSocket::bind("127.0.0.1:0")?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut route = Route {
        vfo: aux,
        iq: true,
        output: Config {
            address: socket.local_addr()?.to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let apply = |id, on, route| -> Result<()> {
        session.commands.send(Control::Stream(id, route))?;
        loop {
            match session.events.recv_timeout(Duration::from_secs(3))? {
                Event::Stream(i, live) if i == id => {
                    assert_eq!(live.is_some(), on);
                    if id == 3 && on {
                        assert_eq!(live.unwrap().rate, 48000);
                    }
                    return Ok(());
                }
                Event::Ended(e) => anyhow::bail!("Premature stop {e:?}"),
                _ => {}
            }
        }
    };
    let mut wide = route.clone();
    wide.vfo = 0;
    wide.output.sample = Sample::F32;
    apply(9, true, Some(wide.clone()))?;
    let mut full = [0; 2048];
    let len = socket.recv(&mut full)?;
    assert!(len > 0 && len % 8 == 0);
    assert!(
        full[..len]
            .as_chunks::<4>()
            .0
            .iter()
            .all(|x| f32::from_le_bytes(*x).is_finite())
    );
    wide.output.sample = Sample::I8;
    apply(9, true, Some(wide))?;
    apply(9, false, None)?;
    apply(3, true, Some(route.clone()))?;
    let mut bytes = [0; 2048];
    assert!(socket.recv(&mut bytes)? > 0);
    let addr = TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let mut tcp = Route {
        udp: false,
        output: Config {
            address: addr.to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    apply(6, true, Some(tcp.clone()))?;
    let mut client = std::net::TcpStream::connect(addr)?;
    client.set_read_timeout(Some(Duration::from_secs(2)))?;
    client.read_exact(&mut bytes[..32])?;
    tcp.rate = 24000;
    tcp.output.sample = Sample::I8;
    apply(6, true, Some(tcp))?;
    route.rate = 50_000_000;
    apply(3, true, Some(route))?;
    assert!(
        matches!(session.events.recv_timeout(Duration::from_secs(2))?,Event::Warning(w) if w.contains("passband"))
    );
    apply(3, false, None)?;
    client.read_exact(&mut bytes[..32])?;
    apply(6, false, None)?;
    session.commands.send(Control::Stop)?;
    loop {
        if let Event::Ended(r) = session.events.recv_timeout(Duration::from_secs(2))? {
            assert!(r?.samples > 0);
            break;
        }
    }
    Ok(())
}

#[test]
fn rig_controls_the_second_recorder_with_first_disabled() -> Result<()> {
    use sdr_rs::{engine::Control, options::RecorderProfile};
    let dir = std::env::temp_dir().join(format!("sdr-rs-rig-second-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let addr = TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let mut s = Settings {
        audio: false,
        rigctl: addr.to_string(),
        ..Default::default()
    };
    s.extra.rig_record_dir = dir.to_string_lossy().into_owned();
    s.extra.recorders = vec![
        RecorderProfile::default(),
        RecorderProfile {
            enabled: true,
            iq: "ignored.wav".into(),
            ..Default::default()
        },
    ];
    s.extra.rig_recorder = 3;
    assert!(s.validate().is_err());
    s.extra.rig_recorder = 2;
    let session = Session::start(
        s,
        RunOptions {
            seconds: Some(6.),
            realtime: true,
            ..Default::default()
        },
    );
    assert!(matches!(
        session.events.recv_timeout(Duration::from_secs(3))?,
        Event::Started(_)
    ));
    let mut socket = std::net::TcpStream::connect(addr)?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    for cmd in [b"AOS\n", b"LOS\n"] {
        socket.write_all(cmd)?;
        let mut reply = [0; 7];
        socket.read_exact(&mut reply)?;
        assert_eq!(&reply, b"RPRT 0\n");
        thread::sleep(Duration::from_millis(35));
    }
    session.commands.send(Control::Stop)?;
    let files = fs::read_dir(&dir)?.collect::<std::io::Result<Vec<_>>>()?;
    assert_eq!(files.len(), 1);
    assert!(
        files[0]
            .file_name()
            .to_string_lossy()
            .starts_with("rig-iq-")
    );
    assert!(hound::WavReader::open(files[0].path())?.duration() > 0);
    fs::remove_file(files[0].path())?;
    fs::remove_dir(dir)?;
    Ok(())
}

#[test]
fn live_fft_recorder_and_symbol_controls() -> Result<()> {
    use sdr_rs::{
        decoder::{Kind, LiveControl, Monitor},
        dsp::Window,
        engine::Control,
        options::RecorderProfile,
    };
    let base = std::env::temp_dir().join(format!("sdr-rs-live-{}", std::process::id()));
    fs::create_dir(&base)?;
    let wav = base.join("audio.wav");
    let symbols = base.join("meteor.s");
    let mut s = Settings {
        audio: false,
        ..Default::default()
    };
    s.extra.decoder = Kind::Meteor;
    s.extra.recorders.push(RecorderProfile::default());
    let job = RecorderProfile {
        audio: wav.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let session = Session::start(
        s,
        RunOptions {
            seconds: Some(5.),
            realtime: true,
            ..Default::default()
        },
    );
    let send = |cmd| session.commands.send(cmd).unwrap();
    send(Control::Spectrum(8192, Window::Blackman, 50));
    send(Control::Recorder(1, Some(job)));
    send(Control::Decoder(
        0,
        LiveControl::Meteor(Some(symbols.clone())),
    ));
    let next = || {
        session
            .display
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
    };
    let frame = (0..50)
        .map(|_| next())
        .find(|f| f.meters[1].seconds > 0.08)
        .unwrap();
    assert_eq!(frame.bins.len(), 8192);
    assert!(!frame.meters[0].recording && frame.meters[1].recording);
    assert!(frame.meters[1].peaks.iter().any(|v| *v > 0.));
    assert!(matches!(
        frame.monitors[0].state,
        Monitor::Meteor {
            active: true,
            bytes: 1..
        }
    ));
    send(Control::Spectrum(17, Window::Hann, 50));
    send(Control::Recorder(1, None));
    send(Control::Decoder(0, LiveControl::Meteor(None)));
    let stopped = (0..30)
        .map(|_| next())
        .find(|f| !f.meters[1].recording)
        .unwrap();
    assert_eq!(stopped.bins.len(), 8192);
    let Monitor::Meteor {
        active: false,
        bytes,
    } = stopped.monitors[0].state
    else {
        panic!("symbol recorder did not stop")
    };
    assert_eq!(fs::metadata(symbols)?.len(), bytes);
    assert!(hound::WavReader::open(wav)?.duration() > 0);
    assert!(
        session
            .events
            .try_iter()
            .any(|e| matches!(e,Event::Warning(message) if message.contains("Invalid FFT")))
    );
    drop(session);
    fs::remove_dir_all(base)?;
    Ok(())
}

#[test]
fn live_atv_lock_mode() -> Result<()> {
    use sdr_rs::{
        decoder::{Kind, LiveControl, Monitor},
        engine::Control,
    };
    let mut s = Settings {
        audio: false,
        ..Default::default()
    };
    s.tuning.vfos[0].offset = 0;
    s.extra.decoder = Kind::Atv;
    let session = Session::start(
        s,
        RunOptions {
            seconds: Some(5.),
            realtime: true,
            ..Default::default()
        },
    );
    for enabled in [true, false] {
        session
            .commands
            .send(Control::Decoder(0, LiveControl::Fast(enabled)))
            .unwrap();
        assert!((0..10).any(|_| {
            let f = session
                .display
                .recv_timeout(Duration::from_secs(3))
                .unwrap();
            matches!(f.monitors[0].state,Monitor::Atv{fast,..} if fast==enabled)
        }));
    }
    Ok(())
}

#[test]
fn any_tone_starts_and_rejects_unlisted_tones() -> Result<()> {
    let mut settings = Settings {
        audio: false,
        ..Default::default()
    };
    let v = &mut settings.tuning.vfos[0];
    v.mode = Mode::NFM;
    v.bandwidth = 12500;
    v.ctcss = Some(65534);
    assert!(settings.validate().is_err());
    settings.tuning.vfos[0].ctcss = Some(sdr_rs::filters::ANY_TONE);
    let report = run(
        settings,
        RunOptions {
            seconds: Some(0.05),
            ..Default::default()
        },
    )?;
    assert!(report.frames > 0);
    Ok(())
}

#[test]
fn toggle_rig_and_plugins_without_reopening_input() -> Result<()> {
    use sdr_rs::engine::Control;
    let server = TcpListener::bind("127.0.0.1:0")?;
    let local = TcpListener::bind("127.0.0.1:0")?;
    let addr = local.local_addr()?;
    let mut s = Settings {
        // A missing audio device would insert a warning among the rig events.
        audio: false,
        rigctl: addr.to_string(),
        ..Default::default()
    };
    s.extra.rig_vfo = 2;
    assert!(s.validate().is_err());
    s.extra.rig_vfo = 0;
    s.extra.rig_client = server.local_addr()?.to_string();
    s.extra.rig_server_manual = true;
    s.extra.rig_client_manual = true;
    s.tuning.vfos.push(Default::default());
    s.tuning.vfos[1].offset = 32100;
    let freq = s.tuning.center + 32100;
    let session = Session::start(
        s,
        RunOptions {
            realtime: true,
            ..Default::default()
        },
    );
    let next = || session.events.recv_timeout(Duration::from_secs(3));
    assert!(matches!(next()?, Event::Started(_)));
    assert!(matches!(next()?, Event::Rig(false, false)));
    drop(local);
    let send = |cmd| session.commands.send(cmd).unwrap();
    send(Control::RigVfo(2));
    send(Control::RigServer(true));
    assert!(matches!(next()?, Event::Rig(true, false)));
    let mut conn = std::net::TcpStream::connect(addr)?;
    conn.set_read_timeout(Some(Duration::from_secs(2)))?;
    conn.write_all(b"f\n")?;
    let mut buf = vec![0; freq.to_string().len() + 1];
    conn.read_exact(&mut buf)?;
    assert_eq!(buf, format!("{freq}\n").as_bytes());
    send(Control::RigClient(true));
    assert!(matches!(next()?, Event::Rig(true, true)));
    let (mut remote, _) = server.accept()?;
    remote.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut query = [0; 2];
    remote.read_exact(&mut query)?;
    assert_eq!(query, *b"f\n");
    remote.write_all(format!("{freq}\n").as_bytes())?;
    assert!(matches!(next()?, Event::Rig(true, true)));
    send(Control::RigServer(false));
    assert!(matches!(next()?, Event::Rig(false, true)));
    send(Control::RigClient(false));
    assert!(matches!(next()?, Event::Rig(false, false)));
    let apply = |dsp| {
        send(Control::Plugins {
            dsp,
            modules: vec![],
            return_mode: String::new(),
            view_port: None,
        })
    };
    if let Ok(path) = std::env::var("SDR_RS_TEST_RECEIVER") {
        apply(vec![path]);
        assert!(matches!(next()?,Event::Panels(p) if !p.is_empty()));
    }
    apply(vec!["invalid".into()]);
    assert!(matches!(next()?, Event::Warning(_)));
    assert!(matches!(next()?, Event::Panels(_)));
    apply(vec![]);
    assert!(matches!(next()?,Event::Panels(p) if p.is_empty()));
    send(Control::Stop);
    assert!(matches!(next()?,Event::Ended(Ok(r)) if r.samples>0));
    Ok(())
}

#[test]
fn live_module_add_replace_and_remove() -> Result<()> {
    use sdr_rs::{
        decoder::{Kind, Monitor},
        engine::Control,
        options::{DecoderProfile, RecorderProfile},
    };
    let path = std::env::temp_dir().join(format!("sdr-rs-dynamic-{}.wav", std::process::id()));
    let s = Session::start(
        Settings {
            audio: false,
            ..Default::default()
        },
        RunOptions {
            seconds: Some(7.),
            realtime: true,
            ..Default::default()
        },
    );
    let send = |cmd| s.commands.send(cmd).unwrap();
    send(Control::AddRecorder);
    send(Control::Recorder(
        1,
        Some(RecorderProfile {
            audio: path.to_string_lossy().into_owned(),
            ..Default::default()
        }),
    ));
    let mut d = DecoderProfile {
        decoder: Kind::Meteor,
        ..Default::default()
    };
    send(Control::SetDecoder(1, Box::new(d.clone())));
    let next = || s.display.recv_timeout(Duration::from_secs(3)).unwrap();
    let first = (0..50)
        .map(|_| next())
        .find(|f| f.meters.get(1).is_some_and(|m| m.seconds > 0.05))
        .unwrap();
    assert!(
        first
            .monitors
            .iter()
            .any(|m| m.id == 1 && matches!(m.state, Monitor::Meteor { .. }))
    );
    d.decoder_vfo = 99;
    send(Control::SetDecoder(1, Box::new(d)));
    loop {
        match s.events.recv_timeout(Duration::from_secs(2))? {
            Event::Warning(e) if e.contains("Missing decoder VFO") => break,
            Event::Ended(e) => anyhow::bail!("Ended early {e:?}"),
            _ => {}
        }
    }
    assert!(next().monitors.iter().any(|m| m.id == 1));
    send(Control::RemoveDecoder(1));
    send(Control::RemoveRecorder(1));
    let last = (0..40)
        .map(|_| next())
        .find(|f| f.meters.len() == 1 && f.monitors.is_empty())
        .unwrap();
    assert!(last.samples > first.samples);
    assert!(hound::WavReader::open(&path)?.duration() > 0);
    fs::remove_file(path)?;
    Ok(())
}

#[test]
fn remote_meteor_pass_uses_selected_decoder_and_releases_on_disconnect() -> Result<()> {
    use sdr_rs::{decoder::Kind, engine::Control, options::DecoderProfile};
    let dir = std::env::temp_dir().join(format!("sdr-rs-meteor-pass-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let addr = TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let mut s = Settings {
        audio: false,
        rigctl: addr.to_string(),
        ..Default::default()
    };
    s.extra.rig_record_dir = dir.to_string_lossy().into_owned();
    s.extra.rig_meteor = Some(1);
    assert!(s.validate().is_err());
    s.extra.decoders.push(DecoderProfile {
        decoder: Kind::Meteor,
        ..Default::default()
    });
    let session = Session::start(
        s,
        RunOptions {
            seconds: Some(8.),
            realtime: true,
            ..Default::default()
        },
    );
    assert!(matches!(
        session.events.recv_timeout(Duration::from_secs(3))?,
        Event::Started(_)
    ));
    for pass in 0..2 {
        let mut socket = std::net::TcpStream::connect(addr)?;
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        for cmd in ["AOS\n", "LOS\n"] {
            if pass == 0 && cmd == "LOS\n" {
                break;
            }
            socket.write_all(cmd.as_bytes())?;
            let mut reply = [0; 7];
            socket.read_exact(&mut reply)?;
            assert_eq!(&reply, b"RPRT 0\n");
            thread::sleep(Duration::from_millis(55));
        }
    }
    session.commands.send(Control::Stop)?;
    loop {
        if let Event::Ended(r) = session.events.recv_timeout(Duration::from_secs(3))? {
            r?;
            break;
        }
    }
    let files = fs::read_dir(&dir)?.collect::<std::io::Result<Vec<_>>>()?;
    assert_eq!(files.len(), 2);
    for f in files {
        assert_eq!(f.path().extension().unwrap(), "s");
        assert!(f.metadata()?.len() > 0);
        fs::remove_file(f.path())?;
    }
    fs::remove_dir(dir)?;
    Ok(())
}

#[cfg(feature = "gui")]
#[path = "io/regression.rs"]
mod regression;

#[test]
fn power_cycle_releases_and_reopens_live_input() -> Result<()> {
    use std::net::TcpStream;
    let radio = TcpListener::bind("127.0.0.1:0")?;
    radio.set_nonblocking(true)?;
    let local = TcpListener::bind("127.0.0.1:0")?;
    let addr = local.local_addr()?;
    let settings = Settings {
        audio: false,
        rigctl: addr.to_string(),
        source: SourceConfig {
            kind: Input::Tcp,
            address: radio.local_addr()?.to_string(),
            format: Format::Cu8,
            ..Default::default()
        },
        ..Default::default()
    };
    drop(local);
    let session = Session::start(settings, RunOptions::default());
    let timeout = Duration::from_secs(4);
    assert!(matches!(
        session.events.recv_timeout(timeout)?,
        Event::Started(_)
    ));
    let mut client = TcpStream::connect(addr)?;
    client.set_read_timeout(Some(timeout))?;
    let accept = || -> Result<TcpStream> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Ok((stream, _)) = radio.accept() {
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(timeout))?;
                return Ok(stream);
            }
            anyhow::ensure!(std::time::Instant::now() < deadline, "No input connection");
            thread::sleep(Duration::from_millis(5));
        }
    };
    let mut first = accept()?;
    client.write_all(b"\\set_powerstat 0\n")?;
    let _ = first.write_all(&[127; 20480]);
    let mut reply = [0; 7];
    client.read_exact(&mut reply)?;
    assert_eq!(&reply, b"RPRT 0\n");
    match first.read(&mut [0]) {
        Ok(0) => (),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
            ) => {}
        other => panic!("Input remained open: {other:?}"),
    }
    drop(client);
    let mut client = TcpStream::connect(addr)?;
    client.set_read_timeout(Some(timeout))?;
    client.write_all(b"\\get_powerstat\n")?;
    let mut state = [0; 2];
    client.read_exact(&mut state)?;
    assert_eq!(&state, b"0\n");
    assert!(radio.accept().is_err());
    client.write_all(b"\\start\n")?;
    let second = accept()?;
    client.read_exact(&mut reply)?;
    assert_eq!(&reply, b"RPRT 0\n");
    drop(second);
    Ok(())
}

#[test]
fn display_refresh_rates_and_capture_lengths() -> Result<()> {
    for fps in [0, 1, 60, 90, 120, 121, 144, 240, 241] {
        let s = Settings {
            audio: false,
            fft_fps: fps,
            ..Default::default()
        };
        assert_eq!(s.validate().is_ok(), (1..=240).contains(&fps));
        if matches!(fps, 60 | 120 | 240) {
            let report = run(
                s,
                RunOptions {
                    seconds: Some(0.25),
                    ..Default::default()
                },
            )?;
            assert_eq!((report.samples, report.frames), (256000, 12000));
        }
    }
    Ok(())
}

#[test]
fn spectrum_only_captures_iq_and_restores_the_last_radio() -> Result<()> {
    let mut s = Settings {
        audio: false,
        ..Default::default()
    };
    s.tuning.vfos[0].disabled = true;
    assert!(sdr_rs::engine::select_frequency(
        &mut s.tuning,
        0,
        99900000,
        1024000,
        true
    ));
    assert_eq!(s.tuning.center, 99900000);
    assert_eq!(s.tuning.vfos[0].dial_limits(8000), Some((0, 0)));
    assert!(!sdr_rs::engine::select_frequency(
        &mut s.tuning,
        0,
        100000000,
        8000,
        false
    ));
    assert_eq!(s.tuning.center, 99900000);
    let file = std::env::temp_dir().join(format!("spectrum-only-{}.wav", std::process::id()));
    let report = run(
        s.clone(),
        RunOptions {
            seconds: Some(0.125),
            record: Paths {
                audio: None,
                iq: Some(file.clone()),
            },
            ..Default::default()
        },
    )?;
    assert_eq!(report.levels, [-150.]);
    assert_eq!(
        hound::WavReader::open(&file)?.duration(),
        report.samples as u32
    );
    fs::remove_file(file)?;
    s.tuning.vfos[0].disabled = false;
    let report = run(
        s,
        RunOptions {
            seconds: Some(0.125),
            ..Default::default()
        },
    )?;
    assert!(report.levels[0] > -150.);
    Ok(())
}

// This opt-in check needs a graphical desktop, an SDR++ runtime and the
// matching panel adapter. It uses the demo source with audio disabled.
#[cfg(feature = "gui")]
mod live_companion {
    use sdr_rs::engine::{Control, Event, RunOptions, Session, Settings};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };

    #[test]
    fn companion_edit_keeps_original_view() -> anyhow::Result<()> {
        if std::env::var_os("SDR_RS_TEST_COMPANION").is_none() {
            return Ok(());
        }
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let mut config = Settings {
            audio: false,
            ..Default::default()
        };
        config.extra.view_port = Some(listener.local_addr()?.port());
        let first = "meteor_demodulator=East".to_string();
        let routing = std::env::var_os("SDR_RS_TEST_BRIDGE").is_some();
        let audio = "radio=Voice".to_string();
        config.extra.sdrpp_plugins = vec![first.clone()];
        let path = std::env::temp_dir().join(format!("sdr-rs-edit-{}.wav", std::process::id()));
        if routing {
            config.extra.sdrpp_plugins.push(audio.clone());
            config.tuning.vfos.push(sdr_rs::dsp::Vfo {
                offset: 30000,
                ..Default::default()
            });
        }
        let session = Session::start(
            config,
            RunOptions {
                realtime: true,
                seconds: Some(30.),
                record: super::Paths {
                    audio: routing.then(|| path.with_extension("audio.wav")),
                    iq: routing.then(|| path.clone()),
                },
                ..Default::default()
            },
        );
        let check = || -> anyhow::Result<()> {
            for event in session.events.try_iter() {
                match event {
                    Event::Ended(e) => anyhow::bail!("Early exit {:?}", e.err()),
                    Event::Warning(msg) if !msg.contains("queue full") => {
                        anyhow::bail!("Warning {msg}")
                    }
                    _ => {}
                }
            }
            Ok(())
        };
        let start = Instant::now();
        let mut conn = loop {
            check()?;
            if let Ok((s, _)) = listener.accept() {
                break s;
            }
            anyhow::ensure!(
                start.elapsed() < Duration::from_secs(15),
                "Panel never connected"
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        conn.set_nonblocking(false)?;
        conn.set_read_timeout(Some(Duration::from_secs(3)))?;
        let mut last = 0;
        let modes: &[&str] = if routing {
            &["", "audio=Voice", "audio2=Voice", "audio2=Voice", ""]
        } else {
            &["", "", ""]
        };
        for (batch, mode) in modes.iter().enumerate() {
            for _ in 0..8 {
                let mut req = [0i32; 8];
                req[0] = -1;
                req[1] = -1;
                conn.write_all(&req.map(i32::to_le_bytes).concat())?;
                let mut header = [0; 8];
                conn.read_exact(&mut header)?;
                let w = u32::from_le_bytes(header[..4].try_into()?) as usize;
                let h = u32::from_le_bytes(header[4..].try_into()?) as usize;
                assert!((1..=2048).contains(&w) && (1..=1536).contains(&h));
                conn.read_exact(&mut vec![0; w * h * 4])?;
                std::thread::sleep(Duration::from_millis(80));
                check()?;
            }
            let display = session.display.try_iter().last().unwrap();
            let samples = display.samples;
            let expected = if batch == 1 { 2 } else { 1 } + usize::from(routing);
            let mut count = display.companion_count;
            let deadline = Instant::now() + Duration::from_secs(5);
            while count != expected && Instant::now() < deadline {
                check()?;
                count = session
                    .display
                    .recv_timeout(Duration::from_secs(2))?
                    .companion_count;
            }
            assert_eq!(count, expected);
            assert!(samples > last);
            eprintln!("phase {batch} samples {samples}");
            last = samples;
            if routing {
                let deadline = Instant::now() + Duration::from_secs(4);
                loop {
                    check()?;
                    let d = session.display.recv_timeout(Duration::from_secs(2))?;
                    let status = &d.return_status;
                    if (mode.is_empty() && status.contains("one-way"))
                        || (!mode.is_empty()
                            && status.contains("active")
                            && status.ends_with(*mode))
                    {
                        break;
                    }
                    anyhow::ensure!(Instant::now() < deadline, "Missing {mode}, status {status}");
                }
            }
            if let Some(next) = modes.get(batch + 1) {
                let mut modules = vec![if batch >= 2 {
                    "atv_decoder=East".into()
                } else {
                    first.clone()
                }];
                if batch == 0 {
                    modules.push("meteor_demodulator=West".into());
                }
                if routing {
                    modules.push(audio.clone());
                }
                session
                    .commands
                    .send(Control::Plugins {
                        dsp: vec![],
                        modules,
                        view_port: None,
                        return_mode: next.to_string(),
                    })
                    .unwrap();
            }
        }
        if routing {
            session.commands.send(Control::Stop).unwrap();
            let report = loop {
                if let Event::Ended(result) = session.events.recv_timeout(Duration::from_secs(4))? {
                    break result?;
                }
            };
            let audio = path.with_extension("audio.wav");
            let played = hound::WavReader::open(&audio)?.duration() as u64;
            std::fs::remove_file(audio)?;
            assert_eq!(
                played, report.frames,
                "Route changes shortened the mixed WAV"
            );
            let frames = hound::WavReader::open(&path)?.duration() as u64;
            std::fs::remove_file(path)?;
            assert_eq!(
                frames, report.samples,
                "Audio changes interrupted I/Q capture"
            );
        }
        Ok(())
    }
}

#[test]
fn raw_lock_checks_the_selected_monitor_rate() {
    for (width, accepted) in [("96000", true), ("48000", false)] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_sdr-rs"))
            .args([
                "--seconds",
                "0.01",
                "--mode",
                "raw",
                "--raw-rate-lock",
                "--portaudio",
                "--portaudio-rate",
                "96000",
                "--bandwidth",
                width,
            ])
            .output()
            .unwrap();
        let message = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), accepted, "{message}");
        if !accepted {
            assert!(message.contains("monitor rate"), "{message}");
        }
    }
}

#[test]
fn recorder_and_decoder_collections_grow_past_the_plugin_limit() -> Result<()> {
    use sdr_rs::decoder::Kind;
    use sdr_rs::options::{DecoderProfile, MAX_INSTANCES, RecorderProfile};
    let mut s = Settings {
        audio: false,
        ..Default::default()
    };
    s.extra.recorders = vec![RecorderProfile::default(); MAX_INSTANCES];
    s.extra.decoder = Kind::Meteor;
    s.extra.decoders = vec![DecoderProfile::capture(&s.extra); MAX_INSTANCES];
    s.validate()?;
    s.extra.recorders.push(RecorderProfile::default());
    s.extra.decoders.push(DecoderProfile::capture(&s.extra));
    s.validate()?;
    let session = Session::start(
        s,
        RunOptions {
            seconds: Some(0.12),
            ..Default::default()
        },
    );
    let frame = session.display.recv_timeout(Duration::from_secs(10))?;
    assert_eq!(frame.meters.len(), MAX_INSTANCES + 2);
    assert_eq!(frame.monitors.len(), MAX_INSTANCES + 2);
    assert!(frame.monitor_rates.iter().all(Option::is_none));
    loop {
        if let Event::Ended(result) = session.events.recv_timeout(Duration::from_secs(10))? {
            assert!(result?.samples > 0);
            break;
        }
    }
    Ok(())
}

#[test]
fn live_history_is_opt_in_and_saves_while_tuned() -> Result<()> {
    use sdr_rs::{engine::Control, replay::Config};
    let folder = std::env::temp_dir().join(format!("sdr-history-{}", std::process::id()));
    fs::create_dir(&folder)?;
    let cfg = Settings {
        audio: false,
        ..Default::default()
    };
    let rate = cfg.source.rate;
    let session = Session::start(
        cfg,
        RunOptions {
            realtime: true,
            seconds: Some(5.),
            ..Default::default()
        },
    );
    let send = |msg| session.commands.send(msg).unwrap();
    let notice = || -> Result<Result<std::path::PathBuf, String>> {
        loop {
            match session.events.recv_timeout(Duration::from_secs(6))? {
                Event::ReplaySaved(result) => return Ok(result),
                Event::Ended(report) => anyhow::bail!("Ended early {report:?}"),
                _ => {}
            }
        }
    };
    let path = folder.join("audio.wav");
    send(Control::SaveReplay(false, path.clone()));
    assert!(notice()?.unwrap_err().contains("No replay"));
    assert!(!path.exists());
    send(Control::Replay(Config {
        seconds: 15,
        iq: true,
    }));
    for _ in 0..4 {
        session.display.recv_timeout(Duration::from_secs(2))?;
    }
    send(Control::SaveReplay(false, path.clone()));
    assert_eq!(notice()?, Ok(path.clone()));
    let wav = hound::WavReader::open(&path)?;
    assert_eq!(wav.spec().sample_rate, 48000);
    assert!(wav.duration() > 0);
    drop(wav);
    send(Control::SaveReplay(false, path.clone()));
    assert!(notice()?.unwrap_err().contains("failed"));
    let iq = folder.join("iq.wav");
    send(Control::SaveReplay(true, iq.clone()));
    // A stop immediately after the tap must still report the completed write.
    send(Control::Stop);
    assert_eq!(notice()?, Ok(iq.clone()));
    drop(session);
    let mut settings = Settings {
        audio: false,
        ..Default::default()
    };
    settings.source.kind = Input::Wav;
    settings.source.address = iq.to_string_lossy().into_owned();
    let w = hound::WavReader::open(&iq)?;
    assert_eq!(w.spec().sample_rate, rate);
    let n = w.duration();
    drop(w);
    assert!(n > 0);
    assert_eq!(run(settings, RunOptions::default())?.samples, u64::from(n));
    fs::remove_file(path)?;
    fs::remove_file(iq)?;
    fs::remove_dir(folder)?;
    Ok(())
}

/// Run with a 12-second or longer DAB/DAB+ Mode I multiplex WAV and the desktop helper.
#[test]
#[ignore = "requires SDR_RS_DAB_TEST and the sdr-rs-dab decoder"]
fn dab_service_audio() -> Result<()> {
    let path = std::env::temp_dir().join(format!("sdrrs-service-{}.wav", std::process::id()));
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_sdr-rs"));
    cmd.args([
        "--seconds",
        "12",
        "--source",
        "wav",
        "--decoder",
        "dab",
        "--dab-audio",
        "--address",
    ])
    .arg(std::env::var("SDR_RS_DAB_TEST")?)
    .arg("--audio-out")
    .arg(&path);
    if let Ok(label) = std::env::var("SDR_RS_DAB_LABEL") {
        cmd.arg("--dab-service").arg(label);
    }
    let result = cmd.output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut wav = hound::WavReader::open(&path)?;
    assert_eq!((wav.spec().channels, wav.spec().sample_rate), (2, 48000));
    assert_eq!(wav.duration(), 576000);
    let mut active = [0usize; 2];
    for (i, v) in wav.samples::<i16>().enumerate() {
        if v?.unsigned_abs() > 5 {
            active[i % 2] += 1;
        }
    }
    drop(wav);
    fs::remove_file(path)?;
    assert!(active.iter().all(|&n| n > 48000), "{active:?}");
    Ok(())
}

#[test]
fn pause_and_seek_keep_trigger_and_sigmf_recording_live() -> Result<()> {
    use sdr_rs::{
        archive,
        engine::{Control, Display},
        monitor::Gate,
        replay::Config,
    };
    let dir = std::env::temp_dir().join(format!("sdr-listening-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let meta = dir.join("samples.sigmf-meta");
    let cfg = Settings {
        audio: false,
        ..Default::default()
    };
    let center = cfg.tuning.center;
    let session = Session::start(
        cfg,
        RunOptions {
            realtime: true,
            seconds: Some(8.),
            ..Default::default()
        },
    );
    let send = |cmd| session.commands.send(cmd).unwrap();
    let until = |ready: fn(&Display) -> bool| -> Result<Display> {
        for _ in 0..32 {
            let display = session.display.recv_timeout(Duration::from_secs(4))?;
            if ready(&display) {
                return Ok(display);
            }
        }
        anyhow::bail!("Timed out waiting for monitor state")
    };
    send(Control::Replay(Config {
        iq: true,
        seconds: 15,
    }));
    send(Control::SigMf(Some(meta.clone())));
    send(Control::Trigger(Some(Gate {
        folder: dir.clone(),
        index: 0,
        threshold: -120.,
        pre: 2,
        tail: 1,
    })));
    send(Control::Shift(0, true));
    let paused = until(|d| {
        d.capturing && d.shift.0 >= 100 && d.shift.1 && d.shift.2 && d.trigger_file.is_some()
    })?;
    assert_eq!(paused.channel_hz.first(), Some(&Some(center)));
    send(Control::Shift(paused.shift.0, false));
    send(Control::Doppler(Some((0, -750))));
    let resumed = until(|d| d.capturing && !d.shift.1 && d.shift.2 && d.shift.0 > 0)?;
    assert!(resumed.samples > paused.samples);
    assert_eq!(resumed.trigger_file, paused.trigger_file);
    send(Control::TuneHistory(0, center + 25000, 100));
    let history = until(|d| d.history_hz.is_some())?;
    assert_eq!(history.history_hz, Some(center + 25000));
    assert_eq!(history.center, center);
    assert_eq!(history.channel_hz, paused.channel_hz);
    assert_eq!(history.trigger_file, paused.trigger_file);
    assert!(history.capturing && history.samples > resumed.samples);
    send(Control::Shift(0, false));
    let live = until(|d| d.history_hz.is_none() && d.shift == (0, false, true))?;
    assert!(live.capturing);
    send(Control::Shift(0, false));
    send(Control::Doppler(None));
    send(Control::SigMf(None));
    send(Control::Trigger(None));
    let disarmed = until(|d| !d.capturing && d.shift == (0, false, false))?;
    assert!(disarmed.trigger_file.is_none());
    assert!(
        !session
            .events
            .try_iter()
            .any(|msg| matches!(msg,Event::Warning(s) if s.starts_with("Recording "))),
        "Trigger status must not persist as a warning"
    );
    send(Control::Stop);
    loop {
        if let Event::Ended(result) = session.events.recv_timeout(Duration::from_secs(5))? {
            result?;
            break;
        }
    }
    drop(session);
    let wav = fs::read_dir(&dir)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "wav"))
        .expect("trigger recording");
    assert!(hound::WavReader::open(wav)?.duration() > 1000);
    let mut source = SourceConfig::default();
    assert_eq!(archive::load(&meta, &mut source)?, center);
    let mut data = [C::default(); 1024];
    assert_eq!(source.open()?.read(&mut data)?, data.len());
    assert!(data.iter().any(|s| s.norm() > 0.001));
    fs::remove_dir_all(dir)?;
    Ok(())
}
