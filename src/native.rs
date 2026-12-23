//! Runtime bindings to desktop vendor C APIs. Library names are fixed here.
//! Each wrapper owns the library until all streams and handles have closed.
use crate::source::{Source, SourceConfig};
use anyhow::{Context, Result, bail, ensure};
use libloading::Library;
use rustfft::num_complex::Complex32 as C;
use std::{
    ffi::{c_char, c_void},
    path::PathBuf,
    ptr::null_mut,
};
type Handle = *mut c_void;
type Str = *const c_char;
pub(crate) fn adapters() -> Option<PathBuf> {
    let dir = std::env::var_os("SDR_RS_ADAPTER_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|p| PathBuf::from(p).join(".local/share/sdr-rs/adapters"))
        })?;
    dir.is_absolute().then_some(dir)
}
fn load(names: &[&str]) -> Result<Library> {
    ensure!(!cfg!(target_os = "android"), "Desktop driver required");
    let mut dirs: Vec<PathBuf> = vec![];
    if let Some(path) = std::env::var_os("SDR_RS_LIB_DIR") {
        let dir = PathBuf::from(path);
        ensure!(dir.is_absolute(), "Use an absolute SDR_RS_LIB_DIR");
        dirs.push(dir);
    }
    if names.iter().all(|n| n.contains("sdr_rs_"))
        && let Some(dir) = adapters()
    {
        dirs.push(dir);
    }
    if cfg!(target_os = "macos") {
        dirs.extend(
            [
                "/opt/homebrew/lib",
                "/usr/local/lib",
                "/Applications/SDR++.app/Contents/Frameworks",
            ]
            .map(PathBuf::from),
        );
    } else if cfg!(windows) {
        dirs.push(
            std::env::current_exe()?
                .parent()
                .context("No app folder")?
                .to_owned(),
        );
    } else {
        dirs.extend(
            [
                "/usr/local/lib",
                "/usr/lib",
                "/usr/lib64",
                "/usr/lib/x86_64-linux-gnu",
                "/usr/lib/aarch64-linux-gnu",
                "/usr/lib/arm-linux-gnueabihf",
            ]
            .map(PathBuf::from),
        );
    }
    for dir in dirs {
        for name in names {
            let path = dir.join(name);
            if path.is_file() {
                // SAFETY: fixed driver filenames in trusted install directories.
                return unsafe { Library::new(&path) }
                    .with_context(|| format!("Loading {}", path.display()));
            }
        }
    }
    bail!(
        "Install {} or set SDR_RS_LIB_DIR to its directory",
        names.join(" / ")
    )
}
fn status(rc: i32, op: &str) -> Result<()> {
    ensure!(rc == 0, "{op} returned {rc}");
    Ok(())
}
// Call sites specify each prototype from the corresponding SDK header.
// The caller keeps the library and all pointer arguments alive for the call.
macro_rules! api {
    ($lib:expr,$name:expr,($($t:ty),*) -> $ret:ty) => {{
        let sym=$name;
        *$lib.get::<unsafe extern "C" fn($($t),*)->$ret>(sym.as_bytes())?
    }};
}
#[cfg(all(
    not(feature = "soapy"),
    not(any(target_os = "android", target_os = "ios"))
))]
pub mod soapy;
#[cfg(feature = "audio")]
pub(crate) mod playback {
    use super::*;
    use std::ffi::c_ulong;
    type Finish = unsafe extern "C" fn(Handle) -> i32;
    #[repr(C)]
    struct Params {
        device: i32,
        channels: i32,
        format: c_ulong,
        latency: f64,
        info: Handle,
    }
    #[repr(C)]
    struct DeviceInfo {
        version: i32,
        name: Str,
        host: i32,
        inputs: i32,
        outputs: i32,
        low_in: f64,
        low_out: f64,
        high_in: f64,
        high_out: f64,
        rate: f64,
    }
    fn downmix(frames: &[crate::dsp::Frame], out: &mut Vec<f32>) {
        out.clear();
        out.extend(frames.iter().map(|[l, r]| (l + r) * 0.5));
    }
    #[test]
    fn mono_frame_count_and_level() {
        let mut m = vec![5.; 10];
        downmix(&[[1., 1.], [1., -1.], [0., 0.5]], &mut m);
        assert_eq!(m, [1., 0., 0.25]);
    }
    pub struct Port {
        mono: bool,
        scratch: Vec<f32>,
        rate: crate::dsp::AudioRate,
        stream: Handle,
        write: unsafe extern "C" fn(Handle, *const c_void, c_ulong) -> i32,
        stop: Finish,
        close: Finish,
        term: unsafe extern "C" fn() -> i32,
        started: bool,
        _lib: Library,
    }
    impl Port {
        fn library() -> Result<Library> {
            load(&[
                "libportaudio.2.dylib",
                "libportaudio.so.2",
                "portaudio.dll",
                "portaudio_x64.dll",
            ])
        }
        #[cfg(feature = "gui")]
        pub fn devices() -> Result<Vec<(i32, String)>> {
            let lib = Self::library()?;
            unsafe {
                let count = api!(lib,"Pa_GetDeviceCount",()->i32);
                let info = api!(lib,"Pa_GetDeviceInfo",(i32)->*const DeviceInfo);
                let term = api!(lib,"Pa_Terminate",()->i32);
                status(api!(lib,"Pa_Initialize",()->i32)(), "Initialize PortAudio")?;
                let mut devices = vec![];
                for id in 0..count() {
                    if let Some(d) = info(id).as_ref()
                        && d.outputs >= 1
                        && !d.name.is_null()
                    {
                        devices.push((
                            id,
                            std::ffi::CStr::from_ptr(d.name)
                                .to_string_lossy()
                                .into_owned(),
                        ));
                    }
                }
                term();
                Ok(devices)
            }
        }
        #[cfg(all(feature = "gui", not(target_os = "android")))]
        pub fn rates(device: Option<i32>) -> Result<Vec<u32>> {
            let lib = Self::library()?;
            // SAFETY: keep PortAudio initialized while querying the borrowed device descriptor.
            unsafe {
                let default = api!(lib,"Pa_GetDefaultOutputDevice",()->i32);
                let info = api!(lib,"Pa_GetDeviceInfo",(i32)->*const DeviceInfo);
                let supports = api!(lib,"Pa_IsFormatSupported",(Handle,*const Params,f64)->i32);
                let term = api!(lib,"Pa_Terminate",()->i32);
                status(api!(lib,"Pa_Initialize",()->i32)(), "Initialize PortAudio")?;
                let device = device.unwrap_or_else(|| default());
                let mut rates = vec![];
                if let Some(d) = info(device).as_ref()
                    && d.outputs > 0
                {
                    let mut params = Params {
                        device,
                        channels: 1,
                        format: 1,
                        latency: d.high_out,
                        info: null_mut(),
                    };
                    for hz in [
                        8000,
                        11025,
                        12000,
                        16000,
                        22050,
                        24000,
                        32000,
                        44100,
                        48000,
                        88200,
                        96000,
                        176400,
                        192000,
                        352800,
                        384000,
                        d.rate.round() as u32,
                    ] {
                        if (8000..=384000).contains(&hz)
                            && (1..=d.outputs.min(2)).any(|n| {
                                params.channels = n;
                                supports(null_mut(), &params, hz.into()) == 0
                            })
                        {
                            rates.push(hz);
                        }
                    }
                }
                term();
                rates.sort_unstable();
                rates.dedup();
                Ok(rates)
            }
        }
        pub fn open(device: Option<i32>, hz: u32) -> Result<Self> {
            let rate = crate::dsp::AudioRate::new(hz)?;
            let lib = Self::library()?;
            // SAFETY: PortAudio v19 blocking stream, paFloat32 mono or stereo, no callback.
            unsafe {
                let init = api!(lib,"Pa_Initialize",()->i32);
                let default = api!(lib,"Pa_GetDefaultOutputDevice",()->i32);
                let supports = api!(lib,"Pa_IsFormatSupported",(Handle,*const Params,f64)->i32);
                let start = api!(lib,"Pa_StartStream",(Handle)->i32);
                let write = api!(lib,"Pa_WriteStream",(Handle,*const c_void,c_ulong)->i32);
                let stop = api!(lib,"Pa_StopStream",(Handle)->i32);
                let close = api!(lib,"Pa_CloseStream",(Handle)->i32);
                let term = api!(lib,"Pa_Terminate",()->i32);
                status(init(), "Pa_Initialize")?;
                let mut p = Self {
                    mono: false,
                    scratch: vec![],
                    rate,
                    stream: null_mut(),
                    write,
                    stop,
                    close,
                    term,
                    started: false,
                    _lib: lib,
                };
                let mut stream = null_mut();
                {
                    let device = device.unwrap_or_else(|| default());
                    let info = api!(p._lib,"Pa_GetDeviceInfo",(i32)->*const DeviceInfo)(device)
                        .as_ref()
                        .context("Missing PortAudio output")?;
                    ensure!(info.outputs > 0, "Select an audio output");
                    let mut params = Params {
                        device,
                        channels: info.outputs.min(2),
                        format: 1,
                        latency: info.high_out,
                        info: null_mut(),
                    };
                    if supports(null_mut(), &params, hz.into()) != 0 {
                        params.channels = 1;
                    }
                    ensure!(
                        supports(null_mut(), &params, hz.into()) == 0,
                        "Unsupported PortAudio output rate"
                    );
                    p.mono = params.channels == 1;
                    let start = api!(p._lib,"Pa_OpenStream",(*mut Handle,Handle,*const Params,f64,c_ulong,c_ulong,Handle,Handle)->i32);
                    status(
                        start(
                            &mut stream,
                            null_mut(),
                            &params,
                            hz.into(),
                            0,
                            0,
                            null_mut(),
                            null_mut(),
                        ),
                        "Pa_OpenStream",
                    )?;
                }
                p.stream = stream;
                status(start(stream), "Pa_StartStream")?;
                p.started = true;
                Ok(p)
            }
        }
        pub fn write(&mut self, frames: &[crate::dsp::Frame], native: bool) -> Result<()> {
            let frames = if native {
                frames
            } else {
                self.rate.convert(frames)
            };
            if frames.is_empty() {
                return Ok(());
            }
            let data = if self.mono {
                downmix(frames, &mut self.scratch);
                self.scratch.as_ptr().cast()
            } else {
                frames.as_ptr().cast()
            };
            // SAFETY: one or two adjacent floats per frame, consumed synchronously.
            let rc = unsafe { (self.write)(self.stream, data, frames.len() as c_ulong) };
            if rc == -9980 {
                return Ok(());
            }
            status(rc, "Pa_WriteStream")
        }
    }
    impl Drop for Port {
        fn drop(&mut self) {
            unsafe {
                if self.started {
                    (self.stop)(self.stream);
                }
                if !self.stream.is_null() {
                    (self.close)(self.stream);
                }
                (self.term)();
            }
        }
    }
}
pub const DRIVERS: &[(&str, &str, u32)] = &[
    ("spectran-rtsa", "Aaronia Spectran V6 RTSA", 1920000),
    ("sddc", "SDDC (experimental)", 8000000),
    ("harogic", "Harogic HTRA", 16_000_000),
    ("kcsdr", "KCSDR KC908", 5_000_000),
    ("airspy", "Airspy", 2500000),
    ("airspyhf", "Airspy HF+", 768000),
    ("hackrf", "HackRF", 8000000),
    ("bladerf", "bladeRF", 2000000),
    ("limesdr", "LimeSDR", 2000000),
    ("pluto-ip", "PlutoSDR over IP", 2000000),
    ("plutosdr", "PlutoSDR", 2000000),
    ("usrp", "USRP", 2000000),
    ("sdrplay", "SDRplay", 2000000),
    ("sdrplay-module", "SDRplay (SDR++ module)", 2000000),
    ("fobossdr", "Fobos SDR", 8000000),
    ("hydrasdr", "HydraSDR", 2500000),
    ("rfnm", "RFNM", 2000000),
    ("rfspace", "RFspace", 1228800),
    ("hermes", "Hermes Lite", 192000),
    ("spectran", "Aaronia Spectran HTTP", 1000000),
    ("perseus", "Perseus", 500000),
    ("dlcr", "Dragon Labs", 25000000),
    ("rtlsdr", "RTL-SDR (librtlsdr)", 1024000),
    ("fobossdr-module", "Fobos SDR (SDR++ module)", 8000000),
    ("hydrasdr-module", "HydraSDR (SDR++ module)", 2500000),
    ("rfnm-module", "RFNM (SDR++ module)", 2000000),
    ("rfspace-module", "RFspace (SDR++ module)", 1228800),
    ("custom-module", "Custom SDR++ source", 2000000),
];
mod additional;
pub(crate) mod bridge;
mod callback;
pub mod discover;
mod network;
pub(crate) mod panel;
mod pluto;
pub(crate) mod receivers;
mod wideband;
#[cfg(any(feature = "gui", target_os = "android"))]
pub fn family(name: &str) -> Option<i32> {
    match name {
        "hackrf" => Some(1),
        "airspy" => Some(2),
        "airspyhf" => Some(3),
        "hydrasdr" => Some(4),
        _ => None,
    }
}
#[cfg(target_os = "android")]
pub(crate) fn usb(cfg: &SourceConfig, fd: std::os::fd::OwnedFd) -> Result<Box<dyn Source>> {
    ensure!(family(&cfg.address).is_some(), "Unsupported USB driver");
    callback::open(cfg, Some(fd))
}
pub(crate) mod host;
mod sdrplay;
pub(crate) mod synchronous;
pub fn hosted(name: &str) -> bool {
    matches!(
        name,
        "sdrplay-module"
            | "fobossdr-module"
            | "hydrasdr-module"
            | "rfnm-module"
            | "rfspace-module"
            | "custom-module"
    )
}
pub fn open(cfg: &SourceConfig) -> Result<Box<dyn Source>> {
    ensure!(
        !cfg!(target_os = "android")
            || network::supports(&cfg.address)
            || cfg.address == "pluto-ip",
        "Native desktop SDKs are unavailable on Android"
    );
    ensure!(
        DRIVERS.iter().any(|d| d.0 == cfg.address),
        "Select a native driver with --address"
    );
    if matches!(cfg.address.as_str(), "plutosdr" | "pluto-ip") {
        ensure!(cfg.rate <= 61_440_000, "PlutoSDR supports up to 61.44 MS/s");
    }
    match cfg.address.as_str() {
        "spectran-rtsa" | "sddc" => wideband::open(cfg),
        "harogic" | "kcsdr" => additional::open(cfg),
        "pluto-ip" => pluto::open(cfg),
        "sdrplay" => sdrplay::open(cfg),
        "airspy" | "airspyhf" | "hackrf" | "hydrasdr" => callback::open(cfg, None),
        name if network::supports(name) => network::open(cfg),
        "perseus" | "dlcr" | "fobossdr" | "rfnm" | "rtlsdr" => receivers::open(cfg),
        "bladerf" | "limesdr" | "plutosdr" | "usrp" => synchronous::open(cfg),
        _ => host::open(cfg),
    }
}
