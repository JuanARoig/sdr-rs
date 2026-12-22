//! KC908 via libkcsdr and HTRA via the SDK adapter. Only the RX API is used.
use super::*;
use std::ffi::CString;

type Stop = unsafe extern "C" fn(Handle, i32) -> i32;
type Read = unsafe extern "C" fn(Handle, *mut i16, i32) -> i32;
type Close = unsafe extern "C" fn(Handle);

struct Receiver {
    lib: Library,
    dev: Handle,
    stop: Option<Stop>,
    close: Close,
    read: Read,
    rate: u32,
    hz: u64,
    level: i32,
    harogic: bool,
    buffer: Vec<i16>,
}
impl Drop for Receiver {
    fn drop(&mut self) {
        // SAFETY: a successful open transfers one handle to this guard.
        unsafe {
            if let Some(stop) = self.stop {
                stop(self.dev, 0);
            }
            (self.close)(self.dev);
        }
    }
}

fn kc_lib() -> Result<Library> {
    load(&["libkcsdr.so", "libkcsdr.dylib", "kcsdr.dll"])
}
pub(super) fn serials() -> Result<Vec<String>> {
    let lib = kc_lib()?;
    // libkcsdr's info record contains only char serial[16 + 1].
    unsafe {
        let list = api!(lib,"kcsdr_list_devices",(*mut *mut [u8;17])->i32);
        let free = api!(lib,"kcsdr_free_device_list",(*mut [u8;17])->());
        let mut devices = null_mut();
        let n = list(&mut devices);
        ensure!(n >= 0, "KCSDR enumeration failed");
        if devices.is_null() {
            return Ok(vec![]);
        }
        let ids = std::slice::from_raw_parts(devices, n.min(256) as usize)
            .iter()
            .map(|id| {
                String::from_utf8_lossy(id.split(|b| *b == 0).next().unwrap_or_default())
                    .to_string()
            })
            .collect();
        free(devices);
        Ok(ids)
    }
}
pub(super) fn open(c: &SourceConfig) -> Result<Box<dyn Source>> {
    let harogic = c.address == "harogic";
    let level = c.gain.unwrap_or(-20.).clamp(-100., 20.) as i32;
    let lib = if harogic {
        load(&[
            "libsdr_rs_htra.so",
            "libsdr_rs_htra.dylib",
            "sdr_rs_htra.dll",
        ])?
    } else {
        kc_lib()?
    };
    // SAFETY: prototypes from libkcsdr/include/kcsdr.h and drivers/harogic.cpp.
    unsafe {
        let close = api!(lib,if harogic{"sdr_htra_close"}else{"kcsdr_close"},(Handle)->());
        let read = api!(lib,if harogic{"sdr_htra_read"}else{"kcsdr_rx"},(Handle,*mut i16,i32)->i32);
        let mut dev = null_mut();
        let h = &c.hardware;
        if harogic
            && (h.htra_port.is_some()
                || h.htra_lo.is_some()
                || h.htra_preamp.is_some()
                || h.htra_if_agc.is_some())
        {
            ensure!(
                h.htra_port.is_none_or(|p| p <= 5) && h.htra_lo.is_none_or(|m| m <= 3),
                "Invalid HTRA port or LO mode"
            );
            dev = api!(lib,"sdr_htra_open_v3",(i32,u32,u64,i32,i32,i32,i32,i32,i32)->Handle)(
                c.device.try_into()?,
                c.rate,
                c.center,
                level,
                h.high_linearity.into(),
                h.htra_port.map_or(-1, i32::from),
                h.htra_lo.map_or(-1, i32::from),
                h.htra_preamp.map_or(-1, i32::from),
                h.htra_if_agc.map_or(-1, i32::from),
            );
        } else if harogic && c.hardware.high_linearity {
            dev = api!(lib,"sdr_htra_open_v2",(i32,u32,u64,i32,i32)->Handle)(
                c.device.try_into()?,
                c.rate,
                c.center,
                level,
                1,
            );
        } else if harogic {
            dev = api!(lib,"sdr_htra_open",(i32,u32,u64,i32)->Handle)(
                c.device.try_into()?,
                c.rate,
                c.center,
                level,
            );
        } else {
            let mut id = c.hardware.serial.clone();
            if id.is_empty() {
                id = serials()?.get(c.device).context("KCSDR not found")?.clone();
            }
            let serial = CString::new(id)?;
            status(
                api!(lib,"kcsdr_open",(*mut Handle,Str)->i32)(&mut dev, serial.as_ptr()),
                "KCSDR open",
            )?;
        }
        ensure!(!dev.is_null(), "Receiver unavailable or unsupported rate");
        let mut r = Receiver {
            lib,
            dev,
            stop: None,
            read,
            close,
            harogic,
            level,
            hz: c.center,
            rate: c.rate,
            buffer: vec![0; 8192],
        };
        if !harogic {
            let stop = api!(r.lib,"kcsdr_stop",(Handle,i32)->i32);
            status(
                api!(r.lib,"kcsdr_set_port",(Handle,i32,u8)->i32)(dev, 0, 0),
                "KCSDR RX port",
            )?;
            status(
                api!(r.lib,"kcsdr_set_samplerate",(Handle,i32,u32)->i32)(dev, 0, c.rate),
                "KCSDR rate",
            )?;
            r.tune(c.center)?;
            r.configure_hardware(c)?;
            status(
                api!(r.lib,"kcsdr_start",(Handle,i32)->i32)(dev, 0),
                "KCSDR RX",
            )?;
            r.stop = Some(stop);
        }
        Ok(Box::new(r))
    }
}
impl Source for Receiver {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        let len = dst.len().min(self.buffer.len() / 2);
        if len == 0 {
            return Ok(0);
        }
        // SAFETY: the requested number of I/Q pairs fits the reserved storage.
        let n = unsafe { (self.read)(self.dev, self.buffer.as_mut_ptr(), len as i32) };
        ensure!((1..=len as i32).contains(&n), "Invalid RX count {n}");
        let scale = if self.harogic { 32768. } else { 8192. };
        for (d, b) in dst
            .iter_mut()
            .zip(self.buffer[..2 * n as usize].as_chunks::<2>().0)
        {
            *d = C::new(b[0] as f32, b[1] as f32) / scale;
        }
        Ok(n as usize)
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        unsafe {
            status(
                if self.harogic {
                    api!(self.lib,"sdr_htra_set",(Handle,u64,i32)->i32)(self.dev, hz, self.level)
                } else {
                    api!(self.lib,"kcsdr_set_frequency",(Handle,i32,u64)->i32)(self.dev, 0, hz)
                },
                "Receiver tune",
            )?;
        }
        self.hz = hz;
        Ok(())
    }
    fn configure_hardware(&mut self, c: &SourceConfig) -> Result<()> {
        if self.harogic {
            let level = c.gain.unwrap_or(-20.).clamp(-100., 20.) as i32;
            let h = &c.hardware;
            // SAFETY: the adapter owns this HTRA handle for the lifetime of the stream.
            unsafe {
                if let Ok(update) = self.lib.get::<unsafe extern "C" fn(
                    Handle,
                    u64,
                    i32,
                    i32,
                    i32,
                    i32,
                    i32,
                    i32,
                ) -> i32>(b"sdr_htra_update_v1")
                {
                    status(
                        update(
                            self.dev,
                            self.hz,
                            level,
                            h.high_linearity.into(),
                            h.htra_port.map_or(-1, i32::from),
                            h.htra_lo.map_or(-1, i32::from),
                            h.htra_preamp.map_or(-1, i32::from),
                            h.htra_if_agc.map_or(-1, i32::from),
                        ),
                        "HTRA settings",
                    )?;
                } else {
                    ensure!(
                        !h.high_linearity
                            && h.htra_port.is_none()
                            && h.htra_lo.is_none()
                            && h.htra_preamp.is_none()
                            && h.htra_if_agc.is_none(),
                        "Rebuild the HTRA adapter for live RF controls"
                    );
                    status(
                        api!(self.lib,"sdr_htra_set",(Handle,u64,i32)->i32)(
                            self.dev, self.hz, level,
                        ),
                        "HTRA level",
                    )?;
                }
            }
            self.level = level;
            return Ok(());
        }
        let h = &c.hardware;
        unsafe {
            for (key, v) in [("attenuation", h.lna), ("amp_gain", h.vga)] {
                status(
                    api!(self.lib,format!("kcsdr_set_{key}"),(Handle,i32,u8)->i32)(
                        self.dev,
                        0,
                        v.unwrap_or(0).min(31),
                    ),
                    key,
                )?;
            }
            status(
                api!(self.lib,"kcsdr_set_rx_ext_amp_gain",(Handle,u8)->i32)(
                    self.dev,
                    h.mixer.unwrap_or(0).min(31),
                ),
                "KCSDR external gain",
            )
        }
    }
}
