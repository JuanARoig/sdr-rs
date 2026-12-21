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
            (1, 101000000),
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
