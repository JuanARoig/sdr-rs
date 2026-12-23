//! Optional vendor APIs. Own the callback context until stop and close complete.
use super::*;
use std::{
    ffi::CString,
    sync::mpsc::{Receiver, SyncSender, sync_channel},
    time::Duration,
};
pub(super) fn perseus_lib() -> Result<Library> {
    load(&[
        "libperseus-sdr.so.0",
        "libperseus-sdr.so",
        "libperseus-sdr.dylib",
        "perseus-sdr.dll",
    ])
}
pub(super) fn fobos_lib() -> Result<Library> {
    load(&[
        "libfobos.so",
        "libfobos.so.1",
        "libfobos.dylib",
        "fobos.dll",
    ])
}
/// Query the selected receiver without starting transfers. Resolve every symbol
/// before opening a handle so a missing SDK entry cannot leak a device.
pub(crate) fn sample_rates(c: &SourceConfig) -> Result<Vec<u32>> {
    let mut rates: Vec<u32>;
    // SAFETY: same ABI and handle lifetime as open(). The Fobos SDK supplies
    // at most 128 entries. Perseus accepts the array capacity explicitly.
    unsafe {
        if c.address == "perseus" {
            let lib = perseus_lib()?;
            let init = api!(lib,"perseus_init",()->i32);
            let exit = api!(lib,"perseus_exit",()->i32);
            let open = api!(lib,"perseus_open",(i32)->Handle);
            let close = api!(lib,"perseus_close",(Handle)->i32);
            let firmware = api!(lib,"perseus_firmware_download",(Handle,Str)->i32);
            let get = api!(lib,"perseus_get_sampling_rates",(Handle,*mut i32,i32)->i32);
            let index = i32::try_from(c.device)?;
            let mut list = [0i32; 128];
            let count = init();
            ensure!(count >= 0, "Perseus initialization failed");
            let dev = if index < count {
                open(index)
            } else {
                null_mut()
            };
            if dev.is_null() {
                exit();
                bail!("Perseus unavailable")
            }
            let rc = firmware(dev, std::ptr::null());
            let rc = if rc == 0 {
                get(dev, list.as_mut_ptr(), 128)
            } else {
                rc
            };
            close(dev);
            exit();
            status(rc, "Perseus sample rates")?;
            rates = list
                .into_iter()
                .take_while(|&v| v > 0)
                .map(|i| i as u32)
                .collect();
        } else {
            let lib = fobos_lib()?;
            let open = api!(lib,"fobos_rx_open",(*mut Handle,u32)->i32);
            let close = api!(lib,"fobos_rx_close",(Handle)->i32);
            let get = api!(lib,"fobos_rx_get_samplerates",(Handle,*mut f64,*mut u32)->i32);
            let mut dev = null_mut();
            let mut list = [0f64; 128];
            let mut count = 128;
            status(open(&mut dev, c.device.try_into()?), "Fobos open")?;
            ensure!(!dev.is_null(), "Fobos unavailable");
            let rc = get(dev, list.as_mut_ptr(), &mut count);
            close(dev);
            status(rc, "Fobos sample rates")?;
            ensure!(count <= 128, "Invalid Fobos rate count");
            rates = list[..count as usize]
                .iter()
                .map(|v| v.round() as u32)
                .collect();
            if c.hardware.antenna.unwrap_or(0) > 0 {
                rates.retain(|v| *v <= 50_000_000);
                rates.extend([1250000, 2500000, 5000000]);
            }
        }
    }
    rates.retain(|v| crate::source::validate_rate(*v).is_ok());
    rates.sort_unstable();
    rates.dedup();
    ensure!(!rates.is_empty(), "No supported receiver rates");
    Ok(rates)
}
struct Output {
    tx: SyncSender<Vec<C>>,
    channel: usize,
}
unsafe extern "C" fn dragon(ptr: *const *const C, count: usize, _drops: usize, ctx: *const Output) {
    if ptr.is_null() || ctx.is_null() || !(1..=4_194_304).contains(&count) {
        return;
    }
    // dlcr.h supplies an array of eight channel pointers, valid until return.
    let output = unsafe { &*ctx };
    let p = unsafe { *ptr.add(output.channel) };
    if !p.is_null() {
        let _ = output
            .tx
            .try_send(unsafe { std::slice::from_raw_parts(p, count) }.to_vec());
    }
}
unsafe extern "C" fn perseus(p: *const u8, n: i32, ctx: *const Output) -> i32 {
    if p.is_null() || ctx.is_null() || !(6..=16_777_216).contains(&n) || n % 6 != 0 {
        return -1;
    }
    let s = |v: &[u8]| i32::from_le_bytes([0, v[0], v[1], v[2]]) as f32 / 2147483648.;
    let iq = unsafe { std::slice::from_raw_parts(p, n as usize) }
        .as_chunks::<6>()
        .0
        .iter()
        .map(|v| C::new(s(v), s(&v[3..])))
        .collect();
    let _ = unsafe { &*ctx }.tx.try_send(iq);
    0
}
type Op = unsafe extern "C" fn(Handle) -> i32;
enum Close {
    Int(Op),
    Void(unsafe extern "C" fn(Handle)),
}
struct Radio {
    adc: u32,
    tap: Option<crate::dsp::Tap>,
    raw: Vec<C>,
    lib: Library,
    dev: Handle,
    close: Close,
    stop: Option<Op>,
    exit: Option<unsafe extern "C" fn() -> i32>,
    config: SourceConfig,
    output: Box<Output>,
    rx: Receiver<Vec<C>>,
    buf: Vec<C>,
    pos: usize,
}
impl Drop for Radio {
    fn drop(&mut self) {
        unsafe {
            if !self.dev.is_null() {
                if let Some(stop) = self.stop {
                    stop(self.dev);
                }
                match self.close {
                    Close::Int(f) => {
                        f(self.dev);
                    }
                    Close::Void(f) => f(self.dev),
                }
            }
            if let Some(exit) = self.exit {
                exit();
            }
        }
    }
}
const BLOCK: usize = 16384;
impl Source for Radio {
    fn rate(&self) -> u32 {
        self.config.rate
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        let l = &self.lib;
        let d = self.dev;
        let h = &self.config.hardware;
        let rc = unsafe {
            match self.config.address.as_str() {
                "dlcr" => {
                    api!(l,"dlcr_set_freq",(Handle,i32,f64,bool)->i32)(d, 255, hz as f64, false)
                }
                "perseus" => api!(l,"perseus_set_ddc_center_freq",(Handle,f64,i32)->i32)(
                    d,
                    hz as f64,
                    h.preselector.into(),
                ),
                "fobossdr" if h.antenna.unwrap_or(0) > 0 => {
                    self.tap = Some(crate::dsp::Tap::real(
                        self.adc,
                        self.config.rate,
                        hz.try_into()?,
                    )?);
                    0
                }
                "fobossdr" => api!(l,"fobos_rx_set_frequency",(Handle,f64,*mut f64)->i32)(
                    d, hz as f64, &mut 0.,
                ),
                "rtlsdr" => api!(l,"rtlsdr_set_center_freq",(Handle,u32)->i32)(d, hz.try_into()?),
                _ => api!(l,"sdr_rfnm_tune",(Handle,i64)->i32)(d, hz.try_into()?),
            }
        };
        status(rc, "Tune")?;
        self.pos = 0;
        self.buf.clear();
        while self.rx.try_recv().is_ok() {}
        Ok(())
    }
    fn configure_hardware(&mut self, c: &SourceConfig) -> Result<()> {
        let l = &self.lib;
        let d = self.dev;
        let h = &c.hardware;
        // SAFETY: each symbol is specific to the selected SDK and device.
        unsafe {
            match self.config.address.as_str() {
                "perseus" => {
                    status(
                        api!(l,"perseus_set_adc",(Handle,i32,i32)->i32)(
                            d,
                            h.dither.into(),
                            h.amp.into(),
                        ),
                        "ADC",
                    )?;
                    status(
                        api!(l,"perseus_set_attenuator_in_db",(Handle,i32)->i32)(
                            d,
                            h.lna.unwrap_or(0).into(),
                        ),
                        "Attenuation",
                    )?;
                }
                "dlcr" => {
                    if let Some(clock) = h.clock_source {
                        status(
                            api!(l,"dlcr_set_clock_source",(Handle,i32)->i32)(
                                d,
                                i32::from(clock == crate::source::ClockSource::External),
                            ),
                            "Dragon Labs clock",
                        )?;
                    }
                    for (name, value) in [("lna", h.lna), ("mixer", h.mixer), ("vga", h.vga)] {
                        if let Some(v) = value {
                            status(
                                api!(l,format!("dlcr_set_{name}_gain"),(Handle,i32,i32)->i32)(
                                    d,
                                    255,
                                    v.into(),
                                ),
                                name,
                            )?;
                        }
                    }
                }
                "fobossdr" => {
                    if let Some(clock) = h.clock_source
                        && h.clock_source != self.config.hardware.clock_source
                    {
                        status(
                            api!(l,"fobos_rx_set_clk_source",(Handle,i32)->i32)(
                                d,
                                i32::from(clock == crate::source::ClockSource::External),
                            ),
                            "Fobos clock",
                        )?;
                        self.config.hardware.clock_source = Some(clock);
                    }
                    for (name, value) in [("lna", h.lna), ("vga", h.vga)] {
                        if let Some(v) = value {
                            status(
                                api!(l,format!("fobos_rx_set_{name}_gain"),(Handle,u32)->i32)(
                                    d,
                                    v.into(),
                                ),
                                name,
                            )?;
                        }
                    }
                }
                "rtlsdr" => {
                    status(
                        api!(l,"rtlsdr_set_tuner_gain_mode",(Handle,i32)->i32)(
                            d,
                            c.gain.is_some().into(),
                        ),
                        "Gain mode",
                    )?;
                    if let Some(g) = c.gain {
                        status(
                            api!(l,"rtlsdr_set_tuner_gain",(Handle,i32)->i32)(
                                d,
                                (g * 10.).round() as i32,
                            ),
                            "Gain",
                        )?;
                    }
                }
                "rfnm" => status(
                    api!(l,"sdr_rfnm_controls",(Handle,i32,i32)->i32)(
                        d,
                        c.gain.unwrap_or(0.) as i32,
                        h.notch.into(),
                    ),
                    "RFNM controls",
                )?,
                _ => bail!("Unsupported gain"),
            }
        }
        let pre = self.config.hardware.preselector;
        self.config.hardware = h.clone();
        if self.config.address == "perseus" && pre != h.preselector {
            self.tune(c.center)?;
        }
        Ok(())
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        let l = &self.lib;
        let d = self.dev;
        while self.pos == self.buf.len() {
            self.pos = 0;
            unsafe {
                match self.config.address.as_str() {
                    "fobossdr" => {
                        self.buf.resize(BLOCK, C::default());
                        let mut n = 0;
                        status(
                            api!(l,"fobos_rx_read_sync",(Handle,*mut f32,*mut u32)->i32)(
                                d,
                                self.buf.as_mut_ptr().cast(),
                                &mut n,
                            ),
                            "Fobos read",
                        )?;
                        ensure!((1..=BLOCK as u32).contains(&n), "Invalid Fobos block");
                        self.buf.truncate(n as usize);
                        if let Some(tap) = &mut self.tap {
                            for x in &mut self.buf {
                                if self.config.hardware.antenna == Some(1) {
                                    x.im = 0.;
                                } else {
                                    x.re = 0.;
                                }
                            }
                            std::mem::swap(&mut self.raw, &mut self.buf);
                            tap.process(&self.raw, &mut self.buf);
                        }
                    }
                    "rtlsdr" => {
                        let mut data = [0; BLOCK];
                        let mut n = 0;
                        status(
                            api!(l,"rtlsdr_read_sync",(Handle,*mut u8,i32,*mut i32)->i32)(
                                d,
                                data.as_mut_ptr(),
                                BLOCK as i32,
                                &mut n,
                            ),
                            "RTL read",
                        )?;
                        ensure!(
                            (2..=BLOCK as i32).contains(&n) && n % 2 == 0,
                            "Invalid RTL block"
                        );
                        self.buf.clear();
                        self.buf.extend(
                            data[..n as usize]
                                .as_chunks::<2>()
                                .0
                                .iter()
                                .map(|b| crate::source::Format::Cu8.decode(b)),
                        );
                    }
                    "rfnm" => {
                        let mut n = 0;
                        status(
                            api!(l,"sdr_rfnm_read",(Handle,*mut C,usize,*mut usize)->i32)(
                                d,
                                dst.as_mut_ptr(),
                                dst.len(),
                                &mut n,
                            ),
                            "RFNM read",
                        )?;
                        ensure!((1..=dst.len()).contains(&n), "Invalid RFNM block");
                        return Ok(n);
                    }
                    _ => {
                        self.buf = self
                            .rx
                            .recv_timeout(Duration::from_secs(3))
                            .context("No receiver samples")?
                    }
                }
            }
        }
        let n = dst.len().min(self.buf.len() - self.pos);
        dst[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}
pub(super) fn open(c: &SourceConfig) -> Result<Box<dyn Source>> {
    let name = c.address.as_str();
    let h = &c.hardware;
    ensure!(h.channel < 8, "Channel must be 0–7");
    let serial = CString::new(h.serial.as_str())?;
    let (lib, prefix) = match name {
        "perseus" => (perseus_lib()?, "perseus"),
        "dlcr" => (load(&["libdlcr.so", "libdlcr.dylib", "dlcr.dll"])?, "dlcr"),
        "fobossdr" => (fobos_lib()?, "fobos_rx"),
        "rtlsdr" => (
            load(&["librtlsdr.so.0", "librtlsdr.0.dylib", "rtlsdr.dll"])?,
            "rtlsdr",
        ),
        _ => (
            load(&[
                "libsdr_rs_rfnm.so",
                "libsdr_rs_rfnm.dylib",
                "sdr_rs_rfnm.dll",
            ])?,
            "sdr_rfnm",
        ),
    };
    let (tx, rx) = sync_channel(8);
    // Signatures follow perseus-sdr.h, dlcr.h, fobos.h, rtl-sdr.h and drivers/rfnm.cpp.
    unsafe {
        let close = format!("{prefix}_close");
        let close = if matches!(name, "rfnm" | "dlcr") {
            Close::Void(api!(lib,close,(Handle)->()))
        } else {
            Close::Int(api!(lib,close,(Handle)->i32))
        };
        let mut r = Radio {
            adc: 0,
            tap: None,
            raw: vec![],
            lib,
            dev: null_mut(),
            close,
            stop: None,
            exit: None,
            config: c.clone(),
            output: Box::new(Output {
                tx,
                channel: h.channel.into(),
            }),
            rx,
            buf: vec![],
            pos: 0,
        };
        let l = &r.lib;
        let mut d = null_mut();
        match name {
            "perseus" => {
                let exit = api!(l,"perseus_exit",()->i32);
                let count = api!(l,"perseus_init",()->i32)();
                ensure!(count >= 0, "Perseus init failed");
                r.exit = Some(exit);
                let idx = i32::try_from(c.device)?;
                ensure!(idx < count, "Perseus device unavailable");
                d = api!(l,"perseus_open",(i32)->Handle)(idx);
            }
            "dlcr" => {
                ensure!(c.rate == 25000000, "Dragon Labs requires 25 MHz");
                status(
                    api!(l,"dlcr_open",(*mut Handle,Str)->i32)(&mut d, serial.as_ptr()),
                    "Dragon Labs open",
                )?;
            }
            "rfnm" => {
                d = api!(l,"sdr_rfnm_open",(Str,u32,u32,i32,i32,i64)->Handle)(
                    serial.as_ptr(),
                    h.channel.into(),
                    c.rate,
                    c.gain.unwrap_or(0.) as i8 as i32,
                    h.notch.into(),
                    c.center.try_into()?,
                )
            }
            _ => status(
                api!(l,format!("{prefix}_open"),(*mut Handle,u32)->i32)(
                    &mut d,
                    c.device.try_into()?,
                ),
                "Open receiver",
            )?,
        }
        ensure!(!d.is_null(), "Receiver unavailable");
        r.dev = d;
        if name == "rfnm"
            && let Some(path) = h.rf_path
        {
            ensure!(path <= 8, "Invalid RFNM path");
            status(
                api!(l,"sdr_rfnm_path",(Handle,u32)->i32)(d, path.into()),
                "RFNM antenna path",
            )?;
        }
        match name {
            "perseus" => {
                status(
                    api!(l,"perseus_firmware_download",(Handle,Str)->i32)(d, std::ptr::null()),
                    "Perseus firmware",
                )?;
                status(
                    api!(l,"perseus_set_sampling_rate",(Handle,i32)->i32)(d, c.rate.try_into()?),
                    "Rate",
                )?;
            }
            "dlcr" => {
                status(
                    api!(l,"dlcr_enable_channel",(Handle,i32)->i32)(d, 255),
                    "Enable channels",
                )?;
            }
            "fobossdr" => {
                let mut rate = 0.;
                let port = h.antenna.unwrap_or(0);
                ensure!(port <= 2, "Select RF, HF1 or HF2");
                if let Some(clock) = h.clock_source {
                    status(
                        api!(l,"fobos_rx_set_clk_source",(Handle,i32)->i32)(
                            d,
                            i32::from(clock == crate::source::ClockSource::External),
                        ),
                        "Fobos clock",
                    )?;
                }
                status(
                    api!(l,"fobos_rx_set_direct_sampling",(Handle,u32)->i32)(
                        d,
                        u32::from(port != 0),
                    ),
                    "Fobos input",
                )?;
                status(
                    api!(l,"fobos_rx_set_samplerate",(Handle,f64,*mut f64)->i32)(
                        d,
                        if port == 0 { c.rate.into() } else { 50e6 },
                        &mut rate,
                    ),
                    "Rate",
                )?;
                crate::source::validate_rate(rate.round() as u32)?;
                r.adc = rate.round() as u32;
                if port == 0 {
                    r.config.rate = r.adc;
                }
            }
            "rtlsdr" => {
                status(
                    api!(l,"rtlsdr_set_sample_rate",(Handle,u32)->i32)(d, c.rate),
                    "Rate",
                )?;
                if c.ppm != 0 {
                    status(
                        api!(l,"rtlsdr_set_freq_correction",(Handle,i32)->i32)(d, c.ppm),
                        "PPM",
                    )?;
                }
            }
            _ => return Ok(Box::new(r)),
        }
        r.configure_hardware(c)?;
        r.tune(c.center)?;
        let l = &r.lib;
        let ctx = std::ptr::from_ref(&*r.output);
        r.stop = match name {
            "perseus" => {
                let stop = api!(l,"perseus_stop_async_input",(Handle)->i32);
                status(
                    api!(l,"perseus_start_async_input",(Handle,u32,unsafe extern "C" fn(*const u8,i32,*const Output)->i32,*const Output)->i32)(
                        d, 24576, perseus, ctx,
                    ),
                    "Perseus start",
                )?;
                Some(stop)
            }
            "dlcr" => {
                let stop = api!(l,"dlcr_stop",(Handle)->i32);
                status(
                    api!(l,"dlcr_start",(Handle,usize,unsafe extern "C" fn(*const *const C,usize,usize,*const Output),*const Output)->i32)(
                        d, 0, dragon, ctx,
                    ),
                    "Dragon Labs start",
                )?;
                Some(stop)
            }
            "fobossdr" => {
                let stop = api!(l,"fobos_rx_stop_sync",(Handle)->i32);
                status(
                    api!(l,"fobos_rx_start_sync",(Handle,u32)->i32)(d, BLOCK as u32),
                    "Fobos start",
                )?;
                Some(stop)
            }
            _ => {
                status(
                    api!(l,"rtlsdr_reset_buffer",(Handle)->i32)(d),
                    "Reset RTL buffer",
                )?;
                None
            }
        };
        Ok(Box::new(r))
    }
}
#[test]
fn vendor_callbacks() {
    let (tx, rx) = sync_channel(2);
    let output = Output { tx, channel: 3 };
    let raw = [0, 0, 128, 0, 0, 64];
    let data = [C::new(-1., 0.5)];
    let mut channels = [std::ptr::null(); 8];
    channels[3] = data.as_ptr();
    unsafe {
        assert_eq!(perseus(raw.as_ptr(), 6, &output), 0);
        dragon(channels.as_ptr(), 1, 0, &output);
    }
    for _ in 0..2 {
        assert_eq!(rx.recv().unwrap(), data);
    }
}
