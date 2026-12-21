use anyhow::{Result, ensure};
use clap::Parser;
use sdr_rs::{
    dsp::{Mode, Vfo},
    engine::{Control, Event, RunOptions, Session, Settings, Tuning},
    protocol,
    sink::Paths,
    source::{Format, Input, SourceConfig},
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
    /// Pace file or demo playback in real time.
    #[arg(long)]
    realtime: bool,
    /// Stop after this many seconds of I/Q. Default runs to EOF or Ctrl-C.
    #[arg(long)]
    seconds: Option<f64>,
    /// Save demodulated stereo PCM WAV.
    #[arg(long)]
    audio_out: Option<PathBuf>,
    /// Save stereo float I/Q WAV.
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
    if let Some(bind) = a.server {
        return protocol::serve(&bind, &settings.source);
    }
    let opts = RunOptions {
        seconds: a.seconds,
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
            Event::Remote(_) => {}
            Event::Ended(result) => {
                let report = result?;
                println!(
                    "{} I/Q samples, {} stereo frames, channel levels (dBFS) {:?}",
                    report.samples, report.frames, report.levels
                );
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
