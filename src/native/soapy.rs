//! SoapySDR 0.8 C ABI. Keep the library loaded until after stream and device teardown.
use super::*;
use std::ffi::{CStr, CString, c_long};
const RX: i32 = 1;
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Range {
    pub minimum: f64,
    pub maximum: f64,
    pub step: f64,
}
#[repr(C)]
struct Args {
    size: usize,
    keys: *mut *mut c_char,
    values: *mut *mut c_char,
}
pub struct Capabilities {
    pub antennas: Vec<String>,
    pub rates: Vec<Range>,
    pub bandwidths: Vec<Range>,
    pub gains: Vec<(String, Range, f64)>,
}

fn library() -> Result<Library> {
    let l = load(&[
        "libSoapySDR.so.0.8",
        "libSoapySDR.so",
        "libSoapySDR.0.8.dylib",
        "libSoapySDR.dylib",
        "SoapySDR.dll",
    ])?;
    // SAFETY: Version.h returns a static C string.
    unsafe {
        let p = api!(l,"SoapySDR_getABIVersion",()->Str)();
        ensure!(!p.is_null(), "No SoapySDR ABI version");
        ensure!(
            CStr::from_ptr(p).to_bytes() == b"0.8",
            "Expected SoapySDR ABI 0.8"
        );
    }
    Ok(l)
}
pub fn discover() -> Result<Vec<String>> {
    let l = library()?;
    let mut n = 0;
    // SAFETY: Types.h owns both allocations. Release each converted string and
    // then the list, including the error path.
    unsafe {
        let clear = api!(l,"SoapySDRKwargsList_clear",(*mut Args,usize)->());
        let free = api!(l,"SoapySDR_free",(Handle)->());
        let stringify = api!(l,"SoapySDRKwargs_toString",(*const Args)->*mut c_char);
        let list = api!(l,"SoapySDRDevice_enumerateStrArgs",(Str,*mut usize)->*mut Args)(
            c"".as_ptr(),
            &mut n,
        );
        if list.is_null() {
            ensure!(n == 0, "SoapySDR enumeration failed");
            return Ok(vec![]);
        }
        let items = (0..n.min(1024))
            .map(|i| {
                let s = stringify(list.add(i));
                ensure!(!s.is_null(), "Missing SoapySDR arguments");
                let name = CStr::from_ptr(s).to_string_lossy().into_owned();
                free(s.cast());
                Ok(name)
            })
            .collect();
        clear(list, n);
        items
    }
}
type Close = unsafe extern "C" fn(Handle, Handle) -> i32;
type Stop = unsafe extern "C" fn(Handle, Handle, i32, i64) -> i32;
type Read =
    unsafe extern "C" fn(Handle, Handle, *const Handle, usize, *mut i32, *mut i64, c_long) -> i32;
struct Radio {
    l: Library,
    d: Handle,
    s: Handle,
    ch: usize,
    rate: u32,
    unmake: unsafe extern "C" fn(Handle) -> i32,
    stop: Option<Stop>,
    close: Close,
    read: Read,
}
impl Drop for Radio {
    fn drop(&mut self) {
        // SAFETY: these handles and callbacks are owned by this receiver.
        unsafe {
            if let Some(stop) = self.stop {
                stop(self.d, self.s, 0, 0);
            }
            if !self.s.is_null() {
                (self.close)(self.d, self.s);
            }
            (self.unmake)(self.d);
        }
    }
}
impl Radio {
    fn new(args: &str, ch: usize) -> Result<Self> {
        let args = CString::new(args)?;
        let l = library()?;
        // SAFETY: load cleanup symbols before acquiring any native resources.
        unsafe {
            let unmake = api!(l,"SoapySDRDevice_unmake",(Handle)->i32);
            let close = *l.get::<Close>(b"SoapySDRDevice_closeStream")?;
            let read = *l.get::<Read>(b"SoapySDRDevice_readStream")?;
            let d = api!(l,"SoapySDRDevice_makeStrArgs",(Str)->Handle)(args.as_ptr());
            ensure!(!d.is_null(), "Cannot open SoapySDR receiver");
            let r = Self {
                l,
                d,
                ch,
                unmake,
                close,
                read,
                stop: None,
                s: null_mut(),
                rate: 0,
            };
            ensure!(
                ch < api!(r.l,"SoapySDRDevice_getNumChannels",(Handle,i32)->usize)(d, RX),
                "Missing RX channel {ch}"
            );
            Ok(r)
        }
    }
    fn names(&self, key: &str) -> Result<Vec<String>> {
        let mut n = 0;
        // SAFETY: both list functions have this signature and use Strings_clear.
        unsafe {
            let free = api!(self.l,"SoapySDRStrings_clear",(*mut *mut *mut c_char,usize)->());
            let mut p = api!(self.l,key,(Handle,i32,usize,*mut usize)->*mut *mut c_char)(
                self.d, RX, self.ch, &mut n,
            );
            if p.is_null() {
                ensure!(n == 0, "Missing names");
                return Ok(vec![]);
            }
            let names = (0..n.min(1024))
                .map(|i| {
                    let s = *p.add(i);
                    ensure!(!s.is_null(), "Missing name");
                    Ok(CStr::from_ptr(s).to_string_lossy().into_owned())
                })
                .collect();
            free(&mut p, n);
            names
        }
    }
    fn range(&self, key: &CStr) -> Result<Range> {
        // SAFETY: C layout matches SoapySDRRange in Types.h.
        let r = unsafe {
            api!(self.l,"SoapySDRDevice_getGainElementRange",(Handle,i32,usize,Str)->Range)(
                self.d,
                RX,
                self.ch,
                key.as_ptr(),
            )
        };
        ensure!(
            r.minimum.is_finite() && r.maximum.is_finite() && r.minimum <= r.maximum,
            "Invalid SoapySDR gain range"
        );
        Ok(r)
    }
}
pub fn inspect(args: &str, ch: usize) -> Result<Capabilities> {
    let r = Radio::new(args, ch)?;
    let mut gains = vec![];
    let mut bandwidths = vec![];
    let mut rates = vec![];
    // SAFETY: the owned device is alive throughout, each returned range is copied.
    unsafe {
        for name in r.names("SoapySDRDevice_listGains")? {
            let key = CString::new(name.as_str())?;
            let value = api!(r.l,"SoapySDRDevice_getGainElement",(Handle,i32,usize,Str)->f64)(
                r.d,
                RX,
                ch,
                key.as_ptr(),
            );
            gains.push((name, r.range(&key)?, value));
        }
        let free = api!(r.l,"SoapySDR_free",(Handle)->());
        let mut n = 0;
        type List = unsafe extern "C" fn(Handle, i32, usize, *mut usize) -> *mut f64;
        if let Ok(list) = r.l.get::<List>(b"SoapySDRDevice_listSampleRates") {
            let p = list(r.d, RX, ch, &mut n);
            if !p.is_null() {
                for &hz in std::slice::from_raw_parts(p, n.min(4096)) {
                    if hz.fract() == 0.
                        && (8000.0..=f64::from(crate::source::MAX_IQ_RATE)).contains(&hz)
                    {
                        rates.push(Range {
                            minimum: hz,
                            maximum: hz,
                            step: 0.,
                        });
                    }
                }
                free(p.cast());
            }
        }
        if rates.is_empty() {
            type Ranges = unsafe extern "C" fn(Handle, i32, usize, *mut usize) -> *mut Range;
            if let Ok(list) = r.l.get::<Ranges>(b"SoapySDRDevice_getSampleRateRange") {
                n = 0;
                let p = list(r.d, RX, ch, &mut n);
                if !p.is_null() {
                    rates.extend_from_slice(std::slice::from_raw_parts(p, n.min(1024)));
                    free(p.cast());
                }
            }
        }
        let mut n = 0;
        let p = api!(r.l,"SoapySDRDevice_getBandwidthRange",(Handle,i32,usize,*mut usize)->*mut Range)(
            r.d, RX, ch, &mut n,
        );
        if !p.is_null() {
            bandwidths.extend_from_slice(std::slice::from_raw_parts(p, n.min(1024)));
            free(p.cast());
        }
    }
    Ok(Capabilities {
        rates,
        antennas: r.names("SoapySDRDevice_listAntennas")?,
        bandwidths,
        gains,
    })
}
pub fn open(c: &SourceConfig) -> Result<Box<dyn Source>> {
    let h = &c.hardware;
    let ch = h.channel.into();
    let mut r = Radio::new(&c.address, ch)?;
    r.tune(c.center)?;
    let l = &r.l;
    let d = r.d;
    // SAFETY: Device.h for ABI 0.8. One CF32 RX channel. The C API copies
    // arguments during setup. Drop closes any stream allocated before a failure.
    unsafe {
        status(
            api!(l,"SoapySDRDevice_setSampleRate",(Handle,i32,usize,f64)->i32)(
                d,
                RX,
                ch,
                c.rate.into(),
            ),
            "Sample rate",
        )?;
        r.controls(c)?;
        r.rate = api!(l,"SoapySDRDevice_getSampleRate",(Handle,i32,usize)->f64)(d, RX, ch).round()
            as u32;
        crate::source::validate_rate(r.rate)?;
        let stop = *l.get::<Stop>(b"SoapySDRDevice_deactivateStream")?;
        r.s = api!(l,"SoapySDRDevice_setupStream",(Handle,i32,Str,*const usize,usize,*const Args)->Handle)(
            d,
            RX,
            c"CF32".as_ptr(),
            &ch,
            1,
            std::ptr::null(),
        );
        ensure!(!r.s.is_null(), "Failed to set up SoapySDR stream");
        status(
            api!(l,"SoapySDRDevice_activateStream",(Handle,Handle,i32,i64,usize)->i32)(
                d, r.s, 0, 0, 0,
            ),
            "Activate stream",
        )?;
        r.stop = Some(stop);
    }
    Ok(Box::new(r))
}
impl Radio {
    fn controls(&self, c: &SourceConfig) -> Result<()> {
        let (h, ch, l, d) = (&c.hardware, self.ch, &self.l, self.d);
        ensure!(usize::from(h.channel) == ch, "Stop to change RX channel");
        // SAFETY: ABI 0.8. The stream owner serializes reads and updates.
        unsafe {
            if !h.rx_antenna.is_empty() {
                let name = CString::new(h.rx_antenna.as_str())?;
                status(
                    api!(l,"SoapySDRDevice_setAntenna",(Handle,i32,usize,Str)->i32)(
                        d,
                        RX,
                        ch,
                        name.as_ptr(),
                    ),
                    "Antenna",
                )?;
            }
            if let Some(bw) = h.rf_filter {
                ensure!(bw > 0, "Invalid bandwidth");
                status(
                    api!(l,"SoapySDRDevice_setBandwidth",(Handle,i32,usize,f64)->i32)(
                        d,
                        RX,
                        ch,
                        bw.into(),
                    ),
                    "Bandwidth",
                )?;
            }
            if api!(l,"SoapySDRDevice_hasGainMode",(Handle,i32,usize)->bool)(d, RX, ch) {
                status(
                    api!(l,"SoapySDRDevice_setGainMode",(Handle,i32,usize,bool)->i32)(
                        d,
                        RX,
                        ch,
                        c.gain.is_none() && h.stages.is_empty(),
                    ),
                    "Gain mode",
                )?;
            }
            if let Some(g) = c.gain {
                status(
                    api!(l,"SoapySDRDevice_setGain",(Handle,i32,usize,f64)->i32)(
                        d,
                        RX,
                        ch,
                        g.into(),
                    ),
                    "Gain",
                )?;
            }
            for (name, g) in &h.stages {
                let key = CString::new(name.as_str())?;
                let bounds = self.range(&key)?;
                ensure!(
                    !name.is_empty() && (bounds.minimum..=bounds.maximum).contains(g),
                    "Gain outside {name} range"
                );
                status(
                    api!(l,"SoapySDRDevice_setGainElement",(Handle,i32,usize,Str,f64)->i32)(
                        d,
                        RX,
                        ch,
                        key.as_ptr(),
                        *g,
                    ),
                    "Gain stage",
                )?;
            }
        }
        Ok(())
    }
}
impl Source for Radio {
    fn configure_hardware(&mut self, c: &SourceConfig) -> Result<()> {
        self.controls(c)
    }

    fn rate(&self) -> u32 {
        self.rate
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        // SAFETY: null kwargs select the driver's default frequency settings.
        unsafe {
            status(
                api!(self.l,"SoapySDRDevice_setFrequency",(Handle,i32,usize,f64,*const Args)->i32)(
                    self.d,
                    RX,
                    self.ch,
                    hz as f64,
                    std::ptr::null(),
                ),
                "Frequency",
            )
        }
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        let mut flags = 0;
        let mut time = 0;
        // SAFETY: Complex32 is two contiguous f32s. This is a one-channel stream.
        let n = unsafe {
            (self.read)(
                self.d,
                self.s,
                &dst.as_mut_ptr().cast(),
                dst.len(),
                &mut flags,
                &mut time,
                1_000_000,
            )
        };
        ensure!(
            n >= 0 && n as usize <= dst.len(),
            "SoapySDR read failed ({n})"
        );
        Ok(n as usize)
    }
}

#[test]
fn fixture_discovery_and_live_control_changes() -> Result<()> {
    if std::env::var_os("SDR_RS_TEST_SOAPY").is_none() {
        return Ok(());
    }
    let mut cfg = SourceConfig {
        kind: crate::source::Input::Soapy,
        address: "driver=test".into(),
        ..Default::default()
    };
    let c = inspect(&cfg.address, 0)?;
    assert_eq!(
        c.rates.iter().map(|r| r.minimum as u32).collect::<Vec<_>>(),
        [1024000, 2048000]
    );
    let mut input = open(&cfg)?;
    let mut iq = [C::ZERO; 64];
    assert_eq!(input.read(&mut iq)?, 64);
    cfg.hardware.rx_antenna = "RX2".to_string();
    cfg.hardware.rf_filter = Some(200000);
    cfg.hardware.stages.push(("LNA".to_string(), 10.5));
    input.configure_hardware(&cfg)?;
    cfg.hardware.stages[0].1 = 1000.;
    assert!(input.configure_hardware(&cfg).is_err());
    cfg.hardware.stages.clear();
    cfg.gain = None;
    input.configure_hardware(&cfg)?;
    assert_eq!(input.read(&mut iq)?, 64);
    Ok(())
}
