use anyhow::{Result, ensure};
use clap::Parser;
use sdr_rs::{
    dsp::{Mode, Route, Vfo},
    engine::{Control, Event, RunOptions, Session, Settings, Tuning},
    protocol,
    scan::ScanRange,
    sink::{Encoding, Paths, RecordOptions},
    source::{Direct, Format, Input, SourceConfig},
};
use std::path::PathBuf;

/// Run without arguments for the native receiver. Supply options for headless operation.
#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Create a separate decoder VFO at this offset in Hz.
    #[arg(long, allow_negative_numbers = true, conflicts_with = "decoder_vfo")]
    decoder_offset: Option<i32>,
    /// Create a separate I/Q export VFO at this offset in Hz.
    #[arg(long, allow_negative_numbers = true, conflicts_with = "iq_vfo")]
    iq_offset: Option<i32>,
    #[command(flatten)]
    extra: sdr_rs::options::Options,
    /// High-pass and low-pass audio cutoffs in Hz. Zero bypasses the filter.
    #[arg(long, default_value_t = 0)]
    high_pass: u32,
    #[arg(long, default_value_t = 0)]
    low_pass: u32,
    #[arg(long)]
    complete_rds: bool,
    /// Read an SDR++ profile folder without executing modules or starting network listeners.
    #[arg(long, conflicts_with = "config")]
    import_sdrpp: Option<PathBuf>,
    #[arg(long, value_enum, default_value = "demo")]
    source: Input,
    /// File path, host:port, UDP bind address, stereo input name or SoapySDR device arguments.
    #[arg(long, default_value = "")]
    address: String,
    #[command(flatten)]
    hardware: sdr_rs::source::Hardware,
    /// I/Q samples per second. WAV and SDR++ supply their own rate.
    #[arg(long, default_value_t = 1024000)]
    rate: u32,
    /// Receiver center in Hz. Defaults to a recording's filename or 100 MHz.
    #[arg(long)]
    center: Option<u64>,
    #[arg(long, default_value = "cu8")]
    format: Format,
    /// Receiver device index.
    #[arg(long, default_value_t = 0)]
    device: usize,
    /// List RTL devices or use --source native --address DRIVER for USB serials or Hermes addresses.
    #[arg(long)]
    list_devices: bool,
    /// Manual tuner gain in dB. Omit for automatic.
    #[arg(long, allow_negative_numbers = true)]
    gain: Option<f32>,
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    ppm: i32,
    /// Enable digital AGC independently of the RF tuner.
    #[arg(long)]
    digital_agc: bool,
    /// Adapt the live RTL-SDR playback reserve after stable reception.
    #[arg(long)]
    adaptive_buffer: bool,
    #[arg(long)]
    offset_tuning: bool,
    /// Direct ADC input for compatible hardware.
    #[arg(long, default_value = "off")]
    direct: Direct,
    /// Supply DC at a supported local receiver's antenna port for compatible equipment.
    #[arg(long)]
    bias_tee: bool,
    #[arg(long)]
    repeat: bool,
    /// Request Zstandard compression from an SDR++ server.
    #[arg(long)]
    compression: bool,
    #[arg(long, default_value = "i16")]
    remote_format: protocol::Pcm,
    #[arg(long, default_value = "nfm")]
    mode: Mode,
    /// Channel frequency relative to center, in Hz.
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    offset: i32,
    #[arg(long)]
    bandwidth: Option<u32>,
    /// Set FM deviation to half the selected bandwidth.
    #[arg(long)]
    fm_follow_bandwidth: bool,
    /// Match RAW bandwidth to the I/Q monitor rate up to 192 kHz.
    #[arg(long)]
    raw_rate_lock: bool,
    #[arg(long,default_value_t=-120.,allow_negative_numbers=true)]
    squelch: f32,
    /// Derive a gate from the measured noise floor instead of manual squelch.
    #[arg(long)]
    auto_squelch: bool,
    /// Adapt the range scanner to noise and move past persistent carriers.
    #[arg(long)]
    adaptive_scan: bool,
    /// Impulse blanker threshold above mean power (0 disables).
    #[arg(long, default_value_t = 0)]
    blanker_db: u8,
    /// FM IF noise reduction strength, 0 to 100.
    #[arg(long, default_value_t = 0)]
    fm_nr: u8,
    /// NFM tone squelch in Hz, any to accept any detected tone, or 0 to monitor.
    #[arg(long, value_parser=parse_tone)]
    ctcss: Option<u16>,
    /// NFM DCS squelch, e.g. 023N or 023I for inverted, or monitor to identify codes.
    #[arg(long, value_parser= sdr_rs::dcs::parse, conflicts_with="ctcss")]
    dcs: Option<i16>,
    /// Scan START_HZ STOP_HZ STEP_HZ on the first VFO.
    #[arg(long, num_args = 3)]
    scan: Option<Vec<u64>>,
    #[arg(long, default_value_t = 450)]
    dwell_ms: u32,
    #[arg(long, default_value_t = 1000)]
    linger_ms: u32,
    #[arg(long,default_value_t=-45.,allow_negative_numbers=true)]
    hold_db: f32,
    /// Start at the highest grid point and scan downward.
    #[arg(long)]
    reverse: bool,
    /// Search the current FFT before stepping over vacant channels.
    #[arg(long)]
    fft_search: bool,
    #[arg(long, default_value_t = 80)]
    passband_pct: u8,
    #[arg(long, default_value = "hann")]
    window: sdr_rs::dsp::Window,
    #[arg(long, default_value_t = 4096)]
    fft: usize,
    /// Target FFT refresh rate, 1 to 120.
    #[arg(long, default_value_t = 33)]
    fft_fps: u32,
    #[arg(long)]
    no_rds: bool,
    /// Use the AM carrier for automatic gain.
    #[arg(long)]
    carrier_agc: bool,
    /// Enable automatic audio leveling for broadcast FM.
    #[arg(long, conflicts_with = "no_audio_agc")]
    wfm_agc: bool,
    /// Disable automatic audio leveling.
    #[arg(long)]
    no_audio_agc: bool,
    /// AM audio leveling instead of carrier tracking.
    #[arg(long, conflicts_with = "carrier_agc")]
    am_audio_agc: bool,
    /// Track the carrier for synchronous AM, falling back on the envelope.
    #[arg(long)]
    sync_am: bool,
    /// Suppress sustained whistles on voice channels.
    #[arg(long)]
    auto_notch: bool,
    /// Correct small carrier offsets before channel filtering.
    #[arg(long)]
    afc: bool,
    /// Audio noise reduction. Use auto, off or a percentage from 0 to 100.
    #[arg(long, default_value="auto", value_parser=parse_reduction)]
    audio_nr: Reduction,
    #[arg(long, default_value = "north-america")]
    region: sdr_rs::rds::Region,
    #[arg(long,default_value_t=25./48.)]
    attack_ms: f32,
    #[arg(long,default_value_t=10000./48.)]
    decay_ms: f32,
    #[arg(long, default_value = "custom")]
    nr_preset: sdr_rs::filters::NrPreset,
    /// Additional channel as MODE:OFFSET_HZ, repeatable.
    #[arg(long)]
    vfo: Vec<String>,
    #[arg(long)]
    swap: bool,
    #[arg(long)]
    dc_block: bool,
    /// Play through the default audio output.
    #[arg(long)]
    listen: bool,
    #[arg(long, default_value = "stereo")]
    route: Route,
    /// Named speaker output for the first VFO. Empty uses the default.
    #[arg(long, default_value = "")]
    output: String,
    /// Pace file or demo playback in real time.
    #[arg(long)]
    realtime: bool,
    /// JSON schedule. Recordings are written beside this file.
    #[arg(long)]
    schedule: Option<PathBuf>,
    /// Stop after this many seconds of I/Q. Default runs to EOF or Ctrl-C.
    #[arg(long)]
    seconds: Option<f64>,
    /// Save demodulated audio WAV.
    #[arg(long)]
    audio_out: Option<PathBuf>,
    /// Expand template date/time fields in UTC.
    #[arg(long)]
    utc: bool,
    /// Audio recording gain, -60 through +24 dB. Does not affect speakers.
    #[arg(long, default_value_t = 0., allow_negative_numbers = true)]
    record_gain_db: f32,
    #[arg(long, default_value = "pcm16")]
    audio_format: Encoding,
    /// WAV output sample rate. The audio mixer runs at 48 kHz.
    #[arg(long, default_value_t = 48000)]
    record_rate: u32,
    /// Split audio and I/Q WAVs at this payload size in MiB. Zero disables splitting.
    #[arg(long, default_value_t = 0)]
    split_mib: u32,
    #[arg(long, default_value = "float32")]
    iq_format: Encoding,
    /// Record a single VFO (numbered from 1). Default captures the full mix.
    #[arg(long)]
    record_vfo: Option<std::num::NonZeroUsize>,
    #[arg(long)]
    mono: bool,
    #[arg(long)]
    skip_silence: bool,
    #[arg(long,default_value_t=-60.,allow_negative_numbers=true)]
    threshold_db: f32,
    #[arg(long, default_value_t = 250)]
    hang_ms: u32,
    /// Save stereo I/Q WAV.
    #[arg(long)]
    iq_out: Option<PathBuf>,
    /// UDP destination for 48 kHz stereo signed 16-bit audio.
    #[arg(long, default_value = "")]
    udp_audio: String,
    /// UDP destination for complex float32 I/Q.
    #[arg(long, default_value = "")]
    udp_iq: String,
    /// Raw TCP audio output host:port (listen by default).
    #[arg(long, default_value = "")]
    tcp_audio: String,
    /// Raw TCP baseband output host:port (listen by default).
    #[arg(long, default_value = "")]
    tcp_iq: String,
    /// Connect both TCP outputs instead of listening.
    #[arg(long)]
    tcp_connect: bool,
    #[arg(long)]
    tcp_mono: bool,
    #[arg(long, default_value = "i16")]
    tcp_audio_format: sdr_rs::stream::Sample,
    #[arg(long, default_value = "f32")]
    tcp_iq_format: sdr_rs::stream::Sample,
    /// Bind the rigctld subset to this address, e.g. 127.0.0.1:4532.
    #[arg(long, default_value = "")]
    rigctl: String,
    /// Run a single-client SDR++ source server on this bind address.
    #[arg(long)]
    server: Option<String>,
    /// Additional server input preset (JSON SourceConfig). Repeat for multiple choices.
    #[arg(long)]
    server_source: Vec<PathBuf>,
    /// Load a saved receiver session from a JSON file.
    #[arg(long)]
    config: Option<PathBuf>,
}
#[derive(Clone, Copy)]
enum Reduction {
    Auto,
    Manual(u8),
}

fn parse_reduction(value: &str) -> Result<Reduction, String> {
    if value.eq_ignore_ascii_case("auto") {
        return Ok(Reduction::Auto);
    }
    if value.eq_ignore_ascii_case("off") {
        return Ok(Reduction::Manual(0));
    }
    match value.parse::<u8>() {
        Ok(n @ 0..=100) => Ok(Reduction::Manual(n)),
        _ => Err("Use auto, off or a percentage from 0 to 100".into()),
    }
}

fn parse_tone(s: &str) -> Result<u16, String> {
    if s.eq_ignore_ascii_case("any") {
        return Ok(sdr_rs::filters::ANY_TONE);
    }
    let hz: f64 = s.parse().map_err(|_| "Expected a frequency in Hz")?;
    let t = (hz * 10.).round() as u16;
    if hz.is_finite()
        && (hz - t as f64 / 10.).abs() < 1e-6
        && (t == 0 || sdr_rs::filters::TONES.contains(&t))
    {
        Ok(t)
    } else {
        Err("Expected a standard CTCSS tone or 0".into())
    }
}
fn main() -> Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--sdr-rs-core-host")
    {
        return sdr_rs::plugins::run_core();
    }
    #[cfg(all(feature = "gui", not(target_os = "android")))]
    if std::env::args_os().len() == 1 {
        return sdr_rs::gui::desktop();
    }
    let mut a = Args::parse();
    if matches!(a.source, Input::Raw | Input::Wav)
        && (a.address.ends_with(".sigmf-meta") || a.address.ends_with(".sigmf-data"))
    {
        let mut cfg = SourceConfig::default();
        let hz = sdr_rs::archive::load(std::path::Path::new(&a.address), &mut cfg)?;
        a.source = cfg.kind;
        a.format = cfg.format;
        a.rate = cfg.rate;
        a.address = cfg.address;
        a.center.get_or_insert(hz);
    }
    if a.list_devices {
        let devices = if a.source == Input::Native {
            sdr_rs::source::enumerate(&a.address)?
        } else if a.source == Input::Soundcard {
            #[cfg(feature = "audio")]
            {
                sdr_rs::audio::input_names()?
                    .into_iter()
                    .map(|name| {
                        format!(
                            "{}  {:?} Hz",
                            name,
                            sdr_rs::audio::input_rates(&name).unwrap_or_default()
                        )
                    })
                    .collect()
            }
            #[cfg(not(feature = "audio"))]
            anyhow::bail!("Rebuild with --features audio");
        } else if a.source == Input::Soapy {
            #[cfg(any(feature = "soapy", not(any(target_os = "android", target_os = "ios"))))]
            {
                sdr_rs::source::soapy::discover()?
            }
            #[cfg(not(any(
                feature = "soapy",
                not(any(target_os = "android", target_os = "ios"))
            )))]
            anyhow::bail!("Rebuild with --features soapy");
        } else {
            sdr_rs::source::devices()?
        };
        if devices.is_empty() {
            println!("No receivers found");
        }
        for name in devices {
            println!("{name}");
        }
        return Ok(());
    }
    if let Some(duration) = a.seconds {
        ensure!(
            duration.is_finite() && duration > 0.,
            "Duration must be positive"
        );
    }
    let center = a
        .center
        .or_else(|| match a.source {
            Input::Wav | Input::Raw => sdr_rs::source::recording_center(&a.address),
            _ => None,
        })
        .unwrap_or(100000000);
    let source = SourceConfig {
        wav_start_ms: 0,
        kind: a.source,
        address: a.address,
        hardware: a.hardware,
        rate: a.rate,
        center,
        device: a.device,
        gain: a.gain,
        ppm: a.ppm,
        digital_agc: a.digital_agc,
        adaptive_buffer: a.adaptive_buffer,
        direct: a.direct,
        offset_tuning: a.offset_tuning,
        bias_tee: false,
        format: a.format,
        repeat: a.repeat,
        compression: a.compression,
        remote_format: a.remote_format,
        remote_setup: false,
    };
    let bandwidth = if a.raw_rate_lock && a.mode == Mode::RAW {
        let monitor_hz = if a.extra.portaudio {
            a.extra.portaudio_rate
        } else {
            sdr_rs::dsp::AUDIO_RATE
        };
        ensure!(
            (8000..=Mode::RAW.max_bandwidth()).contains(&monitor_hz)
                && a.bandwidth.is_none_or(|b| b == monitor_hz),
            "Locked RAW bandwidth must match the monitor rate ({monitor_hz} Hz, up to 192 kHz)"
        );
        monitor_hz
    } else {
        a.bandwidth.unwrap_or_else(|| a.mode.bandwidth())
    };
    ensure!(
        (a.mode.min_bandwidth()..=a.mode.max_bandwidth()).contains(&bandwidth),
        "Bandwidth must be {} to {} Hz",
        a.mode.min_bandwidth(),
        a.mode.max_bandwidth()
    );
    let mut vfos = vec![Vfo {
        high_pass: a.high_pass,
        low_pass: a.low_pass,
        incremental_rds: !a.complete_rds,
        fm_follow_bandwidth: a.fm_follow_bandwidth,
        raw_rate_lock: a.raw_rate_lock,
        mode: a.mode,
        offset: a.offset,
        bandwidth,
        auto_squelch: a.auto_squelch,
        squelch: a.squelch,
        ctcss: a.ctcss,
        dcs: a.dcs,
        blanker_db: a.blanker_db,
        fm_nr: if a.fm_nr == 0 {
            a.nr_preset.strength()
        } else {
            a.fm_nr
        },
        nr_preset: a.nr_preset,
        attack_ms: a.attack_ms,
        decay_ms: a.decay_ms,
        rds_region: a.region,
        decode_rds: !a.no_rds,
        carrier_agc: a.carrier_agc || !a.am_audio_agc,
        agc: !a.no_audio_agc && (a.mode != Mode::WFM || a.wfm_agc),
        sync_am: a.sync_am,
        auto_notch: a.auto_notch,
        afc: a.afc,
        auto_nr: matches!(a.audio_nr, Reduction::Auto),
        adaptive: match a.audio_nr {
            Reduction::Auto => 0,
            Reduction::Manual(n) => n,
        },
        route: a.route,
        output: a.output,
        ..Default::default()
    }];
    for spec in &a.vfo {
        let (name, offset) = spec
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("Use --vfo MODE:OFFSET_HZ"))?;
        let mode = <Mode as clap::ValueEnum>::from_str(name, true).map_err(anyhow::Error::msg)?;
        vfos.push(Vfo {
            mode,
            bandwidth: mode.bandwidth(),
            offset: offset.parse()?,
            auto_nr: vfos[0].auto_nr,
            adaptive: vfos[0].adaptive,
            ..Vfo::for_mode(mode)
        });
    }
    let tuning = Tuning {
        center,
        vfos,
        swap: a.swap,
        dc_block: a.dc_block,
    };
    let plugin_source = a.extra.plugin_source.clone();
    let plugin_paths = a.extra.plugins.clone();
    let companion_paths = a.extra.sdrpp_plugins.clone();
    let mut settings = Settings {
        extra: a.extra,
        source,
        tuning,
        audio: a.listen,
        fft: a.fft,
        fft_fps: a.fft_fps,
        window: a.window,
        recording: RecordOptions {
            muted: false,
            gain_db: a.record_gain_db,
            audio: a.audio_format,
            audio_rate: a.record_rate,
            split_mib: a.split_mib,
            iq: a.iq_format,
            mono: a.mono,
            vfo: a.record_vfo.map(|i| i.get() - 1),
            skip_silence: a.skip_silence,
            threshold_db: a.threshold_db,
            hang_ms: a.hang_ms,
        },
        udp_audio: a.udp_audio,
        udp_iq: a.udp_iq,
        tcp_audio: sdr_rs::stream::Config {
            address: a.tcp_audio,
            connect: a.tcp_connect,
            mono: a.tcp_mono,
            sample: a.tcp_audio_format,
        },
        tcp_iq: sdr_rs::stream::Config {
            address: a.tcp_iq,
            connect: a.tcp_connect,
            mono: false,
            sample: a.tcp_iq_format,
        },
        rigctl: a.rigctl,
    };
    if let Some(path) = a.config {
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        settings = serde_json::from_value(saved.get("settings").cloned().unwrap_or(saved))?;
        settings.audio = a.listen;
        settings.source.center = settings.tuning.center;
    }
    #[cfg(feature = "gui")]
    if let Some(path) = a.import_sdrpp {
        settings = sdr_rs::gui::import_profile(&path)?;
        settings.audio = a.listen;
    }
    #[cfg(not(feature = "gui"))]
    ensure!(
        a.import_sdrpp.is_none(),
        "SDR++ import requires the GUI feature"
    );
    settings.extra.plugin_source = plugin_source;
    settings.extra.plugins = plugin_paths;
    settings.extra.sdrpp_plugins = companion_paths;
    settings.source.bias_tee = a.bias_tee;
    if let Some(offset) = a.decoder_offset {
        ensure!(
            settings.extra.decoder != sdr_rs::decoder::Kind::Off,
            "Select a decoder"
        );
        settings.extra.decoder_vfo = settings.tuning.auxiliary(offset);
    }
    if let Some(offset) = a.iq_offset {
        settings.extra.iq_vfo = Some(settings.tuning.auxiliary(offset));
    }
    if let Some(bind) = a.server {
        let mut choices = vec![settings.source];
        for file in a.server_source {
            choices.push(serde_json::from_slice(&std::fs::read(file)?)?);
        }
        return protocol::serve_list(&bind, &choices);
    }
    let now = std::time::SystemTime::now();
    let path = |file: Option<PathBuf>, audio: bool| -> Result<Option<PathBuf>> {
        file.map(|p| {
            if let Some(name) = p.file_name().and_then(|n| n.to_str())
                && name.contains(['{', '}'])
            {
                return Ok(p.with_file_name(sdr_rs::sink::recording_name(
                    name, a.utc, audio, &settings, now,
                )?));
            }
            Ok(p)
        })
        .transpose()
    };
    let opts = RunOptions {
        seconds: a.seconds,
        scan: a.scan.map(|r| ScanRange {
            start: r[0],
            stop: r[1],
            step: r[2],
            dwell_ms: a.dwell_ms,
            linger_ms: a.linger_ms,
            adaptive: a.adaptive_scan,
            threshold: a.hold_db,
            reverse: a.reverse,
            fft_search: a.fft_search,
            passband_pct: a.passband_pct,
        }),
        record: Paths {
            audio: path(a.audio_out, true)?,
            iq: path(a.iq_out, false)?,
        },
        realtime: a.realtime || a.schedule.is_some() || settings.extra.dab_audio,
        #[cfg(all(target_os = "android", feature = "rtl"))]
        usb: None,
        #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
        background: None,
    };
    let regions: Vec<_> = settings.tuning.vfos.iter().map(|v| v.rds_region).collect();
    let schedule = a
        .schedule
        .map(|file| -> Result<_> {
            let jobs: Vec<sdr_rs::schedule::Job> = serde_json::from_slice(&std::fs::read(&file)?)?;
            for j in &jobs {
                j.validate()?;
            }
            let dir = file.canonicalize()?.parent().unwrap().to_owned();
            Ok(Control::Schedule(jobs, dir))
        })
        .transpose()?;
    let session = Session::start(settings, opts);
    if let Some(cmd) = schedule {
        session
            .commands
            .send(cmd)
            .map_err(|_| anyhow::anyhow!("Receiver stopped"))?;
    }
    let commands = session.commands.clone();
    ctrlc::set_handler(move || {
        let _ = commands.send(Control::Stop);
    })?;
    let mut last_code = String::new();
    loop {
        let event = if a.dcs == Some(sdr_rs::dcs::MONITOR) {
            for frame in session.display.try_iter() {
                if let Some((_, code)) = frame.assistance.first()
                    && code.starts_with("DCS ")
                    && *code != last_code
                {
                    eprintln!("{code}");
                    last_code.clone_from(code);
                }
            }
            match session
                .events
                .recv_timeout(std::time::Duration::from_millis(50))
            {
                Ok(event) => event,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(e) => return Err(e.into()),
            }
        } else {
            session.events.recv()?
        };
        match event {
            #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
            Event::BackgroundAudio(_) => {}
            Event::Spy((rates, max)) => eprintln!("SpyServer rates {rates:?}, max gain {max}"),
            Event::RigPower(_) | Event::Rig(_, _) | Event::Recording(_) => {}
            Event::Panels(_) => {}
            Event::SpeakerRate(_, _) => {}
            Event::Primary(_) | Event::Stream(_, _) => {}
            Event::HardwareRestored(_) | Event::RspModel(_) => {}
            Event::Started(rate) => eprintln!("Receiving {rate} samples/s"),
            Event::ReplaySaved(Ok(path)) => eprintln!("Saved {}", path.display()),
            Event::ReplaySaved(Err(msg)) | Event::Warning(msg) => eprintln!("{msg}"),
            Event::Decoded(update) => {
                if !update.message.is_empty() {
                    eprintln!("{}", update.message)
                }
            }
            Event::Menu(_) => {}
            Event::Occupancy(_) => {}
            Event::ScanStopped => eprintln!("Scan stopped"),
            Event::Remote(t) => eprintln!(
                "Tuned to {} Hz",
                t.center.saturating_add_signed(t.vfos[0].offset as i64)
            ),
            Event::Ended(result) => {
                let report = result?;
                println!(
                    "{} I/Q samples, {} stereo frames, channel levels (dBFS) {:?}",
                    report.samples, report.frames, report.levels
                );
                for (i, tone) in report.tones.iter().enumerate() {
                    if let Some(t) = tone {
                        println!("VFO {} CTCSS {:.1} Hz", i + 1, *t as f32 / 10.);
                    }
                }
                for (i, name) in report.stations.iter().enumerate() {
                    if let Some(station) = name {
                        println!("VFO {} RDS {station}", i + 1);
                        if let Some(Some(info)) = report.details.get(i) {
                            println!("{}", info.summary(regions[i]));
                        }
                    }
                }
                return Ok(());
            }
        }
    }
}

#[test]
fn audio_reduction_accepts_auto_off_and_legacy_percentages() {
    assert!(matches!(
        Args::try_parse_from(["sdr-rs"]).unwrap().audio_nr,
        Reduction::Auto
    ));
    let parse =
        |value| Args::try_parse_from(["sdr-rs", "--audio-nr", value]).map(|args| args.audio_nr);
    assert!(matches!(parse("Auto"), Ok(Reduction::Auto)));
    assert!(matches!(parse("off"), Ok(Reduction::Manual(0))));
    assert!(matches!(parse("0"), Ok(Reduction::Manual(0))));
    assert!(matches!(parse("65"), Ok(Reduction::Manual(65))));
    assert!(matches!(parse("100"), Ok(Reduction::Manual(100))));
    assert!(parse("101").is_err());
    assert!(parse("-1").is_err());
}
