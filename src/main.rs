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
    #[arg(long, value_enum, default_value = "demo")]
    source: Input,
    /// File path, host:port, UDP bind address, or SoapySDR device arguments.
    #[arg(long, default_value = "")]
    address: String,
    /// I/Q samples per second. WAV and SDR++ supply their own rate.
    #[arg(long, default_value_t = 1024000)]
    rate: u32,
    /// Receiver center in Hz.
    #[arg(long, default_value_t = 100000000)]
    center: u64,
    #[arg(long, default_value = "cu8")]
    format: Format,
    /// RTL-SDR device index.
    #[arg(long, default_value_t = 0)]
    device: usize,
    /// Manual tuner gain in dB. Omit for automatic.
    #[arg(long, allow_negative_numbers = true)]
    gain: Option<f32>,
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    ppm: i32,
    /// Enable digital AGC independently of the RF tuner.
    #[arg(long)]
    digital_agc: bool,
    #[arg(long)]
    offset_tuning: bool,
    /// Direct ADC input for compatible hardware.
    #[arg(long, default_value = "off")]
    direct: Direct,
    /// Supply DC at the local RTL-SDR antenna port for compatible equipment.
    #[arg(long)]
    bias_tee: bool,
    #[arg(long)]
    repeat: bool,
    #[arg(long, default_value = "nfm")]
    mode: Mode,
    /// Channel frequency relative to center, in Hz.
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    offset: i32,
    #[arg(long)]
    bandwidth: Option<u32>,
    #[arg(long,default_value_t=-120.,allow_negative_numbers=true)]
    squelch: f32,
    /// Impulse blanker threshold above mean power (0 disables).
    #[arg(long, default_value_t = 0)]
    blanker_db: u8,
    /// FM IF noise reduction strength, 0 to 100.
    #[arg(long, default_value_t = 0)]
    fm_nr: u8,
    /// NFM tone squelch in Hz, or 0 to monitor all tones.
    #[arg(long, value_parser=parse_tone)]
    ctcss: Option<u16>,
    /// Scan START_HZ STOP_HZ STEP_HZ on the first VFO.
    #[arg(long, num_args = 3)]
    scan: Option<Vec<u64>>,
    #[arg(long, default_value_t = 450)]
    dwell_ms: u32,
    #[arg(long, default_value_t = 1000)]
    linger_ms: u32,
    #[arg(long,default_value_t=-45.,allow_negative_numbers=true)]
    hold_db: f32,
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
    /// Stop after this many seconds of I/Q. Default runs to EOF or Ctrl-C.
    #[arg(long)]
    seconds: Option<f64>,
    /// Save demodulated audio WAV.
    #[arg(long)]
    audio_out: Option<PathBuf>,
    #[arg(long, default_value = "pcm16")]
    audio_format: Encoding,
    #[arg(long, default_value = "float32")]
    iq_format: Encoding,
    /// Record a single VFO (1 to 8). Default captures the full mix.
    #[arg(long,value_parser=clap::value_parser!(u8).range(1..=8))]
    record_vfo: Option<u8>,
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
    /// Bind the rigctld subset to this address, e.g. 127.0.0.1:4532.
    #[arg(long, default_value = "")]
    rigctl: String,
    /// Run a single-client SDR++ source server on this bind address.
    #[arg(long)]
    server: Option<String>,
    /// Load a saved receiver session from a JSON file.
    #[arg(long)]
    config: Option<PathBuf>,
}
fn parse_tone(s: &str) -> Result<u16, String> {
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
    #[cfg(all(feature = "gui", not(target_os = "android")))]
    if std::env::args_os().len() == 1 {
        return sdr_rs::gui::desktop();
    }
    let a = Args::parse();
    if let Some(duration) = a.seconds {
        ensure!(
            duration.is_finite() && duration > 0.,
            "Duration must be positive"
        );
    }
    let source = SourceConfig {
        kind: a.source,
        address: a.address,
        rate: a.rate,
        center: a.center,
        device: a.device,
        gain: a.gain,
        ppm: a.ppm,
        digital_agc: a.digital_agc,
        direct: a.direct,
        offset_tuning: a.offset_tuning,
        bias_tee: false,
        format: a.format,
        repeat: a.repeat,
    };
    let bandwidth = a.bandwidth.unwrap_or_else(|| a.mode.bandwidth());
    ensure!(
        (100..=350000).contains(&bandwidth),
        "Bandwidth must be 100 to 350000 Hz"
    );
    let mut vfos = vec![Vfo {
        mode: a.mode,
        offset: a.offset,
        bandwidth,
        squelch: a.squelch,
        ctcss: a.ctcss,
        blanker_db: a.blanker_db,
        fm_nr: a.fm_nr,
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
            ..Default::default()
        });
    }
    let tuning = Tuning {
        center: a.center,
        vfos,
        swap: a.swap,
        dc_block: a.dc_block,
    };
    let mut settings = Settings {
        source,
        tuning,
        audio: a.listen,
        recording: RecordOptions {
            audio: a.audio_format,
            iq: a.iq_format,
            mono: a.mono,
            vfo: a.record_vfo.map(|i| usize::from(i - 1)),
            skip_silence: a.skip_silence,
            threshold_db: a.threshold_db,
            hang_ms: a.hang_ms,
        },
        udp_audio: a.udp_audio,
        udp_iq: a.udp_iq,
        rigctl: a.rigctl,
        ..Default::default()
    };
    if let Some(path) = a.config {
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        settings = serde_json::from_value(saved.get("settings").cloned().unwrap_or(saved))?;
        settings.audio = a.listen;
        settings.source.center = settings.tuning.center;
    }
    settings.source.bias_tee = a.bias_tee;
    if let Some(bind) = a.server {
        return protocol::serve(&bind, &settings.source);
    }
    let opts = RunOptions {
        seconds: a.seconds,
        scan: a.scan.map(|r| ScanRange {
            start: r[0],
            stop: r[1],
            step: r[2],
            dwell_ms: a.dwell_ms,
            linger_ms: a.linger_ms,
            threshold: a.hold_db,
        }),
        record: Paths {
            audio: a.audio_out,
            iq: a.iq_out,
        },
        realtime: a.realtime,
        #[cfg(all(target_os = "android", feature = "rtl"))]
        usb: None,
    };
    let session = Session::start(settings, opts);
    let commands = session.commands.clone();
    ctrlc::set_handler(move || {
        let _ = commands.send(Control::Stop);
    })?;
    loop {
        match session.events.recv()? {
            Event::Started(rate) => eprintln!("Receiving {rate} samples/s"),
            Event::Warning(msg) => eprintln!("{msg}"),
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
                    }
                }
                return Ok(());
            }
        }
    }
}
