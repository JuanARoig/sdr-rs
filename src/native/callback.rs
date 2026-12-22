use super::*;
use std::{
    sync::mpsc::{Receiver, SyncSender, sync_channel},
    time::Duration,
};
type Tx = SyncSender<Vec<C>>;
#[repr(C)]
struct AirBlock {
    device: Handle,
    ctx: *const Tx,
    samples: *const C,
    count: i32,
}
#[repr(C)]
struct HackBlock {
    device: Handle,
    buffer: *const i8,
    len: i32,
    valid: i32,
    ctx: *const Tx,
}
// SAFETY: the vendor owns each block for the callback duration. Copy before
// returning. Never block a vendor worker during shutdown.
unsafe extern "C" fn air(ptr: *const AirBlock) -> i32 {
    let t = unsafe { &*ptr };
    if !(1..=4_194_304).contains(&t.count) || t.samples.is_null() {
        return -1;
    }
    let samples = unsafe { std::slice::from_raw_parts(t.samples, t.count as usize) };
    let _ = unsafe { &*t.ctx }.try_send(samples.to_vec());
    0
}
unsafe extern "C" fn hack(ptr: *const HackBlock) -> i32 {
    let t = unsafe { &*ptr };
    if t.valid < 0 || t.valid > t.len || t.buffer.is_null() {
        return -1;
    }
    let bytes = unsafe { std::slice::from_raw_parts(t.buffer, t.valid as usize) };
    let iq = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| C::new(p[0] as f32, p[1] as f32) / 128.)
        .collect();
    let _ = unsafe { &*t.ctx }.try_send(iq);
    0
}
type DeviceFn = unsafe extern "C" fn(Handle) -> i32;
enum Freq {
    Small(unsafe extern "C" fn(Handle, u32) -> i32),
    Large(unsafe extern "C" fn(Handle, u64) -> i32),
}
#[cfg(target_os = "android")]
type Descriptor = std::os::fd::OwnedFd;
#[cfg(not(target_os = "android"))]
type Descriptor = ();
struct Radio {
    driver: String,
    bias: bool,
    dev: Handle,
    freq: Freq,
    stop: DeviceFn,
    close: DeviceFn,
    exit: Option<unsafe extern "C" fn() -> i32>,
    tx: Box<Tx>,
    rx: Receiver<Vec<C>>,
    rate: u32,
    block: Vec<C>,
    pos: usize,
    started: bool,
    _lib: Library,
    _fd: Option<Descriptor>,
}
impl Source for Radio {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        let rc = unsafe {
            match self.freq {
                Freq::Small(f) => f(self.dev, hz.try_into()?),
                Freq::Large(f) => f(self.dev, hz),
            }
        };
        status(rc, "Tuning")?;
        self.block.clear();
        self.pos = 0;
        while self.rx.try_recv().is_ok() {}
        Ok(())
    }
    fn configure_hardware(&mut self, c: &SourceConfig) -> Result<()> {
        let name = self.driver.as_str();
        let lib = &self._lib;
        let h = &c.hardware;
        let dev = self.dev;
        // SAFETY: dispatch only on the library that opened this live handle.
        unsafe {
            if name == "hackrf" {
                if let Some(width) = h.rf_filter {
                    status(
                        api!(lib,"hackrf_set_baseband_filter_bandwidth",(Handle,u32)->i32)(
                            dev, width,
                        ),
                        "HackRF baseband bandwidth",
                    )?;
                }
                status(
                    api!(lib,"hackrf_set_lna_gain",(Handle,u32)->i32)(
                        dev,
                        h.lna.unwrap_or(16).into(),
                    ),
                    "LNA",
                )?;
                status(
                    api!(lib,"hackrf_set_vga_gain",(Handle,u32)->i32)(
                        dev,
                        h.vga.unwrap_or(20).into(),
                    ),
                    "VGA",
                )?;
                if h.amp || self.started {
                    status(
                        api!(lib,"hackrf_set_amp_enable",(Handle,u8)->i32)(dev, u8::from(h.amp)),
                        "Amplifier",
                    )?;
                }
            } else if name != "airspyhf" {
                if name == "hydrasdr"
                    && let Some(port) = h.antenna
                {
                    ensure!(port < 3, "Select RF port 0, 1 or 2");
                    status(
                        api!(lib,"hydrasdr_set_rf_port",(Handle,i32)->i32)(dev, port.into()),
                        "RF port",
                    )?;
                }
                use crate::source::{MANUAL, SENSITIVE};
                let mode = h.air_mode();
                for (stage, on) in [("lna", h.lna_agc), ("mixer", h.mixer_agc)] {
                    if on || self.started {
                        status(
                            api!(lib,format!("{name}_set_{stage}_agc"),(Handle,u8)->i32)(
                                dev,
                                u8::from(mode == MANUAL && on),
                            ),
                            stage,
                        )?;
                    }
                }
                if mode == MANUAL {
                    for (stage, value, auto) in [
                        ("lna", h.lna, h.lna_agc),
                        ("mixer", h.mixer, h.mixer_agc),
                        ("vga", h.vga, false),
                    ] {
                        if !auto {
                            let gain = value.unwrap_or(0);
                            ensure!(gain <= 15, "Invalid {stage} gain");
                            status(
                                api!(lib,format!("{name}_set_{stage}_gain"),(Handle,u8)->i32)(
                                    dev, gain,
                                ),
                                stage,
                            )?;
                        }
                    }
                } else {
                    let (symbol, gain) = if mode == SENSITIVE {
                        ("sensitivity", h.sensitivity.unwrap_or_default())
                    } else {
                        ("linearity", c.gain.unwrap_or(10.) as u8)
                    };
                    ensure!(gain <= 21, "Invalid {symbol} gain");
                    status(
                        api!(lib,format!("{name}_set_{symbol}_gain"),(Handle,u8)->i32)(dev, gain),
                        "Gain",
                    )?;
                }
            } else {
                if h.amp || self.started {
                    status(
                        api!(lib,"airspyhf_set_hf_lna",(Handle,u8)->i32)(dev, u8::from(h.amp)),
                        "HF LNA",
                    )?;
                }
                if let Some(g) = h.lna {
                    status(
                        api!(lib,"airspyhf_set_hf_agc",(Handle,u8)->i32)(dev, 0),
                        "HF AGC",
                    )?;
                    status(
                        api!(lib,"airspyhf_set_hf_att",(Handle,u8)->i32)(dev, g),
                        "HF attenuation",
                    )?;
                }
            }

            if name == "airspyhf" && h.lna.is_none() {
                status(
                    api!(lib,"airspyhf_set_hf_agc_threshold",(Handle,u8)->i32)(
                        dev,
                        h.hf_agc_high.into(),
                    ),
                    "HF AGC threshold",
                )?;
                status(
                    api!(lib,"airspyhf_set_hf_agc",(Handle,u8)->i32)(dev, 1),
                    "HF AGC",
                )?;
            }
            if self.bias != c.bias_tee {
                power(lib, dev, name, c.bias_tee)?;
                self.bias = c.bias_tee;
            }
        }
        Ok(())
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        while self.pos == self.block.len() {
            self.block = self
                .rx
                .recv_timeout(Duration::from_secs(2))
                .context("No vendor samples")?;
            self.pos = 0;
        }
        let n = dst.len().min(self.block.len() - self.pos);
        dst[..n].copy_from_slice(&self.block[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}
unsafe fn power(lib: &Library, dev: Handle, name: &str, enable: bool) -> Result<()> {
    let symbol = match name {
        "hackrf" => "hackrf_set_antenna_enable",
        "airspy" => "airspy_set_rf_bias",
        "hydrasdr" => "hydrasdr_set_rf_bias",
        _ => bail!("No bias tee for this receiver"),
    };
    unsafe {
        status(
            api!(lib,symbol,(Handle,u8)->i32)(dev, enable.into()),
            "Bias tee",
        )
    }
}
impl Drop for Radio {
    fn drop(&mut self) {
        // Stop joins the worker before Box<Tx> and the dynamic library drop.
        unsafe {
            if self.started {
                (self.stop)(self.dev);
            }
            if !self.dev.is_null() {
                if self.bias {
                    let _ = power(&self._lib, self.dev, &self.driver, false);
                }
                (self.close)(self.dev);
            }
            if let Some(exit) = self.exit {
                exit();
            }
        }
    }
}
pub(super) fn open(c: &SourceConfig, fd: Option<Descriptor>) -> Result<Box<dyn Source>> {
    let name = c.address.as_str();
    #[cfg(target_os = "android")]
    let lib = unsafe {
        Library::new(match name {
            "airspy" => "libairspy.so",
            "hackrf" => "libhackrf.so",
            "airspyhf" => "libairspyhf.so",
            "hydrasdr" => "libhydrasdr.so",
            _ => bail!("Unknown receiver"),
        })?
    };
    #[cfg(not(target_os = "android"))]
    let lib = library(name)?;
    let (tx, rx) = sync_channel(8);
    let hf = name == "airspyhf";
    let hackrf = name == "hackrf";
    // SAFETY: signatures from hackrf.h, airspy.h and airspyhf.h.
    unsafe {
        #[cfg(not(target_os = "android"))]
        let open = api!(lib,format!("{name}_open"),(*mut Handle)->i32);
        let close = api!(lib,format!("{name}_close"),(Handle)->i32);
        let stop = api!(lib,format!("{name}_stop{}",if hf{""}else{"_rx"}),(Handle)->i32);
        let freq = if name == "hydrasdr" {
            Freq::Large(api!(lib,"hydrasdr_set_freq",(Handle,u64)->i32))
        } else if hackrf {
            Freq::Large(api!(lib,"hackrf_set_freq",(Handle,u64)->i32))
        } else {
            Freq::Small(api!(lib,format!("{name}_set_freq"),(Handle,u32)->i32))
        };
        let exit = if hf || name == "hydrasdr" {
            None
        } else {
            let exit = api!(lib,format!("{name}_exit"),()->i32);
            let prefix = if cfg!(target_os = "android") && hackrf {
                "sdr_"
            } else {
                ""
            };
            status(
                api!(lib,format!("{prefix}{name}_init"),()->i32)(),
                "Driver init",
            )?;
            Some(exit)
        };
        let mut r = Radio {
            driver: name.into(),
            bias: false,
            dev: null_mut(),
            freq,
            close,
            stop,
            exit,
            tx: Box::new(tx),
            rx,
            rate: c.rate,
            block: vec![],
            pos: 0,
            started: false,
            _lib: lib,
            _fd: fd,
        };
        let mut dev = null_mut();
        #[cfg(not(target_os = "android"))]
        {
            let id = &c.hardware.serial;
            if id.is_empty() {
                status(open(&mut dev), "Open receiver")?;
            } else if hackrf {
                let serial = std::ffi::CString::new(id.as_str())?;
                status(
                    api!(r._lib,"hackrf_open_by_serial",(Str,*mut Handle)->i32)(
                        serial.as_ptr(),
                        &mut dev,
                    ),
                    "Open HackRF by serial",
                )?;
            } else {
                let sn = u64::from_str_radix(id.trim_start_matches("0x"), 16)?;
                status(
                    api!(r._lib,format!("{name}_open_sn"),(*mut Handle,u64)->i32)(&mut dev, sn),
                    "Open by serial",
                )?;
            }
        }
        #[cfg(target_os = "android")]
        {
            use std::os::fd::AsRawFd;
            let prefix = if hackrf { "sdr_" } else { "" };
            let open = api!(r._lib,format!("{prefix}{name}_open_fd"),(*mut Handle,i32)->i32);
            status(
                open(
                    &mut dev,
                    r._fd
                        .as_ref()
                        .context("USB permission required")?
                        .as_raw_fd(),
                ),
                "Open USB receiver",
            )?;
        }
        ensure!(!dev.is_null(), "Empty driver handle");
        let h = &c.hardware;
        r.dev = dev;
        r.tune(c.center)?;
        if !hf && !hackrf {
            status(
                api!(r._lib,format!("{name}_set_sample_type"),(Handle,i32)->i32)(dev, 0),
                "Float IQ",
            )?;
        }
        r.configure_hardware(c)?;
        let ctx = std::ptr::from_ref(&*r.tx);
        let lib = &r._lib;
        if hackrf {
            status(
                api!(lib,"hackrf_set_sample_rate",(Handle,f64)->i32)(dev, c.rate as f64),
                "Sample rate",
            )?;
            if let Some(bw) = h.rf_filter {
                status(
                    api!(lib,"hackrf_set_baseband_filter_bandwidth",(Handle,u32)->i32)(dev, bw),
                    "RF bandwidth",
                )?;
            }
            status(
                api!(lib,"hackrf_start_rx",(Handle,unsafe extern "C" fn(*const HackBlock)->i32,*const Tx)->i32)(
                    dev, hack, ctx,
                ),
                "Start HackRF",
            )?;
        } else {
            status(
                api!(lib,format!("{name}_set_samplerate"),(Handle,u32)->i32)(dev, c.rate),
                "Sample rate",
            )?;
            status(
                api!(lib,format!("{name}_start{}",if hf{""}else{"_rx"}),(Handle,unsafe extern "C" fn(*const AirBlock)->i32,*const Tx)->i32)(
                    dev, air, ctx,
                ),
                "Start Airspy",
            )?;
        }
        r.started = true;
        Ok(Box::new(r))
    }
}
#[test]
fn callback_copies_only_valid_iq() {
    let (tx, rx) = sync_channel(1);
    let bytes = [-128, 64, 1, 2];
    let block = HackBlock {
        device: null_mut(),
        buffer: bytes.as_ptr(),
        len: 4,
        valid: 2,
        ctx: &tx,
    };
    assert_eq!(unsafe { hack(&block) }, 0);
    assert_eq!(rx.recv().unwrap(), [C::new(-1., 0.5)]);
}

#[cfg(not(target_os = "android"))]
pub(super) fn library(name: &str) -> Result<Library> {
    #[cfg(not(target_os = "android"))]
    let lib = match name {
        "hydrasdr" => load(&["libhydrasdr.so.1", "libhydrasdr.1.dylib", "hydrasdr.dll"])?,

        "hackrf" => load(&["libhackrf.so.0", "libhackrf.0.dylib", "hackrf.dll"])?,
        "airspy" => load(&["libairspy.so.0", "libairspy.0.dylib", "airspy.dll"])?,
        _ => load(&[
            "libairspyhf.so.1",
            "libairspyhf.so.0",
            "libairspyhf.0.dylib",
            "airspyhf.dll",
        ])?,
    };
    Ok(lib)
}
