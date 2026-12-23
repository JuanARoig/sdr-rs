//! The upstream experimental SDDC library returns a real ADC stream.
//! The RTSA adapter owns its SDK-specific structures and returns float I/Q.
use super::*;
use crate::dsp::Tap;
use std::ffi::{CStr, CString};

type Close = unsafe extern "C" fn(Handle);
type Stop = unsafe extern "C" fn(Handle) -> i32;
struct Receiver {
    lib: Library,
    dev: Handle,
    close: Close,
    stop: Option<Stop>,
    rate: u32,
    ddc: Option<Tap>,
    adc: Vec<i16>,
    raw: Vec<C>,
    buf: Vec<C>,
    pos: usize,
}
impl Drop for Receiver {
    fn drop(&mut self) {
        unsafe {
            if let Some(stop) = self.stop {
                stop(self.dev);
            }
            (self.close)(self.dev)
        }
    }
}
#[repr(C)]
struct Info {
    serial: [u8; 256],
    model: i32,
    major: i32,
    minor: i32,
}

fn select(lib: &Library, c: &SourceConfig) -> Result<CString> {
    if !c.hardware.serial.is_empty() {
        return Ok(CString::new(c.hardware.serial.as_str())?);
    }
    // libsddc may upload firmware while enumerating. Only call on explicit Start.
    unsafe {
        let free = api!(lib,"sddc_free_device_list",(*mut Info)->());
        let mut list = null_mut();
        let n = api!(lib,"sddc_get_device_list",(*mut *mut Info)->i32)(&mut list);
        ensure!(n > 0 && !list.is_null(), "No SDDC detected ({n})");
        let serial = if c.device < n as usize {
            CStr::from_bytes_until_nul(&(*list.add(c.device)).serial)
                .ok()
                .map(CStr::to_owned)
        } else {
            None
        };
        free(list);
        serial.context("Missing SDDC serial")
    }
}
fn tap(rate: u32, hz: u64) -> Result<Tap> {
    ensure!(
        matches!(rate, 4000000 | 8000000 | 16000000 | 32000000 | 64000000),
        "Unsupported SDDC rate"
    );
    ensure!(
        hz <= u64::from(rate),
        "SDDC center exceeds ADC Nyquist frequency"
    );
    Tap::real(rate * 2, rate, hz.try_into()?)
}
pub(super) fn open(c: &SourceConfig) -> Result<Box<dyn Source>> {
    let mut dev = null_mut();
    let sddc = c.address == "sddc";
    let lib = if sddc {
        load(&["libsddc.dylib", "libsddc.so", "sddc.dll"])?
    } else {
        load(&[
            "libsdr_rs_rtsa.dylib",
            "libsdr_rs_rtsa.so",
            "sdr_rs_rtsa.dll",
        ])?
    };
    let mut ddc = None;
    // SAFETY: libsddc/include/sddc.h and drivers/rtsa.cpp. All handles are owned
    // until close, including partially configured streams.
    unsafe {
        let close = api!(lib,if sddc{"sddc_close"}else{"sdr_rtsa_close"},(Handle)->());
        if sddc {
            ddc = Some(tap(c.rate, c.center)?);
            let firmware = std::env::var_os("SDR_RS_SDDC_FIRMWARE")
                .map(PathBuf::from)
                .or_else(|| super::adapters().map(|p| p.join("sddc.img")))
                .context("Set SDR_RS_SDDC_FIRMWARE to a trusted FX3 firmware image")?;
            ensure!(
                firmware.is_absolute(),
                "Select a local SDDC firmware file by absolute path"
            );
            ensure!(firmware.is_file(), "SDDC firmware file not found");
            let path = CString::new(firmware.to_str().context("Firmware path is not UTF-8")?)?;
            status(
                api!(lib,"sddc_set_firmware_path",(Str)->i32)(path.as_ptr()),
                "SDDC firmware path",
            )?;
            let serial = select(&lib, c)?;
            status(
                api!(lib,"sddc_open",(Str,*mut Handle)->i32)(serial.as_ptr(), &mut dev),
                "SDDC open",
            )?;
        } else {
            let h = &c.hardware;
            let level = f64::from(c.gain.unwrap_or(-20.));
            let amps = u32::from(h.amp) | (u32::from(h.rtsa_preamp) << 1);
            ensure!(
                h.rtsa_agc <= 2 && h.rtsa_compression <= 2 && (-100.0..=20.0).contains(&level),
                "Invalid RTSA controls"
            );
            type Open = unsafe extern "C" fn(u32, u32, u64, f64, u32, u32, u32) -> Handle;
            dev = if let Ok(open) = lib.get::<Open>(b"sdr_rtsa_open_v2") {
                open(
                    c.device.try_into()?,
                    c.rate,
                    c.center,
                    level,
                    h.rtsa_compression.into(),
                    h.rtsa_agc.into(),
                    amps,
                )
            } else {
                ensure!(
                    amps == 0 && h.rtsa_agc == 0 && h.rtsa_compression == 0,
                    "Rebuild the RTSA adapter for gain and compression controls"
                );
                api!(lib,"sdr_rtsa_open",(u32,u32,u64,f64)->Handle)(
                    c.device.try_into()?,
                    c.rate,
                    c.center,
                    level,
                )
            };
        }
        ensure!(
            !dev.is_null(),
            "Receiver unavailable or sample rate rejected"
        );
        let mut r = Receiver {
            dev,
            close,
            lib,
            ddc,
            stop: None,
            rate: c.rate,
            adc: vec![],
            raw: vec![],
            buf: vec![],
            pos: 0,
        };
        if sddc {
            let stop = api!(r.lib,"sddc_stop",(Handle)->i32);
            status(
                api!(r.lib,"sddc_set_samplerate",(Handle,u32)->i32)(dev, 2 * c.rate),
                "SDDC ADC rate",
            )?;
            status(api!(r.lib,"sddc_start",(Handle)->i32)(dev), "SDDC start")?;
            r.stop = Some(stop);
        }
        Ok(Box::new(r))
    }
}
impl Source for Receiver {
    fn configure_hardware(&mut self, c: &SourceConfig) -> Result<()> {
        let h = &c.hardware;
        let level = f64::from(c.gain.unwrap_or(-20.));
        ensure!(
            self.ddc.is_none()
                && c.address == "spectran-rtsa"
                && h.rtsa_agc <= 2
                && h.rtsa_compression <= 2
                && (-100.0..=20.).contains(&level),
            "Invalid RTSA controls"
        );
        let amps = u32::from(h.amp) | (u32::from(h.rtsa_preamp) << 1);
        type Update = unsafe extern "C" fn(Handle, f64, u32, u32, u32) -> i32;
        // SAFETY: the adapter owns this RTSA instance. All updates run between reads.
        unsafe {
            let update = self
                .lib
                .get::<Update>(b"sdr_rtsa_configure")
                .context("Rebuild the RTSA adapter to use live controls")?;
            status(
                update(
                    self.dev,
                    level,
                    h.rtsa_compression.into(),
                    h.rtsa_agc.into(),
                    amps,
                ),
                "RTSA live controls",
            )
        }
    }
    fn rate(&self) -> u32 {
        self.rate
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        if self.ddc.is_some() {
            self.ddc = Some(tap(self.rate, hz)?);
            self.buf.clear();
            self.pos = 0;
            Ok(())
        } else {
            unsafe {
                status(
                    api!(self.lib,"sdr_rtsa_tune",(Handle,u64)->i32)(self.dev, hz),
                    "Spectran tune",
                )
            }
        }
    }
    fn read(&mut self, out: &mut [C]) -> Result<usize> {
        let Some(ddc) = &mut self.ddc else {
            let n = unsafe {
                api!(self.lib,"sdr_rtsa_read",(Handle,*mut C,i32)->i32)(
                    self.dev,
                    out.as_mut_ptr(),
                    out.len().try_into()?,
                )
            };
            ensure!(n > 0 && n as usize <= out.len(), "RTSA packet error ({n})");
            return Ok(n as usize);
        };
        if self.pos == self.buf.len() {
            self.adc.resize(32768, 0);
            self.adc.fill(0);
            unsafe {
                status(
                    api!(self.lib,"sddc_rx",(Handle,*mut i16,i32)->i32)(
                        self.dev,
                        self.adc.as_mut_ptr(),
                        self.adc.len() as i32,
                    ),
                    "SDDC read",
                )?
            }
            self.raw.clear();
            self.raw
                .extend(self.adc.iter().map(|&x| C::new(f32::from(x) / 32768., 0.)));
            ddc.process(&self.raw, &mut self.buf);
            self.pos = 0;
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[test]
fn sddc_real_adc_translation() -> Result<()> {
    assert!(tap(4000000, 4000001).is_err());
    let mut high = tap(64_000_000, 16_000_000)?;
    let mut output = Vec::new();
    high.process(&[C::ZERO; 4096], &mut output);
    assert_eq!(output.len(), 2048);
    assert!(tap(64_000_000, 64_000_001).is_err());
    let mut t = tap(4000000, 3000000)?;
    let v = (0..32768)
        .map(|i| C::new((i as f32 * std::f32::consts::TAU * 0.375).cos(), 0.))
        .collect::<Vec<_>>();
    let mut out = vec![];
    t.process(&v, &mut out);
    assert_eq!(out.len(), 16384);
    assert!((out[512..].iter().sum::<C>().norm() / 15872. - 0.5).abs() < 0.01);
    Ok(())
}
