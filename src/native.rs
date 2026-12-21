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
fn load(names: &[&str]) -> Result<Library> {
    ensure!(!cfg!(target_os = "android"), "Desktop driver required");
    let mut dirs: Vec<PathBuf> = vec![];
    if let Some(path) = std::env::var_os("SDR_RS_LIB_DIR") {
        let dir = PathBuf::from(path);
        ensure!(dir.is_absolute(), "Use an absolute SDR_RS_LIB_DIR");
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
#[cfg(feature = "audio")]
pub(crate) mod playback {
    use super::*;
    use std::ffi::c_ulong;
    type Finish = unsafe extern "C" fn(Handle) -> i32;
    pub struct Port {
        stream: Handle,
        write: unsafe extern "C" fn(Handle, *const c_void, c_ulong) -> i32,
        stop: Finish,
        close: Finish,
        term: unsafe extern "C" fn() -> i32,
        started: bool,
        _lib: Library,
    }
    impl Port {
        pub fn open() -> Result<Self> {
            let lib = load(&[
                "libportaudio.2.dylib",
                "libportaudio.so.2",
                "portaudio.dll",
                "portaudio_x64.dll",
            ])?;
            // SAFETY: PortAudio v19 blocking stream, paFloat32 stereo, no callback.
            unsafe {
                let init = api!(lib,"Pa_Initialize",()->i32);
                let open = api!(lib,"Pa_OpenDefaultStream",(*mut Handle,i32,i32,c_ulong,f64,c_ulong,Handle,Handle)->i32);
                let start = api!(lib,"Pa_StartStream",(Handle)->i32);
                let write = api!(lib,"Pa_WriteStream",(Handle,*const c_void,c_ulong)->i32);
                let stop = api!(lib,"Pa_StopStream",(Handle)->i32);
                let close = api!(lib,"Pa_CloseStream",(Handle)->i32);
                let term = api!(lib,"Pa_Terminate",()->i32);
                status(init(), "Pa_Initialize")?;
                let mut p = Self {
                    stream: null_mut(),
                    write,
                    stop,
                    close,
                    term,
                    started: false,
                    _lib: lib,
                };
                let mut stream = null_mut();
                status(
                    open(&mut stream, 0, 2, 1, 48000., 0, null_mut(), null_mut()),
                    "Pa_OpenDefaultStream",
                )?;
                p.stream = stream;
                status(start(stream), "Pa_StartStream")?;
                p.started = true;
                Ok(p)
            }
        }
        pub fn write(&self, frames: &[crate::dsp::Frame]) -> Result<()> {
            if frames.is_empty() {
                return Ok(());
            }
            // SAFETY: each frame has two adjacent floats, consumed synchronously.
            let rc = unsafe {
                (self.write)(self.stream, frames.as_ptr().cast(), frames.len() as c_ulong)
            };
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
    ("airspy", "Airspy", 2500000),
    ("airspyhf", "Airspy HF+", 768000),
    ("hackrf", "HackRF", 8000000),
    ("bladerf", "bladeRF", 2000000),
    ("limesdr", "LimeSDR", 2000000),
    ("plutosdr", "PlutoSDR", 2000000),
    ("usrp", "USRP", 2000000),
    ("sdrplay", "SDRplay", 2000000),
    ("sdrplay-module", "SDRplay (SDR++ module)", 2000000),
    ("fobossdr", "Fobos SDR", 8000000),
    ("hydrasdr", "HydraSDR", 2500000),
    ("rfnm", "RFNM", 2000000),
    ("rfspace", "RFspace", 2000000),
];
mod callback;
mod host;
mod sdrplay;
mod synchronous;
pub fn hosted(name: &str) -> bool {
    matches!(
        name,
        "sdrplay-module" | "fobossdr" | "hydrasdr" | "rfnm" | "rfspace"
    )
}
pub fn open(cfg: &SourceConfig) -> Result<Box<dyn Source>> {
    ensure!(
        !cfg!(target_os = "android"),
        "Native desktop SDKs are unavailable on Android"
    );
    ensure!(
        DRIVERS.iter().any(|d| d.0 == cfg.address),
        "Select a native driver with --address"
    );
    match cfg.address.as_str() {
        "sdrplay" => sdrplay::open(cfg),
        "airspy" | "airspyhf" | "hackrf" => callback::open(cfg),
        "bladerf" | "limesdr" | "plutosdr" | "usrp" => synchronous::open(cfg),
        _ => host::open(cfg),
    }
}
