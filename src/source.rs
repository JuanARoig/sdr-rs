//! I/Q inputs. All sources emit normalized, time-ordered complex samples.
use crate::protocol;
use anyhow::{Context, Result, bail, ensure};
use rustfft::num_complex::Complex32 as C;
use serde::{Deserialize, Serialize};
use std::{
    f32::consts::TAU,
    fs::File,
    io::{BufReader, Read, Write},
    net::{TcpStream, ToSocketAddrs, UdpSocket},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum Input {
    Demo,
    Wav,
    Raw,
    RtlTcp,
    Tcp,
    Udp,
    Sdrpp,
    Spyserver,
    Rtl,
    Soapy,
    Soundcard,
    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum Format {
    Cu8,
    Cs8,
    Cs16,
    Cs32,
    Cf32,
}
impl Format {
    pub fn width(self) -> usize {
        match self {
            Self::Cu8 | Self::Cs8 => 2,
            Self::Cs16 => 4,
            Self::Cf32 | Self::Cs32 => 8,
        }
    }
    pub fn decode(self, bytes: &[u8]) -> C {
        let component = |b: &[u8]| match self {
            Self::Cu8 => (b[0] as f32 - 127.5) / 127.5,
            Self::Cs8 => (b[0] as i8) as f32 / 128.,
            Self::Cs32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2147483648.,
            Self::Cs16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.,
            Self::Cf32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        };
        C::new(component(bytes), component(&bytes[self.width() / 2..]))
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[repr(u32)]
pub enum Direct {
    #[default]
    Off = 0,
    I = 1,
    Q = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum GainMode {
    Manual,
    Fast,
    Slow,
    Hybrid,
}
impl GainMode {
    pub(crate) fn pluto(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Fast => "fast_attack",
            Self::Slow => "slow_attack",
            Self::Hybrid => "hybrid",
        }
    }
    pub(crate) fn blade(self) -> i32 {
        match self {
            Self::Manual => 1,
            Self::Fast => 2,
            Self::Slow => 3,
            Self::Hybrid => 4,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, clap::ValueEnum)]
pub enum ClockSource {
    Onboard,
    External,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, clap::Args)]
#[serde(default)]
pub struct Agc {
    #[arg(long="agc-set-point",default_value_t=-30,allow_negative_numbers=true)]
    pub set_point: i32,
    #[arg(long = "agc-attack", default_value_t = 500)]
    pub attack: u16,
    #[arg(long = "agc-decay", default_value_t = 500)]
    pub decay: u16,
    #[arg(long = "agc-delay", default_value_t = 200)]
    pub delay: u16,
    #[arg(long = "agc-threshold", default_value_t = 5)]
    pub threshold: u16,
}
impl Default for Agc {
    fn default() -> Self {
        Self {
            set_point: -30,
            attack: 500,
            decay: 500,
            delay: 200,
            threshold: 5,
        }
    }
}
impl Agc {
    pub fn valid(&self) -> bool {
        (-60..=-20).contains(&self.set_point) && self.threshold <= 100
    }
}

// SDR++ gainMode order. Keep the importer and shared source menu in sync.
pub const AIR_MODES: [u8; 3] = [0, 1, 2];
pub const SENSITIVE: u8 = AIR_MODES[0];
pub const LINEAR: u8 = AIR_MODES[1];
pub const MANUAL: u8 = AIR_MODES[2];

// SDRplay zero IF bandwidth presets, in Hz and in SDR++ profile order.
pub const RSP_BW: [u32; 8] = [
    200000, 300000, 600000, 1536000, 5000000, 6000000, 7000000, 8000000,
];
// Low IF kHz, filter kHz, ADC Hz, output Hz. Zero IF uses the requested rate.
pub const LOW_IF: [(i32, i32, u32, u32); 6] = [
    (2048, 1536, 8000000, 2000000),
    (2048, 5000, 8000000, 2000000),
    (1620, 1536, 6000000, 2000000),
    (450, 600, 2000000, 1000000),
    (450, 300, 2000000, 500000),
    (450, 200, 2000000, 500000),
];

fn stage_gain(s: &str) -> Result<(String, f64), String> {
    let (key, value) = s.split_once('=').ok_or("Expected NAME=DB")?;
    let db = value.parse::<f64>().map_err(|_| "Invalid gain")?;
    if key.trim().is_empty() || key.contains('\0') || !db.is_finite() {
        return Err("Invalid gain element".into());
    }
    Ok((key.trim().into(), db))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SpyProfile {
    pub gain: Option<u32>,
    pub rate_id: Option<u32>,
    pub format: Option<Format>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, clap::Args)]
#[serde(default)]
pub struct Hardware {
    #[command(flatten)]
    pub agc: Agc,
    /// Prefer high linearity to low noise on Harogic receivers.
    #[arg(long)]
    pub high_linearity: bool,
    /// HTRA input port, external, internal, ANT, TR, SWR or INT (0 to 5).
    #[arg(long,value_parser=clap::value_parser!(u8).range(0..=5))]
    pub htra_port: Option<u8>,
    /// HTRA local oscillator optimization, auto, speed, spurs or phase noise.
    #[arg(long,value_parser=clap::value_parser!(u8).range(0..=3))]
    pub htra_lo: Option<u8>,
    #[arg(long,action=clap::ArgAction::Set)]
    pub htra_preamp: Option<bool>,
    #[arg(long,action=clap::ArgAction::Set)]
    pub htra_if_agc: Option<bool>,
    /// Antenna path on RFNM (0-7 SMA A-H, 8 embedded).
    #[arg(long,value_parser=clap::value_parser!(u8).range(0..=8))]
    pub rf_path: Option<u8>,
    /// Use LimeSuite's gain in dB instead of normalized percent.
    #[arg(long)]
    pub lime_db: bool,
    /// RTL-TCP gain table index from SDR++ (command 13).
    #[arg(long, value_parser=clap::value_parser!(u8).range(0..=28))]
    pub rtl_gain_index: Option<u8>,
    /// SDRplay IF preset (0 zero IF, 1-6 low IF).
    #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u8).range(0..=6))]
    pub if_mode: u8,
    #[arg(long)]
    pub gain_mode: Option<GainMode>,
    #[arg(long)]
    pub hf_agc_high: bool,
    #[arg(long, default_value = "")]
    pub uhd_slot: String,
    #[arg(long, default_value = "")]
    pub uhd_clock: String,
    #[arg(long)]
    pub clock_source: Option<ClockSource>,
    /// RTSA USB compression (0 auto, 1 raw, 2 compressed).
    #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u8).range(0..=2))]
    pub rtsa_compression: u8,
    /// RTSA gain control (0 manual, 1 peak, 2 power).
    #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u8).range(0..=2))]
    pub rtsa_agc: u8,
    #[arg(long)]
    pub rtsa_preamp: bool,
    /// USRP or SoapySDR receive antenna name.
    #[arg(long, default_value = "")]
    pub rx_antenna: String,
    #[arg(long="soapy-gain",value_parser=stage_gain,value_name="NAME=DB")]
    pub stages: Vec<(String, f64)>,
    #[arg(long, conflicts_with_all=["lna","vga","mixer","lna_agc","mixer_agc"],value_parser=clap::value_parser!(u8).range(0..=21))]
    pub sensitivity: Option<u8>,
    #[arg(long)]
    pub lna_agc: bool,
    #[arg(long)]
    pub mixer_agc: bool,

    /// DAB broadcast rejection on supported SDRplay models.
    #[arg(long)]
    pub dab_notch: bool,
    #[arg(long)]
    pub if_agc: bool,
    #[arg(long)]
    pub high_z: bool,

    /// Receiver address including port (Hermes, RFspace, Spectran).
    #[arg(long, default_value = "")]
    pub endpoint: String,
    #[arg(long, default_value = "")]
    pub serial: String,
    #[arg(long, default_value_t = 0)]
    pub channel: u8,
    #[arg(long)]
    pub lna: Option<u8>,
    #[arg(long)]
    pub mixer: Option<u8>,
    #[arg(long)]
    pub vga: Option<u8>,
    #[arg(long)]
    pub antenna: Option<u8>,
    #[arg(long)]
    pub amp: bool,
    #[arg(long)]
    pub notch: bool,
    #[arg(long)]
    pub dither: bool,
    #[arg(long)]
    pub preselector: bool,
    #[arg(long)]
    pub rf_filter: Option<u32>,
    /// Index into the SDR++ model-specific bladeRF or LimeSDR bandwidth menu.
    #[arg(skip)]
    pub filter_preset: Option<u16>,
    #[arg(long)]
    pub spy_decimation: Option<u32>,
    #[arg(long)]
    pub spy_format: Option<Format>,
    #[arg(skip)]
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub spy_profiles: std::collections::BTreeMap<String, SpyProfile>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SourceConfig {
    pub hardware: Hardware,
    pub kind: Input,
    pub address: String,
    pub rate: u32,
    pub center: u64,
    pub format: Format,
    pub gain: Option<f32>,
    pub ppm: i32,
    pub digital_agc: bool,
    pub adaptive_buffer: bool,
    pub offset_tuning: bool,
    pub direct: Direct,
    /// Applying power always requires explicit consent for this session.
    #[serde(skip)]
    pub bias_tee: bool,
    pub device: usize,
    pub repeat: bool,
    pub compression: bool,
    pub remote_format: crate::protocol::Pcm,
    #[serde(skip)]
    pub remote_setup: bool,
    /// One playback request only. Never restore an old cursor from preferences.
    #[serde(skip)]
    pub wav_start_ms: u32,
}
impl Default for SourceConfig {
    fn default() -> Self {
        Self {
            hardware: Hardware::default(),
            wav_start_ms: 0,
            kind: Input::Demo,
            address: String::new(),
            rate: 1024000,
            center: 100000000,
            format: Format::Cu8,
            gain: None,
            ppm: 0,
            digital_agc: false,
            adaptive_buffer: false,
            offset_tuning: false,
            direct: Direct::Off,
            bias_tee: false,
            device: 0,
            repeat: false,
            compression: false,
            remote_format: Default::default(),
            remote_setup: false,
        }
    }
}
impl Hardware {
    pub(crate) fn mode(&self, gain: Option<f32>) -> GainMode {
        self.gain_mode.unwrap_or(if gain.is_some() {
            GainMode::Manual
        } else {
            GainMode::Slow
        })
    }

    pub fn low_if(&self) -> Option<(i32, i32, u32, u32)> {
        LOW_IF
            .get(usize::from(self.if_mode.checked_sub(1)?))
            .copied()
    }
    pub fn air_mode(&self) -> u8 {
        if self.sensitivity.is_some() {
            SENSITIVE
        } else if self.lna_agc
            || self.mixer_agc
            || self.lna.is_some()
            || self.mixer.is_some()
            || self.vga.is_some()
        {
            MANUAL
        } else {
            LINEAR
        }
    }
}
impl SourceConfig {
    pub fn paced(&self) -> bool {
        matches!(self.kind, Input::Demo | Input::Raw | Input::Wav)
    }
    pub fn open(&self) -> Result<Box<dyn Source>> {
        ensure!(
            !self.bias_tee
                || self.kind == Input::Rtl
                || (self.kind == Input::Native
                    && matches!(
                        self.address.as_str(),
                        "sdrplay" | "airspy" | "hydrasdr" | "bladerf" | "hackrf"
                    )),
            "Bias power requires a supported local receiver"
        );
        if !matches!(self.kind, Input::Wav | Input::Sdrpp) {
            validate_rate(self.rate)?;
        }
        let rate = self.rate;
        let addr = &self.address;
        match self.kind {
            Input::Native => crate::native::open(self),
            Input::Demo => Ok(Box::new(Demo::new(rate))),
            Input::Raw | Input::Wav => {
                let mut src = FileInput {
                    cursor: std::path::PathBuf::from(&self.address),
                    cfg: self.clone(),
                    reader: FileReader::open(self)?,
                };
                if let FileReader::Wav(w) = &src.reader {
                    src.cfg.rate = w.spec().sample_rate;
                }
                validate_rate(src.rate())?;
                Ok(Box::new(src))
            }
            Input::RtlTcp | Input::Tcp => {
                let mut stream = connect(addr)?;
                let rtl = self.kind == Input::RtlTcp;
                if rtl {
                    let mut header = [0; 12];
                    stream.read_exact(&mut header)?;
                    ensure!(
                        &header[..4] == b"RTL0",
                        "Expected rtl_tcp dongle information"
                    );
                    rtl_cmd(&mut stream, 2, rate)?;
                    rtl_cmd(&mut stream, 1, self.center.try_into()?)?;
                    rtl_controls(&mut stream, self)?;
                }
                Ok(Box::new(TcpInput {
                    reader: BufReader::new(stream),
                    rate,
                    rtl,
                    format: if rtl { Format::Cu8 } else { self.format },
                }))
            }
            Input::Udp => {
                let socket = UdpSocket::bind(addr)?;
                socket.set_read_timeout(Some(Duration::from_secs(2)))?;
                Ok(Box::new(UdpInput {
                    socket,
                    rate,
                    format: self.format,
                    buf: vec![0; 65536],
                    pos: 0,
                    len: 0,
                }))
            }
            Input::Spyserver => Ok(Box::new(crate::spyserver::Client::open(
                connect(addr)?,
                self,
            )?)),
            Input::Sdrpp => Ok(Box::new(protocol::Client::open(connect(addr)?, self)?)),
            #[cfg(all(
                feature = "rtl",
                any(target_os = "linux", target_os = "macos", target_os = "windows")
            ))]
            Input::Rtl => rtl::open(self),
            #[cfg(target_os = "ios")]
            Input::Rtl => crate::ipad::usb::open(self),
            #[cfg(any(feature = "soapy", not(any(target_os = "android", target_os = "ios"))))]
            Input::Soapy => soapy::open(self),
            #[cfg(feature = "audio")]
            Input::Soundcard => crate::audio::input_named(addr, rate),
            #[allow(unreachable_patterns)]
            _ => bail!("The {:?} input is unavailable in this build", self.kind),
        }
    }
}
/// Front-end gain steps of the shared R82xx tuner driver, in tenths of a dB.
pub const GAIN_STEPS: [u16; 31] = [
    0, 23, 35, 58, 70, 93, 105, 128, 140, 163, 175, 198, 210, 233, 245, 268, 280, 303, 315, 338,
    350, 373, 385, 408, 420, 443, 455, 478, 490, 513, 525,
];
pub fn gain_index(db: f32) -> usize {
    let requested = (db * 10.).round() as u16;
    GAIN_STEPS
        .iter()
        .enumerate()
        .min_by_key(|(_, g)| g.abs_diff(requested))
        .map_or(0, |(i, _)| i)
}
#[test]
fn nearest_gain_is_in_the_device_table() {
    for (i, &g) in GAIN_STEPS.iter().enumerate() {
        assert_eq!(gain_index(g as f32 / 10.), i);
    }
    assert_eq!(gain_index(-1.), 0);
    assert_eq!(gain_index(100.), 30);
}
pub fn devices() -> Result<Vec<String>> {
    #[cfg(all(
        feature = "rtl",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    {
        use rtlsdr_nusb::{Device, MaybeFuture};
        Ok(Device::list()
            .wait()?
            .into_iter()
            .map(|d| {
                format!(
                    "{} · {} {} {}",
                    d.index,
                    d.manufacturer.as_deref().unwrap_or("RTL-SDR"),
                    d.product.as_deref().unwrap_or("RTL2832U"),
                    d.serial.as_deref().unwrap_or("")
                )
            })
            .collect())
    }
    #[cfg(not(all(
        feature = "rtl",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    )))]
    bail!("Desktop USB enumeration unavailable in this build")
}
pub const MAX_IQ_RATE: u32 = 64_000_000;

/// Nearest whole ppm, with ties rounded away from zero. The intermediate
/// products of a 64-bit frequency difference and a signed gain fit in i128.
#[cfg(any(feature = "gui", test))]
pub(crate) fn correction(reference: u64, measured: u64, old: i32) -> Option<i32> {
    if measured == 0 || reference == 0 {
        return None;
    }
    let m = i128::from(measured);
    let delta = (i128::from(reference) - m) * (1_000_000 + i128::from(old));
    let ppm = i128::from(old) + delta.signum() * ((delta.abs() + m / 2) / m);
    (-488..=488).contains(&ppm).then_some(ppm as i32)
}

pub fn validate_rate(rate: u32) -> Result<()> {
    ensure!(
        (8000..=MAX_IQ_RATE).contains(&rate),
        "I/Q rate must be 8 kHz to 64 MHz"
    );
    Ok(())
}
pub(crate) fn connect(address: &str) -> Result<TcpStream> {
    let mut last = None;
    for addr in address.to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(3)) {
            Ok(s) => {
                s.set_read_timeout(Some(Duration::from_secs(2)))?;
                s.set_write_timeout(Some(Duration::from_secs(2)))?;
                s.set_nodelay(true)?;
                return Ok(s);
            }
            Err(e) => last = Some(e),
        }
    }
    bail!(
        "Could not connect to {address} ({})",
        last.context("No addresses found")?
    )
}
pub use crate::native::discover::enumerate;
pub trait Source {
    fn plugin_chain(&mut self) -> Option<&mut crate::plugins::Chain> {
        None
    }
    fn transport(&mut self, _fmt: crate::protocol::Pcm, _compress: bool) -> Result<()> {
        bail!("Not an SDR++ client")
    }
    fn throughput(&self) -> f64 {
        0.
    }

    fn spy_info(&mut self) -> Option<crate::spyserver::Capabilities> {
        None
    }
    fn menu(&mut self) -> Option<Vec<crate::remote::Widget>> {
        None
    }
    fn action(&mut self, _action: crate::remote::Action) -> Result<()> {
        bail!("No server controls")
    }
    fn begin(&mut self, _hz: u64) -> Result<()> {
        bail!("No server controls")
    }
    fn rate(&self) -> u32;
    /// Report only known missing sample pairs, never infer loss from display timing.
    fn lost_samples(&self) -> u64 {
        0
    }
    /// Return zero only at end of input.
    fn read(&mut self, dst: &mut [C]) -> Result<usize>;
    fn rsp_model(&self) -> Option<u8> {
        None
    }
    fn configure_hardware(&mut self, cfg: &SourceConfig) -> Result<()> {
        self.configure_rtl(cfg)
    }
    fn configure_rtl(&mut self, _cfg: &SourceConfig) -> Result<()> {
        bail!("This source has no live controls")
    }
    fn tune(&mut self, _hz: u64) -> Result<()> {
        bail!("Input has a fixed center frequency")
    }
}

struct Demo {
    rate: u32,
    t: u32,
    random: u32,
}
impl Demo {
    fn new(rate: u32) -> Self {
        Self {
            rate,
            t: 0,
            random: 99,
        }
    }
}
impl Source for Demo {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        for v in &mut *dst {
            // Keep carrier phase inside one turn. Large f32 angles otherwise raise
            // the synthetic noise floor as time advances.
            let phase = |hz: u64| {
                ((self.t as u64 * hz) % self.rate as u64) as f32 * (TAU / self.rate as f32)
            };
            let (fm, am, cw, wide) = (phase(1000), phase(600), phase(85000), phase(245000));
            let (carrier, modulator) = (phase(60000), phase(800));
            self.t = (self.t + 1) % self.rate;
            let mut noise = || {
                self.random = self.random.wrapping_mul(1664525).wrapping_add(1013904223);
                self.random as i32 as f32 * (0.009 / i32::MAX as f32)
            };
            *v = C::new(noise(), noise()) + C::from_polar(0.38, 1.8 * fm.sin());
            if self.rate >= 150000 {
                *v += C::from_polar(0.16 + 0.09 * am.sin(), -carrier);
            }
            if self.rate >= 200000 && (self.t * 4 / self.rate).is_multiple_of(2) {
                *v += C::from_polar(0.18, cw);
            }
            if self.rate >= 700000 {
                *v += C::from_polar(0.22, wide + 55. * modulator.sin());
            }
        }
        Ok(dst.len())
    }
}

enum FileReader {
    Wav(hound::WavReader<BufReader<File>>),
    Raw(BufReader<File>),
}
impl FileReader {
    fn open(cfg: &SourceConfig) -> Result<Self> {
        let f = BufReader::new(
            File::open(&cfg.address).with_context(|| format!("Opening {}", cfg.address))?,
        );
        if cfg.kind == Input::Raw {
            return Ok(Self::Raw(f));
        }
        let mut w = hound::WavReader::new(f)?;
        if cfg.wav_start_ms > 0 {
            let frame = u64::from(cfg.wav_start_ms) * u64::from(w.spec().sample_rate) / 1000;
            ensure!(
                frame < u64::from(w.duration()),
                "Recording marker outside WAV"
            );
            w.seek(frame as u32)?;
        }
        ensure!(w.spec().channels == 2, "Expected a two-channel I/Q WAV");
        Ok(Self::Wav(w))
    }
    fn read(&mut self, dst: &mut [C], format: Format) -> Result<usize> {
        match self {
            Self::Raw(r) => raw_read(r, format, dst),
            Self::Wav(w) => {
                let spec = w.spec();
                let div = 2f32.powi(spec.bits_per_sample as i32 - 1);
                let mut next = || -> Result<Option<f32>> {
                    if spec.sample_format == hound::SampleFormat::Float {
                        Ok(w.samples::<f32>().next().transpose()?)
                    } else {
                        Ok(w.samples::<i32>()
                            .next()
                            .transpose()?
                            .map(|s| s as f32 / div))
                    }
                };
                for (i, x) in dst.iter_mut().enumerate() {
                    let Some(re) = next()? else { return Ok(i) };
                    *x = C::new(re, next()?.context("Missing Q sample")?);
                }
                Ok(dst.len())
            }
        }
    }
}
struct FileInput {
    cursor: std::path::PathBuf,
    cfg: SourceConfig,
    reader: FileReader,
}
impl Source for FileInput {
    fn rate(&self) -> u32 {
        self.cfg.rate
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        let n = self.reader.read(dst, self.cfg.format)?;
        if n == 0
            && !dst.is_empty()
            && let FileReader::Wav(w) = &self.reader
            && let Some(path) = crate::archive::next_part(&self.cursor)
            && path.is_file()
        {
            let next = hound::WavReader::open(&path)?;
            ensure!(next.spec() == w.spec(), "Split WAV format changed");
            self.reader = FileReader::Wav(next);
            self.cursor = path;
            return self.reader.read(dst, self.cfg.format);
        }
        if n == 0 && self.cfg.repeat {
            self.cursor = std::path::PathBuf::from(&self.cfg.address);
            self.reader = FileReader::open(&self.cfg)?;
            return self.reader.read(dst, self.cfg.format);
        }
        Ok(n)
    }
}

fn raw_read(r: &mut impl Read, fmt: Format, dst: &mut [C]) -> Result<usize> {
    let mut bytes = [0; 8];
    for (i, x) in dst.iter_mut().enumerate() {
        if r.read(&mut bytes[..1])? == 0 {
            return Ok(i);
        }
        r.read_exact(&mut bytes[1..fmt.width()])
            .context("Incomplete I/Q pair")?;
        *x = fmt.decode(&bytes);
    }
    Ok(dst.len())
}
fn rtl_cmd(w: &mut impl Write, op: u8, v: u32) -> Result<()> {
    let mut packet = [op; 5];
    packet[1..].copy_from_slice(&v.to_be_bytes());
    w.write_all(&packet)?;
    Ok(())
}
fn rtl_controls(w: &mut impl Write, cfg: &SourceConfig) -> Result<()> {
    ensure!(!cfg.bias_tee, "Remote bias power is disabled");
    rtl_cmd(w, 5, cfg.ppm as u32)?;
    let index = cfg.hardware.rtl_gain_index;
    rtl_cmd(w, 3, (cfg.gain.is_some() || index.is_some()) as u32)?;
    if let Some(i) = index {
        ensure!(i <= 28, "Invalid RTL-TCP gain index");
        rtl_cmd(w, 13, u32::from(i))?;
    } else if let Some(g) = cfg.gain {
        rtl_cmd(w, 4, (g * 10.).round() as i32 as u32)?;
    }
    rtl_cmd(w, 8, cfg.digital_agc as u32)?;
    rtl_cmd(w, 9, cfg.direct as u32)?;
    rtl_cmd(w, 10, cfg.offset_tuning as u32)
}
struct TcpInput {
    reader: BufReader<TcpStream>,
    rate: u32,
    rtl: bool,
    format: Format,
}
impl Source for TcpInput {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        raw_read(&mut self.reader, self.format, dst)
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        ensure!(self.rtl, "Raw TCP has no tuning command");
        rtl_cmd(self.reader.get_mut(), 1, hz.try_into()?)
    }
    fn configure_rtl(&mut self, cfg: &SourceConfig) -> Result<()> {
        ensure!(self.rtl, "Raw TCP has no live controls");
        rtl_controls(self.reader.get_mut(), cfg)
    }
}
struct UdpInput {
    socket: UdpSocket,
    rate: u32,
    format: Format,
    buf: Vec<u8>,
    pos: usize,
    len: usize,
}
impl Source for UdpInput {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        let width = self.format.width();
        if self.pos == self.len {
            self.len = self.socket.recv(&mut self.buf)?;
            self.pos = 0;
            ensure!(
                self.len > 0 && self.len.is_multiple_of(width),
                "Invalid UDP I/Q length"
            );
        }
        let count = ((self.len - self.pos) / width).min(dst.len());
        for x in &mut dst[..count] {
            *x = self.format.decode(&self.buf[self.pos..]);
            self.pos += width;
        }
        Ok(count)
    }
}

#[cfg(all(
    feature = "rtl",
    any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows",
        target_os = "android"
    )
))]
pub(crate) mod rtl {
    use super::*;
    use rtlsdr_nusb::{Device, GainConfig, MaybeFuture, RxStream};
    fn builder(cfg: &SourceConfig) -> rtlsdr_nusb::DeviceBuilder {
        Device::builder()
            .index(cfg.device)
            .frequency_hz(cfg.center)
            .sample_rate_hz(cfg.rate)
            .correction_ppm(cfg.ppm)
            .digital_agc(cfg.digital_agc)
            .offset_tuning(cfg.offset_tuning)
            .bias_tee(cfg.bias_tee)
            .direct_sampling(match cfg.direct {
                Direct::Off => rtlsdr_nusb::DirectSampling::Off,
                Direct::I => rtlsdr_nusb::DirectSampling::I,
                Direct::Q => rtlsdr_nusb::DirectSampling::Q,
            })
            .gain(cfg.gain.map_or(GainConfig::Auto, GainConfig::Manual))
    }
    struct Rtl {
        rx: Option<RxStream>,
        lost: u64,
        recovery: crate::mobile::Recovery,
        device: Device,
        rate: u32,
    }
    // A stalled RTL2832U can return its old 3,760-byte buffer repeatedly,
    // even after a successful tune. Require two full identical I/Q periods.
    fn repeating_buffer(iq: &[C]) -> bool {
        const PERIOD: usize = 1880;
        iq.len() >= 2 * PERIOD && iq[PERIOD..] == iq[..iq.len() - PERIOD]
    }

    #[test]
    fn rejects_stale_usb_data_but_accepts_short_or_changing_reads() {
        let mut iq = (0..8192)
            .map(|n| C::new((n % 1880) as f32, 0.0))
            .collect::<Vec<_>>();
        assert!(!repeating_buffer(&[]));
        assert!(!repeating_buffer(&iq[..3759]));
        assert!(repeating_buffer(&iq[..3760]));
        assert!(repeating_buffer(&iq));
        iq[8191].im = 1.0;
        assert!(!repeating_buffer(&iq));
    }

    pub fn open(
        cfg: &SourceConfig,
        #[cfg(target_os = "android")] fd: std::os::fd::OwnedFd,
    ) -> Result<Box<dyn Source>> {
        let builder = builder(cfg);
        #[cfg(target_os = "android")]
        let device = builder.open_fd(fd).wait()?;
        #[cfg(not(target_os = "android"))]
        let device = builder.open().wait()?;
        let mut rx = device.rx_stream()?;
        rx.start().wait()?;
        Ok(Box::new(Rtl {
            rx: Some(rx),
            lost: 0,
            recovery: Default::default(),
            device,
            rate: cfg.rate,
        }))
    }
    impl Rtl {
        fn restart(&mut self) -> Result<()> {
            // Retire outstanding transfers and the endpoint, including any
            // old-rate completions. Reapply the divider and reset the demodulator
            // before creating a fresh queue (which clears the endpoint halt).
            self.rx
                .take()
                .context("RTL-SDR stream closed")?
                .close()
                .wait()?;
            let config = self.device.config().clone();
            self.device.configure(&config).wait()?;
            let mut rx = self.device.rx_stream()?;
            rx.start().wait()?;
            self.rx = Some(rx);
            Ok(())
        }
    }
    impl Source for Rtl {
        fn rate(&self) -> u32 {
            self.rate
        }
        fn lost_samples(&self) -> u64 {
            self.lost
        }
        fn read(&mut self, dst: &mut [C]) -> Result<usize> {
            loop {
                let rx = self.rx.as_mut().context("RTL-SDR stream closed")?;
                let failure = match rx.read(dst, Some(Duration::from_secs(1))).wait() {
                    Ok(0) => anyhow::anyhow!("RTL-SDR timeout"),
                    Ok(n) => {
                        if !repeating_buffer(&dst[..n]) {
                            self.recovery.received(n);
                            return Ok(n);
                        }
                        self.lost = self.lost.saturating_add(n as u64);
                        anyhow::anyhow!("RTL-SDR returned repeating samples")
                    }
                    Err(e) if e.kind() == rtlsdr_nusb::ErrorKind::Usb => e.into(),
                    Err(e) => return Err(e.into()),
                };
                if !self.recovery.request(self.rate) {
                    return Err(
                        failure.context("USB recovery failed. Unplug and reconnect the receiver.")
                    );
                }
                self.restart()
                    .with_context(|| format!("Restarting RTL-SDR after {failure}"))?;
            }
        }
        fn configure_rtl(&mut self, cfg: &SourceConfig) -> Result<()> {
            ensure!(cfg.rate == self.rate, "Restart to change sample rate");
            let config = builder(cfg).config()?;
            self.device.configure(&config).wait()?;
            Ok(())
        }
        fn tune(&mut self, hz: u64) -> Result<()> {
            let rx = self.rx.as_mut().context("RTL-SDR stream closed")?;
            rx.stop().wait()?;
            self.device.set_frequency_hz(hz).wait()?;
            rx.start().wait()?;
            Ok(())
        }
    }
}
#[cfg(all(
    not(feature = "soapy"),
    not(any(target_os = "android", target_os = "ios"))
))]
pub use crate::native::soapy;
#[cfg(feature = "soapy")]
pub mod soapy {
    use super::*;
    use soapysdr::{Device, Direction::Rx, RxStream};
    pub fn discover() -> Result<Vec<String>> {
        Ok(soapysdr::enumerate(())?
            .into_iter()
            .map(|a| a.to_string())
            .collect())
    }
    fn receiver(args: &str, ch: usize) -> Result<Device> {
        ensure!(!args.contains('\0'), "Invalid device arguments");
        let d = Device::new(args)?;
        ensure!(ch < d.num_channels(Rx)?, "Missing RX channel {ch}");
        Ok(d)
    }
    pub struct Capabilities {
        pub antennas: Vec<String>,
        pub bandwidths: Vec<soapysdr::Range>,
        pub rates: Vec<soapysdr::Range>,
        pub gains: Vec<(String, soapysdr::Range, f64)>,
    }
    pub fn inspect(args: &str, ch: usize) -> Result<Capabilities> {
        let d = receiver(args, ch)?;
        let mut gains = vec![];
        for name in d.list_gains(Rx, ch)? {
            let range = d.gain_element_range(Rx, ch, name.as_str())?;
            let value = d.gain_element(Rx, ch, name.as_str())?;
            gains.push((name, range, value));
        }
        Ok(Capabilities {
            rates: d.get_sample_rate_range(Rx, ch)?,
            antennas: d.antennas(Rx, ch)?,
            bandwidths: d.bandwidth_range(Rx, ch)?,
            gains,
        })
    }
    struct Soapy {
        rx: RxStream<C>,
        device: Device,
        channel: usize,
        rate: u32,
    }
    pub fn open(cfg: &SourceConfig) -> Result<Box<dyn Source>> {
        let h = &cfg.hardware;
        let channel = usize::from(h.channel);
        let device = receiver(&cfg.address, channel)?;
        device.set_sample_rate(Rx, channel, cfg.rate as f64)?;
        device.set_frequency(Rx, channel, cfg.center as f64, ())?;
        controls(&device, channel, cfg)?;
        let rate = device.sample_rate(Rx, channel)?.round() as u32;
        validate_rate(rate)?;
        let mut rx = device.rx_stream::<C>(&[channel])?;
        rx.activate(None)?;
        Ok(Box::new(Soapy {
            rx,
            device,
            rate,
            channel,
        }))
    }
    fn controls(device: &Device, channel: usize, cfg: &SourceConfig) -> Result<()> {
        let h = &cfg.hardware;
        ensure!(
            channel == usize::from(h.channel),
            "Stop to change RX channel"
        );
        if !h.rx_antenna.is_empty() {
            ensure!(!h.rx_antenna.contains('\0'), "Invalid antenna");
            device.set_antenna(Rx, channel, h.rx_antenna.as_str())?;
        }
        if let Some(bw) = h.rf_filter {
            ensure!(bw > 0, "Invalid bandwidth");
            device.set_bandwidth(Rx, channel, f64::from(bw))?;
        }
        if device.has_gain_mode(Rx, channel)? {
            device.set_gain_mode(Rx, channel, cfg.gain.is_none() && h.stages.is_empty())?;
        }
        if let Some(db) = cfg.gain {
            device.set_gain(Rx, channel, db as f64)?;
        }
        for (name, db) in &h.stages {
            ensure!(
                !name.is_empty() && !name.contains('\0') && db.is_finite(),
                "Invalid gain element"
            );
            let range = device.gain_element_range(Rx, channel, name.as_str())?;
            ensure!(
                (range.minimum..=range.maximum).contains(db),
                "Gain outside {name} range"
            );
            device.set_gain_element(Rx, channel, name.as_str(), *db)?;
        }

        Ok(())
    }
    impl Source for Soapy {
        fn configure_hardware(&mut self, c: &SourceConfig) -> Result<()> {
            controls(&self.device, self.channel, c)
        }

        fn rate(&self) -> u32 {
            self.rate
        }
        fn read(&mut self, dst: &mut [C]) -> Result<usize> {
            Ok(self.rx.read(&mut [dst], 1_000_000)?)
        }
        fn tune(&mut self, hz: u64) -> Result<()> {
            self.device.set_frequency(Rx, self.channel, hz as f64, ())?;
            Ok(())
        }
    }
}
/// Accept explicit units, or the frequency field in our default recording names.
pub fn recording_center(path: &str) -> Option<u64> {
    let stem = std::path::Path::new(path)
        .file_stem()?
        .to_str()?
        .to_ascii_lowercase();
    let mut previous = "";
    for part in stem.split(['_', ' ', '-']) {
        let mut value = None;
        for (unit, mul) in [("mhz", 1e6), ("khz", 1e3), ("hz", 1.)] {
            if let Some(n) = part.strip_suffix(unit) {
                value = n.parse::<f64>().ok().map(|v| (v * mul).round() as u64);
                break;
            }
        }
        if matches!(previous, "iq" | "baseband" | "audio" | "rf" | "center") && part.len() >= 5 {
            value = value.or_else(|| part.parse().ok());
        }
        if let Some(hz @ 1..=100_000_000_000) = value {
            return Some(hz);
        }
        previous = part;
    }
    None
}
#[test]
fn recording_frequencies() {
    assert_eq!(
        recording_center("baseband_99900000_2026-02-20.wav"),
        Some(99900000)
    );
    assert_eq!(
        recording_center("SDRSharp_20260220_014506Z_144800kHz_IQ.wav"),
        Some(144800000)
    );
    assert_eq!(recording_center("test_99.9MHz.wav"), Some(99900000));
    assert_eq!(recording_center("20260101_234510.wav"), None);
}

#[test]
fn gain_names_and_if_presets_are_bounded() {
    assert_eq!(stage_gain("LNA=12.5").unwrap(), ("LNA".into(), 12.5));
    for invalid in ["=4", "LNA=NaN", "LNA=inf", "MIXER", "a\0b=1"] {
        assert!(stage_gain(invalid).is_err())
    }
    for mode in 0..=7 {
        let h = Hardware {
            if_mode: mode,
            ..Default::default()
        };
        assert_eq!(
            h.low_if().map(|v| v.3),
            [
                None,
                Some(2000000),
                Some(2000000),
                Some(2000000),
                Some(1000000),
                Some(500000),
                Some(500000),
                None
            ][mode as usize]
        );
    }
    assert!(Agc::default().valid());
    assert!(
        !Agc {
            set_point: -19,
            ..Default::default()
        }
        .valid()
    );
    assert!(
        !Agc {
            threshold: 101,
            ..Default::default()
        }
        .valid()
    );
}
